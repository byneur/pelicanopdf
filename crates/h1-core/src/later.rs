// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Shapes left for later: what to fill is written down, and the shape is worked out when it is
//! needed, by whichever thread needs it. The thread that reads a page has nobody to share its work
//! with, and turning outlines into a shape is most of what letters cost it.

use std::sync::Arc;

use crate::geom::{IRect, Matrix, Rect};
use crate::path::Path;
use crate::raster::{FARTHEST, FillRule, Raster, Shape, Stamp};
use crate::stroke::{Side, StrokeStyle, reach, stroke_into, swell_into};

/// Pixels added around the box of the outlines for [`Later::bounds`]: the points of a curve are
/// worked out from those of its box, and may come out a hair beyond them.
const SLACK: f64 = 2.0;
/// Lo que puede salirse una curva de la caja de sus puntos al echar las cuentas, y mucho más.
const HAIR: f64 = 1.0 / 64.0;
/// Las letras que se juntan como mucho (véase [`Later::join`]): entre los hilos se reparten líneas.
const MOST_JOINED: usize = 128;

/// Outlines to fill as one shape, each with the matrix that takes it to the device.
pub struct Later {
    lim: IRect,
    rule: FillRule,
    parts: Vec<(Arc<Path>, Matrix)>,
    /// The pen the parts are stroked with, if they are not filled, and what takes to the device
    /// what it strokes: the matrix of each part takes it to where the pen is.
    pen: Option<(StrokeStyle, Matrix)>,
    /// De cada parte, si además de trazarse se rellena, el lado por el que queda lo de fuera según
    /// se recorre donde está el plumín.
    sides: Vec<Side>,
    /// Si no comparte borde con nada, como las letras y los trazos (véase [`Shape::lone`]).
    lone: bool,
    /// A box that holds the points of them all, on the device: x0, y0, x1, y1.
    hull: [f64; 4],
    /// About how many bytes the shape will be.
    bytes: usize,
}

impl Later {
    /// A shape of the pixels of `lim`, with nothing in it yet.
    pub fn new(lim: IRect, rule: FillRule) -> Later {
        Later { lim, rule, parts: Vec::new(), pen: None, sides: Vec::new(), lone: true, hull: [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], bytes: size_of::<Shape>() }
    }

    /// El relleno de `path`, que puede compartir borde con otras figuras.
    pub fn fill(lim: IRect, path: Path, rule: FillRule, m: Matrix) -> Later {
        let b = m.transform_rect(&path.bounds());
        // Lo que no se puede medir puede estar en cualquier parte.
        let known = [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite());
        let b = if known { b } else { Rect::new(lim.x0 as f64, lim.y0 as f64, lim.x1 as f64, lim.y1 as f64) };
        let mut later = Later::new(lim, rule);
        later.lone = false;
        later.add(Arc::new(path), m, &b);
        later
    }

    /// El trazo de `path` con un plumín que no hace rayas: son las que obligan a contar, y a veces
    /// a aclarar el color, antes de seguir.
    pub fn stroke(lim: IRect, path: Path, style: StrokeStyle, m: Matrix) -> Later {
        debug_assert!(style.dash.is_empty());
        let b = m.transform_rect(&path.bounds());
        let grow = reach(&style, &m);
        let b = Rect::new(b.x0 - grow, b.y0 - grow, b.x1 + grow, b.y1 + grow);
        // Lo que no se puede medir puede estar en cualquier parte.
        let known = [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite());
        let b = if known { b } else { Rect::new(lim.x0 as f64, lim.y0 as f64, lim.x1 as f64, lim.y1 as f64) };
        let mut later = Later::new(lim, FillRule::NonZero);
        later.lone = false;
        later.pen = Some((style, m));
        later.add(Arc::new(path), Matrix::IDENTITY, &b);
        // Tiene dos lados.
        later.bytes = later.bytes.saturating_mul(2);
        later
    }

    /// El trazo de todas las partes de `of`, unas letras cuya matriz las lleva a donde está el
    /// plumín, que `m` lleva a la página. Las cajas con las que se añadieron, y `lim`, son las de
    /// la página.
    pub fn strokes(mut of: Later, style: StrokeStyle, m: Matrix) -> Later {
        debug_assert!(style.dash.is_empty() && of.pen.is_none());
        let grow = reach(&style, &m);
        let h = of.hull;
        of.hull = [h[0] - grow, h[1] - grow, h[2] + grow, h[3] + grow];
        if !of.hull.iter().all(|v| v.is_finite()) {
            of.hull = [of.lim.x0 as f64, of.lim.y0 as f64, of.lim.x1 as f64, of.lim.y1 as f64];
        }
        of.pen = Some((style, m));
        of.bytes = of.bytes.saturating_mul(2);
        of
    }

    /// Como [`Later::strokes`], pero de las letras rellenas además de trazadas: lo que cubren entre
    /// las dos cosas. `sides` es lo que dice [`crate::stroke::outside`] de cada una, sin su matriz.
    pub fn swells(of: Later, sides: Vec<Side>, style: StrokeStyle, m: Matrix) -> Later {
        debug_assert!(of.rule == FillRule::NonZero && sides.len() == of.parts.len());
        let mut later = Later::strokes(of, style, m);
        // Las que su matriz da la vuelta se recorren al revés.
        let turned = |(s, (_, m)): (Side, &(Arc<Path>, Matrix))| if m.det() < 0.0 { s.other() } else { s };
        later.sides = sides.into_iter().zip(&later.parts).map(turned).collect();
        later
    }

    /// Todas las partes en un solo contorno, donde las lleva su matriz.
    pub fn joined(&self) -> Path {
        let mut all = Path::new();
        for (path, m) in &self.parts {
            all.append(path, m);
        }
        all
    }

    /// Lo que hay que pintar.
    pub fn parts(&self) -> &[(Arc<Path>, Matrix)] {
        &self.parts
    }

    /// Los píxeles entre los que ha de quedarse.
    pub fn lim(&self) -> IRect {
        self.lim
    }

    /// Dónde cae en la página el origen de la parte `i`.
    pub fn origin(&self, i: usize) -> (f64, f64) {
        let m = &self.parts[i].1;
        match &self.pen {
            None => (m.e, m.f),
            Some((_, to)) => {
                let p = to.apply(m.e, m.f);
                (p.x, p.y)
            }
        }
    }

    /// Lo que hace que dos partes de la misma letra sean iguales salvo por el sitio: por dónde
    /// pasa la letra, y el número de su plumín entre los `pens` vistos.
    pub fn form(&self, i: usize, pens: &mut Vec<(StrokeStyle, Matrix)>) -> [u64; 6] {
        let (path, m) = &self.parts[i];
        let pen = match &self.pen {
            None => 0,
            Some((s, to)) => {
                let same = |p: &(StrokeStyle, Matrix)| {
                    let (a, b) = (&p.0, &p.1);
                    (a.width, a.cap, a.join, a.miter_limit) == (s.width, s.cap, s.join, s.miter_limit) && [b.a, b.b, b.c, b.d] == [to.a, to.b, to.c, to.d]
                };
                match pens.iter().rposition(same) {
                    Some(k) => k + 1,
                    None => {
                        pens.push((s.clone(), *to));
                        pens.len()
                    }
                }
            }
        };
        [Arc::as_ptr(path) as usize as u64, m.a.to_bits(), m.b.to_bits(), m.c.to_bits(), m.d.to_bits(), (pen as u64) << 1 | !self.sides.is_empty() as u64]
    }

    /// Si sus partes pueden hacerse como sellos sin gastar en lo que no se ve: `room` es lo que
    /// hay alrededor de la página que puede perderse.
    pub fn stamps(&self, room: IRect) -> bool {
        let h = &self.hull;
        self.lone
            && self.rule == FillRule::NonZero
            && h[0] >= room.x0 as f64
            && h[1] >= room.y0 as f64
            && h[2] <= room.x1 as f64
            && h[3] <= room.y1 as f64
            && (0..self.parts.len()).all(|i| {
                let (x, y) = self.origin(i);
                x.abs() < FARTHEST && y.abs() < FARTHEST
            })
    }

    /// El sello de la parte `i`.
    pub fn stamp(&self, i: usize, r: &mut Raster) -> Option<Stamp> {
        let (path, m) = &self.parts[i];
        let still = |m: &Matrix| Matrix::new(m.a, m.b, m.c, m.d, 0.0, 0.0);
        r.begin_stamp();
        match &self.pen {
            None => path.fill_into(&still(m), r),
            Some((pen, to)) => {
                let mut one = Path::new();
                one.append(path, &still(m));
                match self.sides.get(i) {
                    Some(&side) => swell_into(&one, pen, &still(to), side, r),
                    None => _ = stroke_into(&one, pen, &still(to), r),
                }
            }
        }
        r.finish_stamp()
    }

    /// Adds an outline. `b` is a box that holds its points once `m` has taken them to the device.
    pub fn add(&mut self, path: Arc<Path>, m: Matrix, b: &Rect) {
        let h = &mut self.hull;
        *h = [h[0].min(b.x0), h[1].min(b.y0), h[2].max(b.x1), h[3].max(b.y1)];
        // A curve is cut into more pieces the larger it is drawn: about as the root of its size.
        let size = (b.x1 - b.x0).max(b.y1 - b.y0);
        let pieces = 1.0 + 0.5 * if size > 0.0 { size.min(4096.0).sqrt() } else { 0.0 };
        self.bytes = self.bytes.saturating_add((path.pts.len() as f64 * 24.0 * pieces) as usize);
        self.parts.push((path, m));
    }

    /// Añade a estas letras las de `more`, si pintarlas a la vez da lo mismo que unas detrás de
    /// otras: si van en la misma línea y no comparten ni un píxel. Si no, las devuelve.
    pub fn join(&mut self, mut more: Later) -> Result<(), Later> {
        let plain = |l: &Later| l.pen.is_none() && l.sides.is_empty() && l.lone && l.rule == FillRule::NonZero;
        let (a, b) = (self.hull, more.hull);
        let apart = |left: f64, right: f64| (left + HAIR).ceil() <= (right - HAIR).floor();
        if !plain(self)
            || !plain(&more)
            || self.lim != more.lim
            || self.parts.len() + more.parts.len() > MOST_JOINED
            || !(apart(a[2], b[0]) || apart(b[2], a[0]))
        {
            return Err(more);
        }
        self.hull = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
        self.bytes = self.bytes.saturating_add(more.bytes);
        self.parts.append(&mut more.parts);
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Pixels that hold all the shape can touch: those of [`Shape::bounds`] once it is made, and
    /// maybe a few more.
    pub fn bounds(&self) -> IRect {
        let h = &self.hull;
        // Numbers too large for a pixel become the farthest one, and no number at all none.
        let b = IRect { x0: (h[0].floor() - SLACK) as i32, y0: (h[1].floor() - SLACK) as i32, x1: (h[2].ceil() + SLACK) as i32, y1: (h[3].ceil() + SLACK) as i32 };
        if h[0] <= h[2] && h[1] <= h[3] { b.intersect(&self.lim) } else { IRect::EMPTY }
    }

    /// About how many bytes the shape will be.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Has `r` hold the outlines: what filling each of them into it, one after another, leaves.
    pub fn feed(&self, r: &mut Raster) {
        r.begin(self.lim);
        for (i, (path, m)) in self.parts.iter().enumerate() {
            match &self.pen {
                None => path.fill_into(m, r),
                Some((pen, to)) if !self.sides.is_empty() => {
                    let mut one = Path::new();
                    one.append(path, m);
                    swell_into(&one, pen, to, self.sides[i], r);
                }
                Some((pen, to)) => {
                    let tint = if *m == Matrix::IDENTITY {
                        stroke_into(path, pen, to, r)
                    } else {
                        let mut one = Path::new();
                        one.append(path, m);
                        stroke_into(&one, pen, to, r)
                    };
                    debug_assert!(tint == 1.0);
                }
            }
        }
    }

    /// The shape, or `None` when nothing would be painted. The same whoever makes it.
    pub fn make(&self, r: &mut Raster) -> Option<Shape> {
        self.feed(r);
        let mut shape = r.finish_shape(self.rule)?;
        shape.lone = self.lone;
        Some(shape)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random numbers (xorshift).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// An outline about the unit square: of lines and curves, or of lines alone.
    fn blob(rng: &mut Rng, curves: bool) -> Path {
        let mut p = Path::new();
        let mut at = || (rng.next() * 1.4 - 0.2, rng.next() * 1.4 - 0.2);
        for _ in 0..1 + (at().0.abs() * 3.0) as usize {
            let (x, y) = at();
            p.move_to(x, y);
            for k in 0..3 + (at().1.abs() * 6.0) as usize {
                let ((a, b), (c, d), (e, f)) = (at(), at(), at());
                match if curves { k % 3 } else { 0 } {
                    0 => p.line_to(a, b),
                    1 => p.quad_to(a, b, c, d),
                    _ => p.cubic_to(a, b, c, d, e, f),
                }
            }
            p.close();
        }
        p
    }

    fn rows(s: &Shape) -> Vec<(i32, i32, i32, u32)> {
        let b = s.bounds();
        let cov = s.rows(&mut crate::raster::Scratch::default(), b.y0, b.y1);
        let mut out = Vec::new();
        for y in b.y0..b.y1 {
            for x in b.x0..b.x1 {
                let v = cov.at(x, y);
                if v != 0.0 {
                    out.push((b.x0, x, y, v.to_bits()));
                }
            }
        }
        out
    }

    #[test]
    fn a_shape_made_later_is_the_one_made_at_once_and_within_the_bounds_told() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let (mut at_once, mut later_on) = (Raster::new(), Raster::new());
        let (mut some, mut none, mut whole) = (0, 0, 0);
        for case in 0..4000 {
            let lim = IRect { x0: (rng.next() * 20.0) as i32, y0: (rng.next() * 20.0) as i32, x1: 40 + (rng.next() * 60.0) as i32, y1: 40 + (rng.next() * 60.0) as i32 };
            let rule = if case % 5 == 0 { FillRule::EvenOdd } else { FillRule::NonZero };
            let mut later = Later::new(lim, rule);
            at_once.begin(lim);
            // Upright outlines of lines alone reach the sides of their box.
            let boxy = case % 4 == 1 && case % 3 != 0;
            let mut hull = Rect::EMPTY;
            for _ in 0..1 + (rng.next() * 6.0) as usize {
                let path = Arc::new(blob(&mut rng, !boxy));
                // Letters of every size, some of them out of sight, some turned.
                let s = if case % 7 == 0 { 0.3 + rng.next() * 3.0 } else { 2.0 + rng.next() * 40.0 };
                let (turn, lean) = if case % 3 == 0 { (rng.next() - 0.5, rng.next() - 0.5) } else { (0.0, 0.0) };
                let m = if boxy {
                    // Small and in the middle: within every limit.
                    let s = 2.0 + rng.next() * 6.0;
                    Matrix::new(s, 0.0, 0.0, -s, 22.0 + rng.next() * 6.0, 32.0 + rng.next() * 6.0)
                } else {
                    Matrix::new(s, turn * s, lean * s, -s, rng.next() * 140.0 - 20.0, rng.next() * 140.0 - 20.0)
                };
                path.fill_into(&m, &mut at_once);
                let b = m.transform_rect(&path.bounds());
                hull = Rect::new(hull.x0.min(b.x0), hull.y0.min(b.y0), hull.x1.max(b.x1), hull.y1.max(b.y1));
                later.add(path.clone(), m, &b);
            }
            let want = at_once.finish_shape(rule);
            // The rasteriser that makes it has been used for other shapes before.
            let got = later.make(&mut later_on);
            let told = later.bounds();
            match (&want, &got) {
                (None, None) => none += 1,
                (Some(a), Some(b)) => {
                    some += 1;
                    let (ba, bb) = (a.bounds(), b.bounds());
                    assert_eq!((ba.x0, ba.y0, ba.x1, ba.y1), (bb.x0, bb.y0, bb.x1, bb.y1), "case {case}");
                    assert_eq!(a.bytes(), b.bytes(), "case {case}");
                    assert_eq!(a.as_rect().map(|r| r.map(f64::to_bits)), b.as_rect().map(|r| r.map(f64::to_bits)), "case {case}");
                    assert_eq!(rows(a), rows(b), "case {case}");
                    assert!(told.x0 <= bb.x0 && told.y0 <= bb.y0 && told.x1 >= bb.x1 && told.y1 >= bb.y1, "case {case}: {bb:?} is not within {told:?}");
                    assert!(told.x0 >= lim.x0 && told.y0 >= lim.y0 && told.x1 <= lim.x1 && told.y1 <= lim.y1, "case {case}");
                    // With all of it in sight the bounds told are those of the shape, and the slack.
                    if boxy && hull.x0 >= lim.x0 as f64 && hull.y0 >= lim.y0 as f64 && hull.x1 <= lim.x1 as f64 && hull.y1 <= lim.y1 as f64 {
                        whole += 1;
                        let spare = SLACK as i32 + 1;
                        assert!(told.x0 >= bb.x0 - spare && told.y0 >= bb.y0 - spare && told.x1 <= bb.x1 + spare && told.y1 <= bb.y1 + spare, "case {case}: {told:?} for {bb:?}");
                    }
                }
                _ => panic!("case {case}: one is a shape and the other is not"),
            }
        }
        // Every kind turns up.
        assert!(some > 2000 && none > 20 && whole > 100, "{some} shapes, {none} empty, {whole} in sight");
    }

    /// Unas letras puestas con sellos cubren lo mismo que hechas todas a la vez, rellenas o con
    /// plumín, sueltas o encima unas de otras, y vistas de una vez o por franjas.
    #[test]
    fn los_sellos_cubren_lo_que_las_letras() {
        use crate::raster::{Place, Scratch, stamped_rows};
        let mut rng = Rng(0x5e11_0500_1234_4321);
        let lim = IRect { x0: 0, y0: 0, x1: 200, y1: 120 };
        let (mut r, mut other, mut ws) = (Raster::new(), Raster::new(), Scratch::default());
        let (mut shared, mut lit) = (0, 0);
        for case in 0..600 {
            let letters: Vec<_> = (0..3).map(|_| Arc::new(blob(&mut rng, case % 3 != 0))).collect();
            let to = if case % 2 == 0 { Matrix::IDENTITY } else { Matrix::new(1.5, 0.2, -0.1, 1.2, 3.0, 2.0) };
            let s = 3.0 + rng.next() * 20.0;
            let mut later = Later::new(lim, FillRule::NonZero);
            for k in 0..1 + case % 7 {
                let path = &letters[k % 3];
                let m = Matrix::new(s, 0.0, 0.0, -s, 30.0 + rng.next() * 70.0, 35.0 + rng.next() * 25.0);
                later.add(path.clone(), m, &m.then(&to).transform_rect(&path.bounds()));
            }
            if case % 2 == 1 {
                later = Later::strokes(later, StrokeStyle { width: 0.3 + rng.next() * 3.0, ..StrokeStyle::default() }, to);
            }
            assert!(later.stamps(IRect { x0: -200, y0: -120, x1: 400, y1: 240 }), "{case}");
            let mut pens = Vec::new();
            let (mut forms, mut stamps, mut places) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..later.parts().len() {
                let f = later.form(i, &mut pens);
                let id = forms.iter().position(|g| *g == f).unwrap_or_else(|| {
                    forms.push(f);
                    stamps.push(later.stamp(i, &mut other));
                    forms.len() - 1
                });
                let (x, y) = later.origin(i);
                places.push(Place::at(id as u32, x, y));
            }
            shared += places.len() - forms.len();
            let whole = later.make(&mut r).unwrap();
            let want = whole.rows(&mut Scratch::default(), lim.y0, lim.y1);
            let boxes = places.iter().map(|p| p.bounds(stamps[p.stamp as usize].as_ref().unwrap()));
            let clip = boxes.reduce(|a, b| IRect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) }).unwrap();
            let mut y = lim.y0;
            while y < lim.y1 {
                let end = (y + 1 + (rng.next() * 40.0) as i32).min(lim.y1);
                stamped_rows(&stamps, &places, clip, &mut ws, y, end, |got| {
                    for y in y..end {
                        for x in lim.x0..lim.x1 {
                            let (a, b) = (want.at(x, y), got.at(x, y));
                            assert!((a - b).abs() < 2e-3, "{case}: {a} y {b} en {x}, {y}");
                            lit += (a > 0.0) as usize;
                        }
                    }
                });
                y = end;
            }
        }
        assert!(shared > 300 && lit > 100_000, "{shared} {lit}");
    }

    #[test]
    fn un_trazo_para_luego_es_el_de_ahora_y_no_se_sale_de_lo_dicho() {
        use crate::stroke::{Cap, Join};
        let mut rng = Rng(0x1357_9bdf_0246_8ace);
        let (mut now, mut then) = (Raster::new(), Raster::new());
        let (mut some, mut none) = (0, 0);
        for case in 0..3000 {
            let lim = IRect { x0: (rng.next() * 20.0) as i32, y0: (rng.next() * 20.0) as i32, x1: 40 + (rng.next() * 60.0) as i32, y1: 40 + (rng.next() * 60.0) as i32 };
            let path = blob(&mut rng, case % 3 != 0);
            let s = if case % 7 == 0 { 0.1 + rng.next() * 2.0 } else { 2.0 + rng.next() * 40.0 };
            let (turn, lean, flat) = if case % 2 == 0 { (rng.next() - 0.5, rng.next() - 0.5, 0.05 + rng.next()) } else { (0.0, 0.0, 1.0) };
            let m = Matrix::new(s, turn * s, lean * s, -s * flat, rng.next() * 140.0 - 20.0, rng.next() * 140.0 - 20.0);
            let style = StrokeStyle {
                // Sin ancho, finos, y tan gordos que tapan todo.
                width: match case % 5 { 0 => 0.0, 1 => 10.0 * rng.next(), _ => 0.2 * rng.next() },
                cap: [Cap::Butt, Cap::Square, Cap::Round][case % 3],
                join: [Join::Miter, Join::Round, Join::Bevel, Join::Miter][case % 4],
                miter_limit: 1.0 + rng.next() * 20.0,
                ..StrokeStyle::default()
            };
            now.begin(lim);
            assert_eq!(stroke_into(&path, &style, &m, &mut now), 1.0);
            let want = now.finish_shape(FillRule::NonZero);
            let later = Later::stroke(lim, path, style, m);
            let (got, told) = (later.make(&mut then), later.bounds());
            assert!(told.is_empty() || told.x0 >= lim.x0 && told.y0 >= lim.y0 && told.x1 <= lim.x1 && told.y1 <= lim.y1);
            match (&want, &got) {
                (None, None) => none += 1,
                (Some(a), Some(b)) => {
                    some += 1;
                    let bb = b.bounds();
                    assert!(told.x0 <= bb.x0 && told.y0 <= bb.y0 && told.x1 >= bb.x1 && told.y1 >= bb.y1, "{case}: {bb:?} fuera de {told:?}");
                    assert_eq!(rows(a), rows(b), "{case}");
                }
                _ => panic!("{case}"),
            }
        }
        assert!(some > 1000 && none > 20, "{some} {none}");
    }

    #[test]
    fn nothing_added_is_nothing() {
        let lim = IRect { x0: 0, y0: 0, x1: 50, y1: 50 };
        let later = Later::new(lim, FillRule::NonZero);
        assert!(later.is_empty());
        assert!(later.bounds().is_empty());
        assert!(later.make(&mut Raster::new()).is_none());
    }
}
