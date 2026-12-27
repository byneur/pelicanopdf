//! Sellos: un contorno listo para barrer, hecho una vez y puesto en muchos sitios.
//!
//! De una página de texto casi todas las letras están repetidas. Pasar sus curvas a cuerdas y
//! cortarlas en cadenas se hace una sola vez por forma, con el origen de la letra en el cero; lo
//! que cambia de una a otra es dónde cae, y eso es una suma. Una palabra es entonces una lista de
//! sellos con su sitio.

use super::sweep::{self, Chain, Ctx, REACH, Scratch};
use super::{Raster, ceil, floor, key_scale};
use crate::cov::Cov;
use crate::geom::IRect;

/// Hasta dónde llega el papel en el que se hacen los sellos, a cada lado del origen.
const ROOM: i32 = 1 << 21;
/// Lo más lejos que puede ponerse uno.
pub const FARTHEST: f64 = (1 << 20) as f64;
/// Partes de píxel a las que se ajustan los puntos y los sitios: con tan pocas cifras de más, la
/// suma de los dos es exacta, y dos puntos a la misma altura lo siguen estando allí donde caigan.
const GRID: f64 = (1u64 << 30) as f64;

/// Un contorno alrededor del cero, para rellenar con la regla que cuenta las vueltas.
pub struct Stamp {
    pts: Vec<[f64; 2]>,
    /// Ordenadas por `top`.
    chains: Vec<Chain>,
    bbox: [f64; 4],
}

/// Un sello, por su número, y dónde cae su origen.
#[derive(Clone, Copy)]
pub struct Place {
    pub stamp: u32,
    x: f64,
    y: f64,
}

/// Los puntos y las cadenas de los sellos que tocan unas filas, ya en su sitio.
#[derive(Default)]
pub(super) struct Room {
    pts: Vec<[f64; 2]>,
    chains: Vec<Chain>,
    reach: Vec<f64>,
}

#[inline(always)]
fn snap(v: f64) -> f64 {
    (v * GRID).round() / GRID
}

impl Raster {
    /// Empieza un sello: lo que se añada ha de tener el origen en el cero.
    pub fn begin_stamp(&mut self) {
        self.begin(IRect { x0: -ROOM, y0: -ROOM, x1: ROOM, y1: ROOM });
    }

    /// El sello de lo añadido desde [`Raster::begin_stamp`]; nada si no pinta nada.
    pub fn finish_stamp(&mut self) -> Option<Stamp> {
        self.close();
        // Nada de pintarlo de otra forma por ser pequeño: todos se guardan igual.
        self.points();
        self.prepare()?;
        let mut s = Stamp { pts: self.pts.iter().map(|p| [snap(p[0]), snap(p[1])]).collect(), chains: Vec::with_capacity(self.chains.len()), bbox: self.bbox.map(snap) };
        for c in &self.chains {
            let (mut a, mut b) = (c.start as usize, c.end as usize);
            // Un tramo casi llano puede haberse quedado llano: en las puntas no es de la cadena.
            while a < b && s.pts[a][1] == s.pts[a + 1][1] {
                a += 1;
            }
            while a < b && s.pts[b - 1][1] == s.pts[b][1] {
                b -= 1;
            }
            if a < b {
                s.chains.push(Chain { top: s.pts[a][1], bot: s.pts[b][1], start: a as u32, end: b as u32, up: c.up });
            }
        }
        self.reset();
        if s.chains.is_empty() { None } else { Some(s) }
    }
}

impl Stamp {
    /// Lo que ocupa.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.pts[..]) + size_of_val(&self.chains[..])
    }
}

impl Place {
    /// El sello `stamp` con el origen en (x, y).
    pub fn at(stamp: u32, x: f64, y: f64) -> Place {
        Place { stamp, x: snap(x), y: snap(y) }
    }

    /// Los píxeles que toca.
    pub fn bounds(&self, s: &Stamp) -> IRect {
        let b = &s.bbox;
        IRect { x0: floor(b[0] + self.x), y0: floor(b[1] + self.y), x1: ceil(b[2] + self.x), y1: ceil(b[3] + self.y) }
    }
}

/// Las filas `y0..y1` de lo que cubren entre todos los sellos `places`, que están dentro de `clip`.
pub fn stamped_rows<R>(stamps: &[Option<Stamp>], places: &[Place], clip: IRect, ws: &mut Scratch, y0: i32, y1: i32, with: impl FnOnce(&Cov) -> R) -> R {
    let (y0, y1) = (y0.max(clip.y0), y1.min(clip.y1));
    if y0 >= y1 {
        return with(&Cov::new(y0));
    }
    let mut room = std::mem::take(&mut ws.room);
    let Room { pts, chains, reach } = &mut room;
    pts.clear();
    chains.clear();
    reach.clear();
    for p in places {
        let Some(s) = &stamps[p.stamp as usize] else { continue };
        let (top, bot) = (y0 as f64 - p.y, y1 as f64 - p.y);
        for c in &s.chains {
            if c.top >= bot {
                break;
            }
            if c.bot <= top {
                continue;
            }
            let start = pts.len() as u32;
            pts.extend(s.pts[c.start as usize..=c.end as usize].iter().map(|q| [q[0] + p.x, q[1] + p.y]));
            chains.push(Chain { top: c.top + p.y, bot: c.bot + p.y, start, end: pts.len() as u32 - 1, up: c.up });
        }
    }
    if places.len() > 1 {
        chains.sort_by(|a, b| a.top.total_cmp(&b.top));
    }
    if chains.len() > REACH {
        reach.extend(chains.chunks(REACH).map(|c| c.iter().fold(f64::NEG_INFINITY, |m, c| m.max(c.bot))));
    }
    let cx = Ctx { pts, chains, reach, clip, even_odd: false, bands: 0, scale: key_scale(clip.width()) };
    sweep::rows(&cx, ws, y0, y1);
    ws.room = room;
    with(&ws.out)
}
