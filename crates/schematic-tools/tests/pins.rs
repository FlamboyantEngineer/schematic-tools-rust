//! Pins: which one a name means, their pads, what is hidden, the checks and the measures.

use ecad_model::board::{Board, Pad, PadKind};
use ecad_model::geometry::{Coord, Shape, mm};
use ecad_model::schematic::{CustomProperties, Pin, PinElectrical, SchSymbol};
use schematic_tools::edit::{self, SymbolEdit};
use schematic_tools::pads::{PadMap, pad_map, pad_map_for_numbers};
use schematic_tools::symbol::{PinKind, PinSpec, Style, SymbolSpec, build, build_with, check};
use schematic_tools::{Error, codes};
use serde_json::{Value, json};

fn spec(value: Value) -> SymbolSpec {
    serde_json::from_value(value).unwrap()
}

/// A flip-flop with the layout `units` and the simulation pins `pins`.
fn flip_flop(units: &Value, pins: &Value) -> SymbolSpec {
    let mut out = json!({
        "name": "DFF",
        "pins": [
            {"numbers": ["1"], "name": "D", "kind": "input"},
            {"numbers": ["2"], "name": "Q", "kind": "output"},
            {"numbers": ["3"], "name": "~{Q}", "kind": "output"},
        ],
        "units": units,
    });
    if !pins.is_null() {
        let text = ".subckt FF D Q1 Q2\nR1 D Q1 1\nR2 D Q2 1\n.ends\n";
        out["simulation"] = json!({"model": "FF", "text": text, "pins": pins});
    }
    spec(out)
}

fn pin<'a>(s: &'a SchSymbol, number: &str) -> &'a Pin {
    s.pins.iter().find(|p| p.number == number).unwrap()
}

#[test]
fn a_signal_and_its_complement_are_two_pins() {
    let one_side = json!([{"left": ["D"], "right": ["Q", "~{Q}"]}]);
    let s = build(&flip_flop(&one_side, &Value::Null)).unwrap().symbol;
    let (q, complement) = (pin(&s, "2").position, pin(&s, "3").position);
    assert_eq!(q.x, complement.x);
    assert!(q.y > complement.y);
    let two_sides = json!([{"left": ["D", "~{Q}"], "right": ["Q"]}]);
    let s = build(&flip_flop(&two_sides, &Value::Null)).unwrap().symbol;
    assert!(pin(&s, "3").position.x < 0 && pin(&s, "2").position.x > 0);

    let map = json!({"Q1": "Q", "Q2": "~{Q}"});
    let s = build(&flip_flop(&json!([]), &map)).unwrap().symbol;
    let nodes = s.simulation.unwrap().nodes;
    let pins: Vec<_> = nodes.iter().map(|n| n.pin.as_deref().unwrap()).collect();
    assert_eq!(pins, ["1", "2", "3"]);
}

#[test]
fn simulation_and_layout_agree_on_numbers_copied_with_spaces() {
    let layout = json!([{"left": ["1"], "right": ["2", "3"]}]);
    let mut part = flip_flop(&layout, &json!({"Q1": " 2 ", "Q2": "~{Q}"}));
    let expected = build(&part).unwrap();
    for pin in &mut part.pins {
        let number = &mut pin.numbers[0];
        *number = format!(" {number}\t");
    }
    let drawn = build(&part).unwrap();
    assert_eq!(drawn.symbol, expected.symbol);
    assert_eq!(drawn.warnings, expected.warnings);
    let (model, warnings) = part.simulation.as_ref().unwrap().resolve(&part).unwrap();
    assert_eq!(Some(model), drawn.symbol.simulation);
    assert_eq!(warnings, []);
}

#[test]
fn a_name_without_its_bar_still_finds_the_only_pin() {
    let s = spec(json!({
        "name": "REG",
        "pins": [{"numbers": ["1"], "name": "~{EN}", "kind": "input"},
                 {"numbers": ["2"], "name": "OUT", "kind": "output"}],
        "units": [{"left": ["OUT"], "right": ["EN"]}],
        "simulation": {
            "model": "R1", "text": ".subckt R1 A OUT\nR1 A OUT 1\n.ends\n", "pins": {"A": "en"}
        },
    }));
    let s = build(&s).unwrap().symbol;
    assert!(pin(&s, "1").position.x > 0);
    assert_eq!(s.simulation.unwrap().nodes[0].pin.as_deref(), Some("1"));
}

#[test]
fn a_large_part_is_laid_out_by_name_as_by_number() {
    let count = 4000;
    let pins: Vec<PinSpec> = (0..count)
        .map(|n| PinSpec {
            numbers: vec![format!("B{n}")],
            name: format!("IO_{n}"),
            kind: PinKind::Bidirectional,
            ..PinSpec::default()
        })
        .collect();
    let laid_out = |entry: &str| {
        let sides: [Vec<String>; 2] = [0, 1].map(|side| {
            let mine = (0..count).filter(|n| n % 2 == side);
            mine.map(|n| format!("{entry}{n}")).collect()
        });
        let [left, right] = sides;
        let mut of = spec(json!({"name": "FPGA", "pins": [],
            "units": [{"left": left, "right": right}]}));
        of.pins.clone_from(&pins);
        build(&of).unwrap()
    };
    let by_name = laid_out("IO_");
    assert_eq!(by_name.symbol.pins.len(), count);
    assert_eq!(by_name.symbol, laid_out("B").symbol);
    assert_eq!(by_name.warnings, []);
}

/// A gate with a pin on two pads and a hidden supply pin.
fn gate() -> SymbolSpec {
    spec(json!({
        "name": "GATE",
        "pins": [
            {"numbers": ["1"], "name": "A", "kind": "input", "pads": ["1", "3"]},
            {"numbers": ["2"], "name": "Y", "kind": "output"},
            {"numbers": ["7"], "name": "GND", "kind": "passive", "hidden": true,
             "hidden_net": "GND"},
        ],
    }))
}

fn board(pads: &[(&str, PadKind)]) -> Board {
    let pads = pads.iter().map(|(number, kind)| Pad {
        number: (*number).to_owned(),
        kind: *kind,
        ..Pad::default()
    });
    Board {
        pads: pads.collect(),
        ..Board::default()
    }
}

#[test]
fn automatic_groups_keep_the_order_of_first_use_with_unconnected_pins_last() {
    let mut spec = gate();
    spec.pins = [
        ("Z", true),
        ("A", false),
        ("Z", false),
        ("A", true),
        ("Z", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (group, nc))| PinSpec {
        numbers: vec![i.to_string()],
        group: group.to_owned(),
        kind: if nc {
            PinKind::NoConnect
        } else {
            PinKind::Input
        },
        ..PinSpec::default()
    })
    .collect();
    let symbol = build(&spec).unwrap().symbol;
    let order: Vec<_> = symbol.pins.iter().map(|p| p.number.as_str()).collect();
    assert_eq!(order, ["2", "4", "1", "0", "3"]);
    let gap = |a, b| pin(&symbol, a).position.y - pin(&symbol, b).position.y;
    assert_eq!(gap("2", "4"), mm(2.54));
    assert_eq!(gap("4", "1"), mm(5.08));
}

#[test]
fn a_pin_keeps_its_pads_and_what_is_hidden() {
    let s = build(&gate()).unwrap().symbol;
    assert_eq!(pin(&s, "1").pad_numbers, ["1", "3"]);
    assert!(pin(&s, "7").hidden && !pin(&s, "1").hidden);
    assert_eq!(pin(&s, "7").hidden_net.as_deref(), Some("GND"));
    let again = edit::describe(&s);
    assert_eq!(build(&again).unwrap().symbol.pins, s.pins);
    let fits = board(&["1", "2", "3", "7"].map(|n| (n, PadKind::Smd)));
    assert!(pad_map(&s, &fits).fits());

    let edit: SymbolEdit = serde_json::from_value(json!({
        "pins": [{"number": "1", "pads": []}, {"number": "2", "pads": ["2", "4"]},
                 {"number": "7", "hidden": false, "hidden_net": ""}],
        "add_pins": [{"number": "8", "name": "VCC", "kind": "passive", "pads": ["8", "9"],
                      "hidden": true, "hidden_net": "VCC"}],
    }))
    .unwrap();
    let (after, _) = edit::apply(&s, &edit).unwrap();
    assert_eq!(pin(&after, "1").pad_numbers, Vec::<String>::new());
    assert_eq!(pin(&after, "2").pad_numbers, ["2", "4"]);
    let shown = pin(&after, "7");
    assert!(!shown.hidden && shown.hidden_net.is_none());
    let new = pin(&after, "8");
    assert!(new.hidden && new.hidden_net.as_deref() == Some("VCC"));
    assert_eq!(new.pad_numbers, ["8", "9"]);
}

#[test]
fn hiding_or_adding_a_power_input_avoids_an_implicit_global_net() {
    let mut part = gate();
    part.pins[0].kind = PinKind::PowerInput;
    let mut before = build(&part).unwrap().symbol;
    let imported = before.pins.iter_mut().find(|p| p.number == "7").unwrap();
    imported.electrical = PinElectrical::PowerIn;
    let edit: SymbolEdit = serde_json::from_value(json!({
        "pins": [{"number": "1", "hidden": true}, {"number": "7", "pads": ["7", "9"]}],
        "add_pins": [
            {"number": "8", "name": "VCC", "kind": "power_input", "hidden": true,
             "hidden_net": "VCC_LOCAL"},
            {"number": "10", "name": "VDD", "kind": "power_input"}
        ]
    }))
    .unwrap();
    let (after, warnings) = edit::apply(&before, &edit).unwrap();
    for n in ["1", "8"] {
        assert!(pin(&after, n).hidden);
        assert_eq!(pin(&after, n).electrical, PinElectrical::Passive);
    }
    assert_eq!(pin(&after, "8").hidden_net.as_deref(), Some("VCC_LOCAL"));
    assert_eq!(pin(&after, "7").electrical, PinElectrical::PowerIn);
    assert_eq!(pin(&after, "10").electrical, PinElectrical::PowerIn);
    let warned: Vec<_> = warnings
        .iter()
        .filter(|w| w.code == codes::HIDDEN_POWER)
        .flat_map(|w| &w.items)
        .map(String::as_str)
        .collect();
    assert_eq!(warned, ["1", "8"]);
}

#[test]
fn a_power_symbol_keeps_its_net_when_its_input_is_hidden() {
    let before = SchSymbol {
        power: true,
        value: "VCC".into(),
        pins: vec![Pin {
            number: "1".into(),
            name: "VCC".into(),
            electrical: PinElectrical::PowerIn,
            ..Pin::default()
        }],
        ..SchSymbol::default()
    };
    let edit: SymbolEdit = serde_json::from_value(json!({
        "pins": [{"number": "1", "hidden": true}],
        "add_pins": [{"number": "2", "kind": "power_input", "hidden": true, "at": [0, 2.54]}]
    }))
    .unwrap();
    let (after, warnings) = edit::apply(&before, &edit).unwrap();
    for n in ["1", "2"] {
        assert!(pin(&after, n).hidden);
        assert_eq!(pin(&after, n).electrical, PinElectrical::PowerIn);
    }
    assert!(!warnings.iter().any(|w| w.code == codes::HIDDEN_POWER));
}

#[test]
fn a_new_pin_inherits_its_neighbours_style_only() {
    let mut before = build(&gate()).unwrap().symbol;
    let input = before.pins.iter_mut().find(|p| p.number == "1").unwrap();
    input.description = "Enable on rising edge".into();
    input.name_size = mm(1.5);
    input.custom = Some(Box::new(CustomProperties {
        library: [("Function".to_owned(), "Enable".to_owned())].into(),
        ..CustomProperties::default()
    }));
    let edit: SymbolEdit = serde_json::from_value(json!({
        "add_pins": [{"number": "8", "name": "RESET", "kind": "input"}]
    }))
    .unwrap();
    let (after, _) = edit::apply(&before, &edit).unwrap();
    assert_eq!(pin(&after, "8").name_size, mm(1.5));
    assert_eq!(pin(&after, "8").description, "");
    assert_eq!(pin(&after, "8").custom, None);
    assert_eq!(pin(&after, "1").custom, pin(&before, "1").custom);
    assert_eq!(pin(&after, "1").description, "Enable on rising edge");
}

#[test]
fn several_numbers_and_pads_of_one_pin_do_not_mix() {
    let mut s = gate();
    s.pins[0].numbers.push("4".to_owned());
    let error = build(&s).unwrap_err().to_string();
    assert!(error.contains("several numbers"), "{error}");
}

#[test]
fn a_symbol_of_two_units_is_compared_with_a_footprint() {
    let two = spec(json!({
        "name": "DUAL",
        "pins": [
            {"numbers": ["1"], "name": "A", "kind": "input"},
            {"numbers": ["8"], "name": "V", "kind": "power_input", "pads": ["8", "17"]},
            {"numbers": ["2", "9"], "name": "B", "kind": "input", "unit": 2},
        ],
    }));
    let mut s = build(&two).unwrap().symbol;
    assert_eq!(s.other_units.len(), 1);
    // A library can repeat a supply pin on every unit.
    let mut repeated = pin(&s, "8").clone();
    " 8 ".clone_into(&mut repeated.number);
    s.other_units[0].pins.push(repeated);
    let smd = PadKind::Smd;
    let whole = [("1", smd), ("2", smd), ("8", smd), ("9", smd), ("17", smd)];
    let mut hole = whole.to_vec();
    hole.extend([("H1", PadKind::NonPlated), ("", smd)]);
    assert_eq!(pad_map(&s, &board(&hole)), PadMap::default());

    let map = pad_map(
        &s,
        &board(&[("1", smd), ("2", smd), ("8", smd), ("MP", smd)]),
    );
    assert_eq!(map.pins_without_pad, ["17", "9"]);
    assert_eq!(map.pads_without_pin, ["MP"]);
    assert_eq!(
        map,
        pad_map_for_numbers(&s, [" 1", "2", "8", "MP ", "8", " ", ""])
    );
    let notes = map.diagnostics();
    let found: Vec<_> = notes.iter().map(|n| (&n.code[..], &n.items[..])).collect();
    assert_eq!(
        found[0],
        (codes::PIN_WITHOUT_PAD, &map.pins_without_pad[..])
    );
    assert_eq!(
        found[1],
        (codes::PAD_WITHOUT_PIN, &map.pads_without_pin[..])
    );
    assert_eq!(
        map.to_string(),
        "the footprint has no pad for pin 17, 9\nthe symbol has no pin for pad MP"
    );
}

#[test]
fn a_pad_of_two_pins_is_named() {
    let mut s = gate();
    s.pins[1].pads = vec!["2".to_owned(), "3".to_owned()];
    let s = build(&s).unwrap().symbol;
    let numbers = ["1", "2", "3", "7"];
    let map = pad_map(&s, &board(&numbers.map(|n| (n, PadKind::Smd))));
    assert_eq!(map, pad_map_for_numbers(&s, numbers));
    assert_eq!(map.shared, ["3"]);
    assert!(!map.fits());
}

#[test]
fn the_checks_name_their_pins_and_need_no_drawing() {
    let s = spec(json!({
        "name": "PART",
        "pins": [
            {"numbers": ["1"], "name": "VDD", "kind": "input"},
            {"numbers": ["2"], "name": "NC", "kind": "passive"},
            {"numbers": ["3"], "name": "PIN3", "kind": "input"},
            {"numbers": ["4", "5"], "name": "nRESET", "kind": "input"},
        ],
        "units": [{"left": ["VDD", "NC", "PIN3"]}],
    }));
    let notes = check(&s);
    let found: Vec<(&str, Vec<&str>)> = notes
        .iter()
        .map(|n| (&n.code[..], n.items.iter().map(String::as_str).collect()))
        .collect();
    let expected = [
        (codes::SUPPLY_TYPE, vec!["1"]),
        (codes::NO_CONNECT_TYPE, vec!["2"]),
        (codes::NAME_REPEATS_NUMBER, vec!["3"]),
        (codes::ACTIVE_LOW_UNMARKED, vec!["4", "5"]),
    ];
    assert_eq!(found, expected);
    let built = build(&s).unwrap().warnings;
    assert_eq!(built[..4], notes);
    assert_eq!(built[4].code, codes::NOT_IN_LAYOUT);
    // A symbol of a library is checked from its description.
    let library = build(&s).unwrap().symbol;
    assert_eq!(check(&edit::describe(&library))[0], notes[0]);
}

#[test]
fn a_signal_about_the_ground_is_no_ground() {
    let warned = |name: &str, kind: &str| {
        let s = json!({"name": "P", "pins": [{"numbers": ["1"], "name": name, "kind": kind}]});
        check(&spec(s)).iter().any(|n| n.code == codes::SUPPLY_TYPE)
    };
    for name in ["THERMAL_ALERT", "GND_SENSE", "VSS_OK", "PAD_DET"] {
        assert!(!warned(name, "output"), "{name}");
    }
    for name in [
        "GND_REF",
        "AGND1",
        "PGND",
        "VSSA",
        "THERMAL_PAD",
        "EP",
        "V-",
        "VEE",
    ] {
        assert!(warned(name, "input"), "{name}");
    }
}

#[test]
fn a_style_sets_the_measures_of_the_box() {
    let style = Style {
        pitch: mm(1.27),
        pin_length: Some(mm(7.62)),
        text: mm(1.0),
    };
    let names = json!({
        "name": "P",
        "pins": [
            {"numbers": ["1"], "name": "A_LONG_NAME", "kind": "input"},
            {"numbers": ["2"], "name": "B", "kind": "input"},
            {"numbers": ["3"], "name": "ANOTHER_NAME", "kind": "output"},
        ],
    });
    let s = build_with(&spec(names), &style).unwrap().symbol;
    let (a, b) = (pin(&s, "1"), pin(&s, "2"));
    assert_eq!(a.position.y - b.position.y, mm(1.27));
    assert_eq!((a.length, a.name_size), (mm(7.62), mm(1.0)));
    let Shape::Rect { min, max, .. } = &s.graphics[0].shape else {
        panic!("a rectangle");
    };
    // Both names of a row have room, at two thirds of the height for a character.
    let width = 23 * mm(1.0) * 2 / 3;
    assert!(max.x - min.x > width, "{}", max.x - min.x);
    assert!(b.position.y > min.y && a.position.y < max.y);

    let flat = Style {
        pitch: 0,
        ..Style::default()
    };
    assert!(matches!(build_with(&gate(), &flat), Err(Error::Invalid(_))));
    assert_eq!(
        build_with(&gate(), &Style::default()).unwrap().symbol,
        build(&gate()).unwrap().symbol
    );
}

#[test]
fn a_new_pin_goes_on_as_the_drawing_does() {
    let step = |pitch: Coord| {
        let style = Style {
            pitch,
            ..Style::default()
        };
        let s = json!({
            "name": "P",
            "pins": [{"numbers": ["1"], "name": "A", "kind": "input"},
                     {"numbers": ["2"], "name": "B", "kind": "input"}],
        });
        let s = build_with(&spec(s), &style).unwrap().symbol;
        let edit = r#"{"add_pins": [{"number": "3", "name": "C", "kind": "input"}]}"#;
        let edit: SymbolEdit = serde_json::from_str(edit).unwrap();
        let (after, _) = edit::apply(&s, &edit).unwrap();
        pin(&after, "2").position.y - pin(&after, "3").position.y
    };
    assert_eq!(step(mm(5.08)), mm(5.08));
    assert_eq!(step(mm(1.27)), mm(1.27));
}
