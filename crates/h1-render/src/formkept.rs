//! Formularios que se repiten tal cual: la cenefa, el membrete o el fondo que llevan todas las
//! páginas de un documento. La segunda vez que uno se pinta sin más con la misma matriz, el mismo
//! recorte y el mismo estado se guardan sus figuras ya resueltas (véase [`Tape::solve`]), y desde
//! entonces ni se lee ni se vuelve a calcular lo que cubren. Lo que sale es lo mismo, valor a
//! valor: son las mismas cuentas, hechas una vez.
//!
//! [`Tape::solve`]: crate::tape::Tape::solve

use std::sync::Arc;

use h1_core::geom::{IRect, Matrix};

use super::formtex::Inherit;
use super::{Form, Interp};
use crate::canvas::Blend;
use crate::tape::Solved;

/// Con menos contenido no compensa mirar si se repite.
const LEAST: usize = 256;
/// Maneras de pintarse que se recuerdan de cada uno.
const MOST_WAYS: usize = 4;
/// Lo más que puede ocupar uno resuelto.
const MOST_BYTES: usize = 32 << 20;

/// Una manera en que se ha pintado un formulario.
pub(super) struct Seen {
    ctm: Matrix,
    clip: IRect,
    /// Si el recorte es algo más que ese rectángulo; cómo, da igual.
    masked: bool,
    page: (i32, i32),
    scale: [u64; 2],
    inherit: Inherit,
    done: Done,
}

enum Done {
    /// Se ha pintado una vez.
    Once,
    /// No es de los que se guardan.
    No,
    Yes(Arc<Solved>),
}

impl Interp<'_> {
    /// Pinta un formulario que no es un grupo, con el estado ya puesto y recortado a su caja, si
    /// se sabe lo que pinta o es hora de guardarlo. Si no, dice que no y hay que ejecutarlo.
    pub(super) fn draw_kept(&mut self, form: &Arc<Form>) -> bool {
        let gs = &self.t.gs;
        let fit = form.heavy.is_none() && form.content.len() >= LEAST;
        if !fit || self.solving || gs.stroke_alpha != 1.0 || gs.blend != Blend::Normal || gs.clip.is_nested() || self.hidden() {
            return false;
        }
        let masked = !gs.clip.is_rect();
        let (ctm, clip, scale) = (gs.ctm, self.reach(), [self.os.to_bits(), self.dev.to_bits()]);
        let inherit = Inherit::of(&self.t.gs, if form.resources.is_none() { self.res.clone() } else { None }, self.t.no_color);
        let Some(page) = self.t.canvas.tape().map(|t| t.size()) else { return false };
        let ways = self.cache.kept.entry(form.key).or_default();
        let Some(at) = ways.iter().position(|w| w.ctm == ctm && w.clip == clip && w.masked == masked && w.page == page && w.scale == scale && w.inherit.same(&inherit)) else {
            if ways.len() >= MOST_WAYS {
                ways.remove(0);
            }
            ways.push(Seen { ctm, clip, masked, page, scale, inherit, done: Done::Once });
            return false;
        };
        match &ways[at].done {
            Done::No => return false,
            Done::Yes(s) => {
                let s = s.clone();
                if let Some(t) = self.t.canvas.tape() {
                    t.repeat(&s, &self.t.gs.clip);
                }
                return true;
            }
            Done::Once => {}
        }
        // Otra vez igual: se pinta en una cinta aparte, para ver de qué está hecho.
        let Some(side) = self.t.canvas.tape().map(|t| t.side()) else { return false };
        let Some(before) = self.t.canvas.swap_tape(side) else { return false };
        self.solving = true;
        self.run_form(form);
        self.solving = false;
        let Some(mut side) = self.t.canvas.swap_tape(before) else { return true };
        let solved = if self.stopped { None } else { side.solve(MOST_BYTES, &self.t.gs.clip) };
        if let Some(t) = self.t.canvas.tape() {
            t.append(side);
        }
        self.cache.bytes += solved.as_ref().map_or(0, |s| s.bytes());
        self.cache.trim();
        // Puede haberse ido entretanto.
        if let Some(w) = self.cache.kept.get_mut(&form.key).and_then(|w| w.get_mut(at)) {
            w.done = solved.map_or(Done::No, |s| Done::Yes(Arc::new(s)));
        }
        true
    }
}
