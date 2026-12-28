// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! PDF images: from an image XObject or an inline image to the pixels of any rectangle of it, at any size.
//!
//! Every output pixel is the exact average of the samples under it, each one converted to device RGB and
//! weighted by its opacity and by the area that falls inside the pixel. Images whose samples do not fit in
//! memory are decompressed, filtered and added up in pieces, by several threads, and never held whole.

mod columns;
mod convert;
mod paint;
mod reduce;
mod resident;
mod source;
mod stream;
mod unfilter;

use convert::Blend;
use h1_core::doc::Document;
use h1_core::object::{Dict, Name, ObjRef, Object, Stream, StreamData};
use h1_core::sys::pool;
use paint::{Alpha, Canvas, Painter};
use reduce::Grid;
pub use source::Layer;
use source::{Access, Body, Role, Samples, expired};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub struct Image {
    /// Samples across and down.
    pub width: u32,
    pub height: u32,
    /// /ImageMask true: a one-bit stencil, painted with the current fill colour.
    pub is_mask: bool,
    /// /Interpolate.
    pub interpolate: bool,
    /// It has an /SMask, a /Mask (stencil or colour key), or opacity inside its JPEG 2000 data.
    pub has_alpha: bool,
    base: Layer,
    mask: Option<Mask>,
}

struct Mask {
    layer: Layer,
    blend: Blend,
}

/// Premultiplied RGBA, row-major, top row first, four values per pixel, in device RGB from 0 to 1.
/// The opacity is the fraction of the pixel covered by the image times that of the image there.
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

impl Rows {
    /// [`Rows::draw`] when every row of samples is there. `false` if it has to go the long way.
    fn add_up(&self, rows: Range<usize>, out: &mut [f32]) -> bool {
        let (g, base) = (&*self.grid, &*self.samples);
        let n = 4 * self.size().0;
        if n == 0 || g.y.hi > base.rows() || base.rows() < base.height || out.len() != n * rows.len() {
            return false;
        }
        let mut columns = columns::Columns::default();
        for (k, j) in rows.clone().enumerate() {
            let (done, row) = out.split_at_mut(k * n);
            let row = &mut row[..n];
            // Magnified, many rows in a run are made of the same samples.
            let s = g.y.spans[j];
            let same = k > 0 && s.n == 1 && g.y.spans[j - 1] == s && g.y.cov[j - 1] == g.y.cov[j];
            if same {
                row.copy_from_slice(&done[(k - 1) * n..]);
            } else if !columns.row(base, g, j, row) {
                row.fill(0.0);
            }
        }
        true
    }
}

/// What [`Image::render_straight`] gives: the pixels, or the image to make them from.
pub enum Straight {
    Pixels(Pixmap),
    Rows(Rows),
}

/// An image under a grid of pixels, to work them out a few rows at a time: its samples stay in memory,
/// and the pixels made of them never all at once. Any rows of it are, value for value, those of the
/// [`Pixmap`] of the whole.
pub struct Rows {
    samples: Arc<Samples<'static>>,
    grid: Arc<Grid>,
    fill: [f32; 3],
    over: Over,
}

/// De dónde sale la opacidad de una imagen que se pinta por filas.
enum Over {
    /// No deja ver nada.
    Nothing,
    /// De la propia imagen: del flujo, o de su color clave.
    Own,
    /// De una máscara con la misma rejilla.
    Same(Arc<Samples<'static>>, Blend),
    /// De una con la suya.
    Crossed(Arc<Samples<'static>>, Arc<paint::Cuts>, Blend),
}

/// Lo que ocupan, como mucho, las muestras de una imagen que espera a pintarse por filas aunque sus
/// píxeles ocuparan menos.
const WAITING: usize = 64 << 20;

/// `painter` con la opacidad que `base` lleva dentro, si la lleva.
fn with_own<'a>(painter: Painter<'a>, base: &'a Samples<'a>) -> Painter<'a> {
    match &base.alpha {
        Some((a, true)) => painter.with_alpha(Alpha::Bytes(a), Blend::Done),
        Some((a, false)) => painter.with_alpha(Alpha::Bytes(a), Blend::Straight),
        None if base.conv.key.is_some() => painter.with_alpha(Alpha::Key, Blend::Straight),
        None => painter,
    }
}

impl Rows {
    /// Pixels across and down.
    pub fn size(&self) -> (usize, usize) {
        (self.grid.x.spans.len(), self.grid.y.spans.len())
    }

    /// What tells its samples from any others, and the bytes that they take; and those of its mask.
    pub fn held(&self) -> impl Iterator<Item = (usize, usize)> {
        let mask = match &self.over {
            Over::Same(m, _) | Over::Crossed(m, ..) => Some(m),
            Over::Nothing | Over::Own => None,
        };
        [Some(&self.samples), mask].into_iter().flatten().map(|s| {
            let bytes = match &s.body {
                Body::Bytes(b) => b.len(),
                Body::Flate { .. } => 0,
            };
            (Arc::as_ptr(s) as usize, bytes)
        })
    }

    /// Whether the image may let something through where it is.
    pub fn sheer(&self) -> bool {
        !matches!(self.over, Over::Nothing)
    }

    /// The fraction of each column of pixels that lies on the image, and that of each row. The image
    /// lets nothing through, so the opacity of a pixel is that of its column times that of its row.
    pub fn covers(&self) -> (&[f64], &[f64]) {
        (&self.grid.x.cov, &self.grid.y.cov)
    }

    /// Rows `rows` of the pixels, into `out`: four values for each pixel, the colours as they are and
    /// not times the opacity.
    pub fn draw(&self, rows: Range<usize>, out: &mut [f32]) {
        let rows = rows.start.min(self.size().1)..rows.end.min(self.size().1);
        if !self.sheer() && self.add_up(rows.clone(), out) {
            return;
        }
        let p = Painter::laid(&self.samples, self.grid.clone(), self.fill);
        let p = match &self.over {
            Over::Nothing => p,
            Over::Own => with_own(p, &self.samples),
            Over::Same(m, blend) => p.with_alpha(Alpha::Mask(m), *blend),
            Over::Crossed(m, cuts, blend) => p.crossed(m, cuts.clone(), *blend),
        };
        let canvas = Canvas::part(&p, rows.start, out).straight(true);
        if !rows.is_empty() {
            let mut worker = p.worker(rows.clone());
            let mut tmp = Vec::new();
            for y in p.needs(rows) {
                worker.push(y, self.samples.row(y, &mut tmp), &mut |part| canvas.put(&part));
            }
            worker.finish(&mut |part| canvas.put(&part));
        }
        canvas.blank_rest();
    }
}

/// The largest pixmap, in pixels.
const MAX_OUTPUT: u64 = 1 << 27;

impl Image {
    /// Bytes of samples it keeps for the next time it is drawn: its own and those of its mask.
    pub fn kept(&self) -> usize {
        self.base.kept() + self.mask.as_ref().map_or(0, |m| m.layer.kept())
    }

    /// Reads the dictionary, the colour space and those of the mask. Nothing is decoded, but for the
    /// headers of a codestream when the dictionary lacks the size. `None` if it cannot be drawn.
    pub fn load(doc: &Document, stream: &Arc<Stream>, res: Option<&Dict>) -> Option<Image> {
        let mut base = Layer::load(doc, stream, res, None)?;
        let d = &stream.dict;
        let is_mask = matches!(base.role, Role::Stencil { .. });
        let mut mask = None;
        if !is_mask {
            let part = |key: &[u8], role: Role| match doc.resolve_key(d, key) {
                Object::Stream(s) => Layer::load(doc, &s, res, Some(role)).map(|l| (l, s)),
                _ => None,
            };
            if let Some((layer, s)) = part(b"SMask", Role::Opacity) {
                let matte = doc.key_nums(&s.dict, b"Matte").and_then(|m| base.to_rgb(&m));
                mask = Some(Mask { layer, blend: matte.map_or(Blend::Straight, Blend::Matte) });
                base.in_data = 0;
            } else if base.in_data == 0 {
                mask = part(b"Mask", Role::Stencil { inverted: false })
                    .map(|(layer, _)| Mask { layer, blend: Blend::Straight });
            }
        }
        Some(Image {
            width: base.width,
            height: base.height,
            is_mask,
            interpolate: doc.resolve_key(d, b"Interpolate").as_bool() == Some(true),
            has_alpha: mask.is_some() || base.in_data != 0 || base.has_key(),
            base,
            mask,
        })
    }

    /// What there is to decode of it, the samples and those of its mask, that can be done ahead; with
    /// the pixels of each.
    pub fn eager(&self, doc: &Document) -> impl Iterator<Item = (&Layer, u64)> {
        let layers = [Some(&self.base), self.mask.as_ref().map(|m| &m.layer)];
        layers.into_iter().flatten().filter_map(|l| Some((l, l.eager(doc)?)))
    }

    /// Whether it can leave any mark: one whose only colorant is None does not.
    pub fn marks(&self) -> bool {
        self.base.cs.as_ref().is_none_or(|c| c.marks())
    }

    /// An inline image. `dict` has the keys and names as written, short or long; `data` is what lies
    /// between ID and EI; named colour spaces are looked up in `res`.
    pub fn load_inline(doc: &Document, dict: &Dict, data: &[u8], res: Option<&Dict>) -> Option<Image> {
        const KEYS: [(&[u8], &[u8]); 9] = [
            (b"BPC", b"BitsPerComponent"),
            (b"CS", b"ColorSpace"),
            (b"D", b"Decode"),
            (b"DP", b"DecodeParms"),
            (b"F", b"Filter"),
            (b"H", b"Height"),
            (b"IM", b"ImageMask"),
            (b"I", b"Interpolate"),
            (b"W", b"Width"),
        ];
        // The short names of the spaces mean what they do here, whatever the resources call so.
        let long = |o: &Object| match o.as_name() {
            Some(b"G") => Object::Name(Name::new(b"DeviceGray")),
            Some(b"RGB") => Object::Name(Name::new(b"DeviceRGB")),
            Some(b"CMYK") => Object::Name(Name::new(b"DeviceCMYK")),
            _ => o.clone(),
        };
        let mut full = Dict::new();
        for (k, v) in dict.iter() {
            let spaces = match v {
                _ if !matches!(k.as_bytes(), b"CS" | b"ColorSpace") => None,
                Object::Array(a) => Some(Object::Array(Arc::new(a.iter().map(long).collect()))),
                o => Some(long(o)),
            };
            let v = spaces.as_ref().unwrap_or(v);
            match KEYS.iter().find(|(short, _)| *short == k.as_bytes()) {
                Some((_, long)) if dict.contains(long) => {}
                Some((_, long)) => full.insert(long, v.clone()),
                None => full.insert(k.as_bytes(), v.clone()),
            }
        }
        // Object number 0: these data are never encrypted on their own.
        let id = ObjRef { num: 0, generation: 0 };
        let stream = Stream { dict: full, data: StreamData::Owned(Arc::from(data)), id };
        Image::load(doc, &Arc::new(stream), res)
    }

    /// Draws the rectangle `src = [x0, y0, x1, y1]` of the image as `w` × `h` pixels, each the exact
    /// average of the image over its footprint. The rectangle is in samples, from the top left corner of
    /// the first one, x to the right and y down, and may lie partly or wholly outside the image, where
    /// there is nothing. `fill` is the colour for stencils. `None` if the image cannot be decoded, if
    /// the rectangle or the size make no sense, or when `deadline` passes.
    pub fn render(
        &self,
        doc: &Document,
        src: [f64; 4],
        w: u32,
        h: u32,
        fill: [f32; 3],
        deadline: Option<Instant>,
    ) -> Option<Pixmap> {
        match self.draw(doc, src, w, h, fill, false, false, deadline)? {
            Straight::Pixels(p) => Some(p),
            Straight::Rows(_) => None,
        }
    }

    /// [`Image::render`] with the colour of each pixel as it is, and not times its opacity: what
    /// [`h1_core::simd::unpremultiply`] makes of those pixels, made as they are drawn.
    ///
    /// With `by_rows`, an image that has every sample in memory, and those of its mask, is given as it
    /// is, to draw the pixels as they are needed: by many threads at once, and with those of the
    /// other images of the page. Not one whose samples take much more room than its pixels would.
    #[allow(clippy::too_many_arguments)]
    pub fn render_straight(
        &self,
        doc: &Document,
        src: [f64; 4],
        w: u32,
        h: u32,
        fill: [f32; 3],
        by_rows: bool,
        deadline: Option<Instant>,
    ) -> Option<Straight> {
        self.draw(doc, src, w, h, fill, true, by_rows, deadline)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        doc: &Document,
        src: [f64; 4],
        w: u32,
        h: u32,
        fill: [f32; 3],
        straight: bool,
        by_rows: bool,
        deadline: Option<Instant>,
    ) -> Option<Straight> {
        let [x0, y0, x1, y1] = src;
        let sane = src.iter().all(|v| v.abs() < 1e15) && x0 < x1 && y0 < y1;
        if !sane || w == 0 || h == 0 || w as u64 * h as u64 > MAX_OUTPUT || expired(deadline) {
            return None;
        }
        let len = w as usize * h as usize * 4;
        if x1 <= 0.0 || y1 <= 0.0 || x0 >= self.width as f64 || y0 >= self.height as f64 {
            return Some(Straight::Pixels(Pixmap { width: w, height: h, data: zeros(len)? }));
        }

        // The same rectangle in samples of a layer, and how many of them go into a pixel.
        let size = [self.width as f64, self.height as f64];
        let inside = |s: &Samples<'_>| {
            let k = [s.extent[0] / size[0], s.extent[1] / size[1]];
            [x0 * k[0], y0 * k[1], x1 * k[0], y1 * k[1]]
        };
        let scale = |l: &Layer| {
            let k = [l.width as f64 / size[0], l.height as f64 / size[1]];
            ((x1 - x0) * k[0] / w as f64).min((y1 - y0) * k[1] / h as f64)
        };
        let p_samples = h1_core::prof!("image.samples");
        let access = self.base.samples(doc, scale(&self.base), deadline)?;
        let base = access.samples();
        let mask = self.mask.as_ref().and_then(|m| Some((m.layer.samples(doc, scale(&m.layer), deadline)?, m.blend)));
        drop(p_samples);
        let _p = h1_core::prof!("image.paint");
        if expired(deadline) {
            return None;
        }

        let rect = inside(base);
        let few = |s: &Samples<'_>| matches!(&s.body, Body::Bytes(b) if b.len() < WAITING.max(len * std::mem::size_of::<f32>()));
        if by_rows
            && let Access::Kept(kept) = &access
            && kept.role == Role::Colour
            && few(kept)
        {
            let painter = Painter::new(kept, rect, w, h, fill);
            let grid = painter.grid();
            let over = match &mask {
                None if kept.alpha.is_none() && kept.conv.key.is_none() => Some(Over::Nothing),
                None => Some(Over::Own),
                Some((Access::Kept(m), blend)) if few(m) && m.same_grid(kept) => Some(Over::Same(m.clone(), *blend)),
                Some((Access::Kept(m), blend)) if few(m) && paint::can_cross(kept, m, w, h) => {
                    let cuts = painter.with_mask(m, rect, *blend).cuts();
                    cuts.map(|c| Over::Crossed(m.clone(), c, *blend))
                }
                Some(_) => None,
            };
            if let Some(over) = over {
                return Some(Straight::Rows(Rows { samples: kept.clone(), grid, fill, over }));
            }
        }
        let mut out = Pixmap { width: w, height: h, data: zeros(len)? };
        let painter = Painter::new(base, rect, w, h, fill);
        let mut late = None;
        let painter = match &mask {
            Some((m, blend)) => {
                let m = m.samples();
                let whole = matches!(m.body, Body::Bytes(_));
                if whole && m.same_grid(base) {
                    painter.with_alpha(Alpha::Mask(m), *blend)
                } else if whole && paint::can_cross(base, m, w, h) {
                    painter.with_mask(m, rect, *blend)
                } else {
                    // Too much to match sample by sample: the average colour times the average opacity.
                    late = Some(m);
                    painter
                }
            }
            None => with_own(painter, base),
        };
        // With an opacity still to come, the colours wait for it.
        paint_as(&painter, base, &mut out.data, straight && late.is_none(), deadline)?;
        if let Some(m) = late {
            let mut opacity = zeros(len)?;
            let shade = Painter::new(m, inside(m), w, h, fill).opacity();
            paint(&shade, m, &mut opacity, deadline)?;
            let px = out.data.as_chunks_mut::<4>().0.iter_mut().zip(opacity.as_chunks::<4>().0);
            for (i, (o, a)) in px.enumerate() {
                let cov = shade.coverage(i % w as usize, i / w as usize) as f32;
                let a = if cov > 0.0 { (a[3] / cov).min(1.0) } else { 0.0 };
                *o = o.map(|v| v * a);
            }
            if straight {
                h1_core::simd::unpremultiply(&mut out.data);
            }
        }
        Some(Straight::Pixels(out))
    }
}

/// `len` zeros, if there is memory for them, asked for as zeros: memory that comes clean from the system
/// is not written again to make it so.
fn zeros(len: usize) -> Option<Vec<f32>> {
    let layout = std::alloc::Layout::array::<f32>(len).ok()?;
    if layout.size() == 0 {
        return Some(Vec::new());
    }
    // SAFETY: the layout has a size; the block is that of a `Vec<f32>` of `len` values, all of them
    // written, since every byte at zero is the value zero; and the vector is the only owner of it.
    unsafe {
        let at = std::alloc::alloc_zeroed(layout).cast::<f32>();
        (!at.is_null()).then(|| Vec::from_raw_parts(at, len, len))
    }
}

/// Runs the rows of `s` through the painter.
fn paint(p: &Painter<'_>, s: &Samples<'_>, out: &mut [f32], deadline: Option<Instant>) -> Option<()> {
    paint_as(p, s, out, false, deadline)
}

/// Runs the rows of `s` through the painter, for pixels premultiplied or `straight`.
fn paint_as(p: &Painter<'_>, s: &Samples<'_>, out: &mut [f32], straight: bool, deadline: Option<Instant>) -> Option<()> {
    let canvas = Canvas::new(p, out).straight(straight);
    if p.rows().is_empty() {
        return Some(());
    }
    if let Body::Flate { data, predictor } = &s.body {
        return stream::run(p, s, data, predictor, &canvas, stream::Cuts::new(h1_core::sys::abreast()), deadline);
    }
    // Bands of output rows, each with the rows of samples that it needs.
    let h = p.size().1;
    let bands = if p.work() < 1 << 17 { 1 } else { h.min(4 * pool().threads()) };
    let stop = AtomicBool::new(false);
    pool().run(bands, |b| {
        let cells = b * h / bands..(b + 1) * h / bands;
        let mut worker = p.worker(cells.clone());
        let mut tmp = Vec::new();
        for y in p.needs(cells) {
            if stop.load(Ordering::Relaxed) || expired(deadline) {
                stop.store(true, Ordering::Relaxed);
                return;
            }
            worker.push(y, s.row(y, &mut tmp), &mut |part| canvas.put(&part));
        }
        worker.finish(&mut |part| canvas.put(&part));
    });
    (!stop.into_inner()).then_some(())
}

#[cfg(test)]
mod tests;
