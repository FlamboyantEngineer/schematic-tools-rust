//! The drawings of a symbol of a library, listed and taken out.

use ecad_model::geometry::{Fill, to_mm};
use ecad_model::schematic::{SchGraphic, SchSymbol};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::shape::Primitive;

/// A shape of a symbol of a library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapeDescription {
    /// Its place in the order of drawing, through all units.
    pub index: usize,
    /// The unit it belongs to.
    pub unit: u32,
    /// Geometry in millimetres. Absent for an ellipse, a curve and a polygon with arcs or holes.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Primitive>,
    /// The corners of the box around it, when `shape` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[[f64; 2]; 2]>,
    /// Line width in millimetres; 0 for none and for the thinnest one.
    pub width: f64,
    /// The colour of the line as `#rrggbb` or `#rrggbbaa`, when it has one of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    /// `none`, `outline`, `background` or a colour as `#rrggbb` or `#rrggbbaa`.
    pub fill: String,
}

/// Every unit's number and drawings, in the order of [`ShapeDescription::index`].
pub(super) fn drawings(s: &SchSymbol) -> impl Iterator<Item = (u32, &SchGraphic)> {
    let own = s.graphics.iter().map(|g| (s.unit.max(1), g));
    let others = (s.other_units.iter()).flat_map(|u| u.graphics.iter().map(|g| (u.unit, g)));
    own.chain(others)
}

/// The shapes of a symbol that a library reader gave, as
/// [`SymbolEdit::remove_shapes`](super::SymbolEdit::remove_shapes) names them.
pub fn describe_shapes(s: &SchSymbol) -> Vec<ShapeDescription> {
    let one = |(index, (unit, g)): (usize, (u32, &SchGraphic))| {
        let shape = Primitive::from_shape(&g.shape);
        let b = g.shape.bbox();
        let bounds = [b.min, b.max].map(|p| [to_mm(p.x), to_mm(p.y)]);
        ShapeDescription {
            index,
            unit,
            bounds: shape.is_none().then_some(bounds),
            shape,
            width: to_mm(g.stroke.width.max(0)),
            stroke: g.stroke.color.map(|c| c.hex_alpha()),
            fill: match g.fill {
                Fill::None => "none".to_owned(),
                Fill::Outline => "outline".to_owned(),
                Fill::Background => "background".to_owned(),
                Fill::Color(c) => c.hex_alpha(),
            },
        }
    };
    drawings(s).enumerate().map(one).collect()
}

/// Takes out the shapes of these indices.
///
/// # Errors
/// When there is no such shape.
pub(super) fn remove(s: &mut SchSymbol, indices: &[usize]) -> Result<(), Error> {
    let count = drawings(s).count();
    if let Some(i) = indices.iter().find(|i| **i >= count) {
        return Err(Error::Invalid(format!(
            "remove_shapes: the symbol has no shape {i}; it has {count}, counted from 0"
        )));
    }
    let mut index = 0;
    let mut stays = |_: &SchGraphic| {
        index += 1;
        !indices.contains(&(index - 1))
    };
    s.graphics.retain(&mut stays);
    for unit in &mut s.other_units {
        unit.graphics.retain(&mut stays);
    }
    Ok(())
}
