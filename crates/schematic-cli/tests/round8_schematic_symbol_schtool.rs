//! What the command line writes, refuses and returns.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PINS: &str = "pins = [{ numbers = [\"1\"], name = \"A\", kind = \"passive\" }, \
                    { numbers = [\"2\"], name = \"K\", kind = \"passive\" }]\n";

/// An empty directory, gone after the test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("schtool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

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
    fn run(&self, args: &str) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_schtool"))
            .args(args.split_whitespace())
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

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const VENDOR: &str = "* Vendor\n.model DX D(IS=1e-14 RS=5)\n.model DY D(IS=2e-14)\n";

#[test]
fn a_model_file_that_is_read_stays() {
    let d = Dir::new("vendor");
    d.write("DX.mdl", VENDOR);
    d.part("a", "model = \"DX\"\nfile = \"DX.mdl\"");
    for args in [
        "symbol a.toml --kicad P.kicad_sym --altium P.SchLib",
        "symbol a.toml --kicad P.kicad_sym --altium P.SchLib --replace",
    ] {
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
    let (code, _, err) = d.run("symbol a.toml b.toml --kicad Q.kicad_sym --replace");
    assert_eq!(code, 1);
    assert!(err.contains("would overwrite"), "{err}");
    assert_eq!(d.read("Pa.DX.mdl"), VENDOR);
    assert!(!d.has("Q.kicad_sym"));
}

#[test]
fn a_part_does_not_change_the_model_of_another() {
    let d = Dir::new("two");
    for (name, rs) in [("a", 1), ("b", 2)] {
        d.part(
            name,
            &format!("model = \"DZ\"\ntext = \".model DZ D(RS=5)\"\nparams = {{ RS = \"{rs}\" }}"),
        );
    }
    let (code, _, err) = d.run("symbol a.toml b.toml --kicad P.kicad_sym --replace");
    assert_eq!(code, 1);
    assert!(err.contains("another part of this run"), "{err}");
    assert!(
        !d.has("DZ.mdl") && !d.has("P.kicad_sym"),
        "nothing half done"
    );

    assert_eq!(d.run("symbol a.toml --kicad P.kicad_sym").0, 0);
    let library = d.read("P.kicad_sym");
    let (code, _, err) = d.run("symbol b.toml --kicad P.kicad_sym");
    assert_eq!(code, 1);
    assert!(err.contains("DZ.mdl already exists"), "{err}");
    assert_eq!(d.read("DZ.mdl"), ".model DZ D(RS=1)\n");
    assert_eq!(d.read("P.kicad_sym"), library);

    let (code, out, _) = d.run("symbol b.toml --kicad P.kicad_sym --replace");
    assert_eq!(code, 0);
    assert!(out.contains("model replaced in"), "{out}");
    assert_eq!(d.read("DZ.mdl"), ".model DZ D(RS=2)\n");
}

#[test]
fn nothing_is_written_when_one_library_fails() {
    let d = Dir::new("junk");
    d.write("bad.SchLib", "junk");
    d.write("a.toml", format!("name = \"A\"\n{PINS}"));
    let (code, _, err) = d.run("symbol a.toml --kicad P.kicad_sym --altium bad.SchLib");
    assert_eq!(code, 1);
    assert!(err.contains("bad.SchLib"), "{err}");
    assert!(!d.has("P.kicad_sym"));
}

#[test]
fn a_code_page_and_utf_16_are_read() {
    let d = Dir::new("text");
    d.write("m.lib", b".subckt M A K\nC1 A K 10\xb5\n.ends\n");
    let (code, out, _) = d.run("models m.lib --extract M");
    assert_eq!((code, &*out), (0, ".subckt M A K\nC1 A K 10µ\n.ends\n"));
    d.part("a", "model = \"M\"\nfile = \"m.lib\"");
    let (code, _, err) = d.run("symbol a.toml --kicad P.kicad_sym");
    assert!(code == 0 && err.contains("write u"), "{err}");
    assert!(d.read("M.ckt").contains("10µ"));

    for text in ["\u{feff}.model D1 D(IS=1f)\n", ".model D1 D(IS=1f)\n"] {
        let wide = text.encode_utf16().flat_map(u16::to_le_bytes);
        d.write("u.lib", wide.collect::<Vec<_>>());
        let (code, out, err) = d.run("models u.lib");
        assert!(code == 0 && out.contains("D1 (D)"), "{out}{err}");
    }
}

#[test]
fn arguments_and_failures_give_an_exit_code() {
    let d = Dir::new("arguments");
    d.write("a.lib", ".model D1 D(IS=1f)\n.model D2 D\n");
    for args in [
        "models",
        "models --extract D1",
        "models a.lib --extract",
        "models a.lib --all",
        "symbol",
        "symbol a.toml",
        "symbol a.toml --kicad",
    ] {
        let (code, out, err) = d.run(args);
        assert_eq!((code, &*out), (2, ""), "{args}");
        assert!(err.contains("usage"), "{args}: {err}");
    }
    let (code, out, _) = d.run("models --extract D2 a.lib");
    assert_eq!((code, &*out), (0, ".model D2 D\n"));

    let (code, out, err) = d.run("models none.lib a.lib");
    assert_eq!(code, 1);
    assert!(
        out.contains("D1 (D)") && err.contains("none.lib"),
        "{out}{err}"
    );

    d.write(
        "enc.lib",
        ".subckt E 1 2\n$CDNENCSTART\nabc\n$CDNENCFINISH\n.ends\n",
    );
    let (code, out, err) = d.run("models enc.lib --extract E");
    assert_eq!((code, &*out), (1, ""));
    assert!(err.contains("encrypted"), "{err}");

    let json = "{\"name\":\"D2\",\"pins\":[{\"numbers\":[\"1\"],\"kind\":\"input\"}]}";
    d.write("up.JSON", json);
    let (code, _, err) = d.run("symbol up.JSON --kicad B.kicad_sym");
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_closed_pipe_ends_quietly() {
    let d = Dir::new("pipe");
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
