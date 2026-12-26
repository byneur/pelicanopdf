//! Rows of pixels of an image that lets nothing through, as weighted sums of the samples under them:
//! first of whole columns, which vectorises well, and then along the row.

use crate::convert::{Format, Linear, Scratch};
use crate::reduce::{Axis, Grid, Row};
use crate::source::Samples;

/// Buffers for the sums, kept from one row to the next.
#[derive(Default)]
pub struct Columns {
    scratch: Scratch,
    /// Whole rows added up, and how many can still be.
    whole: Vec<u16>,
    cols: Vec<f32>,
    /// The last row of samples that had to go through a colour space, which is dear: which one. The
    /// row of pixels after it often begins with it.
    dear: Option<u32>,
    deep: Vec<u16>,
}

impl Columns {
    /// Row `j` of the pixels, straight RGBA. `false` if there is nothing to add.
    pub fn row(&mut self, base: &Samples<'_>, g: &Grid, j: usize, px: &mut [f32]) -> bool {
        let conv = &base.conv;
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
        let Columns { scratch, whole, cols, dear, deep } = self;
        cols.resize(len, 0.0);
        let mut tmp = Vec::new();
        let mut pending = 0;
        for k in 0..s.n {
            let y = s.i + k;
            let w = if k == 0 { s.w0 } else if k + 1 == s.n { s.w1 } else { 1.0 } as f32;
            if *dear == Some(y) {
                add(cols, &deep[..len], w, k == 0);
                continue;
            }
            let row = match conv.row(base.row(y, &mut tmp), xa, xb, scratch) {
                Row::U8(row) => &row[..len],
                Row::U16(row) => {
                    *dear = None;
                    deep.clear();
                    deep.extend_from_slice(&row[..len]);
                    *dear = Some(y);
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
        let ycov = g.y.cov[j];
        match nc {
            1 => along::<1>(&g.x, cols, &l, area, ycov, px),
            _ => along::<3>(&g.x, cols, &l, area, ycov, px),
        }
        true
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
