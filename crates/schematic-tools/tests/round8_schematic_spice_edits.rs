//! Edits of SPICE models: they find what the reader finds, change nothing else, and are refused
//! when the file would not hold them.

use schematic_tools::spice::Library;

fn lib(text: &str) -> Library {
    Library::parse(text).unwrap()
}

fn missing(l: &Library) -> Vec<String> {
    l.models().iter().flat_map(|m| m.missing.clone()).collect()
}

/// The text after an edit of a parameter.
fn set(text: &str, model: &str, param: &str, value: &str) -> String {
    let mut l = lib(text);
    l.set_param(model, param, value).unwrap();
    l.text().to_owned()
}

fn renamed(text: &str, name: &str, new: &str) -> String {
    let mut l = lib(text);
    l.rename(name, new).unwrap();
    assert_eq!(missing(&l), [""; 0], "{}", l.text());
    l.text().to_owned()
}

#[test]
fn a_parameter_on_a_continuation_without_a_blank_is_changed_in_place() {
    assert_eq!(
        set(".MODEL DX D\n+IS=1e-14\n+RS=5\n", "dx", "rs", "0.2"),
        ".MODEL DX D\n+IS=1e-14\n+RS=0.2\n"
    );
    // The name, the sign and the value may be on lines of their own.
    assert_eq!(
        set(".model DX D(IS=1\n+ RS\n* note\n+=5)\n", "DX", "RS", "1"),
        ".model DX D(IS=1\n+ RS\n* note\n+=1)\n"
    );
    assert_eq!(
        set(".model DX D(IS=1\n+ RS=\n+5)\n", "DX", "RS", "1"),
        ".model DX D(IS=1\n+ RS=\n+1)\n"
    );
}

#[test]
fn a_value_over_two_lines_is_refused_and_the_file_stays() {
    let text = ".subckt A 1 2 G={1+\n+ 2} H=3\n.ends\n";
    let mut l = lib(text);
    assert!(l.set_param("A", "G", "1").is_err());
    assert_eq!(l.text(), text);
    l.set_param("A", "H", "4").unwrap();
    assert_eq!(l.text(), ".subckt A 1 2 G={1+\n+ 2} H=4\n.ends\n");
    // Without a value the next parameter is not taken for it.
    let mut l = lib(".model DX D(RS= IS=1)\n");
    assert!(l.set_param("DX", "RS", "1").is_err());
}

#[test]
fn a_new_parameter_ends_its_line_as_the_file_does_and_stays_out_of_a_value() {
    assert_eq!(
        set(".model DX D(IS=1)\r\n.end\r\n", "DX", "RS", "1"),
        ".model DX D(IS=1\r\n+ RS=1)\r\n.end\r\n"
    );
    assert_eq!(
        set("* x\r.model DX D(IS=1)", "DX", "RS", "1"),
        "* x\r.model DX D(IS=1\r+ RS=1)"
    );
    assert_eq!(
        set(".model RX RES R=(1+2)\n", "RX", "TC1", "0"),
        ".model RX RES R=(1+2)\n+ TC1=0\n"
    );
}

#[test]
fn an_edit_that_an_open_bracket_or_quote_swallows_is_refused() {
    for text in [
        ".model DX D(IS=1e-14 R[S=5)\n",
        ".model DX D(IS=1e-14 RS={5)\n",
        ".model DX D(IS=1e-14 RS='5)\n",
        ".subckt DX a b {\nR1 a b 1\n.ends\n",
    ] {
        let mut l = lib(text);
        let e = l.set_param("DX", "NEW", "1.5k").unwrap_err().to_string();
        assert!(e.contains("open bracket or quote"), "{e}");
        assert_eq!(l.text(), text);
    }
    let text = ".model DX D(IS=1 BV=2)\n.model DY D IS=1\n";
    let mut l = lib(text);
    for name in ["DX", "DY"] {
        for value in ["{1", "1' x", "[2", "1}"] {
            let done = l.set_param(name, "IS", value);
            assert!(done.is_err(), "{value}: {}", l.text());
        }
    }
    assert_eq!(l.text(), text);
    let mut l = lib(".model BF=100\n");
    let done = l.rename("BF", "NEW");
    assert_eq!(done.is_ok(), l.model("NEW").is_some(), "{}", l.text());
}

#[test]
fn a_rename_reaches_continuations_and_other_case() {
    let text = "\
.subckt TOP a b
X1 a b
+load
.ends
.subckt LOAD a b
R1 a b 1
.ends Load
";
    let new = "\
.subckt TOP a b
X1 a b
+LD2
.ends
.subckt LD2 a b
R1 a b 1
.ends LD2
";
    assert_eq!(renamed(text, "Load", "LD2"), new);
}

#[test]
fn a_rename_leaves_nodes_local_models_and_parameters() {
    let text = "\
.subckt TOP LOAD
X1 a LOAD LOAD
X2 a LOAD LOAD LOAD=2
R1 LOAD 0 1k
.ends
.subckt LOAD a b LOAD=1
R1 a b {LOAD}
.ends
";
    let new = "\
.subckt TOP LOAD
X1 a LOAD LD2
X2 a LOAD LD2 LOAD=2
R1 LOAD 0 1k
.ends
.subckt LD2 a b LOAD=1
R1 a b {LOAD}
.ends
";
    assert_eq!(renamed(text, "LOAD", "LD2"), new);

    let text = "\
.model DX D(IS=1f)
.subckt T a b
D1 a b DX
.model DX D(IS=2f)
.ends
.subckt U a b
D1 a b DX
.ends
";
    let new = "\
.model DY D(IS=1f)
.subckt T a b
D1 a b DX
.model DX D(IS=2f)
.ends
.subckt U a b
D1 a b DY
.ends
";
    assert_eq!(renamed(text, "DX", "DY"), new);
}

#[test]
fn a_rename_follows_bases_passives_and_sections() {
    assert_eq!(
        renamed(
            ".model B1 NPN(BF=1)\n.model B2 ako:b1 NPN(BF=2)\n.model B3 AKO: B1 (BF=2)\n",
            "B1",
            "BB"
        ),
        ".model BB NPN(BF=1)\n.model B2 ako:BB NPN(BF=2)\n.model B3 AKO: BB (BF=2)\n"
    );
    assert_eq!(
        renamed(
            ".subckt M d s\nR1 d s RT 1k\nC1 d s 1p rt\n.ends\n.model RT RES(TC1=1m)\n",
            "RT",
            "RT2"
        ),
        ".subckt M d s\nR1 d s RT2 1k\nC1 d s 1p RT2\n.ends\n.model RT2 RES(TC1=1m)\n"
    );
    let sections = ".lib tt\n.model NM D(IS=1)\n.endl\n.lib ff\n.model NM D(IS=2)\n.endl\n";
    assert_eq!(renamed(sections, "NM", "N2"), sections.replace("NM", "N2"));
}

#[test]
fn a_name_that_does_not_read_back_is_refused() {
    for new in [
        "", "+x", "a\"b", "a'b", "{x}", "x)y", "a[1]", "a:", ".ends", "*x", "a b", "a,b", "a\rb",
    ] {
        let text = ".model B1 NPN(BF=1)\n";
        let mut l = lib(text);
        assert!(l.rename("B1", new).is_err(), "{new:?}: {}", l.text());
        assert_eq!(l.text(), text);
    }
}

#[test]
fn parameters_after_params_with_and_without_blanks() {
    for text in [
        ".subckt A 1 2 PARAMS:G=1k H=2\n.ends\n",
        ".subckt A 1 2 params: G=1k H=2\n.ends\n",
        ".subckt A 1 2 PARAMS G=1k H=2\n.ends\n",
        ".subckt A 1 2 PARAMS : G=1k H=2\n.ends\n",
        ".subckt A 1 2 G=1k PARAMS: H=2\n.ends\n",
    ] {
        let mut l = lib(text);
        let model = l.models()[0].clone();
        assert_eq!(model.nodes, ["1", "2"], "{text}");
        let params: Vec<String> = model
            .params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        assert_eq!(params, ["G=1k", "H=2"], "{text}");
        l.set_param("A", "G", "5").unwrap();
        assert_eq!(l.text(), text.replace("1k", "5"));
    }
}

#[test]
fn optional_nodes_are_no_parameters_and_may_be_connected() {
    let inv = "\
.subckt INV A Y OPTIONAL: VCC=$G_DPWR GND=$G_DGND PARAMS: D=1 TEXT: F=\"x\"
R1 A Y 1
.ends
";
    let user = |nodes: &str| format!("{inv}.subckt T a y v g\nX1 {nodes} INV PARAMS: D=2\n.ends\n");
    let l = lib(&user("a y v g"));
    assert_eq!(l.check(), []);
    let model = l.model("INV").unwrap();
    assert_eq!(model.nodes, ["A", "Y"]);
    let names: Vec<&str> = model.params.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(names, ["D", "F"]);
    assert_eq!(lib(&user("a y")).check(), []);
    for wrong in ["a", "a y v g x"] {
        let remarks = lib(&user(wrong)).check();
        assert!(
            remarks[0].message.contains("INV has 2, and 2 optional"),
            "{remarks:?}"
        );
    }
    assert!(lib(inv).set_param("INV", "vcc", "1").is_err());
    // A new parameter goes to the parameters, not to the nodes or texts.
    assert_eq!(set(inv, "INV", "E", "3"), inv.replace("TEXT:", "E=3 TEXT:"));
    assert_eq!(
        set(
            ".subckt INV A Y OPTIONAL: VCC=$G_DPWR\n.ends\n",
            "INV",
            "E",
            "3"
        ),
        ".subckt INV A Y OPTIONAL: VCC=$G_DPWR\n+ PARAMS: E=3\n.ends\n"
    );
}
