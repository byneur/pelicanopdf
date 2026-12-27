// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Colour spaces and PDF functions.

pub mod color;
pub mod function;
pub mod icc;

pub use color::{Bytes, ColorSpace};
pub use function::{Function, MAX_ARITY};
