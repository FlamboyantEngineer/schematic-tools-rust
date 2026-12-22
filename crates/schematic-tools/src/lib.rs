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

/// The text of a model file, whatever tool wrote it: UTF-16 with a byte-order mark, as LTspice
/// writes, UTF-8, or else Windows-1252, in which older files have their `µ`, `°` and `©`. A
/// byte-order mark is left out.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = bytes.chunks(2).map(|c| match c {
            [a, b] => unit([*a, *b]),
            _ => 0xfffd,
        });
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        _ => {}
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_owned(),
        Err(_) => bytes.iter().map(|b| windows_1252(*b)).collect(),
    }
}

/// A character of code page 1252, which is Latin-1 except for these. The five codes it leaves
/// free stay control characters.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '“', '”', '•', '–', '—', '˜', '™', 'š', '›',
        'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}
