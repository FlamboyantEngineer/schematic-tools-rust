//! Schematic symbols, and the simulation models that go with them.
//!
//! [`symbol`] draws a part's symbol from its pin list. The KiCad and Altium library writers
//! are in `kicad-tools` and `altium-tools`; this crate never reads or writes files.

pub mod edit;
pub mod ibis;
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
