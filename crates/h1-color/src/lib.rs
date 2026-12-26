//! Colour spaces and PDF functions.

pub mod color;
pub mod function;
pub mod icc;

pub use color::{Bytes, ColorSpace};
pub use function::{Function, MAX_ARITY};
