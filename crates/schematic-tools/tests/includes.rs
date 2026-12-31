//! Model files that include others.

use schematic_tools::simulation::Simulation;
use schematic_tools::spice::{Encoding, Library};
use schematic_tools::{Error, codes};

const TOP: &str = "* Top\n.include \"sub/core.lib\"\n.subckt A P N\nX1 P N CORE\n.ends\n";
const CORE: &str = ".lib 'more.lib' tt\n.subckt CORE P N\nM1 P N N N MX\n.ends\n";
const MORE: &str = ".lib tt\n.model MX NMOS(LEVEL=1)\n.endl\n.lib ff\n.model MF NMOS\n.endl\n";

fn files(sources: &[(&str, &str)]) -> impl FnMut(&str) -> Option<Vec<u8>> {
    move |name| {
        sources
            .iter()
            .find(|(path, _)| *path == name)
            .map(|(_, text)| text.as_bytes().to_vec())
    }
}

fn read(top: &str, sources: &[(&str, &str)]) -> Result<Library, String> {
    Library::read_with(top.as_bytes(), &mut files(sources)).map_err(|e| e.to_string())
}

#[track_caller]
fn take_in(model: &str, top: &str, sources: &[(&str, &str)]) -> String {
    let mut simulation = Simulation {
        model: model.to_owned(),
        ..Simulation::default()
    };
    simulation
        .take_in(top.as_bytes(), &mut files(sources))
        .unwrap();
    simulation.text
}

#[test]
fn opening_without_includes_preserves_the_source_and_diagnostics() {
    for encoding in [
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Windows1252,
    ] {
        for mark in ["", "\u{feff}"] {
            if encoding == Encoding::Windows1252 && !mark.is_empty() {
                continue;
            }
            let text = format!("{mark}* Café\r\n.subckt X A K\r\nC1 A K 10µ\r\n.ends\r\n");
            let bytes = encoding.encode(&text).unwrap();
            let plain = Library::read(&bytes).unwrap();
            let library = Library::read_with(&bytes, &mut |_| None).unwrap();
            assert_eq!(library.encoding(), encoding);
            assert_eq!(library.to_bytes().unwrap(), bytes);
            assert_eq!(library.text(), text);
            assert_eq!(library.report(None).unwrap(), plain.report(None).unwrap());
        }
    }
}

#[test]
fn nested_files_are_decoded_independently_and_joined_as_utf8() {
    let top = "\u{feff}* Top\r\n.InClUdE core.lib\r\n";
    let core = "* Café\r.INC more.lib\r";
    let model = ".model DX D(IS=1µ)";
    let mut open = |path: &str| match path {
        "core.lib" => Some(Encoding::Windows1252.encode(core).unwrap()),
        "more.lib" => Some(Encoding::Utf16Be.encode(model).unwrap()),
        _ => None,
    };
    let bytes = Encoding::Utf16Le.encode(top).unwrap();
    let library = Library::read_with(&bytes, &mut open).unwrap();
    let expected = format!("* Top\n* Café\n{model}\n");
    assert_eq!(library.encoding(), Encoding::Utf8);
    assert_eq!(library.to_bytes().unwrap(), expected.as_bytes());
    assert_eq!(library.model("DX").unwrap().params[0].1, "1µ");
}

#[test]
fn damaged_marked_text_is_recovered_but_binary_text_is_rejected() {
    let mut bytes = Encoding::Utf16Le.encode("\u{feff}.model DX D\n* ").unwrap();
    bytes.push(b'x');
    let library = Library::read_with(&bytes, &mut |_| None).unwrap();
    assert_eq!(library.text(), ".model DX D\n* \u{fffd}");
    assert!(library.model("DX").is_some());
    let binary = "\u{feff}<Binary File>".as_bytes();
    assert!(Library::read_with(binary, &mut |_| None).is_err());
}

#[test]
fn a_binary_header_cannot_hide_before_a_selected_section() {
    let text = "\u{feff}<Binary File>\n.lib tt\n.model DX D\n.endl\n";
    for top in ["* top\n.include other.lib\n", ".lib other.lib tt\n"] {
        let error = Library::read_with(top.as_bytes(), &mut |_| {
            Some(Encoding::Utf16Be.encode(text).unwrap())
        })
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("binary") && error.contains("other.lib"),
            "{error}"
        );
    }
}

#[test]
fn quoted_paths_and_hspice_section_comments_survive_expansion() {
    let top = ".include \"vendor; rev $2.lib\" ; ignore\n.lib corners tt\n";
    let part = ".lib tt $typical\n.model CT D\n.endl\n.lib ff\n.model CF D\n.endl\n";
    let all = [("vendor; rev $2.lib", ".model DX D"), ("corners", part)];
    let plain = Library::parse(top).unwrap();
    assert_eq!(plain.includes(), ["vendor; rev $2.lib", "corners"]);
    let expanded = read(top, &all).unwrap();
    assert_eq!(expanded.text(), ".model DX D\n.model CT D\n");
    assert_eq!(expanded.includes(), [] as [String; 0]);
}

#[test]
fn continued_includes_select_only_the_requested_section() {
    let top = ".include\r\n* vendor\r\n+ \"sub/core file.lib\"\r\n";
    let core = ".lib corners.lib\n\n+ tt\n";
    let sections =
        ".lib\n+ tt $typical\n.model DX D\n+ IS=1f\n.endl\n+ tt\n.lib ff\n.model DX D\n.endl\n";
    let sources = [("sub/core file.lib", core), ("sub/corners.lib", sections)];
    let parsed = Library::parse(top).unwrap();
    assert_eq!(parsed.includes(), ["sub/core file.lib"]);
    let library = parsed.with_includes(&mut files(&sources)).unwrap();
    assert_eq!(library.text(), ".model DX D\n+ IS=1f\n");
    assert_eq!(library.check(), []);
    assert_eq!(take_in("DX", top, &sources), library.text());

    let unread = read(top, &sources[..1]).unwrap();
    assert_eq!(unread.text(), core);
    assert_eq!(unread.includes(), ["corners.lib"]);
    assert!(
        unread
            .check()
            .iter()
            .any(|r| r.code == codes::SPICE_INCLUDE)
    );
}

#[test]
fn a_comment_in_a_selected_section_does_not_become_a_node() {
    let top = ".lib corners tt\n.subckt A P $G_DGND\nX1 P $G_DGND CORE\n.ends\n";
    let section = ".lib tt $typical\n.subckt CORE P N $ports\nR1 P N 1\n.ends\n.EnDl; done\n";
    let all = [("corners", section)];
    let library = read(top, &all).unwrap();
    assert_eq!(library.model("A").unwrap().nodes, ["P", "$G_DGND"]);
    assert_eq!(library.model("CORE").unwrap().nodes, ["P", "N"]);
    assert!(library.text().contains("CORE P N $ ports"));
    assert_eq!(library.check(), []);
    let extracted = Library::parse(section).unwrap().extract("CORE").unwrap();
    assert_eq!(library.extract("CORE").unwrap(), extracted);
}

fn assert_encrypted_model(library: &Library, line: usize, source: &str) {
    assert_eq!(library.model("D").unwrap().nodes, ["A", "K"], "{source}");
    let expected = Error::Encrypted { line };
    assert_eq!(library.report(None).unwrap_err(), expected, "{source}");
    assert_eq!(library.extract("D").unwrap_err(), expected, "{source}");
    assert_eq!(library.extract("absent").unwrap_err(), expected, "{source}");
    assert_eq!(library.check()[0].code, codes::SPICE_ENCRYPTED, "{source}");
}

#[test]
fn expanding_a_section_preserves_encryption_markers() {
    for (body, line) in [
        (".subckt D A K\n  $CDNENCSTART_ADV2", 2),
        (".subckt D A K\nR1 A K 1 $CdnEncStart", 2),
        (".subckt D A K $CDNENCSTART_ADV2", 1),
    ] {
        let section = format!(".lib tt\n{body}\n.ends\n.endl\n");
        let library = read(".lib corners tt\n", &[("corners", &section)]).unwrap();
        assert_encrypted_model(&library, line, body);
    }
}

#[test]
fn active_directives_keep_their_markers_even_when_replaced() {
    let model = ".subckt D A K\n.ends\n";
    for (top, line) in [
        (".include part.lib $CDNENCSTART\n", 1),
        (".include\r+ part.lib $CDNENCSTART\r", 1),
        (".include\n* LTspice encrypted\n+ part.lib\n", 1),
        (
            ".include part.lib\n.include part.lib ; LTspice encrypted\n",
            3,
        ),
    ] {
        let library = read(top, &[("part.lib", model)]).unwrap();
        assert_eq!(library.includes(), [] as [String; 0]);
        assert_encrypted_model(&library, line, top);
    }
    for (header, end, line) in [
        (".lib tt $CDNENCSTART_ADV2", ".endl", 1),
        (".lib\n+ tt $CDNENCSTART_ADV2", ".endl", 1),
        (".lib tt", ".endl\n+ tt ; LTspice encrypted", 3),
        (".lib tt", ".endl tt ; LTspice encrypted", 3),
    ] {
        let section = format!("{header}\n{model}{end}\n.lib ff\n{model}.endl\n");
        let sources = [("corners", section.as_str())];
        let library = read(".lib corners tt\n", &sources).unwrap();
        assert_encrypted_model(&library, line, &section);
        let other = read(".lib corners ff\n", &sources).unwrap();
        assert_eq!(other.text(), model);
        assert_eq!(other.check(), []);
    }
}

#[test]
fn a_model_finds_what_it_needs_in_included_files() {
    let all = [("sub/core.lib", CORE), ("sub/more.lib", MORE)];
    let library = read(TOP, &all).unwrap();
    assert_eq!(library.includes(), [] as [String; 0]);
    let text = library.extract("A").unwrap();
    assert!(
        text.contains(".subckt CORE") && text.contains(".model MX"),
        "{text}"
    );
    assert!(library.model("MF").is_none(), "another section");
    assert_eq!(library.check(), []);

    assert_eq!(take_in("A", TOP, &all), text);
}

#[test]
fn a_file_that_is_not_given_stays_an_include_and_is_named() {
    let library = read(TOP, &[]).unwrap();
    assert_eq!(library.includes(), ["sub/core.lib"]);
    let notes = library.check();
    assert!(
        notes.iter().any(|n| n.code == codes::SPICE_INCLUDE),
        "{notes:?}"
    );
    let mut simulation = Simulation {
        model: "A".to_owned(),
        ..Simulation::default()
    };
    let error = simulation
        .take_in(TOP.as_bytes(), &mut |_| None)
        .unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("CORE") && error.contains("sub/core.lib"),
        "{error}"
    );
    assert_eq!(simulation.text, "");
}

#[test]
fn a_file_that_two_others_include_comes_in_once() {
    let base = ".model DX D(IS=1f)\n";
    let part = ".include base.lib\n";
    let all = [("base.lib", base), ("a.lib", part), ("b.lib", part)];
    let library = read(".include a.lib\n.include b.lib\n", &all).unwrap();
    assert_eq!(library.models().len(), 1);
    assert_eq!(library.check(), []);
}

#[test]
fn files_that_include_each_other_and_missing_sections_end_with_an_error() {
    let ring = [("a.lib", ".include b.lib\n"), ("b.lib", ".include a.lib\n")];
    let error = read(".include a.lib\n", &ring).unwrap_err();
    assert!(error.contains("a.lib includes itself"), "{error}");
    let error = read(".lib more.lib ss\n", &[("more.lib", MORE)]).unwrap_err();
    assert!(error.contains("no library section ss"), "{error}");
    let deep: Vec<String> = (0..40).map(|n| format!("{n}.lib")).collect();
    let mut open = |name: &str| {
        let at = deep.iter().position(|d| d == name)?;
        Some(format!(".include {}\n", deep.get(at + 1)?).into_bytes())
    };
    let error = Library::read_with(b".include 0.lib\n", &mut open).unwrap_err();
    assert!(error.to_string().contains("deep"), "{error}");
}
