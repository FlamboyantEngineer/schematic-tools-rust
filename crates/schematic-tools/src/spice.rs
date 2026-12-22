//! SPICE model files: `.lib`, `.mod`, `.cir`, `.sub` and the like.
//!
//! [`Library`] lists the models of a file with their nodes and parameters, takes one out with
//! everything it needs, and changes names and parameters in place, so comments and layout stay.
//! [`Library::check`] names what keeps a file from simulating in KiCad (ngspice) or Altium.
//!
//! The dialects of ngspice, PSpice, LTspice and HSPICE read alike down to the element lines;
//! [`Dialect`] tells which one a file uses.

use std::collections::BTreeSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Error;

/// What a model is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// A `.subckt`.
    Subcircuit,
    /// A `.model`, with its type in capitals, such as `NPN` or `D`.
    Model(String),
}

/// A model in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    /// Name.
    pub name: String,
    /// Kind.
    pub kind: ModelKind,
    /// Nodes in order: a subcircuit's own, or those of the device a `.model` is for.
    pub nodes: Vec<String>,
    /// A subcircuit's parameters with their defaults, or a `.model`'s parameters.
    pub params: Vec<(String, String)>,
    /// The comment lines just above and, for a subcircuit, just below its first line.
    pub comment: String,
    /// First and last line, from 1.
    pub lines: (usize, usize),
    /// The subcircuit it is inside of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Models, subcircuits it uses that the file does not have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// The SPICE dialect of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    /// Common to all.
    Generic,
    /// PSpice: `PARAMS:`, `VALUE={}`, `TABLE {}`, digital primitives.
    Pspice,
    /// LTspice: `A` devices, `Rser=`, `.machine`.
    Ltspice,
    /// HSPICE: `.lib name` sections, `'…'` expressions.
    Hspice,
}

/// How much a remark matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The model may give other results in one of the tools.
    Warning,
    /// The model does not simulate.
    Error,
}

/// Something to know about a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remark {
    /// Severity.
    pub severity: Severity,
    /// Line, from 1; 0 for the whole file.
    pub line: usize,
    /// What and why.
    pub message: String,
}

/// A line with its continuations joined.
#[derive(Debug, Clone)]
struct Line {
    /// First and last line of the file, from 0.
    span: (usize, usize),
    text: String,
}

impl Line {
    fn words(&self) -> Vec<&str> {
        words(&self.text)
    }

    /// The first word in lower case.
    fn head(&self) -> String {
        self.words()
            .first()
            .map_or_else(String::new, |w| w.to_lowercase())
    }
}

/// A SPICE file.
#[derive(Debug, Clone)]
pub struct Library {
    text: String,
    /// Byte range of each line, without its end.
    ranges: Vec<Range<usize>>,
    lines: Vec<Line>,
    models: Vec<Model>,
}

/// Splits at blanks and commas outside of braces, quotes and parentheses. `=` stands alone.
fn words(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    let mut depth = 0usize;
    let mut quote = None;
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                start.get_or_insert(i);
            }
            '{' | '(' | '[' => {
                // `NPN(IS=1f` and `D ( IS=1f )`: a model's parentheses only separate.
                if c == '(' && depth == 0 {
                    if let Some(s) = start.take() {
                        out.push(&text[s..i]);
                    }
                    continue;
                }
                depth += 1;
                start.get_or_insert(i);
            }
            '}' | ')' | ']' => {
                if depth == 0 {
                    if let Some(s) = start.take() {
                        out.push(&text[s..i]);
                    }
                } else {
                    depth -= 1;
                }
            }
            '=' if depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&text[s..i]);
                }
                out.push(&text[i..=i]);
            }
            c if depth == 0 && (c.is_whitespace() || c == ',') => {
                if let Some(s) = start.take() {
                    out.push(&text[s..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    out
}

/// `name = value` pairs.
fn pairs(words: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if *w == "=" && i > 0 && words[i - 1] != "=" {
            let value = words.get(i + 1).filter(|v| **v != "=").unwrap_or(&"");
            out.push((words[i - 1].to_owned(), (*value).to_owned()));
        }
    }
    out
}

/// Drops an end-of-line comment: `;` everywhere, `$` after a blank.
fn uncomment(line: &str) -> &str {
    let mut depth = 0usize;
    let mut before = ' ';
    for (i, c) in line.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return &line[..i],
            '$' if depth == 0 && before.is_whitespace() => return &line[..i],
            _ => {}
        }
        before = c;
    }
    line
}

/// The nodes of the device a `.model` type is for, by the names KiCad has for them, with its
/// element letter. `None` for a type without a device of its own.
pub fn device(kind: &str) -> Option<(char, &'static [&'static str])> {
    Some(match kind.to_ascii_uppercase().as_str() {
        "D" => ('D', &["A", "K"]),
        "NPN" | "PNP" => ('Q', &["C", "B", "E"]),
        "NJF" | "PJF" => ('J', &["D", "G", "S"]),
        "NMOS" | "PMOS" => ('M', &["D", "G", "S", "B"]),
        "VDMOS" => ('M', &["D", "G", "S"]),
        "NMF" | "PMF" | "NHFET" | "PHFET" => ('Z', &["D", "G", "S"]),
        "SW" | "VSWITCH" => ('S', &["no+", "no-", "ctrl+", "ctrl-"]),
        "R" | "RES" => ('R', &["+", "-"]),
        "C" | "CAP" => ('C', &["+", "-"]),
        "L" | "IND" => ('L', &["+", "-"]),
        _ => return None,
    })
}

impl Library {
    /// Reads a SPICE file.
    ///
    /// # Errors
    /// When the file is binary or encrypted. Anything else reads; [`Self::check`] has the rest.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let start = text.get(..text.floor_char_boundary(4096)).unwrap_or(text);
        if start.contains('\0') || start.starts_with("<Binary File>") {
            return Err(Error::Parse(
                "this is a binary file, not SPICE text".to_owned(),
            ));
        }
        let mut ranges = Vec::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let end = at + line.trim_end_matches(['\n', '\r']).len();
            ranges.push(at..end);
            at += line.len();
        }
        let mut library = Self {
            text: text.to_owned(),
            ranges,
            lines: Vec::new(),
            models: Vec::new(),
        };
        library.join();
        library.find_models();
        Ok(library)
    }

    /// The file's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Its models in file order, those inside a subcircuit after it.
    pub fn models(&self) -> &[Model] {
        &self.models
    }

    /// The model `name` that instances outside can use. SPICE ignores case.
    pub fn model(&self, name: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.parent.is_none() && m.name.eq_ignore_ascii_case(name))
    }

    /// Files it includes: `.include`, and `.lib` with a file name.
    pub fn includes(&self) -> Vec<String> {
        self.lines
            .iter()
            .filter(|l| {
                let head = l.head();
                head.starts_with(".inc") || head == ".lib" && l.words().len() > 1
            })
            .filter_map(|l| {
                let word = *l.words().get(1)?;
                let path = word.trim_matches(['"', '\'']);
                // `.lib tt` opens a section of this file.
                (word != path || path.contains(['.', '/', '\\'])).then(|| path.to_owned())
            })
            .collect()
    }

    fn raw(&self, line: usize) -> &str {
        &self.text[self.ranges[line].clone()]
    }

    /// Joins continuation lines and drops comments.
    fn join(&mut self) {
        let mut lines: Vec<Line> = Vec::new();
        for i in 0..self.ranges.len() {
            let raw = self.raw(i);
            let text = raw.trim_start();
            if text.is_empty() || text.starts_with('*') {
                continue;
            }
            let text = uncomment(text).trim_end();
            if let Some(more) = text.strip_prefix('+')
                && let Some(last) = lines.last_mut()
            {
                last.text.push(' ');
                last.text.push_str(more);
                last.span.1 = i;
            } else if !text.is_empty() {
                let text = text.to_owned();
                lines.push(Line { span: (i, i), text });
            }
        }
        self.lines = lines;
    }

    fn comment_line(&self, line: usize) -> Option<String> {
        let text = self.raw(line).trim().strip_prefix('*')?;
        Some(text.trim_matches(['*', ' ', '\t', '-', '=']).to_owned())
    }

    /// The comments around a model's first line.
    fn comment(&self, first: usize, last: usize, below: bool) -> String {
        let mut above: Vec<String> = (0..first)
            .rev()
            .map_while(|i| self.comment_line(i))
            .take(40)
            .collect();
        above.reverse();
        if below {
            above.extend(
                (last + 1..self.ranges.len())
                    .map_while(|i| self.comment_line(i))
                    .take(40),
            );
        }
        above.retain(|l| !l.is_empty());
        above.join("\n")
    }

    fn find_models(&mut self) {
        let mut models: Vec<Model> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        for line in &self.lines {
            let words = line.words();
            let parent = open.last().map(|i| models[*i].name.clone());
            let lines = (line.span.0 + 1, line.span.1 + 1);
            match line.head().as_str() {
                ".subckt" if words.len() > 1 => {
                    let rest = &words[2..];
                    // Nodes end at `PARAMS:`, `OPTIONAL:` or the name of the first parameter.
                    let end = rest
                        .iter()
                        .position(|w| w.ends_with(':'))
                        .or_else(|| rest.iter().position(|w| *w == "=").map(|i| i - i.min(1)))
                        .unwrap_or(rest.len());
                    open.push(models.len());
                    models.push(Model {
                        name: words[1].to_owned(),
                        kind: ModelKind::Subcircuit,
                        nodes: rest[..end].iter().map(|w| (*w).to_owned()).collect(),
                        params: pairs(rest),
                        comment: self.comment(line.span.0, line.span.1, true),
                        lines,
                        parent,
                        missing: Vec::new(),
                    });
                }
                ".ends" => {
                    if let Some(i) = open.pop() {
                        models[i].lines.1 = lines.1;
                    }
                }
                ".model" if words.len() > 2 => {
                    let base = a_kind_of(&words);
                    let kind = match base {
                        None => words[2].to_ascii_uppercase(),
                        Some((name, at)) => {
                            let own = words.get(at).filter(|w| device(w).is_some());
                            let theirs = models
                                .iter()
                                .find(|m| m.name.eq_ignore_ascii_case(name))
                                .and_then(|m| match &m.kind {
                                    ModelKind::Model(kind) => Some(kind.clone()),
                                    ModelKind::Subcircuit => None,
                                });
                            own.map(|w| w.to_ascii_uppercase())
                                .or(theirs)
                                .unwrap_or_default()
                        }
                    };
                    let nodes = device(&kind).map_or(&[][..], |d| d.1);
                    models.push(Model {
                        name: words[1].to_owned(),
                        kind: ModelKind::Model(kind),
                        nodes: nodes.iter().map(|n| (*n).to_owned()).collect(),
                        params: pairs(&words[3..]),
                        comment: self.comment(line.span.0, line.span.1, false),
                        lines,
                        parent,
                        missing: Vec::new(),
                    });
                }
                _ => {}
            }
        }
        self.models = models;
        for i in 0..self.models.len() {
            let mut missing: Vec<String> = Vec::new();
            for name in self.uses(&self.models[i]) {
                if self.visible(&name, &self.models[i]).is_none() && !missing.contains(&name) {
                    missing.push(name);
                }
            }
            self.models[i].missing = missing;
        }
    }

    /// The lines inside a model, its first and last included.
    fn body(&self, model: &Model) -> impl Iterator<Item = &Line> {
        let (first, last) = model.lines;
        self.lines
            .iter()
            .filter(move |l| l.span.0 + 1 >= first && l.span.1 < last)
    }

    /// The model `name` as the inside of `from` sees it.
    fn visible(&self, name: &str, from: &Model) -> Option<&Model> {
        self.models.iter().find(|m| {
            m.name.eq_ignore_ascii_case(name)
                && (m.parent.is_none()
                    || m.lines.0 >= from.lines.0 && m.lines.1 <= from.lines.1
                    || m.parent.as_deref() == from.parent.as_deref())
        })
    }

    /// Names of the models a model's lines refer to.
    fn uses(&self, model: &Model) -> Vec<String> {
        let mut out = Vec::new();
        for line in self.body(model) {
            let words = line.words();
            let head = line.head();
            if head == ".model" {
                out.extend(a_kind_of(&words).map(|(name, _)| name.to_owned()));
                continue;
            }
            // Words before the first parameter.
            let end = words
                .iter()
                .position(|w| *w == "=")
                .map_or(words.len(), |i| i - 1);
            let bare: Vec<&str> = words[..end]
                .iter()
                .copied()
                .filter(|w| !w.ends_with(':'))
                .collect();
            let at = |i: usize| bare.get(i).copied();
            let name = match head.chars().next() {
                Some('x') => bare.last().copied().filter(|_| bare.len() > 1),
                Some('d') => at(3),
                Some('j' | 'z' | 'w') => at(4),
                // The substrate node is optional.
                Some('q') => match (at(4), at(5)) {
                    (Some(four), Some(five)) if self.named(four).is_none() && !number(five) => {
                        Some(five)
                    }
                    (four, _) => four,
                },
                Some('m') => match (at(4), at(5)) {
                    (Some(four), Some(five)) if self.named(four).is_none() && !number(five) => {
                        Some(five)
                    }
                    (Some(four), None) => Some(four),
                    (_, five) => five,
                },
                Some('s') => at(5),
                _ => None,
            };
            out.extend(name.filter(|n| !n.starts_with('{')).map(str::to_owned));
        }
        out
    }

    fn named(&self, name: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// The text of model `name` with the models, parameters and functions it needs, and nothing
    /// else of the file.
    ///
    /// # Errors
    /// When the file has no such model.
    pub fn extract(&self, name: &str) -> Result<String, Error> {
        let model = self.model(name).ok_or_else(|| self.unknown(name))?;
        let mut wanted = vec![model];
        let mut i = 0;
        while i < wanted.len() {
            let from = wanted[i];
            for used in self.uses(from) {
                if let Some(m) = self.visible(&used, from)
                    && m.parent.is_none()
                    && !wanted.iter().any(|w| w.lines == m.lines)
                {
                    wanted.push(m);
                }
            }
            i += 1;
        }
        let inside = |line: usize| {
            self.models
                .iter()
                .any(|m| m.kind == ModelKind::Subcircuit && (m.lines.0..=m.lines.1).contains(&line))
        };
        // Parameters, functions and options of the file apply to every model in it.
        let shared = self.lines.iter().filter(|l| {
            let head = l.head();
            matches!(head.as_str(), ".param" | ".func" | ".global" | ".options") && {
                !inside(l.span.0 + 1)
            }
        });
        let mut spans: Vec<(usize, usize)> = shared.map(|l| l.span).collect();
        for m in &wanted {
            // With the comment above, which often holds the license and the node list.
            let above = (0..m.lines.0 - 1)
                .rev()
                .take_while(|i| self.raw(*i).trim_start().starts_with('*'))
                .count();
            spans.push((m.lines.0 - 1 - above, m.lines.1 - 1));
        }
        // The file's own header, unless it is part of a model already.
        let header = (0..self.ranges.len())
            .take_while(|i| self.raw(*i).trim_start().starts_with('*'))
            .count();
        if header > 0 && !spans.iter().any(|s| s.0 == 0) {
            spans.push((0, header - 1));
        }
        spans.sort_unstable();
        spans.dedup();
        let mut out = String::new();
        for (first, last) in spans {
            for line in first..=last {
                out.push_str(self.raw(line).trim_end());
                out.push('\n');
            }
        }
        Ok(out)
    }

    fn unknown(&self, name: &str) -> Error {
        let names: Vec<&str> = self
            .models
            .iter()
            .filter(|m| m.parent.is_none())
            .map(|m| m.name.as_str())
            .take(40)
            .collect();
        Error::Invalid(if names.is_empty() {
            "the file has no .subckt or .model".to_owned()
        } else {
            format!("the file has no model {name}; it has {}", names.join(", "))
        })
    }

    /// Changes a parameter of model `name`, or adds it, and leaves everything else as it is.
    ///
    /// # Errors
    /// When the file has no such model, or the parameter or value is not one word.
    pub fn set_param(&mut self, name: &str, param: &str, value: &str) -> Result<(), Error> {
        let model = self.model(name).ok_or_else(|| self.unknown(name))?;
        let one = |w: &str| {
            !w.is_empty() && !w.contains(['\n', '\r', ';']) && words(w) == [w] && w != "="
        };
        if !one(param) || !one(value) {
            return Err(Error::Invalid(format!(
                "{param}={value}: give a name and a number, or an expression in braces"
            )));
        }
        let subcircuit = model.kind == ModelKind::Subcircuit;
        let first = model.lines.0 - 1;
        let line = self
            .lines
            .iter()
            .find(|l| l.span.0 == first)
            .ok_or_else(|| self.unknown(name))?;
        let span = line.span;
        for i in span.0..=span.1 {
            if self.raw(i).trim_start().starts_with('*') {
                continue;
            }
            let base = self.ranges[i].start;
            let code = uncomment(self.raw(i));
            let found = words(code);
            for (n, w) in found.iter().enumerate() {
                if w.eq_ignore_ascii_case(param) && found.get(n + 1) == Some(&"=") {
                    let Some(old) = found.get(n + 2) else {
                        // The value is on the next line; join them.
                        return Err(Error::Invalid(format!(
                            "{param}: its value is on another line; rewrite the model"
                        )));
                    };
                    let at = base + (old.as_ptr() as usize - code.as_ptr() as usize);
                    let text = format!(
                        "{}{value}{}",
                        &self.text[..at],
                        &self.text[at + old.len()..]
                    );
                    return self.replace(&text);
                }
            }
        }
        // A new parameter goes on a line of its own.
        let has_params = !model.params.is_empty();
        let end = self.ranges[span.1].start + uncomment(self.raw(span.1)).trim_end().len();
        let keep_open = !subcircuit && self.text[..end].ends_with(')');
        let at = if keep_open { end - 1 } else { end };
        let intro = if subcircuit && !has_params && self.dialect() == Dialect::Pspice {
            "PARAMS: "
        } else {
            ""
        };
        let text = format!(
            "{}\n+ {intro}{param}={value}{}",
            self.text[..at].trim_end(),
            &self.text[at..]
        );
        self.replace(&text)
    }

    /// Gives model `name` another name, also where the file uses it.
    ///
    /// # Errors
    /// When the file has no such model, or `new` is taken or not one word.
    pub fn rename(&mut self, name: &str, new: &str) -> Result<(), Error> {
        let model = self.model(name).ok_or_else(|| self.unknown(name))?.clone();
        if words(new) != [new] || new.contains(['=', '*', '$', ';', '\n']) {
            return Err(Error::Invalid(format!("{new:?} is not a model name")));
        }
        if !new.eq_ignore_ascii_case(name) && self.named(new).is_some() {
            return Err(Error::Invalid(format!("the file already has a {new}")));
        }
        let mut edits: Vec<Range<usize>> = Vec::new();
        let mut within = Vec::new();
        for line in &self.lines {
            let head = line.head();
            let definition = line.span.0 + 1 == model.lines.0;
            let end = head == ".ends" && line.span.1 + 1 == model.lines.1;
            let used = head.starts_with(['x', 'd', 'j', 'z', 'q', 'm', 's', 'w']);
            if definition || end || used {
                within.push((line.span, definition || end));
            }
        }
        for ((first, last), defines) in within {
            'line: for i in first..=last {
                let raw = self.raw(i);
                if raw.trim_start().starts_with('*') {
                    continue;
                }
                let code = uncomment(raw);
                let skip = usize::from(i == first);
                let found = words(code);
                for (n, w) in found.iter().enumerate().skip(skip) {
                    if found.get(n + 1) == Some(&"=") {
                        break 'line;
                    }
                    if w.eq_ignore_ascii_case(name) {
                        let at =
                            self.ranges[i].start + (w.as_ptr() as usize - code.as_ptr() as usize);
                        edits.push(at..at + w.len());
                        if defines {
                            break 'line;
                        }
                    }
                }
            }
        }
        let mut text = self.text.clone();
        for range in edits.into_iter().rev() {
            text.replace_range(range, new);
        }
        self.replace(&text)
    }

    fn replace(&mut self, text: &str) -> Result<(), Error> {
        *self = Self::parse(text)?;
        Ok(())
    }

    /// The dialect the file is written in.
    pub fn dialect(&self) -> Dialect {
        let mut found = Dialect::Generic;
        for line in &self.lines {
            let text = line.text.to_ascii_lowercase();
            let head = text.split_whitespace().next().unwrap_or_default();
            let section = head == ".lib" && line.words().len() == 2 || head == ".endl";
            if head == ".machine"
                || text.contains("rser=")
                || head.starts_with('a') && line.words().len() > 8
            {
                return Dialect::Ltspice;
            }
            if text.contains("params:")
                || text.contains("value={")
                || text.contains("value = {")
                || text.contains("value {")
                || text.contains("table {") && head.starts_with(['e', 'g'])
                || text.contains("vswitch")
                || head.starts_with('u') && text.contains("dgtl")
            {
                found = Dialect::Pspice;
            } else if found == Dialect::Generic && section && self.includes().is_empty() {
                found = Dialect::Hspice;
            }
        }
        found
    }

    /// What to know before using the file: syntax errors, models that are missing, and what
    /// KiCad's ngspice or Altium's simulator reads differently.
    pub fn check(&self) -> Vec<Remark> {
        let mut out = Vec::new();
        let mut say = |severity: Severity, line: usize, message: String| {
            out.push(Remark {
                severity,
                line,
                message,
            });
        };
        let encrypted = (0..self.ranges.len()).find(|i| {
            let line = self.raw(*i).to_ascii_lowercase();
            line.contains("$cdnencstart")
                || line.contains("ltspice encrypted")
                || line.trim_start().starts_with(".prot")
        });
        if let Some(i) = encrypted {
            say(
                Severity::Error,
                i + 1,
                "the model is encrypted: only the simulator it was made for can run it. Ask the \
                 manufacturer for an unencrypted model, or write a behavioural one"
                    .to_owned(),
            );
            return out;
        }
        let mut open: Vec<(usize, &str)> = Vec::new();
        for line in &self.lines {
            let at = line.span.0 + 1;
            let words = line.words();
            match line.head().as_str() {
                ".subckt" => match words.get(1) {
                    Some(name) => open.push((at, name)),
                    None => say(Severity::Error, at, ".subckt has no name".to_owned()),
                },
                ".ends" => {
                    let name = words.get(1);
                    match (open.pop(), name) {
                        (None, _) => say(Severity::Error, at, ".ends without .subckt".to_owned()),
                        (Some((_, a)), Some(b)) if !a.eq_ignore_ascii_case(b) => {
                            say(Severity::Error, at, format!(".ends {b} closes .subckt {a}"));
                        }
                        _ => {}
                    }
                }
                ".model" if words.len() < 3 => {
                    say(
                        Severity::Error,
                        at,
                        ".model needs a name and a type".to_owned(),
                    );
                }
                _ => {}
            }
            let (mut braces, mut parens) = (0i32, 0i32);
            for c in line.text.chars() {
                match c {
                    '{' => braces += 1,
                    '}' => braces -= 1,
                    '(' => parens += 1,
                    ')' => parens -= 1,
                    _ => {}
                }
            }
            if braces != 0 || parens != 0 {
                let what = if braces == 0 { "parentheses" } else { "braces" };
                say(Severity::Error, at, format!("the {what} do not match"));
            }
        }
        for (at, name) in open {
            say(Severity::Error, at, format!(".subckt {name} has no .ends"));
        }
        let mut names = BTreeSet::new();
        for m in &self.models {
            let key = (m.parent.clone(), m.name.to_ascii_lowercase());
            if !names.insert(key) {
                say(
                    Severity::Error,
                    m.lines.0,
                    format!("{} is defined twice", m.name),
                );
            }
            let mut nodes = BTreeSet::new();
            if let Some(n) = m
                .nodes
                .iter()
                .find(|n| !nodes.insert(n.to_ascii_lowercase()))
            {
                say(
                    Severity::Error,
                    m.lines.0,
                    format!("{} has two nodes {n}", m.name),
                );
            }
            // Those of the models inside are the parent's too.
            if m.parent.is_none() && !m.missing.is_empty() {
                say(
                    Severity::Error,
                    m.lines.0,
                    format!(
                        "{} uses {}, which the file does not have",
                        m.name,
                        m.missing.join(", ")
                    ),
                );
            }
        }
        self.instances(&mut say);
        for path in self.includes() {
            say(
                Severity::Error,
                0,
                format!("it includes {path}: put that file's models into this one"),
            );
        }
        match self.dialect() {
            Dialect::Pspice => say(
                Severity::Warning,
                0,
                "PSpice syntax: KiCad's simulator needs its PSpice compatibility mode (the \
                 default), Altium reads it as it is"
                    .to_owned(),
            ),
            Dialect::Ltspice => say(
                Severity::Warning,
                0,
                "LTspice syntax: KiCad needs its LTspice compatibility mode, and LTspice's own A \
                 devices and element parameters may fail in KiCad and Altium"
                    .to_owned(),
            ),
            Dialect::Hspice => say(
                Severity::Warning,
                0,
                "HSPICE library sections: take out the section you need".to_owned(),
            ),
            Dialect::Generic => {}
        }
        out
    }

    /// Subcircuit instances with another number of nodes than the subcircuit.
    fn instances(&self, say: &mut impl FnMut(Severity, usize, String)) {
        for line in &self.lines {
            if !line.head().starts_with('x') {
                continue;
            }
            let words = line.words();
            let end = words
                .iter()
                .position(|w| *w == "=")
                .map_or(words.len(), |i| i - 1);
            let bare: Vec<&str> = words[..end]
                .iter()
                .copied()
                .filter(|w| !w.ends_with(':'))
                .collect();
            let [name, nodes @ .., of] = bare.as_slice() else {
                continue;
            };
            let sub = self
                .models
                .iter()
                .find(|m| m.kind == ModelKind::Subcircuit && m.name.eq_ignore_ascii_case(of));
            if let Some(sub) = sub
                && sub.nodes.len() != nodes.len()
            {
                say(
                    Severity::Error,
                    line.span.0 + 1,
                    format!(
                        "{name} connects {} nodes, but {of} has {}",
                        nodes.len(),
                        sub.nodes.len()
                    ),
                );
            }
        }
    }
}

/// The model a `.model` is a kind of (`AKO:name`), and where its own type and parameters start.
fn a_kind_of<'a>(words: &[&'a str]) -> Option<(&'a str, usize)> {
    let (ako, name) = words.get(2)?.split_at_checked(4)?;
    if !ako.eq_ignore_ascii_case("ako:") {
        None
    } else if name.is_empty() {
        Some((words.get(3)?, 4))
    } else {
        Some((name, 3))
    }
}

/// Whether a word is a number, with or without a suffix.
fn number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPAMP: &str = "\
* Example amplifiers
* Free to use

.param shared=1

* Dual amplifier
* Pins: in+ in- vcc vee out
.SUBCKT AMP inp inn vcc vee
+ out PARAMS: GAIN=100k ; open loop
* The body
E1 mid 0 VALUE={GAIN*V(inp,inn)}
R1 mid out {ROUT*shared}
Q1 vcc mid out NPNX
D1 out vcc DCLAMP
X2 out vee LOAD
.model DCLAMP D(IS=1e-14 RS=5)
.ENDS AMP

.model NPNX NPN(BF=100
+ VAF=50)
.subckt LOAD a b
R1 a b 1meg
.ends
.model OTHER PNP(BF=20)
.model OTHER2 AKO: OTHER (BF=30)
";

    #[test]
    fn lists_models_with_nodes_parameters_and_comments() {
        let lib = Library::parse(OPAMP).unwrap();
        let names: Vec<&str> = lib.models().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["AMP", "DCLAMP", "NPNX", "LOAD", "OTHER", "OTHER2"]);
        let amp = lib.model("amp").unwrap();
        assert_eq!(amp.nodes, ["inp", "inn", "vcc", "vee", "out"]);
        assert_eq!(amp.params, [("GAIN".to_owned(), "100k".to_owned())]);
        assert_eq!(
            amp.comment,
            "Dual amplifier\nPins: in+ in- vcc vee out\nThe body"
        );
        assert_eq!(amp.lines, (8, 17));
        assert_eq!(lib.models()[1].parent.as_deref(), Some("AMP"));
        // A model inside a subcircuit cannot be used from outside.
        assert!(lib.model("DCLAMP").is_none());
        let npn = lib.model("NPNX").unwrap();
        assert_eq!(npn.kind, ModelKind::Model("NPN".into()));
        assert_eq!(npn.nodes, ["C", "B", "E"]);
        assert_eq!(npn.params[1], ("VAF".to_owned(), "50".to_owned()));
        assert_eq!(lib.models()[5].kind, ModelKind::Model("PNP".into()));
        assert!(lib.extract("OTHER2").unwrap().contains("(BF=20)"));
        assert_eq!(lib.dialect(), Dialect::Pspice);
        let remarks = lib.check();
        assert_eq!(remarks.len(), 1, "{remarks:?}");
        assert_eq!(remarks[0].severity, Severity::Warning);
    }

    #[test]
    fn takes_out_one_model_with_what_it_needs() {
        let lib = Library::parse(OPAMP).unwrap();
        let text = lib.extract("AMP").unwrap();
        for part in [
            "Free to use",
            ".param shared=1",
            "+ out PARAMS: GAIN=100k ; open loop",
            ".model NPNX",
            "+ VAF=50)",
            ".subckt LOAD",
        ] {
            assert!(text.contains(part), "{part} in\n{text}");
        }
        assert!(!text.contains("OTHER"));
        let again = Library::parse(&text).unwrap();
        assert_eq!(again.model("AMP").unwrap().missing, [""; 0]);
        let e = lib.extract("TL072").unwrap_err().to_string();
        assert!(e.contains("AMP, NPNX, LOAD, OTHER, OTHER2"), "{e}");
    }

    #[test]
    fn edits_parameters_and_names_in_place() {
        let mut lib = Library::parse(OPAMP).unwrap();
        lib.set_param("AMP", "gain", "{2*50k}").unwrap();
        assert!(lib.text().contains("PARAMS: GAIN={2*50k} ; open loop"));
        lib.set_param("NPNX", "VAF", "75").unwrap();
        lib.set_param("NPNX", "IS", "1f").unwrap();
        assert!(
            lib.text().contains("+ VAF=75\n+ IS=1f)\n"),
            "{}",
            lib.text()
        );
        assert!(lib.set_param("NPNX", "IS", "1f\n.system").is_err());
        lib.rename("NPNX", "QOUT").unwrap();
        assert!(lib.text().contains("Q1 vcc mid out QOUT"));
        assert!(lib.text().contains(".model QOUT NPN(BF=100"));
        lib.rename("AMP", "MYAMP").unwrap();
        assert!(lib.text().contains(".ENDS MYAMP"));
        assert!(lib.rename("MYAMP", "load").is_err());
        assert_eq!(lib.model("MYAMP").unwrap().missing, [""; 0]);
        assert_eq!(lib.text().lines().count(), OPAMP.lines().count() + 1);
    }

    #[test]
    fn names_what_does_not_simulate() {
        let bad = "\
.subckt A 1 2 2
X1 1 2 3 B
D1 1 2 NONE
R1 1 2 {5
.ends C
.subckt B a b
.ends
.include \"more.lib\"
.subckt C 1
";
        let remarks: Vec<String> = Library::parse(bad)
            .unwrap()
            .check()
            .into_iter()
            .map(|r| r.message)
            .collect();
        for part in [
            "A has two nodes 2",
            "X1 connects 3 nodes, but B has 2",
            "A uses NONE",
            "braces do not match",
            ".ends C closes .subckt A",
            ".subckt C has no .ends",
            "more.lib",
        ] {
            assert!(
                remarks.iter().any(|r| r.contains(part)),
                "{part} in {remarks:?}"
            );
        }
        let locked = Library::parse(".subckt A 1\n$CDNENCSTART_ADV2\nf00\n.ends").unwrap();
        assert!(locked.check()[0].message.contains("encrypted"));
        assert!(Library::parse("<Binary File>\0\0").is_err());
    }
}
