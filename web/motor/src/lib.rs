//! PelicanoPDF para el navegador: abrir un documento que ya está en memoria y dibujar sus páginas.
//!
//! Un pánico aborta la instancia; quien llama (`src/motor/worker.ts`) crea otra.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use h1_core::doc::Document;
use h1_render::Renderer;

/// Lo que puede tardar en leerse una página antes de dibujar solo lo que se haya leído.
const PLAZO: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Estado {
    lector: Option<Renderer>,
    rgba: Vec<u8>,
    ancho: u32,
    alto: u32,
}

thread_local! {
    static ESTADO: RefCell<Estado> = RefCell::default();
}

/// Sitio para `n` bytes, que `abrir` se queda.
#[unsafe(no_mangle)]
pub extern "C" fn reservar(n: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; n].into_boxed_slice()).cast()
}

/// Abre el documento y devuelve cuántas páginas tiene, o -1.
///
/// # Safety
/// `p` y `n` son los de una llamada a `reservar`, y se usan una sola vez.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn abrir(p: *mut u8, n: usize) -> i32 {
    // SAFETY: lo reservó `reservar` con ese mismo tamaño, y nadie más lo tiene.
    let datos = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, n)) }.into_vec();
    match Document::from_bytes(datos) {
        Ok(d) => {
            let paginas = d.page_count() as i32;
            ESTADO.with_borrow_mut(|e| e.lector = Some(Renderer::new(d)));
            paginas
        }
        Err(_) => -1,
    }
}

/// Dibuja la página `n`, desde cero, con su lado mayor de `lado` píxeles. Devuelve si ha podido.
#[unsafe(no_mangle)]
pub extern "C" fn dibujar(n: usize, lado: u32) -> bool {
    ESTADO.with_borrow_mut(|e| {
        let Some(lector) = &mut e.lector else { return false };
        let Ok(img) = lector.render(n, lado, Instant::now().checked_add(PLAZO)) else { return false };
        (e.ancho, e.alto) = (img.width as u32, img.height as u32);
        e.rgba.clear();
        e.rgba.extend(img.rgb.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]));
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pixeles() -> *const u8 {
    ESTADO.with_borrow(|e| e.rgba.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn ancho() -> u32 {
    ESTADO.with_borrow(|e| e.ancho)
}

#[unsafe(no_mangle)]
pub extern "C" fn alto() -> u32 {
    ESTADO.with_borrow(|e| e.alto)
}
