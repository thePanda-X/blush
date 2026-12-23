//! Decides what to fix. Knows nothing about the operating system.

mod distance;
mod engine;
mod language;
pub mod model;
mod proofread;
mod session;
pub mod tagger;
pub mod text;

pub use engine::{Margins, TUNING, Tuning};
pub use proofread::{families, small_words};
pub use session::{Draft, Edit, Key, Piece, Proposal, Session};
