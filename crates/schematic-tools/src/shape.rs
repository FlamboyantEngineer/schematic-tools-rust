//! Lines and shapes at any place, that a spec or an edit draws in millimetres, X right and Y up.
//!
//! Symbols draw them ([`crate::symbol::Graphic`]); other drawings, such as those of footprints, can too,
//! with [`Primitive::shape`] and [`schemas`].

use ecad_model::geometry::{
    BBox, Contour, Coord, PathSegment, Point, Polygon, Shape, mm, signed_area, to_mm,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Error;

/// How many shapes one drawing has at most.
pub const MAX_SHAPES: usize = 1024;
/// How many points one shape has at most.
pub const MAX_POINTS: usize = 4096;
/// How many points all shapes of a drawing have together at most.
pub const MAX_VERTICES: usize = 16_384;
/// How far out a point is at most, mm.
pub const MAX_COORD: f64 = 500.0;
/// The widest line, mm.
pub const MAX_WIDTH: f64 = 5.0;
/// The least width of a line and radius of a circle, mm.
pub const MIN_SIZE: f64 = 0.001;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// A path or shape in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Primitive {
    /// A straight segment.
    Line {
        /// First endpoint.
        start: [f64; 2],
        /// Second endpoint.
        end: [f64; 2],
    },
    /// A series of connected segments, such as a zigzag resistor.
    Polyline {
        /// Vertices in order.
        points: Vec<[f64; 2]>,
    },
    /// A closed outline, such as a diode triangle or an arrowhead.
    Polygon {
        /// Vertices in order. The last point connects back to the first.
        points: Vec<[f64; 2]>,
    },
    /// An axis-aligned rectangle.
    Rect {
        /// One corner.
        start: [f64; 2],
        /// Opposite corner.
        end: [f64; 2],
        /// Radius of its corners, up to half the shorter side; 0 for square ones.
        #[serde(default, alias = "corner_radius", skip_serializing_if = "is_zero")]
        corner_radius: f64,
    },
    /// A full circle.
    Circle {
        /// Centre of the circle.
        center: [f64; 2],
        /// Radius in millimetres.
        radius: f64,
    },
    /// Part of a circle.
    Arc {
        /// Centre of the circle.
        center: [f64; 2],
        /// Radius in millimetres.
        radius: f64,
        /// Degrees counterclockwise from positive X.
        #[serde(alias = "start_angle")]
        start_angle: f64,
        /// Signed degrees, positive counterclockwise.
        sweep: f64,
    },
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference; the lint fires on 64-bit targets only"
)]
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

impl Primitive {
    /// Whether it encloses an area, which can be filled.
    pub fn is_closed(&self) -> bool {
        match self {
            Self::Polygon { .. } | Self::Rect { .. } | Self::Circle { .. } => true,
            Self::Line { .. } | Self::Polyline { .. } | Self::Arc { .. } => false,
        }
    }

    /// The shape for the viewers and the library writers. `remaining` is how many more points the
    /// drawing may have, of [`MAX_VERTICES`] at the start.
    ///
    /// # Errors
    /// When a number is out of its range, or the shape has no length or area.
    pub fn shape(&self, remaining: &mut usize) -> Result<Shape, Error> {
        Ok(match self {
            Self::Line { start, end } => {
                let (start, end) = (point(*start)?, point(*end)?);
                if start == end {
                    return Err(invalid("A line needs two different endpoints"));
                }
                Shape::Line { start, end }
            }
            Self::Rect {
                start,
                end,
                corner_radius,
            } => {
                let mut bounds = BBox::EMPTY;
                bounds.include(point(*start)?);
                bounds.include(point(*end)?);
                let short = bounds.width().min(bounds.height());
                if short == 0 {
                    return Err(invalid("A rectangle needs opposite corners"));
                }
                Shape::Rect {
                    min: bounds.min,
                    max: bounds.max,
                    corner_radius: length("cornerRadius", *corner_radius, 0.0, to_mm(short) / 2.0)?,
                }
            }
            Self::Polyline { points } | Self::Polygon { points } => {
                let polygon = self.is_closed();
                count_points(polygon, points.len(), remaining)?;
                let points = points
                    .iter()
                    .copied()
                    .map(point)
                    .collect::<Result<Vec<_>, Error>>()?;
                if points.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(invalid("Consecutive points must differ"));
                }
                if polygon {
                    if signed_area(&points) == 0.0 {
                        return Err(invalid("A polygon needs a nonzero area"));
                    }
                    Shape::Polygon(Polygon::simple(Contour::from_points(&points)))
                } else {
                    Shape::Polyline { points }
                }
            }
            Self::Circle { center, radius } => Shape::Circle {
                center: point(*center)?,
                radius: length("radius", *radius, MIN_SIZE, MAX_COORD)?,
            },
            Self::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                angles(*start_angle, *sweep)?;
                Shape::Arc {
                    center: point(*center)?,
                    radius: length("radius", *radius, MIN_SIZE, MAX_COORD)?,
                    start_angle: *start_angle,
                    sweep: *sweep,
                }
            }
        })
    }

    /// The drawing that gives `shape`, as a library reader has it. `None` for one that this cannot
    /// say: an ellipse, a curve, a polygon with holes or arcs.
    pub fn from_shape(shape: &Shape) -> Option<Self> {
        let at = |p: Point| [to_mm(p.x), to_mm(p.y)];
        let all = |points: &[Point]| points.iter().copied().map(at).collect::<Vec<_>>();
        let ring = |points: &[Point]| Self::Polygon {
            points: all(points),
        };
        Some(match shape {
            Shape::Line { start, end } => Self::Line {
                start: at(*start),
                end: at(*end),
            },
            Shape::Polyline { points } => match points.split_last() {
                Some((last, rest)) if rest.len() > 2 && rest.first() == Some(last) => ring(rest),
                _ => Self::Polyline {
                    points: all(points),
                },
            },
            Shape::Polygon(p) if p.holes.is_empty() => {
                let mut points = vec![p.outline.start];
                for s in &p.outline.segments {
                    let PathSegment::Line { to } = s else {
                        return None;
                    };
                    points.push(*to);
                }
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                ring(&points)
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => Self::Rect {
                start: at(*min),
                end: at(*max),
                corner_radius: to_mm(*corner_radius),
            },
            Shape::Circle { center, radius } => Self::Circle {
                center: at(*center),
                radius: to_mm(*radius),
            },
            Shape::Arc {
                center,
                radius,
                sweep,
                ..
            } if sweep.abs() >= 360.0 => Self::Circle {
                center: at(*center),
                radius: to_mm(*radius),
            },
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => Self::Arc {
                center: at(*center),
                radius: to_mm(*radius),
                start_angle: *start_angle,
                sweep: *sweep,
            },
            Shape::Polygon(_) | Shape::Ellipse { .. } | Shape::Bezier { .. } => return None,
        })
    }
}

/// A length in the units of the model. The range is checked before the conversion, so that NaN,
/// infinity or saturation cannot move a connection.
///
/// # Errors
/// When `n` is not from `min` to `max` mm. The text names it by `label`.
pub fn length(label: &str, n: f64, min: f64, max: f64) -> Result<Coord, Error> {
    if !(min..=max).contains(&n) {
        return Err(invalid(format!(
            "{label} must be between {min} and {max} mm"
        )));
    }
    Ok(mm(n))
}

pub(crate) fn point([x, y]: [f64; 2]) -> Result<Point, Error> {
    Ok(Point::new(
        length("X", x, -MAX_COORD, MAX_COORD)?,
        length("Y", y, -MAX_COORD, MAX_COORD)?,
    ))
}

fn angles(start: f64, sweep: f64) -> Result<(), Error> {
    if !((-360.0..=360.0).contains(&start) && 0.0 < sweep.abs() && sweep.abs() < 360.0) {
        return Err(invalid(
            "Use startAngle from -360 to 360 and a nonzero sweep under one turn",
        ));
    }
    Ok(())
}

fn count_points(polygon: bool, count: usize, remaining: &mut usize) -> Result<(), Error> {
    let min = if polygon { 3 } else { 2 };
    if !(min..=MAX_POINTS).contains(&count) || count > *remaining {
        return Err(invalid(format!(
            "Give {min} to {MAX_POINTS} points per shape, up to {MAX_VERTICES} in total"
        )));
    }
    *remaining -= count;
    Ok(())
}

/// JSON Schemas of the shapes, each with the properties `more` gives for its kind and whether it is
/// closed.
pub fn schemas(more: impl Fn(bool) -> Vec<(&'static str, Value, bool)>) -> Value {
    let coord = json!({"type":"number","minimum":-MAX_COORD,"maximum":MAX_COORD});
    let point = json!({"type":"array","items":coord,"minItems":2,"maxItems":2});
    let points =
        |min: usize| json!({"type":"array","items":point,"minItems":min,"maxItems":MAX_POINTS});
    let radius = json!({"type":"number","minimum":MIN_SIZE,"maximum":MAX_COORD});
    let shape = |kind: &str, mut props: Value, required: &[&str]| {
        props["kind"] = json!({"const":kind});
        let mut required: Vec<&str> = ["kind"].iter().chain(required).copied().collect();
        for (name, of, needed) in more(matches!(kind, "polygon" | "rect" | "circle")) {
            props[name] = of;
            if needed {
                required.push(name);
            }
        }
        json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
    };
    json!({"anyOf":[
        shape("line", json!({"start":point,"end":point}), &["start","end"]),
        shape("polyline", json!({"points":points(2)}), &["points"]),
        shape("polygon", json!({"points":points(3)}), &["points"]),
        shape("rect", json!({"start":point,"end":point,
            "cornerRadius":{"type":"number","minimum":0,"maximum":MAX_COORD,"description":"Rounds the corners, up to half the shorter side. Default 0."}
        }), &["start","end"]),
        shape("circle", json!({"center":point,"radius":radius}), &["center","radius"]),
        shape("arc", json!({"center":point,"radius":radius,
            "startAngle":{"type":"number","minimum":-360,"maximum":360,"description":"Degrees counterclockwise from the positive X axis."},
            "sweep":{"type":"number","exclusiveMinimum":-360,"exclusiveMaximum":360,"description":"Nonzero angle in degrees, positive counterclockwise."}
        }), &["center","radius","startAngle","sweep"])
    ]})
}
