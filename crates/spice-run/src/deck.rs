//! A netlist made ready to run: what it asks for, what it must not do, and changes to its values.

use std::collections::HashSet;

use ecad_model::Diagnostic;

use crate::analysis::{Analysis, Kind, words};
use crate::study::{Sweep, TEMPERATURE};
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

/// Another value for one run: of an element, a parameter of an element, a `.param` of the netlist, or the temperature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The element, such as `R1`, the name of the `.param`, or [`TEMPERATURE`] for that of the circuit in °C.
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
        Ok(deck)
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
        if analysis.kind() == Kind::Distortion {
            self.give_tones(&mut lines);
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

    /// How many sources are ports for S-parameters.
    pub(crate) fn ports(&self) -> usize {
        let lines = outside(&self.lines).filter_map(|i| self.lines.get(i));
        let is_port = |line: &&String| {
            let mut words = line.split(|c: char| c.is_whitespace() || c == '=');
            is_source(line) && words.any(|w| w.eq_ignore_ascii_case("portnum"))
        };
        lines.filter(is_port).count()
    }

    /// Distortion needs to know which sources have its tones, which schematics have no word for. Without any the small signals
    /// of `.ac` are the first tone.
    fn give_tones(&self, lines: &mut [String]) {
        let has = |line: &str, word: &str| {
            let mut words = line.split_whitespace();
            words.any(|w| w.eq_ignore_ascii_case(word))
        };
        let sources = || outside(&self.lines);
        if sources().any(|i| lines.get(i).is_some_and(|l| has(l, "distof1"))) {
            return;
        }
        for i in sources() {
            if let Some(line) = lines.get_mut(i).filter(|l| is_source(l) && has(l, "ac")) {
                let words = line.split_whitespace();
                let mut words = words.skip_while(|w| !w.eq_ignore_ascii_case("ac"));
                let size = words.nth(1).filter(|w| number::parse(w).is_some());
                let tone = format!(" distof1 {}", size.unwrap_or("1"));
                line.push_str(&tone);
            }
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
        let parameter = change.parameter.as_deref();
        let Some(at) = self.line_of(&change.name) else {
            if change.name.eq_ignore_ascii_case(TEMPERATURE) && parameter.is_none() {
                lines.retain(|l| first_word(l) != ".temp");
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

    /// The text of a value as the netlist has it, by the names of a [`Change`]. `None` when it has no such value.
    pub fn value(&self, name: &str, parameter: Option<&str>) -> Option<&str> {
        let Some(line) = self.line_of(name).and_then(|i| self.lines.get(i)) else {
            let is_temperature = name.eq_ignore_ascii_case(TEMPERATURE) && parameter.is_none();
            let line = self.lines.iter().find(|l| first_word(l) == ".temp");
            return is_temperature.then(|| {
                line.and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("27")
            });
        };
        match place_in(line, name, parameter) {
            Place::At(at) => line.get(at),
            _ => None,
        }
    }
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
        let value = words.iter().skip(3).find(|(_, word)| is_plain(word));
        let value = value.map(|(at, _)| at.clone());
        return value
            .or_else(|| place_of(line, &letter.to_string()))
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
            let behind = all
                .iter()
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
    let of = |e: &&element::Element| {
        line.to_ascii_uppercase().starts_with(e.device)
            && e.kind.eq_ignore_ascii_case(function.trim())
    };
    let parameters = element::all().find(of)?.parameters;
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
            let end = value.find(|c: char| {
                match c {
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
    fn distortion_takes_the_small_signals_as_its_tone() {
        let text = |netlist: &str, line: &str| {
            let deck = deck(netlist).unwrap();
            let analysis = line.parse().unwrap();
            deck.text(&analysis, &[], Probes::default()).unwrap()
        };
        let plain = "V1 a 0 DC 1 AC 0.5\nV2 b 0 5\nR1 a b 1";
        let asked = text(plain, ".disto dec 2 10 1k");
        assert!(asked.contains("AC 0.5 distof1 0.5\nV2 b 0 5\n"), "{asked}");
        assert!(!text(plain, ".ac dec 2 10 1k").contains("distof1"));
        let own = "V1 a 0 AC 1 distof1 2\nV2 b 0 AC 1";
        assert!(text(own, ".disto dec 2 10 1k").contains("AC 1\n"));
    }

    #[test]
    fn the_ports_of_a_circuit_are_counted() {
        let netlist = "V1 a 0 DC 0 AC 1 portnum 1 z0 50\nV2 b 0 DC 0 PORTNUM=2\nV3 c 0 1\nR1 a b 1\n.subckt s x\nV9 x 0 0 portnum 3\n.ends";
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
