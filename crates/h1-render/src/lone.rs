//! Forms that paint one thing and no more. Writers wrap in a pattern each photograph, or each gradient
//! with some opacity; drawing them apart, to be laid on the page afterwards, takes buffers as large as the
//! page for what comes out the same painted in its place.

use std::sync::Arc;

use h1_core::geom::{IRect, Matrix, Rect};
use h1_core::object::Object;
use h1_core::raster::Scratch;

use super::{Blend, Cat, Form, GState, Interp, MAX_DEPTH, Mask, Res, Tiling, num};
use crate::content::ContentLexer;

/// Longest content looked into.
const MOST: usize = 1024;
/// Fewest pixels worth it.
const FEW: i64 = 1 << 12;

impl Interp<'_> {
    /// If `form` paints one thing, over whatever is there as it is: a rectangle that holds it, in the
    /// space of the form.
    pub(super) fn lone(&mut self, form: &Arc<Form>) -> Option<Rect> {
        if form.heavy.is_some() || form.content.len() > MOST {
            return None;
        }
        let res = form.resources.clone().or_else(|| self.res.clone());
        let outer = std::mem::replace(&mut self.res, res);
        let found = self.lone_in(&form.content);
        self.res = outer;
        found
    }

    fn lone_in(&mut self, content: &[u8]) -> Option<Rect> {
        let mut lx = ContentLexer::new(content);
        let (mut st, mut saved) = (Vec::new(), Vec::new());
        let mut m = Matrix::IDENTITY;
        let mut path: Option<Rect> = None;
        let mut found = None;
        while let Some(op) = lx.next_op(&mut st) {
            let arg = |i: usize| if st.len() >= i { num(&st[st.len() - i]) } else { f64::NAN };
            match op {
                b"q" => saved.push(m),
                b"Q" => m = saved.pop()?,
                b"ri" | b"i" => {}
                _ if found.is_some() => return None,
                b"cm" => m = Matrix::new(arg(6), arg(5), arg(4), arg(3), arg(2), arg(1)).then(&m),
                b"gs" => {
                    let Some(Object::Name(n)) = st.last() else { return None };
                    let Res::ExtG(g) = self.lookup(Cat::ExtGState, n) else { return None };
                    if g.blend.is_some_and(|b| b != Blend::Normal) {
                        return None;
                    }
                }
                b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" => {}
                b"re" if path.is_none() => {
                    let (x, y) = (arg(4), arg(3));
                    path = Some(m.transform_rect(&Rect::new(x, y, x + arg(2), y + arg(1))));
                }
                b"f" | b"F" | b"f*" => found = Some(path.take()?),
                b"Do" if path.is_none() => {
                    let Some(Object::Name(n)) = st.last() else { return None };
                    let Res::Image(s) = self.lookup(Cat::XObject, n) else { return None };
                    if s.dict.get(b"OC").is_some() {
                        return None;
                    }
                    found = Some(m.transform_rect(&Rect::new(0.0, 0.0, 1.0, 1.0)));
                }
                _ => return None,
            }
            st.clear();
        }
        found
    }

    /// Paints `cov` with a pattern one cell of which, that paints one thing, takes all of it: the
    /// thing itself, clipped. Gives the coverage back if the pattern is not so.
    pub(super) fn paint_cell(&mut self, t: &Tiling, cov: Mask, region: IRect) -> Option<Mask> {
        let gs = &self.t.gs;
        let area = region.width() as i64 * region.height() as i64;
        if t.paint_type == 2 || area < FEW || gs.smask.is_some() || self.t.canvas.in_knockout() || self.sink.is_some() {
            return Some(cov);
        }
        let form = &t.form;
        if self.depth >= MAX_DEPTH || self.active.contains(&form.key) {
            return Some(cov);
        }
        let Some(m) = self.only_cell(t, region) else { return Some(cov) };
        let b = form.bbox;
        let Some(inside) = self.lone(form) else { return Some(cov) };
        let (ex, ey) = (1e-6 * b.width(), 1e-6 * b.height());
        let inside = inside.x0 >= b.x0 - ex && inside.y0 >= b.y0 - ey && inside.x1 <= b.x1 + ex && inside.y1 <= b.y1 + ey;
        let clip = match cov {
            Mask::Cov(c) | Mask::Lone(c) => self.t.gs.clip.intersect(c),
            Mask::Shape(s) => self.t.gs.clip.intersect(s.rows(&mut Scratch::default(), region.y0, region.y1)),
        };
        let clip = clip.intersect_rect(region);
        if clip.is_empty() {
            return None;
        }
        let gs = GState::new(m, clip, &self.gray);
        let outer = std::mem::replace(&mut self.t.gs, gs);
        if !inside {
            self.clip_user_rect(&b);
        }
        if !self.reach().is_empty() {
            self.run_form(form);
        }
        self.t.gs = outer;
        None
    }

    /// Where the cell of `t` goes that has all of `region`, if one does.
    fn only_cell(&self, t: &Tiling, region: IRect) -> Option<Matrix> {
        let b = t.form.bbox;
        let pm = t.form.matrix.then(&self.base);
        if !pm.is_finite() || !pm.is_rectilinear() || !(b.width() > 0.0 && b.height() > 0.0) {
            return None;
        }
        let step = |s: f64, size: f64| if s.is_finite() && s != 0.0 { s.abs() } else { size };
        let (xs, ys) = (step(t.xstep, b.width()), step(t.ystep, b.height()));
        if xs < b.width() * (1.0 - 1e-9) || ys < b.height() * (1.0 - 1e-9) {
            return None;
        }
        let d = region.to_rect();
        const E: f64 = 1e-4;
        let r = pm.invert()?.transform_rect(&Rect::new(d.x0 + E, d.y0 + E, d.x1 - E, d.y1 - E));
        let (i, j) = (((r.x0 - b.x0) / xs).floor(), ((r.y0 - b.y0) / ys).floor());
        if !(i.is_finite() && j.is_finite()) || r.x1 > b.x0 + (i + 1.0) * xs || r.y1 > b.y0 + (j + 1.0) * ys {
            return None;
        }
        Some(Matrix::translate(i * xs, j * ys).then(&pm))
    }
}
