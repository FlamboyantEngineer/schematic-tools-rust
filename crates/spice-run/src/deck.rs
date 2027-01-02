//! A netlist made ready to run: what it asks for, what it must not do, and changes to its values.

use std::borrow::Cow;
use std::collections::HashSet;

use ecad_model::Diagnostic;

use crate::analysis::{Analysis, Kind, words};
use crate::study::{Sweep, TEMPERATURE};
use crate::wave::folded;
use crate::{Error, codes, element, number};

/// The most files that a netlist can include, over all levels.
const MOST_FILES: usize = 1000;
/// The most text of a netlist with all that it includes.
const MOST_TEXT: usize = 64 << 20;
/// The lines with a dot that describe a circuit. ngspice stops at some of the others, and a few could do harm.
const CARDS: [&str; 23] = [
    ".csparam",
    ".else",
    ".elseif",
    ".endif",
    ".ends",
    ".func",
    ".global",
    ".ic",
    ".if",
    ".meas",
    ".measure",
    ".model",
    ".nodeset",
    ".opt",
    ".option",
    ".options",
    ".param",
    ".params",
    ".parameter",
    ".probe",
    ".save",
    ".subckt",
    ".temp",
];

/// The functions of time that take the place of the DC value of a source in a transient. Noise and random values are added to it.
const TIME_FUNCTIONS: [&str; 6] = ["SIN", "PULSE", "EXP", "PWL", "SFFM", "AM"];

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

/// Another value for one run: of an element, a parameter of an element, a `.param` of the netlist, the temperature, or the
/// voltage that a net starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The element, such as `R1`, the name of the `.param`, [`TEMPERATURE`] for that of the circuit in °C, or a net such as
    /// `V(/out)` for its voltage at the start, as an `.ic` line gives it.
    pub name: String,
    /// The parameter of the element, such as `W`, or one of a source by its name in [`element`], such as `ampl`.
    /// `None` for the value of a resistor, capacitor, inductor or source. A number is the DC value of a source, and any
    /// other text, such as `SIN(0 1 1k)`, takes the place of all that it gives.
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
/// ngspice can run programs and write files from a netlist, in `.control` sections, in comments and with two of its models.
/// A netlist often comes from somebody else, so these are taken out or refused. ngspice gets the lines that were looked at,
/// with those of the included files among them, and never opens such a file itself.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Deck {
    /// The lines that stay, each with its continuation lines joined to it, and those of the files where they are included.
    lines: Vec<String>,
    /// The analyses that the netlist asks for itself.
    pub analyses: Vec<Analysis>,
    /// What its `.step` lines and a `.temp` with several values step through. Each combination is a variant of a job:
    /// [`combined`](crate::study::combined) makes them.
    pub sweeps: Vec<Sweep>,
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
        let mut reader = Reader {
            read,
            size: 0,
            open: Vec::new(),
            done: HashSet::new(),
        };
        deck.take(netlist, None, folder, &mut reader)?;
        deck.check_switches()?;
        deck.check_nets();
        Ok(deck)
    }

    /// Add the option lines of a workbook to the parsed circuit, each at most once.
    /// Other commands, including the workbook's own selection of signals, are ignored.
    ///
    /// # Errors
    /// [`Error::Unsafe`] for an option that would also be refused by [`Self::read`].
    pub fn add_options(&mut self, lines: &[&str]) -> Result<(), Error> {
        let options: Vec<_> = joined(&lines.join("\n"))
            .into_iter()
            .filter(|line| matches!(first_word(line).as_str(), ".opt" | ".option" | ".options"))
            .collect();
        if options.is_empty() {
            return Ok(());
        }
        let mut missing = HashSet::new();
        for line in &options {
            refuse_programs(line, "the workbook")?;
            missing.insert(line.as_str());
        }
        for line in &self.lines {
            if line.starts_with('.') {
                missing.remove(line.as_str());
            }
        }
        self.lines.extend(
            options
                .iter()
                .filter(|line| missing.remove(line.as_str()))
                .cloned(),
        );
        Ok(())
    }

    /// KiCad 11 writes the source that measures the current of a switch without its name, and loses its nets.
    fn check_switches(&self) -> Result<(), Error> {
        // A switch inside a model can use a local source that elements() cannot see.
        for line in outside(&self.lines).filter_map(|i| self.lines.get(i)) {
            let mut words = line.split_whitespace();
            let name = words.next().filter(|n| n.starts_with(['W', 'w']));
            let source = words.nth(2).filter(|s| s.starts_with("V__"));
            if let (Some(name), Some(source)) = (name, source)
                && !self.elements().any(|e| e.eq_ignore_ascii_case(source))
            {
                let name = name.get(1..).unwrap_or_default();
                return Err(Error::Circuit(format!(
                    "KiCad loses the control pins of {name}, a switch that a current controls: give it the element \
                     {} and the name of a voltage source in the path of the current",
                    element::CURRENT_SWITCH
                )));
            }
        }
        Ok(())
    }

    /// ngspice says nothing about start values of nets that are not there.
    fn check_nets(&mut self) {
        let lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
        let lines = lines.filter(|l| matches!(first_word(l).as_str(), ".ic" | ".nodeset"));
        let mut unknown: Vec<String> = Vec::new();
        for net in lines.flat_map(|l| start_values(l)).map(|s| s.net) {
            // `x1.out` is a net inside of a subcircuit.
            if self.net(net).is_none() && !net.contains('.') && !unknown.iter().any(|u| u == net) {
                unknown.push(net.to_owned());
            }
        }
        if !unknown.is_empty() {
            self.note(
                codes::INITIAL,
                format!(
                    "The circuit has no net {}, which an .ic or .nodeset line gives a start value",
                    unknown.join(", ")
                ),
            );
        }
    }

    /// The name of a net as the netlist has it. KiCad writes `Net-(C1-Pad1)` as `Net-_C1-Pad1_`.
    fn net(&self, name: &str) -> Option<&str> {
        let wanted = folded(name);
        let lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
        let lines = lines.filter(|l| l.starts_with(|c: char| c.is_ascii_alphabetic()));
        lines
            .flat_map(|line| {
                // A value or source option can look like a node. Only limit cards with a fixed
                // terminal count here: a subcircuit, for example, can have any number of pins.
                let count = match line.as_bytes().first().map(u8::to_ascii_uppercase) {
                    Some(b'K') => 0,
                    Some(b'R' | b'C' | b'L' | b'V' | b'I' | b'B' | b'W') => 2,
                    _ => usize::MAX,
                };
                line.split_whitespace().skip(1).take(count)
            })
            .find(|word| folded(word) == wanted)
    }

    /// The line of an analysis with the nets and sources as the netlist names them. ngspice makes a net of its own for a name
    /// that it does not know, and gives 0 as its result.
    pub(crate) fn line_for(&self, analysis: &Analysis) -> Result<String, Error> {
        let kind = analysis.kind();
        let mut line = format!(".{}", kind.word());
        for (i, word) in analysis.arguments().enumerate() {
            let own = match (kind, i) {
                (Kind::Noise | Kind::TransferFunction | Kind::Sensitivity, 0) => {
                    self.output(word)?
                }
                (Kind::Noise | Kind::TransferFunction, 1) => {
                    self.driver(word, &['V', 'I'], "source")?
                }
                (Kind::DcSweep, 0 | 4) if !word.eq_ignore_ascii_case(TEMPERATURE) => {
                    self.driver(word, &['V', 'I', 'R'], "source or resistor")?
                }
                (Kind::PoleZero, 0..=3) => self.node(net_of(word).unwrap_or(word))?,
                _ => word.to_owned(),
            };
            line.push(' ');
            line.push_str(&own);
        }
        Ok(line)
    }

    /// The `v(out)`, `v(out,ref)` or `i(V1)` that an analysis looks at.
    fn output(&self, word: &str) -> Result<String, Error> {
        let call = word.split_once('(').and_then(|(function, inner)| {
            Some((function.trim(), inner.trim_end().strip_suffix(')')?))
        });
        match call {
            Some((v, nets)) if v.eq_ignore_ascii_case("v") => {
                let nets = nets.split(',').map(|net| self.node(net.trim()));
                Ok(format!(
                    "v({})",
                    nets.collect::<Result<Vec<_>, _>>()?.join(",")
                ))
            }
            Some((i, source)) if i.eq_ignore_ascii_case("i") => {
                let source = self.driver(source.trim(), &['V'], "voltage source")?;
                Ok(format!("i({source})"))
            }
            _ => Ok(word.to_owned()),
        }
    }

    fn node(&self, name: &str) -> Result<String, Error> {
        if name == "0" || name.eq_ignore_ascii_case("gnd") {
            return Ok(name.to_owned());
        }
        if let Some(net) = self.net(name) {
            return Ok(net.to_owned());
        }
        // `x1.out` is a net inside of a subcircuit, and `q1#base` one inside of a part.
        let inside = name
            .split_once('.')
            .and_then(|(part, net)| Some(format!("{}.{net}", self.element(part)?)));
        inside
            .or_else(|| name.contains('#').then(|| name.to_owned()))
            .ok_or_else(|| Error::Analysis(format!("the circuit has no net {name}")))
    }

    /// An element with one of these letters. `what` says what was looked for.
    fn driver(&self, name: &str, letters: &[char], what: &str) -> Result<String, Error> {
        let own = self
            .element(name)
            .filter(|e| e.starts_with(|c: char| letters.contains(&c.to_ascii_uppercase())));
        // `v.x1.v1` is a source inside of a subcircuit.
        own.or_else(|| name.contains('.').then_some(name))
            .map(str::to_owned)
            .ok_or_else(|| Error::Analysis(format!("the circuit has no {what} {name}")))
    }

    /// The function of time, such as `SIN`, that a source follows in a transient. Its DC value has no effect there.
    pub fn time_function(&self, name: &str) -> Option<&'static str> {
        self.timed_source(name).map(|(_, function)| function)
    }

    fn timed_source(&self, name: &str) -> Option<(&str, &'static str)> {
        let line = self
            .lines
            .get(self.line_of(name)?)
            .filter(|l| is_source(l))?;
        let function = source_options(line).find_map(|word| {
            let word = word.split('(').next()?.trim();
            TIME_FUNCTIONS
                .into_iter()
                .find(|f| word.eq_ignore_ascii_case(f))
        })?;
        Some((line, function))
    }

    /// Why a source takes nothing from a new DC value in a transient, and what to change instead.
    pub fn without_dc(&self, name: &str) -> Option<String> {
        let (line, function) = self.timed_source(name)?;
        let known = element::of_kicad(line.get(..1)?, function);
        let keys = known.into_iter().flat_map(|e| e.parameters);
        let keys = keys.map(|p| p.key).filter(|k| {
            !matches!(*k, "dc" | "ac" | "ph" | "pwl") && place_in_source(line, k).is_some()
        });
        let keys: Vec<String> = keys.map(|k| format!("{name}.{k}")).collect();
        let instead = if keys.is_empty() {
            format!("Give all of {function}(…) instead")
        } else {
            format!("Change {} or all of {function}(…) instead", keys.join(", "))
        };
        Some(format!(
            "{name} follows its {function} function in a transient, where its DC value has no effect. {instead}"
        ))
    }

    /// Why another value of this parameter of a source changes nothing outside of a transient, which alone follows its
    /// function of time.
    #[cfg(any(test, not(target_family = "wasm")))]
    fn only_in_transient(&self, name: &str, parameter: &str) -> Option<String> {
        let (line, function) = self.timed_source(name)?;
        let is = |key: &str| parameter.eq_ignore_ascii_case(key);
        if ["dc", "ac", "ph"].into_iter().any(is) {
            return None;
        }
        place_in_source(line, parameter)?;
        // Without a DC value the source has that of its function at the start.
        let is_used = match function {
            "PULSE" | "EXP" => is("y1"),
            "SIN" => place_in_source(line, "phase").is_some(),
            _ => true,
        };
        if is_used && place_in_source(line, "dc").is_none() {
            return None;
        }
        Some(format!(
            "{name}.{parameter} belongs to the {function} function of {name}, which only a transient follows. Change {name} \
             for its DC value instead"
        ))
    }

    /// The mode in which ngspice reads the models of this netlist. `VSWITCH` and `ISWITCH` are models of PSpice, which
    /// ngspice knows in its modes for PSpice only.
    pub fn compatibility(&self, wanted: Compatibility) -> Compatibility {
        let has_switches = self.lines.iter().any(|l| {
            let mut words = l.split(|c: char| c.is_whitespace() || c == '(');
            let is_model = words
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(".model"));
            let kind = words.filter(|w| !w.is_empty()).nth(1).unwrap_or_default();
            is_model
                && ["vswitch", "iswitch"]
                    .iter()
                    .any(|k| kind.eq_ignore_ascii_case(k))
        });
        match wanted {
            Compatibility::Ngspice | Compatibility::HSpice if has_switches => Compatibility::PSpice,
            Compatibility::LTspice if has_switches => Compatibility::PSpiceAndLTspice,
            wanted => wanted,
        }
    }

    /// What to know about a run with these changes: start values and values of sources that it does not use, and another mode
    /// for its models.
    #[cfg(any(test, not(target_family = "wasm")))]
    pub(crate) fn advice(
        &self,
        analysis: &Analysis,
        changes: &[Change],
        wanted: Compatibility,
    ) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let starts = analysis.arguments().any(|a| a.eq_ignore_ascii_case("uic"));
        if analysis.kind() == Kind::Transient && !starts {
            let changed = |name: &str| {
                let is_start = |c: &&Change| {
                    c.parameter
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case("ic"))
                };
                let mut changes = changes.iter().filter(is_start);
                changes.any(|c| self.element(&c.name) == Some(name))
            };
            let lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
            let names = lines.filter_map(|line| {
                let name = line.split_whitespace().next()?;
                let has_start = name
                    .starts_with(|c: char| "CLDQMJZ".contains(c.to_ascii_uppercase()))
                    && (place_of(line, "ic").is_some() || changed(name));
                has_start.then_some(name)
            });
            let names: Vec<&str> = names.collect();
            if !names.is_empty() {
                out.push(Diagnostic::warning(
                    codes::INITIAL,
                    format!(
                        "The initial values of {} are not used, for the analysis starts at the operating point. Start it at the \
                         initial conditions: {analysis} with uic at its end",
                        names.join(", ")
                    ),
                ));
            }
        }
        if analysis.kind() == Kind::Transient {
            let of_dc = changes.iter().filter(|c| {
                let parameter = c.parameter.as_deref();
                parameter.is_none_or(|p| p.eq_ignore_ascii_case("dc"))
                    && (is_plain(c.value.trim()) || number::schematic(&c.value).is_some())
            });
            let told = of_dc.filter_map(|c| self.without_dc(&c.name));
            out.extend(told.map(|text| Diagnostic::warning(codes::NO_EFFECT, text)));
        } else {
            let told = changes
                .iter()
                .filter_map(|c| self.only_in_transient(&c.name, c.parameter.as_deref()?));
            out.extend(told.map(|text| Diagnostic::warning(codes::NO_EFFECT, text)));
        }
        if self.compatibility(wanted) != wanted {
            out.push(Diagnostic::warning(
                codes::SWITCH,
                "The netlist has switch models of PSpice, so the models were read as those of PSpice. KiCad's own simulator needs \
                 its PSpice mode for them",
            ));
        }
        out
    }

    fn note(&mut self, code: &str, text: impl Into<String>) {
        let note = Diagnostic::warning(code, text);
        // A library can have the same line for each of its models.
        if !self.notes.iter().any(|n| n.message == note.message) {
            self.notes.push(note);
        }
    }

    /// Takes in the lines of the netlist, or of `file`.
    fn take(
        &mut self,
        text: &str,
        file: Option<&str>,
        folder: &str,
        reader: &mut Reader<'_>,
    ) -> Result<(), Error> {
        let lines = joined(text);
        let mut control = false;
        // The section of a library that the lines are in.
        let mut section: Option<String> = None;
        let wanted = reader.open.last().and_then(|(_, s)| s.clone());
        for (i, line) in lines.iter().enumerate() {
            let word = first_word(line);
            if word == ".control" {
                if let Some(path) = file {
                    return Err(Error::Unsafe(format!(
                        "{path} has a .control section, which can run programs: take it out of the file"
                    )));
                }
                control = true;
                self.note(
                    codes::CONTROL,
                    "The .control section of the netlist is not run",
                );
                continue;
            }
            if word == ".endc" {
                control = false;
                continue;
            }
            if control {
                continue;
            }
            refuse_programs(line, file.unwrap_or("the netlist"))?;
            if word == ".endl" {
                section = None;
                continue;
            }
            if word == ".lib"
                && let Some(name) = section_of(line)
            {
                // `.lib NAME` begins a section when one ends behind it, and is the name of a file otherwise.
                let mut behind = lines.iter().skip(i + 1).map(|l| first_word(l));
                if behind.any(|w| w == ".endl") {
                    section = Some(name.to_ascii_lowercase());
                    continue;
                }
            }
            if section.is_some() && section != wanted {
                continue;
            }
            match word.as_str() {
                // Text behind the end of a file counts as well: some libraries have one in the middle.
                ".end" if file.is_none() => break,
                ".end" | ".title" | ".plot" | ".print" | ".width" | ".four" => {}
                ".step" if file.is_none() => match Sweep::of_step(line) {
                    Ok(sweep) => self.sweeps.push(sweep),
                    Err(why) => self.note(codes::STEP, format!("Left out: {line}. {why}")),
                },
                ".temp" if file.is_none() && line.split_whitespace().count() > 2 => {
                    self.sweeps.extend(Sweep::of_temp(line));
                }
                ".mc" | ".wcase" => self.note(
                    codes::TOLERANCE,
                    format!("ngspice has no {word}: give tolerances to the run. Left out: {line}"),
                ),
                ".include" | ".lib" => {
                    if let Some((path, rest)) = file_of(line) {
                        let part = rest.split_whitespace().next().map(str::to_ascii_lowercase);
                        let part = part.filter(|_| word == ".lib");
                        self.include(beside(folder, path), part, reader)?;
                    }
                }
                _ => match Analysis::of_line(line) {
                    Some(analysis) if file.is_none() => self.analyses.push(analysis?),
                    Some(_) => {}
                    None if word.starts_with('.') && !CARDS.contains(&word.as_str()) => self.note(
                        codes::UNKNOWN,
                        format!(
                            "{} has a line {word}, which is left out",
                            file.unwrap_or("The netlist")
                        ),
                    ),
                    None => self.lines.push(line.clone()),
                },
            }
        }
        Ok(())
    }

    fn include(
        &mut self,
        path: String,
        section: Option<String>,
        reader: &mut Reader<'_>,
    ) -> Result<(), Error> {
        let one = (path, section);
        // A subcircuit that is there twice is an error for ngspice.
        if reader.open.contains(&one) || !reader.done.insert(one.clone()) {
            return Ok(());
        }
        if reader.done.len() > MOST_FILES {
            return Err(Error::Unsafe(format!(
                "the netlist includes more than {MOST_FILES} files"
            )));
        }
        let path = one.0.clone();
        let bytes = (reader.read)(&path).ok_or_else(|| Error::Missing(path.clone()))?;
        reader.size += bytes.len();
        if reader.size > MOST_TEXT {
            return Err(Error::Unsafe(
                "the files that the netlist includes are too large".to_owned(),
            ));
        }
        if !self.files.contains(&path) {
            self.files.push(path.clone());
        }
        reader.open.push(one);
        let text = String::from_utf8_lossy(&bytes);
        let done = self.take(&text, Some(&path), folder_of(&path), reader);
        reader.open.pop();
        done
    }

    /// The names of the elements on the top level, as the netlist writes them.
    pub fn elements(&self) -> impl Iterator<Item = &str> {
        let all = outside(&self.lines).filter_map(|i| self.lines.get(i)?.split_whitespace().next());
        all.filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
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
    /// [`Error::Change`] for a change that does not fit the netlist, and [`Error::Analysis`] for an analysis of a net or
    /// source that is not there.
    pub fn text(
        &self,
        analysis: &Analysis,
        changes: &[Change],
        probes: Probes,
    ) -> Result<String, Error> {
        let lines = self.changed_lines(changes)?;
        let command = self.line_for(analysis)?;
        Ok(self.render(&lines, analysis.kind(), &command, probes))
    }

    /// Analyses of one variant share the same changes. An unchanged variant borrows the original.
    pub(crate) fn changed_lines(&self, changes: &[Change]) -> Result<Cow<'_, [String]>, Error> {
        let mut lines = Cow::Borrowed(self.lines.as_slice());
        for change in changes {
            self.change(lines.to_mut(), change)?;
        }
        Ok(lines)
    }

    pub(crate) fn render(
        &self,
        lines: &[String],
        kind: Kind,
        command: &str,
        probes: Probes,
    ) -> String {
        let mut lines = Cow::Borrowed(lines);
        if kind == Kind::Distortion {
            self.give_tones(lines.to_mut());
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
        for line in lines.iter().chain(&own) {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(".save all\n");
        out.push_str(command);
        out.push_str("\n.end\n");
        out
    }

    /// How many sources are ports for S-parameters.
    #[cfg(any(test, not(target_family = "wasm")))]
    pub(crate) fn ports(&self) -> usize {
        let lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
        let is_port = |line: &&String| {
            is_source(line)
                && source_options(line)
                    .flat_map(|w| w.split('='))
                    .any(|w| w.eq_ignore_ascii_case("portnum"))
        };
        lines.filter(is_port).count()
    }

    /// Distortion needs to know which sources have its tones, which schematics have no word for. Without any the small signals
    /// of `.ac` are the first tone.
    fn give_tones(&self, lines: &mut [String]) {
        let sources = || outside(&self.lines);
        let has_tone = |line: &String| {
            is_source(line) && source_options(line).any(|w| w.eq_ignore_ascii_case("distof1"))
        };
        if sources().any(|i| lines.get(i).is_some_and(has_tone)) {
            return;
        }
        for i in sources() {
            let Some(line) = lines.get_mut(i).filter(|l| is_source(l)) else {
                continue;
            };
            let size = {
                let mut options = source_options(line);
                if !options.any(|w| w.eq_ignore_ascii_case("ac")) {
                    continue;
                }
                options.next().filter(|w| number::parse(w).is_some())
            };
            let tone = format!(" distof1 {}", size.unwrap_or("1"));
            line.push_str(&tone);
        }
    }

    fn change(&self, lines: &mut Vec<String>, change: &Change) -> Result<(), Error> {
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
        if is_source_function(value) && self.element(&change.name).is_none() {
            return Err(fail(format!("{} is no source", change.name)));
        }
        // A number means what it means on a schematic: 10M is ten million.
        let number = number::schematic(value).map(number::written);
        let value = number.as_deref().unwrap_or(value);
        if let Some(name) = net_of(&change.name) {
            return self.start_at(lines, name, value, change.parameter.is_some());
        }
        let parameter = change.parameter.as_deref();
        let Some(at) = self.line_of(&change.name) else {
            if change.name.eq_ignore_ascii_case(TEMPERATURE) && parameter.is_none() {
                // Later changes use the original line numbers. Removing a .temp
                // before a component would make them edit the next component.
                let places: Vec<_> = outside(lines)
                    .filter(|&i| first_word(&lines[i]) == ".temp")
                    .collect();
                for i in places {
                    lines[i].clear();
                }
                lines.push(format!(".temp {value}"));
                return Ok(());
            }
            return Err(fail(format!(
                "the netlist has no element, .model or .param {}",
                change.name
            )));
        };
        let line = lines
            .get_mut(at)
            .ok_or_else(|| fail(format!("the netlist has no {}", change.name)))?;
        match place_in(line, &change.name, parameter) {
            Place::At(at) => line.replace_range(at, value),
            Place::New(parameter) => *line = format!("{line} {parameter}={value}"),
            Place::Whole if is_plain(value) && is_source(line) => {
                // The source has no DC value yet, and the rest of it stays.
                let (head, rest) = line.split_at(head_of(line));
                *line = format!("{head} DC {value}{rest}");
            }
            Place::Whole => line.replace_range(head_of(line).., &format!(" {value}")),
            Place::None(why) => return Err(fail(why)),
        }
        // A source that is given as a whole loses what it had.
        if !is_plain(value) && parameter.is_none() && is_source(line) {
            *line = format!("{} {value}", line.get(..head_of(line)).unwrap_or_default());
        }
        Ok(())
    }

    /// Has a net start with a voltage.
    fn start_at(
        &self,
        lines: &mut Vec<String>,
        name: &str,
        value: &str,
        has_parameter: bool,
    ) -> Result<(), Error> {
        if has_parameter || !is_plain(value) {
            return Err(Error::Change(format!(
                "V({name}) is the voltage that a net starts with: give a number"
            )));
        }
        let net = self
            .net(name)
            .ok_or_else(|| Error::Change(format!("the netlist has no net {name}")))?;
        // ngspice takes only one of two values for a net.
        if let Some((i, at)) = initial_voltage(lines, name) {
            lines[i].replace_range(at, value);
        } else {
            lines.push(format!(".ic v({net})={value}"));
        }
        Ok(())
    }

    /// The line of an element, a `.model` or a `.param` outside of the subcircuits, in this order.
    fn line_of(&self, name: &str) -> Option<usize> {
        let words = |i: usize| self.lines.get(i).map(|l| l.split_whitespace());
        if let Some(element) = self.element(name) {
            return outside(&self.lines)
                .find(|i| words(*i).and_then(|mut w| w.next()) == Some(element));
        }
        let is_model = |i: &usize| {
            words(*i).is_some_and(|mut w| {
                w.next().is_some_and(|w| w.eq_ignore_ascii_case(".model"))
                    && w.next().is_some_and(|w| w.eq_ignore_ascii_case(name))
            })
        };
        outside(&self.lines).find(is_model).or_else(|| {
            outside(&self.lines).find(|i| {
                let line = self
                    .lines
                    .get(*i)
                    .filter(|l| first_word(l).starts_with(".param"));
                line.is_some_and(|l| place_of(l, name).is_some())
            })
        })
    }

    /// Whether the value of an element depends on the voltages, currents or time of the circuit, as that of a switch which is
    /// written as the formula of a resistor.
    pub fn is_behavioral(&self, name: &str) -> bool {
        let Some(value) = self.value(name, None) else {
            return false;
        };
        let value = value.to_ascii_lowercase();
        let mut from = 0;
        let mut names = value.split_inclusive(|c: char| !c.is_alphanumeric() && c != '_');
        names.any(|part| {
            from += part.len();
            let name = part.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
            let is_call = part.ends_with('(')
                || value
                    .get(from..)
                    .is_some_and(|rest| rest.trim_start().starts_with('('));
            matches!(name, "time" | "temper" | "hertz") || is_call && matches!(name, "v" | "i")
        })
    }

    /// The text of a value as the netlist has it, by the names of a [`Change`]. `None` when it has no such value.
    pub fn value(&self, name: &str, parameter: Option<&str>) -> Option<&str> {
        if let Some(net) = net_of(name) {
            let (i, at) = initial_voltage(&self.lines, net)?;
            return self.lines.get(i)?.get(at);
        }
        let Some(line) = self.line_of(name).and_then(|i| self.lines.get(i)) else {
            let is_temperature = name.eq_ignore_ascii_case(TEMPERATURE) && parameter.is_none();
            return is_temperature.then(|| {
                let mut lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
                lines
                    .find(|l| first_word(l) == ".temp")
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("27")
            });
        };
        match place_in(line, name, parameter) {
            Place::At(at) => line.get(at),
            _ => None,
        }
    }
}

/// The line and value of a top-level initial condition. A model can have
/// an unrelated local net with exactly the same name.
fn initial_voltage(lines: &[String], name: &str) -> Option<(usize, std::ops::Range<usize>)> {
    let wanted = folded(name);
    outside(lines).find_map(|i| {
        let line = lines.get(i).filter(|l| first_word(l) == ".ic")?;
        let own = start_values(line)
            .into_iter()
            .find(|s| folded(s.net) == wanted)?;
        Some((i, own.value))
    })
}

/// The net in `V(/out)`. `None` for anything else, a difference of two nets among them.
pub fn net_of(name: &str) -> Option<&str> {
    let inner = name.trim().strip_prefix(['V', 'v'])?.trim_start();
    let inner = inner.strip_prefix('(')?.strip_suffix(')')?.trim();
    (!inner.is_empty() && !inner.contains([',', '='])).then_some(inner)
}

/// A start value in an `.ic` or `.nodeset` line, as [`start_values`] finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartValue<'l> {
    /// The net.
    pub net: &'l str,
    /// The place of all of `V(/out)=3` in the line.
    pub whole: std::ops::Range<usize>,
    /// The place of the voltage.
    pub value: std::ops::Range<usize>,
}

/// The start values of an `.ic` or `.nodeset` line.
///
/// ```
/// let line = ".ic V(/out)=3 v(/in) = {Vin}";
/// let all = spice_run::deck::start_values(line);
/// assert_eq!((all[0].net, &line[all[0].value.clone()]), ("/out", "3"));
/// assert_eq!(&line[all[1].whole.clone()], "v(/in) = {Vin}");
/// ```
pub fn start_values(line: &str) -> Vec<StartValue<'_>> {
    let mut out = Vec::new();
    for (equals, _) in line.match_indices('=') {
        let before = line.get(..equals).unwrap_or_default().trim_end();
        let net = before.strip_suffix(')').and_then(|before| {
            let open = before.to_ascii_lowercase().rfind("v(")?;
            Some((open, before.get(open + 2..)?.trim()))
        });
        let rest = line.get(equals + 1..).unwrap_or_default();
        let start = equals + 1 + (rest.len() - rest.trim_start().len());
        if let (Some((open, net)), Some(value)) = (net, words(rest).next()) {
            let end = start + value.len();
            out.push(StartValue {
                net,
                whole: open..end,
                value: start..end,
            });
        }
    }
    out
}

/// The places of the lines that are outside of subcircuits.
fn outside(lines: &[String]) -> impl Iterator<Item = usize> {
    let mut depth = 0_usize;
    lines.iter().enumerate().filter_map(move |(i, line)| {
        match first_word(line).as_str() {
            ".subckt" => depth += 1,
            ".ends" => {
                depth = depth.saturating_sub(1);
                return None;
            }
            _ => {}
        }
        (depth == 0).then_some(i)
    })
}

fn is_source_function(text: &str) -> bool {
    text.contains('(') && !is_plain(text)
}

/// Where a line has a value of an element, a `.model` or a `.param`.
fn place_in(line: &str, name: &str, parameter: Option<&str>) -> Place {
    if !line.starts_with('.') {
        return place_in_element(line, parameter);
    }
    if first_word(line) != ".model" {
        return match (parameter, place_of(line, name)) {
            (None, Some(at)) => Place::At(at),
            _ => Place::None(format!(
                "{name} is a .param, which has no parameters of its own"
            )),
        };
    }
    let Some(parameter) = parameter else {
        return Place::None(format!("{name} is a .model: name the parameter to change"));
    };
    place_of(line, parameter).map_or_else(
        || Place::None(format!("the .model {name} gives no {parameter}")),
        Place::At,
    )
}

/// The files that a netlist includes, while they are read.
struct Reader<'r> {
    read: &'r mut dyn FnMut(&str) -> Option<Vec<u8>>,
    size: usize,
    /// The files that are being read, one inside the other, each with the section that is asked for.
    open: Vec<(String, Option<String>)>,
    done: HashSet<(String, Option<String>)>,
}

/// Where the line of an element has a value.
enum Place {
    At(std::ops::Range<usize>),
    /// It has none, and `name=value` at the end of the line gives it.
    New(String),
    /// All behind the nodes is the value.
    Whole,
    /// There is no such value, for this reason.
    None(String),
}

fn is_source(line: &str) -> bool {
    line.starts_with(['V', 'v', 'I', 'i'])
}

/// A node can itself be named AC, DC, or any other keyword of the source.
fn source_options(line: &str) -> impl Iterator<Item = &str> {
    words(line).skip(3)
}

/// A number or an expression in braces or quotes.
fn is_plain(text: &str) -> bool {
    number::parse(text).is_some() || text.starts_with(['{', '\''])
}

/// The words of a line with their places.
fn placed(line: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let mut from = 0;
    let all = words(line).filter_map(|word| {
        let start = from + line.get(from..)?.find(word)?;
        from = start + word.len();
        Some((start..from, word))
    });
    all.collect()
}

/// The end of the name and the two nodes of an element.
fn head_of(line: &str) -> usize {
    placed(line).get(2).map_or(line.len(), |(at, _)| at.end)
}

fn place_in_element(line: &str, parameter: Option<&str>) -> Place {
    let words = placed(line);
    let name = words.first().map_or("", |(_, name)| *name);
    let letter = name.chars().next().unwrap_or_default().to_ascii_uppercase();
    // KiCad calls the value of a resistor `r`.
    let own =
        |p: &str| matches!(letter, 'R' | 'C' | 'L') && p.eq_ignore_ascii_case(&letter.to_string());
    let Some(parameter) = parameter.filter(|p| !own(p)) else {
        if !matches!(letter, 'R' | 'C' | 'L' | 'V' | 'I') {
            return Place::None(format!(
                "{name} is no resistor, capacitor, inductor or source: name the parameter to change"
            ));
        }
        if is_source(line) {
            return place_in_source(line, "dc").map_or(Place::Whole, Place::At);
        }
        // In `R='time < 5m ? 1G : 10m'` all of the formula is the value.
        let named = place_of(line, &letter.to_string());
        let plain = || words.iter().skip(3).find(|(_, word)| is_plain(word));
        return named
            .or_else(|| plain().map(|(at, _)| at.clone()))
            .map_or(Place::Whole, Place::At);
    };
    if let Some(at) = place_of(line, parameter) {
        return Place::At(at);
    }
    if is_source(line) {
        return place_in_source(line, parameter).map_or_else(
            || Place::None(format!("{name} has no {parameter} in the netlist")),
            Place::At,
        );
    }
    Place::New(parameter.to_owned())
}

/// The place of `dc`, `ac` or an argument of the function of a source, by its name in [`element`].
fn place_in_source(line: &str, parameter: &str) -> Option<std::ops::Range<usize>> {
    let all = placed(line);
    let mut words = all.iter().skip(3);
    for known in ["dc", "ac"] {
        if parameter.eq_ignore_ascii_case(known) {
            let behind = words
                .skip_while(|(_, w)| !w.eq_ignore_ascii_case(known))
                .nth(1);
            let bare = all.get(3).filter(|(_, w)| known == "dc" && is_plain(w));
            return behind
                .filter(|(_, w)| is_plain(w))
                .or(bare)
                .map(|(at, _)| at.clone());
        }
    }
    let (at, word) = words.find(|(_, w)| w.contains('(') && w.ends_with(')'))?;
    let (function, inner) = word.split_once('(')?;
    let parameters = element::of_kicad(line.get(..1)?, function)?.parameters;
    let index = parameters
        .iter()
        .position(|p| p.key.eq_ignore_ascii_case(parameter))?;
    let start = at.start + function.len() + 1;
    let inner = inner.strip_suffix(')')?;
    let inner = placed(inner);
    let (argument, _) = inner.get(index)?;
    Some(start + argument.start..start + argument.end)
}

/// Where the value of `name=` is in a line.
fn place_of(line: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut at = 0;
    while let Some(equals) = line.get(at..)?.find('=').map(|i| at + i) {
        let before = line.get(..equals)?.trim_end();
        let key = before
            .rsplit(|c: char| c.is_whitespace() || matches!(c, ',' | '('))
            .next()?;
        let rest = line.get(equals + 1..)?;
        let start = equals + 1 + (rest.len() - rest.trim_start().len());
        if key.eq_ignore_ascii_case(name) {
            let value = words(line.get(start..)?).next().unwrap_or_default();
            // The value ends at a comma or at the bracket of the `.model`.
            let mut depth = 0_i32;
            let mut is_quoted = false;
            let end = value.find(|c: char| {
                is_quoted ^= c == '\'';
                match c {
                    _ if is_quoted => return false,
                    '(' | '{' => depth += 1,
                    ')' | '}' => depth -= 1,
                    _ => {}
                }
                depth < 0 || depth == 0 && c == ','
            });
            return Some(start..start + end.unwrap_or(value.len()));
        }
        at = equals + 1;
    }
    None
}

/// The lines without comments and with each continuation line behind the one that it continues.
fn joined(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // ngspice ends a line at other places than this would, and skips what cannot be seen.
    let plain = text
        .replace('\r', "\n")
        .replace(|c: char| c.is_control() && c != '\n', " ");
    for line in plain.lines() {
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
        (".endl", ".endl"),
        (".inc", ".include"),
        (".lib", ".lib"),
    ] {
        if word.starts_with(start) {
            return whole.to_owned();
        }
    }
    word
}

/// The file that an include line names, and what stands behind it.
fn file_of(line: &str) -> Option<(&str, &str)> {
    let (_, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
    let (path, behind) = if let Some(quote) = quote {
        rest.get(1..)?.split_once(quote)?
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        rest.split_at(end)
    };
    (!path.is_empty()).then_some((path, behind))
}

/// The name in `.lib NAME`, which begins a section of a library unless it is a file.
fn section_of(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace().skip(1);
    words.next().filter(|_| words.next().is_none())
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
            (path == "lib/models/diode.mod").then(|| {
                b".model D D(IS=1n)\n* note\n.lib TT\nRX a b 1\n.endl\n.backanno\n.end".to_vec()
            })
        };
        Deck::read(text, "lib", &mut files)
    }

    #[test]
    fn workbook_options_follow_the_parsed_circuit_once() {
        let mut deck =
            deck("* .opt seed=1\n.option reltol=0.01\n.end ; done\n.opt ignored").unwrap();
        let options = [
            ".opt seed=1",
            ".option reltol=0.01",
            ".OPTIONS method=gear ; a note",
            "+ maxord=2",
            ".save x",
            ".opt seed=1",
        ];
        deck.add_options(&options).unwrap();
        deck.add_options(&options).unwrap();
        assert_eq!(
            deck.lines,
            [
                ".option reltol=0.01",
                ".opt seed=1",
                ".OPTIONS method=gear maxord=2"
            ]
        );

        let before = deck.clone();
        assert!(matches!(
            deck.add_options(&[".option new", ".opt d_process"]),
            Err(Error::Unsafe(_))
        ));
        assert_eq!(deck, before);
    }

    #[test]
    fn distortion_takes_the_small_signals_as_its_tone() {
        let text = |netlist: &str, line: &str| {
            let deck = deck(netlist).unwrap();
            let analysis = line.parse().unwrap();
            deck.text(&analysis, &[], Probes::default()).unwrap()
        };
        let plain = "V1 ac 0 DC 1 AC 0.5\nV2 AC 0 5\nR1 ac b 1";
        let asked = text(plain, ".disto dec 2 10 1k");
        assert!(asked.contains("AC 0.5 distof1 0.5\nV2 AC 0 5\n"), "{asked}");
        assert!(!text(plain, ".ac dec 2 10 1k").contains("distof1"));
        let own = "V1 a 0 AC 1 distof1 2\nV2 b 0 AC 1";
        assert!(text(own, ".disto dec 2 10 1k").contains("AC 1\n"));
    }

    #[test]
    fn the_ports_of_a_circuit_are_counted() {
        let netlist = "V1 a 0 DC 0 AC 1 portnum 1 z0 50\nV2 b 0 DC 0 PORTNUM=2\nV3 portnum 0 1\nR1 a b 1\n.subckt s x\nV9 x 0 0 portnum 3\n.ends";
        assert_eq!(deck(netlist).unwrap().ports(), 2);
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
        assert_eq!(deck.notes[1].code, codes::CONTROL);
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
        // ngspice gets the lines of the file and not the file, without the section that nobody asked for.
        assert!(
            text.contains(".title PCB simulation\n.model D D(IS=1n)\n.param gain=2"),
            "{text}"
        );
        assert!(!text.contains(".include") && !text.contains("RX") && !text.contains("note"));
        assert_eq!(deck.notes[0].code, codes::UNKNOWN);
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
    fn a_file_cannot_hide_commands_from_the_check() {
        // Each of these made ngspice 42 run a program when it opened the file itself.
        let all = [
            (
                "a.lib",
                ".model D D\n*# shell ls\nR1 a b 1\n.con\rtrol\nshell ls\n.endc\n.lib next\n",
            ),
            ("next", "R2 a b 2\n.exec ls\n"),
        ];
        let mut read = |path: &str| {
            let found = all.iter().find(|(name, _)| *name == path);
            found.map(|(_, text)| text.as_bytes().to_vec())
        };
        let deck = Deck::read(".include a.lib\nV1 a 0 1", "", &mut read).unwrap();
        assert_eq!(deck.files, ["a.lib", "next"]);
        let text = deck
            .text(&".op".parse().unwrap(), &[], Probes::default())
            .unwrap();
        for hidden in ["*#", ".con", ".exec", ".lib", ".include"] {
            assert!(!text.contains(hidden), "{text}");
        }
        assert!(
            text.contains("R1 a b 1\n") && text.contains("R2 a b 2\n"),
            "{text}"
        );
        let mut evil = |_: &str| Some(b"R1 a b 1\r.control\rshell ls\r.endc".to_vec());
        let read = Deck::read(".include a.lib", "", &mut evil);
        assert!(matches!(read, Err(Error::Unsafe(_))), "{read:?}");
    }

    #[test]
    fn a_section_of_a_library_is_taken_alone() {
        let library = b".param all=1\n.lib TT\n.param v=1\n.endl\n.lib FF\n.param v=2\n.lib 'm.lib' TT\n.endl FF\n".to_vec();
        let mut read = |_: &str| Some(library.clone());
        let deck = Deck::read(".lib 'm.lib' ff\n.op", "", &mut read).unwrap();
        // The section asks for another one of the same file.
        assert_eq!(
            deck.lines,
            [".param all=1", ".param v=2", ".param all=1", ".param v=1"]
        );
    }

    #[test]
    fn values_are_changed_for_a_run() {
        let deck = deck(NETLIST).unwrap();
        let run = |c: Change| deck.text(&".op".parse().unwrap(), &[c], Probes::default());
        for (c, line) in [
            (change("r1", None, "2k"), "R1 in out 2000\n"),
            (
                change("V1", None, "PULSE(0 5 0)"),
                "V1 in GND PULSE(0 5 0)\n",
            ),
            (change("Q2", Some("w"), "2u"), "MQ2 d g s __Q2 W=2e-6\n"),
            (
                change("U1", Some("GAIN"), "{a + b}"),
                "XU1 in out amp gain={a + b}\n",
            ),
            (
                change("Q2", Some("L"), "1u"),
                "MQ2 d g s __Q2 W=1u L=1e-6\n",
            ),
            (change("cap", None, "2n"), ".param gain=2 cap = 2e-9\n"),
            // As on a schematic: SPICE would read a thousandth.
            (change("R1", Some("r"), "10M"), "R1 in out 1e7\n"),
            (change("V1", None, "5"), "V1 in GND DC 5 SIN( 0 1 1k )\n"),
            (
                change("V1", Some("ampl"), "2"),
                "V1 in GND DC 0 SIN( 0 2 1k )\n",
            ),
            (change("D", Some("is"), "2n"), ".model D D(IS=2e-9)\n"),
            (change("TEMP", None, "85"), ".temp 85\n"),
        ] {
            assert!(run(c).unwrap().contains(line), "{line}");
        }
        for c in [
            change("U1", None, "1"),
            change("V1", Some("gain"), "1"),
            change("D", None, "1"),
            change("D", Some("BV"), "1"),
            change("R77", None, "1"),
            change("R1", None, ""),
            change("R1", None, "1\n.control"),
            change("R1", Some("x\n.control"), "1"),
        ] {
            assert!(matches!(run(c.clone()), Err(Error::Change(_))), "{c:?}");
        }
    }

    #[test]
    fn source_changes_keep_nodes_named_after_options() {
        let deck = deck("V1 DC 0 DC 2 SIN(0 1 1k)\nI1 ac 0 AC 3\nV2 dc 0 4").unwrap();
        assert_eq!(deck.value("V1", Some("dc")), Some("2"));
        assert_eq!(deck.value("I1", Some("ac")), Some("3"));
        let changes = [
            change("V1", None, "5"),
            change("I1", Some("ac"), "6"),
            change("V2", Some("DC"), "7"),
        ];
        let text = deck
            .text(&".op".parse().unwrap(), &changes, Probes::default())
            .unwrap();
        assert!(
            text.contains("V1 DC 0 DC 5 SIN(0 1 1k)\nI1 ac 0 AC 6\nV2 dc 0 7\n"),
            "{text}"
        );
    }

    #[test]
    fn a_change_of_the_temperature_leaves_the_others_at_their_parts() {
        let deck = deck(".temp 50\nV1 in 0 10\nR1 in out 1k\nR2 out 0 1k").unwrap();
        let changes = [change("TEMP", None, "25"), change("R1", None, "3k")];
        let text = deck
            .text(&".op".parse().unwrap(), &changes, Probes::default())
            .unwrap();
        assert!(
            text.contains("V1 in 0 10\nR1 in out 3000\nR2 out 0 1k\n"),
            "{text}"
        );
        assert!(
            text.contains(".temp 25\n") && !text.contains(".temp 50"),
            "{text}"
        );
    }

    #[test]
    fn a_formula_is_one_value() {
        let deck = deck(
            "R9 in out R='time < 5m ? 1G : 10m'\nR8 a b r = 'i(V1) > 10m ? 1 : 2' tc1=5m\nC1 a b C=1u ic = 5\nR1 a b {R}\nR2 a b {2*V(a)}\nR3 a b {rev(2)*timer}",
        )
        .unwrap();
        for (name, value, is_behavioral) in [
            ("R9", "'time < 5m ? 1G : 10m'", true),
            ("R8", "'i(V1) > 10m ? 1 : 2'", true),
            ("C1", "1u", false),
            ("R1", "{R}", false),
            ("R2", "{2*V(a)}", true),
            ("R3", "{rev(2)*timer}", false),
        ] {
            assert_eq!(deck.value(name, None), Some(value));
            assert_eq!(deck.is_behavioral(name), is_behavioral, "{name}");
        }
        let changes = [change("R9", None, "2k"), change("R8", Some("r"), "3")];
        let text = deck
            .text(&".op".parse().unwrap(), &changes, Probes::default())
            .unwrap();
        assert!(
            text.contains("R9 in out R=2000\nR8 a b r = 3 tc1=5m\n"),
            "{text}"
        );
    }

    #[test]
    fn nets_start_with_a_voltage() {
        let netlist = "V1 /in 0 1\nR1 /in Net-_C1-Pad1_ 1k\nC1 Net-_C1-Pad1_ 0 1u ic=5\n.ic V(/in)=1 v( net-_c1-pad1_ ) = {a + b}";
        let deck = deck(netlist).unwrap();
        assert_eq!(deck.notes, []);
        assert_eq!(deck.value("V(Net-(C1-Pad1))", None), Some("{a + b}"));
        let run = |c: Change| deck.text(&".op".parse().unwrap(), &[c], Probes::default());
        for (c, line) in [
            (
                change("v(Net-(C1-Pad1))", None, "3"),
                ".ic V(/in)=1 v( net-_c1-pad1_ ) = 3\n",
            ),
            (change("V(/IN)", None, "4k7"), ".ic V(/in)=4700 v("),
            (change("V(0)", None, "1"), "+ b}\n.ic v(0)=1\n"),
            (change("C1", Some("ic"), "2"), " 1u ic=2\n"),
        ] {
            let text = run(c).unwrap();
            assert!(text.contains(line), "{line} in {text}");
        }
        for c in [
            change("V(/out)", None, "1"),
            change("V(1k)", None, "1"),
            change("V(/in)", None, "SIN(0 1 1k)"),
            change("V(/in)", Some("ic"), "1"),
            change("V(/in,0)", None, "1"),
        ] {
            assert!(matches!(run(c.clone()), Err(Error::Change(_))), "{c:?}");
        }
        let missing = Deck::read("R1 a 0 1\n.nodeset v(b)=1 v(x1.b)=2", "", &mut |_| None).unwrap();
        assert!(
            missing.notes[0].message.contains("no net b,"),
            "{:?}",
            missing.notes
        );
    }

    #[test]
    fn changes_keep_local_nets_and_the_order_of_components() {
        let model = ".subckt cell a\nR2 a out 2k\n.ic V(out)=8\n.ends";
        let top = format!("{model}\n.temp 27\nC1 out 0 1u\nR1 out 0 1k");
        for extra in ["", "\n.ic V(out)=2"] {
            let circuit = deck(&format!("{top}{extra}")).unwrap();
            let expected = (!extra.is_empty()).then_some("2");
            assert_eq!(circuit.value("V(out)", None), expected);
            let changes = [
                change("TEMP", None, "85"),
                change("C1", Some("ic"), "3"),
                change("V(out)", None, "4"),
            ];
            let analysis = ".tran 1u 1m uic".parse().unwrap();
            let text = circuit
                .text(&analysis, &changes, Probes::default())
                .unwrap();
            assert!(text.contains(model), "{text}");
            assert!(text.contains("C1 out 0 1u ic=3\nR1 out 0 1k\n"), "{text}");
            assert!(
                text.to_ascii_lowercase().contains(".ic v(out)=4\n"),
                "{text}"
            );
            assert_eq!(text.matches(".temp ").count(), 1);
            assert!(text.contains(".temp 85\n"));
        }
    }

    #[test]
    fn start_values_that_are_not_used_are_told() {
        let deck = deck("C1 a 0 1u ic=5\nL1 a 0 1m\nS1 a 0 a 0 sw on\nXU1 a amp ic=1").unwrap();
        let said = |line: &str, changes: &[Change]| {
            let all = deck.advice(&line.parse().unwrap(), changes, Compatibility::Ngspice);
            all.iter().map(|n| n.message.clone()).collect::<String>()
        };
        assert!(said(".tran 1u 1m", &[]).contains("values of C1 are not used"));
        let coil = change("l1", Some("IC"), "1");
        assert!(said(".tran 1u 1m", &[coil]).contains("values of C1, L1 are"));
        assert_eq!(said(".tran 1u 1m uic", &[]), "");
        assert_eq!(said(".ac dec 2 10 1k", &[]), "");
    }

    #[test]
    fn an_analysis_names_the_nets_and_sources_of_the_netlist() {
        let deck = deck(
            "VBT1 /in 0 1\nR1 /in Net-_C1-Pad1_ 1k\nR2 Net-_C1-Pad1_ 0 1k\nXU1 /in 0 amp\nV1 /b 0 1\nR3 2 0 10",
        )
        .unwrap();
        let line = |text: &str| {
            let line = deck.line_for(&text.parse().unwrap());
            line.map_err(|e| e.to_string())
        };
        for (asked, given) in [
            (".tf V(net-(C1-Pad1)) BT1", ".tf v(Net-_C1-Pad1_) VBT1"),
            (".sens v(Net-(C1-Pad1), /IN)", ".sens v(Net-_C1-Pad1_,/in)"),
            (".tf i(BT1) V1", ".tf i(VBT1) V1"),
            (".tf v(2) V1", ".tf v(2) V1"),
            (
                ".noise v(/in,0) bt1 dec 10 1 1k",
                ".noise v(/in,0) VBT1 dec 10 1 1k",
            ),
            (
                ".pz /in GND V(Net-(C1-Pad1)) 0 vol pz",
                ".pz /in GND Net-_C1-Pad1_ 0 vol pz",
            ),
            (".dc BT1 0 5 1 temp 0 50 25", ".dc VBT1 0 5 1 temp 0 50 25"),
            (".dc R1 1k 2k 500", ".dc R1 1k 2k 500"),
            (".sens v(U1.mid)", ".sens v(XU1.mid)"),
            (".tran 1u {2 * 1m} uic", ".tran 1u {2 * 1m} uic"),
            (".op", ".op"),
        ] {
            assert_eq!(line(asked).as_deref(), Ok(given));
        }
        for (asked, says) in [
            (".tf v(/typo) V1", "no net /typo"),
            (".tf v(1k) V1", "no net 1k"),
            (".sens v(1)", "no net 1"),
            (".tf v(/in) V9", "no source V9"),
            (".tf v(/in) R1", "no source R1"),
            (".pz /in 0 /typo 0 vol pz", "no net /typo"),
            (".dc BT2 0 5 1", "no source or resistor BT2"),
            (".dc V1 0 5 1 BT2 0 5 1", "no source or resistor BT2"),
        ] {
            assert!(line(asked).unwrap_err().contains(says), "{asked}");
        }
    }

    #[test]
    fn a_dc_value_that_a_transient_does_not_use_is_told() {
        let deck = deck(
            "V1 a 0 DC 0 SIN( 0 1 1k ) AC 1\nV2 b 0 5\nVU3 c 0 PWL(0 0 1m 1)\nR1 a b 1k\nV4 d 0 0 PULSE (0 5 0)",
        )
        .unwrap();
        let said = |line: &str, change: Change| {
            let all = deck.advice(&line.parse().unwrap(), &[change], Compatibility::Ngspice);
            all.iter().map(|n| n.message.clone()).collect::<String>()
        };
        let sine = said(".tran 1u 1m", change("V1", None, "5"));
        assert!(
            sine.starts_with("V1 follows its SIN") && sine.contains("Change V1.ampl, V1.f or"),
            "{sine}"
        );
        assert!(said(".tran 1u 1m", change("V1", Some("dc"), "5")).contains("V1 follows"));
        assert!(said(".tran 1u 1m", change("V4", None, "5")).contains("V4 follows its PULSE"));
        let pairs = said(".tran 1u 1m", change("U3", None, "5"));
        assert!(pairs.contains("Give all of PWL(…) instead"), "{pairs}");
        for (line, change) in [
            (".tran 1u 1m", change("V1", Some("ampl"), "5")),
            (".tran 1u 1m", change("V1", None, "SIN(0 5 1k)")),
            (".tran 1u 1m", change("V2", None, "6")),
            (".tran 1u 1m", change("R1", None, "2k")),
            (".ac dec 2 10 1k", change("V1", None, "5")),
        ] {
            assert_eq!(said(line, change), "");
        }
    }

    #[test]
    fn a_value_that_only_a_transient_uses_is_told() {
        let deck = deck(
            "V1 a 0 DC 0 SIN( 0 1 1k ) AC 1\nV2 b 0 PULSE(0 5 0 1n 1n 1m 2m)\nV3 c 0 SIN(0 1 1k)\n\
             V4 d 0 SIN(0 1 1k 0 0 90)\nR1 a b 1k",
        )
        .unwrap();
        let said = |line: &str, name: &str, parameter: &str| {
            let change = change(name, Some(parameter), "5");
            let all = deck.advice(&line.parse().unwrap(), &[change], Compatibility::Ngspice);
            all.iter().map(|n| n.message.clone()).collect::<String>()
        };
        for (line, name, parameter) in [
            (".op", "V1", "ampl"),
            (".ac dec 2 10 1k", "V1", "F"),
            (".tf v(a) V1", "V2", "y2"),
            (".op", "V3", "ampl"),
        ] {
            let text = said(line, name, parameter);
            let begin = format!("{name}.{parameter} belongs to the ");
            assert!(text.starts_with(&begin), "{line}: {text}");
            assert!(text.contains(&format!("Change {name} for its DC value")));
        }
        for (line, name, parameter) in [
            (".tran 1u 1m", "V1", "ampl"),
            (".op", "V1", "dc"),
            (".ac dec 2 10 1k", "V1", "ac"),
            // ngspice takes the value of the function at the start where a source has no DC value.
            (".op", "V2", "y1"),
            (".op", "V4", "ampl"),
        ] {
            assert_eq!(said(line, name, parameter), "", "{line} {name}");
        }
    }

    #[test]
    fn switches_of_pspice_need_its_mode() {
        let pspice =
            deck("S1 a 0 b 0 sm\n.model sm VSWITCH(Ron=1 Roff=1Meg Von=2 Voff=1)").unwrap();
        for (wanted, taken) in [
            (Compatibility::Ngspice, Compatibility::PSpice),
            (Compatibility::LTspice, Compatibility::PSpiceAndLTspice),
            (Compatibility::PSpice, Compatibility::PSpice),
        ] {
            assert_eq!(pspice.compatibility(wanted), taken);
            let advice = pspice.advice(&".op".parse().unwrap(), &[], wanted);
            assert_eq!(advice.len(), usize::from(wanted != taken));
        }
        let own = deck("S1 a 0 b 0 sm\n.model sm SW(vt=1)").unwrap();
        let wanted = Compatibility::Ngspice;
        assert_eq!(own.compatibility(wanted), wanted);
    }

    #[test]
    fn a_current_switch_of_kicad_without_its_nets_is_refused() {
        let broken = ".model __S1 CSW\n/S1_1 /S1_2 0\nWS1 /S1_3 /S1_4 V__S1 __S1 1";
        let Err(Error::Circuit(why)) = deck(broken) else {
            panic!("it was taken");
        };
        assert!(
            why.contains("pins of S1,") && why.contains("current-controlled-switch"),
            "{why}"
        );
        assert!(deck("V__S1 a b 0\nWS1 c d V__S1 __S1\n.model __S1 CSW").is_ok());
    }

    #[test]
    fn a_switch_in_a_subcircuit_has_its_own_measuring_source() {
        let model = ".subckt cell a b c d\nV__S1 a b 0\nWS1 c d V__S1 sw\n.model sw CSW\n.ends";
        let circuit = format!("{model}\nX1 in out load 0 cell");
        assert!(deck(&circuit).is_ok());
        let missing = format!("{circuit}\nWS1 a b V__S1 sw\n.model sw CSW");
        assert!(matches!(deck(&missing), Err(Error::Circuit(_))));
    }

    #[test]
    fn paths_and_sections() {
        assert_eq!(file_of(".lib 'a b.lib' TT"), Some(("a b.lib", " TT")));
        assert_eq!(
            (section_of(".lib TT"), section_of(".lib a.lib TT")),
            (Some("TT"), None)
        );
        assert_eq!(file_of(".inc plain"), Some(("plain", "")));
        assert_eq!(beside("/x", "C:\\a.lib"), "C:\\a.lib");
        assert_eq!(beside("", "a.lib"), "a.lib");
        assert_eq!(folder_of("C:\\m\\a.lib"), "C:\\m");
    }
}
