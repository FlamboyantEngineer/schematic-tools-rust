//! Model files: which they are, what they have, and taking one model out.

use schematic_tools::simulation::{Simulation, is_model_file};
use schematic_tools::spice::{Dialect, Library, Remark, Severity};
use schematic_tools::symbol::SymbolSpec;

const FILE: &str = "* Example parts
.param VT=1
.subckt AMP INP OUT
R1 INP OUT RV
.model RV R(R=1)
.ends
.model D1 D(IS=1f)
.model D2 D(IS=2f)
";

#[test]
fn model_files_are_known_by_the_ending_of_their_name() {
    for name in ["parts/vendor.LIB", "a.b.mod", "x.ibs", "amp.spice"] {
        assert!(is_model_file(name), "{name}");
    }
    for name in ["Parts.SchLib", "lib", "x.lib.txt", "a.kicad_sym", ""] {
        assert!(!is_model_file(name), "{name}");
    }
}

#[test]
fn a_report_lists_the_models_that_a_symbol_can_use() {
    let library = Library::parse(FILE).unwrap();
    let report = library.report(None).unwrap();
    let names: Vec<&str> = report.models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["AMP", "D1", "D2"]);
    assert_eq!((report.dialect, &report.text), (Dialect::Generic, &None));
    assert_eq!(report.remarks, library.check());
}

#[test]
fn a_report_on_one_model_has_its_text_and_only_its_remarks() {
    let broken = format!("{FILE}.subckt BAD A B\nX1 A B NONE\n.ends\n");
    let library = Library::parse(&broken).unwrap();
    let remarks = library.report(None).unwrap().remarks;
    let missing = |r: &Remark| r.message.starts_with("BAD uses") && r.message.contains("NONE");
    assert!(remarks.iter().any(missing), "{remarks:?}");
    let report = library.report(Some("d1")).unwrap();
    let names: Vec<&str> = report.models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["D1"]);
    assert_eq!(report.remarks, []);
    let text = report.text.unwrap();
    assert!(text.contains(".model D1") && !text.contains("D2"), "{text}");
    assert!(library.report(Some("D9")).is_err());
}

#[test]
fn an_encrypted_file_gives_no_report_but_the_line_of_its_marker() {
    let library = Library::parse(".subckt S A B\n$CDNENCSTART\n.ends\n").unwrap();
    for model in [None, Some("S")] {
        let error = library.report(model).unwrap_err().to_string();
        assert!(
            error.contains("line 2") && error.contains("encrypted"),
            "{error}"
        );
    }
}

#[test]
fn a_model_is_taken_from_a_file_in_any_encoding() {
    let text = ".subckt F A B\nC1 A B 10µ\n.ends\n.model D1 D(IS=1f)\n";
    let wide: Vec<u8> = "\u{feff}"
        .chars()
        .chain(text.chars())
        .collect::<String>()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let latin: Vec<u8> = text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect();
    for file in [wide, latin, text.as_bytes().to_vec()] {
        let mut simulation = Simulation {
            model: "f".into(),
            file: "parts.lib".into(),
            ..Simulation::default()
        };
        simulation.take_in(&file).unwrap();
        assert_eq!(simulation.text, ".subckt F A B\nC1 A B 10µ\n.ends\n");
        // What is there stays, whatever the file has by now.
        simulation.take_in(b"").unwrap();
        assert!(simulation.text.contains("10µ"));
    }
    let mut missing = Simulation {
        model: "G".into(),
        ..Simulation::default()
    };
    assert!(missing.take_in(text.as_bytes()).is_err());
    assert_eq!(missing.text, "");
}

#[test]
fn a_plain_element_takes_nothing_from_a_file() {
    let mut simulation = Simulation {
        element: "R".into(),
        file: "parts.lib".into(),
        params: [("value".to_owned(), "4k7".to_owned())].into(),
        ..Simulation::default()
    };
    simulation.take_in(FILE.as_bytes()).unwrap();
    assert_eq!(simulation.text, "");
}

#[test]
fn only_a_value_that_lost_its_character_is_remarked_on_in_a_symbol() {
    let spec = SymbolSpec::from_toml(
        "name = 'F'\npins = [{ numbers = ['1'], name = 'A', kind = 'passive' }, \
         { numbers = ['2'], name = 'B', kind = 'passive' }]",
    )
    .unwrap();
    let warnings = |line: &str| {
        let simulation = Simulation {
            model: "F".into(),
            text: format!(".subckt F A B\n{line}\n.ends\n"),
            ..Simulation::default()
        };
        simulation.resolve(&spec).unwrap().1
    };
    assert_eq!(
        warnings("C1 A B 10u ; at 25\u{fffd}C"),
        Vec::<String>::new()
    );
    let lost = warnings("C1 A B 10\u{fffd}");
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].contains("lost a character"), "{lost:?}");
}

#[test]
fn a_micro_sign_that_a_wrong_decoding_lost_is_remarked_on() {
    let text = String::from_utf8_lossy(b".subckt F A B\nC1 A B 10\xb5F\n.ends\n");
    let remarks = Library::parse(&text).unwrap().check();
    assert_eq!(remarks.len(), 1, "{remarks:?}");
    assert_eq!(
        (remarks[0].severity, remarks[0].line),
        (Severity::Warning, 2)
    );
    let message = &remarks[0].message;
    assert!(
        message.starts_with("10\u{fffd} lost a character") && message.contains('µ'),
        "{message}"
    );
}
