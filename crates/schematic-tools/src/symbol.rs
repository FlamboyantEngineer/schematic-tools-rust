//! Draws schematic symbols from a pin list.
//!
//! A [`SymbolSpec`] names a part's pins and what each does. Without a layout, [`build`] groups
//! them by function: inputs on the left, outputs on the right, supplies on top and grounds at
//! the bottom. With one ([`SymbolSpec::units`]), it puts the pins where the layout says, so a
//! symbol can look like the one in the datasheet's application circuit.
//!
//! Lines and shapes can go over the box ([`SymbolSpec::shapes`]), or in place of it with the wire
//! ends where a [`Drawing`] puts them.
//!
//! The result is an [`SchSymbol`] as the symbol library readers give, for the viewers and the
//! KiCad and Altium library writers. Pins sit on the 2.54 mm grid of both tools.

mod drawing;

pub use drawing::{Direction, Drawing, Graphic, Paint, Placement, drawing_schema};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ecad_model::Diagnostic;
use ecad_model::geometry::{
    Coord, Fill, HAlign, Point, Shape, Stroke, Text, TextStyle, VAlign, to_mm,
};
use ecad_model::nets;
use ecad_model::schematic::{
    Field, FieldRole, Pin, PinDecoration, PinElectrical, SchGraphic, SchSymbol, UnitBody,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::schema::{flag, list, object, text, texts};
use crate::simulation::Simulation;
use crate::{Error, codes};
pub(crate) use drawing::{add_shapes, shapes_schema};

/// The pin grid of both tools, and the usual distance between neighbouring pins.
pub(crate) const GRID: Coord = 2_540_000;
/// The usual text height of names, numbers and fields.
pub(crate) const TEXT: Coord = 1_270_000;
/// Distance of a pin name from the body's edge.
pub(crate) const NAME_OFFSET: Coord = 508_000;

/// The measures of a drawn box. The default is what most libraries of both tools have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    /// Distance between neighbouring pins, 2.54 mm. The body is a whole number of these large, and the
    /// pins sit on multiples of it, so on a sheet's grid when it is one.
    pub pitch: Coord,
    /// Length of every pin. `None` for 2.54 mm, or 5.08 mm when the pin numbers need it.
    pub pin_length: Option<Coord>,
    /// Text height of names, numbers and fields, 1.27 mm.
    pub text: Coord,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            pitch: GRID,
            pin_length: None,
            text: TEXT,
        }
    }
}

impl Style {
    /// Room for one character of a pin name.
    fn char(&self) -> Coord {
        self.text * 115 / 127
    }

    /// Rounds up to whole steps between pins.
    fn steps(&self, v: Coord) -> Coord {
        let v = v.max(0);
        v.div_euclid(self.pitch) + Coord::from(v % self.pitch != 0)
    }

    fn check(&self) -> Result<(), Error> {
        let far = 10 * GRID;
        for (what, v, least) in [
            ("pitch", self.pitch, GRID / 20),
            ("text", self.text, GRID / 20),
            ("pin_length", self.pin_length.unwrap_or(GRID), 0),
        ] {
            if !(least..=far).contains(&v) {
                return Err(Error::Invalid(format!(
                    "style.{what} is from {} to {} mm",
                    to_mm(least),
                    to_mm(far)
                )));
            }
        }
        Ok(())
    }
}

/// What to draw.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolSpec {
    /// The name in the library, usually the part number without packing options.
    pub name: String,
    /// Reference designator prefix, such as `U`, `R` or `J`; `U` when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reference: String,
    /// The value shown below the symbol; the name when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// One line on what the part is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Address or file name of the datasheet.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub datasheet: String,
    /// The footprint, by name; the caller fills it in when it adds both to a library.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub footprint: String,
    /// Words to find the part by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// More fields, such as `Manufacturer` and `MPN`. They are written hidden.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
    /// Every pin of the package. Use an empty list for a mechanical part.
    pub pins: Vec<PinSpec>,
    /// Where the pins go, one layout per unit. Empty: by function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<Layout>,
    /// Artwork and wire ends in place of the box and its layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<Drawing>,
    /// Shapes at any place, drawn over the box of the automatic layout. Not with `drawing`, which
    /// has its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<Graphic>,
    /// The simulation model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation: Option<Simulation>,
}

/// One pin, or several package pins of the same name and net drawn as one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinSpec {
    /// Package pin numbers. More than one number means pins joined inside the package, or that
    /// must be tied together: they are stacked and the first number is shown. The hidden ones of
    /// an output or a supply are passive, so that only the shown pin counts.
    pub numbers: Vec<String>,
    /// The name, with `~{…}` around text that has an overbar. Without one, as on most connectors,
    /// the pin is named by its first number (see [`PinSpec::label`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// What the pin does electrically. A spec has to say it for every pin, because rule checks
    /// rely on it.
    pub kind: PinKind,
    /// Pins of one group stay together, with a gap to the next group.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// The side of the body, against the side its function gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Edge>,
    /// The unit a pin without a layout belongs to, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<u32>,
    /// Drawn with an inversion bubble. An active-low pin has this or an overbar on its name,
    /// or both when the datasheet draws both.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverted: bool,
    /// Drawn with a clock wedge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clock: bool,
    /// The footprint's pads this pin goes to, when they are others than its one number: a pin `S` on
    /// the pads 1, 2 and 3. A file format without such a map says what it lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pads: Vec<String>,
    /// Not shown on the sheet, as the supply pins of gates in old libraries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The net a hidden pin is on without a wire (Altium).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_net: Option<String>,
}

/// What a pin does electrically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinKind {
    /// Driven from outside.
    Input,
    /// Drives a net.
    Output,
    /// Both.
    Bidirectional,
    /// An output that can be switched off.
    TriState,
    /// An open drain or open collector output.
    OpenDrain,
    /// An open emitter or open source output.
    OpenEmitter,
    /// A supply or ground the part needs.
    PowerInput,
    /// A supply the part gives.
    PowerOutput,
    /// No direction: resistors, connectors, programming pins.
    #[default]
    Passive,
    /// Not connected inside; must stay open.
    NoConnect,
}

impl PinKind {
    /// Every kind.
    pub const ALL: [Self; 10] = [
        Self::Input,
        Self::Output,
        Self::Bidirectional,
        Self::TriState,
        Self::OpenDrain,
        Self::OpenEmitter,
        Self::PowerInput,
        Self::PowerOutput,
        Self::Passive,
        Self::NoConnect,
    ];

    /// The kind in the words of the schematic editors, for people. In a file it is written as in
    /// `open_drain`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::Bidirectional => "Bidirectional",
            Self::TriState => "Tri-state",
            Self::OpenDrain => "Open drain",
            Self::OpenEmitter => "Open emitter",
            Self::PowerInput => "Power input",
            Self::PowerOutput => "Power output",
            Self::Passive => "Passive",
            Self::NoConnect => "Not connected",
        }
    }
}

/// JSON Schema of a [`PinKind`].
pub(crate) fn kind_schema() -> Value {
    json!({"type":"string","enum":PinKind::ALL,"description":"Electrical type, as in the pin table of the datasheet."})
}

/// JSON Schema of an [`Edge`].
pub(crate) fn side_schema(about: &str) -> Value {
    json!({"type":"string","enum":[Edge::Left, Edge::Right, Edge::Top, Edge::Bottom],"description":about})
}

/// JSON Schema of [`SymbolSpec`].
pub fn schema() -> Value {
    let names = json!({"type":"array","items":{"type":"string"}});
    let pin = object(
        &json!({
            "numbers": {"type":"array","items":{"type":"string"},"minItems":1,"description":"Package pins. More than one only for pins of one name and net."},
            "name": text("As printed, with ~{…} around text that has an overbar. Leave it out for connector pins without a printed signal name; the number is then the name."),
            "kind": kind_schema(),
            "inverted": flag("Inversion bubble, for an active-low pin."),
            "clock": flag("Clock wedge."),
            "group": text("Without units only. Pins in one group stay together."),
            "side": side_schema("Without units only. The side of the body, in place of the usual one for the pin's kind."),
            "unit": {"type":"integer","minimum":1,"description":"Without units only. Which unit the pin belongs to."},
            "pads": {"type":"array","items":{"type":"string"},"description":"Pads of the footprint, only when they are not the pin's number. For one pin that goes to several pads."},
            "hidden": flag("Not shown on the sheet. Avoid it: a wire cannot reach the pin."),
            "hidden_net": text("The net of a hidden pin, for Altium."),
        }),
        &["numbers", "kind"],
    );
    let unit = object(
        &json!({"left":names,"right":names,"top":names,"bottom":names}),
        &[],
    );
    let mut shapes = shapes_schema();
    shapes["description"] = json!(
        "Shapes over the automatic box, at any place in mm, X right, Y up. Not with drawing, which has its own."
    );
    object(
        &json!({
            "name": text("Library name, usually the part number without packing options."),
            "reference": text("Designator prefix, U by default."),
            "value": text("Shown below the symbol; the name by default."),
            "description": text("One line on what the part is."),
            "datasheet": text("Web address of the datasheet."),
            "footprint": text("Library:Name of an existing footprint."),
            "keywords": list(&json!({"type":"string"}), "Words to find the part by."),
            "fields": texts("More fields, such as Manufacturer and MPN."),
            "pins": list(&pin, "Every pin of the package. An empty list for a mechanical part, which gets a body without pins."),
            "units": list(&unit, "One layout per unit. An entry is a pin name or number, or - for a gap. Left and right go from the top, top and bottom from the left. Without it the pins go by function."),
            "drawing": drawing_schema(),
            "shapes": shapes,
            "simulation": crate::simulation::schema(),
        }),
        &["name", "pins"],
    )
}

/// A side of the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    /// Left.
    Left,
    /// Right.
    Right,
    /// Top.
    Top,
    /// Bottom.
    Bottom,
}

/// The pins of one unit by side: left and right from the top, top and bottom from the left.
///
/// An entry is a pin's name or one of its numbers, or `-` for a gap of one pin. A name that
/// several pins have places all of them. What is the number of one pin and the name of another
/// means the number.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// Pins on the left, from the top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
    /// Pins on the right, from the top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right: Vec<String>,
    /// Pins on top, from the left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<String>,
    /// Pins at the bottom, from the left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bottom: Vec<String>,
}

impl PinSpec {
    /// The name the symbol shows: the pin's own, or its first number when it has none.
    pub fn label(&self) -> &str {
        match self.name.trim() {
            "" => self.numbers.first().map_or("", |n| n.trim()),
            name => name,
        }
    }
}

impl SymbolSpec {
    /// Reads a TOML spec.
    ///
    /// # Errors
    /// When the text is not a valid spec.
    #[cfg(feature = "toml")]
    pub fn from_toml(text: &str) -> Result<Self, Error> {
        toml::from_str(text).map_err(|e| Error::Parse(e.to_string()))
    }

    /// Reads a JSON spec.
    ///
    /// # Errors
    /// When the text is not a valid spec.
    pub fn from_json(text: &str) -> Result<Self, Error> {
        // Some editors begin a file with a byte-order mark; the TOML reader skips it itself.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        serde_json::from_str(text).map_err(|e| Error::Parse(e.to_string()))
    }

    /// The name with the characters libraries reserve replaced.
    pub fn library_name(&self) -> String {
        self.name
            .trim()
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '*' | '?' | '{' | '}' => '_',
                c if c.is_whitespace() || c.is_control() => '_',
                c => c,
            })
            .collect()
    }
}

/// A drawn symbol.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// The symbol at the origin with its first unit, the others in `other_units`.
    pub symbol: SchSymbol,
    /// What the reader of the symbol should look at, such as pins the layout forgot. The codes are in
    /// [`codes`], and the items are the numbers of the pins.
    pub warnings: Vec<Diagnostic>,
}

/// One unit's pins by side; `None` is a gap.
#[derive(Default)]
struct Sides<'a> {
    left: Vec<Option<&'a PinSpec>>,
    right: Vec<Option<&'a PinSpec>>,
    top: Vec<Option<&'a PinSpec>>,
    bottom: Vec<Option<&'a PinSpec>>,
}

impl<'a> Sides<'a> {
    fn edge(&mut self, e: Edge) -> &mut Vec<Option<&'a PinSpec>> {
        match e {
            Edge::Left => &mut self.left,
            Edge::Right => &mut self.right,
            Edge::Top => &mut self.top,
            Edge::Bottom => &mut self.bottom,
        }
    }
}

/// Draws the symbol in the usual [`Style`].
///
/// # Errors
/// When the spec has no name, a pin has no number or one with a blank in it, two pins
/// have the same number, or the layout names a pin that does not exist or places one twice; when a
/// drawing is mixed with a layout, has impossible geometry or does not place every pin; and when the
/// simulation model does not go with the pins (see [`Simulation::resolve`]).
pub fn build(spec: &SymbolSpec) -> Result<Symbol, Error> {
    build_with(spec, &Style::default())
}

/// [`build`] with other measures. They do not change a [`Drawing`] but for the text height.
///
/// # Errors
/// As [`build`], and for a measure below 0.127 mm or above 25.4 mm.
pub fn build_with(spec: &SymbolSpec, style: &Style) -> Result<Symbol, Error> {
    style.check()?;
    let invalid = |s: String| Err(Error::Invalid(s));
    if spec.name.trim().is_empty() {
        return invalid("the symbol has no name".into());
    }
    // A spec can hold an entire model file. Copy it only if a pin number needs trimming.
    let mut trimmed = Cow::Borrowed(spec);
    for (i, pin) in spec.pins.iter().enumerate() {
        for (j, number) in pin.numbers.iter().enumerate() {
            let clean = number.trim();
            if clean.len() != number.len() {
                clean.clone_into(&mut trimmed.to_mut().pins[i].numbers[j]);
            }
        }
    }
    let spec = trimmed.as_ref();
    if let Some(drawing) = &spec.drawing {
        drawing.check(spec)?;
    }
    let mut numbers = BTreeSet::new();
    for p in &spec.pins {
        if p.unit == Some(0) {
            return invalid("unit 0 does not exist".into());
        }
        if p.numbers.is_empty() || p.numbers.iter().any(String::is_empty) {
            return invalid(format!("pin {:?} has no number", p.name));
        }
        for n in &p.numbers {
            if n.contains(char::is_whitespace) {
                return invalid(format!("pin number {n:?} has a blank in it"));
            }
            if !numbers.insert(n.as_str()) {
                return invalid(format!("pin number {n} is used twice"));
            }
        }
        if !p.pads.is_empty() && p.numbers.len() > 1 {
            return invalid(format!(
                "pin {} has several numbers, which are its pads; give `pads` to a pin with one",
                p.numbers.join(", ")
            ));
        }
    }
    let mut warnings = check(spec);
    let units = if spec.units.is_empty() {
        by_function(spec)?
    } else {
        placed(spec, &mut warnings)?
    };
    // Long numbers, such as those of grid arrays, need a longer pin, and so do two digits
    // beside an inversion bubble.
    let widest = spec.pins.iter().flat_map(|p| &p.numbers);
    let widest = widest.map(|n| n.chars().count()).max().unwrap_or(1);
    let bubbles = spec.pins.iter().any(|p| p.inverted);
    let long = widest > if bubbles { 1 } else { 2 };
    let usual = if long { 2 * GRID } else { GRID };
    let length = style.pin_length.unwrap_or(usual);

    let name = spec.library_name();
    let or = |a: &str, b: &str| if a.trim().is_empty() { b } else { a }.trim().to_owned();
    let designator = or(&spec.reference, "U");
    let value = or(&spec.value, &name);
    let mut bodies = units
        .iter()
        .map(|u| draw(u, style, length, &designator, &value));
    let first = bodies.next().unwrap_or_default();
    let mut symbol = SchSymbol {
        designator: designator.clone(),
        value: value.clone(),
        lib_id: name,
        footprint: (!spec.footprint.is_empty()).then(|| spec.footprint.clone()),
        unit: 1,
        unit_count: units.len() as u32,
        graphics: first.graphics,
        pins: first.pins,
        other_units: bodies
            .zip(2..)
            .map(|(b, unit)| UnitBody {
                unit,
                graphics: b.graphics,
                pins: b.pins,
            })
            .collect(),
        ..SchSymbol::default()
    };
    let field = |name: &str, text: &str, position: Point, v_align: VAlign, visible: bool| Field {
        name: name.to_owned(),
        text: Text {
            text: text.to_owned(),
            position,
            rotation: 0.0,
            style: TextStyle {
                height: style.text,
                width: style.text,
                h_align: HAlign::Left,
                v_align,
                ..TextStyle::default()
            },
            visible,
        },
        role: FieldRole::from_name(name),
        show_name: false,
    };
    symbol.fields = vec![
        field(
            "Reference",
            &designator,
            first.reference,
            VAlign::Bottom,
            true,
        ),
        field("Value", &value, first.value, VAlign::Top, true),
    ];
    let mut property = |key: &str, value: &str| {
        if !value.trim().is_empty() {
            symbol
                .properties
                .insert(key.to_owned(), value.trim().to_owned());
        }
    };
    property("Datasheet", &spec.datasheet);
    property("Description", &spec.description);
    property("ki_keywords", &spec.keywords.join(" "));
    for (key, value) in &spec.fields {
        let own = ["Reference", "Value", "Footprint"];
        if own.iter().any(|o| o.eq_ignore_ascii_case(key.trim())) {
            let message = format!("field {key} is set by the symbol itself");
            warnings.push(Diagnostic::warning(codes::OWN_FIELD, message).about(key.trim()));
        } else {
            property(key, value);
        }
    }
    if let Some(simulation) = &spec.simulation {
        let (model, more) = simulation.resolve(spec)?;
        symbol.simulation = Some(model);
        warnings.extend(more);
    }
    if let Some(drawing) = &spec.drawing {
        drawing.apply(spec, &mut symbol)?;
    }
    add_shapes(&spec.shapes, "shapes", &mut symbol)?;
    Ok(Symbol { symbol, warnings })
}

/// A warning about pins, with their numbers as its items.
pub(crate) fn about_pins(
    code: &str,
    message: String,
    numbers: impl IntoIterator<Item = impl AsRef<str>>,
) -> Diagnostic {
    let mut note = Diagnostic::warning(code, message);
    let numbers = numbers.into_iter();
    note.items = numbers.map(|n| n.as_ref().trim().to_owned()).collect();
    note
}

/// Pins whose type or inversion does not go with their name, as [`build`] says too. A symbol of a
/// library is checked by what [`describe`](crate::edit::describe) gives.
pub fn check(spec: &SymbolSpec) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    // The other halves of differential pairs.
    let positive = spec
        .pins
        .iter()
        .map(|p| plain(p.label()).to_ascii_lowercase());
    let positive: HashSet<String> = positive.filter(|n| n.ends_with("_p")).collect();
    for p in &spec.pins {
        let name = plain(p.label());
        let pin = format!("pin {} ({name})", p.numbers.join(", "));
        let mut say = |code: &str, message: String| out.push(about_pins(code, message, &p.numbers));
        let supply = matches!(
            p.kind,
            PinKind::PowerInput | PinKind::PowerOutput | PinKind::Passive
        );
        if (is_ground(p.label()) || is_supply(&name)) && !supply {
            say(
                codes::SUPPLY_TYPE,
                format!("{pin} looks like a supply but is not a power pin"),
            );
        }
        let unconnected = matches!(name.to_ascii_uppercase().as_str(), "NC" | "N/C" | "N.C.");
        if unconnected && p.kind != PinKind::NoConnect {
            say(
                codes::NO_CONNECT_TYPE,
                format!(
                    "{pin} is not of the type no_connect; keep it so only if it has to be wired"
                ),
            );
        }
        let bare = |s: &str| s.replace(['_', '-', ' '], "").to_ascii_lowercase();
        if p.numbers
            .iter()
            .any(|n| bare(&name) == bare(&format!("pin{n}")))
        {
            say(
                codes::NAME_REPEATS_NUMBER,
                format!(
                    "{pin} only repeats its number; leave the name out to call it {}",
                    p.numbers.first().map_or("", String::as_str)
                ),
            );
        }
        let marked = p.inverted || p.name.contains("~{");
        if !marked && is_active_low(&name, &positive) {
            say(
                codes::ACTIVE_LOW_UNMARKED,
                format!(
                    "{pin} looks active low but has neither an overbar nor an inversion bubble"
                ),
            );
        }
    }
    let pins = &spec.pins;
    if pins.len() > 3
        && matches!(spec.reference.trim(), "" | "U" | "IC")
        && pins.iter().all(|p| p.kind == PinKind::Passive)
    {
        out.push(Diagnostic::warning(
            codes::ALL_PASSIVE,
            "every pin is passive; rule checks need the types of the pin table",
        ));
    }
    out
}

/// Whether a name is that of a supply rail: `VDD`, `AVCC`, `VBAT`, `V+`.
fn is_supply(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let rail = n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    let rail = rail.strip_prefix(['A', 'D', 'P']).unwrap_or(rail);
    matches!(rail, "VCC" | "VDD" | "VBAT" | "VCCIO" | "VDDIO") || n == "V+"
}

/// Whether datasheets write active-low signals like this: `WP#`, `/CS`, `nRESET`, `RST_N`. `positive`
/// has the names in lower case that end in `_p`.
fn is_active_low(name: &str, positive: &HashSet<String>) -> bool {
    if name.ends_with('#') || name.starts_with(['/', '~']) {
        return true;
    }
    if let Some(base) = name.strip_suffix("_N").or_else(|| name.strip_suffix("_n")) {
        // The other half of a differential pair is no inversion.
        return !positive.contains(&format!("{base}_p").to_ascii_lowercase());
    }
    let mut chars = name.chars();
    chars.next() == Some('n')
        && chars.clone().count() > 1
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Whether a name is that of a pin that goes to ground: a ground, the negative supply, or the exposed
/// pad. A signal about one of them, such as `GND_SENSE` or `THERMAL_ALERT`, is none.
fn is_ground(name: &str) -> bool {
    let n = plain(name).to_ascii_uppercase();
    let mut words = n
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty());
    let pad = |w: &str| matches!(w, "EP" | "EPAD" | "PAD" | "THERMAL" | "EXPOSED");
    n == "V-"
        || nets::is_ground(&n.replace("VEE", "VSS"))
        || words.clone().next().is_some() && words.all(pad)
}

/// The side a pin's function gives it.
fn usual_edge(p: &PinSpec) -> Edge {
    p.side.unwrap_or(match p.kind {
        PinKind::PowerInput | PinKind::Passive if is_ground(p.label()) => Edge::Bottom,
        PinKind::PowerInput => Edge::Top,
        PinKind::Input | PinKind::NoConnect => Edge::Left,
        _ => Edge::Right,
    })
}

/// Adds `p` to a side, after a gap when it starts another group.
fn push_grouped<'a>(side: &mut Vec<Option<&'a PinSpec>>, p: &'a PinSpec) {
    let last = side.iter().rev().flatten().next();
    let vertical = |p: &PinSpec| matches!(usual_edge(p), Edge::Top | Edge::Bottom);
    if last.is_some_and(|l| {
        !vertical(p)
            && (l.group != p.group
                || (l.kind == PinKind::NoConnect) != (p.kind == PinKind::NoConnect))
    }) {
        side.push(None);
    }
    side.push(Some(p));
}

fn by_function(spec: &SymbolSpec) -> Result<Vec<Sides<'_>>, Error> {
    // Mechanical parts still need a body and fields on the sheet.
    if spec.pins.is_empty() {
        return Ok(vec![Sides::default()]);
    }
    let count = spec.pins.iter().filter_map(|p| p.unit).max().unwrap_or(1);
    if count as usize > spec.pins.len() {
        return Err(Error::Invalid(format!("unit {count} does not exist")));
    }
    // Groups in the order the pins name them; unconnected pins last.
    let mut groups = HashMap::new();
    let mut pins = Vec::with_capacity(spec.pins.len());
    for p in &spec.pins {
        let next = groups.len();
        let group = *groups.entry(p.group.as_str()).or_insert(next);
        pins.push(((p.kind == PinKind::NoConnect, group), p));
    }
    pins.sort_by_key(|&(key, _)| key);
    let mut units: Vec<Sides> = (0..count).map(|_| Sides::default()).collect();
    for (_, p) in pins {
        let unit = p.unit.unwrap_or(1) as usize - 1;
        push_grouped(units[unit].edge(usual_edge(p)), p);
    }
    if let Some(i) = units
        .iter()
        .position(|u| u.left.len() + u.right.len() + u.top.len() + u.bottom.len() == 0)
    {
        return Err(Error::Invalid(format!("unit {} has no pins", i + 1)));
    }
    Ok(units)
}

/// The pins of a spec by number and by name.
struct PinIndex<'a> {
    numbers: HashMap<&'a str, usize>,
    names: HashMap<&'a str, Vec<usize>>,
    /// By the name without overbars.
    plain: HashMap<String, Vec<usize>>,
}

impl<'a> PinIndex<'a> {
    fn new(pins: &'a [PinSpec]) -> Self {
        let mut this = Self {
            numbers: HashMap::new(),
            names: HashMap::new(),
            plain: HashMap::new(),
        };
        for (i, p) in pins.iter().enumerate() {
            for n in &p.numbers {
                this.numbers.entry(n).or_insert(i);
            }
            this.names.entry(p.label()).or_default().push(i);
            this.plain.entry(plain(p.label())).or_default().push(i);
        }
        this
    }

    /// The pins of a name. `EN` also finds `~{EN}`, but not beside a pin that is just `EN`: `Q` and
    /// `~{Q}` are two pins of a flip-flop.
    fn called(&self, name: &str) -> &[usize] {
        let found = self
            .names
            .get(name)
            .or_else(|| self.plain.get(&plain(name)));
        found.map_or(&[], Vec::as_slice)
    }
}

/// Follows the spec's layouts; pins they leave out go where their function puts them.
fn placed<'a>(
    spec: &'a SymbolSpec,
    warnings: &mut Vec<Diagnostic>,
) -> Result<Vec<Sides<'a>>, Error> {
    let index = PinIndex::new(&spec.pins);
    let mut used = vec![false; spec.pins.len()];
    let mut units = Vec::new();
    // Entries that are the number of one pin and the name of another, with that other pin.
    let mut unclear: Vec<(&str, usize)> = Vec::new();
    for layout in &spec.units {
        let mut sides = Sides::default();
        for (edge, entries) in [
            (Edge::Left, &layout.left),
            (Edge::Right, &layout.right),
            (Edge::Top, &layout.top),
            (Edge::Bottom, &layout.bottom),
        ] {
            for entry in entries {
                let entry = entry.trim();
                if entry.is_empty() || entry == "-" {
                    sides.edge(edge).push(None);
                    continue;
                }
                // A number wins over a name: names such as `1` exist on connectors, where the
                // two agree.
                let taken = index.numbers.get(entry).copied();
                let called = index.called(entry);
                let mut hint = String::new();
                if let Some(taken) = taken
                    && let Some(&i) = called.iter().find(|i| **i != taken)
                {
                    unclear.push((entry, i));
                    hint = format!(
                        ": {entry} is the number of pin {}, so write {} for the pin called {entry}",
                        spec.pins[taken].label(),
                        spec.pins[i].numbers[0]
                    );
                }
                let found = taken.as_ref().map_or(called, std::slice::from_ref);
                for &i in found {
                    if used[i] {
                        return Err(Error::Invalid(format!(
                            "the layout places pin {entry} twice{hint}"
                        )));
                    }
                    used[i] = true;
                    sides.edge(edge).push(Some(&spec.pins[i]));
                }
                if found.is_empty() {
                    return Err(Error::Invalid(format!(
                        "the layout names pin {entry}, which is not in the pin list"
                    )));
                }
            }
        }
        units.push(sides);
    }
    // When the other pin has its own entry, the layout means the numbers.
    for (entry, i) in unclear.into_iter().filter(|(_, i)| !used[*i]) {
        let other = &spec.pins[i];
        let message = format!(
            "the layout's {entry} was taken as a pin number; for the pin called {entry} write {}",
            other.numbers[0]
        );
        warnings.push(about_pins(codes::AMBIGUOUS_NAME, message, &other.numbers));
    }
    let mut first = true;
    for (p, _) in spec.pins.iter().zip(&used).filter(|(_, used)| !**used) {
        let unit = (p.unit.unwrap_or(1) as usize).min(units.len()) - 1;
        let side = units[unit].edge(usual_edge(p));
        if first && side.last().is_some_and(Option::is_some) {
            side.push(None);
        }
        first = false;
        side.push(Some(p));
        let message = format!(
            "pin {} ({}) is not in the layout; it was added where its function puts it",
            p.numbers.join(", "),
            p.label()
        );
        warnings.push(about_pins(codes::NOT_IN_LAYOUT, message, &p.numbers));
    }
    Ok(units)
}

/// A name without overbar marks.
fn plain(name: &str) -> String {
    name.replace("~{", "").replace('}', "")
}

/// One drawn unit and the places of its reference and value.
#[derive(Default)]
struct Body {
    graphics: Vec<SchGraphic>,
    pins: Vec<Pin>,
    reference: Point,
    value: Point,
}

fn draw(sides: &Sides, style: &Style, length: Coord, designator: &str, value: &str) -> Body {
    let (pitch, text) = (style.pitch, style.text);
    let steps = |v: Coord| style.steps(v);
    let trim = |side: &[Option<&PinSpec>]| -> usize {
        side.iter().rposition(Option::is_some).map_or(0, |i| i + 1)
    };
    let name = |side: &[Option<&PinSpec>]| -> Coord {
        side.iter()
            .flatten()
            .map(|p| {
                let clock = if p.clock { text } else { 0 };
                NAME_OFFSET + clock + plain(p.label()).chars().count() as Coord * style.char()
            })
            .max()
            .unwrap_or(0)
    };
    let (left, right) = (name(&sides.left), name(&sides.right));
    let (top, bottom) = (name(&sides.top), name(&sides.bottom));
    let rows = trim(&sides.left).max(trim(&sides.right)) as Coord;
    let columns = trim(&sides.top).max(trim(&sides.bottom)) as Coord;

    // The names of top and bottom pins run into the body. Either they get a column between the
    // side names, or rows above and below them: whichever makes the smaller body.
    let across = (columns - 1).max(0) * pitch;
    let column = if columns > 0 { across + pitch } else { pitch };
    let beside = {
        let half = steps(left.max(right) + column / 2).max(2);
        let inner = if columns > 0 { steps(top + bottom) } else { 0 };
        (2 * half, 0, 0, (rows + 1).max(inner).max(2))
    };
    let above = {
        let width = steps(left + right + pitch).max(columns + 1).max(4);
        let (up, down) = (steps(top), steps(bottom));
        (width + width % 2, up, down, rows + 1 + up + down)
    };
    let (width, up, _, height) = if above.0 * above.3 < beside.0 * beside.3 {
        above
    } else {
        beside
    };

    // The body's top left corner; the middle of the symbol sits near the origin.
    let x0 = -(width / 2) * pitch;
    let y0 = height.div_euclid(2) * pitch;
    let (x1, y1) = (x0 + width * pitch, y0 - height * pitch);
    let mut pins = Vec::new();
    let mut place = |side: &[Option<&PinSpec>], start: Point, step: Point, direction: f64| {
        for (i, p) in side.iter().enumerate() {
            if let Some(p) = p {
                let i = i as Coord;
                let at = Point::new(start.x + step.x * i, start.y + step.y * i);
                stack(&mut pins, p, at, direction, (length, text));
            }
        }
    };
    let row = y0 - (up + 1) * pitch;
    let down = Point::new(0, -pitch);
    place(&sides.left, Point::new(x0 - length, row), down, 0.0);
    place(&sides.right, Point::new(x1 + length, row), down, 180.0);
    let along = |side: &[Option<&PinSpec>]| -> Coord {
        let n = (trim(side) as Coord - 1).max(0);
        -(n / 2) * pitch
    };
    let step = Point::new(pitch, 0);
    place(
        &sides.top,
        Point::new(along(&sides.top), y0 + length),
        step,
        270.0,
    );
    place(
        &sides.bottom,
        Point::new(along(&sides.bottom), y1 - length),
        step,
        90.0,
    );

    // The reference above the body and the value below it, clear of the pins there.
    let beside_pins = |side: &[Option<&PinSpec>], label: &str| -> Coord {
        // Altium's default font is larger than the pin names.
        let room = label.chars().count() as Coord * style.char() * 4 / 3;
        if trim(side) == 0 || along(side) - x0 >= room {
            x0
        } else {
            along(side) + trim(side) as Coord * pitch - pitch / 2
        }
    };
    Body {
        graphics: vec![SchGraphic {
            shape: Shape::Rect {
                min: Point::new(x0, y1),
                max: Point::new(x1, y0),
                corner_radius: 0,
            },
            stroke: Stroke {
                width: 254_000,
                ..Stroke::default()
            },
            fill: Fill::Background,
        }],
        pins,
        reference: Point::new(beside_pins(&sides.top, designator), y0 + text / 2),
        value: Point::new(beside_pins(&sides.bottom, value), y1 - text / 2),
    }
}

/// The electrical type of the readers and writers.
pub(crate) fn electrical(kind: PinKind) -> PinElectrical {
    match kind {
        PinKind::Input => PinElectrical::Input,
        PinKind::Output => PinElectrical::Output,
        PinKind::Bidirectional => PinElectrical::Bidirectional,
        PinKind::TriState => PinElectrical::TriState,
        PinKind::OpenDrain => PinElectrical::OpenCollector,
        PinKind::OpenEmitter => PinElectrical::OpenEmitter,
        PinKind::PowerInput => PinElectrical::PowerIn,
        PinKind::PowerOutput => PinElectrical::PowerOut,
        PinKind::Passive => PinElectrical::Passive,
        PinKind::NoConnect => PinElectrical::NoConnect,
    }
}

/// Adds the pins of `p` at one place: the first shown, the others hidden under it.
fn stack(
    out: &mut Vec<Pin>,
    p: &PinSpec,
    position: Point,
    direction: f64,
    (length, text): (Coord, Coord),
) {
    let electrical = electrical(p.kind);
    let decoration = match (p.inverted, p.clock) {
        (false, false) => PinDecoration::Line,
        (true, false) => PinDecoration::Inverted,
        (false, true) => PinDecoration::Clock,
        (true, true) => PinDecoration::InvertedClock,
    };
    for (i, number) in p.numbers.iter().enumerate() {
        // Two outputs on one net are an error to a rule check; the ones underneath are the
        // same output. And KiCad joins a hidden power input to the global net of its name,
        // whatever the shown one is wired to.
        let alone = matches!(
            p.kind,
            PinKind::Output | PinKind::PowerOutput | PinKind::PowerInput
        );
        out.push(Pin {
            number: number.trim().to_owned(),
            name: p.label().to_owned(),
            position,
            direction,
            length,
            electrical: if i > 0 && alone {
                PinElectrical::Passive
            } else {
                electrical
            },
            decoration,
            hidden: i > 0 || p.hidden,
            hidden_net: p.hidden_net.clone(),
            pad_numbers: pad_numbers(number.trim(), &p.pads),
            show_name: true,
            show_number: true,
            name_offset: NAME_OFFSET,
            name_size: text,
            number_size: text,
            ..Pin::default()
        });
    }
}

/// The pads of a pin as the model has them: none when they are just its number.
pub(crate) fn pad_numbers(number: &str, pads: &[String]) -> Vec<String> {
    let pads = pads.iter().map(|n| n.trim()).filter(|n| !n.is_empty());
    let pads: Vec<String> = pads.map(str::to_owned).collect();
    if pads == [number] { Vec::new() } else { pads }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(number: &str, name: &str, kind: PinKind) -> PinSpec {
        PinSpec {
            numbers: number.split(',').map(str::to_owned).collect(),
            name: name.into(),
            kind,
            ..PinSpec::default()
        }
    }

    fn part() -> SymbolSpec {
        SymbolSpec {
            name: "LM/358".into(),
            pins: vec![
                pin("1", "OUT", PinKind::Output),
                pin("2", "~{EN}", PinKind::Input),
                pin("3", "IN", PinKind::Input),
                pin("4,9", "GND", PinKind::PowerInput),
                pin("5", "VDD", PinKind::PowerInput),
                pin("6", "NC", PinKind::NoConnect),
            ],
            ..SymbolSpec::default()
        }
    }

    fn at<'a>(s: &'a Symbol, number: &str) -> &'a Pin {
        s.symbol.pins.iter().find(|p| p.number == number).unwrap()
    }

    #[test]
    fn mechanical_part_has_a_body_but_no_connections() {
        let spec = SymbolSpec::from_toml("name = 'Spacer'\nreference = 'MP'\npins = []").unwrap();
        let built = build(&spec).unwrap();
        assert_eq!(built.warnings, []);
        assert_eq!(built.symbol.pins, []);
        assert_eq!(built.symbol.graphics.len(), 1);
        assert_eq!(built.symbol.fields[0].text.text, "MP");
        assert_eq!(built.symbol.fields[1].text.text, "Spacer");
        assert!(SymbolSpec::from_toml("name = 'Spacer'").is_err());
    }

    #[test]
    fn groups_pins_by_function() {
        let s = build(&part()).unwrap();
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert_eq!(s.symbol.lib_id, "LM_358");
        assert_eq!(s.symbol.designator, "U");
        let dir = |n: &str| at(&s, n).direction;
        assert_eq!(
            [dir("1"), dir("2"), dir("3"), dir("4"), dir("5"), dir("6")],
            [180.0, 0.0, 0.0, 90.0, 270.0, 0.0]
        );
        // Unconnected pins stay apart.
        assert_eq!(at(&s, "3").position.y - at(&s, "6").position.y, 2 * GRID);
        for p in &s.symbol.pins {
            assert_eq!(
                (p.position.x % GRID, p.position.y % GRID),
                (0, 0),
                "{}",
                p.number
            );
        }
        // Joined pins are stacked, and only one is shown.
        let (a, b) = (at(&s, "4"), at(&s, "9"));
        assert_eq!(a.position, b.position);
        assert!(!a.hidden && b.hidden);
    }

    #[test]
    fn follows_a_layout_and_reports_what_it_forgot() {
        let mut spec = part();
        spec.units = vec![Layout {
            left: ["IN", "-", "EN"].map(str::to_owned).into(),
            right: ["VDD", "OUT"].map(str::to_owned).into(),
            bottom: vec!["4".into()],
            ..Layout::default()
        }];
        let s = build(&spec).unwrap();
        assert_eq!(at(&s, "3").position.y - at(&s, "2").position.y, 2 * GRID);
        assert!((at(&s, "5").direction - 180.0).abs() < f64::EPSILON);
        assert_eq!(s.warnings.len(), 1);
        assert!(
            s.warnings[0].message.contains("pin 6 (NC)"),
            "{:?}",
            s.warnings
        );
        spec.units[0].top.push("IN".into());
        assert!(build(&spec).is_err(), "placed twice");
        spec.units[0].top[0] = "RESET".into();
        assert!(build(&spec).is_err(), "no such pin");
    }

    #[test]
    fn names_do_not_meet_inside_the_body() {
        for columns in 0..6 {
            let mut spec = part();
            for i in 0..columns {
                let name = format!("A_LONG_SUPPLY_{i}");
                spec.pins
                    .push(pin(&format!("1{i}"), &name, PinKind::PowerInput));
            }
            let s = build(&spec).unwrap();
            let Shape::Rect { min, max, .. } = s.symbol.graphics[0].shape else {
                panic!("a rectangle");
            };
            // The rectangle each shown name covers.
            let boxes: Vec<(Point, Point)> = s
                .symbol
                .pins
                .iter()
                .filter(|p| !p.hidden)
                .map(|p| {
                    let (sin, cos) = p.direction.to_radians().sin_cos();
                    let (dx, dy) = (cos.round() as Coord, sin.round() as Coord);
                    let from = p.length + NAME_OFFSET;
                    let to = from + plain(&p.name).chars().count() as Coord * 1_100_000;
                    let half = TEXT / 2;
                    let (a, b) = (
                        Point::new(p.position.x + dx * from, p.position.y + dy * from),
                        Point::new(p.position.x + dx * to, p.position.y + dy * to),
                    );
                    (
                        Point::new(
                            a.x.min(b.x) - half * dy.abs(),
                            a.y.min(b.y) - half * dx.abs(),
                        ),
                        Point::new(
                            a.x.max(b.x) + half * dy.abs(),
                            a.y.max(b.y) + half * dx.abs(),
                        ),
                    )
                })
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(a.0.x >= min.x && a.0.y >= min.y && a.1.x <= max.x && a.1.y <= max.y);
                for b in &boxes[..i] {
                    let apart =
                        a.1.x <= b.0.x || b.1.x <= a.0.x || a.1.y <= b.0.y || b.1.y <= a.0.y;
                    assert!(apart, "{columns} columns: {a:?} meets {b:?}");
                }
            }
        }
    }

    #[test]
    fn pin_types_and_inversion_go_with_the_names() {
        let warnings = |pins: Vec<PinSpec>| {
            let spec = SymbolSpec { pins, ..part() };
            build(&spec).unwrap().warnings
        };
        let good = |name: &str, kind| {
            let w = warnings(vec![pin("1", name, kind)]);
            assert!(w.is_empty(), "{name}: {w:?}");
        };
        for name in ["~{CS}", "EN/UVLO", "nm", "IN_N1", "NRST_IN", "VREF", "DVDT"] {
            good(name, PinKind::Input);
        }
        good("AVDD_1", PinKind::PowerInput);
        good("PGND", PinKind::Passive);
        let bad = |name: &str, kind, what: &str| {
            let w = warnings(vec![pin("1", name, kind)]);
            assert!(w.len() == 1 && w[0].message.contains(what), "{name}: {w:?}");
        };
        for name in ["WP#", "/CS", "nRESET", "RST_N"] {
            bad(name, PinKind::Input, "active low");
        }
        bad("GND", PinKind::Input, "power pin");
        bad("DVDD", PinKind::Bidirectional, "power pin");
        bad("NC", PinKind::Passive, "no_connect");
        // A bubble marks it too, and a differential pair has nothing to mark.
        let bubble = PinSpec {
            inverted: true,
            ..pin("1", "WP#", PinKind::Input)
        };
        let made = build(&SymbolSpec {
            pins: vec![bubble],
            ..part()
        })
        .unwrap();
        assert!(made.warnings.is_empty(), "{:?}", made.warnings);
        assert_eq!(made.symbol.pins[0].decoration, PinDecoration::Inverted);
        let pair = ["D_P", "D_N"].map(|n| pin(n, n, PinKind::Bidirectional));
        assert_eq!(warnings(pair.into()), []);
        let missing = r#"{"name":"A","pins":[{"numbers":["1"],"name":"IN"}]}"#;
        assert!(SymbolSpec::from_json(missing).is_err(), "no type");
    }

    #[test]
    fn pins_without_a_name_are_named_by_their_number() {
        let text = r#"{"name":"CONN","reference":"J","pins":[
            {"numbers":["1"],"kind":"passive"},
            {"numbers":["2"],"name":" ","kind":"passive"},
            {"numbers":["3","4"],"kind":"passive"},
            {"numbers":["MP"],"name":"SHIELD","kind":"passive"}],
            "units":[{"left":["1","2","3","SHIELD"]}]}"#;
        let made = build(&SymbolSpec::from_json(text).unwrap()).unwrap();
        assert!(made.warnings.is_empty(), "{:?}", made.warnings);
        let names: Vec<&str> = made.symbol.pins.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["1", "2", "3", "3", "SHIELD"]);
        for name in ["Pin_1", "PIN1", "Pin 1"] {
            let spec = SymbolSpec {
                pins: vec![pin("1", name, PinKind::Passive)],
                ..part()
            };
            let w = build(&spec).unwrap().warnings;
            assert!(
                w.len() == 1 && w[0].message.contains("leave the name out"),
                "{w:?}"
            );
        }
    }

    #[test]
    fn units_and_mistakes() {
        let mut spec = part();
        spec.pins[4].unit = Some(2);
        let s = build(&spec).unwrap();
        assert_eq!(s.symbol.unit_count, 2);
        assert_eq!(s.symbol.other_units[0].pins[0].name, "VDD");
        spec.pins[4].unit = Some(9);
        assert!(build(&spec).is_err(), "units without pins");
        spec.pins[4].unit = None;
        spec.pins[4].numbers = vec!["1".into()];
        assert!(build(&spec).is_err(), "a number twice");
    }
}
