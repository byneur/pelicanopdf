//! Decoding with several threads. The image is cut in runs of MCU rows and each is decoded whole by
//! somebody, from the codes to the colours. Para eso hay que saber dónde empiezan los códigos de cada
//! tramo: lo dicen las marcas de reinicio si las hay, y si no se busca (véase [`entries`]).
//!
//! Only whole and sound images are decoded here. Whatever else turns up in the codes, the caller starts
//! again with the decoder that goes in order, which knows what to make of it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use h1_core::sys::crew;

use crate::MID_GRAY;
use crate::entropy::{SequentialTables, decode_sequential_block, skip_sequential_block};
use crate::huffman::BitReader;
use crate::idct::idct_block;
use crate::marker::{FrameHeader, ScanHeader};
use crate::upsample::{ImageLayout, RowEmitter};

/// Pixels from which it pays to wake other threads.
const WORTH: usize = 1 << 18;
/// Octetos de códigos desde los que compensa buscar dónde empieza cada tramo.
const WORTH_CODES: usize = 1 << 15;
/// Tramos por hilo: los hay con mucho más que hacer que otros.
const RUNS_EACH: usize = 3;

#[cfg(test)]
thread_local! {
    /// Cuántas imágenes secuenciales se han decodificado aquí enteras.
    pub static DONE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whom the work is shared out among.
#[derive(Clone, Copy)]
pub struct Share {
    pub threads: usize,
    /// See [`Cut::new`].
    pub runs_of: Option<usize>,
}

/// How an image is cut in runs.
struct Cut<'a> {
    layout: &'a ImageLayout,
    mcu_rows: usize,
    /// MCU rows of each run but the last.
    rows: usize,
}

impl<'a> Cut<'a> {
    /// `None` if the image is not worth it, or its rows need more than the row before them. Con
    /// `runs_of`, tramos de esas filas sea como sea la imagen: lo piden las pruebas. Cada tramo tiene
    /// un número de filas que es múltiplo de `unit`.
    fn new(layout: &'a ImageLayout, frame: &FrameHeader, mcu_rows: usize, share: Share, unit: usize) -> Option<Cut<'a>> {
        let chroma_rows = layout.mcu_out_h / 2;
        if share.runs_of.is_none() && (frame.width as usize).saturating_mul(frame.height as usize) < WORTH
            || layout.out_height.is_none()
            || layout.needs_v_lookbehind && chroma_rows < 2
        {
            return None;
        }
        let least = if layout.needs_v_lookbehind { 2 } else { 1 };
        let rows = share.runs_of.unwrap_or_else(|| mcu_rows.div_ceil(RUNS_EACH * share.threads.max(1)).max(least));
        let rows = rows.checked_next_multiple_of(unit)?;
        (mcu_rows > rows).then_some(Cut { layout, mcu_rows, rows })
    }

    fn runs(&self) -> usize {
        self.mcu_rows.div_ceil(self.rows)
    }

    /// The MCU rows of run `i`, and how many before them it has to see: the last lines of a row wait
    /// for the chroma of the next, so each run also writes those of the row before it.
    fn span(&self, i: usize) -> (usize, usize, usize) {
        let from = i * self.rows;
        (from, (from + self.rows).min(self.mcu_rows), usize::from(self.layout.needs_v_lookbehind && i > 0))
    }

    /// `out` cut in what each run writes.
    fn share<'o>(&self, mut out: &'o mut [u8]) -> Vec<Mutex<&'o mut [u8]>> {
        let line = self.layout.out_width * self.layout.num_components;
        let held = if self.layout.needs_v_lookbehind { 2 } else { 0 };
        let mut at = 0;
        (0..self.runs())
            .map(|i| {
                let end = (self.span(i).1 * self.layout.mcu_out_h - held) * line;
                let n = if i + 1 == self.runs() { out.len() } else { (end - at).min(out.len()) };
                at = end;
                let (mine, rest) = std::mem::take(&mut out).split_at_mut(n);
                out = rest;
                Mutex::new(mine)
            })
            .collect()
    }

    /// Writes run `i`, whose strips `fill` makes: it is given each MCU row, counted from the first
    /// that the run sees.
    fn write(&self, i: usize, strips: &mut [Vec<u8>], out: &Mutex<&mut [u8]>, mut fill: impl FnMut(usize, &mut [Vec<u8>])) {
        let (from, to, before) = self.span(i);
        let mut emitter = RowEmitter::starting_at(self.layout.clone(), from - before);
        let mut lines = Vec::new();
        for row in 0..before + to - from {
            fill(row, strips);
            emitter.push_mcu_row(strips, &mut lines);
            if row < before {
                // Written by the run before this one, which knew what was above.
                lines.clear();
            }
        }
        if to == self.mcu_rows {
            emitter.finish(&mut lines);
        }
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        let n = lines.len().min(out.len());
        out[..n].copy_from_slice(&lines[..n]);
        out[n..].fill(MID_GRAY);
    }
}

/// Blocks of an MCU.
fn blocks_of(frame: &FrameHeader) -> usize {
    frame.components.iter().map(|c| usize::from(c.h_samp) * usize::from(c.v_samp)).sum()
}

fn strips_of(layout: &ImageLayout) -> Vec<Vec<u8>> {
    layout.comps.iter().map(|cl| vec![MID_GRAY; cl.strip_stride * cl.comp_mcu_h]).collect()
}

/// Decodes a scan that has all the components of a sequential image. `None`: nothing was decoded, for
/// the caller to do it in order.
#[allow(clippy::too_many_arguments)]
pub fn sequential(
    share: Share,
    data: &[u8],
    pos: usize,
    frame: &FrameHeader,
    scan: &ScanHeader,
    tables: &SequentialTables<'_>,
    restart_interval: u32,
    layout: &ImageLayout,
    mcu_rows: usize,
    out_bytes: usize,
) -> Option<Vec<u8>> {
    // A single component goes block by block, whatever its sampling says.
    let odd = frame.components.len() == 1 && blocks_of(frame) != 1;
    if share.threads < 2 || odd {
        return None;
    }
    // The blocks of an MCU: component of the scan, component of the frame, and where in the strip.
    let mut plan = Vec::new();
    for (sci, sc) in scan.components.iter().enumerate() {
        let (comp, cl) = (frame.components[sc.comp_idx], layout.comps[sc.comp_idx]);
        for vy in 0..usize::from(comp.v_samp) {
            for hx in 0..usize::from(comp.h_samp) {
                plan.push((sci, sc.comp_idx, vy * cl.block_h * cl.strip_stride + hx * cl.block_w));
            }
        }
    }
    let job = Whole { data, tables, layout, plan: &plan, precision_12: frame.precision == 12 };
    let (cols, every) = (layout.mcu_cols, restart_interval as usize);
    let total = mcu_rows * cols;
    // Las filas en cuyo principio hay siempre una marca.
    let unit = if every == 0 { 1 } else { every / gcd(every, cols) };
    let cut = Cut::new(layout, frame, mcu_rows, share, unit)?;
    let starts = if every == 0 {
        if share.runs_of.is_none() && data.len() - pos.min(data.len()) < WORTH_CODES {
            return None;
        }
        let firsts: Vec<usize> = (0..cut.runs()).map(|i| (cut.span(i).0 - cut.span(i).2) * cols).collect();
        Starts::Found(entries(&job, pos, total, &firsts, share.threads)?)
    } else {
        Starts::Marks(every, between_restarts(data, pos, total.div_ceil(every))?)
    };
    let mut output = vec![0u8; out_bytes];
    let shares = cut.share(&mut output);
    let sound = AtomicBool::new(true);
    crew(share.threads, cut.runs(), || strips_of(layout), |strips, i| {
        if sound.load(Ordering::Relaxed) && !job.run(&cut, &starts, i, strips, &shares[i], &sound) {
            sound.store(false, Ordering::Relaxed);
        }
    });
    drop(shares);
    #[cfg(test)]
    DONE.with(|d| d.set(d.get() + usize::from(sound.load(Ordering::Relaxed))));
    sound.into_inner().then_some(output)
}

/// Un barrido que tiene todos los componentes de una imagen secuencial.
struct Whole<'a> {
    data: &'a [u8],
    tables: &'a SequentialTables<'a>,
    layout: &'a ImageLayout,
    /// The blocks of an MCU: component of the scan, component of the frame, and where in the strip.
    plan: &'a [(usize, usize, usize)],
    precision_12: bool,
}

/// Por dónde se puede empezar a leer sin haber leído lo de antes: el sitio de una MCU y lo que llevan
/// sumado los DC.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Entry {
    place: u64,
    preds: [i32; 4],
}

enum Starts {
    /// Hay una marca cada tantas MCU, y entre cada dos están estos octetos.
    Marks(usize, Vec<(usize, usize)>),
    /// La primera MCU que lee cada tramo.
    Found(Vec<Entry>),
}

impl Whole<'_> {
    /// Hace entero el tramo `i`. Dice si ha ido todo bien.
    fn run(&self, cut: &Cut<'_>, starts: &Starts, i: usize, strips: &mut [Vec<u8>], out: &Mutex<&mut [u8]>, sound: &AtomicBool) -> bool {
        let cols = self.layout.mcu_cols;
        let (from, _, before) = cut.span(i);
        let first = (from - before) * cols;
        let (mut reader, mut preds) = (BitReader::new(&[], 0), [0i32; 4]);
        let mut mcu = first;
        // Lo que se ha encontrado antes de leer se comprueba leyendo: si cada tramo pasa por donde
        // empieza el siguiente, y el primero empieza en el principio, todos han empezado bien.
        let mut check = None;
        match starts {
            // Hasta donde se escribe hay que leer desde la marca.
            Starts::Marks(every, _) => mcu = first / every * every,
            Starts::Found(v) => {
                reader = BitReader::at_place(self.data, v[i].place);
                preds = v[i].preds;
                check = v.get(i + 1).map(|e| ((cut.span(i + 1).0 - cut.span(i + 1).2) * cols, *e));
            }
        }
        let skipped = first - mcu;
        let mut block = [0i16; 64];
        let passes = |mcu: usize, reader: &BitReader<'_>, preds: [i32; 4]| check.is_none_or(|(at, e)| mcu != at || e == Entry { place: reader.place(), preds });
        // Lee una MCU y, si se dice en qué columna de qué tiras, la pinta.
        let mut one = |mut paint: Option<(&mut [Vec<u8>], usize)>| -> Option<()> {
            if let Starts::Marks(every, parts) = starts
                && mcu.is_multiple_of(*every)
            {
                let (a, b) = parts[mcu / every];
                (reader, preds) = (BitReader::new(&self.data[..b], a), [0; 4]);
            }
            for &(sci, ci, at) in self.plan {
                let (dc, ac, qt) = self.tables[sci];
                let flat = decode_sequential_block(&mut reader, dc, ac, qt, &mut preds[sci], &mut block).ok()?;
                if let Some((strips, col)) = &mut paint {
                    let cl = self.layout.comps[ci];
                    idct_block(&block, cl.block_w, cl.block_h, flat, self.precision_12, &mut strips[ci][at + *col * cl.comp_mcu_w..], cl.strip_stride);
                }
            }
            mcu += 1;
            passes(mcu, &reader, preds).then_some(())
        };
        let mut good = (0..skipped).all(|_| one(None).is_some());
        cut.write(i, strips, out, |_, strips| {
            good = good && sound.load(Ordering::Relaxed) && (0..cols).all(|col| one(Some((&mut *strips, col))).is_some());
        });
        good
    }

    /// Pasa por encima de una MCU.
    fn skip(&self, reader: &mut BitReader<'_>, preds: &mut [i32; 4]) -> bool {
        self.plan.iter().all(|&(sci, _, _)| {
            let (dc, ac, _) = self.tables[sci];
            skip_sequential_block(reader, dc, ac, &mut preds[sci]).is_ok()
        })
    }
}

/// Dónde está el primer octeto 0xFF a partir de `at`.
fn next_ff(data: &[u8], mut at: usize) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    while let Some(b) = data.get(at..).and_then(|d| d.first_chunk::<8>()) {
        let w = !u64::from_le_bytes(*b);
        let hit = w.wrapping_sub(ONES) & !w & (ONES << 7);
        if hit != 0 {
            return Some(at + hit.trailing_zeros() as usize / 8);
        }
        at += 8;
    }
    data.get(at..)?.iter().position(|&b| b == 0xFF).map(|k| at + k)
}

/// Dónde empiezan y acaban los códigos de los `n` primeros tramos entre marcas de reinicio; `None` si
/// no están todas, en su orden y sin nada más entre medias.
fn between_restarts(data: &[u8], pos: usize, n: usize) -> Option<Vec<(usize, usize)>> {
    let mut parts = Vec::with_capacity(n);
    let (mut from, mut at) = (pos, pos);
    while parts.len() + 1 < n {
        let end = next_ff(data, at)?;
        at = end + 1;
        while *data.get(at)? == 0xFF {
            at += 1;
        }
        let m = data[at];
        at += 1;
        if m != 0 {
            if usize::from(m) != 0xD0 + (parts.len() & 7) {
                return None;
            }
            parts.push((from, end));
            from = at;
        }
    }
    parts.push((from, data.len()));
    Some(parts)
}

/// Lo que se lee de un trozo de los códigos sin saber por dónde va: dónde empieza cada MCU desde que
/// se deja de tropezar, y dónde empieza la primera de más allá.
struct Guess {
    seen: Vec<Entry>,
    end: Option<Entry>,
}

/// Busca la entrada de las MCU `firsts`, de menor a mayor, de las `total` que hay desde `pos`, sin
/// marcas que las digan. Un código leído desde donde no es acaba cayendo en los sitios de verdad, casi
/// siempre pronto, y desde ahí todo es lo que habría leído quien viniera desde el principio. Así que
/// se corta en trozos, cada uno se lee desde donde caiga, y luego se empalman: quien trae la cuenta
/// buena lee hasta que pisa un sitio del trozo siguiente. Lo que falta por saber de él, cuántas MCU van
/// y cuánto suman los DC, se arregla sumando.
fn entries(job: &Whole<'_>, pos: usize, total: usize, firsts: &[usize], threads: usize) -> Option<Vec<Entry>> {
    let data = job.data;
    // Tras las últimas filas puede haber de todo: con el final de los códigos basta.
    let n = 2 * threads;
    let edge = |k: usize| {
        let p = pos + (data.len() - pos) * k / n;
        // Entre un 0xFF y su cero no se puede empezar.
        if k > 0 && p > pos && data[p - 1] == 0xFF { p + 1 } else { p }
    };
    let guesses: Vec<Mutex<Guess>> = (0..n).map(|_| Mutex::new(Guess { seen: Vec::new(), end: None })).collect();
    crew(threads, n, || (), |_, k| {
        let past = if k + 1 < n { edge(k + 1) as u64 * 8 } else { u64::MAX };
        let mut seen = Vec::with_capacity(total / n + total / n / 2);
        let (mut reader, mut preds) = (BitReader::new(data, edge(k)), [0i32; 4]);
        let end = loop {
            let e = Entry { place: reader.place(), preds };
            if e.place >= past {
                break Some(e);
            }
            seen.push(e);
            if seen.len() > total {
                break None;
            }
            if !job.skip(&mut reader, &mut preds) {
                // El primero lee desde el principio: si tropieza es que algo está mal, o que ha acabado.
                if k == 0 || reader.over() {
                    break None;
                }
                seen.clear();
                let mut at = (reader.place() / 8) as usize + 1;
                if at < data.len() && data[at - 1] == 0xFF {
                    at += 1;
                }
                (reader, preds) = (BitReader::new(data, at), [0; 4]);
            }
        };
        *guesses[k].lock().unwrap_or_else(|e| e.into_inner()) = Guess { seen, end };
    });

    let mut found: Vec<Entry> = Vec::with_capacity(firsts.len());
    // Lo que se sabe de verdad: la MCU `mcu` empieza en `at`.
    let mut mcu = 0;
    let mut at = Entry { place: pos as u64 * 8, preds: [0; 4] };
    for (k, guess) in guesses.iter().enumerate() {
        let guess = guess.lock().unwrap_or_else(|e| e.into_inner());
        let past = if k + 1 < n { edge(k + 1) as u64 * 8 } else { u64::MAX };
        let mut next = 0;
        let mut reader = None;
        while at.place < past && found.len() < firsts.len() {
            next += guess.seen[next..].iter().take_while(|e| e.place < at.place).count();
            if let Some(e) = guess.seen.get(next).filter(|e| e.place == at.place) {
                let add: [i32; 4] = std::array::from_fn(|c| at.preds[c].wrapping_sub(e.preds[c]));
                let real = |e: &Entry| Entry { place: e.place, preds: std::array::from_fn(|c| e.preds[c].wrapping_add(add[c])) };
                let run = &guess.seen[next..];
                while let Some(e) = firsts.get(found.len()).and_then(|f| run.get(f - mcu)) {
                    found.push(real(e));
                }
                mcu += run.len();
                match &guess.end {
                    Some(e) => at = real(e),
                    None => return (found.len() == firsts.len()).then_some(found),
                }
                break;
            }
            if firsts[found.len()] == mcu {
                found.push(at);
            }
            let r = reader.get_or_insert_with(|| BitReader::at_place(data, at.place));
            if !job.skip(r, &mut at.preds) {
                return (found.len() == firsts.len()).then_some(found);
            }
            at.place = r.place();
            mcu += 1;
        }
    }
    (found.len() == firsts.len()).then_some(found)
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Writes a progressive image, whose coefficients are all read: `fill` makes the strips of an MCU row.
/// `None`: nothing was written.
pub fn finish(
    share: Share,
    frame: &FrameHeader,
    layout: &ImageLayout,
    mcu_rows: usize,
    out_bytes: usize,
    fill: impl Fn(usize, &mut [Vec<u8>]) + Sync,
) -> Option<Vec<u8>> {
    let threads = share.threads;
    if threads < 2 {
        return None;
    }
    let cut = Cut::new(layout, frame, mcu_rows, share, 1)?;
    let mut output = vec![0u8; out_bytes];
    let shares = cut.share(&mut output);
    crew(threads, cut.runs(), || strips_of(layout), |strips, i| {
        let (from, _, before) = cut.span(i);
        cut.write(i, strips, &shares[i], |row, strips| fill(from - before + row, strips));
    });
    drop(shares);
    Some(output)
}
