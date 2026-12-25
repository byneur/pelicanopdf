//! An upright image whose pixels are worked out a row at a time, when somebody asks for them.
//!
//! Four floats for each pixel of a page-sized image are hundreds of megabytes at a high zoom, and touching
//! that memory for the first time costs more than the resampling itself. Here only the samples are kept,
//! and each thread holds the last row it made: whoever paints in bands goes through the rows in order.
//! The sums are those of `Image::render`, so the pixels are the same.

use crate::paint::Painter;
use crate::reduce::Grid;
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
        Some(Lazy { id: NEXT.fetch_add(1, Ordering::Relaxed), base, grid, fill, solid })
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
                    self.make(j, &mut last.px);
                    last.id = self.id;
                    last.only = only;
                }
                last.j = j;
            }
            f(&last.px)
        })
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
