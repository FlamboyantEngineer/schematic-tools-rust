//! Edits to a symbol of a library.
//!
//! A [`SymbolEdit`] says what changes; [`apply`] makes the changed symbol from the one a library
//! reader gives, and the library writers put the difference into the file. [`describe`] gives
//! what a symbol holds as the [`SymbolSpec`] that draws one like it.

mod changes;
mod shapes;

pub use changes::{Change, PinChange, changes};
pub use shapes::{ShapeDescription, describe_shapes};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use ecad_model::Diagnostic;
use ecad_model::geometry::{Coord, Point, Shape, mm, to_mm};
use ecad_model::schematic::{
    Field, FieldRole, Pin, PinDecoration, PinElectrical, SchGraphic, SchSymbol,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::schema::{flag, list, object, text};
use crate::simulation::{self, Simulation};
use crate::symbol::{
    Edge, GRID, Graphic, Layout, NAME_OFFSET, PinKind, PinSpec, SymbolSpec, TEXT, about_pins,
    add_shapes, electrical, kind_schema, pad_numbers, shapes_schema, side_schema,
};
use crate::{Error, codes};

/// What changes in a symbol. What is absent stays as it is.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SymbolEdit {
    /// The new name in the library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Reference designator prefix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The footprint, by name; empty for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footprint: Option<String>,
    /// Description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Address of the datasheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub datasheet: Option<String>,
    /// Other fields to set, or with `None` to remove. The symbol's own reference, value and
    /// footprint can be given here too, by the name the symbol has for them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Option<String>>,
    /// Pins to change.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<PinEdit>,
    /// Pins to add.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_pins: Vec<NewPin>,
    /// Numbers of the pins to remove.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove_pins: Vec<String>,
    /// The simulation model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulation: Option<Simulation>,
    /// Shapes to draw, after those that are there.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_shapes: Vec<Graphic>,
    /// Shapes to take out, by [`ShapeDescription::index`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove_shapes: Vec<usize>,
}

/// What changes in a pin.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinEdit {
    /// The number it has now.
    pub number: String,
    /// The new number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_number: Option<String>,
    /// The name, with `~{…}` around text that has an overbar; the number when empty. A pin that
    /// is named by its number gets the new number as its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the pin does electrically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PinKind>,
    /// Drawn with an inversion bubble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverted: Option<bool>,
    /// Drawn with a clock wedge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<bool>,
    /// Moves it to the end of this side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Edge>,
    /// Moves its wire end here, millimetres, x to the right and y up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 2]>,
    /// The pads of the footprint it goes to; none for the pad of its number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pads: Option<Vec<String>>,
    /// Whether it is left out on the sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// The net it is on while hidden, without a wire (Altium); empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_net: Option<String>,
}

/// A pin to add.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPin {
    /// Package pin number.
    pub number: String,
    /// The name; the number when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// What the pin does electrically.
    pub kind: PinKind,
    /// The side it goes to, after the pins there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Edge>,
    /// Its wire end instead of the next free place, millimetres, x to the right and y up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 2]>,
    /// The unit, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<u32>,
    /// Drawn with an inversion bubble.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverted: bool,
    /// Drawn with a clock wedge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clock: bool,
    /// The pads of the footprint it goes to, when they are not the one of its number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pads: Vec<String>,
    /// Left out on the sheet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The net it is on while hidden, without a wire (Altium).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_net: Option<String>,
}

/// JSON Schema of [`SymbolEdit`].
pub fn schema() -> Value {
    let side = side_schema("Puts it after the last pin of this side; the body grows when needed.");
    let at = json!({"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"Wire end of the pin in mm, x to the right and y up, on the 2.54 mm grid. Usually side is enough."});
    let pads = json!({"type":"array","items":{"type":"string"},"description":"Pads of the footprint the pin goes to, only when they are not its number; [] for its number."});
    let hidden = flag("Not shown on the sheet. Avoid it: a wire cannot reach the pin.");
    let net = text("The net of a hidden pin, for Altium; empty for none.");
    let change = object(
        &json!({
            "number": text("The number it has now."),
            "new_number": text("The new number."),
            "name": text("With ~{…} around text that has an overbar; empty for the number."),
            "kind": kind_schema(),
            "inverted": flag("Inversion bubble."),
            "clock": flag("Clock wedge."),
            "side": side,
            "at": at,
            "pads": pads,
            "hidden": hidden,
            "hidden_net": net,
        }),
        &["number"],
    );
    let new = object(
        &json!({
            "number": text("Package pin number."),
            "name": text("With ~{…} around text that has an overbar; the number when left out."),
            "kind": kind_schema(),
            "side": side,
            "at": at,
            "unit": {"type":"integer","minimum":1,"description":"The unit it belongs to, the first by default."},
            "inverted": flag("Inversion bubble."),
            "clock": flag("Clock wedge."),
            "pads": pads,
            "hidden": hidden,
            "hidden_net": net,
        }),
        &["number", "kind"],
    );
    let mut out = object(
        &json!({
            "name": text("New name in the library."),
            "reference": text("Designator prefix."),
            "value": text("Value."),
            "footprint": text("Library:Name, or an empty string for none."),
            "description": text("One line on what the part is."),
            "datasheet": text("Web address of the datasheet."),
            "fields": {"type":"object","additionalProperties":{"type":["string","null"]},"description":"Fields to set, or null to remove."},
            "pins": list(&change, "Pins to change."),
            "add_pins": list(&new, "Pins to add."),
            "remove_pins": list(&json!({"type":"string"}), "Numbers of the pins to remove."),
            "simulation": simulation::schema(),
            "add_shapes": shapes_schema(),
            "remove_shapes": list(&json!({"type":"integer","minimum":0}), "Shapes to take out, by their index in the symbol as it was read. To change one, remove it and add the new one."),
        }),
        &[],
    );
    out["description"] = json!("Changes to a symbol. What is left out stays.");
    out
}

/// One unit's pins and drawing.
type Unit<'a> = (u32, &'a mut Vec<Pin>, &'a mut Vec<SchGraphic>);

/// Every unit, and the fields that all of them share.
fn units(s: &mut SchSymbol) -> (Vec<Unit<'_>>, &mut [Field]) {
    let first = (s.unit.max(1), &mut s.pins, &mut s.graphics);
    let others = s.other_units.iter_mut();
    let units = std::iter::once(first)
        .chain(others.map(|u| (u.unit, &mut u.pins, &mut u.graphics)))
        .collect();
    (units, &mut s.fields)
}

/// Every unit's number and pins.
fn pins_of(s: &SchSymbol) -> impl Iterator<Item = (u32, &Vec<Pin>)> {
    let others = s.other_units.iter().map(|u| (u.unit, &u.pins));
    std::iter::once((s.unit.max(1), &s.pins)).chain(others)
}

fn invalid<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(Error::Invalid(why.into()))
}

/// The degrees from a pin's wire end to the body.
fn direction(side: Edge) -> f64 {
    match side {
        Edge::Left => 0.0,
        Edge::Bottom => 90.0,
        Edge::Right => 180.0,
        Edge::Top => 270.0,
    }
}

fn side(pin: &Pin) -> Edge {
    match (pin.direction / 90.0).round().rem_euclid(4.0) as i32 {
        0 => Edge::Left,
        1 => Edge::Bottom,
        2 => Edge::Right,
        _ => Edge::Top,
    }
}

/// How far a pin is along its side, from the top or the left.
fn along(side: Edge, p: Point) -> Coord {
    match side {
        Edge::Left | Edge::Right => -p.y,
        Edge::Top | Edge::Bottom => p.x,
    }
}

fn decorate(pin: &mut Pin, inverted: Option<bool>, clock: Option<bool>) {
    if inverted.is_none() && clock.is_none() {
        return;
    }
    let now = marks(pin.decoration);
    pin.decoration = match (inverted.unwrap_or(now.0), clock.unwrap_or(now.1)) {
        (false, false) => PinDecoration::Line,
        (true, false) => PinDecoration::Inverted,
        (false, true) => PinDecoration::Clock,
        (true, true) => PinDecoration::InvertedClock,
    };
}

/// Whether a mark says that a pin is inverted, and that it is a clock.
fn marks(d: PinDecoration) -> (bool, bool) {
    match d {
        PinDecoration::Line | PinDecoration::NonLogic => (false, false),
        PinDecoration::Inverted | PinDecoration::InputLow | PinDecoration::OutputLow => {
            (true, false)
        }
        PinDecoration::Clock => (false, true),
        PinDecoration::InvertedClock
        | PinDecoration::FallingEdgeClock
        | PinDecoration::ClockLow => (true, true),
    }
}

/// The body: the largest rectangle of a unit.
fn body_index(graphics: &[SchGraphic]) -> Option<usize> {
    let area = |g: &SchGraphic| match &g.shape {
        Shape::Rect { min, max, .. } => {
            Some(i128::from((max.x - min.x).abs()) * i128::from((max.y - min.y).abs()))
        }
        _ => None,
    };
    let sized = graphics.iter().enumerate();
    sized
        .filter_map(|(i, g)| Some((i, area(g)?)))
        .max_by_key(|(_, area)| *area)
        .map(|(i, _)| i)
}

fn body(graphics: &mut [SchGraphic]) -> Option<(&mut Point, &mut Point)> {
    let i = body_index(graphics)?;
    match &mut graphics[i].shape {
        Shape::Rect { min, max, .. } => Some((min, max)),
        _ => None,
    }
}

/// The distance between the pins on a side: the smallest one there, so that a new pin goes on as the
/// drawing does. The grid for less than two.
fn rhythm(pins: &[Pin], to: Edge) -> Coord {
    let there = pins.iter().filter(|p| side(p) == to);
    let mut there: Vec<Coord> = there.map(|p| along(to, p.position)).collect();
    there.sort_unstable();
    there.dedup();
    let gaps = there.windows(2).map(|w| w[1] - w[0]);
    gaps.min().unwrap_or(GRID)
}

/// The grid on which both tools place wires at first, 50 mil.
const WIRES: Coord = GRID / 2;

/// The next free place on a side of a unit, one step after the last pin there, and the wire end's
/// length to the body.
fn free_place(pins: &[Pin], graphics: &mut [SchGraphic], to: Edge) -> Option<(Point, Coord)> {
    let length = |pins: &[Pin]| pins.iter().find(|p| p.length > 0).map(|p| p.length);
    let there = pins.iter().filter(|p| side(p) == to);
    if let Some(last) = there.max_by_key(|p| along(to, p.position)) {
        let step = rhythm(pins, to);
        let at = match to {
            Edge::Left | Edge::Right => Point::new(last.position.x, last.position.y - step),
            Edge::Top | Edge::Bottom => Point::new(last.position.x + step, last.position.y),
        };
        return Some((at, last.length));
    }
    // An empty side: beside the body, in line with the pins of the opposite side.
    let length = length(pins).unwrap_or(GRID);
    let (a, b) = body(graphics)?;
    let (low, high) = (
        Point::new(a.x.min(b.x), a.y.min(b.y)),
        Point::new(a.x.max(b.x), a.y.max(b.y)),
    );
    let across = |to: Edge| {
        let other = pins.iter().filter(|p| side(p) == to);
        other
            .min_by_key(|p| along(to, p.position))
            .map(|p| p.position)
    };
    let grid = |v: Coord| (v as f64 / GRID as f64).round() as Coord * GRID;
    // The edge of the body can lie beside the grid where a wire reaches the other pins: the new one gets longer then.
    let is_on = |p: &Pin| [p.position.x, p.position.y].iter().all(|v| v % WIRES == 0);
    let extra = |end: Coord, outward: Coord| {
        if pins.iter().all(is_on) {
            (-end * outward).rem_euclid(WIRES)
        } else {
            0
        }
    };
    let length = length
        + match to {
            Edge::Left => extra(low.x - length, -1),
            Edge::Right => extra(high.x + length, 1),
            Edge::Top => extra(high.y + length, 1),
            Edge::Bottom => extra(low.y - length, -1),
        };
    let at = match to {
        Edge::Left | Edge::Right => {
            let other = if to == Edge::Left {
                Edge::Right
            } else {
                Edge::Left
            };
            let y = across(other).map_or_else(|| grid(high.y - GRID), |p| p.y);
            let x = if to == Edge::Left {
                low.x - length
            } else {
                high.x + length
            };
            Point::new(x, y)
        }
        Edge::Top | Edge::Bottom => {
            let other = if to == Edge::Top {
                Edge::Bottom
            } else {
                Edge::Top
            };
            let x = across(other).map_or_else(|| grid(low.x.midpoint(high.x)), |p| p.x);
            let y = if to == Edge::Top {
                high.y + length
            } else {
                low.y - length
            };
            Point::new(x, y)
        }
    };
    Some((at, length))
}

/// Makes the body of unit `k` long enough for a pin's row or column. What is at or beyond an edge
/// that moves goes with it: the pins there, or they would end inside the body, and the visible
/// fields, or they would lie over it. Another unit with the same rectangle changes alike, since
/// the units of a KiCad symbol can share it.
fn grow(units: &mut [Unit<'_>], fields: &mut [Field], k: usize, pin: &Pin) {
    let upright = matches!(side(pin), Edge::Left | Edge::Right);
    let axis = |p: Point| if upright { p.y } else { p.x };
    let shift = |p: &mut Point, by: Coord| {
        if upright {
            p.y += by;
        } else {
            p.x += by;
        }
    };
    let Some(own) = body_index(units[k].2) else {
        return;
    };
    let old = units[k].2[own].clone();
    let mut new = old.clone();
    let Shape::Rect { min, max, .. } = &mut new.shape else {
        return;
    };
    let (a, b) = if axis(*min) < axis(*max) {
        (min, max)
    } else {
        (max, min)
    };
    let (low, high) = (axis(*a), axis(*b));
    let (at, room) = (axis(pin.position), GRID / 2);
    // By how much the lower and the higher edge move. Whole steps keep the pins there on the grid of the wires.
    let steps = |by: Coord| (by + WIRES - 1).div_euclid(WIRES) * WIRES;
    let down = if at - room < low {
        -steps(low - (at - GRID))
    } else {
        0
    };
    let up = if at + room > high {
        steps(at + GRID - high)
    } else {
        0
    };
    if (down, up) == (0, 0) {
        return;
    }
    shift(a, down);
    shift(b, up);
    for (i, (_, pins, graphics)) in units.iter_mut().enumerate() {
        let place = if i == k {
            Some(own)
        } else {
            graphics.iter().position(|g| *g == old)
        };
        let Some(place) = place else { continue };
        let is_body = body_index(graphics) == Some(place);
        graphics[place] = new.clone();
        for p in pins.iter_mut().filter(|_| is_body) {
            match (upright, side(p)) {
                (true, Edge::Bottom) | (false, Edge::Left) => shift(&mut p.position, down),
                (true, Edge::Top) | (false, Edge::Right) => shift(&mut p.position, up),
                _ => {}
            }
        }
    }
    for f in fields.iter_mut().filter(|f| f.text.visible) {
        let at = axis(f.text.position);
        if at <= low {
            shift(&mut f.text.position, down);
        } else if at >= high {
            shift(&mut f.text.position, up);
        }
    }
}

/// The changed symbol, and what its reader should look at, with the numbers of the pins as the items
/// of each note. Shapes go first, then the rest changes,
/// and new shapes come last, so a removed box can be replaced by a larger one.
///
/// # Errors
/// [`Error::NoChange`] for an edit that leaves everything as it is. When the edit names a pin that does not exist, gives two pins one number, leaves no place for
/// a pin, removes the reference or the value, or the simulation model does not go with the pins;
/// and when a shape to remove is not there or a new one cannot be drawn.
pub fn apply(before: &SchSymbol, edit: &SymbolEdit) -> Result<(SchSymbol, Vec<Diagnostic>), Error> {
    let mut s = before.clone();
    shapes::remove(&mut s, &edit.remove_shapes)?;
    let mut warnings = Vec::new();
    let edit = &own_fields(before, edit, &mut warnings)?;
    if let Some(name) = &edit.name {
        let name = SymbolSpec {
            name: name.clone(),
            ..SymbolSpec::default()
        }
        .library_name();
        if name.is_empty() {
            return invalid("the symbol needs a name");
        }
        // A value that repeats the name follows it.
        if edit.value.is_none() && s.value == s.lib_id {
            s.value.clone_from(&name);
        }
        s.lib_id = name;
    }
    if let Some(reference) = &edit.reference {
        // Altium keeps the mark of a part without a number.
        let mark = if s.designator.ends_with('?') { "?" } else { "" };
        s.designator = format!("{}{mark}", reference.trim().trim_end_matches('?'));
    }
    if let Some(value) = &edit.value {
        s.value.clone_from(value);
    }
    if let Some(footprint) = &edit.footprint {
        s.footprint = (!footprint.trim().is_empty()).then(|| footprint.trim().to_owned());
    }
    show_members(before, &mut s);
    set_fields(&mut s, edit);
    let renumbered: BTreeMap<&str, &str> = (edit.pins.iter())
        .filter_map(|e| Some((e.number.as_str(), e.new_number.as_deref()?.trim())))
        .collect();
    change_pins(&mut s, edit, &mut warnings)?;
    if let Some(simulation) = &edit.simulation {
        let (model, more) = simulation.resolve(&describe(&s))?;
        s.simulation = Some(model);
        warnings.extend(more);
    } else if let Some(model) = &mut s.simulation {
        for node in &mut model.nodes {
            let Some(pin) = &mut node.pin else { continue };
            if edit.remove_pins.contains(pin) {
                return invalid(format!(
                    "simulation node {} uses pin {pin}; give a new simulation mapping to remove it",
                    node.name
                ));
            }
            // Each original number is looked up once, so a swap cannot cascade.
            if let Some(&number) = renumbered.get(pin.as_str()) {
                number.clone_into(pin);
            }
        }
        if !renumbered.is_empty() {
            simulation::connected_pins(&model.nodes)?;
        }
    }
    if edit.simulation.is_none() {
        renumber_sim_pins(&mut s, edit, &renumbered, &mut warnings);
    }
    add_shapes(&edit.add_shapes, "add_shapes", &mut s)?;
    if s == *before {
        return Err(Error::NoChange);
    }
    let asked = |n: &String| {
        let placed = |p: &&PinEdit| p.side.is_some() || p.at.is_some();
        edit.pins.iter().filter(placed).any(|p| p.number == *n)
    };
    let mut moved: Vec<String> = Vec::new();
    for ((_, old), (_, new)) in pins_of(before).zip(pins_of(&s)) {
        let gone = |n: &String| edit.remove_pins.contains(n);
        for p in old.iter().filter(|p| !asked(&p.number) && !gone(&p.number)) {
            let stays = |q: &Pin| q.position == p.position;
            if new.iter().any(|q| q.name == p.name && side(q) == side(p)) && !new.iter().any(stays)
            {
                moved.push(p.number.clone());
            }
        }
    }
    if !moved.is_empty() {
        let message = format!(
            "the body grew and pin {} moved with its edge; wires to it on placed symbols need \
             reconnecting after an update",
            moved.join(", ")
        );
        warnings.push(about_pins(codes::BODY_GREW, message, &moved));
    }
    // Two pins in one place are only meant for pins that are tied together.
    for (_, pins) in pins_of(&s) {
        for (i, p) in pins.iter().enumerate() {
            let same = |q: &&Pin| q.position == p.position && q.name != p.name;
            let old = |q: &Pin| pins_of(before).any(|(_, all)| all.contains(q));
            if let Some(q) = pins[..i].iter().find(same)
                && !(old(p) && old(q))
            {
                let message = format!("pins {} and {} end at the same place", q.number, p.number);
                warnings.push(about_pins(
                    codes::SAME_PLACE,
                    message,
                    [&q.number, &p.number],
                ));
            }
        }
    }
    Ok((s, warnings))
}

/// Rewrites the pins in the fields that map a KiCad symbol to its simulation model, as a library reader
/// gives them (`Sim.Pins`, `1=in 2=out`), unless the edit sets that field itself.
fn renumber_sim_pins(
    s: &mut SchSymbol,
    edit: &SymbolEdit,
    renumbered: &BTreeMap<&str, &str>,
    warnings: &mut Vec<Diagnostic>,
) {
    let is_map = |key: &str| key.eq_ignore_ascii_case("Sim.Pins");
    if (renumbered.is_empty() && edit.remove_pins.is_empty())
        || edit.fields.keys().any(|key| is_map(key))
    {
        return;
    }
    let mut left = BTreeSet::new();
    let mut rewrite = |text: &mut String| {
        let mut out = Vec::new();
        let mut changed = false;
        let pairs = text.split(sim_separator(char::is_whitespace));
        for pair in pairs.filter(|p| !p.is_empty()) {
            let Some(end) = pair.find(sim_separator(|c| c == '=')) else {
                out.push(Cow::Borrowed(pair));
                continue;
            };
            let (pin, node) = pair.split_at(end);
            let quoted = pin.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
            let number = quoted.map_or(Cow::Borrowed(pin), |s| Cow::Owned(s.replace("\\\"", "\"")));
            if edit.remove_pins.iter().any(|n| n == number.as_ref()) {
                left.insert(number.into_owned());
                changed = true;
            } else if let Some(&new) = renumbered.get(number.as_ref())
                && new != number.as_ref()
            {
                let word = if new.contains(['"', '=']) {
                    format!("\"{}\"{node}", new.replace('"', "\\\""))
                } else {
                    format!("{new}{node}")
                };
                out.push(Cow::Owned(word));
                changed = true;
            } else {
                out.push(Cow::Borrowed(pair));
            }
        }
        if changed {
            *text = out.join(" ");
        }
    };
    for (_, value) in s.properties.iter_mut().filter(|(key, _)| is_map(key)) {
        rewrite(value);
    }
    for field in s.fields.iter_mut().filter(|f| is_map(&f.name)) {
        rewrite(&mut field.text.text);
    }
    if !left.is_empty() {
        let pins: Vec<String> = left.into_iter().collect();
        let message = format!(
            "the simulation model had a node on pin {}, which is open now",
            pins.join(", ")
        );
        warnings.push(about_pins(codes::NODE_LEFT_OPEN, message, &pins));
    }
}

/// Spaces and equals signs in a quoted pin or node are part of its name. Inside quotes,
/// a backslash before a quote makes it literal.
fn sim_separator(test: impl Fn(char) -> bool) -> impl FnMut(char) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    move |c| {
        quoted ^= c == '"' && !escaped;
        escaped = quoted && c == '\\';
        !quoted && test(c)
    }
}

/// The name of the symbol's own field for a role: Altium calls the reference `Designator` and the
/// value `Comment`, and can have parameters with KiCad's names beside them.
fn own_name(s: &SchSymbol, role: FieldRole) -> Option<&'static str> {
    let has = |name: &str| s.fields.iter().any(|f| f.name == name);
    let altium = !has("Reference") && (has("Designator") || has("Comment") && !has("Value"));
    match role {
        FieldRole::Reference => Some(if altium { "Designator" } else { "Reference" }),
        FieldRole::Value => Some(if altium { "Comment" } else { "Value" }),
        // A parameter of this name does not choose the footprint in Altium.
        FieldRole::Footprint if altium && has("Footprint") => None,
        FieldRole::Footprint => Some("Footprint"),
        _ => None,
    }
}

/// Whether `name` is the symbol's own field for its role.
fn is_own(s: &SchSymbol, name: &str) -> bool {
    own_name(s, FieldRole::from_name(name)).is_some_and(|own| own.eq_ignore_ascii_case(name.trim()))
}

/// The edit with the symbol's own fields taken out of `fields` and put where they belong.
fn own_fields(
    s: &SchSymbol,
    edit: &SymbolEdit,
    warnings: &mut Vec<Diagnostic>,
) -> Result<SymbolEdit, Error> {
    let mut out = edit.clone();
    for (key, value) in &edit.fields {
        let role = FieldRole::from_name(key);
        if !is_own(s, key) {
            let new = !s.properties.contains_key(key) && value.is_some();
            if new && let Some(own) = own_name(s, role) {
                let message =
                    format!("{key} was added as one more field; the symbol's own is {own}");
                let note = Diagnostic::warning(codes::FIELD_BESIDE_OWN, message);
                warnings.push(note.about(key));
            }
            continue;
        }
        let (what, member) = match role {
            FieldRole::Reference => ("reference", &mut out.reference),
            FieldRole::Value => ("value", &mut out.value),
            _ => ("footprint", &mut out.footprint),
        };
        let value = match value {
            Some(value) => value.clone(),
            None if role == FieldRole::Footprint => String::new(),
            None => return invalid(format!("a symbol cannot be without its {key}")),
        };
        if member.as_ref().is_some_and(|m| *m != value) {
            return invalid(format!("`{what}` and the field {key} say different things"));
        }
        *member = Some(value);
        out.fields.remove(key);
    }
    Ok(out)
}

/// Shows a changed reference, value and footprint in the fields drawn for them. A field with
/// another text than its value, such as Altium's `=Value`, stays.
fn show_members(before: &SchSymbol, s: &mut SchSymbol) {
    let texts = |s: &SchSymbol| {
        let footprint = s.footprint.clone().unwrap_or_default();
        [s.designator.clone(), s.value.clone(), footprint]
    };
    let roles = [FieldRole::Reference, FieldRole::Value, FieldRole::Footprint];
    for ((role, old), new) in roles.into_iter().zip(texts(before)).zip(texts(s)) {
        let Some(own) = own_name(before, role).filter(|_| old != new) else {
            continue;
        };
        for f in &mut s.fields {
            if f.name.eq_ignore_ascii_case(own) && f.text.text == old {
                f.text.text.clone_from(&new);
            }
        }
        for (key, value) in &mut s.properties {
            if key.eq_ignore_ascii_case(own) && *value == old {
                value.clone_from(&new);
            }
        }
    }
}

/// The names under which readers and tools keep the description.
const DESCRIPTIONS: [&str; 4] = [
    "COMPONENTDESCRIPTION",
    "Description",
    "description",
    "ki_description",
];

/// Whether two names are the same field. The tools differ in how they capitalize the usual ones,
/// and readers add copies under a common name.
fn same_field(a: &str, b: &str) -> bool {
    let description = |k: &str| DESCRIPTIONS.iter().any(|d| d.eq_ignore_ascii_case(k));
    a.eq_ignore_ascii_case(b) || description(a) && description(b)
}

fn set_fields(s: &mut SchSymbol, edit: &SymbolEdit) {
    let mut changes: Vec<(&str, Option<&str>)> = Vec::new();
    if let Some(text) = &edit.description {
        changes.push(("Description", Some(text)));
    }
    if let Some(text) = &edit.datasheet {
        changes.push(("Datasheet", Some(text)));
    }
    let fields = edit.fields.iter();
    changes.extend(fields.map(|(k, v)| (k.as_str(), v.as_deref())));
    for (key, value) in changes {
        let Some(value) = value else {
            s.properties.retain(|k, _| !same_field(k, key));
            s.fields.retain(|f| !same_field(&f.name, key));
            continue;
        };
        let mut found = false;
        for (_, old) in s.properties.iter_mut().filter(|(k, _)| same_field(k, key)) {
            value.clone_into(old);
            found = true;
        }
        if !found {
            s.properties.insert(key.to_owned(), value.to_owned());
        }
        for f in s.fields.iter_mut().filter(|f| same_field(&f.name, key)) {
            value.clone_into(&mut f.text.text);
        }
    }
}

/// Where a pin of the changed symbol comes from.
#[derive(PartialEq)]
enum Origin {
    /// It had this number.
    Was(String),
    /// It is the edit's new pin of this index.
    New(usize),
}

/// A number for a pin, without blanks around it.
fn new_number(pin: &str, number: &str) -> Result<String, Error> {
    let number = number.trim();
    if number.is_empty() {
        return invalid(format!("{pin} needs a number"));
    }
    if number.contains(char::is_whitespace) {
        return invalid(format!("pin number {number:?} has a blank in it"));
    }
    Ok(number.to_owned())
}

/// Refuses a number that the edit gives to different pins. Pins that had one number before may
/// go on so, and one pin can be in several units.
fn check_numbers(units: &[Unit<'_>], origins: &[Vec<Origin>]) -> Result<(), Error> {
    let mut seen: BTreeMap<&str, Vec<(usize, &Pin, &Origin)>> = BTreeMap::new();
    for (k, ((_, pins, _), from)) in units.iter().zip(origins).enumerate() {
        for (p, origin) in pins.iter().zip(from) {
            let same = seen.entry(&p.number).or_default();
            let shared = |(unit, q, was): &(usize, &Pin, &Origin)| {
                **was == *origin
                    || *unit != k
                        && (&q.name, q.position, side(q)) == (&p.name, p.position, side(p))
            };
            if !same.iter().all(shared) {
                return invalid(format!("pin number {} is used twice", p.number));
            }
            // One of each origin and unit is enough to compare with.
            if !same
                .iter()
                .any(|(unit, _, was)| *unit == k && **was == *origin)
            {
                same.push((k, p, origin));
            }
        }
    }
    Ok(())
}

/// Lets go of the lists of stacked numbers that the edit makes untrue: the pins of such a stack
/// show their own numbers.
fn unstack(pins: &mut [Pin], edit: &SymbolEdit) {
    for first in 0..pins.len() {
        let Some(count) = pins[first].stack.as_ref().map(|s| s.count) else {
            continue;
        };
        let end = first.saturating_add(count).min(pins.len());
        let changed = |p: &Pin| {
            edit.remove_pins.contains(&p.number) || edit.pins.iter().any(|e| e.number == p.number)
        };
        if pins[first..end].iter().any(changed) {
            pins[first].stack = None;
        }
    }
}

fn change_pins(
    s: &mut SchSymbol,
    edit: &SymbolEdit,
    warnings: &mut Vec<Diagnostic>,
) -> Result<(), Error> {
    let places = edit.pins.iter().map(|p| (&p.number, p.at));
    for (n, at) in places.chain(edit.add_pins.iter().map(|p| (&p.number, p.at))) {
        // A place farther out than any sheet is a mistake, and could overflow.
        if at.is_some_and(|at| at.iter().any(|v| !v.is_finite() || v.abs() > 1000.0)) {
            return invalid(format!("pin {n}: a place is at most 1000 mm out"));
        }
    }
    let known: BTreeSet<String> = pins_of(s)
        .flat_map(|(_, pins)| pins.iter().map(|p| p.number.clone()))
        .collect();
    let named = edit.pins.iter().map(|p| &p.number);
    for n in named.chain(&edit.remove_pins) {
        if !known.contains(n) {
            return Err(Error::UnknownPin {
                number: n.clone(),
                known: known.into_iter().collect(),
            });
        }
    }
    let power = s.power;
    let (mut all, fields) = units(s);
    for (_, pins, _) in &mut all {
        unstack(pins, edit);
        pins.retain(|p| !edit.remove_pins.contains(&p.number));
    }
    // Numbers can be swapped, so every edit looks a pin up by the number it had.
    let numbers: Vec<Vec<String>> = all
        .iter()
        .map(|(_, pins, _)| pins.iter().map(|p| p.number.clone()).collect())
        .collect();
    let moves = |p: &PinEdit| p.side.is_some() || p.at.is_some();
    for e in &edit.pins {
        for k in 0..all.len() {
            // Some libraries give several pins one number: they are one pin of the package.
            let places = numbers[k].iter().enumerate();
            let places: Vec<usize> = places
                .filter(|(_, n)| **n == e.number)
                .map(|(i, _)| i)
                .collect();
            if places.len() > 1 {
                let message = format!(
                    "{} pins have the number {}; all of them changed",
                    places.len(),
                    e.number
                );
                warnings.push(about_pins(codes::SAME_NUMBER, message, [&e.number]));
            }
            for i in places {
                let before = all[k].1[i].clone();
                change_pin(&mut all[k], i, e, power, warnings)?;
                if !moves(e) {
                    continue;
                }
                let pin = all[k].1[i].clone();
                if pin.position != before.position {
                    let under = all[k].1.iter().zip(&numbers[k]).filter(|(q, n)| {
                        q.hidden
                            && q.position == before.position
                            && q.name == before.name
                            && !edit.pins.iter().any(|e| moves(e) && e.number == **n)
                    });
                    let under: Vec<String> = under.map(|(_, n)| n.clone()).collect();
                    if !under.is_empty() {
                        let message = format!(
                            "hidden pin {} stays where pin {} was; move it too",
                            under.join(", "),
                            e.number
                        );
                        warnings.push(about_pins(codes::HIDDEN_STAYS, message, &under));
                    }
                }
                grow(&mut all, fields, k, &pin);
            }
        }
    }
    let mut origins: Vec<Vec<Origin>> = numbers
        .into_iter()
        .map(|unit| unit.into_iter().map(Origin::Was).collect())
        .collect();
    for (index, new) in edit.add_pins.iter().enumerate() {
        let number = new_number("a new pin", &new.number)?;
        let count = all.len();
        let unit = new.unit.unwrap_or_else(|| all[0].0);
        let Some(k) = all.iter().position(|(u, ..)| *u == unit) else {
            return invalid(format!(
                "the symbol has {count} unit(s), and no unit {unit}"
            ));
        };
        let (_, pins, graphics) = &mut all[k];
        let to = new.side.unwrap_or(match new.kind {
            PinKind::Output | PinKind::TriState | PinKind::OpenDrain | PinKind::OpenEmitter => {
                Edge::Right
            }
            _ => Edge::Left,
        });
        let place = free_place(pins, graphics, to);
        let position = match (new.at, place) {
            (Some([x, y]), _) => Point::new(mm(x), mm(y)),
            (None, Some((at, _))) => at,
            (None, None) => {
                return invalid(format!(
                    "say `at` for pin {}: the symbol has no body",
                    new.number
                ));
            }
        };
        // Only the drawing style is shared. A neighbour's custom properties belong to that pin.
        let near = pins.iter().find(|p| side(p) == to && !p.hidden);
        let like = near.or_else(|| pins.iter().find(|p| !p.hidden));
        let mut pin = Pin {
            name: if new.name.trim().is_empty() {
                number.clone()
            } else {
                new.name.clone()
            },
            number,
            position,
            direction: direction(to),
            length: place.map_or(GRID, |(_, l)| l),
            electrical: electrical(new.kind),
            hidden: new.hidden,
            hidden_net: (new.hidden_net.as_deref()).and_then(net_name),
            show_name: like.is_none_or(|p| p.show_name),
            show_number: like.is_none_or(|p| p.show_number),
            name_offset: like.map_or(NAME_OFFSET, |p| p.name_offset),
            name_size: like.map_or(TEXT, |p| p.name_size),
            number_size: like.map_or(TEXT, |p| p.number_size),
            color: like.and_then(|p| p.color),
            decoration_width: like.and_then(|p| p.decoration_width),
            ..Pin::default()
        };
        avoid_global_net(&mut pin, &new.number, power, warnings);
        pin.pad_numbers = pad_numbers(&pin.number, &new.pads);
        decorate(&mut pin, Some(new.inverted), Some(new.clock));
        grow(&mut all, fields, k, &pin);
        all[k].1.push(pin);
        origins[k].push(Origin::New(index));
    }
    check_numbers(&all, &origins)?;
    if !known.is_empty()
        && edit.add_shapes.is_empty()
        && all
            .iter()
            .all(|(_, pins, graphics)| pins.is_empty() && graphics.is_empty())
    {
        return invalid("the symbol would have no pins or graphics");
    }
    Ok(())
}

/// The name of a net, or `None` for a blank one.
fn net_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// KiCad joins a hidden power input to the global net of its name. A power symbol
/// needs the input to name its net by the symbol value, even when the pin is hidden.
fn avoid_global_net(pin: &mut Pin, number: &str, power: bool, warnings: &mut Vec<Diagnostic>) {
    if !power && pin.hidden && pin.electrical == PinElectrical::PowerIn {
        pin.electrical = PinElectrical::Passive;
        let message = format!(
            "pin {number} is hidden and became passive: as a power input it would join the global \
             net {} in KiCad",
            pin.name
        );
        warnings.push(about_pins(codes::HIDDEN_POWER, message, [number]));
    }
}

/// Changes one pin of a unit; the body stays.
fn change_pin(
    (_, pins, graphics): &mut Unit<'_>,
    i: usize,
    e: &PinEdit,
    power: bool,
    warnings: &mut Vec<Diagnostic>,
) -> Result<(), Error> {
    if let Some(to) = e.side
        && e.at.is_none()
        && side(&pins[i]) != to
    {
        let Some((at, length)) = free_place(pins, graphics, to) else {
            return invalid(format!(
                "say `at` for pin {}: the symbol has no body",
                e.number
            ));
        };
        // As long as its new neighbours, or it would not end on the body.
        pins[i].position = at;
        pins[i].length = length;
    }
    let pin = &mut pins[i];
    let by_number = pin.name == pin.number;
    if let Some(n) = &e.new_number {
        pin.number = new_number(&format!("pin {}", e.number), n)?;
    }
    match &e.name {
        Some(n) if !n.trim().is_empty() => pin.name.clone_from(n),
        // A pin without a name is named by its number.
        None if !by_number => {}
        _ => pin.name.clone_from(&pin.number),
    }
    if let Some(pads) = &e.pads {
        pin.pad_numbers = pad_numbers(&pin.number, pads);
    }
    if let Some(net) = &e.hidden_net {
        pin.hidden_net = net_name(net);
    }
    let was_hidden = pin.hidden;
    pin.hidden = e.hidden.unwrap_or(pin.hidden);
    if let Some(kind) = e.kind {
        pin.electrical = electrical(kind);
    }
    // Keep an imported hidden supply intact when editing unrelated fields.
    if !was_hidden || e.kind.is_some() {
        avoid_global_net(pin, &e.number, power, warnings);
    }
    decorate(pin, e.inverted, e.clock);
    if let Some(to) = e.side {
        pin.direction = direction(to);
    }
    if let Some([x, y]) = e.at {
        pin.position = Point::new(mm(x), mm(y));
    }
    Ok(())
}

fn kind(e: PinElectrical) -> PinKind {
    match e {
        PinElectrical::Input => PinKind::Input,
        PinElectrical::Output => PinKind::Output,
        PinElectrical::Bidirectional => PinKind::Bidirectional,
        PinElectrical::TriState => PinKind::TriState,
        PinElectrical::PowerIn => PinKind::PowerInput,
        PinElectrical::PowerOut => PinKind::PowerOutput,
        PinElectrical::OpenCollector => PinKind::OpenDrain,
        PinElectrical::OpenEmitter => PinKind::OpenEmitter,
        PinElectrical::NoConnect => PinKind::NoConnect,
        PinElectrical::Passive | PinElectrical::Unspecified | PinElectrical::Free => {
            PinKind::Passive
        }
    }
}

/// Whether a property says something: KiCad writes `~` for an empty one.
fn is_told(value: &str) -> bool {
    !value.trim().is_empty() && value != "~"
}

/// The datasheet: the copy that the writers take, else the field in another spelling.
fn datasheet(s: &SchSymbol) -> &str {
    let known = ["Datasheet", "datasheet"].into_iter();
    let known = known.filter_map(|name| s.properties.get(name));
    let all = s.properties.iter();
    let all = all.filter(|(key, _)| same_field(key, "Datasheet"));
    let mut values = known.chain(all.map(|(_, value)| value));
    values.find(|v| is_told(v)).map_or("", String::as_str)
}

/// What a symbol holds, as the spec of one like it: its texts, its pins, and which side every
/// pin is on. Drawings other than a rectangular body do not come along, nor does the simulation
/// model.
pub fn describe(s: &SchSymbol) -> SymbolSpec {
    let mut spec = SymbolSpec {
        name: s.lib_id.clone(),
        reference: s.designator.trim_end_matches('?').to_owned(),
        value: s.value.clone(),
        footprint: s.footprint.clone().unwrap_or_default(),
        description: s.description().to_owned(),
        datasheet: datasheet(s).to_owned(),
        ..SymbolSpec::default()
    };
    let told = |value: &&String| is_told(value);
    for (key, value) in s.properties.iter().filter(|(_, v)| told(v)) {
        match key.to_ascii_lowercase().as_str() {
            "reference" | "value" | "footprint" | "comment" | "designator" | "datasheet" => {}
            _ if same_field(key, "Description") => {}
            "ki_keywords" => {
                spec.keywords = value.split_whitespace().map(str::to_owned).collect();
            }
            _ => {
                spec.fields.insert(key.clone(), value.clone());
            }
        }
    }
    let mut known = BTreeSet::new();
    let many = !s.other_units.is_empty();
    for (unit, pins) in pins_of(s) {
        let mut layout = Layout::default();
        // Pins of one name in one place are one pin with several numbers.
        let mut drawn: Vec<(Point, Edge, PinSpec)> = Vec::new();
        // The shown one comes first, whatever the order of the file: it has the pin's type.
        let mut pins: Vec<&Pin> = pins.iter().collect();
        pins.sort_by_key(|p| p.hidden || !p.show_number);
        for p in pins {
            if !known.insert(p.number.as_str()) {
                continue;
            }
            let to = side(p);
            let name = if p.name == "~" { "" } else { &p.name };
            let same = |(at, e, q): &&mut (Point, Edge, PinSpec)| {
                let alone = q.pads.is_empty() && p.pad_numbers.is_empty();
                *at == p.position && *e == to && q.name == name && alone
            };
            if let Some((.., q)) = drawn.iter_mut().find(same) {
                q.numbers.push(p.number.clone());
                continue;
            }
            let (inverted, clock) = marks(p.decoration);
            let pin = PinSpec {
                numbers: vec![p.number.clone()],
                name: name.to_owned(),
                kind: kind(p.electrical),
                unit: many.then_some(unit),
                inverted,
                clock,
                pads: p.pad_numbers.clone(),
                hidden: p.hidden,
                hidden_net: p.hidden_net.clone(),
                ..PinSpec::default()
            };
            drawn.push((p.position, to, pin));
        }
        for to in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let mut here: Vec<_> = drawn.iter().filter(|(_, e, _)| *e == to).collect();
            here.sort_by_key(|(at, ..)| along(to, *at));
            let mut list = Vec::new();
            let mut last: Option<Coord> = None;
            for (at, _, pin) in here {
                let at = along(to, *at);
                let gap = last.map_or(0, |l| (at - l) / GRID - 1).clamp(0, 20);
                list.extend((0..gap).map(|_| "-".to_owned()));
                list.push(pin.numbers[0].clone());
                last = Some(at);
            }
            match to {
                Edge::Left => layout.left = list,
                Edge::Right => layout.right = list,
                Edge::Top => layout.top = list,
                Edge::Bottom => layout.bottom = list,
            }
        }
        spec.pins.extend(drawn.into_iter().map(|(.., p)| p));
        spec.units.push(layout);
    }
    spec
}

/// Where a pin's wire end is, millimetres, x to the right and y up; for listing pins.
pub fn place(pin: &Pin) -> [f64; 2] {
    [to_mm(pin.position.x), to_mm(pin.position.y)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbol::build;

    fn regulator() -> SchSymbol {
        let spec = r#"
            name = "REG1"
            description = "Regulator"
            fields = { MPN = "X" }
            pins = [
                { numbers = ["1"], name = "IN", kind = "power_input" },
                { numbers = ["2"], name = "GND", kind = "power_input" },
                { numbers = ["3"], name = "EN", kind = "input" },
                { numbers = ["4", "5"], name = "OUT", kind = "power_output" },
            ]
            units = [{ left = ["IN", "-", "EN"], right = ["OUT"], bottom = ["GND"] }]
        "#;
        build(&SymbolSpec::from_toml(spec).unwrap()).unwrap().symbol
    }

    fn edit(json: &str) -> SymbolEdit {
        serde_json::from_str(json).unwrap()
    }

    fn lines(before: &SchSymbol, after: &SchSymbol) -> Vec<String> {
        let changes = changes(before, after);
        changes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_symbol_describes_itself() {
        let s = regulator();
        let spec = describe(&s);
        assert_eq!(spec.units[0].left, ["1", "-", "3"]);
        assert!(spec.pins.iter().any(|p| p.numbers == ["4", "5"]));
        assert_eq!(spec.fields["MPN"], "X");
        // Drawing it again gives the same pins.
        let again = build(&spec).unwrap().symbol;
        assert_eq!(again.pins, s.pins);
    }

    #[test]
    fn pins_and_fields_change() {
        let before = regulator();
        let (s, warnings) = apply(
            &before,
            &edit(
                r#"{"name":"REG 2","reference":"IC","fields":{"MPN":null,"Maker":"M"},
                "description":"New","pins":[{"number":"3","name":"~{SHDN}","inverted":true},
                {"number":"4","new_number":"5"},{"number":"5","new_number":"4"}]}"#,
            ),
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            (&*s.lib_id, &*s.value, &*s.designator),
            ("REG_2", "REG_2", "IC")
        );
        assert!(!s.properties.contains_key("MPN"));
        assert_eq!(s.properties["Description"], "New");
        let pin = |n: &str| s.pins.iter().find(|p| p.number == n).unwrap();
        assert_eq!(pin("3").decoration, PinDecoration::Inverted);
        let lines = lines(&before, &s);
        assert!(
            lines.contains(&"Pin 3 (EN): name ~{SHDN}, inverted".to_owned()),
            "{lines:?}"
        );
        assert!(
            lines.contains(&"MPN removed, was X".to_owned()),
            "{lines:?}"
        );
    }

    #[test]
    fn a_new_pin_finds_its_place() {
        let before = regulator();
        let add = edit(r#"{"add_pins":[{"number":"6","name":"PG","kind":"open_drain"}]}"#);
        let (s, _) = apply(&before, &add).unwrap();
        let (new, out) = (s.pins.last().unwrap(), &s.pins[2]);
        let out = s.pins.iter().find(|p| p.number == "4").unwrap_or(out);
        assert_eq!(
            new.position,
            Point::new(out.position.x, out.position.y - GRID)
        );
        assert_eq!((new.direction, new.length), (180.0, out.length));

        // Several more make the body longer.
        let many: Vec<NewPin> = (10..16)
            .map(|n| NewPin {
                number: n.to_string(),
                side: Some(Edge::Left),
                ..NewPin::default()
            })
            .collect();
        let more = SymbolEdit {
            add_pins: many,
            ..SymbolEdit::default()
        };
        let (mut s, warnings) = apply(&before, &more).unwrap();
        let low = s.pins.iter().filter(|p| side(p) == Edge::Left);
        let low = low.map(|p| p.position.y).min().unwrap();
        let (a, b) = body(&mut s.graphics).unwrap();
        assert_eq!(a.y.min(b.y), low - GRID);
        // The pin below still ends on the body.
        let ground = s.pins.iter().find(|p| p.number == "2").unwrap();
        assert_eq!(ground.position.y + ground.length, low - GRID);
        assert!(warnings[0].message.contains("pin 2 moved"), "{warnings:?}");
        assert!(lines(&before, &s).contains(&"Body resized".to_owned()));
    }

    #[test]
    fn drawings_that_come_and_go_are_named() {
        let before = regulator();
        let mut s = before.clone();
        let mut round = s.graphics[0].clone();
        if let Shape::Rect { corner_radius, .. } = &mut round.shape {
            *corner_radius = 1_000_000;
        }
        s.graphics.push(round.clone());
        assert_eq!(lines(&before, &s), ["Drawings: 1 added"]);
        assert_eq!(lines(&s, &before), ["Drawings: 1 removed"]);
        s.graphics.swap(0, 1);
        let mut turned = s.clone();
        turned.graphics.swap(0, 1);
        assert_eq!(lines(&s, &turned), ["Drawings in another order"]);
        s.graphics = vec![round];
        assert_eq!(lines(&before, &s), ["Drawings: 1 added, 1 removed"]);
    }

    #[test]
    fn a_pin_changes_sides() {
        let before = regulator();
        let (s, _) = apply(&before, &edit(r#"{"pins":[{"number":"3","side":"top"}]}"#)).unwrap();
        let pin = s.pins.iter().find(|p| p.number == "3").unwrap();
        let ground = s.pins.iter().find(|p| p.number == "2").unwrap();
        assert_eq!((side(pin), pin.position.x), (Edge::Top, ground.position.x));
        assert!(pin.position.y > 0);
    }

    #[test]
    fn removing_the_last_pin_keeps_a_drawable_symbol() {
        let mut before = regulator();
        let remove = edit(r#"{"remove_pins":["1","2","3","4","5"]}"#);
        let (after, _) = apply(&before, &remove).unwrap();
        assert_eq!(after.pins, []);
        assert_eq!(after.graphics, before.graphics);
        let rebuilt = build(&describe(&after)).unwrap();
        assert_eq!(rebuilt.symbol.pins, []);
        assert_eq!(rebuilt.symbol.graphics.len(), 1);
        before.graphics.clear();
        let error = apply(&before, &remove).unwrap_err().to_string();
        assert!(error.contains("no pins or graphics"), "{error}");
    }

    #[test]
    fn mistakes_are_refused() {
        let s = regulator();
        for (json, why) in [
            (r#"{"pins":[{"number":"9","name":"X"}]}"#, "no pin 9"),
            (
                r#"{"pins":[{"number":"1","new_number":"2"}]}"#,
                "used twice",
            ),
            (
                r#"{"add_pins":[{"number":"1","kind":"input"}]}"#,
                "used twice",
            ),
            (
                r#"{"add_pins":[{"number":"8","kind":"input","unit":2}]}"#,
                "no unit 2",
            ),
            (r#"{"value":"REG1"}"#, "changes nothing"),
            (r#"{"pins":[{"number":"1","at":[1e300,0]}]}"#, "at most"),
        ] {
            let e = apply(&s, &edit(json)).unwrap_err().to_string();
            assert!(e.contains(why), "{json}: {e}");
        }
    }

    #[test]
    fn a_model_goes_with_the_pins() {
        let e = edit(
            r#"{"simulation":{"model":"REG","text":".subckt REG IN GND EN OUT\nR1 IN OUT 1\nR2 EN GND 1k\n.ends"}}"#,
        );
        let (s, _) = apply(&regulator(), &e).unwrap();
        assert_eq!(s.simulation.unwrap().nodes[2].pin.as_deref(), Some("3"));
    }
}
