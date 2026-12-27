//! What the command line writes, refuses and returns.

mod fixture;

use fixture::Dir;
use std::path::Path;
use std::process::{Command, Stdio};

const PINS: &str = "pins = [{ numbers = [\"1\"], name = \"A\", kind = \"passive\" }, \
                    { numbers = [\"2\"], name = \"K\", kind = \"passive\" }]\n";

impl Dir {
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(self.0.join(name), bytes).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn has(&self, name: &str) -> bool {
        Path::exists(&self.0.join(name))
    }

    /// A spec `<name>.toml` of a part with a model.
    fn part(&self, name: &str, simulation: &str) {
        let text = format!("name = \"P{name}\"\n{PINS}[simulation]\n{simulation}\n");
        self.write(&format!("{name}.toml"), text);
    }

    /// Runs `schtool`: its exit code, output and messages.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_schtool"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (
            out.status.code().unwrap(),
            text(out.stdout),
            text(out.stderr),
        )
    }
}

const BOTH_LIBRARIES: &[&str] = &[
    "symbol",
    "a.toml",
    "--kicad",
    "P.kicad_sym",
    "--altium",
    "P.SchLib",
];
const VENDOR: &str = "* Vendor\n.model DX D(IS=1e-14 RS=5)\n.model DY D(IS=2e-14)\n";

#[test]
fn a_model_file_that_is_read_stays() {
    let d = Dir::new();
    d.write("DX.mdl", VENDOR);
    d.part("a", "model = \"DX\"\nfile = \"DX.mdl\"");
    let replace = [BOTH_LIBRARIES, &["--replace"]].concat();
    for args in [BOTH_LIBRARIES, &replace] {
        let (code, out, err) = d.run(args);
        assert_eq!(code, 0, "{err}");
        assert!(out.contains("Pa.DX.mdl"), "{out}");
        assert_eq!(d.read("DX.mdl"), VENDOR);
        assert_eq!(
            d.read("Pa.DX.mdl"),
            "* Vendor\n.model DX D(IS=1e-14 RS=5)\n"
        );
        assert!(d.read("P.kicad_sym").contains("\"Pa.DX.mdl\""));
    }
    // The other name can be taken by an input too.
    d.write("Pa.DX.mdl", VENDOR);
    d.part("b", "model = \"DY\"\nfile = \"Pa.DX.mdl\"");
    let (code, _, err) = d.run(&[
        "symbol",
        "a.toml",
        "b.toml",
        "--kicad",
        "Q.kicad_sym",
        "--replace",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("would overwrite"), "{err}");
    assert_eq!(d.read("Pa.DX.mdl"), VENDOR);
    assert!(!d.has("Q.kicad_sym"));
}

#[test]
fn a_symbol_with_its_own_artwork_goes_into_both_libraries() {
    let d = Dir::new();
    d.write(
        "r.json",
        include_str!("../../../examples/symbols/resistor.json"),
    );
    let (code, _, err) = d.run(&[
        "symbol",
        "r.json",
        "--kicad",
        "P.kicad_sym",
        "--altium",
        "P.SchLib",
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    let kicad = kicad_tools::read_symbol_library("", &d.read("P.kicad_sym")).unwrap();
    let altium = std::fs::read(d.0.join("P.SchLib")).unwrap();
    let altium = altium_tools::read_schlib("", &altium).unwrap();
    for read in [kicad, altium] {
        let graphics = &read.symbols[0].graphics;
        assert!(
            matches!(&graphics[..], [g] if matches!(&g.shape,
                ecad_model::geometry::Shape::Polyline { points } if points.len() == 8)),
            "{graphics:?}"
        );
    }
}

#[test]
fn a_part_does_not_change_the_model_of_another() {
    let d = Dir::new();
    for (name, rs) in [("a", 1), ("b", 2)] {
        d.part(
            name,
            &format!("model = \"DZ\"\ntext = \".model DZ D(RS=5)\"\nparams = {{ RS = \"{rs}\" }}"),
        );
    }
    let (code, _, err) = d.run(&[
        "symbol",
        "a.toml",
        "b.toml",
        "--kicad",
        "P.kicad_sym",
        "--replace",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("another part of this run"), "{err}");
    assert!(
        !d.has("DZ.mdl") && !d.has("P.kicad_sym"),
        "nothing half done"
    );

    assert_eq!(d.run(&["symbol", "a.toml", "--kicad", "P.kicad_sym"]).0, 0);
    let library = d.read("P.kicad_sym");
    let (code, _, err) = d.run(&["symbol", "b.toml", "--kicad", "P.kicad_sym"]);
    assert_eq!(code, 1);
    assert!(err.contains("DZ.mdl already exists"), "{err}");
    assert_eq!(d.read("DZ.mdl"), ".model DZ D(RS=1)\n");
    assert_eq!(d.read("P.kicad_sym"), library);

    let (code, out, _) = d.run(&["symbol", "b.toml", "--kicad", "P.kicad_sym", "--replace"]);
    assert_eq!(code, 0);
    assert!(out.contains("model replaced in"), "{out}");
    assert_eq!(d.read("DZ.mdl"), ".model DZ D(RS=2)\n");
}

#[test]
fn nothing_is_written_when_one_library_fails() {
    let d = Dir::new();
    d.write("bad.SchLib", "junk");
    d.write("a.toml", format!("name = \"A\"\n{PINS}"));
    let (code, _, err) = d.run(&[
        "symbol",
        "a.toml",
        "--kicad",
        "P.kicad_sym",
        "--altium",
        "bad.SchLib",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("bad.SchLib"), "{err}");
    assert!(!d.has("P.kicad_sym"));
}

#[test]
fn a_damaged_library_stays_as_it_is() {
    let d = Dir::new();
    d.write("a.toml", format!("name = \"A\"\n{PINS}"));
    d.write("b.toml", format!("name = \"B\"\n{PINS}"));
    assert_eq!(d.run(&["symbol", "a.toml", "--altium", "P.SchLib"]).0, 0);
    let whole = std::fs::read(d.0.join("P.SchLib")).unwrap();
    let cut = &whole[..whole.len() - 512];
    d.write("P.SchLib", cut);
    let (code, _, err) = d.run(&[
        "symbol",
        "b.toml",
        "--kicad",
        "P.kicad_sym",
        "--altium",
        "P.SchLib",
        "--replace",
    ]);
    assert_eq!(code, 1);
    assert!(
        err.contains("P.SchLib: the file is not a readable"),
        "{err}"
    );
    assert_eq!(std::fs::read(d.0.join("P.SchLib")).unwrap(), cut);
    assert!(!d.has("P.kicad_sym"));
}

#[test]
fn what_a_library_does_not_hold_is_said() {
    let d = Dir::new();
    let write = |fields: &str| {
        let head = "name = \"A\"\ndescription = \"one\"\n";
        d.write("a.toml", format!("{head}{fields}\n{PINS}"));
    };
    write("fields = { MPN = \"M1\" }");
    let (code, _, err) = d.run(BOTH_LIBRARIES);
    assert_eq!((code, &*err), (0, ""));
    // Neither a field that KiCad takes for its own, nor one that only the old symbol has.
    write("fields = { description = \"two\" }");
    let (code, _, err) = d.run(&["symbol", "a.toml", "--kicad", "P.kicad_sym", "--replace"]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = err.lines().filter(|l| l.contains("KiCad: ")).collect();
    assert_eq!(lines.len(), 2, "{err}");
    for field in ["\"description\"", "\"MPN\""] {
        assert!(lines.iter().any(|l| l.contains(field)), "{field}: {err}");
    }
    assert!(!d.read("P.kicad_sym").contains("two"));
}

#[test]
fn a_pin_past_the_reach_of_altium_is_said() {
    let d = Dir::new();
    // 8000 rows of 2.54 mm: the pins end 10.16 m above and below the origin.
    let gaps = "\"-\", ".repeat(7999);
    let units = format!("units = [{{ left = [\"1\", {gaps}\"2\"] }}]");
    d.write("a.toml", format!("name = \"A\"\n{PINS}{units}\n"));
    let (code, _, err) = d.run(BOTH_LIBRARIES);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("2 pin(s) moved to 8.3 m from the origin"),
        "{err}"
    );
    assert!(!err.contains("KiCad: "), "{err}");
    // The KiCad file has the places as they are; its reader stops at 2.1 m.
    let text = d.read("P.kicad_sym");
    for place in ["(at -7.62 10160 0)", "(at -7.62 -10160 0)"] {
        assert!(text.contains(place), "{place}");
    }
    let bytes = std::fs::read(d.0.join("P.SchLib")).unwrap();
    let altium = altium_tools::read_schlib("", &bytes).unwrap();
    let pins = altium.symbols[0].pins.iter();
    let places: Vec<i64> = pins.map(|p| p.position.y).collect();
    assert_eq!(places, [32_767 * 254_000, -32_768 * 254_000]);
}

#[test]
fn a_code_page_and_utf_16_are_read() {
    let d = Dir::new();
    d.write("m.lib", b".subckt M A K\nC1 A K 10\xb5\n.ends\n");
    let (code, out, _) = d.run(&["models", "m.lib", "--extract", "M"]);
    assert_eq!((code, &*out), (0, ".subckt M A K\nC1 A K 10µ\n.ends\n"));
    d.part("a", "model = \"M\"\nfile = \"m.lib\"");
    let (code, _, err) = d.run(&["symbol", "a.toml", "--kicad", "P.kicad_sym"]);
    assert!(code == 0 && err.contains("write u"), "{err}");
    assert!(d.read("M.ckt").contains("10µ"));

    for text in ["\u{feff}.model D1 D(IS=1f)\n", ".model D1 D(IS=1f)\n"] {
        let wide = text.encode_utf16().flat_map(u16::to_le_bytes);
        d.write("u.lib", wide.collect::<Vec<_>>());
        let (code, out, err) = d.run(&["models", "u.lib"]);
        assert!(code == 0 && out.contains("D1 (D)"), "{out}{err}");
    }
}

#[test]
fn arguments_and_failures_give_an_exit_code() {
    let d = Dir::new();
    d.write("a.lib", ".model D1 D(IS=1f)\n.model D2 D\n");
    for args in [
        &["models"][..],
        &["models", "--extract", "D1"],
        &["models", "a.lib", "--extract"],
        &["models", "a.lib", "--all"],
        &["symbol"],
        &["symbol", "a.toml"],
        &["symbol", "a.toml", "--kicad"],
    ] {
        let (code, out, err) = d.run(args);
        assert_eq!((code, &*out), (2, ""), "{args:?}");
        assert!(err.contains("usage"), "{args:?}: {err}");
    }
    let (code, out, _) = d.run(&["models", "--extract", "D2", "a.lib"]);
    assert_eq!((code, &*out), (0, ".model D2 D\n"));

    let (code, out, err) = d.run(&["models", "missing model.lib", "a.lib"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("D1 (D)") && err.contains("missing model.lib"),
        "{out}{err}"
    );

    d.write(
        "enc.lib",
        ".subckt E 1 2\n$CDNENCSTART\nabc\n$CDNENCFINISH\n.ends\n",
    );
    let (code, out, err) = d.run(&["models", "enc.lib", "--extract", "E"]);
    assert_eq!((code, &*out), (1, ""));
    assert!(err.contains("encrypted"), "{err}");
    // It keeps no other file from being listed.
    let (code, out, err) = d.run(&["models", "enc.lib", "a.lib"]);
    assert!(code == 1 && err.contains("enc.lib: line 2: "), "{err}");
    assert!(
        out.starts_with("a.lib: ") && !out.contains("SUBCKT"),
        "{out}"
    );

    let json = "{\"name\":\"D2\",\"pins\":[{\"numbers\":[\"1\"],\"kind\":\"input\"}]}";
    d.write("up.JSON", json);
    let (code, _, err) = d.run(&["symbol", "up.JSON", "--kicad", "B.kicad_sym"]);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_closed_pipe_ends_quietly() {
    let d = Dir::new();
    // More than a pipe holds.
    let many = ".model D D(IS=1f)\n".repeat(5000);
    d.write("big.lib", many);
    let mut child = Command::new(env!("CARGO_BIN_EXE_schtool"))
        .args(["models", "big.lib"])
        .current_dir(&d.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert!(out.stderr.is_empty(), "{:?}", String::from_utf8(out.stderr));
}

/// Two files, of which `top.lib` includes the other one in a folder below.
fn vendor_files(d: &Dir) {
    let core = d.0.join("sub");
    std::fs::create_dir(&core).unwrap();
    std::fs::write(core.join("core.lib"), ".model DX D(IS=1f)\n").unwrap();
    d.write(
        "top.lib",
        ".include sub\\core.lib\n.subckt W A K\nD1 A K DX\n.ends\n",
    );
}

#[test]
fn files_that_a_model_file_includes_are_read_from_its_folder() {
    let d = Dir::new();
    vendor_files(&d);
    let (code, out, err) = d.run(&["models", "top.lib", "--extract", "W", "--strict"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(".model DX D(IS=1f)"), "{out}");
    d.part("Pa", "model = 'W'\nfile = 'top.lib'");
    let (code, _, err) = d.run(&["symbol", "Pa.toml", "--kicad", "P.kicad_sym"]);
    assert_eq!(code, 0, "{err}");
    assert!(d.read("W.ckt").contains(".model DX"));
}

#[test]
fn models_are_listed_as_data() {
    let d = Dir::new();
    d.write("good.lib", ".model DX D(IS=1f)\n");
    d.write("bad.lib", ".subckt W A K\nX1 A K NONE\n.ends\n");
    d.write(
        "part.ibs",
        "[IBIS Ver] 4.2\n[Component] MCU\n[Pin] signal_name model_name\n1 PA0 m33\n[Model] m33\n\
         Model_type I/O\n[End]\n",
    );
    let (code, out, _) = d.run(&["models", "part.ibs", "good.lib"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("MCU: 1 pins") && out.contains("1 PA0: m33 (I/O)"),
        "{out}"
    );
    assert!(out.contains("DX (D): A K"), "{out}");

    let (code, out, _) = d.run(&[
        "models", "good.lib", "bad.lib", "part.ibs", "none.lib", "--json",
    ]);
    assert_eq!(code, 1);
    let all: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(all[0]["file"], "good.lib");
    assert_eq!(all[0]["format"], "spice");
    assert_eq!(all[0]["report"]["models"][0]["name"], "DX");
    assert_eq!(all[1]["report"]["remarks"][0]["severity"], "error");
    assert_eq!(
        all[1]["report"]["remarks"][0]["code"],
        "spice.model.missing"
    );
    assert_eq!(all[2]["format"], "ibis");
    assert_eq!(all[2]["ibis"]["components"][0]["pins"][0]["name"], "PA0");
    assert!(
        all[3]["error"].is_string() && all[3].get("format").is_none(),
        "{out}"
    );
}

#[test]
fn a_model_that_does_not_simulate_fails_a_strict_run() {
    let d = Dir::new();
    d.write("bad.lib", ".subckt W A K\nX1 A K NONE\n.ends\n");
    d.write("odd.lib", ".subckt W A K\nC1 A K 10µ\n.ends\n");
    let (code, out, _) = d.run(&["models", "bad.lib"]);
    assert_eq!(code, 0);
    assert!(out.contains("error, line 1: W uses NONE"), "{out}");
    let (code, _, err) = d.run(&["models", "bad.lib", "--strict"]);
    assert!(code == 1 && err.contains("do not simulate"), "{err}");
    let (code, out, _) = d.run(&["models", "odd.lib", "--strict"]);
    assert!(code == 0 && out.contains("warning, line 2"), "{out}");
}

#[test]
fn a_symbol_names_its_model_from_the_project() {
    let d = Dir::new();
    let stored = |library: &str| {
        let text = d.read(library);
        let key = "\"Sim.Library\" \"";
        let from = text.find(key).unwrap() + key.len();
        text[from..].split('"').next().unwrap().to_owned()
    };
    for folder in ["demo", "demo/lib", "scripts"] {
        std::fs::create_dir(d.0.join(folder)).unwrap();
    }
    d.write("demo/demo.kicad_pro", "{}");
    d.part("a", "model = 'DX'\ntext = '.model DX D(IS=1f)'");
    let library = "demo/lib/A.kicad_sym";
    let whole = std::path::absolute(d.0.join(library)).unwrap();
    let runs: &[(&[&str], &str)] = &[
        (
            &["symbol", "a.toml", "--kicad", whole.to_str().unwrap()],
            "lib/DX.mdl",
        ),
        (
            &["symbol", "a.toml", "--kicad", library, "--replace"],
            "lib/DX.mdl",
        ),
        (
            &[
                "symbol",
                "a.toml",
                "--kicad",
                "scripts/../demo/lib/A.kicad_sym",
                "--replace",
            ],
            "lib/DX.mdl",
        ),
        (
            &[
                "symbol",
                "a.toml",
                "--kicad",
                library,
                "--project",
                "scripts",
                "--replace",
            ],
            "../demo/lib/DX.mdl",
        ),
    ];
    for &(args, expected) in runs {
        let (code, _, err) = d.run(args);
        assert_eq!(code, 0, "{args:?}: {err}");
        assert_eq!(stored(library), expected, "{args:?}");
    }
    // Without a project, from the current folder.
    let (code, _, err) = d.run(&["symbol", "a.toml", "--kicad", "scripts/B.kicad_sym"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(stored("scripts/B.kicad_sym"), "scripts/DX.mdl");
}
