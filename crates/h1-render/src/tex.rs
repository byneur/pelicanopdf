// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Rendered content kept for sampling: pattern cells and cached forms
//! (textures in their own space, sampled through an affine map with a box
//! filter) and device-space layers used as paint sources.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use h1_core::geom::{IRect, Matrix};
use h1_core::sys::{SharedMut, pool};

use crate::canvas::Shader;
use crate::tape::{BAND_VALUES, PARTS_WORTH};

/// Texels desde los que compensa repartir las sumas de una textura.
const WORTH: usize = 1 << 15;
/// Columnas que se suman juntas de arriba abajo.
const ABREAST: usize = 64;

/// Lo que da a cada hilo quien mira una textura girada: mil píxeles.
const TURNED_VALUES: usize = 1 << 12;

/// The least alpha taken for opaque: sums of parts that make a whole fall short of it by their
/// rounding, and no further.
pub(crate) const OPAQUE: f32 = 1.0 - 1e-5;

/// A premultiplied RGBA texture stored as a summed-area table, so the mean
/// over any axis-aligned box costs the same whatever its size. That is what
/// makes a cell far smaller than a pixel come out as its mean colour.
pub struct Tex {
    pub w: usize,
    pub h: usize,
    /// `(w + 1) × (h + 1)` entries of four sums each.
    sat: Vec<f64>,
    pub periodic: bool,
    /// No texel lets anything be seen through it.
    pub opaque: bool,
    /// Lo que suma cada fila por su lado hasta cada texel, `(w + 1) × h`: se hace al pedirlo.
    rows: OnceLock<Vec<[f32; 4]>>,
    /// La misma a la mitad por lado: se hace al pedirla.
    half: OnceLock<Arc<Tex>>,
}

impl Tex {
    /// Builds the table from premultiplied RGBA pixels (`w × h × 4`).
    pub fn new(px: &[f32], w: usize, h: usize, periodic: bool) -> Tex {
        let sw = w + 1;
        let mut sat = vec![0.0f64; sw * (h + 1) * 4];
        let pool = pool();
        // Primero cada fila por su lado, y luego lo de arriba abajo por columnas: son las mismas
        // sumas en el mismo orden que yendo fila a fila, así que da igual quién las haga.
        let parts = if w * h < WORTH { 1 } else { h.min(4 * pool.threads()) };
        let opaque = AtomicBool::new(w > 0 && h > 0);
        {
            let cells = SharedMut::new(&mut sat[..]);
            pool.run(parts, |i| {
                let (from, to) = (h * i / parts, h * (i + 1) / parts);
                // SAFETY: cada parte escribe solo en sus filas, que no son de ninguna otra.
                let sat = unsafe { &mut cells.get()[(from + 1) * sw * 4..(to + 1) * sw * 4] };
                let mut all = true;
                for y in from..to {
                    let row = &px[y * w * 4..][..w * 4];
                    let out = &mut sat[(y - from) * sw * 4 + 4..][..w * 4];
                    let mut acc = [0.0f64; 4];
                    for (o, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<4>().0) {
                        for j in 0..4 {
                            acc[j] += s[j] as f64;
                        }
                        *o = acc;
                        all &= s[3] >= OPAQUE;
                    }
                }
                if !all {
                    opaque.store(false, Ordering::Relaxed);
                }
            });
        }
        let parts = if parts == 1 { 1 } else { w.div_ceil(ABREAST).min(4 * pool.threads()) };
        {
            let cells = SharedMut::new(&mut sat[..]);
            pool.run(parts, |i| {
                let (from, to) = ((w * i / parts + 1) * 4, (w * (i + 1) / parts + 1) * 4);
                for y in 2..=h {
                    // SAFETY: cada parte lee y escribe solo en sus columnas, y las dos filas son otras.
                    let (up, at) = unsafe {
                        let p = cells.get().as_mut_ptr();
                        (std::slice::from_raw_parts(p.add((y - 1) * sw * 4 + from), to - from), std::slice::from_raw_parts_mut(p.add(y * sw * 4 + from), to - from))
                    };
                    for (a, u) in at.iter_mut().zip(up) {
                        *a += u;
                    }
                }
            });
        }
        let opaque = opaque.into_inner();
        Tex { w, h, sat, periodic, opaque, rows: OnceLock::new(), half: OnceLock::new() }
    }

    /// Con las sumas de cada fila, que las pide quien la mira girada.
    pub fn bytes(&self) -> usize {
        self.sat.len() * if self.periodic { 12 } else { 8 }
    }

    /// La textura a la mitad por lado, cada texel la media de cuatro. Con lados pares.
    fn half(&self) -> &Arc<Tex> {
        self.half.get_or_init(|| {
            let (w, h, sw) = (self.w / 2, self.h / 2, self.w + 1);
            let sat = self.sat.as_chunks::<4>().0;
            let mut px = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let (up, at) = (&sat[2 * y * sw..][..sw], &sat[(2 * y + 2) * sw..][..sw]);
                for x in 0..w {
                    px.extend((0..4).map(|q| (0.25 * ((at[2 * x + 2][q] - at[2 * x][q]) - (up[2 * x + 2][q] - up[2 * x][q]))) as f32));
                }
            }
            Arc::new(Tex::new(&px, w, h, self.periodic))
        })
    }

    /// Ver `rows`. Si lo pide quien va a repartir lo que venga después, lo hacen entre todos; si lo pide
    /// uno de ellos, lo hace él y los demás lo esperan.
    pub fn rows(&self) -> &[[f32; 4]] {
        self.rows.get_or_init(|| {
            let (sw, h) = (self.w + 1, self.h);
            let mut out = vec![[0.0f32; 4]; sw * h];
            let sat = self.sat.as_chunks::<4>().0;
            let parts = if self.w * h < WORTH { 1 } else { h.min(4 * pool().threads()) };
            let cells = SharedMut::new(&mut out[..]);
            pool().run(parts, |i| {
                let (from, to) = (h * i / parts, h * (i + 1) / parts);
                // SAFETY: cada parte escribe solo en sus filas, que no son de ninguna otra.
                let out = unsafe { &mut cells.get()[from * sw..to * sw] };
                for ((row, up), at) in out.chunks_exact_mut(sw).zip(sat[from * sw..].chunks_exact(sw)).zip(sat[(from + 1) * sw..].chunks_exact(sw)) {
                    for ((o, a), b) in row.iter_mut().zip(up).zip(at) {
                        *o = std::array::from_fn(|q| (b[q] - a[q]) as f32);
                    }
                }
            });
            out
        })
    }

    /// Integral of the texture over `[0, x] × [0, y]`, with `0 ≤ x ≤ w` and
    /// `0 ≤ y ≤ h`.
    #[inline]
    fn integral(&self, x: f64, y: f64) -> [f64; 4] {
        let sw = self.w + 1;
        let xi = (x as usize).min(self.w);
        let yi = (y as usize).min(self.h);
        let fx = x - xi as f64;
        let fy = y - yi as f64;
        let xj = (xi + 1).min(self.w);
        let yj = (yi + 1).min(self.h);
        let a = &self.sat[(yi * sw + xi) * 4..][..4];
        let b = &self.sat[(yi * sw + xj) * 4..][..4];
        let c = &self.sat[(yj * sw + xi) * 4..][..4];
        let d = &self.sat[(yj * sw + xj) * 4..][..4];
        let mut out = [0.0; 4];
        for j in 0..4 {
            let top = a[j] + (b[j] - a[j]) * fx;
            let bot = c[j] + (d[j] - c[j]) * fx;
            out[j] = top + (bot - top) * fy;
        }
        out
    }

    /// The same integral for any real corner of a periodic texture.
    #[inline]
    fn integral_periodic(&self, x: f64, y: f64) -> [f64; 4] {
        let (w, h) = (self.w as f64, self.h as f64);
        let kx = (x / w).floor();
        let ky = (y / h).floor();
        let rx = (x - kx * w).clamp(0.0, w);
        let ry = (y - ky * h).clamp(0.0, h);
        let total = self.integral(w, h);
        let col = self.integral(w, ry);
        let row = self.integral(rx, h);
        let rest = self.integral(rx, ry);
        let mut out = [0.0; 4];
        for j in 0..4 {
            out[j] = kx * ky * total[j] + kx * col[j] + ky * row[j] + rest[j];
        }
        out
    }

    /// Sum of row `j` from its start to `x`, with `0 ≤ x ≤ w`.
    #[inline]
    fn row_to(&self, j: usize, x: f64) -> [f64; 4] {
        let sw = self.w + 1;
        let xi = (x as usize).min(self.w);
        let xj = (xi + 1).min(self.w);
        let fx = x - xi as f64;
        let (up, at) = (j * sw, (j + 1) * sw);
        let mut out = [0.0; 4];
        for q in 0..4 {
            let a = self.sat[(at + xi) * 4 + q] - self.sat[(up + xi) * 4 + q];
            let b = self.sat[(at + xj) * 4 + q] - self.sat[(up + xj) * 4 + q];
            out[q] = a + (b - a) * fx;
        }
        out
    }

    /// Integral over `[x0, x1]` of the row of texels `j`, wherever they lie.
    #[inline]
    pub fn row_sum(&self, j: i64, x0: f64, x1: f64) -> [f64; 4] {
        let (w, h) = (self.w as f64, self.h as i64);
        if !(x1 > x0) || self.w == 0 || h == 0 {
            return [0.0; 4];
        }
        let mut out = [0.0; 4];
        if !self.periodic {
            if j < 0 || j >= h {
                return out;
            }
            let (a, b) = (x0.clamp(0.0, w), x1.clamp(0.0, w));
            if b > a {
                let (p, q) = (self.row_to(j as usize, a), self.row_to(j as usize, b));
                for i in 0..4 {
                    out[i] = q[i] - p[i];
                }
            }
            return out;
        }
        let j = j.rem_euclid(h) as usize;
        let shift = (x0 / w).floor() * w;
        let (a, b) = ((x0 - shift).clamp(0.0, w), x1 - shift);
        let p = self.row_to(j, a);
        if b <= w {
            let q = self.row_to(j, b);
            for i in 0..4 {
                out[i] = q[i] - p[i];
            }
        } else {
            let turns = (b / w).floor();
            let (whole, q) = (self.row_to(j, w), self.row_to(j, (b - turns * w).clamp(0.0, w)));
            for i in 0..4 {
                out[i] = turns * whole[i] + q[i] - p[i];
            }
        }
        out
    }

    /// Mean premultiplied colour over the box, in texel units.
    #[inline]
    pub fn mean(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> [f32; 4] {
        let area = (x1 - x0) * (y1 - y0);
        if !(area > 0.0) || !area.is_finite() {
            return [0.0; 4];
        }
        let (a, b, c, d) = if self.periodic {
            // Far from the origin the sums lose their low bits: bring the box near it first.
            let (w, h) = (self.w as f64, self.h as f64);
            let sx = (x0 / w).floor() * w;
            let sy = (y0 / h).floor() * h;
            let (x0, x1, y0, y1) = (x0 - sx, x1 - sx, y0 - sy, y1 - sy);
            if x1 <= w && y1 <= h {
                // Within one period, as most boxes are.
                (self.integral(x1, y1), self.integral(x0, y1), self.integral(x1, y0), self.integral(x0, y0))
            } else {
                (self.integral_periodic(x1, y1), self.integral_periodic(x0, y1), self.integral_periodic(x1, y0), self.integral_periodic(x0, y0))
            }
        } else {
            let (w, h) = (self.w as f64, self.h as f64);
            let (cx0, cx1) = (x0.clamp(0.0, w), x1.clamp(0.0, w));
            let (cy0, cy1) = (y0.clamp(0.0, h), y1.clamp(0.0, h));
            if cx0 >= cx1 || cy0 >= cy1 {
                return [0.0; 4];
            }
            (self.integral(cx1, cy1), self.integral(cx0, cy1), self.integral(cx1, cy0), self.integral(cx0, cy0))
        };
        let k = 1.0 / area;
        let mut out = [0.0f32; 4];
        for j in 0..4 {
            out[j] = ((a[j] - b[j] - c[j] + d[j]) * k).max(0.0) as f32;
        }
        out
    }
}

/// Rows of texels a turned footprint is summed over one by one; a taller one goes in as many
/// slabs.
const ROWS: usize = 16;

/// Alto, en texels, de la huella girada más alta que se suma fila a fila con la tabla de cada fila:
/// lo que pide de memoria es la cuarta parte que con la otra. Las filas de una textura más ancha que
/// `NARROW` suman demasiado para guardarlas así.
const TALL: f64 = 64.0;
const NARROW: usize = 4096;

/// The footprint of a pixel that does not lie along the axes of the texture: the parallelogram
/// `s·e1 + r·e2` around its centre, with `s` and `r` in ±½.
struct Turned {
    /// `e1`.
    a: f64,
    b: f64,
    /// `e2`, the side that climbs more.
    c: f64,
    d: f64,
    /// Half its height.
    hv: f64,
    /// `1 / b`, o nada si no sube, y la mitad de lo que mide en `s` lo que queda dentro en cada línea.
    ib: f64,
    reach: f64,
    /// Lo que avanza la línea con `s`, y lo que se corre con su altura.
    slope: f64,
    lean: f64,
}

impl Turned {
    fn new(a: f64, b: f64, c: f64, d: f64, hv: f64) -> Turned {
        let ib = if b != 0.0 { 1.0 / b } else { 0.0 };
        let reach = if b != 0.0 { 0.5 * (d * ib).abs() } else { f64::INFINITY };
        Turned { a, b, c, d, hv, ib, reach, slope: a - b * c / d, lean: c / d }
    }

    /// Lo mismo que [`Turned::across`], con las divisiones ya hechas.
    #[inline(always)]
    fn ends(&self, t: f64) -> Option<(f64, f64)> {
        let mid = t * self.ib;
        let (s0, s1) = ((mid - self.reach).max(-0.5), (mid + self.reach).min(0.5));
        if s1 <= s0 {
            return None;
        }
        let shift = t * self.lean;
        let (p, q) = (s0 * self.slope + shift, s1 * self.slope + shift);
        Some(if self.slope < 0.0 { (q, p) } else { (p, q) })
    }

    /// Where the line `t` above the centre crosses it: both ends, from the centre.
    #[inline]
    fn across(&self, t: f64) -> Option<(f64, f64)> {
        // On that line `r = (t - s·b) / d`, which has to stay in ±½.
        let (mut s0, mut s1) = (-0.5f64, 0.5f64);
        if self.b != 0.0 {
            let (p, q) = ((t - 0.5 * self.d.abs()) / self.b, (t + 0.5 * self.d.abs()) / self.b);
            s0 = s0.max(p.min(q));
            s1 = s1.min(p.max(q));
        }
        if s1 <= s0 {
            return None;
        }
        let slope = self.a - self.b * self.c / self.d;
        let shift = t * self.c / self.d;
        let (p, q) = (s0 * slope + shift, s1 * slope + shift);
        Some((p.min(q), p.max(q)))
    }
}

/// How far from its origin, in texels, a texture is still told apart texel by texel.
const FAR: f64 = 1e9;

/// Paints with a texture seen through an affine map.
pub struct TexShader {
    pub tex: Arc<Tex>,
    /// Device space to texel space.
    pub inv: Matrix,
    hu: f64,
    hv: f64,
    turned: Option<Turned>,
}

impl TexShader {
    pub fn new(tex: Arc<Tex>, inv: Matrix) -> TexShader {
        let hu = 0.5 * (inv.a.abs() + inv.c.abs());
        let hv = 0.5 * (inv.b.abs() + inv.d.abs());
        // The footprint of a pixel is the parallelogram spanned by the images of its sides. A
        // box says it all only when those lie along the axes; turned, a box of its size takes in
        // what lies off its corners and misses what lies at its tips, which shows wherever the
        // texture has detail the size of a pixel.
        let det = inv.det();
        let tilt = (inv.a * inv.b).abs() + (inv.c * inv.d).abs();
        // Magnified, the box below it is.
        let turned = (det.is_finite() && hv.is_finite() && det.abs() >= 1.0 && tilt > 1e-3 * det.abs()).then(|| {
            let (e1, e2) = if inv.d.abs() < inv.b.abs() { ((inv.c, inv.d), (inv.a, inv.b)) } else { ((inv.a, inv.b), (inv.c, inv.d)) };
            Turned::new(e1.0, e1.1, e2.0, e2.1, hv)
        });
        // When magnifying, a half-texel box keeps edges from stair-stepping.
        TexShader { tex, inv, hu: hu.max(0.5), hv: hv.max(0.5), turned }
    }

    /// La textura interpolada en el centro de cada píxel, que es la media de una caja de un texel: para
    /// colocarla en otra, donde la huella entera la emborrona. Si le sobran texels, reducida a la
    /// mitad mientras quede uno por píxel.
    pub fn sharp(mut tex: Arc<Tex>, mut inv: Matrix) -> TexShader {
        while inv.a.hypot(inv.b).min(inv.c.hypot(inv.d)) >= 2.0 * (1.0 - 1e-4) && tex.w % 2 == 0 && tex.h % 2 == 0 {
            let half = tex.half().clone();
            tex = half;
            inv = inv.then(&Matrix::scale(0.5, 0.5));
        }
        TexShader { tex, inv, hu: 0.5, hv: 0.5, turned: None }
    }

    /// [`TexShader::mean_turned`] de una textura que se repite, fila a fila y con la tabla de cada una.
    #[inline]
    fn mean_rows(&self, f: &Turned, rows: &[[f32; 4]], u: f64, v: f64) -> [f32; 4] {
        let (w, h) = (self.tex.w, self.tex.h);
        let (fw, sw) = (w as f64, w + 1);
        // Cerca del origen, que es donde está la textura.
        let u = u - (u / fw).floor() * fw;
        let v = v - (v / h as f64).floor() * h as f64;
        let (lo, hi) = (v - f.hv, v + f.hv);
        let (j0, j1) = (lo.floor() as i64, hi.ceil() as i64);
        let mut at = j0.rem_euclid(h as i64) as usize;
        let mut sum = [0.0f32; 4];
        let mut area = 0.0;
        for j in j0..j1 {
            let row = &rows[at * sw..][..sw];
            at = if at + 1 == h { 0 } else { at + 1 };
            let (y0, y1) = ((j as f64).max(lo), ((j + 1) as f64).min(hi));
            let Some((p, q)) = f.ends(0.5 * (y0 + y1) - v) else { continue };
            let k = y1 - y0;
            area += k * (q - p);
            let (mut p, mut q, mut turns) = (u + p, u + q, 0.0f32);
            if p < 0.0 || q >= fw {
                let (a, b) = ((p / fw).floor(), (q / fw).floor());
                (p, q, turns) = ((p - a * fw).max(0.0), (q - b * fw).max(0.0), (b - a) as f32);
            }
            let (pi, qi) = ((p as usize).min(w - 1), (q as usize).min(w - 1));
            let (pf, qf) = ((p - pi as f64) as f32, (q - qi as f64) as f32);
            let (p0, p1, q0, q1, all) = (&row[pi], &row[pi + 1], &row[qi], &row[qi + 1], &row[w]);
            let k = k as f32;
            for i in 0..4 {
                // Primero lo que va de texel a texel, que en lo opaco sale justo.
                sum[i] += k * ((q0[i] - p0[i] + turns * all[i]) + ((q1[i] - q0[i]) * qf - (p1[i] - p0[i]) * pf));
            }
        }
        if area > 0.0 { let k = (1.0 / area) as f32; sum.map(|x| (x * k).max(0.0)) } else { [0.0; 4] }
    }

    /// Mean premultiplied colour over the footprint `f` of the pixel at `(u, v)`.
    #[inline]
    fn mean_turned(&self, f: &Turned, u: f64, v: f64) -> [f32; 4] {
        let tex = &*self.tex;
        let (lo, hi) = (v - f.hv, v + f.hv);
        let mut sum = [0.0f64; 4];
        let mut area = 0.0;
        if 2.0 * f.hv <= ROWS as f64 {
            // Row by row: a texel is of one colour, so only the ends of each run are estimated.
            let (j0, j1) = (lo.floor() as i64, hi.ceil() as i64);
            for j in j0..j1 {
                let (y0, y1) = ((j as f64).max(lo), ((j + 1) as f64).min(hi));
                let Some((p, q)) = f.across(0.5 * (y0 + y1) - v) else { continue };
                let k = y1 - y0;
                area += k * (q - p);
                let row = tex.row_sum(j, u + p, u + q);
                for i in 0..4 {
                    sum[i] += k * row[i];
                }
            }
        } else {
            let step = 2.0 * f.hv / ROWS as f64;
            for j in 0..ROWS {
                let y0 = lo + j as f64 * step;
                let Some((p, q)) = f.across(y0 + 0.5 * step - v) else { continue };
                let k = step * (q - p);
                area += k;
                let c = tex.mean(u + p, y0, u + q, y0 + step);
                for i in 0..4 {
                    sum[i] += k * c[i] as f64;
                }
            }
        }
        if area > 0.0 { sum.map(|x| (x / area).max(0.0) as f32) } else { [0.0; 4] }
    }
}

impl TexShader {
    /// Si los puntos se leen por las sumas de cada fila (ver `Tex::rows`).
    fn wants_rows(&self) -> bool {
        let tex = &*self.tex;
        self.turned.as_ref().is_some_and(|f| tex.periodic && tex.w > 0 && tex.h > 0 && tex.w <= NARROW && 2.0 * f.hv <= TALL)
    }

    /// Hace ya, entre todos los hilos, las tablas que va a pedir quien lo pinte.
    pub fn ready(self) -> TexShader {
        if self.wants_rows() {
            self.tex.rows();
        }
        self
    }
}

impl Shader for TexShader {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        note(Arc::as_ptr(&self.tex) as usize, self.tex.bytes());
    }

    fn hides(&self, r: IRect) -> bool {
        // A texture that repeats and is opaque all over is opaque wherever it is looked at, as
        // long as the place can be told: far enough, the sums no longer tell one texel from the
        // next.
        let near = |x: i32, y: i32| {
            let (u, v) = (self.inv.a * x as f64 + self.inv.c * y as f64 + self.inv.e, self.inv.b * x as f64 + self.inv.d * y as f64 + self.inv.f);
            u.abs() < FAR && v.abs() < FAR
        };
        !r.is_empty() && self.tex.periodic && self.tex.opaque && self.hu < FAR && self.hv < FAR && near(r.x0, r.y0) && near(r.x1, r.y0) && near(r.x0, r.y1) && near(r.x1, r.y1)
    }

    /// Girada, cada píxel son decenas de filas de texels.
    fn grain(&self) -> usize {
        if self.turned.is_some() { TURNED_VALUES } else { BAND_VALUES as usize }
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let m = &self.inv;
        let fy = y as f64 + 0.5;
        let tex = &*self.tex;
        let by_rows = self.wants_rows().then(|| tex.rows());
        for (i, o) in out.chunks_exact_mut(4).enumerate() {
            let fx = (x0 + i as i32) as f64 + 0.5;
            let u = m.a * fx + m.c * fy + m.e;
            let v = m.b * fx + m.d * fy + m.f;
            let c = if !(u.is_finite() && v.is_finite()) {
                [0.0; 4]
            } else if let Some(f) = &self.turned {
                match by_rows {
                    Some(rows) if u.abs() < FAR && v.abs() < FAR => self.mean_rows(f, rows, u, v),
                    _ => self.mean_turned(f, u, v),
                }
            } else {
                self.tex.mean(u - self.hu, v - self.hv, u + self.hu, v + self.hv)
            };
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

/// A device-space rectangle of straight RGBA used as a paint source.
pub struct LayerShader {
    pub rect: IRect,
    /// Straight RGBA, `rect.width() × rect.height() × 4`.
    pub data: Vec<f32>,
    /// The part of `rect` left when the rows and columns at its edges that let something be seen
    /// through them are taken away, if nothing in it does: found when first asked for.
    solid: OnceLock<IRect>,
}

impl LayerShader {
    /// From premultiplied pixels.
    pub fn from_premul(rect: IRect, mut px: Vec<f32>) -> LayerShader {
        // Whole pixels to a part, and no pixel asks anything of another.
        let part = BAND_VALUES as usize;
        let parts = px.len().div_ceil(part);
        if parts < PARTS_WORTH {
            h1_core::simd::unpremultiply(&mut px);
        } else {
            let shared = SharedMut::new(&mut px[..]);
            pool().run(parts, |i| {
                // SAFETY: the parts are disjoint ranges of the pixels.
                let all = unsafe { shared.get() };
                let a = i * part;
                let b = (a + part).min(all.len());
                h1_core::simd::unpremultiply(&mut all[a..b]);
            });
        }
        LayerShader::new(rect, px)
    }

    /// From straight RGBA.
    pub fn new(rect: IRect, data: Vec<f32>) -> LayerShader {
        LayerShader { rect, data, solid: OnceLock::new() }
    }

    /// See `solid`.
    fn solid(&self) -> IRect {
        *self.solid.get_or_init(|| {
            let r = self.rect;
            let (w, h) = (r.width().max(0) as usize, r.height().max(0) as usize);
            if w == 0 || h == 0 || self.data.len() < w * h * 4 {
                return IRect::EMPTY;
            }
            let hides = |x: usize, y: usize| self.data[(y * w + x) * 4 + 3] >= OPAQUE;
            // The edges of an image are whole rows and columns: the row and the column through the
            // middle tell where they end, and that is what is tried, and no more.
            let (mx, my) = (w / 2, h / 2);
            let (Some(x0), Some(y0)) = ((0..w).find(|&x| hides(x, my)), (0..h).find(|&y| hides(mx, y))) else {
                return IRect::EMPTY;
            };
            let x1 = (x0..w).rev().find(|&x| hides(x, my)).map_or(x0, |x| x + 1);
            let y1 = (y0..h).rev().find(|&y| hides(mx, y)).map_or(y0, |y| y + 1);
            if !(y0..y1).all(|y| (x0..x1).all(|x| hides(x, y))) {
                return IRect::EMPTY;
            }
            IRect { x0: r.x0 + x0 as i32, y0: r.y0 + y0 as i32, x1: r.x0 + x1 as i32, y1: r.y0 + y1 as i32 }
        })
    }
}

impl Shader for LayerShader {
    fn holds(&self, note: &mut dyn FnMut(usize, usize)) {
        note(self.data.as_ptr() as usize, std::mem::size_of_val(&self.data[..]));
    }

    fn hides(&self, r: IRect) -> bool {
        let s = self.solid();
        !r.is_empty() && r.x0 >= s.x0 && r.y0 >= s.y0 && r.x1 <= s.x1 && r.y1 <= s.y1
    }

    fn show(&self, y: i32, x0: i32, n: usize, _until: i32, with: &mut dyn FnMut(&[f32])) -> bool {
        let r = &self.rect;
        if y < r.y0 || y >= r.y1 || x0 < r.x0 || n > (r.x1 - x0).max(0) as usize {
            return false;
        }
        let at = ((y - r.y0) as usize * r.width() as usize + (x0 - r.x0) as usize) * 4;
        match self.data.get(at..at + n * 4) {
            Some(row) => {
                with(row);
                true
            }
            None => false,
        }
    }

    fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let r = &self.rect;
        let n = out.len() / 4;
        if y < r.y0 || y >= r.y1 {
            out.fill(0.0);
            return;
        }
        let w = r.width() as usize;
        let row = &self.data[(y - r.y0) as usize * w * 4..][..w * 4];
        let a = x0.max(r.x0);
        let b = (x0 + n as i32).min(r.x1);
        if a >= b {
            out.fill(0.0);
            return;
        }
        out[..(a - x0) as usize * 4].fill(0.0);
        out[(b - x0) as usize * 4..].fill(0.0);
        out[(a - x0) as usize * 4..(b - x0) as usize * 4].copy_from_slice(&row[(a - r.x0) as usize * 4..(b - r.x0) as usize * 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_layer_hides() {
        // Six by five, all of it opaque but a column on the left and a row at the bottom.
        let rect = IRect { x0: 10, y0: 20, x1: 16, y1: 25 };
        let mut data = vec![1.0f32; 6 * 5 * 4];
        for y in 0..5 {
            data[(y * 6) * 4 + 3] = 0.5;
        }
        for x in 0..6 {
            data[(4 * 6 + x) * 4 + 3] = 0.0;
        }
        let layer = LayerShader::new(rect, data.clone());
        assert!(layer.hides(IRect { x0: 11, y0: 20, x1: 16, y1: 24 }));
        assert!(layer.hides(IRect { x0: 12, y0: 21, x1: 13, y1: 22 }));
        assert!(!layer.hides(IRect { x0: 10, y0: 20, x1: 16, y1: 24 }));
        assert!(!layer.hides(IRect { x0: 11, y0: 20, x1: 16, y1: 25 }));
        assert!(!layer.hides(IRect { x0: 11, y0: 19, x1: 16, y1: 24 }));
        assert!(!layer.hides(IRect { x0: 11, y0: 20, x1: 17, y1: 24 }));
        assert!(!layer.hides(IRect { x0: 12, y0: 21, x1: 12, y1: 22 }));
        // A hole in the middle: nothing is said to be hidden across it.
        data[(2 * 6 + 3) * 4 + 3] = 0.9;
        let holed = LayerShader::new(rect, data);
        for y0 in 20..25 {
            for x0 in 10..16 {
                for y1 in y0 + 1..=25 {
                    for x1 in x0 + 1..=16 {
                        let r = IRect { x0, y0, x1, y1 };
                        let through = x0 == 10 || y1 == 25 || (x0 <= 13 && x1 > 13 && y0 <= 22 && y1 > 22);
                        assert!(!(holed.hides(r) && through), "{r:?}");
                    }
                }
            }
        }
        // All of it opaque: all of it, and no more.
        let whole = LayerShader::new(rect, vec![1.0f32; 6 * 5 * 4]);
        assert!(whole.hides(rect));
        assert!(!whole.hides(IRect { x0: 9, ..rect }));
        // Nothing opaque: nothing.
        let none = LayerShader::new(rect, vec![0.25f32; 6 * 5 * 4]);
        assert!(!none.hides(IRect { x0: 12, y0: 21, x1: 13, y1: 22 }));
    }

    #[test]
    fn box_means() {
        // 2×2 texture: opaque red, green, blue, and a transparent texel.
        let px = [1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0f32];
        let t = Tex::new(&px, 2, 2, true);
        assert_eq!(t.mean(0.0, 0.0, 1.0, 1.0), [1.0, 0.0, 0.0, 1.0]);
        let all = t.mean(0.0, 0.0, 2.0, 2.0);
        assert!((all[0] - 0.25).abs() < 1e-6 && (all[3] - 0.75).abs() < 1e-6);
        // A box that straddles a texel border.
        let m = t.mean(0.5, 0.0, 1.5, 1.0);
        assert!((m[0] - 0.5).abs() < 1e-6 && (m[1] - 0.5).abs() < 1e-6);
        // Periodic wrap: many periods average to the cell mean.
        let far = t.mean(-7.0, 3.0, 9.0, 11.0);
        assert!((far[2] - 0.25).abs() < 1e-6, "{far:?}");
        // The same box, shifted by whole periods.
        let a = t.mean(0.25, 0.5, 1.75, 1.5);
        let b = t.mean(0.25 + 2000.0, 0.5 - 4000.0, 1.75 + 2000.0, 1.5 - 4000.0);
        for j in 0..4 {
            assert!((a[j] - b[j]).abs() < 1e-6);
        }
        // Not periodic: outside is empty.
        let n = Tex::new(&px, 2, 2, false);
        let m = n.mean(-1.0, 0.0, 1.0, 1.0);
        assert!((m[0] - 0.5).abs() < 1e-6 && (m[3] - 0.5).abs() < 1e-6);
    }

    /// La media girada, por la tabla de cada fila, es la de sumar los texels uno a uno según lo que
    /// de cada fila queda dentro de la huella.
    #[test]
    fn turned_means_by_rows() {
        let (w, h) = (128usize, 64usize);
        let mut px = Vec::new();
        for i in 0..w * h {
            let k = (i as u32).wrapping_mul(0x9e37_79b1) >> 8;
            px.extend([(k & 255) as f32 / 255.0, (k >> 8 & 255) as f32 / 255.0, 0.5, 1.0]);
        }
        let tex = Arc::new(Tex::new(&px, w, h, true));
        for (size, turn) in [(3.0, 0.3), (12.8, 0.7), (12.8, -2.0), (25.6, 1.2), (40.0, 0.05), (45.0, 2.9)] {
            let (s, c) = f64::sin_cos(turn);
            let sh = TexShader::new(tex.clone(), Matrix::new(c * size, s * size, -s * size, c * size, 7.3, -11.9));
            let f = sh.turned.as_ref().expect("girada");
            assert!(2.0 * f.hv <= TALL);
            for i in 0..40 {
                let (u, v) = (-300.0 + 37.77 * i as f64, 911.0 - 53.31 * i as f64);
                let got = sh.mean_rows(f, tex.rows(), u, v);
                let (mut sum, mut area) = ([0.0f64; 4], 0.0);
                for j in (v - f.hv).floor() as i64..(v + f.hv).ceil() as i64 {
                    let (y0, y1) = ((j as f64).max(v - f.hv), ((j + 1) as f64).min(v + f.hv));
                    let Some((p, q)) = f.across(0.5 * (y0 + y1) - v) else { continue };
                    for x in (u + p).floor() as i64..(u + q).ceil() as i64 {
                        let part = (((x + 1) as f64).min(u + q) - (x as f64).max(u + p)).max(0.0) * (y1 - y0);
                        let at = (j.rem_euclid(h as i64) as usize * w + x.rem_euclid(w as i64) as usize) * 4;
                        area += part;
                        for k in 0..4 {
                            sum[k] += part * px[at + k] as f64;
                        }
                    }
                }
                for k in 0..4 {
                    assert!((got[k] as f64 - sum[k] / area).abs() < 1e-5, "{size} {turn} {i}: {got:?} {sum:?} {area}");
                }
                assert!(got[3] >= OPAQUE);
            }
        }
    }
}
