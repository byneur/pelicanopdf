// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Images. The samples come from h1-image already averaged over the pixels they cover; here they are
//! placed on the page: upright ones pixel by pixel, the rest through a texture.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use h1_core::geom::{IRect, Matrix, Rect};
use h1_core::object::{Dict, Name, Object, Stream};
use h1_core::path::Path;
use h1_core::raster::FillRule;
use h1_core::sys::{SharedMut, pool};
use h1_image::{Image, Rows, Straight};

use super::{Cat, Form, Interp, Pattern, Res};
use crate::canvas::{Paint, Shader, Source};
use crate::content::ContentLexer;
use crate::tape::BAND_VALUES;
use crate::tex::{LayerShader, OPAQUE, Tex};

/// Images remembered between uses.
const MAX_IMAGES: usize = 4096;
/// Texels of the texture of a turned image.
const MAX_TEXELS: f64 = 4_194_304.0;
/// A slant below this many pixels across the whole image counts as none.
const UPRIGHT: f64 = 1e-3;

/// All the rows of an image, a few to each thread.
fn all_rows(rows: &Rows) -> Vec<f32> {
    let (w, h) = rows.size();
    let mut px = vec![0.0f32; w * h * 4];
    let out = SharedMut::new(&mut px[..]);
    let bands = h.min(4 * pool().width());
    pool().run(bands, |b| {
        let (from, to) = (b * h / bands, (b + 1) * h / bands);
        // SAFETY: no two bands have a row in common.
        rows.draw(from..to, unsafe { &mut out.get()[from * w * 4..to * w * 4] });
    });
    px
}

/// An image on its side: the rows of the page are its columns.
struct Sideways {
    rect: IRect,
    /// The pixels by rows of the image: as many in each as `rect` has rows.
    px: Vec<f32>,
    /// Whether columns, and rows, of the page run backwards.
    mirror: [bool; 2],
    /// Nothing is seen through any of them.
    opaque: OnceLock<bool>,
}

impl Shader for Sideways {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        note(self.px.as_ptr() as usize, std::mem::size_of_val(&self.px[..]));
    }

    fn hides(&self, r: IRect) -> bool {
        !r.is_empty() && r.intersect(&self.rect) == r && *self.opaque.get_or_init(|| self.px.as_chunks::<4>().0.iter().all(|p| p[3] >= OPAQUE))
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let r = &self.rect;
        out.fill(0.0);
        let (a, b) = (x0.max(r.x0), (x0 + (out.len() / 4) as i32).min(r.x1));
        if y < r.y0 || y >= r.y1 || a >= b {
            return;
        }
        let (w, h) = (r.width() as usize, r.height() as usize);
        let at = (y - r.y0) as usize;
        let at = if self.mirror[1] { h - 1 - at } else { at };
        let px = self.px.as_chunks::<4>().0;
        let from = (a - r.x0) as usize;
        for (k, o) in out.as_chunks_mut::<4>().0[(a - x0) as usize..(b - x0) as usize].iter_mut().enumerate() {
            let line = if self.mirror[0] { w - 1 - from - k } else { from + k };
            *o = px[line * h + at];
        }
    }
}

/// The texels of a turned image: premultiplied, as they are, or summed for boxes that take many.
enum Texels {
    Plain { px: Vec<f32>, w: usize, h: usize },
    Sums(Tex),
}

/// Half a box, in texels, up to which its texels are added up one by one.
const SMALL_BOX: f64 = 4.0;

impl Texels {
    fn size(&self) -> (f64, f64) {
        match self {
            Texels::Plain { w, h, .. } => (*w as f64, *h as f64),
            Texels::Sums(t) => (t.w as f64, t.h as f64),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Texels::Plain { px, .. } => std::mem::size_of_val(&px[..]),
            Texels::Sums(t) => t.bytes(),
        }
    }

    /// Mean premultiplied colour of a box, not empty, that lies within the texture.
    #[inline]
    fn mean(&self, u: (f64, f64), v: (f64, f64)) -> [f32; 4] {
        let (px, w, h) = match self {
            Texels::Plain { px, w, h } => (px.as_chunks::<4>().0, *w, *h),
            Texels::Sums(t) => return t.mean(u.0, v.0, u.1, v.1),
        };
        // From the first texel, how much of each: what is left of a texel after its near side, less
        // what lies beyond the far side of the box.
        let (i0, j0) = ((u.0 as usize).min(w - 1), (v.0 as usize).min(h - 1));
        let (i1, j1) = ((u.1.ceil() as usize).clamp(i0 + 1, w), (v.1.ceil() as usize).clamp(j0 + 1, h));
        let part = |k: usize, s: (f64, f64)| (((k + 1) as f64).min(s.1) - (k as f64).max(s.0)) as f32;
        let mut sum = [0.0f32; 4];
        for j in j0..j1 {
            let mut line = [0.0f32; 4];
            for (i, p) in (i0..).zip(&px[j * w + i0..j * w + i1]) {
                let k = part(i, u);
                for c in 0..4 {
                    line[c] += k * p[c];
                }
            }
            let k = part(j, v);
            for c in 0..4 {
                sum[c] += k * line[c];
            }
        }
        let k = (1.0 / ((u.1 - u.0) * (v.1 - v.0))) as f32;
        sum.map(|s| (s * k).max(0.0))
    }
}

/// A texture seen through an affine map; boxes are cut to the texture, so its border does not fade.
struct TexView {
    tex: Texels,
    /// Device space to texel space.
    inv: Matrix,
    hu: f64,
    hv: f64,
}

impl TexView {
    /// Of `w` × `h` premultiplied texels.
    fn new(px: Vec<f32>, w: usize, h: usize, inv: Matrix) -> TexView {
        // A pixel becomes a parallelogram; a box of its area and proportions stands in for it.
        let mut hu = 0.5 * (inv.a.abs() + inv.c.abs());
        let mut hv = 0.5 * (inv.b.abs() + inv.d.abs());
        let bound = 4.0 * hu * hv;
        let area = inv.det().abs();
        if bound > 0.0 && area > 0.0 && area < bound {
            let s = (area / bound).sqrt();
            hu *= s;
            hv *= s;
        }
        let small = hu <= SMALL_BOX && hv <= SMALL_BOX && w > 0 && h > 0;
        let tex = if small { Texels::Plain { px, w, h } } else { Texels::Sums(Tex::new(&px, w, h, false)) };
        TexView { tex, inv, hu: hu.max(1e-3), hv: hv.max(1e-3) }
    }
}

/// `[lo, hi]` cut to `[0, size]`, never thinner than `min`.
fn cut(lo: f64, hi: f64, size: f64, min: f64) -> (f64, f64) {
    let (a, b) = (lo.clamp(0.0, size), hi.clamp(0.0, size));
    if b - a >= min {
        return (a, b);
    }
    let mid = (0.5 * (lo + hi)).clamp(0.5 * min, (size - 0.5 * min).max(0.5 * min));
    ((mid - 0.5 * min).max(0.0), (mid + 0.5 * min).min(size))
}

impl Shader for TexView {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        note(self as *const TexView as usize, self.tex.bytes());
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let m = &self.inv;
        let (w, h) = self.tex.size();
        let fy = y as f64 + 0.5;
        for (i, o) in out.chunks_exact_mut(4).enumerate() {
            let fx = (x0 + i as i32) as f64 + 0.5;
            let u = m.a * fx + m.c * fy + m.e;
            let v = m.b * fx + m.d * fy + m.f;
            if !(u.is_finite() && v.is_finite()) {
                o.fill(0.0);
                continue;
            }
            let c = self.tex.mean(cut(u - self.hu, u + self.hu, w, 2e-3), cut(v - self.hv, v + self.hv, h, 2e-3));
            if c[3] > 1e-6 {
                let k = 1.0 / c[3];
                o[0] = (c[0] * k).min(1.0);
                o[1] = (c[1] * k).min(1.0);
                o[2] = (c[2] * k).min(1.0);
                o[3] = c[3].min(1.0);
            } else {
                o.fill(0.0);
            }
        }
    }
}

/// An image whose rows run along those of the device, drawn from its samples as its rows are asked
/// for, a few at a time: its pixels are never all held, and they are those of a [`LayerShader`] made
/// of the whole of it.
struct ImageRows {
    rect: IRect,
    rows: Rows,
    /// Whether its columns run from the right of the device to the left, and whether its rows run
    /// from the bottom up: the rows that are drawn are then put the other way round.
    back: (bool, bool),
    /// What tells it from every other there has been.
    id: u64,
    /// As that of a [`LayerShader`].
    solid: OnceLock<IRect>,
}

/// The rows of an image that a thread made last: those of the band that it is painting.
#[derive(Default)]
struct Kept {
    /// Whose they are; nobody's at zero.
    id: u64,
    y0: i32,
    y1: i32,
    px: Vec<f32>,
}

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::new(Kept::default());
}

/// Images drawn by rows so far.
static DRAWN: AtomicU64 = AtomicU64::new(0);

impl ImageRows {
    fn new(rect: IRect, rows: Rows, back: (bool, bool)) -> ImageRows {
        ImageRows { rect, rows, back, id: DRAWN.fetch_add(1, Ordering::Relaxed) + 1, solid: OnceLock::new() }
    }

    /// The part of `rect` left when the rows and columns at its edges that let something be seen
    /// through them are taken away.
    fn solid(&self) -> IRect {
        *self.solid.get_or_init(|| {
            let r = self.rect;
            let (across, down) = self.rows.covers();
            let (w, h) = (across.len(), down.len());
            if w == 0 || h == 0 || self.rows.sheer() {
                return IRect::EMPTY;
            }
            let hides = |x: usize, y: usize| (across[x] * down[y]) as f32 >= OPAQUE;
            let (mx, my) = (w / 2, h / 2);
            let (Some(x0), Some(y0)) = ((0..w).find(|&x| hides(x, my)), (0..h).find(|&y| hides(mx, y))) else {
                return IRect::EMPTY;
            };
            let x1 = (x0..w).rev().find(|&x| hides(x, my)).map_or(x0, |x| x + 1);
            let y1 = (y0..h).rev().find(|&y| hides(mx, y)).map_or(y0, |y| y + 1);
            // The opacity of a pixel is that of its column times that of its row: where the least
            // of the ones and the least of the others make a pixel that hides, every pixel does.
            let least = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
            if ((least(&across[x0..x1]) * least(&down[y0..y1])) as f32) < OPAQUE {
                return IRect::EMPTY;
            }
            // Counted so far as the image has them; on the device from the other end when it is
            // the other way round.
            let (x0, x1) = if self.back.0 { (w - x1, w - x0) } else { (x0, x1) };
            let (y0, y1) = if self.back.1 { (h - y1, h - y0) } else { (y0, y1) };
            IRect { x0: r.x0 + x0 as i32, y0: r.y0 + y0 as i32, x1: r.x0 + x1 as i32, y1: r.y0 + y1 as i32 }
        })
    }
}

impl Shader for ImageRows {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        for (id, bytes) in self.rows.held() {
            note(id, bytes);
        }
    }

    fn hides(&self, r: IRect) -> bool {
        let s = self.solid();
        !r.is_empty() && r.x0 >= s.x0 && r.y0 >= s.y0 && r.x1 <= s.x1 && r.y1 <= s.y1
    }

    fn light(&self) -> bool {
        true
    }

    fn show(&self, y: i32, x0: i32, n: usize, until: i32, with: &mut dyn FnMut(&[f32])) -> bool {
        let r = &self.rect;
        if y < r.y0 || y >= r.y1 || x0 < r.x0 || n > (r.x1 - x0).max(0) as usize {
            return false;
        }
        let w = r.width() as usize;
        KEPT.with(|k| {
            let k = &mut *k.borrow_mut();
            if k.id != self.id || y < k.y0 || y >= k.y1 {
                // The rows that are to be asked for, and no more of them than a band of the tape has.
                let most = (BAND_VALUES as usize / (4 * w)).max(1) as i32;
                let end = until.min(r.y1).min(y.saturating_add(most)).max(y + 1);
                k.id = 0;
                k.px.resize((end - y) as usize * w * 4, 0.0);
                let (a, b) = ((y - r.y0) as usize, (end - r.y0) as usize);
                let h = r.height() as usize;
                self.rows.draw(if self.back.1 { h - b..h - a } else { a..b }, &mut k.px);
                match self.back {
                    (false, false) => {}
                    // Every pixel the other way round is both at once.
                    (true, true) => k.px.as_chunks_mut::<4>().0.reverse(),
                    (true, false) => k.px.chunks_exact_mut(w * 4).for_each(|row| row.as_chunks_mut::<4>().0.reverse()),
                    (false, true) => {
                        let n = b - a;
                        for i in 0..n / 2 {
                            let (head, tail) = k.px.split_at_mut((n - 1 - i) * w * 4);
                            head[i * w * 4..][..w * 4].swap_with_slice(&mut tail[..w * 4]);
                        }
                    }
                }
                (k.id, k.y0, k.y1) = (self.id, y, end);
            }
            let at = ((y - k.y0) as usize * w + (x0 - r.x0) as usize) * 4;
            with(&k.px[at..at + n * 4]);
        });
        true
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let r = &self.rect;
        let n = out.len() / 4;
        let (a, b) = (x0.max(r.x0), x0.saturating_add(n as i32).min(r.x1));
        if y < r.y0 || y >= r.y1 || a >= b {
            out.fill(0.0);
            return;
        }
        let (from, to) = ((a - x0) as usize * 4, (b - x0) as usize * 4);
        out[..from].fill(0.0);
        out[to..].fill(0.0);
        let mid = &mut out[from..to];
        self.show(y, a, (b - a) as usize, i32::MAX, &mut |src| mid.copy_from_slice(src));
    }
}

/// The colours of one source through the opacity of another: a stencil filled with a pattern.
struct Through {
    shape: Arc<dyn Shader>,
    ink: Arc<dyn Shader>,
}

impl Shader for Through {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        self.shape.holds(note);
        self.ink.holds(note);
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        self.ink.row(y, x0, out);
        let mut shape = vec![0.0f32; out.len()];
        self.shape.row(y, x0, &mut shape);
        for (o, s) in out.chunks_exact_mut(4).zip(shape.chunks_exact(4)) {
            o[3] *= s[3];
        }
    }
}

/// Most images decoded, and most forms looked into for them, before the page is run; and how deep.
const MOST_AHEAD: usize = 64;
const DEEP_AHEAD: u32 = 6;
/// Most bytes of content of the forms looked into: they stay in memory from then on.
const MOST_LOOKED: usize = 4 << 20;

/// What is known so far when looking for images: the forms looked into, the images found, and the bytes
/// of content that can still be looked into.
struct Look {
    seen: Vec<usize>,
    found: Vec<Arc<Image>>,
    left: usize,
}

/// Dónde empieza `op` en `s` por primera vez. Casi ningún byte es su primera letra: solo donde lo es se
/// miran las demás.
fn find(s: &[u8], op: &[u8]) -> Option<usize> {
    let (&first, rest) = op.split_first()?;
    let mut at = 0;
    while let Some(k) = s[at..].iter().position(|&b| b == first) {
        at += k + 1;
        if s[at..].starts_with(rest) {
            return Some(at - 1);
        }
    }
    None
}

/// The names that `content` gives right before the operator `op`, each once.
fn names_before(content: &[u8], op: &[u8]) -> Vec<Name> {
    let space = |b: &u8| matches!(b, 0 | 9 | 10 | 12 | 13 | 32);
    let mut names: Vec<Name> = Vec::new();
    let mut at = 1;
    while let Some(k) = content.get(at..).and_then(|rest| find(rest, op)) {
        let here = at + k;
        at = here + op.len();
        if content.get(at).is_some_and(|b| !space(b)) {
            continue;
        }
        let before = &content[here.saturating_sub(128)..here];
        let Some(end) = before.iter().rposition(|b| !space(b)) else { continue };
        let Some(slash) = before[..=end].iter().rposition(|&b| b == b'/') else { continue };
        let name = &before[slash + 1..=end];
        if name.is_empty() || name.iter().any(|b| space(b) || *b == b'#') || names.iter().any(|n| n.as_bytes() == name) {
            continue;
        }
        names.push(Name::new(name));
        if names.len() == MOST_AHEAD {
            break;
        }
    }
    names
}

/// Bytes of an inline image without filters, from its dictionary alone.
fn inline_len(d: &Dict) -> Option<usize> {
    let get = |short: &[u8], long: &[u8]| d.get(short).or_else(|| d.get(long));
    if get(b"F", b"Filter").is_some() {
        return None;
    }
    let side = |o: Option<&Object>| o.and_then(|o| o.as_int()).filter(|v| (1..=1 << 24).contains(v)).map(|v| v as usize);
    let w = side(get(b"W", b"Width"))?;
    let h = side(get(b"H", b"Height"))?;
    let bits = if get(b"IM", b"ImageMask").and_then(|o| o.as_bool()) == Some(true) {
        1
    } else {
        let bpc = get(b"BPC", b"BitsPerComponent").and_then(|o| o.as_int()).filter(|v| matches!(v, 1 | 2 | 4 | 8 | 16))? as usize;
        let cs = get(b"CS", b"ColorSpace")?;
        let name = match cs {
            Object::Array(a) => a.first().and_then(|o| o.as_name()).filter(|n| matches!(*n, b"I" | b"Indexed"))?,
            o => o.as_name()?,
        };
        let n = match name {
            b"G" | b"DeviceGray" | b"CalGray" | b"I" | b"Indexed" => 1,
            b"RGB" | b"DeviceRGB" | b"CalRGB" | b"Lab" => 3,
            b"CMYK" | b"DeviceCMYK" => 4,
            _ => return None,
        };
        bpc * n
    };
    w.checked_mul(bits)?.div_ceil(8).checked_mul(h)
}

impl Interp<'_> {
    /// The images that running `content` is likely to draw, with those of the forms, patterns and soft
    /// masks it names. It need not be exact: one that is missed is decoded when its turn comes.
    pub(super) fn images_in(&mut self, content: &[u8]) -> Vec<Arc<Image>> {
        let mut look = Look { seen: Vec::new(), found: Vec::new(), left: MOST_LOOKED };
        self.look_for_images(content, 0, &mut look);
        look.found
    }

    fn look_for_images(&mut self, content: &[u8], depth: u32, look: &mut Look) {
        for (op, cat) in [(&b"Do"[..], Cat::XObject), (b"gs", Cat::ExtGState), (b"scn", Cat::Pattern)] {
            let Some(names) = self.res.as_ref().and_then(|r| self.doc.key_dict(r, cat.key())) else { continue };
            for name in names_before(content, op).iter().filter(|n| names.contains(n.as_bytes())) {
                if look.found.len() >= MOST_AHEAD || look.left == 0 {
                    return;
                }
                let forms: Vec<Arc<Form>> = match self.lookup(cat, name) {
                    Res::Image(s) if s.dict.get(b"OC").is_none() => {
                        if let Some(i) = self.image(&s)
                            && !look.found.iter().any(|f| Arc::ptr_eq(f, &i))
                        {
                            look.found.push(i);
                        }
                        continue;
                    }
                    Res::Form(f) if f.oc.is_none() => vec![f],
                    Res::ExtG(g) => g.smask.iter().flatten().map(|m| m.form.clone()).collect(),
                    Res::Pattern(p) => match &*p {
                        Pattern::Tiling(t) => vec![t.form.clone()],
                        _ => continue,
                    },
                    _ => continue,
                };
                for f in forms {
                    if depth >= DEEP_AHEAD || look.seen.len() >= MOST_AHEAD || look.seen.contains(&f.key) {
                        continue;
                    }
                    look.seen.push(f.key);
                    look.left = look.left.saturating_sub(f.content.len());
                    let res = f.resources.clone().or_else(|| self.res.clone());
                    let outer = std::mem::replace(&mut self.res, res);
                    self.look_for_images(&f.content, depth + 1, look);
                    self.res = outer;
                }
            }
        }
    }

    /// The image of a stream, remembered.
    pub(super) fn image(&mut self, s: &Arc<Stream>) -> Option<Arc<Image>> {
        if s.id.num == 0 {
            return Image::load(self.doc, s, self.res.as_deref()).map(Arc::new);
        }
        if let Some(i) = self.cache.image(&s.id) {
            return i;
        }
        let i = Image::load(self.doc, s, self.res.as_deref()).map(Arc::new);
        self.cache.keep_image(s.id, i.clone(), MAX_IMAGES);
        i
    }

    pub(super) fn do_image(&mut self, s: &Arc<Stream>) {
        if self.hidden() {
            return;
        }
        if let Some(img) = self.image(s) {
            self.paint_image(&img);
            if s.id.num != 0 {
                self.cache.weigh_image(&s.id, img.kept());
            }
            // Its samples are made as it is painted, and one whose time ran out meanwhile is not.
            self.clock();
        }
    }

    pub(super) fn do_inline_image(&mut self, dict: Dict, lx: &mut ContentLexer<'_>) {
        let data = lx.inline_data(inline_len(&dict));
        if self.hidden() {
            return;
        }
        if let Some(img) = Image::load_inline(self.doc, &dict, data, self.res.as_deref()) {
            self.paint_image(&img);
            self.clock();
        }
    }

    fn paint_image(&mut self, img: &Image) {
        let _p = h1_core::prof!("image");
        self.clock();
        if img.width == 0 || img.height == 0 || !img.marks() {
            return;
        }
        let (iw, ih) = (img.width as f64, img.height as f64);
        let ctm = self.t.gs.ctm;
        // Samples, counted from the top left corner, to device space.
        let m = Matrix::new(1.0 / iw, 0.0, 0.0, -1.0 / ih, 0.0, 1.0).then(&ctm);
        if !m.is_finite() {
            return;
        }
        let region = IRect::covering(&ctm.transform_rect(&Rect::new(0.0, 0.0, 1.0, 1.0))).intersect(&self.reach());
        if region.is_empty() {
            return;
        }
        if img.width == 1 && img.height == 1 && !img.has_alpha && self.paint_sample(img, region) {
            return;
        }
        let across = m.b.abs() * iw < UPRIGHT && m.c.abs() * ih < UPRIGHT && m.a != 0.0 && m.d != 0.0;
        let turned = m.a.abs() * iw < UPRIGHT && m.d.abs() * ih < UPRIGHT && m.b != 0.0 && m.c != 0.0;
        if across || turned {
            if let Some(sh) = self.image_upright(img, &m, region, turned) {
                let clip = self.t.gs.clip.intersect_rect(region);
                self.image_ink(img, sh, |me, p| me.t.canvas.fill_clip(&clip, p));
            }
        } else if let Some(sh) = self.image_view(img, &m, region) {
            let mut edge = Path::new();
            edge.rect(0.0, 0.0, 1.0, 1.0);
            self.raster.begin(region);
            edge.fill_into(&ctm, &mut self.raster);
            let cov = self.mask(FillRule::NonZero);
            self.image_ink(img, Arc::new(sh), |me, p| me.t.canvas.fill_mask(cov, &me.t.gs.clip, p));
        }
    }

    /// An image of one sample with no opacity of its own is its colour all over its square, and a
    /// stencil of one sample is that square or nothing: a fill, with no pixels to make for it, that
    /// goes the way fills go. Says whether it is painted.
    fn paint_sample(&mut self, img: &Image, lim: IRect) -> bool {
        let Some(pm) = img.render(self.doc, [0.0, 0.0, 1.0, 1.0], 1, 1, self.t.gs.fill.rgb, self.deadline) else {
            return false;
        };
        let [r, g, b, a] = [pm.data[0], pm.data[1], pm.data[2], pm.data[3]];
        if img.is_mask && a <= 0.0 {
            return true;
        }
        if a != 1.0 {
            return false;
        }
        let mut edge = Path::new();
        edge.rect(0.0, 0.0, 1.0, 1.0);
        // A stencil lets the fill of the state through; anything else brings its own colour.
        let own = (!img.is_mask).then(|| {
            let fill = &mut self.t.gs.fill;
            (std::mem::replace(&mut fill.rgb, [r, g, b]), fill.pattern.take())
        });
        if let Some(cov) = self.fill_cover(&edge, FillRule::NonZero, lim, true) {
            self.paint(cov, false, 1.0);
        }
        if let Some((rgb, pattern)) = own {
            let fill = &mut self.t.gs.fill;
            (fill.rgb, fill.pattern) = (rgb, pattern);
        }
        true
    }

    /// Paints with the image as the source, or with the fill pattern through it when it is a stencil.
    fn image_ink(&mut self, img: &Image, sh: Arc<dyn Shader>, put: impl FnOnce(&mut Self, &Paint<'_>)) {
        let mask = self.current_mask();
        let (alpha, blend) = (self.t.gs.fill_alpha, self.t.gs.blend);
        let pattern = if img.is_mask { self.t.gs.fill.pattern.clone() } else { None };
        match pattern {
            None => put(self, &Paint { src: Source::Shader(&sh), alpha, blend, smask: mask.as_ref() }),
            Some(pat) => {
                let rgb = self.t.gs.fill.rgb;
                let region = self.reach();
                if let Some(ink) = self.pattern_shader(&pat, rgb, region) {
                    let both: Arc<dyn Shader> = Arc::new(Through { shape: sh, ink });
                    put(self, &Paint { src: Source::Shader(&both), alpha, blend, smask: mask.as_ref() });
                }
            }
        }
    }

    /// An image whose rows run along the rows of the device, or along its columns (`turned`): every
    /// pixel of `region` gets the exact mean of what it covers.
    fn image_upright(&mut self, img: &Image, m: &Matrix, region: IRect, turned: bool) -> Option<Arc<dyn Shader>> {
        // Device x and y each depend on one image axis: `k` pixels a sample, from `o`.
        let (kx, ky) = if turned { (m.c, m.b) } else { (m.a, m.d) };
        let span = |k: f64, o: f64, lo: i32, hi: i32| {
            let (a, b) = ((lo as f64 - o) / k, (hi as f64 - o) / k);
            (a.min(b), a.max(b))
        };
        let (xa, xb) = span(kx, m.e, region.x0, region.x1);
        let (ya, yb) = span(ky, m.f, region.y0, region.y1);
        let (w, h) = (region.width() as u32, region.height() as u32);
        let fill = self.t.gs.fill.rgb;
        let (src, pw, ph) = if turned { ([ya, xa, yb, xb], h, w) } else { ([xa, ya, xb, yb], w, h) };
        // The pixels of one that lets nothing through can be made as they are asked for, whichever way
        // its rows run.
        let pm = match img.render_straight(self.doc, src, pw, ph, fill, true, self.deadline)? {
            Straight::Rows(rows) if !turned => return Some(Arc::new(ImageRows::new(region, rows, (kx < 0.0, ky < 0.0)))),
            Straight::Rows(rows) => all_rows(&rows),
            Straight::Pixels(pm) => pm.data,
        };
        if turned {
            // As the image has them, for whoever paints to pick from.
            return Some(Arc::new(Sideways { rect: region, px: pm, mirror: [kx < 0.0, ky < 0.0], opaque: OnceLock::new() }));
        }
        let (w, h) = (w as usize, h as usize);
        let mut data = pm;
        if ky < 0.0 {
            let (top, end) = data.split_at_mut(h / 2 * w * 4);
            for (a, b) in top.chunks_exact_mut(w * 4).zip(end.chunks_exact_mut(w * 4).rev()) {
                a.swap_with_slice(b);
            }
        }
        if kx < 0.0 {
            for row in data.chunks_exact_mut(w * 4) {
                row.as_chunks_mut::<4>().0.reverse();
            }
        }
        Some(Arc::new(LayerShader::new(region, data)))
    }

    /// An image at any angle: the part of it that shows, as a texture at about the resolution of the
    /// device.
    fn image_view(&mut self, img: &Image, m: &Matrix, region: IRect) -> Option<TexView> {
        let inv = m.invert()?;
        let (iw, ih) = (img.width as f64, img.height as f64);
        let seen = inv.transform_rect(&region.to_rect()).intersect(&Rect::new(0.0, 0.0, iw, ih));
        if seen.is_empty() || !(seen.width() > 0.0 && seen.height() > 0.0) {
            return None;
        }
        let src = Rect::new(seen.x0.floor(), seen.y0.floor(), seen.x1.ceil().min(iw), seen.y1.ceil().min(ih));
        // Two texels for each pixel when the image is reduced; its own samples when it is enlarged.
        let mut tw = (src.width() * (2.0 * m.a.hypot(m.b)).min(1.0)).ceil().max(1.0);
        let mut th = (src.height() * (2.0 * m.c.hypot(m.d)).min(1.0)).ceil().max(1.0);
        let over = tw * th / MAX_TEXELS;
        if over > 1.0 {
            let k = over.sqrt();
            tw = (tw / k).floor().max(1.0);
            th = (th / k).floor().max(1.0);
        }
        let fill = self.t.gs.fill.rgb;
        let pm = img.render(self.doc, [src.x0, src.y0, src.x1, src.y1], tw as u32, th as u32, fill, self.deadline)?;
        let to_tex = Matrix::translate(-src.x0, -src.y0).then(&Matrix::scale(tw / src.width(), th / src.height()));
        Some(TexView::new(pm.data, tw as usize, th as usize, inv.then(&to_tex)))
    }
}
