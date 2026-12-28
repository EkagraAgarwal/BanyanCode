//! Text for a commit, a pull request or a person who does not read code, made from facts in a
//! diff. Nothing here guesses at meaning: each line knows which files and lines it came from.

mod code;
mod facts;
mod runs;
mod sheet;
mod title;
mod write;

pub use code::What;
pub use facts::{Fact, FileFacts, Place, Seen, Sort, read_all};
pub use runs::{Run, Tested, tested};
pub use sheet::{Cause, Sheet};
pub use write::{Draft, Form, Line, Why, WhyKind, write};
