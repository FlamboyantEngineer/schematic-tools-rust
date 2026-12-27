//! Reading of SPICE files: names, encodings, sections, and lines that are none.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ecad_model::Severity;
use schematic_tools::decode_text;
use schematic_tools::simulation::Simulation;
use schematic_tools::spice::{Encoding, Library, MAX_NESTING};
use schematic_tools::symbol::SymbolSpec;

fn lib(text: &str) -> Library {
    Library::parse(text).unwrap()
}

fn missing(text: &str, model: &str) -> Vec<String> {
    lib(text).model(model).unwrap().missing.clone()
}

#[test]
fn a_dollar_with_a_name_is_a_node() {
    let text = "\
.subckt TOP a b
X_U1 $N_0001 b LOAD $ the load
R1 a $N_0001 1k
.ends
.subckt LOAD a b
R1 a b 1
.ends
.subckt INV A Y $G_DPWR
+ $G_DGND
R1 A Y 1
.ends
";
    let l = lib(text);
    assert!(l.extract("TOP").unwrap().contains(".subckt LOAD"));
    let inv = l.model("INV").unwrap();
    assert_eq!(inv.nodes, ["A", "Y", "$G_DPWR", "$G_DGND"]);
    assert_eq!(l.check(), []);
    let other = text.replace("LOAD $ the", "LOAD2 $ the");
    assert_eq!(missing(&other, "TOP"), ["LOAD2"]);
}

#[test]
fn a_dollar_comment_without_a_blank_in_hspice() {
    // In a file without sections the note after an instance is still told from its model.
    let body = "\
.subckt TOP a b
$first part
X1 a b LOAD $note
.ends
.subckt LOAD a b $ports
R1 a b 1
.ends
";
    let l = lib(&body.replace(" $ports", ""));
    assert_eq!(l.check(), []);
    assert!(l.extract("TOP").unwrap().contains(".subckt LOAD"));

    let l = lib(&format!(".lib tt\n{body}.endl tt\n"));
    assert_eq!(l.model("LOAD").unwrap().nodes, ["a", "b"]);
    // What is taken out has no sections, so its comments get the blank other tools need.
    let part = l.extract("TOP").unwrap();
    assert!(part.contains(".subckt LOAD a b $ ports\n"), "{part}");
    assert_eq!(lib(&part).check(), []);
    assert_eq!(lib(&part).model("LOAD").unwrap().nodes, ["a", "b"]);
}

#[test]
fn models_of_passive_and_xspice_devices_go_along() {
    let text = "\
.subckt M d s
R1 d s RT 1k
C1 d s 1p CT IC=0
L1 d s LT
K1 L1 L2 0.9 CORE
O1 d 0 s 0 LINE
A1 [d s] s amod
.ends
.model RT RES(TC1=1m)
.model CT CAP(VC1=1)
.model LT IND(L=1u)
.model CORE CORE(MS=1)
.model LINE LTRA(R=1)
.model amod gain(gain=2)
.model OTHER D(IS=1)
";
    let part = lib(text).extract("M").unwrap();
    for name in ["RT", "CT", "LT", "CORE", "LINE", "amod"] {
        assert!(
            part.contains(&format!(".model {name} ")),
            "{name} in\n{part}"
        );
    }
    assert!(!part.contains("OTHER"), "{part}");
    let without = text.split_inclusive(".ends\n").next().unwrap();
    assert_eq!(
        missing(without, "M"),
        ["RT", "CT", "LT", "CORE", "LINE", "amod"]
    );
}

#[test]
fn values_of_passive_devices_are_no_models() {
    let text = "\
.param shared=1
.subckt M d s Rval=5
R1 d s Rval
R2 d s shared
R3 d s -1k
R4 d s {Rval}
R5 d s 1k noiseless
R6 d s 'Rval*2'
R7 d s 1k TC=1m,2m
C1 d s 10p
C2 d s Q={V(d)}
L1 d s 1u IC=0
K1 L1 L2 0.9
K2 L1 L2 {k}
A1 d s 0 0 0 0 q 0 AND Vhigh=5
B1 d s V=1
.ends
";
    assert_eq!(missing(text, "M"), [""; 0]);
}

#[test]
fn the_nearest_model_of_a_name_is_the_one_used() {
    let text = "\
.model DX D(IS=1)
.subckt A 1 2
.model DI D(IS=1)
.model DX D(IS=2)
.subckt B 1 2
.subckt C 1 2
D1 1 2 DI
D2 1 2 DX
.ends
X1 1 2 C
.ends
X1 1 2 B
.ends
";
    let l = lib(text);
    let missing: Vec<&String> = l.models().iter().flat_map(|m| &m.missing).collect();
    assert_eq!(missing, [""; 0]);
    // Only its own DX goes along.
    let part = l.extract("A").unwrap();
    assert!(part.starts_with(".subckt A"), "{part}");
}

#[test]
fn parameters_of_another_section_stay_out() {
    let text = "\
.param all=1
.lib tt
.param vt=1
.model NM D(IS=1 N=vt)
.model ONE D(IS=1 N=vt)
.endl tt
.lib ff
.param vt=2
.model NM D(IS=2 N=vt)
.endl ff
.subckt TOP a b
D1 a b ONE
.ends
.subckt BOTH a b
D1 a b NM
.ends
";
    let l = lib(text);
    let want = ".param all=1\n.param vt=1\n.model ONE D(IS=1 N=vt)\n";
    assert_eq!(l.extract("ONE").unwrap(), want);
    assert_eq!(
        l.extract("TOP").unwrap(),
        format!("{want}.subckt TOP a b\nD1 a b ONE\n.ends\n")
    );
    for name in ["NM", "BOTH"] {
        let e = l.extract(name).unwrap_err().to_string();
        assert!(
            e.contains("NM is defined more than once") && e.contains("tt, ff"),
            "{e}"
        );
    }
    let spec = "\
name = \"A\"
pins = [
    { numbers = [\"1\"], name = \"A\", kind = \"passive\" },
    { numbers = [\"2\"], name = \"K\", kind = \"passive\" },
]
";
    let simulation = Simulation {
        model: "NM".into(),
        text: text.into(),
        ..Simulation::default()
    };
    let spec = SymbolSpec::from_toml(spec).unwrap();
    assert!(simulation.resolve(&spec).is_err());
}

#[test]
fn a_parameter_that_only_another_section_has_is_named() {
    let text = "\
.lib tt
.param vt=1
.lib 'models.lib' core
.endl
.lib core
.model NM D(IS=1 N='vt+1')
.model OWN D(IS=1 N=2)
.endl
";
    let l = lib(text);
    let e = l.extract("NM").unwrap_err().to_string();
    assert!(e.contains("needs vt") && e.contains("section tt"), "{e}");
    assert_eq!(l.extract("OWN").unwrap(), ".model OWN D(IS=1 N=2)\n");
}

#[test]
fn an_encrypted_model_is_not_taken_out() {
    let l = lib(".subckt A 1 2\n$CDNENCSTART\nabcd\n$CDNENCFINISH\n.ends\n");
    let e = l.extract("A").unwrap_err().to_string();
    assert!(e.contains("encrypted"), "{e}");
}

#[test]
fn a_line_that_starts_with_an_equals_sign_does_not_panic() {
    for text in [
        ".SUBCKT E\n=\n.ENDS",
        ".SUBCKT E a b\nR1 a b 1k\n = 5\n.ENDS\n",
        ".SUBCKT E a b\n+\n=1\nD1 a b DX\n.ENDS\n.model DX D(IS=1)\n",
        "= 1\n.model E D(IS=1)\n",
        ".SUBCKT E a b\n=====================\nR1 a b 1k\n.ENDS\n",
        ".SUBCKT E a b\n.ENDS\nX1 1 2 E\n=\n",
        ".SUBCKT E =\n.ENDS\nX1 =\nX =\n",
    ] {
        let l = lib(text);
        assert!(l.model("E").is_some(), "{text}");
        l.check();
        l.extract("E").unwrap();
        l.clone().rename("E", "NEW").unwrap();
        let mut changed = l;
        let _ = changed.set_param("E", "a", "1");
    }
}

#[test]
fn bytes_of_any_encoding_stay() {
    let latin = b"* \xa9 1999 Example \x80\x81\r\n.subckt M A K\r\nC1 A K 10\xb5\r\n.ends\r\n";
    let mut l = Library::read(latin).unwrap();
    assert_eq!(l.encoding(), Encoding::Windows1252);
    assert!(l.text().starts_with("* © 1999 Example €"));
    assert!(l.extract("M").unwrap().contains("C1 A K 10µ\n"));
    assert_eq!(l.to_bytes().unwrap(), latin);
    l.set_param("M", "R", "5").unwrap();
    let mut want = latin.to_vec();
    let at = want.windows(3).position(|w| w == b"A K").unwrap() + 3;
    want.splice(at..at, *b"\r\n+ R=5");
    assert_eq!(l.to_bytes().unwrap(), want);
    // Windows-1252 has no ohm sign.
    l.set_param("M", "R", "5Ω").unwrap();
    assert!(l.to_bytes().is_err());

    let text = "\u{feff}.model DX D(IS=1µ)\r\n";
    let wide = |f: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(f).collect::<Vec<u8>>();
    for (bytes, encoding) in [
        (text.as_bytes().to_vec(), Encoding::Utf8),
        (wide(u16::to_le_bytes), Encoding::Utf16Le),
        (wide(u16::to_be_bytes), Encoding::Utf16Be),
        (wide(u16::to_le_bytes)[2..].to_vec(), Encoding::Utf16Le),
        (wide(u16::to_be_bytes)[2..].to_vec(), Encoding::Utf16Be),
    ] {
        let mut l = Library::read(&bytes).unwrap();
        assert_eq!(l.encoding(), encoding);
        assert_eq!(l.model("DX").unwrap().params[0].1, "1µ");
        assert_eq!(l.to_bytes().unwrap(), bytes);
        l.rename("DX", "DY").unwrap();
        let after = l.to_bytes().unwrap();
        assert_eq!(after.len(), bytes.len());
        assert_eq!(decode_text(&after), text[3..].replace("DX", "DY"));
    }
    assert!(Library::read(b"\xff\xfe\x00\x00\x00\x00").is_err());
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(Encoding::of(&all), Encoding::Windows1252);
    assert_eq!(
        Encoding::Windows1252.encode(&decode_text(&all)).unwrap(),
        all
    );
}

#[test]
fn a_micro_sign_in_a_value_is_remarked_on() {
    let l = lib("* 5 µm\n.subckt M A K\nC1 A K 10µ ; 3 µF\nC2 A K 2.2μF\nR1 A K 1u\n.ends\n");
    let remarks = l.check();
    assert_eq!(remarks.len(), 1, "{remarks:?}");
    let first = &remarks[0];
    assert_eq!((first.severity, first.line), (Severity::Warning, Some(3)));
    assert!(first.message.starts_with("10µ has"), "{first:?}");
}

#[test]
fn a_byte_order_mark_and_lone_carriage_returns_read() {
    let l = lib("\u{feff}.model D1 D(IS=1f)\n");
    assert_eq!(l.models().len(), 1);
    assert_eq!(l.extract("D1").unwrap(), ".model D1 D(IS=1f)\n");
    for end in ["\r", "\n", "\r\n", "\r\r\n"] {
        let text = ["* x", ".subckt A 1", "+2", "", "R1 1 2 1", ".ends", ""].join(end);
        let l = lib(&text);
        assert_eq!(l.text(), text);
        assert_eq!(l.models()[0].nodes, ["1", "2"]);
        assert_eq!(l.models()[0].lines, (2, 6), "{end:?}");
    }
}

#[test]
fn a_large_library_reads_in_linear_time() {
    let n = 8_000;
    let mut flat = String::new();
    for i in 0..n {
        let other = (i * 7919 + 1) % n;
        writeln!(
            flat,
            ".subckt S{i} a b\nX1 a b S{other}\n.ends\n.param q{i}=1"
        )
        .unwrap();
    }
    let nest = |depth: usize, inside: fn(usize) -> String| -> String {
        (0..depth)
            .map(|i| format!(".subckt C{i} 1\n{}", inside(i)))
            .chain((0..depth).map(|_| ".ends\n".to_owned()))
            .collect()
    };
    let same = ".subckt C 1\nX1 1 C\n.ends\n".repeat(n);
    let sections = ".lib tt\n".repeat(n) + ".model D1 D\n";
    for (what, text, name) in [
        ("flat", flat, "S0"),
        ("nested", nest(12_000, |_| String::new()), "C0"),
        ("one name", same, "C"),
        ("sections", sections, "D1"),
    ] {
        let start = Instant::now();
        let l = lib(&text);
        l.check();
        l.extract(name).unwrap();
        let time = start.elapsed();
        assert!(time < Duration::from_secs(15), "{what}: {time:?}");
    }
    // The outermost names everything that is missing, the others what is in the next levels.
    let depth = 200;
    let l = lib(&nest(depth, |i| format!("D1 1 0 NO{i}\n")));
    assert_eq!(l.models()[0].missing.len(), depth);
    assert_eq!(l.models()[0].missing[1], "NO1");
    assert_eq!(l.models()[1].missing.len(), MAX_NESTING);
}
