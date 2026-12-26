//! Los píxeles de una capa, y en qué trozos de cada fila se ha escrito.
//!
//! De una página ampliada casi todo es papel. La capa apunta los trozos en los que alguien ha
//! pedido escribir, y limpiarla o pasarla a 8 bits cuesta lo que ocupa la tinta, no la página.
//! Los píxeles son privados de este módulo: no hay forma de escribir en ellos sin apuntarlo.

use h1_core::geom::IRect;
use std::ops::Range;

/// Píxeles de un trozo, el bit más pequeño que se apunta.
const PIECE: usize = 32;
/// Píxeles que apunta cada palabra.
const WORD: usize = PIECE * 64;

pub struct Layer {
    pub rect: IRect,
    pub w: usize,
    /// RGBA premultiplicado.
    px: Vec<f32>,
    /// Un bit por trozo, `step` palabras por fila: donde está a cero, los píxeles son todos cero.
    /// Con `step` a cero no se apunta nada y cualquiera puede estar escrito.
    marks: Vec<u64>,
    step: usize,
    pub isolated: bool,
    pub knockout: bool,
    /// Alpha contributed by the group's own elements (non-isolated groups
    /// that are not composited with plain Normal blending).
    pub ga: Option<Vec<f32>>,
    /// Initial backdrop of a non-isolated knockout group.
    pub backdrop: Option<Vec<f32>>,
}

/// Un tramo de una fila, con lo que la capa guarda de él.
pub(crate) struct Stretch<'a> {
    pub px: &'a mut [f32],
    pub ga: Option<&'a mut [f32]>,
    pub backdrop: Option<&'a [f32]>,
}

impl Layer {
    pub fn new(rect: IRect) -> Layer {
        let mut l = Layer::unmade(rect);
        l.make();
        l
    }

    /// Una capa sin píxeles todavía: los pone [`Layer::make`].
    pub(crate) fn unmade(rect: IRect) -> Layer {
        Layer { rect, w: rect.width().max(0) as usize, px: Vec::new(), marks: Vec::new(), step: 0, isolated: true, knockout: false, ga: None, backdrop: None }
    }

    /// Le da sus píxeles, a cero.
    pub(crate) fn make(&mut self) {
        self.px = vec![0.0; self.w * self.rect.height().max(0) as usize * 4];
        (self.marks, self.step) = (Vec::new(), 0);
    }

    /// La deja sobre `rect` y a cero, con la memoria que ya tenía, apuntando desde aquí.
    pub(crate) fn renew(&mut self, rect: IRect) {
        if self.step == 0 {
            self.px.clear();
        } else {
            for r in 0..self.marks.len() / self.step {
                let row = r * self.w * 4;
                let Layer { px, marks, step, w, .. } = self;
                runs(&marks[r * *step..(r + 1) * *step], *w, |at| px[row + at.start * 4..row + at.end * 4].fill(0.0));
            }
        }
        let rows = rect.height().max(0) as usize;
        self.rect = rect;
        self.w = rect.width().max(0) as usize;
        self.px.resize(self.w * rows * 4, 0.0);
        self.step = self.w.div_ceil(WORD).max(1);
        self.marks.clear();
        self.marks.resize(self.step * rows, 0);
    }

    /// Apunta los píxeles `a..b` de la fila `row`.
    #[inline(always)]
    fn mark(&mut self, row: usize, a: usize, b: usize) {
        if self.step == 0 || a >= b {
            return;
        }
        let (i, j) = (a / PIECE, (b - 1) / PIECE);
        let at = row * self.step;
        let (from, to) = (!0u64 << (i & 63), !0u64 >> (63 - (j & 63)));
        if i >> 6 == j >> 6 {
            self.marks[at + (i >> 6)] |= from & to;
        } else {
            self.marks[at + (i >> 6)] |= from;
            self.marks[at + (i >> 6) + 1..at + (j >> 6)].fill(!0);
            self.marks[at + (j >> 6)] |= to;
        }
    }

    /// Fila y columna de un punto de la capa.
    #[inline(always)]
    fn place(&self, x: i32, y: i32) -> (usize, usize) {
        ((y - self.rect.y0) as usize, (x - self.rect.x0) as usize)
    }

    /// Todos los píxeles, para leerlos.
    #[inline]
    pub fn px(&self) -> &[f32] {
        &self.px
    }

    /// Todos los píxeles, para escribir en cualquiera.
    pub(crate) fn px_mut(&mut self) -> &mut [f32] {
        self.step = 0;
        &mut self.px
    }

    /// Los `n` píxeles de la fila `y` desde `x`, para leerlos.
    #[inline(always)]
    pub(crate) fn seen(&self, x: i32, y: i32, n: usize) -> &[f32] {
        let (r, c) = self.place(x, y);
        let o = (r * self.w + c) * 4;
        &self.px[o..o + n * 4]
    }

    /// Los `n` píxeles de la fila `y` desde `x`, para escribir en ellos.
    #[inline(always)]
    pub(crate) fn span(&mut self, x: i32, y: i32, n: usize) -> &mut [f32] {
        let (r, c) = self.place(x, y);
        self.mark(r, c, c + n);
        let o = (r * self.w + c) * 4;
        &mut self.px[o..o + n * 4]
    }

    /// [`Layer::span`] con el alfa propio y el fondo de esos píxeles, si la capa los guarda.
    #[inline]
    pub(crate) fn stretch(&mut self, x: i32, y: i32, n: usize) -> Stretch<'_> {
        let (r, c) = self.place(x, y);
        self.mark(r, c, c + n);
        let o = r * self.w + c;
        Stretch {
            px: &mut self.px[o * 4..(o + n) * 4],
            ga: self.ga.as_mut().map(|g| &mut g[o..o + n]),
            backdrop: self.backdrop.as_ref().map(|b| &b[o * 4..(o + n) * 4]),
        }
    }

    /// El píxel de un punto, si es de la capa, y su alfa propio.
    #[inline(always)]
    pub(crate) fn dot(&mut self, x: i32, y: i32) -> Option<(&mut [f32; 4], Option<&mut f32>)> {
        let (r, c) = self.place(x, y);
        if c >= self.w {
            return None;
        }
        let at = r.checked_mul(self.w)? + c;
        let p = self.px.as_chunks_mut::<4>().0.get_mut(at)?;
        if self.step > 0 {
            self.marks[r * self.step + c / WORD] |= 1 << (c / PIECE & 63);
        }
        Some((p, self.ga.as_mut().and_then(|g| g.get_mut(at))))
    }

    /// Todos los píxeles de la capa, para escribir en las filas `ys` y en ninguna otra.
    pub(crate) fn rows(&mut self, ys: Range<i32>) -> &mut [f32] {
        for y in ys {
            self.mark((y - self.rect.y0) as usize, 0, self.w);
        }
        &mut self.px
    }

    #[inline]
    pub fn pixel(&self, x: i32, y: i32) -> [f32; 4] {
        let p = self.seen(x, y, 1);
        [p[0], p[1], p[2], p[3]]
    }

    /// Lo que ve detrás de sí, en `n` píxeles desde `x`, un grupo que empiece en esta capa.
    pub(crate) fn behind(&self, x: i32, y: i32, n: usize) -> &[f32] {
        match &self.backdrop {
            Some(b) if self.knockout => {
                let (r, c) = self.place(x, y);
                let o = (r * self.w + c) * 4;
                &b[o..o + n * 4]
            }
            _ => self.seen(x, y, n),
        }
    }

    /// Pone encima `front`, una capa del mismo sitio.
    pub(crate) fn lay(&mut self, front: &Layer) {
        debug_assert_eq!(self.rect, front.rect);
        for (r, y) in (self.rect.y0..self.rect.y1).enumerate() {
            let mut over = |at: Range<usize>| {
                let x = self.rect.x0 + at.start as i32;
                let src = front.seen(x, y, at.len());
                for (d, s) in self.span(x, y, at.len()).chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    let a = s[3];
                    if a >= 1.0 {
                        d.copy_from_slice(s);
                    } else if a > 0.0 {
                        let k = 1.0 - a;
                        for j in 0..4 {
                            d[j] = d[j] * k + s[j];
                        }
                    }
                }
            };
            match front.step {
                0 => over(0..front.w),
                step => runs(&front.marks[r * step..(r + 1) * step], front.w, over),
            }
        }
    }

    /// La capa sobre papel blanco, en RGB de 8 bits.
    pub(crate) fn rgb8(&self, out: &mut [u8]) {
        if self.step == 0 {
            return h1_core::simd::rgba_to_rgb8(&self.px, out);
        }
        if self.w == 0 {
            return;
        }
        let rows = self.px.chunks_exact(self.w * 4).zip(self.marks.chunks_exact(self.step));
        for ((px, marks), out) in rows.zip(out.chunks_exact_mut(self.w * 3)) {
            let mut done = 0;
            runs(marks, self.w, |at| {
                out[done * 3..at.start * 3].fill(255);
                h1_core::simd::rgba_to_rgb8(&px[at.start * 4..at.end * 4], &mut out[at.start * 3..at.end * 3]);
                done = at.end;
            });
            out[done * 3..].fill(255);
        }
    }
}

/// Los tramos seguidos de píxeles apuntados en una fila de `w`, de izquierda a derecha.
#[inline(always)]
fn runs(marks: &[u64], w: usize, mut with: impl FnMut(Range<usize>)) {
    let mut open: Option<usize> = None;
    for (k, &word) in marks.iter().enumerate() {
        let (mut left, mut bit) = (word, 0);
        while bit < 64 {
            // Ceros o unos seguidos desde `bit`, según haya o no un tramo abierto.
            let same = if open.is_some() { (!left).trailing_zeros() } else { left.trailing_zeros() };
            if same >= 64 - bit {
                break;
            }
            bit += same;
            left >>= same;
            let at = k * WORD + bit as usize * PIECE;
            match open.take() {
                Some(from) => with(from..at.min(w)),
                None => open = Some(at),
            }
        }
    }
    if let Some(from) = open {
        with(from..w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: &mut u64, n: usize) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 20) as usize % n
    }

    #[test]
    fn los_tramos_son_los_bits() {
        let mut s = 0x1234_5678_9abc_def1;
        for round in 0..4000 {
            let w = 1 + rng(&mut s, 3 * WORD);
            let mut marks = vec![0u64; w.div_ceil(WORD)];
            let pieces = w.div_ceil(PIECE);
            for i in 0..pieces {
                let on = match round % 4 {
                    0 => rng(&mut s, 2) == 0,
                    1 => rng(&mut s, 40) != 0,
                    2 => rng(&mut s, 40) == 0,
                    _ => round % 8 == 3,
                };
                marks[i / 64] |= (on as u64) << (i % 64);
            }
            let mut seen = vec![false; w];
            let mut last = None;
            runs(&marks, w, |r| {
                assert!(r.start < r.end && last.is_none_or(|l| l < r.start));
                last = Some(r.end);
                seen[r].fill(true);
            });
            for (x, &on) in seen.iter().enumerate() {
                assert_eq!(on, marks[x / WORD] >> (x / PIECE % 64) & 1 == 1, "{x} de {w}");
            }
        }
    }

    /// Una capa usada y vuelta a usar da lo mismo que una recién hecha, que no apunta nada.
    #[test]
    fn apuntar_no_cambia_el_dibujo() {
        let mut s = 0x9e37_79b9_7f4a_7c15;
        let mut used = Layer::unmade(IRect::EMPTY);
        for _ in 0..300 {
            let (w, h) = (1 + rng(&mut s, 5000), 1 + rng(&mut s, 9));
            let (x0, y0) = (rng(&mut s, 50) as i32 - 25, rng(&mut s, 50) as i32 - 25);
            let rect = IRect { x0, y0, x1: x0 + w as i32, y1: y0 + h as i32 };
            used.renew(rect);
            assert!(used.px.iter().all(|&v| v == 0.0));
            let mut new = Layer::new(rect);
            for _ in 0..rng(&mut s, 12) {
                let (a, y) = (rng(&mut s, w), y0 + rng(&mut s, h) as i32);
                let n = 1 + rng(&mut s, w - a);
                let x = x0 + a as i32;
                let v = rng(&mut s, 100) as f32 / 100.0;
                match rng(&mut s, 5) {
                    0 | 1 => [&mut used, &mut new].map(|l| l.span(x, y, n).fill(v)),
                    2 => [&mut used, &mut new].map(|l| l.stretch(x, y, n).px.fill(v)),
                    3 => [&mut used, &mut new].map(|l| *l.dot(x, y).unwrap().0 = [v; 4]),
                    _ => [&mut used, &mut new].map(|l| {
                        let o = (y - y0) as usize * w * 4;
                        l.rows(y..y + 1)[o..o + w * 4].fill(v)
                    }),
                };
            }
            if rng(&mut s, 20) == 0 {
                let _ = [&mut used, &mut new].map(|l| l.px_mut().fill(0.3));
            }
            assert!(used.px == new.px);
            let (mut a, mut b) = (vec![7u8; w * h * 3], vec![9u8; w * h * 3]);
            used.rgb8(&mut a);
            new.rgb8(&mut b);
            assert!(a == b);
        }
    }

    #[test]
    fn lo_de_fuera_no_es_un_punto() {
        let mut l = Layer::unmade(IRect::EMPTY);
        l.renew(IRect { x0: 0, y0: 0, x1: 40, y1: 2 });
        assert!(l.dot(39, 1).is_some());
        for (x, y) in [(40, 0), (-1, 0), (0, 2), (0, -1)] {
            assert!(l.dot(x, y).is_none());
        }
    }
}
