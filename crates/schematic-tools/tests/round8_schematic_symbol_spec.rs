//! What a spec and a model file can hold beyond the plain case.

use ecad_model::Diagnostic;
use schematic_tools::decode_text;
use schematic_tools::simulation::Simulation;
use schematic_tools::symbol::{SymbolSpec, build};

fn spec(text: &str) -> SymbolSpec {
    SymbolSpec::from_toml(text).unwrap()
}

const DIODE: &str = r#"
name = "X"
pins = [{ numbers = ["1"], name = "A", kind = "passive" },
        { numbers = ["2"], name = "K", kind = "passive" }]
"#;

const MEMORY: &str = r#"
name = "MEM"
pins = [{ numbers = ["A1"], name = "VSS", kind = "power_input" },
        { numbers = ["B1"], name = "A1", kind = "input" },
        { numbers = ["B2"], name = "A0", kind = "input" }]
"#;

fn resolved(model: &str, text: &str) -> Result<Vec<String>, String> {
    let sim = Simulation {
        model: model.into(),
        text: text.into(),
        ..Simulation::default()
    };
    let done = sim.resolve(&spec(DIODE));
    done.map(|(_, notes)| notes.into_iter().map(|n| n.message).collect())
        .map_err(|e| e.to_string())
}

#[test]
fn a_name_that_is_also_a_ball_number_is_pointed_out() {
    let hint = |warnings: &[Diagnostic]| {
        warnings
            .iter()
            .any(|w| w.message.contains("called A1 write B1"))
    };
    let with = |units: &str| build(&spec(&format!("{MEMORY}units = [{units}]")));
    let w = with(r#"{ left = ["A0", "A1"] }"#).unwrap().warnings;
    assert!(hint(&w), "{w:?}");
    // The number is what was meant when the other pin has its own entry.
    let w = with(r#"{ left = ["A0", "B1"], bottom = ["A1"] }"#);
    let w = w.unwrap().warnings;
    assert!(w.is_empty(), "{w:?}");
    let e = with(r#"{ left = ["A0", "A1"], bottom = ["VSS", "A1"] }"#).unwrap_err();
    let e = e.to_string();
    assert!(e.contains("twice"), "{e}");
    let e = with(r#"{ bottom = ["VSS"], left = ["A0"], top = ["A1"] }"#).unwrap_err();
    let e = e.to_string();
    assert!(e.contains("twice"), "{e}");

    let model = |pin: &str| {
        let m = Simulation {
            model: "M".into(),
            text: ".subckt M adr\nR1 adr 0 1\n.ends".into(),
            pins: [("adr".to_owned(), pin.to_owned())].into(),
            ..Simulation::default()
        };
        let (m, warnings) = m.resolve(&spec(MEMORY)).unwrap();
        (m.nodes[0].pin.clone().unwrap(), hint(&warnings))
    };
    assert_eq!(model("A1"), ("A1".to_owned(), true));
    assert_eq!(model("B1"), ("B1".to_owned(), false));
    assert_eq!(model("VSS"), ("A1".to_owned(), false));
}

#[test]
fn spec_fields_do_not_replace_the_own_ones_in_any_case() {
    let mut s = spec(DIODE);
    s.fields = [("value", "v"), ("FOOTPRINT", "f")]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
    let made = build(&s).unwrap();
    assert_eq!(made.warnings.len(), 2, "{:?}", made.warnings);
    let kept = &made.symbol.properties;
    assert!(kept.is_empty(), "{kept:?}");
}

#[test]
fn a_json_spec_can_begin_with_a_byte_order_mark() {
    let text = "\u{feff}{\"name\":\"A\",\"pins\":[{\"numbers\":[\"1\"],\"kind\":\"input\"}]}";
    assert_eq!(SymbolSpec::from_json(text).unwrap().name, "A");
}

#[test]
fn model_files_decode_whatever_tool_wrote_them() {
    assert_eq!(decode_text(b"C1 A K 10\xb5 \x80\xa9"), "C1 A K 10µ €©");
    let marked = "\u{feff}10µ";
    let wide = |unit: fn(u16) -> [u8; 2]| marked.encode_utf16().flat_map(unit).collect();
    let files: [Vec<u8>; 3] = [
        marked.into(),
        wide(u16::to_le_bytes),
        wide(u16::to_be_bytes),
    ];
    for bytes in files {
        assert_eq!(decode_text(&bytes), "10µ", "{bytes:?}");
    }
    assert_eq!(decode_text(b"\xff\xfea\0b"), "a\u{fffd}");
    assert_eq!(decode_text(b""), "");
    // Without a mark too, as the library reads it.
    assert_eq!(decode_text(b".\0m\0"), ".m");
}

#[test]
fn a_micro_sign_in_a_value_is_pointed_out() {
    let warned = |text: &str| {
        let warnings = resolved("M", text).unwrap();
        warnings.iter().any(|w| w.contains('µ'))
    };
    assert!(warned(".subckt M A K\nC1 A K 10µ\n.ends\n"));
    assert!(!warned("* 10 µF\n.subckt M A K\nC1 A K 10u\n.ends\n"));
}

#[test]
fn a_model_of_several_sections_is_refused() {
    let tt = ".lib tt\n.param vt=1\n.model NM D(IS=1 N=vt)\n.endl tt\n";
    let ff = tt.replace("tt", "ff");
    resolved("nm", tt).unwrap();
    let e = resolved("nm", &format!("{tt}{ff}")).unwrap_err();
    assert!(e.contains("several"), "{e}");
}
