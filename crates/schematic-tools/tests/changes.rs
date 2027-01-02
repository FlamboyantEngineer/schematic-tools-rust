//! What is different after an edit, the errors of an edit, and the simulation model that follows it.

use ecad_model::schematic::{SchSymbol, UnitBody};
use schematic_tools::edit::{Change, PinChange, SymbolEdit, apply, changes};
use schematic_tools::simulation::Simulation;
use schematic_tools::symbol::{SymbolSpec, build};
use schematic_tools::{Error, codes};
use serde_json::{Value, json};

fn diode() -> SchSymbol {
    let spec: SymbolSpec = serde_json::from_value(json!({
        "name": "D1", "reference": "D",
        "pins": [{"numbers": ["1"], "name": "K", "kind": "passive"},
                 {"numbers": ["2"], "name": "A", "kind": "passive"}],
        "simulation": {"model": "DX", "text": ".model DX D(IS=1f)"},
    }))
    .unwrap();
    build(&spec).unwrap().symbol
}

fn edit(value: Value) -> SymbolEdit {
    serde_json::from_value(value).unwrap()
}

fn swap_pins() -> SymbolEdit {
    edit(json!({"pins": [
        {"number": "1", "new_number": "2"},
        {"number": "2", "new_number": "1"}
    ]}))
}

/// The diode as a reader of a KiCad library gives it, with these `Sim.Pins`.
fn from_library(pins: &str) -> SchSymbol {
    let mut s = diode();
    s.simulation = None;
    s.properties.insert("Sim.Pins".to_owned(), pins.to_owned());
    s
}

#[test]
fn a_simulation_model_follows_the_numbers_of_its_pins() {
    let swap = swap_pins();
    let (after, warnings) = apply(&diode(), &swap).unwrap();
    let nodes = after.simulation.unwrap().nodes;
    let nodes: Vec<_> = nodes
        .iter()
        .map(|n| (&n.name[..], n.pin.as_deref()))
        .collect();
    assert_eq!(nodes, [("A", Some("1")), ("K", Some("2"))]);
    assert_eq!(warnings, []);

    let (after, warnings) = apply(&from_library("2=A 1=K"), &swap).unwrap();
    assert_eq!(after.properties["Sim.Pins"], "1=A 2=K");
    assert_eq!(warnings, []);
    let spaced = from_library(r#"2 = A keep 1= K 7="X""#);
    let (mapped, _) = apply(&spaced, &swap).unwrap();
    assert_eq!(mapped.properties["Sim.Pins"], r#"1=A keep 2=K 7="X""#);
    let (after, _) = apply(&from_library(r#""2"="the \" node" 1=K 7=X"#), &swap).unwrap();
    assert_eq!(after.properties["Sim.Pins"], r#"1="the \" node" 2=K 7=X"#);
}

#[test]
fn quotes_and_equals_signs_survive_pin_renames_and_removals() {
    let mut symbol = from_library(r#"2="the \" node" 1=K"#);
    symbol.properties.insert("Sim.Device".into(), "D".into());
    let rename = |from: &str, to: &str| edit(json!({"pins": [{"number": from, "new_number": to}]}));
    let number = "A\"=2\\";
    let (renamed, _) = apply(&symbol, &rename("2", number)).unwrap();
    let model = kicad_tools::library::simulation(&renamed).unwrap();
    assert_eq!(model.nodes[0].pin.as_deref(), Some(number));
    assert_eq!(model.nodes[0].name, "the \" node");
    assert_eq!(model.nodes[1].pin.as_deref(), Some("1"));
    let (restored, _) = apply(&renamed, &rename(number, "2")).unwrap();
    assert_eq!(restored, symbol);
    let (removed, warnings) = apply(&renamed, &edit(json!({"remove_pins": [number]}))).unwrap();
    assert_eq!(removed.properties["Sim.Pins"], "1=K");
    assert_eq!(warnings[0].items, [number]);
}

#[test]
fn a_kicad_library_keeps_the_model_of_renumbered_pins() {
    use kicad_tools::library::{put_symbol, read_symbol, simulation, update_symbol};
    let library = put_symbol(None, &diode(), false).unwrap().text;
    let before = read_symbol(&library, "D1").unwrap().item;
    let swap = swap_pins();
    let (after, _) = apply(&before, &swap).unwrap();
    let library = update_symbol(&library, "D1", &after).unwrap().text;
    let model = simulation(&read_symbol(&library, "D1").unwrap().item).unwrap();
    let nodes = model.nodes.iter().map(|n| (&n.name[..], n.pin.as_deref()));
    assert_eq!(
        nodes.collect::<Vec<_>>(),
        [("A", Some("1")), ("K", Some("2"))]
    );
}

#[test]
fn the_node_of_a_removed_pin_is_open_and_said() {
    let remove = edit(json!({"remove_pins": ["1"]}));
    let (after, warnings) = apply(&from_library("2=A 1=K"), &remove).unwrap();
    assert_eq!(after.properties["Sim.Pins"], "2=A");
    let [note] = &warnings[..] else {
        panic!("{warnings:?}")
    };
    assert_eq!(
        (&note.code[..], &note.items[..]),
        (codes::NODE_LEFT_OPEN, &["1".to_owned()][..])
    );
}

#[test]
fn a_pin_map_that_the_edit_sets_stays_as_given() {
    let both = edit(json!({"pins": [{"number": "1", "new_number": "3"}],
                           "fields": {"Sim.Pins": "1=K 2=A"}}));
    let (after, _) = apply(&from_library("2=A 1=K"), &both).unwrap();
    assert_eq!(after.properties["Sim.Pins"], "1=K 2=A");
}

#[test]
fn changes_are_data_with_a_line_for_people() {
    let before = diode();
    let it = edit(json!({
        "description": "A diode", "fields": {"Sim.Enable": "1"},
        "pins": [{"number": "1", "new_number": "3", "name": "C", "kind": "input", "clock": true,
                  "pads": ["3", "4"]}],
        "add_pins": [{"number": "9", "name": "X", "kind": "passive"}],
    }));
    let (after, _) = apply(&before, &it).unwrap();
    let found = changes(&before, &after);
    let pin = Change::Pin {
        number: "1".to_owned(),
        name: "K".to_owned(),
        what: vec![
            PinChange::Number("3".to_owned()),
            PinChange::Name("C".to_owned()),
            PinChange::Kind(schematic_tools::symbol::PinKind::Input),
            PinChange::Mark {
                inverted: false,
                clock: true,
            },
            PinChange::Pads(vec!["3".to_owned(), "4".to_owned()]),
        ],
    };
    assert!(found.contains(&pin), "{found:?}");
    assert_eq!(
        pin.to_string(),
        "Pin 1 (K): number 3, name C, input, clock, pads 3, 4"
    );
    let own = |c: &Change| matches!(c, Change::Text { field, .. } if !field.starts_with("Sim."));
    let texts: Vec<String> = found
        .iter()
        .filter(|c| own(c))
        .map(ToString::to_string)
        .collect();
    assert_eq!(texts, ["Description: A diode"]);
    let lines: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(lines.contains(&"Pin 9 (X) added".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"Simulation model changed".to_owned()),
        "{lines:?}"
    );
    let saved = serde_json::to_value(&found).unwrap();
    assert_eq!(serde_json::from_value::<Vec<Change>>(saved).unwrap(), found);
    assert_eq!(changes(&before, &before), []);
}

#[test]
fn shared_pins_are_compared_once_per_unit() {
    let mut before = diode();
    let shared = before.pins[0].clone();
    before.unit_count = 2;
    before.other_units.push(UnitBody {
        unit: 2,
        pins: vec![shared.clone()],
        ..UnitBody::default()
    });
    let mut after = before.clone();
    after.other_units[0].pins.clear();
    assert_eq!(
        changes(&before, &after),
        [Change::PinRemoved {
            number: shared.number.clone(),
            name: shared.name.clone()
        }]
    );
    after.other_units[0].pins.push(shared);
    after.other_units[0].pins[0].hidden = true;
    assert!(matches!(&changes(&before, &after)[..],
        [Change::Pin {what, ..}] if *what == [PinChange::Hidden(true)]));
}

#[test]
fn a_caller_can_tell_the_errors_apart() {
    let before = diode();
    assert_eq!(
        apply(&before, &edit(json!({"reference": "D"}))).unwrap_err(),
        Error::NoChange
    );
    let missing = apply(&before, &edit(json!({"remove_pins": ["7"]}))).unwrap_err();
    assert_eq!(
        missing.to_string(),
        "invalid: the symbol has no pin 7; its pins are 1, 2"
    );
    assert!(matches!(missing, Error::UnknownPin { number, .. } if number == "7"));

    let spec: SymbolSpec = serde_json::from_value(json!({
        "name": "D1", "pins": [{"numbers": ["1"], "name": "IN", "kind": "input"}],
    }))
    .unwrap();
    let resolve = |model: &str, text: &str| {
        let simulation = Simulation {
            model: model.to_owned(),
            text: text.to_owned(),
            ..Simulation::default()
        };
        simulation.resolve(&spec).unwrap_err()
    };
    let text = ".subckt AMP IN temp\nR1 IN temp 1\n.ends\n";
    assert_eq!(
        resolve("AMP", text),
        Error::UnmappedNodes(vec!["temp".to_owned()])
    );
    let unknown = Error::UnknownModel {
        name: "OTHER".to_owned(),
        known: vec!["AMP".to_owned()],
    };
    assert_eq!(resolve("OTHER", text), unknown);
    assert_eq!(
        resolve("AMP", ".prot\n.subckt AMP A\n"),
        Error::Encrypted { line: 1 }
    );
}

#[test]
fn a_new_pin_beside_a_body_off_the_grid_still_meets_a_wire() {
    const WIRES: i64 = 1_270_000;
    let mut symbol = diode();
    let on_grid =
        |p: &ecad_model::schematic::Pin| p.position.x % WIRES == 0 && p.position.y % WIRES == 0;
    assert!(symbol.pins.iter().all(on_grid));
    for graphic in &mut symbol.graphics {
        if let ecad_model::geometry::Shape::Rect { min, max, .. } = &mut graphic.shape {
            (min.y, max.y) = (min.y.min(max.y) - 635_000, min.y.max(max.y) + 300_000);
        }
    }
    for side in ["top", "bottom"] {
        let pad =
            json!({"add_pins": [{"number": "3", "name": "EP", "kind": "passive", "side": side}]});
        let (after, _) = apply(&symbol, &edit(pad)).unwrap();
        let pin = after.pins.iter().find(|p| p.number == "3").unwrap();
        assert!(on_grid(pin), "{side}: {:?}", pin.position);
        // It still ends on the body.
        let edges = after.graphics.iter().filter_map(|g| match &g.shape {
            ecad_model::geometry::Shape::Rect { min, max, .. } => Some([min.y, max.y]),
            _ => None,
        });
        let inner = pin.position.y
            + if side == "top" {
                -pin.length
            } else {
                pin.length
            };
        assert!(edges.flatten().any(|y| y == inner), "{side}: {inner}");
        // A body that grows takes the others along by whole steps.
        let more = json!({"add_pins": (4..12).map(|i| json!({"number": i.to_string(), "kind": "passive", "side": "left"})).collect::<Vec<_>>()});
        let (grown, _) = apply(&after, &edit(more)).unwrap();
        assert!(grown.pins.iter().all(on_grid), "{side}: {:?}", grown.pins);
    }
}
