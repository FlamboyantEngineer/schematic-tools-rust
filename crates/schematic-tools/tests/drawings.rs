//! Artwork of symbols, free pin placement, and edits to the shapes of a symbol.

use ecad_model::geometry::{Fill, Point, Shape, mm};
use ecad_model::schematic::{FieldRole, PinElectrical};
use schematic_tools::Error;
use schematic_tools::edit::{self, SymbolEdit, apply, describe_shapes};
use schematic_tools::symbol::{Symbol, SymbolSpec, build, drawing_schema, schema};
use serde_json::{Value, json};

fn capacitor() -> Value {
    json!({
        "name": "Capacitor", "reference": "C", "value": "100n",
        "pins": [{"numbers":["1"],"kind":"passive"},{"numbers":["2"],"kind":"passive"}],
        "drawing": {
            "shapes": [
                {"kind":"line","start":[-1.27,0.5],"end":[1.27,0.5]},
                {"kind":"line","start":[-1.27,-0.5],"end":[1.27,-0.5]}
            ],
            "pins": [
                {"number":"2","at":[0,-2.54],"direction":"up","length":2.04},
                {"number":"1","at":[0,2.54],"direction":"down","length":2.04}
            ]
        }
    })
}

fn spec(value: Value) -> SymbolSpec {
    serde_json::from_value(value).unwrap()
}

fn draw(value: Value) -> Result<Symbol, Error> {
    build(&spec(value))
}

/// Automatic and drawn mechanical symbols have no wire ends.
#[test]
fn mechanical_symbols_keep_empty_pin_lists_across_serialization() {
    let mut input = json!({"name":"Spacer","reference":"H","pins":[]});
    let automatic = draw(input.clone()).unwrap().symbol;
    assert_eq!(automatic.pins.len(), 0);
    assert_ne!(automatic.graphics.len(), 0);
    input["drawing"] = json!({
        "pins": [],
        "shapes":[{"kind":"circle","center":[0,0],"radius":2.54}]
    });
    let drawing = spec(input.clone());
    let saved = serde_json::to_value(&drawing).unwrap();
    assert_eq!(saved["pins"], json!([]));
    assert_eq!(saved["drawing"]["pins"], json!([]));
    let drawn = draw(saved).unwrap().symbol;
    assert_eq!(drawn.pins.len(), 0);
    assert!(matches!(drawn.graphics.as_slice(), [g] if matches!(g.shape, Shape::Circle { .. })));
    let reference = drawn
        .fields
        .iter()
        .find(|f| f.role == FieldRole::Reference)
        .unwrap();
    assert_eq!(reference.text.position.x, 0);
    assert!(reference.text.position.y > mm(2.54));
    assert_eq!(drawing_schema()["properties"]["pins"]["minItems"], 0);
    input["drawing"]["shapes"] = json!([]);
    assert!(draw(input).is_err());
}

#[test]
fn vertical_pins_meet_the_plates_and_leave_space_for_both_fields() {
    let c = spec(capacitor());
    assert_eq!(spec(serde_json::to_value(&c).unwrap()), c);
    let symbol = build(&c).unwrap().symbol;
    assert_eq!(symbol.graphics.len(), 2);
    assert_eq!(symbol.graphics[0].stroke.width, mm(0.254));
    assert_eq!(
        symbol.graphics[0].shape,
        Shape::Line {
            start: Point::from_mm(-1.27, 0.5),
            end: Point::from_mm(1.27, 0.5),
        }
    );
    for (number, wire, plate) in [("1", 2.54, 0.5), ("2", -2.54, -0.5)] {
        let pin = symbol.pins.iter().find(|p| p.number == number).unwrap();
        assert_eq!(pin.position, Point::from_mm(0.0, wire));
        assert_eq!(pin.body_end(), Point::from_mm(0.0, plate));
        assert_eq!(pin.electrical, PinElectrical::Passive);
        assert!(!pin.hidden && !pin.show_name && !pin.show_number);
    }
    for role in [FieldRole::Reference, FieldRole::Value] {
        let field = symbol.fields.iter().find(|f| f.role == role).unwrap();
        assert!(field.text.visible && field.text.position.x > mm(1.27));
    }
}

#[test]
fn free_placement_preserves_stacks_and_the_order_of_graphics() {
    let diode = spec(json!({
        "name":"CustomDiode", "reference":"D",
        "pins":[{"numbers":["1","3"],"name":"A","kind":"passive"},
                {"numbers":["2"],"name":"K","kind":"passive"}],
        "drawing":{
            "showPinNames":true, "showPinNumbers":true,
            "pins":[{"number":"1","at":[-3.81,0],"direction":"right","length":2.54},
                    {"number":"2","at":[3.81,0],"direction":"left","length":2.54}],
            "shapes":[
                {"kind":"rect","start":[3,-3],"end":[-3,3],"fill":"background"},
                {"kind":"circle","center":[0,0],"radius":2},
                {"kind":"polygon","points":[[-1.27,1.27],[-1.27,-1.27],[1.27,0]],"fill":"outline"},
                {"kind":"polyline","points":[[1.27,1.27],[1.27,-1.27]],"width":0.127},
                {"kind":"arc","center":[0,0],"radius":2.3,"startAngle":90,"sweep":-90}
            ]
        }
    }));
    let s = build(&diode).unwrap().symbol;
    assert_eq!(s.graphics.len(), 5);
    assert_eq!(s.graphics[0].fill, Fill::Background);
    assert_eq!(
        s.graphics[0].shape,
        Shape::Rect {
            min: Point::from_mm(-3.0, -3.0),
            max: Point::from_mm(3.0, 3.0),
            corner_radius: 0
        }
    );
    assert_eq!(
        s.graphics[1].shape,
        Shape::Circle {
            center: Point::ZERO,
            radius: mm(2.0)
        }
    );
    assert!(matches!(s.graphics[2].shape, Shape::Polygon(_)));
    assert_eq!(s.graphics[2].fill, Fill::Outline);
    assert!(matches!(s.graphics[3].shape, Shape::Polyline { .. }));
    assert_eq!(s.graphics[3].stroke.width, mm(0.127));
    assert_eq!(
        s.graphics[4].shape,
        Shape::Arc {
            center: Point::ZERO,
            radius: mm(2.3),
            start_angle: 90.0,
            sweep: -90.0
        }
    );
    assert_eq!(s.pins.len(), 3);
    let pin = |n: &str| s.pins.iter().find(|p| p.number == n).unwrap();
    assert!(pin("1").show_name && pin("1").show_number);
    assert!(pin("3").hidden);
    assert_eq!(pin("3").position, pin("1").position);
    assert_eq!(pin("1").body_end(), Point::from_mm(-1.27, 0.0));
    assert_eq!(pin("2").body_end(), Point::from_mm(1.27, 0.0));
}

/// A resistor with a zigzag, read by this crate alone from JSON.
#[test]
fn a_drawn_symbol_needs_no_other_crate() {
    let text = include_str!("../../../examples/symbols/resistor.json");
    let made = build(&SymbolSpec::from_json(text).unwrap()).unwrap();
    assert!(made.warnings.is_empty(), "{:?}", made.warnings);
    let Shape::Polyline { points } = &made.symbol.graphics[0].shape else {
        panic!("a zigzag: {:?}", made.symbol.graphics);
    };
    assert_eq!(points.len(), 8);
    assert_eq!(made.symbol.pins[0].body_end(), points[0]);
}

#[test]
fn placement_requires_one_wire_end_per_group_and_no_automatic_layout() {
    for (path, value) in [
        ("/drawing/pins/0/number", json!("1")),
        ("/drawing/pins/0/number", json!("9")),
        ("/drawing/pins/0/at", json!([0, 2.54])),
        ("/drawing/pins/0/at", json!([-501, 0])),
        ("/drawing/pins/0/length", json!(-1)),
        ("/drawing/pins", json!([])),
        ("/pins/1/numbers", json!(["1"])),
        ("/drawing/shapes", json!([])),
    ] {
        let mut bad = capacitor();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(matches!(draw(bad), Err(Error::Invalid(_))), "{path}");
    }
    for (key, value) in [("side", json!("top")), ("group", json!("supply"))] {
        let mut bad = capacitor();
        bad["pins"][0][key] = value;
        assert!(matches!(draw(bad), Err(Error::Invalid(_))), "{key}");
    }
    let mut bad = capacitor();
    bad["units"] = json!([{"left":["1"],"right":["2"]}]);
    assert!(matches!(draw(bad), Err(Error::Invalid(_))));
    let mut c = spec(capacitor());
    let pin = &mut c.drawing.as_mut().unwrap().pins[0];
    pin.length = f64::NAN;
    assert!(matches!(build(&c), Err(Error::Invalid(_))));
}

#[test]
fn unit_zero_cannot_place_two_wire_ends_in_unit_one() {
    let mut bad = capacitor();
    bad["pins"][0]["unit"] = json!(1);
    bad["pins"][1]["unit"] = json!(0);
    bad["drawing"]["pins"][0]["at"] = json!([0, 2.54]);
    let error = draw(bad).unwrap_err().to_string();
    assert!(error.contains("unit 0"), "{error}");
}

#[test]
fn impossible_shapes_fail_before_drawing() {
    for shape in [
        json!({"kind":"line","start":[0,0],"end":[0,0]}),
        json!({"kind":"line","start":[0,0],"end":[1,0],"width":0}),
        json!({"kind":"line","start":[0,0],"end":[1,0],"fill":"outline"}),
        json!({"kind":"rect","start":[1,0],"end":[1,2]}),
        json!({"kind":"rect","start":[0,0],"end":[1,2],"cornerRadius":0.6}),
        json!({"kind":"circle","center":[0,0],"radius":1,"unit":2}),
        json!({"kind":"polyline","points":[[0,0]]}),
        json!({"kind":"polyline","points":[[0,0],[0,0],[1,1]]}),
        json!({"kind":"polygon","points":[[0,0],[1,1],[2,2]]}),
        json!({"kind":"circle","center":[0,0],"radius":0}),
        json!({"kind":"arc","center":[0,0],"radius":1,"startAngle":0,"sweep":0}),
        json!({"kind":"arc","center":[0,0],"radius":1,"startAngle":0,"sweep":-360}),
    ] {
        let mut bad = capacitor();
        bad["drawing"]["shapes"][0] = shape;
        let error = draw(bad).unwrap_err();
        assert!(matches!(error, Error::Invalid(_)));
        assert!(error.to_string().contains("shapes[0]"), "{error}");
    }
}

#[test]
fn the_vertex_budget_is_shared_by_all_shapes() {
    let mut c = capacitor();
    let points: Vec<_> = (0..4096).map(|i| [i % 2, 0]).collect();
    let shape = json!({"kind":"polyline","points":points});
    c["drawing"]["shapes"] = Value::Array(vec![shape; 4]);
    assert!(draw(c.clone()).is_ok());
    c["drawing"]["shapes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"polyline","points":[[0,0],[0,1]]}));
    assert!(matches!(draw(c), Err(Error::Invalid(_))));
}

#[test]
fn unknown_fields_are_rejected_even_on_flattened_objects() {
    for path in ["", "/drawing", "/drawing/shapes/0", "/drawing/pins/0"] {
        let mut bad = capacitor();
        bad.pointer_mut(path).unwrap()["typo"] = json!(true);
        assert!(serde_json::from_value::<SymbolSpec>(bad).is_err(), "{path}");
    }
}

#[test]
fn the_schema_of_a_symbol_has_its_drawing() {
    let schema = schema();
    assert_eq!(schema["properties"]["drawing"], drawing_schema());
    assert_eq!(schema["required"], json!(["name", "pins"]));
    let known = schema["properties"].as_object().unwrap();
    for key in capacitor().as_object().unwrap().keys() {
        assert!(known.contains_key(key), "{key}");
    }
}

#[test]
fn the_schema_lists_each_shape_and_all_placement_fields() {
    let schema = drawing_schema();
    let drawing = &schema["properties"];
    let shapes = drawing["shapes"]["items"]["anyOf"].as_array().unwrap();
    for kind in ["line", "polyline", "polygon", "rect", "arc", "circle"] {
        assert!(
            shapes
                .iter()
                .any(|s| s["properties"]["kind"]["const"] == kind),
            "{kind}"
        );
    }
    let required = drawing["pins"]["items"]["required"].as_array().unwrap();
    for key in ["number", "at", "direction", "length"] {
        assert!(required.contains(&json!(key)), "{key}");
    }
}

/// Every unit has pins and shapes of its own, about its own origin.
#[test]
fn a_drawing_can_have_several_units() {
    let mut gate = capacitor();
    gate["pins"][1]["unit"] = json!(2);
    gate["drawing"]["pins"][0]["at"] = json!([0, 2.54]);
    gate["drawing"]["shapes"] = json!([
        {"kind":"polygon","points":[[-1,-1],[1,-1],[0,1]],"fill":"outline"},
        {"kind":"rect","start":[10,10],"end":[14,12],"cornerRadius":0.5,"fill":"background","unit":2}
    ]);
    let s = draw(gate).unwrap().symbol;
    let other = &s.other_units[0];
    assert_eq!((s.graphics.len(), other.graphics.len()), (1, 1));
    assert_eq!((s.pins.len(), other.pins.len()), (1, 1));
    assert_eq!(other.pins[0].position, Point::from_mm(0.0, 2.54));
    assert_eq!(
        other.graphics[0].shape,
        Shape::Rect {
            min: Point::from_mm(10.0, 10.0),
            max: Point::from_mm(14.0, 12.0),
            corner_radius: mm(0.5)
        }
    );
}

#[test]
fn shapes_go_over_the_automatic_box() {
    let mut value = capacitor();
    let drawing = value.as_object_mut().unwrap().remove("drawing").unwrap();
    let plain = draw(value.clone()).unwrap().symbol;
    value["shapes"] = json!([{"kind":"circle","center":[20,-20],"radius":2,"fill":"outline"}]);
    let s = draw(value.clone()).unwrap().symbol;
    assert_eq!(s.graphics[..plain.graphics.len()], plain.graphics[..]);
    let own = s.graphics.last().unwrap();
    assert_eq!(own.fill, Fill::Outline);
    assert_eq!(own.shape.bbox().min, Point::from_mm(18.0, -22.0));
    assert_eq!(s.pins, plain.pins);
    value["drawing"] = drawing;
    assert!(draw(value).is_err());
}

#[test]
fn an_edit_draws_and_erases_shapes() {
    let edit = |v: Value| serde_json::from_value::<SymbolEdit>(v).unwrap();
    let mut value = capacitor();
    value.as_object_mut().unwrap().remove("drawing");
    let before = draw(value).unwrap().symbol;
    let there = describe_shapes(&before);
    assert_eq!(there.len(), before.graphics.len());
    let (after, _) = apply(
        &before,
        &edit(json!({
            "value":"1u",
            "remove_shapes":[there[0].index],
            "add_shapes":[
                {"kind":"rect","start":[-20,-20],"end":[-10,-15],"cornerRadius":1,"fill":"background"},
                {"kind":"polyline","points":[[5,5],[6,7],[8,8]],"width":0.1}
            ]
        })),
    )
    .unwrap();
    assert_eq!(after.graphics.len(), before.graphics.len() + 1);
    assert_eq!((after.value.as_str(), &after.pins), ("1u", &before.pins));
    let last = serde_json::to_value(describe_shapes(&after).last().unwrap()).unwrap();
    assert_eq!(
        last,
        json!({"index":after.graphics.len() - 1,"unit":1,"kind":"polyline",
            "points":[[5.0,5.0],[6.0,7.0],[8.0,8.0]],"width":0.1,"fill":"none"})
    );
    for (bad, why) in [
        (json!({"remove_shapes":[99]}), "no shape 99"),
        (json!({}), "changes nothing"),
        (
            json!({"add_shapes":[{"kind":"circle","center":[0,0],"radius":1,"unit":3}]}),
            "add_shapes[0]",
        ),
    ] {
        let error = apply(&before, &edit(bad)).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
    assert!(serde_json::from_value::<SymbolEdit>(json!({"typo":1})).is_err());
    let known = edit::schema()["properties"].as_object().unwrap().clone();
    for key in ["add_shapes", "remove_shapes", "pins", "value"] {
        assert!(known.contains_key(key), "{key}");
    }
}

#[test]
fn a_replacement_drawing_can_take_the_place_of_the_last_pins() {
    let before = draw(capacitor()).unwrap().symbol;
    let edit = json!({
        "remove_pins": ["1", "2"],
        "remove_shapes": [0, 1],
        "add_shapes": [{"kind":"circle","center":[0,0],"radius":2}]
    });
    let (after, _) = apply(&before, &serde_json::from_value(edit).unwrap()).unwrap();
    assert_eq!(after.pins, []);
    assert_eq!(after.graphics.len(), 1);
    assert_eq!(
        after.graphics[0].shape,
        Shape::Circle {
            center: Point::ZERO,
            radius: mm(2.0)
        }
    );
}

#[test]
fn colours_of_lines_and_areas_survive_a_description() {
    let mut before = build(&spec(capacitor())).unwrap().symbol;
    let closed = json!([
        {"kind":"rect","start":[-2,-1],"end":[2,1],"fill":"#ff0000","stroke":"#00ff7f"},
        {"kind":"line","start":[0,0],"end":[1,0],"stroke":"#112233"},
        {"kind":"circle","center":[0,0],"radius":1,"fill":"background"},
        {"kind":"circle","center":[1,0],"radius":1,"fill":"#ff800080","stroke":"#0000ff40"},
    ]);
    let add = json!({ "add_shapes": closed });
    (before, _) = apply(&before, &serde_json::from_value(add).unwrap()).unwrap();
    let rect = &before.graphics[2];
    assert_eq!(rect.fill, Fill::Color("#ff0000".parse().unwrap()));
    assert_eq!(rect.stroke.color, Some("#00ff7f".parse().unwrap()));
    let shapes = describe_shapes(&before);
    assert_eq!(shapes[2].fill, "#ff0000");
    assert_eq!(shapes[2].stroke.as_deref(), Some("#00ff7f"));
    assert_eq!(shapes[5].fill, "#ff800080");
    assert_eq!(shapes[5].stroke.as_deref(), Some("#0000ff40"));
    assert_eq!(shapes.len(), before.graphics.len());
    for (at, shape) in shapes.iter().enumerate() {
        let mut shape = serde_json::to_value(shape).unwrap();
        shape.as_object_mut().unwrap().remove("index");
        let edit = json!({"remove_shapes":[at],"add_shapes":[shape]});
        let mut expected = before.graphics.clone();
        let moved = expected.remove(at);
        expected.push(moved);
        let edit: SymbolEdit = serde_json::from_value(edit).unwrap();
        let after = apply(&before, &edit);
        if at + 1 == before.graphics.len() {
            // The last one ends up where it was.
            assert_eq!(after.unwrap_err(), Error::NoChange);
        } else {
            assert_eq!(after.unwrap().0.graphics, expected, "shape {at}");
        }
    }
    for bad in ["red", "#12", "ff0000"] {
        let edit = json!({"add_shapes":[{"kind":"rect","start":[0,0],"end":[1,1],"fill":bad}]});
        let error = apply(&before, &serde_json::from_value(edit).unwrap()).unwrap_err();
        assert!(error.to_string().contains("no colour"), "{error}");
    }
}
