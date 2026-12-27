//! Edits and drawings at the edges of what libraries hold.

use ecad_model::geometry::{Coord, Shape};
use ecad_model::schematic::{Pin, PinElectrical, PinStack, SchSymbol};
use schematic_tools::edit::{NewPin, PinEdit, SymbolEdit, apply, describe};
use schematic_tools::simulation::Simulation;
use schematic_tools::symbol::{Edge, Layout, PinKind, SymbolSpec, build};

fn spec(text: &str) -> SymbolSpec {
    SymbolSpec::from_toml(text).unwrap()
}

fn made(text: &str) -> SchSymbol {
    build(&spec(text)).unwrap().symbol
}

fn pin<'a>(s: &'a SchSymbol, number: &str) -> &'a Pin {
    s.pins.iter().find(|p| p.number == number).unwrap()
}

fn change(number: &str) -> PinEdit {
    PinEdit {
        number: number.into(),
        ..PinEdit::default()
    }
}

fn pins(edits: Vec<PinEdit>) -> SymbolEdit {
    SymbolEdit {
        pins: edits,
        ..SymbolEdit::default()
    }
}

fn add(numbers: &[&str]) -> SymbolEdit {
    let new = numbers.iter().map(|n| NewPin {
        number: (*n).into(),
        side: Some(Edge::Left),
        ..NewPin::default()
    });
    SymbolEdit {
        add_pins: new.collect(),
        ..SymbolEdit::default()
    }
}

/// The lowest and the highest y of the body.
fn body(s: &SchSymbol) -> (Coord, Coord) {
    let Shape::Rect { min, max, .. } = s.graphics[0].shape else {
        panic!("a rectangle");
    };
    (min.y.min(max.y), min.y.max(max.y))
}

const CONNECTOR: &str = r#"
name = "CONN"
reference = "J"
pins = [{ numbers = ["1"], kind = "passive", side = "left" }, { numbers = ["2"], kind = "passive" }]
"#;

const SUPPLY: &str = r#"
name = "X"
pins = [{ numbers = ["4", "9", "10"], name = "GND", kind = "power_input" },
        { numbers = ["1", "2"], name = "OUT", kind = "output" }]
"#;

const DIODE: &str = r#"
name = "X"
pins = [{ numbers = ["1"], name = "A", kind = "passive" },
        { numbers = ["2"], name = "K", kind = "passive" }]
"#;

#[test]
fn only_the_shown_pin_of_a_supply_is_a_power_pin() {
    let s = made(SUPPLY);
    assert_eq!(pin(&s, "4").electrical, PinElectrical::PowerIn);
    for n in ["9", "10"] {
        assert!(pin(&s, n).hidden);
        assert_eq!(pin(&s, n).electrical, PinElectrical::Passive, "{n}");
    }
    // An edit does not make one of it either.
    let e = pins(vec![PinEdit {
        kind: Some(PinKind::PowerInput),
        name: Some("PGND".into()),
        ..change("9")
    }]);
    let (after, warnings) = apply(&s, &e).unwrap();
    assert_eq!(pin(&after, "9").electrical, PinElectrical::Passive);
    assert!(warnings[0].message.contains("net PGND"), "{warnings:?}");
}

#[test]
fn a_stack_is_described_by_its_shown_pin() {
    let mut s = made(SUPPLY);
    s.pins.reverse();
    let spec = describe(&s);
    for (first, count, kind) in [("4", 3, PinKind::PowerInput), ("1", 2, PinKind::Output)] {
        let p = spec.pins.iter().find(|p| p.numbers[0] == first);
        let p = p.unwrap_or_else(|| panic!("{:?}", spec.pins));
        assert_eq!((p.numbers.len(), p.kind), (count, kind));
    }
}

#[test]
fn a_moved_pin_names_the_hidden_ones_it_leaves() {
    let up = |n: &str| PinEdit {
        at: Some([0.0, 12.7]),
        side: Some(Edge::Top),
        ..change(n)
    };
    let hidden = |e: Vec<PinEdit>| {
        let (_, warnings) = apply(&made(SUPPLY), &pins(e)).unwrap();
        warnings
            .into_iter()
            .find(|w| w.message.contains("hidden pin"))
    };
    assert!(hidden(vec![up("4")]).is_some_and(|w| w.message.contains("9, 10 stays")));
    assert_eq!(hidden(["4", "9", "10"].map(up).into()), None);
}

#[test]
fn blanks_around_a_number_mean_nothing() {
    let two = |a: &str, b: &str| {
        let mut s = spec(DIODE);
        s.pins[0].numbers = vec![a.into()];
        s.pins[1].numbers = vec![b.into()];
        s
    };
    let refused = |s: &SymbolSpec| build(s).unwrap_err().to_string();
    assert!(refused(&two(" 1", "1")).contains("used twice"));
    assert!(refused(&two("1 2", "3")).contains("blank"));
    let mut good = two("1 ", "\t2");
    good.units = vec![Layout {
        left: vec!["1 ".into(), "2".into()],
        ..Layout::default()
    }];
    good.simulation = Some(Simulation {
        model: "M".into(),
        text: ".subckt M x k\nR1 x k 1\n.ends".into(),
        pins: [("x".to_owned(), "1 ".to_owned())].into(),
        ..Simulation::default()
    });
    let s = build(&good).unwrap().symbol;
    let nodes = s.simulation.as_ref().unwrap().nodes.iter();
    let nodes: Vec<_> = nodes.map(|n| n.pin.as_deref()).collect();
    assert_eq!(nodes, [Some("1"), Some("2")]);

    let renumber = |n: &str| {
        pins(vec![PinEdit {
            new_number: Some(n.into()),
            ..change("1")
        }])
    };
    for (number, why) in [("2 ", "used twice"), (" ", "a number"), ("a b", "blank")] {
        for e in [renumber(number), add(&[number])] {
            let e = apply(&s, &e).unwrap_err().to_string();
            assert!(e.contains(why), "{number:?}: {e}");
        }
    }
    let (s, _) = apply(&s, &renumber(" 7 ")).unwrap();
    assert_eq!(pin(&s, "7").name, "A");
    assert_eq!(s.simulation.unwrap().nodes[0].pin.as_deref(), Some("7"));
}

#[test]
fn a_model_follows_pin_swaps_and_needs_a_new_mapping_for_removed_pins() {
    let mut part = spec(DIODE);
    let mut model = Simulation {
        model: "M".into(),
        text: ".subckt M A K spare\nR1 A K 1\n.ends".into(),
        pins: [("spare".to_owned(), String::new())].into(),
        ..Simulation::default()
    };
    part.simulation = Some(model.clone());
    let before = build(&part).unwrap().symbol;
    let swap = pins(
        [("1", "2"), ("2", "1")]
            .map(|(old, new)| PinEdit {
                new_number: Some(new.into()),
                ..change(old)
            })
            .into(),
    );
    let (after, _) = apply(&before, &swap).unwrap();
    let nodes = after.simulation.unwrap().nodes;
    assert_eq!(nodes[0].pin.as_deref(), Some("2"));
    assert_eq!(nodes[1].pin.as_deref(), Some("1"));
    assert_eq!(nodes[2].pin, None);

    let mut remove = SymbolEdit {
        remove_pins: vec!["1".into()],
        ..SymbolEdit::default()
    };
    let error = apply(&before, &remove).unwrap_err().to_string();
    assert!(
        error.contains("node A") && error.contains("pin 1"),
        "{error}"
    );
    model.pins.insert("A".into(), String::new());
    remove.simulation = Some(model);
    let (after, _) = apply(&before, &remove).unwrap();
    assert_eq!(after.simulation.unwrap().nodes[0].pin, None);
}

#[test]
fn units_cannot_share_a_pin_if_it_would_join_model_nodes() {
    let mut part = spec(
        r#"
        name = "PAIR"
        pins = [
            { numbers = ["1"], name = "A", kind = "input", unit = 1 },
            { numbers = ["2"], name = "A", kind = "input", unit = 2 },
        ]
    "#,
    );
    let merge = pins(vec![PinEdit {
        new_number: Some("1".into()),
        ..change("2")
    }]);
    let plain = build(&part).unwrap().symbol;
    assert!(apply(&plain, &merge).is_ok());
    part.simulation = Some(Simulation {
        model: "M".into(),
        text: ".subckt M a b\nR1 a b 1\n.ends".into(),
        pins: [("a".into(), "1".into()), ("b".into(), "2".into())].into(),
        ..Simulation::default()
    });
    let connected = build(&part).unwrap().symbol;
    let error = apply(&connected, &merge).unwrap_err().to_string();
    assert!(error.contains("both go to pin 1"), "{error}");
}

#[test]
fn a_pin_named_by_its_number_stays_so() {
    let s = made(CONNECTOR);
    let name = |number: Option<&str>, name: Option<&str>| {
        let e = PinEdit {
            new_number: number.map(str::to_owned),
            name: name.map(str::to_owned),
            ..change("1")
        };
        let edit = SymbolEdit {
            value: Some("V".into()),
            ..pins(vec![e])
        };
        apply(&s, &edit).unwrap().0.pins[0].name.clone()
    };
    assert_eq!(name(Some("7"), None), "7");
    assert_eq!(name(Some("7"), Some(" ")), "7");
    assert_eq!(name(Some("7"), Some("A")), "A");
    assert_eq!(name(None, Some("")), "1");
}

#[test]
fn the_texts_go_with_a_body_that_grows() {
    let s = made(CONNECTOR);
    let gap = |s: &SchSymbol| {
        let (low, high) = body(s);
        let at = |i: usize| s.fields[i].text.position.y;
        (at(0) - high, low - at(1))
    };
    let many = ["10", "11", "12", "13", "14", "15", "16", "17"];
    let (after, _) = apply(&s, &add(&many)).unwrap();
    assert_ne!(body(&s), body(&after));
    assert_eq!(gap(&s), gap(&after));
    // Upwards the reference moves and the value stays.
    let up = PinEdit {
        at: Some([-7.62, 25.4]),
        ..change("1")
    };
    let (after, _) = apply(&s, &pins(vec![up])).unwrap();
    assert_ne!(body(&s), body(&after));
    assert_eq!(gap(&s), gap(&after));
    assert_eq!(s.fields[1], after.fields[1]);
}

#[test]
fn removing_a_pin_says_nothing_of_the_body() {
    let mut two = spec(DIODE);
    two.pins[1].name = "A".into();
    let e = SymbolEdit {
        remove_pins: vec!["2".into()],
        ..SymbolEdit::default()
    };
    let (_, warnings) = apply(&build(&two).unwrap().symbol, &e).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn all_pins_of_one_number_change() {
    let mut s = made(CONNECTOR);
    s.pins[1].number = "1".into();
    let e = pins(vec![PinEdit {
        new_number: Some("5".into()),
        kind: Some(PinKind::Input),
        ..change("1")
    }]);
    let (after, warnings) = apply(&s, &e).unwrap();
    for p in &after.pins {
        assert_eq!((&*p.number, p.electrical), ("5", PinElectrical::Input));
    }
    assert!(warnings[0].message.contains("2 pins have"), "{warnings:?}");
    // Another pin does not get that number.
    let e = apply(&s, &add(&["1"])).unwrap_err().to_string();
    assert!(e.contains("used twice"), "{e}");
}

/// A KiCad stack shows a list of its numbers. An edit of one of them makes the list untrue, and a
/// new pin that takes its looks from a stack does not take the list.
#[test]
fn an_edited_stack_no_longer_shows_its_old_list() {
    let mut s = made(CONNECTOR);
    let mut second = s.pins[0].clone();
    second.number = "8".into();
    s.pins[0].stack = Some(Box::new(PinStack {
        items: vec!["1".into(), "8".into()],
        lowest: "1".into(),
        count: 2,
        ..PinStack::default()
    }));
    s.pins.insert(1, second);

    let (added, _) = apply(&s, &add(&["3"])).unwrap();
    assert_eq!(pin(&added, "1").stack, s.pins[0].stack);
    assert_eq!(pin(&added, "3").stack, None);

    let mut edit = change("8");
    edit.new_number = Some("9".into());
    let (changed, _) = apply(&s, &pins(vec![edit])).unwrap();
    assert_eq!(pin(&changed, "1").stack, None);
}
