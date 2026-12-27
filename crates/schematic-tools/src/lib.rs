//! Schematic symbols, and the simulation models that go with them.
//!
//! [`symbol`] draws a part's symbol from its pin list, as a box or with artwork of its own. The KiCad and Altium library writers
//! are in `kicad-tools` and `altium-tools`; this crate never reads or writes files.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod edit;
pub mod ibis;
mod schema;
pub mod shape;
pub mod simulation;
pub mod spice;
pub mod symbol;

use std::fmt;

/// Errors of reading and drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The input does not make sense.
    Invalid(String),
    /// The input does not parse.
    Parse(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid(s) => write!(f, "invalid: {s}"),
            Error::Parse(s) => write!(f, "cannot read: {s}"),
        }
    }
}

impl std::error::Error for Error {}

/// The text of a model file, whatever tool wrote it, without a byte-order mark: as
/// [`spice::decode`] gives it, but of a damaged UTF-16 file with a mark, such as a cut one, what
/// can be read.
pub fn decode_text(bytes: &[u8]) -> String {
    let unit = match bytes {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => return spice::decode(bytes),
    };
    if spice::Encoding::of(bytes) != spice::Encoding::Windows1252 {
        return spice::decode(bytes);
    }
    let units = bytes[2..].chunks(2).map(|c| match c {
        [a, b] => unit([*a, *b]),
        _ => 0xfffd,
    });
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}
