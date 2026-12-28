// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Isolated groups drawn more than once: the second time a group is asked for at
//! about the same size it is rendered into a texture of its own, and every copy
//! from then on is that texture seen through its matrix.
//!
//! A texture holds the group at four samples per device pixel or more (sides are
//! powers of two, so that near sizes share one), which is what keeps a copy of a
//! copy of a copy sharp. The texture of a group too large for that is not as sharp
//! as the group: it saves drawing the group again within a page, but a page that
//! shows the group once draws it directly, whatever other pages left. A group whose
//! content depends on the graphics state it inherits is kept once per state.
//!
//! A group that does nothing but place other forms, one of them more than once, is a picture
//! made of copies, and copies laid over each other are not what they are when each is first
//! brought down to the pixels of the page and laid then: one such group drawn directly on the
//! page is put together at the samples of a texture, a strip at a time, and brought down after.
//! That is for copies of copies: a group that places plain forms is drawn as it is.

use std::sync::Arc;

use h1_core::geom::{IRect, Matrix};
use h1_core::object::{Dict, Name, Object};
use h1_core::stroke::StrokeStyle;
use h1_core::sys::{SharedMut, pool};

use super::text::TextState;
use super::{Cat, Form, GState, Interp, PaintState, Res};
use crate::canvas::{Blend, Canvas, Clip, Paint, Shader, Source};
use crate::color::ColorSpace;
use crate::content::ContentLexer;
use crate::tex::{LayerShader, Tex, TexShader};

/// Texels per device pixel a texture aims for.
const OVERSAMPLE: f64 = 4.0;
/// Below this many per pixel a texture is not used.
const MIN_OVERSAMPLE: f64 = 2.0;
const MIN_SIDE: u32 = 64;
const MAX_SIDE: u32 = 2048;
/// El lado mayor de la textura de un grupo de copias, y de las que se colocan en ella.
const FUSED_SIDE: u32 = 4096;
/// El menor de las de una hoja, que son pocas.
const LEAF_SIDE: u32 = 128;
/// Y el mayor: una hoja más grande sale en pocos sitios, y pintarla en cada uno cuesta menos que
/// montarle una textura a cada figura.
const LEAF_MOST: u32 = 512;
/// Las figuras que tiene una hoja como mucho, y lo que ocupa.
const LEAF_SHAPES: usize = 4;
const LEAF_BYTES: usize = 1 << 17;
/// Variants (inherited states) kept per form and size.
const MAX_VARIANTS: usize = 8;
/// The most content of a form that is read to see whether it only places others.
const ARRANGED_BYTES: usize = 4096;
/// Pixels of the page past which a group is not put together finer than the page.
const FINE_AREA: usize = 1 << 21;
/// Samples in a strip of a group put together finer than the page.
const FINE_STRIP: usize = 1 << 20;

/// The inherited graphics state a form can see.
#[derive(Clone)]
pub(super) struct Inherit {
    fill: PaintState,
    stroke: PaintState,
    line: StrokeStyle,
    text: TextState,
    res: Option<Arc<Dict>>,
    no_color: bool,
}

fn same_space(a: &Arc<ColorSpace>, b: &Arc<ColorSpace>) -> bool {
    Arc::ptr_eq(a, b)
        || matches!(
            (&**a, &**b),
            (ColorSpace::Gray, ColorSpace::Gray) | (ColorSpace::Rgb, ColorSpace::Rgb) | (ColorSpace::Cmyk, ColorSpace::Cmyk)
        )
}

fn same_arc<T: ?Sized>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

fn same_paint(a: &PaintState, b: &PaintState) -> bool {
    a.rgb.map(f32::to_bits) == b.rgb.map(f32::to_bits) && same_space(&a.cs, &b.cs) && same_arc(&a.pattern, &b.pattern)
}

impl Inherit {
    /// Lo que ve un formulario del estado `gs`, y de los recursos `res` si no trae los suyos.
    pub(super) fn of(gs: &GState, res: Option<Arc<Dict>>, no_color: bool) -> Inherit {
        Inherit { fill: gs.fill.clone(), stroke: gs.stroke.clone(), line: gs.line.clone(), text: gs.text.clone(), res, no_color }
    }

    pub(super) fn same(&self, o: &Inherit) -> bool {
        let (l, m) = (&self.line, &o.line);
        let (t, u) = (&self.text, &o.text);
        self.no_color == o.no_color
            && same_paint(&self.fill, &o.fill)
            && same_paint(&self.stroke, &o.stroke)
            && l.width.to_bits() == m.width.to_bits()
            && l.cap == m.cap
            && l.join == m.join
            && l.miter_limit.to_bits() == m.miter_limit.to_bits()
            && l.dash_phase.to_bits() == m.dash_phase.to_bits()
            && (Arc::ptr_eq(&l.dash, &m.dash) || l.dash.is_empty() && m.dash.is_empty())
            && same_arc(&t.font, &u.font)
            && [t.size, t.char_space, t.word_space, t.h_scale, t.leading, t.rise].map(f64::to_bits)
                == [u.size, u.char_space, u.word_space, u.h_scale, u.leading, u.rise].map(f64::to_bits)
            && t.mode == u.mode
            && same_arc(&self.res, &o.res)
    }
}

pub(super) struct FormTex {
    inherit: Inherit,
    tex: Option<Arc<Tex>>,
    /// De una hoja (ver [`Interp::draw_leaf`]), lo que pinta, cada cosa en su textura, y con qué
    /// opacidades. Vacío, si no es de esas.
    sheets: Option<([u32; 2], Vec<Arc<Tex>>)>,
    /// The last drawing of a page that asked for it.
    asked: usize,
}

/// The side of the texture for a footprint of `d` device pixels.
fn side(d: f64) -> Option<u32> {
    if !(d > 0.0) || !d.is_finite() {
        return None;
    }
    let want = (d * OVERSAMPLE).ceil().max(MIN_SIDE as f64);
    if want <= MAX_SIDE as f64 {
        Some((want as u32).next_power_of_two())
    } else if MAX_SIDE as f64 >= d * MIN_OVERSAMPLE {
        Some(MAX_SIDE)
    } else {
        None
    }
}

/// Lo mismo dentro de un grupo que se compone a las muestras de una textura: al menos un texel por
/// cada uno de los `d` de la textura en que se coloca.
fn side_fused(d: f64) -> Option<u32> {
    let want = d.max(MIN_SIDE as f64);
    (want <= FUSED_SIDE as f64).then(|| ((want * (1.0 - 1e-4)).ceil() as u32).next_power_of_two())
}

/// The name of a form placed more than once by a content that does nothing but place forms.
fn arranged(content: &[u8]) -> Option<Name> {
    if content.len() > ARRANGED_BYTES {
        return None;
    }
    let mut lx = ContentLexer::new(content);
    let mut st: Vec<Object> = Vec::new();
    let mut placed: Vec<Name> = Vec::new();
    let mut twice = None;
    while let Some(op) = lx.next_op(&mut st) {
        match op {
            b"q" | b"Q" | b"cm" | b"gs" => {}
            b"Do" => {
                let Some(Object::Name(n)) = st.last() else { return None };
                if placed.contains(n) {
                    twice = Some(n.clone());
                } else {
                    placed.push(n.clone());
                }
            }
            _ => return None,
        }
        st.clear();
    }
    twice
}

/// Si un contenido no hace más que pintar unas pocas figuras, de colores o sombreados suyos.
fn few_shapes(content: &[u8]) -> bool {
    let mut lx = ContentLexer::new(content);
    let mut st: Vec<Object> = Vec::new();
    let mut painted = 0;
    while let Some(op) = lx.next_op(&mut st) {
        match op {
            b"q" | b"Q" | b"cm" | b"w" | b"J" | b"j" | b"M" | b"W" | b"W*" | b"n" => {}
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {}
            b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K" | b"cs" | b"CS" | b"sc" | b"SC" => {}
            // Un color, no un patrón.
            b"scn" | b"SCN" if !matches!(st.last(), Some(Object::Name(_))) => {}
            b"f" | b"F" | b"f*" | b"S" | b"s" | b"sh" => painted += 1,
            _ => return false,
        }
        if painted > LEAF_SHAPES {
            return false;
        }
        st.clear();
    }
    painted > 0
}

/// Adds to `out`, rows of `w` pixels, the mean of each `k` by `k` samples of `px`, rows of `w * k`.
fn reduce(px: &[f32], w: usize, k: usize, out: &mut [f32]) {
    let each = 1.0 / (k * k) as f32;
    for (o, rows) in out.chunks_exact_mut(w * 4).zip(px.chunks_exact(w * k * k * 4)) {
        for row in rows.chunks_exact(w * k * 4) {
            for (o, s) in o.chunks_exact_mut(4).zip(row.chunks_exact(k * 4)) {
                for s in s.chunks_exact(4) {
                    o[0] += s[0];
                    o[1] += s[1];
                    o[2] += s[2];
                    o[3] += s[3];
                }
            }
        }
        for v in o.iter_mut() {
            *v *= each;
        }
    }
}

impl<'a> Interp<'a> {
    /// Draws an isolated group that only places other forms, one of them more than once, at the
    /// samples of a texture, and paints what they come to. `saved` and the matrix are those of
    /// [`Interp::draw_cached`], which is asked first. Returns false when the form is not such a
    /// group, or is not drawn on the page, or covers too much of it.
    pub(super) fn draw_fine(&mut self, form: &Arc<Form>, saved: &GState) -> bool {
        // En el navegador hay un solo hilo, y dieciséis muestras por píxel se hacen esperar.
        if cfg!(target_family = "wasm") {
            return false;
        }
        let k = (OVERSAMPLE / (self.os * self.dev)).floor();
        let b = form.bbox;
        if !(k >= 2.0) || form.heavy.is_some() || self.t.canvas.in_knockout() || self.hidden() {
            return false;
        }
        if !(b.x0.is_finite() && b.y0.is_finite() && b.x1.is_finite() && b.y1.is_finite()) || b.width() <= 0.0 || b.height() <= 0.0 {
            return false;
        }
        let Some(name) = arranged(&form.content) else { return false };
        let res = match &form.resources {
            Some(r) => std::mem::replace(&mut self.res, Some(r.clone())),
            None => self.res.clone(),
        };
        // Of copies in turn: with one level alone little is lost, and the group may be one of many.
        let copies = matches!(self.lookup(Cat::XObject, &name), Res::Form(f) if arranged(&f.content).is_some());
        self.res = res;
        if !copies {
            return false;
        }
        let m = self.t.gs.ctm;
        let dev = IRect::covering(&m.transform_rect(&b));
        let clip = saved.clip.intersect_rect(dev.intersect(&self.t.canvas.rect()));
        if clip.is_empty() {
            return true;
        }
        let rect = clip.rect;
        let (w, h) = (rect.width() as usize, rect.height() as usize);
        if w * h > FINE_AREA {
            return false;
        }
        let k = k as usize;
        // Derecho, las muestras de la página son los texels del grupo; torcido, se compone aparte.
        if !m.is_rectilinear()
            && let Some(acc) = self.fused_turned(form, saved, rect, k)
        {
            if !self.stopped {
                self.lay_fine(rect, acc, &clip, saved);
            }
            return true;
        }
        let rows = (FINE_STRIP / (w * k * k)).max(1);
        let mut acc = vec![0.0f32; w * h * 4];
        let no_color = self.t.no_color;
        for (i, out) in acc.chunks_mut(rows * w * 4).enumerate() {
            let y0 = rect.y0 + (i * rows) as i32;
            let y1 = y0 + (out.len() / (w * 4)) as i32;
            let fine = IRect::new(rect.x0 * k as i32, y0 * k as i32, rect.x1 * k as i32, y1 * k as i32);
            let mut gs = saved.clone();
            gs.ctm = m.then(&Matrix::scale(k as f64, k as f64));
            gs.clip = Clip::rect(fine);
            gs.fill_alpha = 1.0;
            gs.stroke_alpha = 1.0;
            gs.blend = Blend::Normal;
            gs.smask = None;
            let finer = self.os * k as f64;
            let os = std::mem::replace(&mut self.os, finer);
            let fused = std::mem::replace(&mut self.fused, true);
            let canvas = self.aside(Canvas::transparent(fine), gs, no_color, |me| {
                me.clip_user_rect(&b);
                me.run_form(form);
            });
            self.fused = fused;
            self.os = os;
            if self.stopped {
                return true;
            }
            reduce(canvas.layers[0].px(), w, k, out);
        }
        self.lay_fine(rect, acc, &clip, saved);
        true
    }

    /// Pone en la página el grupo compuesto aparte, `acc` sobre `rect`.
    fn lay_fine(&mut self, rect: IRect, acc: Vec<f32>, clip: &Clip, saved: &GState) {
        let mask = self.current_mask();
        let sh: Arc<dyn Shader> = Arc::new(LayerShader::from_premul(rect, acc));
        let p = Paint { src: Source::Shader(&sh), alpha: saved.fill_alpha, blend: saved.blend, smask: mask.as_ref() };
        self.t.canvas.fill_clip(clip, &p);
    }

    /// Un grupo de copias torcido sobre la página: se compone derecho, en una textura suya de al menos
    /// `k` texels por píxel, y cada píxel de `rect` es la media de `k` por `k` puntos de ella,
    /// interpolados. Nada si pide una textura demasiado grande.
    fn fused_turned(&mut self, form: &Arc<Form>, saved: &GState, rect: IRect, k: usize) -> Option<Vec<f32>> {
        let (b, m) = (form.bbox, self.t.gs.ctm);
        let (dw, dh) = (b.width() * m.a.hypot(m.b), b.height() * m.c.hypot(m.d));
        let (tw, th) = (side_fused(dw * k as f64)?, side_fused(dh * k as f64)?);
        let to_tex = Matrix::translate(-b.x0, -b.y0).then(&Matrix::scale(tw as f64 / b.width(), th as f64 / b.height()));
        let look = m.invert()?.then(&to_tex);
        // Solo la parte que se ve, con lo que toma cada punto a su alrededor.
        let seen = look.transform_rect(&rect.to_rect());
        let seen = IRect::covering(&seen);
        let part = IRect::new(seen.x0 - 1, seen.y0 - 1, seen.x1 + 1, seen.y1 + 1).intersect(&IRect::new(0, 0, tw as i32, th as i32));
        let (w, h) = (rect.width() as usize, rect.height() as usize);
        let mut acc = vec![0.0f32; w * h * 4];
        if part.is_empty() {
            return Some(acc);
        }
        let mut gs = saved.clone();
        gs.ctm = to_tex;
        gs.clip = Clip::rect(part);
        gs.fill_alpha = 1.0;
        gs.stroke_alpha = 1.0;
        gs.blend = Blend::Normal;
        gs.smask = None;
        let finer = self.os * ((tw as f64 / dw) * (th as f64 / dh)).sqrt();
        let os = std::mem::replace(&mut self.os, finer);
        let fused = std::mem::replace(&mut self.fused, true);
        let no_color = self.t.no_color;
        let canvas = self.aside(Canvas::transparent(part), gs, no_color, |me| me.run_form(form));
        self.fused = fused;
        self.os = os;
        if self.stopped {
            return Some(acc);
        }
        let px = canvas.layers[0].px().as_chunks::<4>().0;
        let (pw, ph) = (part.width() as i64, part.height() as i64);
        let each = 1.0 / (k * k) as f32;
        let shared = SharedMut::new(&mut acc[..]);
        pool().run(h, |j| {
            // SAFETY: cada parte es una fila, y escribe solo en la suya.
            let row = unsafe { &mut shared.get()[j * w * 4..][..w * 4] };
            for (i, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                for q in 0..k * k {
                    let x = rect.x0 as f64 + i as f64 + ((q % k) as f64 + 0.5) / k as f64;
                    let y = rect.y0 as f64 + j as f64 + ((q / k) as f64 + 0.5) / k as f64;
                    let p = look.apply(x, y);
                    let (u, v) = (p.x - 0.5 - part.x0 as f64, p.y - 0.5 - part.y0 as f64);
                    let (u0, v0) = (u.floor(), v.floor());
                    let (fu, fv) = ((u - u0) as f32, (v - v0) as f32);
                    let (u0, v0) = (u0 as i64, v0 as i64);
                    for (du, dv, by) in [(0, 0, (1.0 - fu) * (1.0 - fv)), (1, 0, fu * (1.0 - fv)), (0, 1, (1.0 - fu) * fv), (1, 1, fu * fv)] {
                        let (a, b) = (u0 + du, v0 + dv);
                        if a >= 0 && b >= 0 && a < pw && b < ph {
                            let t = &px[(b * pw + a) as usize];
                            for c in 0..4 {
                                o[c] += t[c] * by;
                            }
                        }
                    }
                }
                for c in o.iter_mut() {
                    *c *= each;
                }
            }
        });
        Some(acc)
    }

    /// Una hoja de un grupo de copias: un formulario que no es un grupo y solo pinta unas pocas figuras.
    /// Cada una se guarda en una textura, derecha, y de ahí sale en cada sitio con la fusión que toque,
    /// como las copias de los grupos. Devuelve si la ha pintado.
    pub(super) fn draw_leaf(&mut self, form: &Arc<Form>, saved: &GState) -> bool {
        let (b, m) = (form.bbox, self.t.gs.ctm);
        if !self.fused || form.group.is_some() || form.heavy.is_some() || form.content.len() > LEAF_BYTES || self.t.canvas.in_knockout() || self.hidden() {
            return false;
        }
        if !(b.x0.is_finite() && b.y0.is_finite() && b.x1.is_finite() && b.y1.is_finite()) || b.width() <= 0.0 || b.height() <= 0.0 {
            return false;
        }
        let (dw, dh) = (b.width() * m.a.hypot(m.b), b.height() * m.c.hypot(m.d));
        let (Some(tw), Some(th), Some(inv)) = (side_fused(dw), side_fused(dh), m.invert()) else { return false };
        let (tw, th) = (tw.max(LEAF_SIDE), th.max(LEAF_SIDE));
        if tw.max(th) > LEAF_MOST {
            return false;
        }
        let clip = saved.clip.intersect_rect(IRect::covering(&m.transform_rect(&b)).intersect(&self.t.canvas.rect()));
        if clip.is_empty() {
            return true;
        }
        let inherit = Inherit::of(saved, if form.resources.is_none() { self.res.clone() } else { None }, self.t.no_color);
        let alphas = [saved.fill_alpha.to_bits(), saved.stroke_alpha.to_bits()];
        let key = (form.key, tw, th);
        let to_tex = Matrix::translate(-b.x0, -b.y0).then(&Matrix::scale(tw as f64 / b.width(), th as f64 / b.height()));
        let list = self.cache.form_tex.entry(key).or_default();
        let kept = list.iter().find_map(|e| e.sheets.as_ref().filter(|(a, _)| *a == alphas && e.inherit.same(&inherit)).map(|(_, s)| s.clone()));
        let sheets = match kept {
            Some(s) => s,
            None => {
                let mut made = Vec::new();
                if few_shapes(&form.content) {
                    let rect = IRect::new(0, 0, tw as i32, th as i32);
                    let mut gs = saved.clone();
                    gs.ctm = to_tex;
                    gs.clip = Clip::rect(rect);
                    gs.blend = Blend::Normal;
                    gs.smask = None;
                    let finer = self.os * ((tw as f64 / dw) * (th as f64 / dh)).sqrt();
                    let os = std::mem::replace(&mut self.os, finer);
                    let no_color = self.t.no_color;
                    let canvas = self.aside(Canvas::apart(rect), gs, no_color, |me| me.run_form(form));
                    self.os = os;
                    if self.stopped {
                        return true;
                    }
                    made = canvas.into_sheets().iter().map(|l| Arc::new(Tex::new(l.px(), tw as usize, th as usize, false))).collect();
                }
                self.cache.bytes += made.iter().map(|t| t.bytes()).sum::<usize>();
                self.cache.trim();
                let list = self.cache.form_tex.entry(key).or_default();
                if list.len() >= MAX_VARIANTS {
                    list.clear();
                }
                list.push(FormTex { inherit, tex: None, sheets: Some((alphas, made.clone())), asked: self.cache.drawing });
                made
            }
        };
        if sheets.is_empty() {
            return false;
        }
        let mask = self.current_mask();
        for tex in sheets {
            let sh: Arc<dyn Shader> = Arc::new(TexShader::sharp(tex, inv.then(&to_tex)));
            self.t.canvas.fill_clip(&clip, &Paint { src: Source::Shader(&sh), alpha: 1.0, blend: saved.blend, smask: mask.as_ref() });
        }
        true
    }

    /// Draws an isolated group through its texture when it has one or deserves one. `saved` is
    /// the state at the `Do`; the current matrix already includes the form's. Returns false
    /// when the form has to be drawn directly.
    pub(super) fn draw_cached(&mut self, form: &Arc<Form>, saved: &GState) -> bool {
        let b = form.bbox;
        let m = self.t.gs.ctm;
        if !(b.x0.is_finite() && b.y0.is_finite() && b.x1.is_finite() && b.y1.is_finite()) || b.width() <= 0.0 || b.height() <= 0.0 || self.hidden() {
            return false;
        }
        // A texture is a filled rectangle, and in a knockout group it would erase everything
        // under its box instead of what is under the group's own marks.
        if self.t.canvas.in_knockout() {
            return false;
        }
        let dev = IRect::covering(&m.transform_rect(&b));
        let clip = saved.clip.intersect_rect(dev.intersect(&self.t.canvas.rect()));
        if clip.is_empty() {
            return true;
        }
        // Footprint in device pixels (the target itself may be a texture).
        let dw = b.width() * m.a.hypot(m.b) / self.os;
        let dh = b.height() * m.c.hypot(m.d) / self.os;
        let fused = self.fused;
        let sides = if fused { (side_fused(dw * self.os), side_fused(dh * self.os)) } else { (side(dw), side(dh)) };
        let (Some(tw), Some(th)) = sides else { return false };
        let Some(inv) = m.invert() else { return false };
        let inherit = Inherit::of(saved, if form.resources.is_none() { self.res.clone() } else { None }, self.t.no_color);
        let key = (form.key, tw, th);
        // Fewer texels per pixel of the page than a texture should have.
        let coarse = (tw as f64 / dw).min(th as f64 / dh) * self.dev < OVERSAMPLE;
        let drawing = self.cache.drawing;
        let list = self.cache.form_tex.entry(key).or_default();
        let tex = match list.iter().position(|e| e.inherit.same(&inherit)) {
            None => {
                // First time: draw it directly and remember it was seen.
                if list.len() >= MAX_VARIANTS {
                    list.clear();
                }
                list.push(FormTex { inherit: inherit.clone(), tex: None, sheets: None, asked: drawing });
                if !fused {
                    return false;
                }
                None
            }
            Some(i) => {
                let e = &mut list[i];
                if std::mem::replace(&mut e.asked, drawing) != drawing && coarse && !fused {
                    return false;
                }
                e.tex.clone()
            }
        };
        let to_tex = Matrix::translate(-b.x0, -b.y0).then(&Matrix::scale(tw as f64 / b.width(), th as f64 / b.height()));
        let tex = match tex {
            Some(t) => t,
            None => {
                let rect = IRect::new(0, 0, tw as i32, th as i32);
                let mut gs = saved.clone();
                gs.ctm = to_tex;
                gs.clip = Clip::rect(rect);
                gs.fill_alpha = 1.0;
                gs.stroke_alpha = 1.0;
                gs.blend = Blend::Normal;
                gs.smask = None;
                let os = std::mem::replace(&mut self.os, ((tw as f64 / dw) * (th as f64 / dh)).sqrt());
                let no_color = self.t.no_color;
                let canvas = self.aside(Canvas::transparent(rect), gs, no_color, |me| me.run_form(form));
                self.os = os;
                if self.stopped {
                    return true;
                }
                let t = Arc::new(Tex::new(canvas.layers[0].px(), tw as usize, th as usize, false));
                self.cache.bytes += t.bytes();
                self.cache.trim();
                // The entry may have gone in the meantime (nested textures, a trimmed cache).
                let list = self.cache.form_tex.entry(key).or_default();
                match list.iter_mut().find(|e| e.inherit.same(&inherit)) {
                    Some(e) => e.tex = Some(t.clone()),
                    None => list.push(FormTex { inherit, tex: Some(t.clone()), sheets: None, asked: drawing }),
                }
                t
            }
        };
        let mask = self.current_mask();
        let sh: Arc<dyn Shader> = Arc::new(if fused { TexShader::sharp(tex, inv.then(&to_tex)) } else { TexShader::new(tex, inv.then(&to_tex)) });
        let p = Paint { src: Source::Shader(&sh), alpha: saved.fill_alpha, blend: saved.blend, smask: mask.as_ref() };
        self.t.canvas.fill_clip(&clip, &p);
        true
    }
}
