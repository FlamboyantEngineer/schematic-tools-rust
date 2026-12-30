//! Whether the pins of a symbol and the pads of a footprint belong together.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ecad_model::Diagnostic;
use ecad_model::board::{Board, PadKind};
use ecad_model::schematic::SchSymbol;
use serde::{Deserialize, Serialize};

use crate::codes;

/// What does not fit between a symbol and a footprint. [`pad_map`] makes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadMap {
    /// Pads that a pin goes to and the footprint does not have. The part cannot be wired there.
    pub pins_without_pad: Vec<String>,
    /// Pads that no pin goes to: a mistake in one of the two, or mechanical pads.
    pub pads_without_pin: Vec<String>,
    /// Pads that pins of different numbers go to, which joins their nets.
    pub shared: Vec<String>,
}

/// Compares the pads that the pins of every unit go to with the pads of a footprint, both as a library
/// reader gives them or as they were drawn. A pin goes to its own number or to those of its
/// [`pad_numbers`](ecad_model::schematic::Pin::pad_numbers). Holes without copper and pads without a number
/// do not count.
pub fn pad_map(symbol: &SchSymbol, footprint: &Board) -> PadMap {
    let pads = footprint
        .pads
        .iter()
        .filter(|p| p.kind != PadKind::NonPlated);
    pad_map_for_numbers(symbol, pads.map(|p| p.number.as_str()))
}

/// Checks the symbol as in [`pad_map`] when only the numbers of the lands are needed.
/// Omit non-plated holes. Surrounding spaces, blank numbers and repeated lands do not count.
pub fn pad_map_for_numbers<'a>(
    symbol: &SchSymbol,
    numbers: impl IntoIterator<Item = &'a str>,
) -> PadMap {
    // Keep the first pin number, or None once another number claims the same pad.
    let mut wanted: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let others = symbol.other_units.iter().flat_map(|u| &u.pins);
    for pin in symbol.pins.iter().chain(others) {
        let number = pin.number.trim();
        for pad in pin
            .pad_numbers()
            .iter()
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
        {
            let owner = wanted.entry(pad).or_insert(Some(number));
            if *owner != Some(number) {
                *owner = None;
            }
        }
    }
    let pads: BTreeSet<&str> = numbers
        .into_iter()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    let owned = |n: &&str| (*n).to_owned();
    PadMap {
        pins_without_pad: wanted
            .keys()
            .filter(|n| !pads.contains(*n))
            .map(owned)
            .collect(),
        pads_without_pin: pads
            .iter()
            .filter(|n| !wanted.contains_key(*n))
            .map(owned)
            .collect(),
        shared: (wanted
            .iter()
            .filter(|(_, owner)| owner.is_none())
            .map(|(pad, _)| owned(pad)))
        .collect(),
    }
}

impl PadMap {
    /// Whether every pin has a pad and every pad one pin.
    pub fn fits(&self) -> bool {
        *self == Self::default()
    }

    /// The differences as notes, one for each list, with its pads as the items.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        let kinds = [
            (
                codes::PIN_WITHOUT_PAD,
                "the footprint has no pad for pin",
                &self.pins_without_pad,
            ),
            (
                codes::PAD_WITHOUT_PIN,
                "the symbol has no pin for pad",
                &self.pads_without_pin,
            ),
            (
                codes::PAD_SHARED,
                "pins of different numbers go to pad",
                &self.shared,
            ),
        ];
        let kinds = kinds.into_iter().filter(|(.., pads)| !pads.is_empty());
        kinds
            .map(|(code, what, pads)| {
                let mut note = Diagnostic::warning(code, format!("{what} {}", pads.join(", ")));
                note.items.clone_from(pads);
                note
            })
            .collect()
    }
}

/// A line for each kind of difference.
impl fmt::Display for PadMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lines: Vec<String> = self.diagnostics().into_iter().map(|d| d.message).collect();
        f.write_str(&lines.join("\n"))
    }
}
