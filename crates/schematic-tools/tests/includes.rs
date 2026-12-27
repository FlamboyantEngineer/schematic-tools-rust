//! Model files that include others.

use std::collections::BTreeMap;

use schematic_tools::codes;
use schematic_tools::simulation::Simulation;
use schematic_tools::spice::Library;

const TOP: &str = "* Top\n.include \"sub/core.lib\"\n.subckt A P N\nX1 P N CORE\n.ends\n";
const CORE: &str = ".lib 'more.lib' tt\n.subckt CORE P N\nM1 P N N N MX\n.ends\n";
const MORE: &str = ".lib tt\n.model MX NMOS(LEVEL=1)\n.endl\n.lib ff\n.model MF NMOS\n.endl\n";

/// Files by name.
type Files = BTreeMap<&'static str, String>;

fn files(of: &[(&'static str, &str)]) -> Files {
    of.iter()
        .map(|(name, text)| (*name, (*text).to_owned()))
        .collect()
}

fn read(top: &str, files: &Files) -> Result<Library, String> {
    let mut open = |name: &str| files.get(name).map(|text| text.clone().into_bytes());
    Library::read_with(top.as_bytes(), &mut open).map_err(|e| e.to_string())
}

#[test]
fn a_model_finds_what_it_needs_in_included_files() {
    let all = files(&[("sub/core.lib", CORE), ("sub/more.lib", MORE)]);
    let library = read(TOP, &all).unwrap();
    assert_eq!(library.includes(), Vec::<String>::new());
    let text = library.extract("A").unwrap();
    assert!(
        text.contains(".subckt CORE") && text.contains(".model MX"),
        "{text}"
    );
    assert!(library.model("MF").is_none(), "another section");
    assert_eq!(library.check(), []);

    let mut simulation = Simulation {
        model: "A".to_owned(),
        ..Simulation::default()
    };
    let mut open = |name: &str| all.get(name).map(|text| text.clone().into_bytes());
    simulation.take_in(TOP.as_bytes(), &mut open).unwrap();
    assert_eq!(simulation.text, text);
}

#[test]
fn a_file_that_is_not_given_stays_an_include_and_is_named() {
    let library = read(TOP, &Files::new()).unwrap();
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
    let all = files(&[("base.lib", base), ("a.lib", part), ("b.lib", part)]);
    let library = read(".include a.lib\n.include b.lib\n", &all).unwrap();
    assert_eq!(library.models().len(), 1);
    assert_eq!(library.check(), []);
}

#[test]
fn files_that_include_each_other_and_missing_sections_end_with_an_error() {
    let ring = files(&[("a.lib", ".include b.lib\n"), ("b.lib", ".include a.lib\n")]);
    let error = read(".include a.lib\n", &ring).unwrap_err();
    assert!(error.contains("a.lib includes itself"), "{error}");
    let error = read(".lib more.lib ss\n", &files(&[("more.lib", MORE)])).unwrap_err();
    assert!(error.contains("no library section ss"), "{error}");
    let deep: Vec<String> = (0..40).map(|n| format!("{n}.lib")).collect();
    let mut open = |name: &str| {
        let at = deep.iter().position(|d| d == name)?;
        Some(format!(".include {}\n", deep.get(at + 1)?).into_bytes())
    };
    let error = Library::read_with(b".include 0.lib\n", &mut open).unwrap_err();
    assert!(error.to_string().contains("deep"), "{error}");
}
