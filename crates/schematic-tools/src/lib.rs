//! Schematic symbols, and the simulation models that go with them.
//!
//! [`symbol`] draws a part's symbol from its pin list, as a box or with artwork of its own, [`edit`]
//! changes one of a library, and [`pads`] compares it with a footprint. [`spice`] and [`ibis`] read model
//! files, and [`simulation`] connects a model to the pins. The KiCad and Altium library writers are in
//! `kicad-tools` and `altium-tools`; this crate never reads or writes files.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod codes;
pub mod edit;
pub mod ibis;
pub mod model_file;
pub mod pads;
mod schema;
pub mod shape;
pub mod simulation;
pub mod spice;
pub mod symbol;

use std::fmt;

/// Compiles and runs the examples of the README.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct Readme;

/// Errors of reading, drawing and changing. Each has a sentence for people; the variants besides
/// [`Invalid`](Self::Invalid) and [`Parse`](Self::Parse) are those that a program does something about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The input does not make sense.
    Invalid(String),
    /// The input does not parse.
    Parse(String),
    /// The edit leaves everything as it is.
    NoChange,
    /// An edit names a pin that the symbol does not have.
    UnknownPin {
        /// The number in the edit.
        number: String,
        /// The numbers of the symbol.
        known: Vec<String>,
    },
    /// The map of a simulation model says nothing about these nodes.
    UnmappedNodes(Vec<String>),
    /// The model file has no such model.
    UnknownModel {
        /// The name that was asked for.
        name: String,
        /// The models that a symbol can use, in file order.
        known: Vec<String>,
    },
    /// The model file is encrypted for one simulator.
    Encrypted {
        /// The line of the marker, from 1.
        line: usize,
    },
}

impl Error {
    /// The sentence, without the word for the kind of error that [`Display`](fmt::Display) puts first.
    pub fn reason(&self) -> String {
        /// How many models a sentence lists.
        const LISTED: usize = 40;
        match self {
            Self::Invalid(why) | Self::Parse(why) => why.clone(),
            Self::NoChange => "the edit changes nothing".to_owned(),
            Self::UnknownPin { number, known } => format!(
                "the symbol has no pin {number}; its pins are {}",
                known.join(", ")
            ),
            Self::UnmappedNodes(nodes) => format!(
                "simulation: say in `pins` which pin these nodes go to, or \"\" to leave one open: {}",
                nodes.join(", ")
            ),
            Self::UnknownModel { known, .. } if known.is_empty() => {
                "the file has no .subckt or .model".to_owned()
            }
            Self::UnknownModel { name, known } => {
                let listed = known.get(..LISTED).unwrap_or(known);
                format!("the file has no model {name}; it has {}", listed.join(", "))
            }
            Self::Encrypted { line } => format!("line {line}: {}", spice::ENCRYPTED),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::Parse(_) => "cannot read",
            _ => "invalid",
        };
        write!(f, "{kind}: {}", self.reason())
    }
}

impl std::error::Error for Error {}

/// Check each decoded file before selecting a section or combining files can hide its header.
fn check_model_text(text: &str) -> Result<(), Error> {
    let body = text.trim_start_matches('\u{feff}');
    let start = &body[..body.floor_char_boundary(4096)];
    if start.contains('\0') || start.starts_with("<Binary File>") {
        return Err(Error::Parse(
            "this is a binary file, not model text".to_owned(),
        ));
    }
    Ok(())
}

/// The text of a file, whatever tool wrote it, without a byte-order mark: UTF-8, UTF-16 or
/// Windows-1252. No byte is lost: what is neither UTF-8 nor UTF-16 is taken for Windows-1252. Of a
/// damaged UTF-16 file with a mark, such as a cut one, it is what can be read.
///
/// [`spice::Library::read`] keeps the encoding, for a file that is written again.
pub fn decode_text(bytes: &[u8]) -> String {
    let (mut text, _) = model_text(bytes);
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    text
}

/// Keep a complete file's encoding and mark for edits. Only a damaged, marked UTF-16
/// file needs recovery, in which case the recovered text has no original encoding.
fn model_text(bytes: &[u8]) -> (String, spice::Encoding) {
    let (text, encoding) = spice::Encoding::read(bytes);
    if encoding != spice::Encoding::Windows1252 {
        return (text, encoding);
    }
    let unit = match bytes {
        [0xff, 0xfe, ..] => u16::from_le_bytes as fn([u8; 2]) -> u16,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => return (text, encoding),
    };
    let units = bytes[2..].chunks(2).map(|c| match c {
        [a, b] => unit([*a, *b]),
        _ => 0xfffd,
    });
    let recovered = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    (recovered, spice::Encoding::Utf8)
}
