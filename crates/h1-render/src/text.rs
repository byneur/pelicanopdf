// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Text: the text state, the showing operators and Type 3 glyphs.

use std::sync::{Arc, OnceLock};

use h1_core::geom::{IRect, Matrix};
use h1_core::later::Later;
use h1_core::object::{Dict, Name, ObjRef, Object};
use h1_core::path::Path;
use h1_core::raster::FillRule;
use h1_core::stroke::{Side, dashes_many, outside, stroke_into, stroke_parts};
use h1_font::{Font, Glyph, NO_GLYPH, PIECE};
use h1_image::Layer;

use super::{Cat, Interp, Res, Together, args, lod, num};
use crate::canvas::{Blend, Clip, Mask};

#[path = "sink.rs"]
mod sink;
pub use sink::{Run, Shown, TextSink};

/// Fonts kept from one page to the next.
pub(super) const MAX_FONTS: usize = 2048;

/// Text parameters of the graphics state.
#[derive(Clone)]
pub struct TextState {
    pub font: Option<Arc<Font>>,
    pub size: f64,
    pub char_space: f64,
    pub word_space: f64,
    /// Horizontal scaling as a factor (Tz / 100).
    pub h_scale: f64,
    pub leading: f64,
    pub rise: f64,
    /// Text rendering mode, 0 to 7.
    pub mode: u8,
}

impl Default for TextState {
    fn default() -> TextState {
        TextState { font: None, size: 0.0, char_space: 0.0, word_space: 0.0, h_scale: 1.0, leading: 0.0, rise: 0.0, mode: 0 }
    }
}

/// What is known of tiny text (see [`Interp::show_tiny`]) while the font, the matrices, but for where they
/// put it, and the parameters stay the same.
pub(super) struct Tiny {
    font: Arc<Font>,
    /// The matrix of the text and that of the page, without their last two numbers; the size, the
    /// horizontal scaling, the rise, and the spaces between characters and words.
    key: [f64; 13],
    /// Whether text is tiny under it.
    small: bool,
    /// What each character lays, for a font with one byte for each: those with this stamp.
    stamp: u32,
    codes: Vec<TinyCode>,
}

/// What a character of tiny text lays.
#[derive(Clone, Copy, Default)]
struct TinyCode {
    /// Its area, and the box it takes around the origin, in pixels.
    ink: f64,
    at: [f64; 4],
    /// How far it moves the origin.
    advance: f64,
    stamp: u32,
}

/// What a text object carries between BT and ET; it is not part of the graphics state.
pub(super) struct TextObject {
    tm: Matrix,
    tlm: Matrix,
    /// Glyphs shown in a clipping mode, in device space.
    pub(super) clip: Path,
    pub(super) clip_used: bool,
    /// Between BT and ET.
    pub(super) inside: bool,
    /// The matrices are not known: the text that moved them was shown elsewhere (see `exec`). They
    /// are again after BT or Tm; using them before that gives the page up as lost.
    pub(super) stale: bool,
}

impl Default for TextObject {
    fn default() -> TextObject {
        TextObject { tm: Matrix::IDENTITY, tlm: Matrix::IDENTITY, clip: Path::new(), clip_used: false, inside: false, stale: false }
    }
}

/// What goes on while the strings of one operator are shown.
struct Show {
    ts: TextState,
    font: Arc<Font>,
    vertical: bool,
    type3: bool,
    lim: IRect,
    limf: h1_core::geom::Rect,
    visible: bool,
    fill: bool,
    stroke: bool,
    clip: bool,
    ctm: Matrix,
    reach: f64,
    /// Outlines to stroke, in user space.
    pens: Later,
    /// How many points they have between them.
    stroked: usize,
    /// There are glyphs to fill…
    filling: bool,
    /// … and these are their outlines.
    later: Later,
}

impl Show {
    /// About how many bytes the shapes of the outlines that wait to be painted will be.
    fn gathered(&self) -> usize {
        self.later.bytes().saturating_add(self.stroked.saturating_mul(STROKED_POINT))
    }
}

/// Letras de las que se recuerda por qué lado queda lo de fuera.
const MOST_SIDES: usize = 4096;
/// About how many bytes the shapes of the outlines that a text operator gathers may be before it
/// paints them: a string can hold more letters than there is memory for, and what it has gathered
/// is then painted as it goes. A page full of letters that one operator shows is well under it.
const MOST_GATHERED: usize = 64 << 20;
/// About how many bytes of the shape of a stroke each point of its path makes.
const STROKED_POINT: usize = 384;

/// A piece of what a text operator shows: a string, or a shift of the text position in thousandths.
pub(super) enum Bit<'a> {
    Str(&'a [u8]),
    Shift(f64),
}

/// Ink of tiny glyphs that waits to be laid, and the box it is spread over.
struct Ink {
    lim: IRect,
    at: [f64; 4],
    ink: f64,
}

pub(super) fn finite(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-1e9, 1e9) } else { 0.0 }
}

/// Most fonts of one page read before it is run (see [`Interp::read_ahead`]).
const MAX_AHEAD: usize = 64;
/// Most pixels of images decoded with them.
const MAX_AHEAD_PIXELS: u64 = 1 << 25;

/// The names that `content` gives right before a `Tf` and its size, each once. It need not be exact: a name that is
/// missed is looked up when its turn comes, and one too many is a font read for nothing.
fn names_shown(content: &[u8]) -> Vec<Name> {
    let space = |b: &u8| matches!(b, 0 | 9 | 10 | 12 | 13 | 32);
    let mut names: Vec<Name> = Vec::new();
    let mut at = 2;
    while let Some(k) = content.get(at..).and_then(|rest| rest.windows(2).position(|w| w == b"Tf")) {
        let op = at + k;
        at = op + 2;
        // Back over the size and the space on either side of it, to the name.
        let before = &content[op.saturating_sub(192)..op];
        let Some(end) = before.iter().rposition(|b| !space(b)) else { continue };
        let Some(gap) = before[..=end].iter().rposition(space) else { continue };
        let Some(end) = before[..gap].iter().rposition(|b| !space(b)) else { continue };
        let Some(slash) = before[..=end].iter().rposition(|&b| b == b'/') else { continue };
        let name = &before[slash + 1..=end];
        // An escaped name can wait for the lexer.
        if name.iter().any(|b| space(b) || *b == b'#') || names.iter().any(|n| n.as_bytes() == name) {
            continue;
        }
        names.push(Name::new(name));
        if names.len() == MAX_AHEAD {
            break;
        }
    }
    names
}

impl<'a> Interp<'a> {
    /// Reads the fonts that `content` shows text with and decodes the images it draws, all at once, for
    /// whoever asks for them later to find them ready. One after another, as the content asks for them,
    /// they are most of the time that many pages take the first time.
    pub(crate) fn read_ahead(&mut self, content: &[u8]) {
        if self.sink.is_some() {
            return;
        }
        let doc = self.doc;
        let mut ids: Vec<ObjRef> = Vec::new();
        if let Some(fonts) = self.res.as_ref().and_then(|r| doc.key_dict(r, Cat::Font.key())) {
            for id in names_shown(content).iter().filter_map(|n| fonts.get(n.as_bytes())?.as_ref()) {
                if !self.cache.fonts.contains_key(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            if self.cache.fonts.len() + ids.len() > MAX_FONTS {
                ids.clear();
            }
        }
        let images = self.images_in(content);
        let mut left = MAX_AHEAD_PIXELS;
        let mut layers: Vec<(&Layer, u64)> = images.iter().flat_map(|i| i.eager(doc)).collect();
        layers.retain(|l| {
            let fits = l.1 <= left;
            left -= if fits { l.1 } else { 0 };
            fits
        });
        if ids.len() + layers.len() < 2 {
            return;
        }
        // The largest first, for none of them to be left for the end.
        layers.sort_by_key(|l| std::cmp::Reverse(l.1));
        let _p = h1_core::prof!("read.ahead");
        let read: Vec<OnceLock<Arc<Font>>> = ids.iter().map(|_| OnceLock::new()).collect();
        let deadline = self.deadline;
        // Las imágenes por delante: la mayor tarda más que todas las letras juntas, y la coge antes
        // quien ya está despierto.
        h1_core::sys::pool().run(ids.len() + layers.len(), |i| match i.checked_sub(layers.len()) {
            None => layers[i].0.ahead(doc, deadline),
            Some(i) => {
                if let Some(d) = doc.resolve(&Object::Ref(ids[i])).as_dict() {
                    let _ = read[i].set(Arc::new(Font::load(doc, d)));
                }
            }
        });
        for (id, f) in ids.into_iter().zip(read) {
            if let Some(f) = f.into_inner() {
                self.cache.fonts.insert(id, f);
            }
        }
    }

    /// The font behind a resource entry, shared between pages when it is an indirect object.
    pub(super) fn font(&mut self, raw: &Object) -> Option<Arc<Font>> {
        let id = raw.as_ref();
        if let Some(id) = id {
            if let Some(f) = self.cache.fonts.get(&id) {
                return Some(f.clone());
            }
        }
        let o = self.doc.resolve(raw);
        let f = {
            let _p = h1_core::prof!("font.load");
            Arc::new(Font::load(self.doc, o.as_dict()?))
        };
        if let Some(sink) = &mut self.sink {
            sink.learn(self.doc, o.as_dict()?, &f);
        }
        if let Some(id) = id {
            if self.cache.fonts.len() >= MAX_FONTS {
                self.cache.fonts.clear();
            }
            self.cache.fonts.insert(id, f.clone());
        }
        Some(f)
    }

    /// What text is drawn with when the content names no usable font.
    fn fallback_font(&mut self) -> Arc<Font> {
        if let Some(f) = &self.cache.fallback_font {
            return f.clone();
        }
        let f = Arc::new(Font::load(self.doc, &Dict::new()));
        self.cache.fallback_font = Some(f.clone());
        f
    }

    pub(super) fn text_save(&mut self) -> TextObject {
        std::mem::take(&mut self.text)
    }

    pub(super) fn text_restore(&mut self, t: TextObject) {
        self.text = t;
    }

    pub(super) fn text_op(&mut self, op: &[u8], st: &[Object]) {
        match op {
            b"BT" => {
                self.text.tm = Matrix::IDENTITY;
                self.text.tlm = Matrix::IDENTITY;
                self.text.inside = true;
                self.text.stale = false;
            }
            b"ET" => {
                self.text.inside = false;
                self.end_text();
            }
            b"Tc" => self.t.gs.text.char_space = finite(args::<1>(st)[0]),
            b"Tw" => self.t.gs.text.word_space = finite(args::<1>(st)[0]),
            b"Tz" => self.t.gs.text.h_scale = finite(args::<1>(st)[0]) / 100.0,
            b"TL" => self.t.gs.text.leading = finite(args::<1>(st)[0]),
            b"Ts" => self.t.gs.text.rise = finite(args::<1>(st)[0]),
            b"Tr" => self.t.gs.text.mode = (args::<1>(st)[0] as i64).clamp(0, 7) as u8,
            b"Tf" => {
                let name = st.iter().rev().find_map(|o| match o {
                    Object::Name(n) => Some(n.clone()),
                    _ => None,
                });
                let size = match st.last() {
                    Some(o @ (Object::Int(_) | Object::Real(_))) => finite(num(o)),
                    _ => 0.0,
                };
                self.set_font(name.as_ref(), size);
            }
            b"Td" => {
                let [x, y] = args::<2>(st);
                self.move_line(finite(x), finite(y));
            }
            b"TD" => {
                let [x, y] = args::<2>(st);
                self.t.gs.text.leading = -finite(y);
                self.move_line(finite(x), finite(y));
            }
            b"Tm" => self.text_matrix(args::<6>(st)),
            b"T*" => self.next_line(),
            b"Tj" => {
                if let Some(o) = st.last() {
                    self.show(std::slice::from_ref(o));
                }
            }
            b"TJ" => {
                if let Some(Object::Array(a)) = st.last() {
                    self.show(a);
                }
            }
            b"'" => {
                self.next_line();
                if let Some(o) = st.last() {
                    self.show(std::slice::from_ref(o));
                }
            }
            b"\"" => {
                if st.len() >= 3 {
                    let k = st.len();
                    self.t.gs.text.word_space = finite(num(&st[k - 3]));
                    self.t.gs.text.char_space = finite(num(&st[k - 2]));
                }
                self.next_line();
                if let Some(o) = st.last() {
                    self.show(std::slice::from_ref(o));
                }
            }
            // Glyph procedures: d1 makes the glyph a stencil in the current colour.
            b"d0" => {}
            b"d1" => {
                if self.glyph_depth > 0 {
                    self.t.no_color = true;
                }
            }
            _ => {}
        }
    }

    /// Sets the matrix of the text and of its line (Tm).
    pub(super) fn text_matrix(&mut self, m: [f64; 6]) {
        if let Some(m) = Matrix::from_slice(&m).filter(Matrix::is_finite) {
            self.text.tm = m;
            self.text.tlm = m;
            self.text.stale = false;
        }
    }

    pub(super) fn set_font(&mut self, name: Option<&Name>, size: f64) {
        let font = name.and_then(|n| match self.lookup(Cat::Font, n) {
            Res::Font(f) => Some(f),
            _ => None,
        });
        self.t.gs.text.font = font;
        self.t.gs.text.size = size;
    }

    pub(super) fn move_line(&mut self, x: f64, y: f64) {
        if self.text.stale {
            return self.lose();
        }
        let m = Matrix::translate(x, y).then(&self.text.tlm);
        if m.is_finite() {
            self.text.tlm = m;
            self.text.tm = m;
        }
    }

    fn next_line(&mut self) {
        let l = self.t.gs.text.leading;
        self.move_line(0.0, -l);
    }

    fn end_text(&mut self) {
        if !std::mem::take(&mut self.text.clip_used) {
            self.text.clip.clear();
            return;
        }
        let path = std::mem::take(&mut self.text.clip);
        let lim = self.reach();
        if lim.is_empty() || path.is_empty() {
            self.t.gs.clip = Clip::rect(IRect::EMPTY);
            return;
        }
        // The letters of a text object can be as many as a file cares to write.
        let within = h1_core::sys::limit(self.deadline);
        if let Some(clip) = self.t.gs.clip.intersect_path(&path, &Matrix::IDENTITY, FillRule::NonZero, lim) {
            self.t.gs.clip = clip;
        } else {
            self.raster.begin(lim);
            path.fill_into(&Matrix::IDENTITY, &mut self.raster);
            let cov = self.raster.finish(FillRule::NonZero);
            self.t.gs.clip = self.t.gs.clip.intersect(cov);
        }
        if within.passed() {
            self.stopped = true;
        }
    }

    /// Shows the strings of `items`; numbers between them move the text position (TJ).
    pub(super) fn show(&mut self, items: &[Object]) {
        self.show_bits(items.iter().filter_map(|it| match it {
            Object::Str(s) => Some(Bit::Str(s)),
            o @ (Object::Int(_) | Object::Real(_)) => Some(Bit::Shift(finite(num(o)))),
            _ => None,
        }));
    }

    /// Shows strings, and moves the text position by the numbers between them.
    pub(super) fn show_bits<'s>(&mut self, bits: impl Iterator<Item = Bit<'s>> + Clone) {
        if self.show_tiny(bits.clone()) {
            return;
        }
        let Some(mut cx) = self.show_begin() else { return };
        for bit in bits {
            match bit {
                Bit::Str(s) => self.show_str(&mut cx, s),
                Bit::Shift(n) => {
                    let (fs, th) = (cx.ts.size, cx.ts.h_scale);
                    let m = if cx.vertical { Matrix::translate(0.0, -n / 1000.0 * fs) } else { Matrix::translate(-n / 1000.0 * fs * th, 0.0) };
                    let m = m.then(&self.text.tm);
                    if m.is_finite() {
                        self.text.tm = m;
                    }
                }
            }
        }
        self.show_end(cx);
    }

    /// Shows one string.
    pub(super) fn show_bytes(&mut self, s: &[u8]) {
        if self.show_tiny(std::iter::once(Bit::Str(s))) {
            return;
        }
        let Some(mut cx) = self.show_begin() else { return };
        self.show_str(&mut cx, s);
        self.show_end(cx);
    }

    fn show_begin(&mut self) -> Option<Show> {
        if self.text.stale {
            self.lose();
            return None;
        }
        let ts = self.t.gs.text.clone();
        let font = match &ts.font {
            Some(f) => f.clone(),
            None => self.fallback_font(),
        };
        let vertical = font.vertical();
        let type3 = font.type3().is_some();
        let lim = self.reach();
        let visible = !lim.is_empty() && !self.hidden() && ts.size != 0.0;
        let fill = visible && matches!(ts.mode, 0 | 2 | 4 | 6);
        let stroke = visible && matches!(ts.mode, 1 | 2 | 5 | 6);
        let clip = ts.mode >= 4 && !lim.is_empty();
        let ctm = self.t.gs.ctm;
        // How far a stroke can reach beyond its outline, in device units.
        let reach = if stroke {
            let l = &self.t.gs.line;
            l.width.abs() * ctm.max_scale() * l.miter_limit.clamp(1.0, 100.0) + 2.0
        } else {
            0.0
        };
        Some(Show { ts, font, vertical, type3, lim, limf: lim.to_rect(), visible, fill, stroke, clip, ctm, reach, pens: Later::new(lim, FillRule::NonZero), stroked: 0, filling: false, later: Later::new(lim, FillRule::NonZero) })
    }

    /// Text whose em is smaller than a pixel is laid as the ink of its glyphs: shows `bits` that
    /// way, if that is their case, and says whether it did. It is what millions of labels too small
    /// to read go through, so nothing is worked out again for each.
    fn show_tiny<'s>(&mut self, bits: impl Iterator<Item = Bit<'s>>) -> bool {
        if self.sink.is_some() || self.text.stale {
            return false;
        }
        let ts = &self.t.gs.text;
        // Filled, neither stroked nor a clip.
        if ts.mode != 0 || ts.size == 0.0 {
            return false;
        }
        let (tm, ctm) = (self.text.tm, self.t.gs.ctm);
        let key = [tm.a, tm.b, tm.c, tm.d, ctm.a, ctm.b, ctm.c, ctm.d, ts.size, ts.h_scale, ts.rise, ts.char_space, ts.word_space];
        let known = self.tiny.as_ref().is_some_and(|t| t.key == key && ts.font.as_ref().is_some_and(|f| Arc::ptr_eq(f, &t.font)));
        if !known {
            self.measure_tiny(key);
        }
        if !self.tiny.as_ref().is_some_and(|t| t.small) || !self.lod_ok(false) {
            return false;
        }
        let lim = self.reach();
        if lim.is_empty() {
            return false;
        }
        let Some(mut tiny) = self.tiny.take() else { return false };
        // Where the line begins and goes, in device space, and how far along it the origin is.
        let (x, y) = (tm.e * ctm.a + tm.f * ctm.c + ctm.e, tm.e * ctm.b + tm.f * ctm.d + ctm.f);
        let (ta, tb) = (tm.a * ctm.a + tm.b * ctm.c, tm.a * ctm.b + tm.b * ctm.d);
        let mut along = 0.0f64;
        let mut ink = Ink { lim, at: [0.0; 4], ink: 0.0 };
        for bit in bits {
            let s = match bit {
                Bit::Str(s) => s,
                Bit::Shift(n) => {
                    along -= n / 1000.0 * key[8] * key[9];
                    continue;
                }
            };
            if tiny.font.simple().is_some() {
                for piece in s.chunks(PIECE) {
                    for &b in piece {
                        let c = &tiny.codes[usize::from(b)];
                        let c = if c.stamp == tiny.stamp { *c } else { self.learn_tiny(&mut tiny, b) };
                        self.tiny_glyph(&c, &mut ink, x + along * ta, y + along * tb);
                        along += c.advance;
                    }
                    if piece.len() == PIECE && self.out_of_time() {
                        break;
                    }
                }
            } else {
                let mut glyphs = std::mem::take(&mut self.glyphs);
                let mut rest = s;
                while !rest.is_empty() {
                    glyphs.clear();
                    let taken = tiny.font.decode_some(rest, PIECE, &mut glyphs);
                    for g in &glyphs {
                        let c = self.tiny_code(&tiny, g);
                        self.tiny_glyph(&c, &mut ink, x + along * ta, y + along * tb);
                        along += c.advance;
                    }
                    rest = &rest[taken.min(rest.len())..];
                    if taken == 0 || !rest.is_empty() && self.out_of_time() {
                        break;
                    }
                }
                self.glyphs = glyphs;
            }
            if self.stopped {
                break;
            }
        }
        self.lay_ink(&mut ink);
        self.tiny = Some(tiny);
        // Only the origin moves.
        let (e, f) = (along * tm.a + tm.e, along * tm.b + tm.f);
        if e.is_finite() && f.is_finite() {
            (self.text.tm.e, self.text.tm.f) = (e, f);
        }
        true
    }

    /// Finds out whether the text is tiny under matrices and parameters that are not those of the last
    /// tiny text, or in another font.
    #[cold]
    fn measure_tiny(&mut self, key: [f64; 13]) {
        let font = match &self.t.gs.text.font {
            Some(f) => f.clone(),
            None => self.fallback_font(),
        };
        let [a, b, c, d, ma, mb, mc, md, fs, th, ..] = key;
        let em = (fs * th * (a * ma + b * mc)).hypot(fs * th * (a * mb + b * md)).max((fs * (c * ma + d * mc)).hypot(fs * (c * mb + d * md)));
        let small = em < lod::TINY_EM && !font.vertical() && font.type3().is_none();
        match &mut self.tiny {
            Some(t) => {
                t.stamp = t.stamp.wrapping_add(1);
                if t.stamp == 0 {
                    t.codes.fill(TinyCode::default());
                    t.stamp = 1;
                }
                (t.font, t.key, t.small) = (font, key, small);
            }
            None if small => self.tiny = Some(Box::new(Tiny { font, key, small, stamp: 1, codes: vec![TinyCode::default(); 256] })),
            // Not worth the room yet.
            None => {}
        }
    }

    /// What a character of a font with one byte for each lays, kept for the next time.
    #[cold]
    fn learn_tiny(&mut self, tiny: &mut Tiny, b: u8) -> TinyCode {
        let mut c = match tiny.font.simple().and_then(|t| t.get(usize::from(b)).copied()) {
            Some(g) => self.tiny_code(tiny, &g),
            None => TinyCode::default(),
        };
        c.stamp = tiny.stamp;
        tiny.codes[usize::from(b)] = c;
        c
    }

    /// What a glyph of tiny text lays, and how far it moves the origin.
    fn tiny_code(&mut self, tiny: &Tiny, g: &Glyph) -> TinyCode {
        let [a, b, c, d, ma, mb, mc, md, fs, th, rise, char_space, word_space] = tiny.key;
        let mut out = TinyCode::default();
        let advance = (g.advance as f64 * fs + char_space + if g.is_space { word_space } else { 0.0 }) * th;
        if advance.is_finite() {
            out.advance = advance;
        }
        if g.glyph == NO_GLYPH {
            return out;
        }
        let gi = self.glyph_ink(&tiny.font, g.glyph);
        // The matrix of the glyph, but for where it is.
        let sx = fs * th * g.x_scale as f64;
        let (tc, td) = (c * ma + d * mc, c * mb + d * md);
        let (a, b, c, d) = (sx * (a * ma + b * mc), sx * (a * mb + b * md), fs * tc, fs * td);
        let (x, y) = (gi.cx as f64, gi.cy as f64);
        let (px, py) = (x * a + y * c + rise * tc, x * b + y * d + rise * td);
        let (hw, hh) = (gi.hw as f64, gi.hh as f64);
        let (hx, hy) = (a.abs() * hw + c.abs() * hh, b.abs() * hw + d.abs() * hh);
        let ink = gi.ink as f64 * (a * d - b * c).abs();
        let at = [px - hx, py - hy, px + hx, py + hy];
        if ink.is_finite() && at.iter().all(|v| v.is_finite()) {
            (out.ink, out.at) = (ink, at);
        }
        out
    }

    /// One glyph of tiny text with its origin at (x, y): its ink joins what waits.
    #[inline(always)]
    fn tiny_glyph(&mut self, c: &TinyCode, cx: &mut Ink, x: f64, y: f64) {
        // Written so that each is a single instruction.
        let (min, max) = (|a: f64, b: f64| if a < b { a } else { b }, |a: f64, b: f64| if a > b { a } else { b });
        if !(c.ink > 0.0) {
            return;
        }
        let at = [c.at[0] + x, c.at[1] + y, c.at[2] + x, c.at[3] + y];
        if cx.ink > 0.0 {
            let u = [min(cx.at[0], at[0]), min(cx.at[1], at[1]), max(cx.at[2], at[2]), max(cx.at[3], at[3])];
            if u[2] - u[0] <= 1.0 && u[3] - u[1] <= 1.0 {
                cx.at = u;
                cx.ink += c.ink;
                return;
            }
            self.lay_ink(cx);
        }
        cx.at = at;
        cx.ink = c.ink;
    }

    /// The mask of the letters added to the rasteriser: they do not share borders with anything.
    fn letters(&mut self) -> Mask {
        match self.mask(FillRule::NonZero) {
            Mask::Shape(mut s) => {
                s.lone = true;
                Mask::Shape(s)
            }
            Mask::Cov(c) | Mask::Lone(c) => Mask::Lone(c),
        }
    }

    /// Paints what a text operator gathered. Its shape may take longer alone than there is for the
    /// page, like that of a path: what makes it stops short when the time is out, and the page
    /// stops there.
    fn show_end(&mut self, cx: Show) {
        let within = h1_core::sys::limit(self.deadline);
        self.paint_shown(cx);
        if within.passed() {
            self.stopped = true;
        }
    }

    /// Si el relleno y el trazo de estas letras son la misma tinta opaca, y de todas se sabe por
    /// qué lado queda lo de fuera, ese lado: se pintan de una vez, con el borde de fuera nada más.
    fn swells(&mut self, cx: &Show) -> Option<Vec<Side>> {
        let gs = &self.t.gs;
        let one = gs.fill.rgb == gs.stroke.rgb && gs.fill.pattern.is_none() && gs.fill_alpha >= 1.0 && gs.stroke_alpha >= 1.0;
        if !one || gs.blend != Blend::Normal || gs.smask.is_some() {
            return None;
        }
        if self.sides.len() > MOST_SIDES {
            self.sides.clear();
        }
        let known = &mut self.sides;
        let side = |(path, _): &(Arc<Path>, Matrix)| known.entry(Arc::as_ptr(path) as usize).or_insert_with(|| (path.clone(), outside(path))).1;
        cx.pens.parts().iter().map(side).collect()
    }

    fn paint_shown(&mut self, cx: Show) {
        let stroke = !cx.pens.is_empty();
        // Letters filled and stroked are one object too, like a path.
        let how = if cx.filling && stroke { self.together(&cx.ctm) } else { Together::Apart };
        let waits = how == Together::Apart && self.leaves_for_later(true);
        if waits
            && stroke
            && cx.filling
            && let Some(sides) = self.swells(&cx)
        {
            let line = Self::line_for(&self.t.gs.line, &cx.ctm, self.os * self.dev).into_owned();
            return self.paint_later(Later::swells(cx.pens, sides, line, cx.ctm), true);
        }
        // The outlines to stroke in one, for a stroke that is made now.
        let whole = if stroke && !waits { cx.pens.joined() } else { Path::new() };
        let mut fill = None;
        if cx.filling {
            if how == Together::Apart && self.leaves_for_later(false) {
                // Nothing else is painted with them: their shape can wait.
                self.paint_later(cx.later, false);
            } else {
                cx.later.feed(&mut self.raster);
                fill = Some(self.letters());
            }
        }
        let both = if how == Together::Group { self.begin_both(self.inked(&whole, &cx.ctm, cx.lim)) } else { None };
        let mut under = None;
        if let Some(cov) = fill {
            if how == Together::Under {
                under = Some(cov);
            } else {
                self.paint(cov, false, 1.0);
            }
        }
        if stroke && waits {
            let line = Self::line_for(&self.t.gs.line, &cx.ctm, self.os * self.dev).into_owned();
            self.paint_later(Later::strokes(cx.pens, line, cx.ctm), true);
        } else if stroke {
            let lim = if both.is_some() { self.reach() } else { cx.lim };
            let finest = self.dash_finest(&whole, &cx.ctm, lim);
            let mut line = Self::line_for(&self.t.gs.line, &cx.ctm, self.os * self.dev);
            if finest > line.finest {
                line.to_mut().finest = finest;
            }
            let (cov, tint) = if dashes_many(&whole, &line, &cx.ctm, lim) {
                (Mask::Lone(stroke_parts(&whole, &line, &cx.ctm, &mut self.raster, lim)), 1.0)
            } else {
                self.raster.begin(lim);
                let tint = stroke_into(&whole, &line, &cx.ctm, &mut self.raster);
                (self.letters(), tint)
            };
            match under.take() {
                Some(fill) => self.paint_both(fill, cov, tint as f32),
                None => self.paint(cov, true, tint as f32),
            }
        }
        if let Some(b) = both {
            self.end_both(b);
        }
    }

    /// Lays the ink gathered from tiny glyphs, spread over the box they take.
    fn lay_ink(&mut self, cx: &mut Ink) {
        if cx.ink > 0.0 {
            let (alpha, rgb) = (self.t.gs.fill_alpha, self.t.gs.fill.rgb);
            let mask = self.dab_mask();
            if let Some(tape) = self.t.canvas.dabbing(&self.t.gs.clip, self.t.gs.blend, mask.as_ref()) {
                lod::deposit(tape, &cx.lim, cx.at, cx.ink, alpha, rgb);
            }
        }
        cx.ink = 0.0;
    }

    fn show_str(&mut self, cx: &mut Show, s: &[u8]) {
        if self.sink.is_some() {
            return self.record(cx, s);
        }
        let _p = h1_core::prof!("text.show");
        let mut glyphs = std::mem::take(&mut self.glyphs);
        let mut rest = s;
        // A piece at a time: a string can be longer than there is memory for all its characters,
        // or time to show them.
        while !rest.is_empty() {
            glyphs.clear();
            let taken = cx.font.decode_some(rest, PIECE, &mut glyphs);
            rest = &rest[taken.min(rest.len())..];
            self.show_glyphs(cx, &glyphs);
            if cx.gathered() >= MOST_GATHERED {
                let Some(fresh) = self.show_begin() else { break };
                self.show_end(std::mem::replace(cx, fresh));
                // And painted now: more of the same is on its way.
                if let Some(tape) = self.t.canvas.tape() {
                    tape.press();
                }
            }
            if taken == 0 || !rest.is_empty() && self.out_of_time() {
                break;
            }
        }
        self.glyphs = glyphs;
    }

    /// Shows characters of one string.
    fn show_glyphs(&mut self, cx: &mut Show, glyphs: &[Glyph]) {
        let (fs, th) = (cx.ts.size, cx.ts.h_scale);
        let (vertical, visible, clip, fill, stroke) = (cx.vertical, cx.visible, cx.clip, cx.fill, cx.stroke);
        for g in glyphs {
            if g.glyph != NO_GLYPH && (visible || clip) {
                let (ox, oy) = if vertical { (-(g.v_origin[0] as f64) * fs * th, -(g.v_origin[1] as f64) * fs) } else { (0.0, 0.0) };
                let local = Matrix::new(fs * th * g.x_scale as f64, 0.0, 0.0, fs, ox, oy + cx.ts.rise);
                let user = local.then(&self.text.tm);
                if cx.type3 {
                    if visible && cx.ts.mode != 3 && cx.ts.mode != 7 {
                        let font = cx.font.clone();
                        self.type3_glyph(&font, g.glyph, &user);
                    }
                } else if let Some((outline, bounds)) = cx.font.outline_in(g.glyph) {
                    let dev = user.then(&cx.ctm);
                    if dev.is_finite() && !outline.is_empty() {
                        let b = dev.transform_rect(&bounds);
                        if clip {
                            self.text.clip_used = true;
                        }
                        if b.intersects(&cx.limf) {
                            if fill {
                                cx.filling = true;
                                cx.later.add(outline.clone(), dev, &b);
                            }
                            if clip {
                                self.text.clip.append(&outline, &dev);
                            }
                        }
                        if stroke && b.expand(cx.reach).intersects(&cx.limf) {
                            cx.stroked += outline.pts.len();
                            cx.pens.add(outline.clone(), user, &b);
                        }
                    }
                }
            }
            // Only the origin moves.
            let tm = &mut self.text.tm;
            let (e, f) = if vertical {
                let ty = g.v_advance as f64 * fs + cx.ts.char_space + if g.is_space { cx.ts.word_space } else { 0.0 };
                (ty * tm.c + tm.e, ty * tm.d + tm.f)
            } else {
                let tx = (g.advance as f64 * fs + cx.ts.char_space + if g.is_space { cx.ts.word_space } else { 0.0 }) * th;
                (tx * tm.a + tm.e, tx * tm.b + tm.f)
            };
            if e.is_finite() && f.is_finite() {
                tm.e = e;
                tm.f = f;
            }
        }
    }

    /// Whether the page stops here, asked between the pieces of a string that is very long.
    fn out_of_time(&mut self) -> bool {
        self.clock();
        self.stopped
    }

    /// Runs the procedure of a Type 3 glyph; `user` takes the glyph's text-space unit square
    /// (already scaled by the font size) to user space.
    fn type3_glyph(&mut self, font: &Arc<Font>, code: u32, user: &Matrix) {
        let Some(t3) = font.type3() else { return };
        let Some(proc) = t3.char_proc(code) else { return };
        let m = t3.matrix.then(user).then(&self.t.gs.ctm);
        if !m.is_finite() {
            return;
        }
        let form = self.form(&proc);
        let saved = self.t.gs.clone();
        let no_color = self.t.no_color;
        self.t.gs.ctm = m;
        let res = t3.resources.clone().map(|r| std::mem::replace(&mut self.res, Some(r)));
        self.glyph_depth += 1;
        self.run_form(&form);
        self.glyph_depth -= 1;
        if let Some(r) = res {
            self.res = r;
        }
        self.t.no_color = no_color;
        self.t.gs = saved;
    }
}
