//! The artwork of a symbol: lines and shapes at any place, and wire ends at given places.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::geometry::{BBox, Color, Fill, HAlign, Point, Stroke};
use ecad_model::schematic::{FieldRole, SchGraphic, SchSymbol};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::SymbolSpec;
use crate::Error;
use crate::schema::{object, text};
use crate::shape::{
    MAX_COORD, MAX_SHAPES, MAX_VERTICES, MAX_WIDTH, MIN_SIZE, Primitive, length, point, schemas,
};

/// Most pins of a drawn symbol.
const MAX_PINS: usize = 4096;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// Artwork and pin placements. The pins of [`PinSpec::unit`](super::PinSpec::unit) and the shapes of
/// [`Graphic::unit`] make the units, each about its own origin.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Drawing {
    /// Body graphics, in drawing order.
    pub shapes: Vec<Graphic>,
    /// One placement per pin group, including single pins.
    pub pins: Vec<Placement>,
    /// Display the pin names. Hidden by default for discrete parts.
    #[serde(default)]
    pub show_pin_names: bool,
    /// Display the pin numbers. Hidden by default for discrete parts.
    #[serde(default)]
    pub show_pin_numbers: bool,
}

/// A pin or stack of pins at one wire end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    /// First number in the pin group's list of package pins.
    pub number: String,
    /// Wire connection in millimetres.
    pub at: [f64; 2],
    /// Direction from the wire to the body.
    pub direction: Direction,
    /// Distance to the body in millimetres, zero for a wire directly on the artwork.
    pub length: f64,
}

/// Axis of the pin from its connection toward the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Positive X.
    Right,
    /// Positive Y.
    Up,
    /// Negative X.
    Left,
    /// Negative Y.
    Down,
}

/// One stroke and its optional fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Graphic {
    /// Local geometry in millimetres.
    #[serde(flatten)]
    pub shape: Primitive,
    /// Line width in millimetres, 0.254 by default.
    #[serde(default = "default_width")]
    pub width: f64,
    /// Colour of the line as `#rgb`, `#rrggbb` or `#rrggbbaa`, that of the theme when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    /// Only a rectangle, polygon or circle can be filled.
    #[serde(default, skip_serializing_if = "Paint::is_none")]
    pub fill: Paint,
    /// The unit it belongs to, from 1; the first when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<u32>,
}

fn default_width() -> f64 {
    0.254
}

/// Fill of a closed graphic.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paint {
    /// Leave the interior transparent.
    #[default]
    None,
    /// Fill with the stroke colour.
    Outline,
    /// Fill with the symbol background colour.
    Background,
    /// Fill with this colour, `#rgb`, `#rrggbb` or `#rrggbbaa`.
    #[serde(untagged)]
    Color(String),
}

/// A colour of a spec.
fn color(text: &str) -> Result<Color, Error> {
    text.parse()
        .map_err(|_| invalid(format!("{text:?} is no colour such as #ff8000")))
}

impl Paint {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

impl Graphic {
    fn draw(&self, remaining: &mut usize) -> Result<SchGraphic, Error> {
        let shape = self.shape.shape(remaining)?;
        let fill = match &self.fill {
            Paint::None => Fill::None,
            _ if !self.shape.is_closed() => {
                return Err(invalid("Fill only a polygon, rectangle or circle"));
            }
            Paint::Outline => Fill::Outline,
            Paint::Background => Fill::Background,
            Paint::Color(text) => Fill::Color(color(text)?),
        };
        let width = length("width", self.width, MIN_SIZE, MAX_WIDTH)?;
        Ok(SchGraphic {
            shape,
            fill,
            stroke: Stroke {
                width,
                color: self.stroke.as_deref().map(color).transpose()?,
                ..Stroke::default()
            },
        })
    }
}

/// Draws `shapes` in their units, after what is there. `name` is where they stand, for an error.
pub(crate) fn add_shapes(
    shapes: &[Graphic],
    name: &str,
    drawn: &mut SchSymbol,
) -> Result<(), Error> {
    if shapes.len() > MAX_SHAPES {
        return Err(invalid(format!("{name}: at most {MAX_SHAPES} shapes")));
    }
    let mut remaining = MAX_VERTICES;
    for (i, graphic) in shapes.iter().enumerate() {
        let bad = |why: String| invalid(format!("{name}[{i}]: {why}"));
        let g = graphic.draw(&mut remaining).map_err(|e| match e {
            Error::Invalid(why) => bad(why),
            other => other,
        })?;
        let first = drawn.unit.max(1);
        let unit = graphic.unit.unwrap_or(first);
        if unit == first {
            drawn.graphics.push(g);
            continue;
        }
        let mut others = drawn.other_units.iter_mut();
        let Some(body) = others.find(|u| u.unit == unit) else {
            return Err(bad(format!("the symbol has no unit {unit}")));
        };
        body.graphics.push(g);
    }
    Ok(())
}

impl Drawing {
    /// Refuses a drawing that does not go with the rest of the spec.
    pub(super) fn check(&self, spec: &SymbolSpec) -> Result<(), Error> {
        if !spec.shapes.is_empty() {
            return Err(invalid(
                "With symbol.drawing give all shapes in drawing.shapes",
            ));
        }
        if !spec.units.is_empty()
            || spec
                .pins
                .iter()
                .any(|p| p.side.is_some() || !p.group.is_empty())
        {
            return Err(invalid(
                "With symbol.drawing omit units and pin side and group",
            ));
        }
        if self.pins.len() > MAX_PINS || spec.pins.len() != self.pins.len() {
            return Err(invalid(format!(
                "Give one drawing.pins placement per symbol.pins entry (0 to {MAX_PINS})"
            )));
        }
        if !(1..=MAX_SHAPES).contains(&self.shapes.len()) {
            return Err(invalid(format!("Give 1 to {MAX_SHAPES} drawing shapes")));
        }
        Ok(())
    }

    /// Draws it in place of the automatic layout.
    pub(super) fn apply(&self, spec: &SymbolSpec, drawn: &mut SchSymbol) -> Result<(), Error> {
        drawn.graphics.clear();
        for unit in &mut drawn.other_units {
            unit.graphics.clear();
        }
        add_shapes(&self.shapes, "drawing.shapes", drawn)?;
        let mut bounds = BBox::EMPTY;
        for g in &drawn.graphics {
            let b = g.shape.bbox();
            bounds.include_circle(b.min, g.stroke.width / 2);
            bounds.include_circle(b.max, g.stroke.width / 2);
        }

        // build() may reorder the pins by function and expands each stack into physical pins.
        let mut groups: BTreeMap<_, _> = spec
            .pins
            .iter()
            .map(|p| (p.numbers.first().map_or("", |n| n.trim()), p))
            .collect();
        let mut placed = BTreeMap::new();
        let mut occupied = BTreeSet::new();
        for p in &self.pins {
            let group = groups.remove(p.number.trim()).ok_or_else(|| {
                invalid(format!(
                    "Place each pin once by its first number. Unexpected placement for {:?}",
                    p.number
                ))
            })?;
            let at = point(p.at)?;
            if !occupied.insert((group.unit.unwrap_or(1), at)) {
                return Err(invalid(
                    "Pins sharing a connection point must be stacked in one numbers list",
                ));
            }
            let direction = match p.direction {
                Direction::Right => 0.0,
                Direction::Up => 90.0,
                Direction::Left => 180.0,
                Direction::Down => 270.0,
            };
            let len = length("pin length", p.length, 0.0, MAX_COORD)?;
            for number in &group.numbers {
                placed.insert(number.trim(), (at, direction, len));
            }
        }
        let others = drawn.other_units.iter_mut().flat_map(|u| &mut u.pins);
        for pin in drawn.pins.iter_mut().chain(others) {
            (pin.position, pin.direction, pin.length) = *placed
                .get(pin.number.as_str())
                .ok_or_else(|| invalid(format!("Missing placement for pin {}", pin.number)))?;
            pin.show_name = self.show_pin_names;
            pin.show_number = self.show_pin_numbers;
        }
        for pin in &drawn.pins {
            bounds.include(pin.position);
            bounds.include(pin.body_end());
        }

        // Put both fields beside vertical passives, out of the way of their connecting wires.
        let upright = |direction: f64| matches!(direction.round() as i64, 90 | 270);
        let vertical = !drawn.pins.is_empty() && drawn.pins.iter().all(|p| upright(p.direction));
        let center = bounds.center();
        for field in &mut drawn.fields {
            let above = match field.role {
                FieldRole::Reference => true,
                FieldRole::Value => false,
                _ => continue,
            };
            let gap = field.text.style.height / 2;
            field.text.position = if vertical {
                field.text.style.h_align = HAlign::Left;
                Point::new(
                    bounds.max.x + gap,
                    center.y + if above { gap } else { -gap },
                )
            } else {
                field.text.style.h_align = HAlign::Center;
                Point::new(
                    center.x,
                    if above {
                        bounds.max.y + gap
                    } else {
                        bounds.min.y - gap
                    },
                )
            };
        }
        Ok(())
    }
}

/// JSON Schema of a list of [`super::Graphic`].
pub(crate) fn shapes_schema() -> Value {
    const COLOR: &str = "^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$";
    let items = schemas(|closed| {
        let mut own = vec![
            (
                "stroke",
                json!({"type":"string","pattern":COLOR,"description":"Color of the line as #rgb, #rrggbb or #rrggbbaa. Leave it out for the color of the theme."}),
                false,
            ),
            (
                "width",
                json!({"type":"number","minimum":MIN_SIZE,"maximum":MAX_WIDTH,"description":"Stroke width in mm, default 0.254."}),
                false,
            ),
            (
                "unit",
                json!({"type":"integer","minimum":1,"description":"The unit it belongs to, the first by default."}),
                false,
            ),
        ];
        if closed {
            own.push((
                "fill",
                json!({"anyOf":[{"enum":["none","outline","background"]},{"type":"string","pattern":COLOR}],"description":"Fill with the outline or background color, or with one as #rgb, #rrggbb or #rrggbbaa. Default none."}),
                false,
            ));
        }
        own
    });
    json!({"type":"array","maxItems":MAX_SHAPES,"items":items,
        "description":format!("Lines and shapes at any place, open, closed or filled, in mm, X right, Y up. Use at most {MAX_VERTICES} points across all polylines and polygons.")})
}

/// JSON Schema for the optional `drawing` field of [`super::SymbolSpec`].
pub fn drawing_schema() -> Value {
    let point = json!({"type":"array","items":{"type":"number","minimum":-MAX_COORD,"maximum":MAX_COORD},"minItems":2,"maxItems":2});
    let mut shapes = shapes_schema();
    shapes["minItems"] = json!(1);
    let pin = object(
        &json!({
            "number":text("First number of a symbol.pins entry. Stacked numbers share its placement."),
            "at":point,
            "direction":{"type":"string","enum":["right","up","left","down"],"description":"From the wire connection (at) toward the body."},
            "length":{"type":"number","minimum":0,"maximum":MAX_COORD,"description":"Distance from the wire end to the drawing in mm."}
        }),
        &["number", "at", "direction", "length"],
    );
    json!({
        "type":"object","additionalProperties":false,"required":["shapes","pins"],
        "description":"Draw the symbol in place of the automatic box, with any shape at any place. All points are [x,y] in mm, X right, Y up. Omit units and per-pin group and side. For several units give each pin and shape its unit.",
        "properties":{
            "shapes":shapes,
            "pins":{"type":"array","minItems":0,"maxItems":MAX_PINS,"items":pin,"description":"Place each symbol.pins entry exactly once. Use [] for a mechanical symbol without pins. Prefer wire ends on the 2.54 mm grid."},
            "showPinNames":{"type":"boolean","description":"Show pin names. Default false."},
            "showPinNumbers":{"type":"boolean","description":"Show pin numbers. Default false."}
        }
    })
}
