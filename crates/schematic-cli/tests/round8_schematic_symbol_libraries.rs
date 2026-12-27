//! Edits of symbols as both tools' libraries hold them, saved in place and read back.

use ecad_model::schematic::{PinElectrical, SchSymbol};
use schematic_tools::edit::{NewPin, PinEdit, SymbolEdit, apply, changes, describe};
use schematic_tools::symbol::{Edge, PinKind, SymbolSpec, build};

/// A library file of either tool.
enum File {
    Kicad(String),
    Altium(Vec<u8>),
}

impl File {
    fn both(s: &SchSymbol) -> [Self; 2] {
        let options = altium_tools::write::SymbolLibraryOptions::default();
        [
            Self::Kicad(
                kicad_tools::library::put_symbol(None, s, false)
                    .unwrap()
                    .text,
            ),
            Self::Altium(altium_tools::write::schlib(std::slice::from_ref(s), &options).bytes),
        ]
    }

    fn read(&self) -> SchSymbol {
        let design = match self {
            Self::Kicad(text) => kicad_tools::read_symbol_library("", text).unwrap(),
            Self::Altium(bytes) => altium_tools::read_schlib("", bytes).unwrap(),
        };
        design.symbols.into_iter().next().unwrap()
    }

    /// The symbol after the edit, as the saved file has it.
    fn saved(&self, edit: &SymbolEdit) -> SchSymbol {
        let before = self.read();
        let (after, _) = apply(&before, edit).unwrap();
        self.with(&before, &after).read()
    }

    fn with(&self, before: &SchSymbol, after: &SchSymbol) -> Self {
        let name = &before.lib_id;
        match self {
            Self::Kicad(text) => Self::Kicad(
                kicad_tools::library::update_symbol(text, name, after)
                    .unwrap()
                    .text,
            ),
            Self::Altium(bytes) => {
                let new = altium_tools::library::update_symbol(bytes, name, after);
                Self::Altium(new.unwrap().bytes)
            }
        }
    }
}

fn part() -> SchSymbol {
    let spec = r#"
        name = "X"
        description = "Old"
        datasheet = "old.pdf"
        pins = [{ numbers = ["1"], name = "A", kind = "passive" },
                { numbers = ["2"], name = "K", kind = "passive" }]
    "#;
    build(&SymbolSpec::from_toml(spec).unwrap()).unwrap().symbol
}

fn field(key: &str, value: Option<&str>) -> SymbolEdit {
    SymbolEdit {
        fields: [(key.to_owned(), value.map(str::to_owned))].into(),
        ..SymbolEdit::default()
    }
}

/// The changes as lines for people.
fn lines(before: &SchSymbol, after: &SchSymbol) -> Vec<String> {
    let changes = changes(before, after);
    changes.iter().map(ToString::to_string).collect()
}

#[test]
fn description_and_datasheet_change_and_go() {
    let member = |text: &str| SymbolEdit {
        description: Some(text.into()),
        datasheet: Some(text.into()),
        ..SymbolEdit::default()
    };
    for file in File::both(&part()) {
        let told = |s: &SchSymbol| {
            let spec = describe(s);
            (spec.description, spec.datasheet)
        };
        for text in ["New", ""] {
            let expected = (text.to_owned(), text.to_owned());
            let (after, _) = apply(&file.read(), &member(text)).unwrap();
            assert_eq!(told(&after), expected);
            assert_eq!(told(&file.saved(&member(text))), expected);
            let lines = changes(&file.read(), &after);
            assert_eq!(lines.len(), 2, "one line each: {lines:?}");
        }
        let gone = file.saved(&field("Description", None));
        assert_eq!(told(&gone), (String::new(), "old.pdf".into()));
        let gone = file.saved(&field("datasheet", None));
        assert_eq!(told(&gone), ("Old".into(), String::new()));
    }
}

#[test]
fn the_own_fields_can_be_edited_by_name() {
    let [kicad, altium] = File::both(&part());
    for (file, value, reference) in [
        (&kicad, "Value", "reference"),
        (&altium, "Comment", "Designator"),
    ] {
        let before = file.read();
        let (after, warnings) = apply(&before, &field(value, Some("V2"))).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(after.value, "V2");
        assert_eq!(lines(&before, &after), ["Value: X is now V2"]);
        assert_eq!(file.with(&before, &after).read().value, "V2");
        let saved = file.saved(&field(reference, Some("Q")));
        assert_eq!(saved.designator.trim_end_matches('?'), "Q");
        let saved = file.saved(&field("Footprint", Some("F1")));
        assert_eq!(saved.footprint.as_deref(), Some("F1"));

        let e = apply(&before, &field(value, None)).unwrap_err();
        assert!(e.to_string().contains("cannot be without"), "{e}");
        let both = SymbolEdit {
            value: Some("V3".into()),
            ..field(value, Some("V2"))
        };
        let e = apply(&before, &both).unwrap_err();
        assert!(e.to_string().contains("different things"), "{e}");
    }
    // In Altium, `Value` is a parameter beside the comment.
    let before = altium.read();
    let (after, warnings) = apply(&before, &field("Value", Some("10k"))).unwrap();
    assert!(
        warnings[0].message.contains("own is Comment"),
        "{warnings:?}"
    );
    assert_eq!(lines(&before, &after), ["Value: 10k"]);
    let saved = altium.with(&before, &after).read();
    assert_eq!((&*saved.value, &*saved.properties["Value"]), ("X", "10k"));
}

#[test]
fn the_drawn_texts_follow_the_value_and_the_name() {
    for file in File::both(&part()) {
        for e in [
            SymbolEdit {
                value: Some("V2".into()),
                reference: Some("D".into()),
                ..SymbolEdit::default()
            },
            SymbolEdit {
                name: Some("V2".into()),
                reference: Some("D".into()),
                ..SymbolEdit::default()
            },
        ] {
            let (s, _) = apply(&file.read(), &e).unwrap();
            let shown = |names: [&str; 2]| {
                let f = s.fields.iter().find(|f| names.contains(&f.name.as_str()));
                f.unwrap().text.text.trim_end_matches('?').to_owned()
            };
            assert_eq!(shown(["Value", "Comment"]), "V2");
            assert_eq!(shown(["Reference", "Designator"]), "D");
        }
    }
}

/// Two units that share a body and a supply pin, with inputs longer than the outputs.
const DUAL: &str = r#"(kicad_symbol_lib (version 20241209) (generator "x")
 (symbol "U2" (property "Reference" "U" (at 0 10 0)) (property "Value" "U2" (at 0 -10 0))
  (symbol "U2_0_1" (rectangle (start -5.08 5.08) (end 5.08 -5.08) (stroke (width 0.254) (type default)) (fill (type background)))
   (pin power_in line (at 0 -7.62 90) (length 2.54) (name "GND") (number "8")))
  (symbol "U2_1_1" (pin input line (at -10.16 2.54 0) (length 5.08) (name "A") (number "1"))
   (pin output line (at 7.62 0 180) (length 2.54) (name "Y") (number "2")))
  (symbol "U2_2_1" (pin input line (at -10.16 2.54 0) (length 5.08) (name "B") (number "3"))
   (pin output line (at 7.62 0 180) (length 2.54) (name "Z") (number "4")))))"#;

#[test]
fn a_pin_on_another_side_ends_on_the_body() {
    let file = File::Kicad(DUAL.into());
    for (number, side, edge) in [("1", Edge::Right, 5_080_000), ("2", Edge::Left, -5_080_000)] {
        let e = SymbolEdit {
            pins: vec![PinEdit {
                number: number.into(),
                side: Some(side),
                ..PinEdit::default()
            }],
            ..SymbolEdit::default()
        };
        let s = file.saved(&e);
        let p = s.pins.iter().find(|p| p.number == number).unwrap();
        assert_eq!(p.body_end().x, edge, "pin {number}");
    }
    // Altium's writer takes a changed length in place too.
    let [_, short] = File::both(&part());
    let mut longer = short.read();
    longer.pins[0].length *= 2;
    longer.pins[0].position.x += longer.pins[1].length;
    let to_the_left = SymbolEdit {
        pins: vec![PinEdit {
            number: "2".into(),
            side: Some(Edge::Left),
            ..PinEdit::default()
        }],
        ..SymbolEdit::default()
    };
    let file = short.with(&short.read(), &longer);
    let left = short.with(&file.read(), &apply(&file.read(), &to_the_left).unwrap().0);
    let back = SymbolEdit {
        pins: vec![PinEdit {
            number: "2".into(),
            side: Some(Edge::Right),
            ..PinEdit::default()
        }],
        ..SymbolEdit::default()
    };
    let s = left.saved(&back);
    let [a, b] = [0, 1].map(|i| (s.pins[i].length, s.pins[i].body_end().x));
    assert_eq!(a, b);
}

#[test]
fn a_body_that_units_share_grows_for_all() {
    let file = File::Kicad(DUAL.into());
    let e = SymbolEdit {
        add_pins: ["10", "11", "12"]
            .map(|n| NewPin {
                number: n.into(),
                kind: PinKind::Input,
                ..NewPin::default()
            })
            .into(),
        ..SymbolEdit::default()
    };
    let (after, warnings) = apply(&file.read(), &e).unwrap();
    assert!(warnings[0].message.contains("pin 8"), "{warnings:?}");
    let s = file.with(&file.read(), &after).read();
    assert_eq!(s.pins.len(), 6);
    assert_eq!(s.graphics, s.other_units[0].graphics);
    let ground = |pins: &[ecad_model::schematic::Pin]| {
        pins.iter().find(|p| p.number == "8").unwrap().body_end().y
    };
    assert_eq!(ground(&s.pins), -7_620_000);
    assert_eq!(ground(&s.pins), ground(&s.other_units[0].pins));
}

#[test]
fn a_number_belongs_to_one_pin_of_the_package() {
    let s = File::Kicad(DUAL.into()).read();
    let renumber = |to: &str| SymbolEdit {
        pins: vec![PinEdit {
            number: "1".into(),
            new_number: Some(to.into()),
            ..PinEdit::default()
        }],
        ..SymbolEdit::default()
    };
    let add = |unit| SymbolEdit {
        add_pins: vec![NewPin {
            number: "3".into(),
            unit: Some(unit),
            ..NewPin::default()
        }],
        ..SymbolEdit::default()
    };
    for e in [renumber("4"), renumber("8"), add(1), add(2)] {
        let e = apply(&s, &e).unwrap_err().to_string();
        assert!(e.contains("used twice"), "{e}");
    }
    // The pin that both units share stays one pin.
    let e = SymbolEdit {
        pins: vec![PinEdit {
            number: "8".into(),
            new_number: Some("9".into()),
            kind: Some(PinKind::Passive),
            ..PinEdit::default()
        }],
        ..SymbolEdit::default()
    };
    let saved = File::Kicad(DUAL.into()).saved(&e);
    for pins in [&saved.pins, &saved.other_units[0].pins] {
        let p = pins.iter().find(|p| p.number == "9").unwrap();
        assert_eq!(p.electrical, PinElectrical::Passive);
    }
}

#[test]
fn a_pin_without_a_number_does_not_block_other_edits() {
    let file = File::Kicad(DUAL.replacen("(number \"4\")", "(number \"\")", 1));
    let e = SymbolEdit {
        value: Some("V".into()),
        ..SymbolEdit::default()
    };
    assert_eq!(file.saved(&e).value, "V");
}

/// The KiCad writer refuses a change that the saved file would not hold: none of these is one.
#[test]
fn every_kind_of_change_to_a_pin_is_saved() {
    let change = |number: &str| PinEdit {
        number: number.into(),
        ..PinEdit::default()
    };
    let pins = [
        PinEdit {
            new_number: Some("9".into()),
            ..change("1")
        },
        PinEdit {
            name: Some("~{CS}/D".into()),
            ..change("1")
        },
        PinEdit {
            kind: Some(PinKind::OpenEmitter),
            ..change("1")
        },
        PinEdit {
            inverted: Some(true),
            clock: Some(true),
            ..change("1")
        },
        PinEdit {
            side: Some(Edge::Top),
            ..change("1")
        },
        PinEdit {
            at: Some([25.4, -1000.0]),
            ..change("1")
        },
    ];
    let mut edits: Vec<SymbolEdit> = pins
        .into_iter()
        .map(|p| SymbolEdit {
            pins: vec![p],
            ..SymbolEdit::default()
        })
        .collect();
    edits.push(SymbolEdit {
        remove_pins: vec!["1".into()],
        add_pins: vec![NewPin {
            number: "1".into(),
            kind: PinKind::Output,
            ..NewPin::default()
        }],
        ..SymbolEdit::default()
    });
    let seen = |s: &SchSymbol| {
        let mut pins: Vec<String> = s
            .pins
            .iter()
            .map(|p| {
                let place = (p.position, p.direction, p.length);
                let looks = (p.electrical, p.decoration);
                format!("{} {} {looks:?} {place:?}", p.number, p.name)
            })
            .collect();
        pins.sort();
        pins
    };
    let [kicad, _] = File::both(&part());
    let before = kicad.read();
    for edit in edits {
        let (after, _) = apply(&before, &edit).unwrap();
        assert_ne!(seen(&after), seen(&before), "{edit:?}");
        assert_eq!(seen(&kicad.with(&before, &after).read()), seen(&after));
    }
}
