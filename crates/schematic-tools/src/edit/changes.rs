//! What is different between two versions of a symbol.

use std::collections::{BTreeSet, VecDeque};
use std::fmt;

use ecad_model::geometry::{Shape, to_mm};
use ecad_model::schematic::{Pin, SchGraphic, SchSymbol};
use serde::{Deserialize, Serialize};

use super::{is_own, kind, marks, pins_of, same_field, shapes, side};
use crate::symbol::PinKind;

/// One difference between two versions of a symbol. Its text is a line for people.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Change {
    /// The name, the reference, the value, the footprint or another field.
    Text {
        /// `Name`, `Reference`, `Value`, `Footprint`, `Description`, or the name of the field.
        field: String,
        /// The old text, empty when there was none.
        before: String,
        /// The new text, empty when there is none.
        after: String,
    },
    /// A new pin.
    PinAdded {
        /// Its number.
        number: String,
        /// Its name.
        name: String,
    },
    /// A pin that is gone.
    PinRemoved {
        /// Its number.
        number: String,
        /// Its name.
        name: String,
    },
    /// A pin that is different.
    Pin {
        /// The number it had.
        number: String,
        /// The name it had.
        name: String,
        /// How it is different, one at least.
        what: Vec<PinChange>,
    },
    /// Rectangles have another size, and nothing else is different in the drawing.
    BodyResized,
    /// Drawings came and went.
    Drawings {
        /// How many are new.
        added: usize,
        /// How many are gone.
        removed: usize,
    },
    /// The same drawings in another order, in which one can hide another.
    DrawingOrder,
    /// The simulation model.
    Simulation,
}

/// How a pin is different.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PinChange {
    /// The new number. Boards made with the old one do not fit any more.
    Number(String),
    /// The new name.
    Name(String),
    /// The new electrical type.
    Kind(PinKind),
    /// The new marks.
    Mark {
        /// Drawn with an inversion bubble.
        inverted: bool,
        /// Drawn with a clock wedge.
        clock: bool,
    },
    /// The new pads of the footprint; none for the pad of its number.
    Pads(Vec<String>),
    /// Whether it is hidden now.
    Hidden(bool),
    /// The new place or side of the wire end.
    Moved,
    /// The new length, mm.
    Length(f64),
    /// Something else of the drawing.
    Look,
}

/// A pin in the words of a line.
fn label(number: &str, name: &str) -> String {
    if name.is_empty() || name == number {
        format!("Pin {number}")
    } else {
        let name = name.replace("~{", "").replace('}', "");
        format!("Pin {number} ({name})")
    }
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text {
                field,
                before,
                after,
            } => match (before.as_str(), after.as_str()) {
                ("", new) => write!(f, "{field}: {new}"),
                (old, "") => write!(f, "{field} removed, was {old}"),
                (old, new) => write!(f, "{field}: {old} is now {new}"),
            },
            Self::PinAdded { number, name } => write!(f, "{} added", label(number, name)),
            Self::PinRemoved { number, name } => write!(f, "{} removed", label(number, name)),
            Self::Pin { number, name, what } => {
                let what: Vec<String> = what.iter().map(ToString::to_string).collect();
                write!(f, "{}: {}", label(number, name), what.join(", "))
            }
            Self::BodyResized => f.write_str("Body resized"),
            Self::Drawings { added, removed } => {
                let counts = [(added, "added"), (removed, "removed")];
                let counts = counts.iter().filter(|(n, _)| **n > 0);
                let counts: Vec<String> = counts.map(|(n, what)| format!("{n} {what}")).collect();
                write!(f, "Drawings: {}", counts.join(", "))
            }
            Self::DrawingOrder => f.write_str("Drawings in another order"),
            Self::Simulation => f.write_str("Simulation model changed"),
        }
    }
}

impl fmt::Display for PinChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(f, "number {number}"),
            Self::Name(name) => write!(f, "name {name}"),
            Self::Kind(kind) => {
                let name = serde_json::to_value(kind).unwrap_or_default();
                f.write_str(&name.as_str().unwrap_or_default().replace('_', " "))
            }
            Self::Mark { inverted, clock } => f.write_str(match (inverted, clock) {
                (false, false) => "no mark",
                (true, false) => "inverted",
                (false, true) => "clock",
                (true, true) => "inverted clock",
            }),
            Self::Pads(pads) if pads.is_empty() => f.write_str("the pad of its number"),
            Self::Pads(pads) => write!(f, "pads {}", pads.join(", ")),
            Self::Hidden(true) => f.write_str("hidden"),
            Self::Hidden(false) => f.write_str("shown"),
            Self::Moved => f.write_str("moved"),
            Self::Length(mm) => write!(f, "length {mm} mm"),
            Self::Look => f.write_str("look changed"),
        }
    }
}

/// The differences between two versions of a symbol: the texts, then the pins, then the drawings.
pub fn changes(before: &SchSymbol, after: &SchSymbol) -> Vec<Change> {
    let mut out = Vec::new();
    let mut text = |field: &str, before: &str, after: &str| {
        if before != after {
            out.push(Change::Text {
                field: field.to_owned(),
                before: before.to_owned(),
                after: after.to_owned(),
            });
        }
    };
    text("Name", &before.lib_id, &after.lib_id);
    text("Reference", &before.designator, &after.designator);
    text("Value", &before.value, &after.value);
    let footprint = |s: &SchSymbol| s.footprint.clone().unwrap_or_default();
    text("Footprint", &footprint(before), &footprint(after));
    let keys: BTreeSet<&String> = before
        .properties
        .keys()
        .chain(after.properties.keys())
        .collect();
    // Readers add copies of some fields under a common name; one line says it for all.
    let mut told: Vec<(&str, String, String)> = Vec::new();
    for key in keys {
        let of = |s: &SchSymbol| s.properties.get(key).cloned().unwrap_or_default();
        let (a, b) = (of(before), of(after));
        let again =
            |(k, was, is): &(&str, String, String)| same_field(k, key) && *was == a && *is == b;
        if a == b || is_own(before, key) || told.iter().any(again) {
            continue;
        }
        let label = if same_field(key, "Description") {
            "Description"
        } else {
            key
        };
        text(label, &a, &b);
        told.push((key, a, b));
    }
    out.extend(pin_changes(before, after));
    out.extend(drawing_changes(before, after));
    if before.simulation != after.simulation {
        out.push(Change::Simulation);
    }
    out
}

/// Match each occurrence once. Pins can repeat across units and a drawing can occur twice.
/// Unchanged items normally arrive in order, so removing the front should be cheap.
fn cancel_equal<T: PartialEq>(old: &mut Vec<T>, new: &mut VecDeque<T>) {
    old.retain(|item| {
        let Some(i) = new.iter().position(|other| other == item) else {
            return true;
        };
        new.remove(i);
        false
    });
}

fn pin_changes(before: &SchSymbol, after: &SchSymbol) -> Vec<Change> {
    fn list(s: &SchSymbol) -> impl Iterator<Item = (u32, &Pin)> {
        pins_of(s).flat_map(|(unit, pins)| pins.iter().map(move |p| (unit, p)))
    }
    let mut out = Vec::new();
    let mut old = list(before).collect();
    let mut new = list(after).collect();
    cancel_equal(&mut old, &mut new);
    for (unit, b) in old {
        let by_number = new
            .iter()
            .position(|&(u, a)| u == unit && a.number == b.number);
        let place = by_number.or_else(|| {
            new.iter()
                .position(|&(u, a)| u == unit && a.position == b.position)
        });
        let (number, name) = (b.number.clone(), b.name.clone());
        out.push(match place.and_then(|i| new.remove(i)) {
            Some((_, a)) => Change::Pin {
                what: differences(b, a),
                number,
                name,
            },
            None => Change::PinRemoved { number, name },
        });
    }
    out.extend(new.into_iter().map(|(_, p)| Change::PinAdded {
        number: p.number.clone(),
        name: p.name.clone(),
    }));
    out
}

fn differences(b: &Pin, a: &Pin) -> Vec<PinChange> {
    let mut what = Vec::new();
    if a.position != b.position || side(a) != side(b) {
        what.push(PinChange::Moved);
    }
    if a.electrical != b.electrical {
        what.insert(0, PinChange::Kind(kind(a.electrical)));
    }
    if a.decoration != b.decoration {
        let (inverted, clock) = marks(a.decoration);
        what.push(PinChange::Mark { inverted, clock });
    }
    if a.pad_numbers != b.pad_numbers {
        what.push(PinChange::Pads(a.pad_numbers.clone()));
    }
    if a.hidden != b.hidden {
        what.push(PinChange::Hidden(a.hidden));
    }
    if a.length != b.length {
        what.push(PinChange::Length(to_mm(a.length)));
    }
    if a.name != b.name {
        what.insert(0, PinChange::Name(a.name.clone()));
    }
    if a.number != b.number {
        what.insert(0, PinChange::Number(a.number.clone()));
    }
    if what.is_empty() {
        what.push(PinChange::Look);
    }
    what
}

/// What changed in the drawings of all units: the size of rectangles alone, or which came and went.
fn drawing_changes(before: &SchSymbol, after: &SchSymbol) -> Option<Change> {
    let mut gone = shapes::drawings(before).collect();
    let mut new = shapes::drawings(after).collect();
    cancel_equal(&mut gone, &mut new);
    if gone.is_empty() && new.is_empty() {
        // One that lies over another can still hide something else.
        return shapes::drawings(before)
            .ne(shapes::drawings(after))
            .then_some(Change::DrawingOrder);
    }
    let resized = |(b, a): (&(u32, &SchGraphic), &(u32, &SchGraphic))| {
        b.0 == a.0
            && b.1.stroke == a.1.stroke
            && b.1.fill == a.1.fill
            && matches!(
                (&b.1.shape, &a.1.shape),
                (Shape::Rect { corner_radius: r, .. }, Shape::Rect { corner_radius: s, .. }) if r == s
            )
    };
    if gone.len() == new.len() && gone.iter().zip(&new).all(resized) {
        return Some(Change::BodyResized);
    }
    Some(Change::Drawings {
        added: new.len(),
        removed: gone.len(),
    })
}
