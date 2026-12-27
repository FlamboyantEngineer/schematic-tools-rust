//! Stacked supply pins in a KiCad library, where a hidden power input joins the global net of its
//! name: two parts with their GND on different nets would connect those nets.

use ecad_model::schematic::PinElectrical;
use schematic_tools::symbol::{SymbolSpec, build};

#[test]
fn the_kicad_library_has_no_hidden_power_input() {
    let spec = r#"
        name = "X"
        pins = [{ numbers = ["4", "9"], name = "GND", kind = "power_input" }]
    "#;
    let s = build(&SymbolSpec::from_toml(spec).unwrap()).unwrap().symbol;
    let text = kicad_tools::library::put_symbol(None, &s, false)
        .unwrap()
        .text;
    let read = kicad_tools::read_symbol_library("", &text).unwrap();
    let pins = read.symbols[0].pins.iter();
    let pins: Vec<_> = pins
        .map(|p| (p.number.as_str(), p.hidden, p.electrical))
        .collect();
    assert_eq!(
        pins,
        [
            ("4", false, PinElectrical::PowerIn),
            ("9", true, PinElectrical::Passive)
        ]
    );
}
