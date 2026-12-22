//! Edits to a symbol of a library.
//!
//! A [`SymbolEdit`] says what changes; [`apply`] makes the changed symbol from the one a library
//! reader gives, and the library writers put the difference into the file. [`describe`] gives
//! what a symbol holds as the [`SymbolSpec`] that draws one like it.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::geometry::{Coord, Point, Shape, mm, to_mm};
use ecad_model::schematic::{Pin, PinDecoration, PinElectrical, SchGraphic, SchSymbol};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::simulation::Simulation;
use crate::symbol::{Edge, Layout, PinKind, PinSpec, SymbolSpec, electrical};

/// The pin grid.
const GRID: Coord = 2_540_000;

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
    /// Other fields to set, or with `None` to remove.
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
    /// The name, with `~{…}` around text that has an overbar.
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
}

/// One unit's pins and drawing.
type Unit<'a> = (u32, &'a mut Vec<Pin>, &'a mut Vec<SchGraphic>);

fn units(s: &mut SchSymbol) -> Vec<Unit<'_>> {
    let first = (s.unit.max(1), &mut s.pins, &mut s.graphics);
    let others = s.other_units.iter_mut();
    std::iter::once(first)
        .chain(others.map(|u| (u.unit, &mut u.pins, &mut u.graphics)))
        .collect()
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
fn body(graphics: &mut [SchGraphic]) -> Option<(&mut Point, &mut Point)> {
    graphics
        .iter_mut()
        .filter_map(|g| match &mut g.shape {
            Shape::Rect { min, max, .. } => Some((min, max)),
            _ => None,
        })
        .max_by_key(|(a, b)| i128::from((b.x - a.x).abs()) * i128::from((b.y - a.y).abs()))
}

/// The next free place on a side of a unit, one grid step after the last pin there, and the
/// wire end's length to the body.
fn free_place(pins: &[Pin], graphics: &mut [SchGraphic], to: Edge) -> Option<(Point, Coord)> {
    let length = |pins: &[Pin]| pins.iter().find(|p| p.length > 0).map(|p| p.length);
    let there = pins.iter().filter(|p| side(p) == to);
    if let Some(last) = there.max_by_key(|p| along(to, p.position)) {
        let at = match to {
            Edge::Left | Edge::Right => Point::new(last.position.x, last.position.y - GRID),
            Edge::Top | Edge::Bottom => Point::new(last.position.x + GRID, last.position.y),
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

/// Makes the body long enough for a pin's row or column. The pins on an edge that moves go with
/// it, or they would end inside the body.
fn grow(pins: &mut [Pin], graphics: &mut [SchGraphic], pin: &Pin) {
    let Some((a, b)) = body(graphics) else {
        return;
    };
    let room = GRID / 2;
    // By how much the lower and the higher edge move.
    let stretch = |a: &mut Coord, b: &mut Coord, at: Coord| {
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        let was = (*low, *high);
        if at - room < *low {
            *low = at - GRID;
        }
        if at + room > *high {
            *high = at + GRID;
        }
        (*low - was.0, *high - was.1)
    };
    let upright = matches!(side(pin), Edge::Left | Edge::Right);
    let (low, high) = if upright {
        stretch(&mut a.y, &mut b.y, pin.position.y)
    } else {
        stretch(&mut a.x, &mut b.x, pin.position.x)
    };
    for p in pins {
        match (upright, side(p)) {
            (true, Edge::Bottom) => p.position.y += low,
            (true, Edge::Top) => p.position.y += high,
            (false, Edge::Left) => p.position.x += low,
            (false, Edge::Right) => p.position.x += high,
            _ => {}
        }
    }
}

/// The changed symbol, and what its reader should look at.
///
/// # Errors
/// When the edit names a pin that does not exist, gives two pins one number, leaves no place for
/// a pin, or the simulation model does not go with the pins.
pub fn apply(before: &SchSymbol, edit: &SymbolEdit) -> Result<(SchSymbol, Vec<String>), Error> {
    let mut s = before.clone();
    let mut warnings = Vec::new();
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
    set_fields(&mut s, edit);
    change_pins(&mut s, edit)?;
    if let Some(simulation) = &edit.simulation {
        let (model, more) = simulation.resolve(&describe(&s))?;
        s.simulation = Some(model);
        warnings.extend(more);
    }
    if s == *before {
        return invalid("the edit changes nothing");
    }
    let asked = |n: &String| {
        let placed = |p: &&PinEdit| p.side.is_some() || p.at.is_some();
        edit.pins.iter().filter(placed).any(|p| p.number == *n)
    };
    let mut moved: Vec<String> = Vec::new();
    for ((_, old), (_, new)) in pins_of(before).zip(pins_of(&s)) {
        for p in old.iter().filter(|p| !asked(&p.number)) {
            let stays = |q: &Pin| q.position == p.position;
            if new.iter().any(|q| q.name == p.name && side(q) == side(p)) && !new.iter().any(stays)
            {
                moved.push(p.number.clone());
            }
        }
    }
    if !moved.is_empty() {
        warnings.push(format!(
            "the body grew and pin {} moved with its edge; wires to it on placed symbols need \
             reconnecting after an update",
            moved.join(", ")
        ));
    }
    // Two pins in one place are only meant for pins that are tied together.
    for (_, pins) in pins_of(&s) {
        for (i, p) in pins.iter().enumerate() {
            let same = |q: &&Pin| q.position == p.position && q.name != p.name;
            let old = |q: &Pin| pins_of(before).any(|(_, all)| all.contains(q));
            if let Some(q) = pins[..i].iter().find(same)
                && !(old(p) && old(q))
            {
                warnings.push(format!(
                    "pins {} and {} end at the same place",
                    q.number, p.number
                ));
            }
        }
    }
    Ok((s, warnings))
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
        // The tools differ in how they capitalize the usual ones.
        let same = |k: &&String| k.eq_ignore_ascii_case(key);
        let own = s.properties.keys().find(same).cloned();
        let own = own.unwrap_or_else(|| key.to_owned());
        match value {
            Some(value) => {
                s.properties.insert(own.clone(), value.to_owned());
            }
            None => {
                s.properties.remove(&own);
            }
        }
        match value {
            Some(value) => {
                for f in s.fields.iter_mut().filter(|f| f.name == own) {
                    value.clone_into(&mut f.text.text);
                }
            }
            None => s.fields.retain(|f| f.name != own),
        }
    }
}

fn change_pins(s: &mut SchSymbol, edit: &SymbolEdit) -> Result<(), Error> {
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
            let all: Vec<&str> = known.iter().map(String::as_str).collect();
            return invalid(format!(
                "the symbol has no pin {n}; its pins are {}",
                all.join(", ")
            ));
        }
    }
    // Some libraries give several pins one number; those may stay.
    let doubled: BTreeSet<String> = pins_of(s)
        .flat_map(|(_, pins)| {
            let twice = pins.iter().enumerate().filter(|(i, p)| {
                let before = &pins[..*i];
                before.iter().any(|q| q.number == p.number)
            });
            twice.map(|(_, p)| p.number.clone()).collect::<Vec<_>>()
        })
        .collect();
    let mut all = units(s);
    for (_, pins, _) in &mut all {
        pins.retain(|p| !edit.remove_pins.contains(&p.number));
    }
    // Numbers can be swapped, so every edit looks a pin up by the number it had.
    let numbers: Vec<Vec<String>> = all
        .iter()
        .map(|(_, pins, _)| pins.iter().map(|p| p.number.clone()).collect())
        .collect();
    for e in &edit.pins {
        for (k, (_, pins, graphics)) in all.iter_mut().enumerate() {
            let Some(i) = numbers[k].iter().position(|n| *n == e.number) else {
                continue;
            };
            if let Some(to) = e.side
                && e.at.is_none()
                && side(&pins[i]) != to
            {
                let Some((at, _)) = free_place(pins, graphics, to) else {
                    return invalid(format!(
                        "say `at` for pin {}: the symbol has no body",
                        e.number
                    ));
                };
                pins[i].position = at;
            }
            let pin = &mut pins[i];
            if let Some(n) = &e.new_number {
                pin.number.clone_from(n);
            }
            if let Some(n) = &e.name {
                pin.name.clone_from(n);
            }
            if let Some(kind) = e.kind {
                pin.electrical = electrical(kind);
            }
            decorate(pin, e.inverted, e.clock);
            if let Some(to) = e.side {
                pin.direction = direction(to);
            }
            if let Some([x, y]) = e.at {
                pin.position = Point::new(mm(x), mm(y));
            }
            if e.side.is_some() || e.at.is_some() {
                let pin = pin.clone();
                grow(pins, graphics, &pin);
            }
        }
    }
    for new in &edit.add_pins {
        let count = all.len();
        let unit = new.unit.unwrap_or_else(|| all[0].0);
        let Some((_, pins, graphics)) = all.iter_mut().find(|(u, ..)| *u == unit) else {
            return invalid(format!(
                "the symbol has {count} unit(s), and no unit {unit}"
            ));
        };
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
        // It looks like its neighbours.
        let near = pins.iter().find(|p| side(p) == to && !p.hidden);
        let like = near.or_else(|| pins.iter().find(|p| !p.hidden)).cloned();
        let mut pin = Pin {
            number: new.number.clone(),
            name: if new.name.trim().is_empty() {
                new.number.clone()
            } else {
                new.name.clone()
            },
            position,
            direction: direction(to),
            length: place.map_or(GRID, |(_, l)| l),
            electrical: electrical(new.kind),
            decoration: PinDecoration::Line,
            hidden: false,
            hidden_net: None,
            pad_numbers: Vec::new(),
            ..like.unwrap_or(Pin {
                show_name: true,
                show_number: true,
                name_offset: 508_000,
                name_size: 1_270_000,
                number_size: 1_270_000,
                ..Pin::default()
            })
        };
        decorate(&mut pin, Some(new.inverted), Some(new.clock));
        grow(pins, graphics, &pin);
        pins.push(pin);
    }
    if pins_of(s).all(|(_, pins)| pins.is_empty()) && !known.is_empty() {
        return invalid("the symbol would have no pins");
    }
    // A pin all units share is in each of them, but one unit has a number once.
    for (_, pins) in pins_of(s) {
        let mut seen = BTreeSet::new();
        for p in pins {
            if p.number.trim().is_empty() {
                return invalid(format!("pin {:?} has no number", p.name));
            }
            if !seen.insert(&p.number) && !doubled.contains(&p.number) {
                return invalid(format!("pin number {} is used twice", p.number));
            }
        }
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

/// What a symbol holds, as the spec of one like it: its texts, its pins, and which side every
/// pin is on. Drawings other than a rectangular body do not come along, nor does the simulation
/// model.
pub fn describe(s: &SchSymbol) -> SymbolSpec {
    let mut spec = SymbolSpec {
        name: s.lib_id.clone(),
        reference: s.designator.trim_end_matches('?').to_owned(),
        value: s.value.clone(),
        footprint: s.footprint.clone().unwrap_or_default(),
        ..SymbolSpec::default()
    };
    for (key, value) in &s.properties {
        if value.trim().is_empty() || value == "~" {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "reference" | "value" | "footprint" | "comment" | "designator" => {}
            "description" | "componentdescription" => spec.description.clone_from(value),
            "datasheet" => spec.datasheet.clone_from(value),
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
        for p in pins {
            if !known.insert(p.number.as_str()) {
                continue;
            }
            let to = side(p);
            let same = |(at, e, q): &&mut (Point, Edge, PinSpec)| {
                *at == p.position && *e == to && q.name == p.name
            };
            if let Some((.., q)) = drawn.iter_mut().find(same) {
                q.numbers.push(p.number.clone());
                continue;
            }
            let (inverted, clock) = marks(p.decoration);
            let pin = PinSpec {
                numbers: vec![p.number.clone()],
                name: if p.name == "~" {
                    String::new()
                } else {
                    p.name.clone()
                },
                kind: kind(p.electrical),
                unit: many.then_some(unit),
                inverted,
                clock,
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

/// The differences between two versions of a symbol, a line each, for people.
pub fn changes(before: &SchSymbol, after: &SchSymbol) -> Vec<String> {
    let mut out = Vec::new();
    let mut text = |what: &str, a: &str, b: &str| {
        if a != b {
            out.push(match (a, b) {
                ("", b) => format!("{what}: {b}"),
                (a, "") => format!("{what} removed, was {a}"),
                (a, b) => format!("{what}: {a} is now {b}"),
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
    for key in keys {
        let of = |s: &SchSymbol| s.properties.get(key).cloned().unwrap_or_default();
        if !matches!(key.as_str(), "Reference" | "Value" | "Footprint") {
            text(key, &of(before), &of(after));
        }
    }
    let list =
        |s: &SchSymbol| -> Vec<Pin> { pins_of(s).flat_map(|(_, pins)| pins.clone()).collect() };
    let (mut old, mut new) = (list(before), list(after));
    let same: Vec<Pin> = old.iter().filter(|p| new.contains(p)).cloned().collect();
    old.retain(|p| !same.contains(p));
    new.retain(|p| !same.contains(p));
    let label = |p: &Pin| {
        if p.name.is_empty() || p.name == p.number {
            format!("Pin {}", p.number)
        } else {
            let name = p.name.replace("~{", "").replace('}', "");
            format!("Pin {} ({name})", p.number)
        }
    };
    for b in &old {
        let by_number = new.iter().position(|a| a.number == b.number);
        let place = by_number.or_else(|| new.iter().position(|a| a.position == b.position));
        let Some(a) = place.map(|i| new.remove(i)) else {
            out.push(format!("{} removed", label(b)));
            continue;
        };
        let mut what = Vec::new();
        if a.number != b.number {
            what.push(format!("number {}", a.number));
        }
        if a.name != b.name {
            what.push(format!("name {}", a.name));
        }
        if a.electrical != b.electrical {
            let name = serde_json::to_value(kind(a.electrical)).unwrap_or_default();
            what.push(name.as_str().unwrap_or_default().replace('_', " "));
        }
        if a.decoration != b.decoration {
            what.push(match marks(a.decoration) {
                (false, false) => "no mark".to_owned(),
                (true, false) => "inverted".to_owned(),
                (false, true) => "clock".to_owned(),
                (true, true) => "inverted clock".to_owned(),
            });
        }
        if a.position != b.position || side(&a) != side(b) {
            what.push("moved".to_owned());
        }
        if what.is_empty() {
            what.push("look changed".to_owned());
        }
        out.push(format!("{}: {}", label(b), what.join(", ")));
    }
    out.extend(new.iter().map(|p| format!("{} added", label(p))));
    let bodies = |s: &SchSymbol| {
        let others = s.other_units.iter().map(|u| u.graphics.clone());
        std::iter::once(s.graphics.clone())
            .chain(others)
            .collect::<Vec<_>>()
    };
    if bodies(before) != bodies(after) {
        out.push("Body resized".to_owned());
    }
    if before.simulation != after.simulation {
        out.push("Simulation model changed".to_owned());
    }
    out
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
        let lines = changes(&before, &s);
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
        assert!(warnings[0].contains("pin 2 moved"), "{warnings:?}");
        assert!(changes(&before, &s).contains(&"Body resized".to_owned()));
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
            (r#"{"remove_pins":["1","2","3","4","5"]}"#, "no pins"),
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
