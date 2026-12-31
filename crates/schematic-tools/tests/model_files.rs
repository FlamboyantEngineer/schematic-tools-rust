//! Model files: which they are, what they have, and taking one model out.

use ecad_model::schematic::SimModel;
use ecad_model::{Diagnostic, Severity};
use schematic_tools::codes;
use schematic_tools::ibis::Ibis;
use schematic_tools::model_file::ModelFile;
use schematic_tools::simulation::{Simulation, is_model_file};
use schematic_tools::spice::{Dialect, Encoding, Library, Report};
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
    let missing = |r: &Diagnostic| r.message.starts_with("BAD uses") && r.message.contains("NONE");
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
        let ModelFile::Spice(library) = ModelFile::read(&file).unwrap() else {
            panic!("a SPICE file");
        };
        assert_eq!(library.to_bytes().unwrap(), file);
        let mut simulation = Simulation {
            model: "f".into(),
            file: "parts.lib".into(),
            ..Simulation::default()
        };
        simulation.take_in(&file, &mut |_| None).unwrap();
        assert_eq!(simulation.text, ".subckt F A B\nC1 A B 10µ\n.ends\n");
        // What is there stays, whatever the file has by now.
        simulation.take_in(b"", &mut |_| None).unwrap();
        assert!(simulation.text.contains("10µ"));
    }
    let mut missing = Simulation {
        model: "G".into(),
        ..Simulation::default()
    };
    assert!(missing.take_in(text.as_bytes(), &mut |_| None).is_err());
    assert_eq!(missing.text, "");
}

#[test]
fn taking_in_a_model_checks_the_extracted_text_for_binary_data() {
    let text = format!("{}.subckt F A B\nC1 A B 10\0\n.ends\n", "\n".repeat(4096));
    let mut simulation = Simulation {
        model: "F".into(),
        ..Simulation::default()
    };
    let error = simulation
        .take_in(text.as_bytes(), &mut |_| None)
        .unwrap_err();
    assert!(error.to_string().contains("binary"));
    assert_eq!(simulation.text, "");
}

#[test]
fn a_plain_element_takes_nothing_from_a_file() {
    let mut simulation = Simulation {
        element: "R".into(),
        file: "parts.lib".into(),
        pins: ["+", "-"]
            .map(|node| (node.to_owned(), String::new()))
            .into(),
        params: [("value".to_owned(), "4k7".to_owned())].into(),
        ..Simulation::default()
    };
    simulation.take_in(FILE.as_bytes(), &mut |_| None).unwrap();
    assert_eq!(simulation.text, "");
    let (model, _) = simulation.resolve(&SymbolSpec::default()).unwrap();
    assert_eq!(model.params, [("r".to_owned(), "4k7".to_owned())]);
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
    assert_eq!(warnings("C1 A B 10u ; at 25\u{fffd}C"), []);
    for comment in ["; 10µF", "$ 10μF", "; 10 µF"] {
        assert_eq!(warnings(&format!("C1 A B 10u {comment}")), [], "{comment}");
    }
    for value in ["10µ", "10μF", "{10 μF}"] {
        let line = format!("C1 A B {value}");
        let notes = warnings(&line);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].code, codes::SPICE_MICRO);
        assert_eq!(notes[0].line, Some(2));
    }
    let lost = warnings("C1 A B 10\u{fffd}");
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].message.contains("lost a character"), "{lost:?}");
}

#[test]
fn a_micro_sign_that_a_wrong_decoding_lost_is_remarked_on() {
    let text = String::from_utf8_lossy(b".subckt F A B\nC1 A B 10\xb5F\n.ends\n");
    let remarks = Library::parse(&text).unwrap().check();
    assert_eq!(remarks.len(), 1, "{remarks:?}");
    assert_eq!(
        (remarks[0].severity, remarks[0].line),
        (Severity::Warning, Some(2))
    );
    let message = &remarks[0].message;
    assert!(
        message.starts_with("10\u{fffd} lost a character") && message.contains('µ'),
        "{message}"
    );
}

const IBS: &str = "[IBIS Ver] 4.2\n[Component] MCU\n[Manufacturer] Acme\n[Pin] signal_name model_name\n\
                   1 PA0 m33\n2 PA1 sel1\n3 VSS GND\n[Model Selector] sel1\nm33 full\nm34 slow\n\
                   [Model] m33\nModel_type I/O\n[Model] m34\nModel_type Output\n[End]\n";

#[test]
fn a_model_file_is_known_by_what_is_in_it() {
    let ModelFile::Ibis(ibis) = ModelFile::read(IBS.as_bytes()).unwrap() else {
        panic!("an IBIS file");
    };
    assert_eq!(ibis.components[0].pins.len(), 3);
    let ModelFile::Spice(library) = ModelFile::read(FILE.as_bytes()).unwrap() else {
        panic!("a SPICE file");
    };
    assert_eq!(library.text(), FILE);
}

#[test]
fn a_mark_preserves_text_encoding_without_hiding_binary_or_ibis_headers() {
    for encoding in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
        let bytes = |text: &str| encoding.encode(&format!("\u{feff}{text}")).unwrap();
        let binary = bytes("<Binary File>");
        assert!(ModelFile::read(&binary).is_err());
        assert!(Library::read(&binary).is_err());
        assert!(ModelFile::read(&bytes(&format!("<Binary File>\n{IBS}"))).is_err());
        assert!(matches!(
            ModelFile::read(&bytes(IBS)),
            Ok(ModelFile::Ibis(_))
        ));
        let original = bytes(FILE);
        let ModelFile::Spice(library) = ModelFile::read(&original).unwrap() else {
            panic!("expected SPICE");
        };
        assert_eq!(library.to_bytes().unwrap(), original);
    }
}

#[test]
fn windows_1252_never_substitutes_a_different_character_for_a_control() {
    assert!(Encoding::Windows1252.encode("\u{80}").is_err());
    assert_eq!(
        Encoding::Windows1252.encode("€\u{81}").unwrap(),
        [0x80, 0x81]
    );
}

#[test]
fn ibis_supply_pins_and_trailing_text_cannot_add_buffers() {
    let text = IBS.replace("[End]", "[Model] GND\n[End]\n[Model] Outside");
    let ibis = Ibis::parse(&text).unwrap();
    assert_eq!(ibis.models.len(), 3);
    assert_eq!(ibis.buffers(&ibis.components[0].pins[2]).count(), 0);
}

#[test]
fn a_model_selector_leads_to_the_buffers_of_a_pin() {
    let ibis = Ibis::parse(IBS).unwrap();
    let buffers = |at: usize| -> Vec<(&str, &str)> {
        let found = ibis.buffers(&ibis.components[0].pins[at]);
        found.map(|m| (&m.name[..], &m.kind[..])).collect()
    };
    assert_eq!(buffers(0), [("m33", "I/O")]);
    assert_eq!(buffers(1), [("m33", "I/O"), ("m34", "Output")]);
    assert_eq!(buffers(2), []);
    let saved = serde_json::to_string(&ibis).unwrap();
    assert_eq!(serde_json::from_str::<Ibis>(&saved).unwrap(), ibis);
}

#[test]
fn a_report_reads_back_from_json() {
    let text = format!("{FILE}.subckt BAD A B params: G=1\nX1 A B NONE\n.ends\n");
    let library = Library::parse(&text).unwrap();
    let mut report = library.report(None).unwrap();
    report.models = library.models().to_vec();
    assert!(report.models.iter().any(|m| m.parent.is_some()));
    assert!(report.models.iter().any(|m| !m.missing.is_empty()));
    assert!(
        report
            .remarks
            .iter()
            .any(|r| r.code == codes::SPICE_MISSING)
    );
    let saved = serde_json::to_string(&report).unwrap();
    assert_eq!(serde_json::from_str::<Report>(&saved).unwrap(), report);
}

#[test]
fn what_is_left_out_beside_a_model_is_said() {
    let library = Library::parse(&format!("{FILE}.temp 85\n.include other.lib\n")).unwrap();
    let remarks = library.report(Some("D1")).unwrap().remarks;
    let left: Vec<&str> = (remarks.iter())
        .filter(|r| r.code == codes::SPICE_LEFT_OUT)
        .flat_map(|r| r.items.iter().map(String::as_str))
        .collect();
    assert_eq!(left, ["other.lib", ".temp 85"]);
}

/// A MOSFET with three pins and a bare `.model`, whose bulk goes to `bulk`.
fn mosfet(bulk: &str) -> (SimModel, Vec<Diagnostic>) {
    let spec = SymbolSpec::from_toml(
        "name = 'Q'\nreference = 'Q'\npins = [\n\
         { numbers = ['1'], name = 'G', kind = 'input' },\n\
         { numbers = ['2'], name = 'D', kind = 'passive' },\n\
         { numbers = ['3'], name = 'S', kind = 'passive' }]",
    )
    .unwrap();
    let simulation = Simulation {
        model: "BSS1".into(),
        text: ".model BSS1 NMOS(LEVEL=3 VTO=1)\n".into(),
        pins: [("B".to_owned(), bulk.to_owned())].into(),
        params: [("VTO".to_owned(), "1.2".to_owned())].into(),
        ..Simulation::default()
    };
    simulation.resolve(&spec).unwrap()
}

#[test]
fn the_bulk_of_a_transistor_with_three_pins_goes_to_its_source() {
    let (model, warnings) = mosfet("3");
    assert_eq!(warnings, []);
    assert_eq!(
        (&model.kind[..], &model.name[..], &model.file[..]),
        ("SUBCKT", "BSS1", "BSS1.ckt")
    );
    let nodes: Vec<_> = model
        .nodes
        .iter()
        .map(|n| (&n.name[..], n.pin.as_deref()))
        .collect();
    assert_eq!(
        nodes,
        [("D", Some("2")), ("G", Some("1")), ("S", Some("3"))]
    );
    let library = Library::parse(&model.text).unwrap();
    assert_eq!(library.check(), []);
    let wrapper = library.model("BSS1").unwrap();
    assert_eq!(wrapper.nodes, ["D", "G", "S"]);
    assert_eq!(model.params, [], "VTO belongs only to the enclosed .model");
    assert!(model.text.contains("M1 D G S S BSS1_M"), "{}", model.text);
    assert!(
        model.text.contains(".model BSS1_M NMOS(LEVEL=3 VTO=1.2)"),
        "{}",
        model.text
    );
}

#[test]
fn an_open_bulk_is_pointed_out() {
    let (model, warnings) = mosfet("");
    assert_eq!(model.kind, "NMOS");
    assert_eq!(model.params, []);
    let codes: Vec<&str> = warnings.iter().map(|w| &w.code[..]).collect();
    assert_eq!(codes, [codes::BULK_OPEN]);
}
