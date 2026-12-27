// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Page rendering: content interpreter, colour, images, shadings and the compositor.

pub mod canvas;
pub mod clip;
pub mod code;
pub use h1_color::color;
pub mod content;
mod digits;
pub use h1_color::function;
pub mod interp;
mod layer;
pub mod page;
pub use h1_ps as ps;
pub mod region;
pub mod rtl;
mod seam;
pub mod shade;
mod speck;
pub mod tape;
pub mod tex;
mod tiles;
pub mod textpage;

pub use page::{Fine, Rendered, Renderer};
pub use region::PageFrame;
pub use textpage::{PageText, TextChar, TextExtractor, TextLine};
