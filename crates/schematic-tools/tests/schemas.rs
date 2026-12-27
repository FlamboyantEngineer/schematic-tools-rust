//! The JSON schemas, the names of pin types and the description in the spec of a symbol.

use std::collections::BTreeSet;

use ecad_model::schematic::SchSymbol;
use schematic_tools::edit::{self, NewPin, PinEdit, SymbolEdit};
use schematic_tools::shape::Primitive;
use schematic_tools::simulation::{self, Simulation};
use schematic_tools::symbol::{
    self, Direction, Drawing, Edge, Graphic, Layout, Paint, PinKind, PinSpec, Placement, SymbolSpec,
};
use serde_json::{Value, json};

/// A value of each type in a schema, with every property set.
fn filled(schema: &Value) -> Value {
    if let Some(all) = schema["enum"].as_array() {
        return all[0].clone();
    }
    if let Some(first) = schema["anyOf"].get(0) {
        return filled(first);
    }
    if let Some(value) = schema.get("const") {
        return value.clone();
    }
    match schema["type"].as_str() {
        Some("string") => json!("1"),
        Some("boolean") => json!(true),
        Some("integer") => json!(1),
        Some("number") => json!(2.54),
        Some("array") => {
            // Points have a fixed length, lists of pins and shapes only a limit.
            let count = schema["maxItems"].as_u64().filter(|n| *n < 10).unwrap_or(1);
            (0..count).map(|_| filled(&schema["items"])).collect()
        }
        Some("object") => match schema["properties"].as_object() {
            Some(properties) => {
                let fields = properties
                    .iter()
                    .map(|(name, of)| (name.clone(), filled(of)));
                Value::Object(fields.collect())
            }
            None => json!({"A": "1"}),
        },
        _ => panic!("no example for {schema}"),
    }
}

fn one() -> String {
    "1".to_owned()
}

fn simulation() -> Simulation {
    Simulation {
        model: one(),
        element: "R".to_owned(),
        file: one(),
        text: one(),
        pins: [("A".to_owned(), one())].into(),
        params: [("A".to_owned(), one())].into(),
    }
}

/// The first kind of shape in the schema, a line.
fn line() -> Graphic {
    Graphic {
        shape: Primitive::Line {
            start: [2.54; 2],
            end: [2.54; 2],
        },
        width: 2.54,
        stroke: Some(one()),
        fill: Paint::None,
        unit: Some(1),
    }
}

// The values below name every field and take none from a default, so that a new field does not compile until it
// is here, and then fails until the schema has it.

#[test]
fn the_schema_of_a_symbol_has_every_field() {
    let spec = SymbolSpec {
        name: one(),
        reference: one(),
        value: one(),
        description: one(),
        datasheet: one(),
        footprint: one(),
        keywords: vec![one()],
        fields: [("A".to_owned(), one())].into(),
        pins: vec![PinSpec {
            numbers: vec![one()],
            name: one(),
            kind: PinKind::Input,
            group: one(),
            side: Some(Edge::Left),
            unit: Some(1),
            inverted: true,
            clock: true,
            pads: vec![one()],
            hidden: true,
            hidden_net: Some(one()),
        }],
        units: vec![Layout {
            left: vec![one()],
            right: vec![one()],
            top: vec![one()],
            bottom: vec![one()],
        }],
        drawing: Some(Drawing {
            shapes: vec![line()],
            pins: vec![Placement {
                number: one(),
                at: [2.54; 2],
                direction: Direction::Right,
                length: 2.54,
            }],
            show_pin_names: true,
            show_pin_numbers: true,
        }),
        shapes: vec![line()],
        simulation: Some(simulation()),
    };
    let value = filled(&symbol::schema());
    assert_eq!(serde_json::to_value(&spec).unwrap(), value);
    assert_eq!(serde_json::from_value::<SymbolSpec>(value).unwrap(), spec);
    assert_eq!(
        serde_json::to_value(simulation()).unwrap(),
        filled(&simulation::schema())
    );
}

#[test]
fn the_schema_of_a_symbol_takes_a_part_without_pins() {
    let schema = symbol::schema();
    assert_eq!(schema["required"], json!(["name", "pins"]));
    let pins = &schema["properties"]["pins"];
    assert_eq!(pins["minItems"], Value::Null);
    let about = pins["description"].as_str().unwrap();
    assert!(about.contains("mechanical part"), "{about}");
}

#[test]
fn the_schema_of_an_edit_has_every_field() {
    let edit = SymbolEdit {
        name: Some(one()),
        reference: Some(one()),
        value: Some(one()),
        footprint: Some(one()),
        description: Some(one()),
        datasheet: Some(one()),
        fields: [("A".to_owned(), Some(one()))].into(),
        pins: vec![PinEdit {
            number: one(),
            new_number: Some(one()),
            name: Some(one()),
            kind: Some(PinKind::Input),
            inverted: Some(true),
            clock: Some(true),
            side: Some(Edge::Left),
            at: Some([2.54; 2]),
            pads: Some(vec![one()]),
            hidden: Some(true),
            hidden_net: Some(one()),
        }],
        add_pins: vec![NewPin {
            number: one(),
            name: one(),
            kind: PinKind::Input,
            side: Some(Edge::Left),
            at: Some([2.54; 2]),
            unit: Some(1),
            inverted: true,
            clock: true,
            pads: vec![one()],
            hidden: true,
            hidden_net: Some(one()),
        }],
        remove_pins: vec![one()],
        simulation: Some(simulation()),
        add_shapes: vec![line()],
        remove_shapes: vec![1],
    };
    let value = filled(&edit::schema());
    assert_eq!(serde_json::to_value(&edit).unwrap(), value);
    assert_eq!(serde_json::from_value::<SymbolEdit>(value).unwrap(), edit);
}

#[test]
fn a_pin_type_has_one_name_for_people_and_one_for_files() {
    let labels: BTreeSet<&str> = PinKind::ALL.iter().map(|kind| kind.label()).collect();
    assert_eq!(labels.len(), PinKind::ALL.len());
    assert_eq!(PinKind::TriState.label(), "Tri-state");
    let schema = symbol::schema();
    let names = &schema["properties"]["pins"]["items"]["properties"]["kind"]["enum"];
    assert_eq!(
        *names,
        json!([
            "input",
            "output",
            "bidirectional",
            "tri_state",
            "open_drain",
            "open_emitter",
            "power_input",
            "power_output",
            "passive",
            "no_connect"
        ])
    );
}

#[test]
fn a_description_is_found_under_every_name_and_empty_ones_do_not_count() {
    let with = |fields: &[(&str, &str)]| SchSymbol {
        properties: fields
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        ..SchSymbol::default()
    };
    for (fields, expected) in [
        (
            &[("description", ""), ("ki_description", "Op amp")][..],
            "Op amp",
        ),
        (&[("Description", "~"), ("description", "Op amp")], "Op amp"),
        (&[("DESCRIPTION", "Op amp")], "Op amp"),
        (&[("Value", "Op amp")], ""),
    ] {
        let symbol = with(fields);
        assert_eq!(edit::describe(&symbol).description, expected, "{fields:?}");
    }
}
