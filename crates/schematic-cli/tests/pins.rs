//! Pin types, inversion and clocks as both tools' libraries read back.

use ecad_model::schematic::{Pin, PinDecoration, PinElectrical};
use schematic_tools::symbol::{PinKind, PinSpec, SymbolSpec, build};

const KINDS: [(PinKind, PinElectrical); 10] = [
    (PinKind::Input, PinElectrical::Input),
    (PinKind::Output, PinElectrical::Output),
    (PinKind::Bidirectional, PinElectrical::Bidirectional),
    (PinKind::TriState, PinElectrical::TriState),
    (PinKind::OpenDrain, PinElectrical::OpenCollector),
    (PinKind::OpenEmitter, PinElectrical::OpenEmitter),
    (PinKind::PowerInput, PinElectrical::PowerIn),
    (PinKind::PowerOutput, PinElectrical::PowerOut),
    (PinKind::Passive, PinElectrical::Passive),
    (PinKind::NoConnect, PinElectrical::NoConnect),
];

fn marks(inverted: bool, clock: bool) -> PinDecoration {
    match (inverted, clock) {
        (false, false) => PinDecoration::Line,
        (true, false) => PinDecoration::Inverted,
        (false, true) => PinDecoration::Clock,
        (true, true) => PinDecoration::InvertedClock,
    }
}

#[test]
fn both_libraries_keep_pin_types_and_inversion() {
    let mut pins = Vec::new();
    for (kind, _) in KINDS {
        for (inverted, clock) in [(false, false), (true, false), (false, true), (true, true)] {
            pins.push(PinSpec {
                numbers: vec![(pins.len() + 1).to_string()],
                name: "~{A}/B".into(),
                kind,
                inverted,
                clock,
                ..PinSpec::default()
            });
        }
    }
    let spec = SymbolSpec {
        name: "PINS".into(),
        pins,
        ..SymbolSpec::default()
    };
    let symbol = build(&spec).unwrap().symbol;

    let text = kicad_tools::library::put_symbol(None, &symbol, false).unwrap();
    let kicad = kicad_tools::read_any("a.kicad_sym", &text).unwrap();
    let written = altium_tools::write::schlib(
        std::slice::from_ref(&symbol),
        &altium_tools::write::SymbolLibraryOptions::default(),
    );
    let altium = altium_tools::read_any("a.SchLib", &written.bytes).unwrap();

    // Altium marks each character of an overbar.
    for (tool, design, name) in [("kicad", kicad, "~{A}/B"), ("altium", altium, "A\\/B")] {
        let read = &design.symbols[0].pins;
        assert_eq!(read.len(), spec.pins.len(), "{tool}");
        for (i, p) in spec.pins.iter().enumerate() {
            let pin: &Pin = read
                .iter()
                .find(|r| r.number == p.numbers[0])
                .unwrap_or_else(|| panic!("{tool}: pin {}", p.numbers[0]));
            let expected = match (tool, KINDS[i / 4].1) {
                // Altium has one type for supplies, and none for unconnected pins.
                ("altium", PinElectrical::PowerIn | PinElectrical::PowerOut) => None,
                ("altium", PinElectrical::NoConnect) => Some(PinElectrical::Passive),
                (_, kind) => Some(kind),
            };
            match expected {
                Some(kind) => assert_eq!(pin.electrical, kind, "{tool}: {p:?}"),
                None => assert!(
                    matches!(
                        pin.electrical,
                        PinElectrical::PowerIn | PinElectrical::PowerOut
                    ),
                    "{tool}: {pin:?}"
                ),
            }
            assert_eq!(pin.decoration, marks(p.inverted, p.clock), "{tool}: {p:?}");
            assert_eq!(pin.name, name, "{tool}");
        }
    }
}
