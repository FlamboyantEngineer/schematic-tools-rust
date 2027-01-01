//! A netlist made ready to run: what it asks for, what it must not do, and changes to its values.

use std::collections::{HashSet, VecDeque};

use ecad_model::Diagnostic;

use crate::analysis::{Analysis, words};
use crate::{Error, codes};

/// The most files that a netlist can include, over all levels.
const MOST_FILES: usize = 1000;

/// How ngspice reads models that were written for another simulator. KiCad has the same choice in its simulator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Compatibility {
    /// As ngspice itself is set up.
    #[default]
    Ngspice,
    /// PSpice.
    PSpice,
    /// LTspice.
    LTspice,
    /// PSpice and LTspice together, which KiCad has for new projects.
    PSpiceAndLTspice,
    /// HSPICE.
    HSpice,
}

impl Compatibility {
    /// The mode by KiCad's number for it, `schematic.ngspice.model_mode` of a project.
    pub fn of_kicad(mode: i64) -> Self {
        match mode {
            2 => Self::PSpice,
            3 => Self::LTspice,
            4 => Self::PSpiceAndLTspice,
            5 => Self::HSpice,
            _ => Self::Ngspice,
        }
    }

    /// The value of ngspice's `ngbehavior`. The `a` at the end has it read the whole netlist that way.
    pub fn behavior(self) -> Option<&'static str> {
        match self {
            Self::Ngspice => None,
            Self::PSpice => Some("psa"),
            Self::LTspice => Some("lta"),
            Self::PSpiceAndLTspice => Some("ltpsa"),
            Self::HSpice => Some("hsa"),
        }
    }
}

/// Another value for one run: of an element, a parameter of an element, or a `.param` of the netlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The element, such as `R1`, or the name of the `.param`.
    pub name: String,
    /// The parameter of the element, such as `W`. `None` for what stands behind the nodes of a resistor, capacitor,
    /// inductor or source, such as `10k` or `SIN(0 1 1k)`.
    pub parameter: Option<String>,
    /// The new text.
    pub value: String,
}

/// What a run measures beside the voltages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Probes {
    /// The current into each pin of every element, as `i(r1)` and `i(q1:c)`.
    pub currents: bool,
    /// The power of every element, as `r1:power`, and the currents that it comes from.
    pub powers: bool,
}

/// A netlist that is safe to run, without the lines that ask for an analysis.
///
/// ngspice can run programs and write files from a netlist, in `.control` sections and with two of its models.
/// A netlist often comes from somebody else, so these are taken out or refused.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Deck {
    /// The lines that stay, each with its continuation lines joined to it.
    lines: Vec<String>,
    /// The analyses that the netlist asks for itself.
    pub analyses: Vec<Analysis>,
    /// The files that it includes, over all levels.
    pub files: Vec<String>,
    /// What was left out of it or is worth knowing.
    pub notes: Vec<Diagnostic>,
}

impl Deck {
    /// Reads a netlist. `read` gives the bytes of a file that it includes. Names without a folder are looked up in
    /// `folder`, or beside the file that names them.
    ///
    /// # Errors
    /// [`Error::Missing`] for a file that `read` does not know, [`Error::Unsafe`] for a netlist or file that runs a
    /// program, and [`Error::Analysis`] for an analysis with settings that make no sense.
    pub fn read(
        netlist: &str,
        folder: &str,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, Error> {
        let mut deck = Self::default();
        let mut control = false;
        let mut files = VecDeque::new();
        for line in joined(netlist) {
            let word = first_word(&line);
            match word.as_str() {
                ".control" => {
                    control = true;
                    deck.note(codes::CONTROL, "The .control section of the netlist is not run");
                }
                ".endc" => control = false,
                _ if control => {}
                ".end" => break,
                ".title" | ".plot" | ".print" | ".width" | ".four" => {}
                ".step" => deck.note(
                    codes::STEP,
                    format!("ngspice has no .step: give the values as changes of the run. Left out: {line}"),
                ),
                ".include" | ".lib" => {
                    let Some((path, rest)) = file_of(&line) else {
                        deck.lines.push(line);
                        continue;
                    };
                    let full = beside(folder, path);
                    deck.lines.push(format!("{word} \"{full}\"{rest}"));
                    files.push_back(full);
                }
                _ => {
                    refuse_programs(&line, "the netlist")?;
                    match Analysis::of_line(&line) {
                        Some(analysis) => deck.analyses.push(analysis?),
                        None => deck.lines.push(line),
                    }
                }
            }
        }
        deck.look_into(files, read)?;
        Ok(deck)
    }

    fn note(&mut self, code: &str, text: impl Into<String>) {
        self.notes.push(Diagnostic::warning(code, text));
    }

    fn look_into(
        &mut self,
        mut files: VecDeque<String>,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<(), Error> {
        let mut seen = HashSet::new();
        while let Some(path) = files.pop_front() {
            if !seen.insert(path.clone()) {
                continue;
            }
            if seen.len() > MOST_FILES {
                return Err(Error::Unsafe(format!(
                    "the netlist includes more than {MOST_FILES} files"
                )));
            }
            let bytes = read(&path).ok_or_else(|| Error::Missing(path.clone()))?;
            let text = String::from_utf8_lossy(&bytes);
            for line in joined(&text) {
                match first_word(&line).as_str() {
                    ".control" => {
                        return Err(Error::Unsafe(format!(
                            "{path} has a .control section, which can run programs: take it out of the file"
                        )));
                    }
                    ".include" | ".lib" => {
                        if let Some((name, _)) = file_of(&line) {
                            files.push_back(beside(folder_of(&path), name));
                        }
                    }
                    _ => refuse_programs(&line, &path)?,
                }
            }
            self.files.push(path);
        }
        Ok(())
    }

    /// The names of the elements on the top level, as the netlist writes them.
    pub fn elements(&self) -> impl Iterator<Item = &str> {
        let mut depth = 0_usize;
        self.lines.iter().filter_map(move |line| {
            let word = line.split_whitespace().next()?;
            if word.eq_ignore_ascii_case(".subckt") {
                depth += 1;
            } else if word.eq_ignore_ascii_case(".ends") {
                depth = depth.saturating_sub(1);
            }
            let is_element = word.starts_with(|c: char| c.is_ascii_alphabetic());
            (is_element && depth == 0).then_some(word)
        })
    }

    /// The element that `name` names. KiCad puts the letter of the model in front of a reference that begins with
    /// another one: `U1` is `XU1`.
    pub fn element(&self, name: &str) -> Option<&str> {
        let exact = self.elements().find(|e| e.eq_ignore_ascii_case(name));
        exact.or_else(|| {
            let behind = |e: &&str| {
                e.get(1..)
                    .is_some_and(|rest| rest.eq_ignore_ascii_case(name))
            };
            let mut found = self.elements().filter(behind);
            found.next().filter(|_| found.next().is_none())
        })
    }

    /// The netlist for one run: with the changes, and with what measures the currents and powers.
    ///
    /// # Errors
    /// [`Error::Change`] for a change that does not fit the netlist.
    pub fn text(
        &self,
        analysis: &Analysis,
        changes: &[Change],
        probes: Probes,
    ) -> Result<String, Error> {
        let mut lines = self.lines.clone();
        for change in changes {
            self.change(&mut lines, change)?;
        }
        // The first line is the title. A file whose first line is `*ng_script` would be run as commands.
        let mut out = String::from(".title PCB simulation\n");
        let mut own = Vec::new();
        if probes.currents || probes.powers {
            own.push(".probe alli".to_owned());
        }
        if probes.powers {
            // `.probe allp` is not in every ngspice. A coupling and a digital part have no power.
            let parts = self
                .elements()
                .filter(|e| !e.starts_with(['K', 'k', 'A', 'a']));
            own.extend(parts.map(|e| format!(".probe p({e})")));
        }
        // KiCad asks for the powers that its workbook plots. ngspice stops when it is asked twice.
        own.retain(|o| !lines.iter().any(|l| l.trim().eq_ignore_ascii_case(o)));
        for line in lines
            .into_iter()
            .chain(own)
            .chain([".save all".to_owned(), analysis.to_string()])
        {
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str(".end\n");
        Ok(out)
    }

    fn change(&self, lines: &mut [String], change: &Change) -> Result<(), Error> {
        let fail = |why: String| Error::Change(why);
        let value = change.value.trim();
        if value.is_empty()
            || [
                value,
                &change.name,
                change.parameter.as_deref().unwrap_or("x"),
            ]
            .iter()
            .any(|t| t.contains(['\n', '\r']))
        {
            return Err(fail(format!("{} needs a value on one line", change.name)));
        }
        refuse_programs(value, "a change")?;
        let Some(name) = self.element(&change.name) else {
            return set_parameter(lines, change, value);
        };
        let line = lines
            .iter_mut()
            .find(|l| l.split_whitespace().next() == Some(name));
        let line = line.ok_or_else(|| fail(format!("the netlist has no {name}")))?;
        if let Some(parameter) = &change.parameter {
            *line = with_value(line, parameter, value);
            return Ok(());
        }
        let letter = name.chars().next().unwrap_or_default().to_ascii_uppercase();
        if !matches!(letter, 'R' | 'C' | 'L' | 'V' | 'I') {
            return Err(fail(format!(
                "{name} is no resistor, capacitor, inductor or source: name the parameter to change"
            )));
        }
        let head: Vec<&str> = line.split_whitespace().take(3).collect();
        *line = format!("{} {value}", head.join(" "));
        Ok(())
    }
}

/// Sets a `.param`.
fn set_parameter(lines: &mut [String], change: &Change, value: &str) -> Result<(), Error> {
    let has =
        |line: &String| first_word(line) == ".param" && place_of(line, &change.name).is_some();
    let line = lines.iter_mut().find(|l| has(l)).ok_or_else(|| {
        Error::Change(format!(
            "the netlist has no element or .param {}",
            change.name
        ))
    })?;
    *line = with_value(line, &change.name, value);
    Ok(())
}

/// Where the value of `name=` is in a line.
fn place_of(line: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut at = 0;
    while let Some(equals) = line.get(at..)?.find('=').map(|i| at + i) {
        let before = line.get(..equals)?.trim_end();
        let key = before
            .rsplit(|c: char| c.is_whitespace() || c == ',')
            .next()?;
        let rest = line.get(equals + 1..)?;
        let start = equals + 1 + (rest.len() - rest.trim_start().len());
        if key.eq_ignore_ascii_case(name) {
            let length = words(line.get(start..)?).next().map_or(0, str::len);
            return Some(start..start + length);
        }
        at = equals + 1;
    }
    None
}

/// The line with another value for `name=`, which is added when it is not there.
fn with_value(line: &str, name: &str, value: &str) -> String {
    match place_of(line, name) {
        Some(at) => {
            let mut line = line.to_owned();
            line.replace_range(at, value);
            line
        }
        None => format!("{line} {name}={value}"),
    }
}

/// The lines without comments and with each continuation line behind the one that it continues.
fn joined(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        if let (Some(more), Some(last)) = (line.strip_prefix('+'), out.last_mut()) {
            last.push(' ');
            last.push_str(more.trim());
        } else {
            out.push(line.to_owned());
        }
    }
    out
}

/// The first word in lower case. ngspice looks only at the start of some of them, so `.controls` is a `.control` too.
fn first_word(line: &str) -> String {
    let word = line.split_whitespace().next().unwrap_or_default();
    let word = word.to_ascii_lowercase();
    for (start, whole) in [
        (".control", ".control"),
        (".endc", ".endc"),
        (".inc", ".include"),
        (".lib", ".lib"),
    ] {
        if word.starts_with(start) {
            return whole.to_owned();
        }
    }
    word
}

/// The file that an include line names, and what stands behind it. `None` for `.lib NAME`, which begins a section.
fn file_of(line: &str) -> Option<(&str, &str)> {
    let (word, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
    let (path, behind) = if let Some(quote) = quote {
        rest.get(1..)?.split_once(quote)?
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        rest.split_at(end)
    };
    let is_section = word.eq_ignore_ascii_case(".lib")
        && quote.is_none()
        && behind.trim().is_empty()
        && !path.contains(['.', '/', '\\']);
    (!is_section && !path.is_empty()).then_some((path, behind))
}

fn folder_of(path: &str) -> &str {
    path.rfind(['/', '\\'])
        .and_then(|end| path.get(..end))
        .unwrap_or_default()
}

/// A path as `folder` sees it.
fn beside(folder: &str, path: &str) -> String {
    let has_drive = path.as_bytes().get(1) == Some(&b':');
    if folder.is_empty() || has_drive || path.starts_with(['/', '\\']) {
        return path.to_owned();
    }
    format!("{folder}/{path}")
}

/// Two code models of ngspice start a program or load one, and take its name from the netlist.
fn refuse_programs(line: &str, from: &str) -> Result<(), Error> {
    let lower = line.to_ascii_lowercase();
    for model in ["d_process", "d_cosim"] {
        if lower.contains(model) {
            return Err(Error::Unsafe(format!(
                "{from} uses {model}, which runs a program"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETLIST: &str = ".title KiCad schematic
.include \"models/diode.mod\"
.param gain=2 cap = 1n
.control
shell touch /tmp/x
.endc
V1 in GND DC 0
+ SIN( 0 1 1k )
R1 in out 1k
* a comment
; another
MQ2 d g s __Q2 W=1u
XU1 in out amp gain=3
.tran 1u 10m ; ten periods
.end
R9 a b 1
";

    fn deck(text: &str) -> Result<Deck, Error> {
        let mut files = |path: &str| {
            (path == "lib/models/diode.mod").then(|| b".model D D\n.lib TT\n.endl".to_vec())
        };
        Deck::read(text, "lib", &mut files)
    }

    fn change(name: &str, parameter: Option<&str>, value: &str) -> Change {
        Change {
            name: name.to_owned(),
            parameter: parameter.map(str::to_owned),
            value: value.to_owned(),
        }
    }

    #[test]
    fn a_netlist_loses_what_runs_programs_and_keeps_the_circuit() {
        let deck = deck(NETLIST).unwrap();
        assert_eq!(deck.analyses, [".tran 1u 10m".parse().unwrap()]);
        assert_eq!(deck.files, ["lib/models/diode.mod"]);
        assert_eq!(deck.notes[0].code, codes::CONTROL);
        assert_eq!(
            deck.elements().collect::<Vec<_>>(),
            ["V1", "R1", "MQ2", "XU1"]
        );
        assert_eq!(
            (deck.element("u1"), deck.element("R9")),
            (Some("XU1"), None)
        );
        let text = deck
            .text(
                &".op".parse().unwrap(),
                &[],
                Probes {
                    currents: false,
                    powers: true,
                },
            )
            .unwrap();
        assert!(text.starts_with(".title"));
        assert!(text.contains("V1 in GND DC 0 SIN( 0 1 1k )\n"));
        assert!(text.contains(".include \"lib/models/diode.mod\"\n"));
        assert!(text.ends_with(".probe alli\n.probe p(V1)\n.probe p(R1)\n.probe p(MQ2)\n.probe p(XU1)\n.save all\n.op\n.end\n"));
        assert!(!text.contains("shell") && !text.contains(".tran"));
    }

    #[test]
    fn what_the_netlist_measures_is_not_asked_for_twice() {
        let deck = deck("R1 in 0 1k\n.probe P(r1)\n").unwrap();
        let probes = Probes {
            currents: true,
            powers: true,
        };
        let text = deck.text(&".op".parse().unwrap(), &[], probes).unwrap();
        assert_eq!(text.to_lowercase().matches("p(r1)").count(), 1, "{text}");
        assert!(text.contains(".probe alli\n"));
    }

    #[test]
    fn programs_in_models_and_files_are_refused() {
        for text in [
            ".model x d_process(process_file=\"sh\")",
            ".model x\n+ D_COSIM(simulation=\"x.so\")",
        ] {
            assert!(matches!(deck(text), Err(Error::Unsafe(_))), "{text}");
        }
        let mut evil = |_: &str| Some(b"* fine\n.Controls\nshell ls\n.endc".to_vec());
        let read = Deck::read(".inc a.lib", "", &mut evil);
        assert!(matches!(read, Err(Error::Unsafe(_))));
        assert_eq!(
            deck(".include nowhere.lib"),
            Err(Error::Missing("lib/nowhere.lib".to_owned()))
        );
        // A file that includes itself is read once.
        let mut round = |_: &str| Some(b".include a.lib".to_vec());
        assert_eq!(
            Deck::read(".inc x/a.lib", "", &mut round)
                .unwrap()
                .files
                .len(),
            1
        );
    }

    #[test]
    fn values_are_changed_for_a_run() {
        let deck = deck(NETLIST).unwrap();
        let run = |c: Change| deck.text(&".op".parse().unwrap(), &[c], Probes::default());
        for (c, line) in [
            (change("r1", None, "2k"), "R1 in out 2k\n"),
            (
                change("V1", None, "PULSE(0 5 0)"),
                "V1 in GND PULSE(0 5 0)\n",
            ),
            (change("Q2", Some("w"), "2u"), "MQ2 d g s __Q2 W=2u\n"),
            (
                change("U1", Some("GAIN"), "{a + b}"),
                "XU1 in out amp gain={a + b}\n",
            ),
            (change("Q2", Some("L"), "1u"), "MQ2 d g s __Q2 W=1u L=1u\n"),
            (change("cap", None, "2n"), ".param gain=2 cap = 2n\n"),
        ] {
            assert!(run(c).unwrap().contains(line), "{line}");
        }
        for c in [
            change("U1", None, "1"),
            change("R77", None, "1"),
            change("R1", None, ""),
            change("R1", None, "1\n.control"),
            change("R1", Some("x\n.control"), "1"),
        ] {
            assert!(matches!(run(c.clone()), Err(Error::Change(_))), "{c:?}");
        }
    }

    #[test]
    fn paths_and_sections() {
        assert_eq!(file_of(".lib 'a b.lib' TT"), Some(("a b.lib", " TT")));
        assert_eq!(file_of(".lib TT"), None);
        assert_eq!(file_of(".inc plain"), Some(("plain", "")));
        assert_eq!(beside("/x", "C:\\a.lib"), "C:\\a.lib");
        assert_eq!(beside("", "a.lib"), "a.lib");
        assert_eq!(folder_of("C:\\m\\a.lib"), "C:\\m");
    }
}
