pub mod command;
pub mod diag;
pub mod editor;
pub mod encoding;
pub mod error;
pub mod io;
pub mod reference;

pub use command::{Command, Motion};
pub use editor::{Editor, Match, Selection};
pub use encoding::{Encoding, LineEnding, decode_bytes, encode_text};
pub use error::CoreError;
