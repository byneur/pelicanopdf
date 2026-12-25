//! An upright image whose pixels are worked out a row at a time, when somebody asks for them.
//!
//! Four floats for each pixel of a page-sized image are hundreds of megabytes at a high zoom, and touching
//! that memory for the first time costs more than the resampling itself. Here only the samples are kept,
//! and each thread holds the last row it made: whoever paints in bands goes through the rows in order.
//! The sums are those of `Image::render`, so the pixels are the same.

use crate::convert::{Format, Linear, Scratch};
use crate::paint::Painter;
use crate::reduce::{Axis, Grid, Row};
use crate::source::{Body, Role, Samples};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Lazy {
    /// Tells it from the others in the rows that threads remember.
    id: u64,
    base: Arc<Samples<'static>>,
    grid: Arc<Grid>,
    fill: [f32; 3],
    /// Pixels that nothing is seen through.
    solid: (Range<usize>, Range<usize>),
    /// All the rows are there, to be added up as they are.
    plain: bool,
}

/// The last row a thread made.
#[derive(Default)]
struct Last {
    id: u64,
    /// The output row.
    j: usize,
    /// The only row of samples it was made of, if it was one and covers it all.
    only: Option<u32>,
    px: Vec<f32>,
    room: Room,
}

/// Buffers for the sums of a row, kept from one to the next.
#[derive(Default)]
struct Room {
    scratch: Scratch,
    /// The image that `scratch` was last used for.
    whose: u64,
    /// Whole rows added up, and how many can still be.
    whole: Vec<u16>,
    cols: Vec<f32>,
    /// The last row of samples that had to go through a colour space, which is dear: of which image,
    /// and which one. The row after it often begins with it.
    dear: (u64, u32),
    deep: Vec<u16>,
}

thread_local! {
    static LAST: RefCell<Last> = RefCell::default();
}

static NEXT: AtomicU64 = AtomicU64::new(1);

/// The least opacity that counts as whole.
const WHOLE: f64 = 1.0 - 1e-5;

/// The stretch of cells wholly on the image, which are always together.
fn whole(cov: &[f64]) -> Range<usize> {
    let Some(a) = cov.iter().position(|c| *c >= WHOLE) else { return 0..0 };
    let b = cov[a..].iter().position(|c| *c < WHOLE).map_or(cov.len(), |n| a + n);
    a..b
}

impl Lazy {
    /// `None` when the samples need more than being added up.
    pub(crate) fn new(base: Arc<Samples<'static>>, rect: [f64; 4], w: u32, h: u32, fill: [f32; 3]) -> Option<Lazy> {
        if !matches!(base.body, Body::Bytes(_)) || base.alpha.is_some() || base.conv.key.is_some() {
            return None;
        }
        let grid = Painter::new(&base, rect, w, h, fill).grid();
        let missing = grid.y.hi > base.rows() || base.rows() < base.height;
        let solid = match base.role {
            Role::Stencil { .. } => (0..0, 0..0),
            _ if missing => (0..0, 0..0),
            _ => (whole(&grid.x.cov), whole(&grid.y.cov)),
        };
        let plain = !missing && base.role == Role::Colour;
        Some(Lazy { id: NEXT.fetch_add(1, Ordering::Relaxed), base, grid, fill, solid, plain })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.grid.x.spans.len(), self.grid.y.spans.len())
    }

    /// Columns and rows of pixels that hide what is under them.
    pub fn solid(&self) -> (Range<usize>, Range<usize>) {
        self.solid.clone()
    }

    /// Which samples it keeps, and how many bytes they are.
    pub fn holds(&self) -> (usize, usize) {
        let n = if let Body::Bytes(b) = &self.base.body { b.len() } else { 0 };
        (Arc::as_ptr(&self.base) as usize, n)
    }

    /// Calls `f` with the pixels of row `j`, straight RGBA.
    pub fn row<R>(&self, j: usize, f: impl FnOnce(&[f32]) -> R) -> R {
        LAST.with(|last| {
            let mut last = last.borrow_mut();
            if last.id != self.id || last.j != j {
                let s = self.grid.y.spans[j];
                // Magnified, many rows in a run are made of the same samples.
                let only = (s.n == 1 && self.grid.y.cov[j] == 1.0).then_some(s.i);
                if last.id != self.id || only.is_none() || last.only != only {
                    // If this were to panic, what is left must not pass for a row.
                    last.id = 0;
                    let Last { px, room, .. } = &mut *last;
                    if !(self.plain && self.sum(j, px, room)) {
                        self.make(j, px);
                    }
                    last.id = self.id;
                    last.only = only;
                }
                last.j = j;
            }
            f(&last.px)
        })
    }

    /// The row as weighted sums of the samples under it: first of whole columns, which vectorises
    /// well, and then along the row. `false` if there is nothing to add.
    fn sum(&self, j: usize, px: &mut Vec<f32>, room: &mut Room) -> bool {
        let g = &*self.grid;
        let conv = &self.base.conv;
        let (nc, l, max) = match conv.format() {
            Format::One(l, max) => (1, l, max),
            Format::Three(l, max) => (3, l, max),
        };
        let s = g.y.spans[j];
        let (xa, xb) = (g.x.lo as usize, g.x.hi as usize);
        if s.n == 0 || xa >= xb {
            return false;
        }
        let len = (xb - xa) * nc;
        if room.whose != self.id {
            room.whose = self.id;
            room.scratch.forget();
        }
        let Room { scratch, whole, cols, dear, deep, .. } = room;
        cols.resize(len, 0.0);
        let mut tmp = Vec::new();
        let mut pending = 0;
        for k in 0..s.n {
            let y = s.i + k;
            let w = if k == 0 { s.w0 } else if k + 1 == s.n { s.w1 } else { 1.0 } as f32;
            if *dear == (self.id, y) {
                add(cols, &deep[..len], w, k == 0);
                continue;
            }
            let row = match conv.row(self.base.row(y, &mut tmp), xa, xb, scratch) {
                Row::U8(row) => &row[..len],
                Row::U16(row) => {
                    *dear = (0, 0);
                    deep.clear();
                    deep.extend_from_slice(&row[..len]);
                    *dear = (self.id, y);
                    add(cols, deep, w, k == 0);
                    continue;
                }
            };
            if s.n <= 4 || k == 0 || k + 1 == s.n {
                add(cols, row, w, k == 0);
                continue;
            }
            // Bytes with weight 1 are added up in 16 bits, twice as many at a time.
            if pending == 0 {
                whole.clear();
                whole.extend(row.iter().map(|&v| v as u16));
            } else {
                for (c, &v) in whole.iter_mut().zip(row) {
                    *c += v as u16;
                }
            }
            pending += 1;
            // 257 rows of 255 are all that fit.
            if pending == 257 || k + 2 == s.n {
                pending = 0;
                add(cols, whole, 1.0, false);
            }
        }
        let area = g.x.step * g.y.step * max;
        px.resize(self.size().0 * 4, 0.0);
        let ycov = g.y.cov[j];
        match nc {
            1 => along::<1>(&g.x, cols, &l, area, ycov, px),
            _ => along::<3>(&g.x, cols, &l, area, ycov, px),
        }
        true
    }

    fn make(&self, j: usize, px: &mut Vec<f32>) {
        px.clear();
        px.resize(self.size().0 * 4, 0.0);
        let p = Painter::over(&self.base, self.grid.clone(), self.fill);
        let mut worker = p.worker(j..j + 1);
        let mut tmp = Vec::new();
        for y in p.needs(j..j + 1) {
            worker.push(y, self.base.row(y, &mut tmp), &mut |part| p.finish(&part, px));
        }
        worker.finish(&mut |part| p.finish(&part, px));
        for p in px.as_chunks_mut::<4>().0 {
            let a = p[3];
            if a > 1e-6 {
                if a != 1.0 {
                    let k = 1.0 / a;
                    *p = [(p[0] * k).min(1.0), (p[1] * k).min(1.0), (p[2] * k).min(1.0), a.min(1.0)];
                }
            } else {
                *p = [0.0; 4];
            }
        }
    }
}

/// Adds a row, or begins with it.
fn add<T: Copy + Into<f32>>(cols: &mut [f32], row: &[T], w: f32, first: bool) {
    if first {
        for (c, &v) in cols.iter_mut().zip(row) {
            *c = w * v.into();
        }
    } else {
        for (c, &v) in cols.iter_mut().zip(row) {
            *c += w * v.into();
        }
    }
}

/// The pixels of a row from the sums of its columns.
fn along<const NC: usize>(x: &Axis, cols: &[f32], l: &Linear, area: f64, ycov: f64, px: &mut [f32]) {
    let cols = cols.as_chunks::<NC>().0;
    let lo: [f32; 3] = l.lo.map(|v| v as f32);
    let k: [f64; 3] = std::array::from_fn(|c| (l.hi[c] - l.lo[c]) / area);
    let k1: [f32; 3] = k.map(|v| v as f32);
    for ((o, s), &xcov) in px.as_chunks_mut::<4>().0.iter_mut().zip(&x.spans).zip(&x.cov) {
        let cov = xcov * ycov;
        if s.n == 0 || cov <= 1e-6 {
            *o = [0.0; 4];
            continue;
        }
        let cells = &cols[(s.i - x.lo) as usize..][..s.n as usize];
        let w0 = s.w0 as f32;
        let mut v = cells[0].map(|c| c * w0);
        if let [_, mid @ .., end] = cells {
            for m in mid {
                for c in 0..NC {
                    v[c] += m[c];
                }
            }
            let w1 = s.w1 as f32;
            for c in 0..NC {
                v[c] += w1 * end[c];
            }
        }
        // Straight: over the part of the pixel that lies on the image.
        let k = if cov == 1.0 { k1 } else { k.map(|k| (k / cov) as f32) };
        // One value goes between any two colours, not only greys.
        let c: [f32; 3] = std::array::from_fn(|c| (lo[c] + k[c] * v[if NC == 1 { 0 } else { c }]).clamp(0.0, 1.0));
        *o = [c[0], c[1], c[2], cov as f32];
    }
}
