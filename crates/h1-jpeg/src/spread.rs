//! Decoding with several threads. The codes of a scan are read in order, each where the one before it
//! ends, but what comes after (the transforms, the chroma brought to full size and the colours) can be
//! done anywhere: the image is cut in runs of MCU rows, and each is somebody's.
//!
//! Only whole and sound images are decoded here. Whatever else turns up in the codes, the caller starts
//! again with the decoder that goes in order, which knows what to make of it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;

use crate::MID_GRAY;
use crate::entropy::{ResyncAction, SequentialTables, check_restart_boundary, decode_sequential_block};
use crate::huffman::BitReader;
use crate::idct::idct_block;
use crate::marker::{FrameHeader, ScanHeader};
use crate::upsample::{ImageLayout, RowEmitter};

/// Pixels from which it pays to wake other threads.
const WORTH: usize = 1 << 18;
/// Bytes of coefficients of a run, more or less.
const RUN_BYTES: usize = 1 << 20;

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
    /// `None` if the image is not worth it, or its rows need more than the row before them. With
    /// `runs_of`, runs of so many MCU rows whatever the image is like: the tests ask for it.
    fn new(layout: &'a ImageLayout, frame: &FrameHeader, mcu_rows: usize, runs_of: Option<usize>) -> Option<Cut<'a>> {
        let chroma_rows = layout.mcu_out_h / 2;
        if runs_of.is_none() && (frame.width as usize).saturating_mul(frame.height as usize) < WORTH
            || layout.out_height.is_none()
            || layout.needs_v_lookbehind && chroma_rows < 2
        {
            return None;
        }
        let row_bytes = 128 * layout.mcu_cols * blocks_of(frame);
        let rows = runs_of.unwrap_or((RUN_BYTES / row_bytes.max(1)).clamp(4, 32));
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

/// The coefficients of a run, dequantised, in the order they are read.
struct Run {
    index: usize,
    blocks: Vec<[i16; 64]>,
    dc_only: Vec<bool>,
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
    let threads = share.threads;
    if threads < 2 || odd {
        return None;
    }
    let cut = Cut::new(layout, frame, mcu_rows, share.runs_of)?;
    let precision_12 = frame.precision == 12;
    let per_row = layout.mcu_cols * blocks_of(frame);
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

    let mut output = vec![0u8; out_bytes];
    let sound = {
        let shares = cut.share(&mut output);
        let (to_do, done) = mpsc::channel::<Run>();
        let done = Mutex::new(done);
        let (give_back, spare) = mpsc::channel::<Run>();
        let work = |give_back: mpsc::Sender<Run>| {
            let mut strips = strips_of(layout);
            loop {
                let next = done.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok(run) = next else { return };
                cut.write(run.index, &mut strips, &shares[run.index], |row, strips| {
                    let mut k = row * per_row;
                    for col in 0..layout.mcu_cols {
                        for &(_, ci, at) in &plan {
                            let cl = layout.comps[ci];
                            let to = &mut strips[ci][at + col * cl.comp_mcu_w..];
                            idct_block(&run.blocks[k], cl.block_w, cl.block_h, run.dc_only[k], precision_12, to, cl.strip_stride);
                            k += 1;
                        }
                    }
                });
                // Nobody may want it any more.
                let _ = give_back.send(run);
            }
        };
        let work = &work;
        thread::scope(|scope| {
            let mut helpers = 0;
            for _ in 1..threads.min(cut.runs() + 1) {
                let give_back = give_back.clone();
                helpers += usize::from(thread::Builder::new().spawn_scoped(scope, move || work(give_back)).is_ok());
            }
            // With no helper left there is nobody to wait for.
            drop(give_back);
            if helpers == 0 {
                return false;
            }
            // The ends of the channels that nobody else holds go with this closure, which is what
            // tells the helpers that there is no more.
            let to_do = to_do;
            let read = || -> Option<()> {
                let mut reader = BitReader::new(data, pos);
                let (mut preds, mut eobrun) = ([0i32; 4], 0u32);
                let total = mcu_rows * layout.mcu_cols;
                let (mut mcu, mut made) = (0, 0);
                let mut above: Vec<([i16; 64], bool)> = Vec::new();
                for index in 0..cut.runs() {
                    let mut run = match spare.try_recv() {
                        Ok(run) => run,
                        Err(_) if made <= 2 * helpers => {
                            made += 1;
                            let n = (cut.rows + 1) * per_row;
                            Run { index, blocks: vec![[0; 64]; n], dc_only: vec![false; n] }
                        }
                        Err(_) => spare.recv().ok()?,
                    };
                    run.index = index;
                    let (from, to, before) = cut.span(index);
                    for (k, (block, dc)) in above.drain(..).enumerate() {
                        (run.blocks[k], run.dc_only[k]) = (block, dc);
                    }
                    let mut k = before * per_row;
                    for _ in 0..(to - from) * layout.mcu_cols {
                        for &(sci, _, _) in &plan {
                            let (dc, ac, qt) = tables[sci];
                            run.dc_only[k] = decode_sequential_block(&mut reader, dc, ac, qt, &mut preds[sci], &mut run.blocks[k]).ok()?;
                            k += 1;
                        }
                        match check_restart_boundary(&mut reader, restart_interval, mcu, total, &mut preds, &mut eobrun) {
                            ResyncAction::ContinueAt(next) if next == mcu + 1 => mcu = next,
                            _ => return None,
                        }
                    }
                    if layout.needs_v_lookbehind {
                        above.extend((k - per_row..k).map(|k| (run.blocks[k], run.dc_only[k])));
                    }
                    to_do.send(run).ok()?;
                }
                Some(())
            };
            let sound = read().is_some();
            drop(to_do);
            sound
        })
    };
    sound.then_some(output)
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
    let cut = Cut::new(layout, frame, mcu_rows, share.runs_of)?;
    let mut output = vec![0u8; out_bytes];
    let shares = cut.share(&mut output);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut strips = strips_of(layout);
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= cut.runs() {
                return;
            }
            let (from, _, before) = cut.span(i);
            cut.write(i, &mut strips, &shares[i], |row, strips| fill(from - before + row, strips));
        }
    };
    thread::scope(|scope| {
        for _ in 1..threads.min(cut.runs()) {
            let _ = thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
    drop(shares);
    Some(output)
}
