//! What a model takes along from a vendor's file: digital models, options and included files.

use schematic_tools::codes;
use schematic_tools::spice::Library;

#[test]
fn repeated_local_names_are_checked_in_their_own_subcircuits() {
    let local = ".subckt CELL P N\n.model DX D\n.ends\n";
    let text = format!(".subckt A P N\n{local}.ends\n.subckt B P N\n{local}.ends\n");
    assert_eq!(Library::parse(&text).unwrap().check(), []);

    let duplicate = text.replacen(".model DX D", ".model DX D\n.model dx D", 1);
    let remarks = Library::parse(&duplicate).unwrap().check();
    assert_eq!(remarks.len(), 1);
    assert_eq!(remarks[0].code, codes::SPICE_DEFINED_TWICE);
    assert_eq!(remarks[0].line, Some(4));
}

/// A gate as the PSpice logic libraries have it.
const GATE: &str = "\
.subckt 74LS00 A B Y optional: DPWR=$G_DPWR DGND=$G_DGND params: MNTYMXDLY=0 IO_LEVEL=0
U1 nand(2) DPWR DGND
+ A B Y
+ D_LS00 IO_LS MNTYMXDLY={MNTYMXDLY} IO_LEVEL={IO_LEVEL}
.ends
.model D_LS00 ugate (tplhty=9ns tplhmx=15ns)
.model IO_LS uio (drvh=108 AtoD1=\"AtoD_LS\" DIGPOWER=\"DIGIFPWR\")
.model IO_ALS uio (drvh=90)
.subckt AtoD_LS A D DPWR DGND
O0 A DGND DO74 DGTLNET=D IO_LS
.model DO74 doutput (s0name=\"0\")
.ends
.subckt AtoD_ALS A D
R1 A D 1
.ends
";

#[test]
fn a_digital_model_takes_its_timing_and_interface_along() {
    let library = Library::parse(GATE).unwrap();
    let text = library.extract("74LS00").unwrap();
    for part in [".model D_LS00", ".model IO_LS", ".subckt AtoD_LS"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for other in ["IO_ALS", "AtoD_ALS"] {
        assert!(!text.contains(other), "{other}: {text}");
    }
}

#[test]
fn a_renamed_digital_model_is_renamed_where_a_device_uses_it() {
    for (name, line) in [
        ("D_LS00", "+ NEW IO_LS MNTYMXDLY"),
        ("IO_LS", "+ D_LS00 NEW MNTYMXDLY"),
        ("AtoD_LS", "AtoD1=\"NEW\""),
        ("IO_LS", "DGTLNET=D NEW"),
    ] {
        let mut library = Library::parse(GATE).unwrap();
        library.rename(name, "NEW").unwrap();
        assert!(library.text().contains(line), "{name}: {}", library.text());
        assert!(!library.text().contains(&format!("{name} ")), "{name}");
    }
}

#[test]
fn a_built_in_model_of_a_digital_device_is_not_missing() {
    let library = Library::parse(".subckt S A\nU1 STIM(1,1) DPWR DGND A IO_STD\n.ends\n").unwrap();
    assert_eq!(library.model("S").unwrap().missing, Vec::<String>::new());
    // A node with the name of a subcircuit is none.
    let node =
        ".subckt G A OUT\nU1 inv DPWR DGND A OUT D1 IO1\n.ends\n.subckt OUT A\nR1 A 0 1\n.ends\n";
    let text = Library::parse(node).unwrap().extract("G").unwrap();
    assert!(!text.contains(".subckt OUT"), "{text}");
}

#[test]
fn devices_with_coupled_or_transmission_line_models_take_them_along() {
    for line in [
        "N1 D G S B MX",
        "P1 A1 A2 0 B1 B2 0 MX",
        "Y1 A 0 B 0 MX LEN=2",
        "N1 A LO HI MX DGTLNET=D IO_STD",
    ] {
        let text = format!(".subckt S A B\n{line}\n.ends\n.model MX any (R=1)\n");
        let text = Library::parse(&text).unwrap().extract("S").unwrap();
        assert!(text.contains(".model MX"), "{line}: {text}");
    }
}

#[test]
fn options_go_along_in_every_spelling() {
    for line in [
        ".option scale=1e-6",
        ".OPTION scale=1e-6",
        ".options scale=1e-6",
        ".opt scale=1e-6",
    ] {
        let text = format!(
            "{line}\n.params VT=1\n.subckt M D G S\nM1 D G S S MX W=1 L=1\n.ends\n.model MX NMOS\n"
        );
        let library = Library::parse(&text).unwrap();
        let taken = library.extract("M").unwrap();
        assert!(taken.contains(line), "{taken}");
        assert!(taken.contains(".params VT=1"), "{taken}");
    }
}
