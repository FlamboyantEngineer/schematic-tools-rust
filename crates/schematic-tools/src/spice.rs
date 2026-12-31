//! SPICE model files: `.lib`, `.mod`, `.cir`, `.sub` and the like.
//!
//! [`Library`] lists the models of a file with their nodes and parameters, takes one out with
//! everything it needs, and changes names and parameters in place, so comments and layout stay.
//! [`Library::check`] names what keeps a file from simulating in KiCad (ngspice) or Altium.
//!
//! The dialects of ngspice, PSpice, LTspice and HSPICE read alike down to the element lines;
//! [`Dialect`] tells which one a file uses.
//!
//! [`Library::read`] and [`Library::to_bytes`] keep the encoding of a file;
//! [`decode_text`](crate::decode_text) is for callers that only want its text.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::slice::from_ref;
use std::sync::OnceLock;

use ecad_model::Diagnostic;
use serde::{Deserialize, Serialize};

use crate::{Error, codes};
use include::included;

mod include;

/// What is said of an encrypted file.
pub(crate) const ENCRYPTED: &str = "the model is encrypted: only the simulator it was made for can \
    run it. Ask the manufacturer for an unencrypted model, or write a behavioural one";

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// Name.
    pub name: String,
    /// Kind.
    pub kind: ModelKind,
    /// Nodes in order: a subcircuit's own, or those of the device a `.model` is for.
    pub nodes: Vec<String>,
    /// A subcircuit's parameters with their defaults, or a `.model`'s parameters. The nodes
    /// after PSpice's `OPTIONAL:` are neither here nor in `nodes`.
    pub params: Vec<(String, String)>,
    /// The comment lines just above and, for a subcircuit, just below its first line.
    pub comment: String,
    /// First and last line, from 1.
    pub lines: (usize, usize),
    /// The subcircuit it is inside of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Models, subcircuits it uses that the file does not have. Those of the models inside are
    /// here too, through [`MAX_NESTING`] levels and always in the outermost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// The SPICE dialect of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

/// What a file has, for listing it or for looking at one of its models. [`Library::report`] makes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The dialect.
    pub dialect: Dialect,
    /// The models that a symbol can use, in file order, or the one asked for.
    pub models: Vec<Model>,
    /// What keeps them from simulating, and what the simulators read differently. An
    /// [error](ecad_model::Severity::Error) keeps a model from simulating; with a warning it may
    /// give other results in one of the tools. The codes are those of [`codes`] that start with
    /// `spice.`, and the lines are those of `text` when a model was asked for.
    pub remarks: Vec<Diagnostic>,
    /// The text of the one asked for, with everything it needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// How a model file is encoded. Its code is ASCII, but values (`10µ`) and comments may not be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    /// UTF-8, with or without a byte-order mark.
    #[default]
    Utf8,
    /// UTF-16, low byte first. LTspice XVII writes it.
    Utf16Le,
    /// UTF-16, high byte first.
    Utf16Be,
    /// Windows-1252, and with it Latin-1: any bytes that are not one of the others.
    Windows1252,
}

/// The characters of Windows-1252 from 0x80 to 0x9F; all others are their own number. The five
/// bytes it leaves open stand for themselves, so no byte is lost.
const WINDOWS_1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

impl Encoding {
    /// The encoding of a file. UTF-16 is known by its mark, or by two leading ASCII characters.
    pub fn of(bytes: &[u8]) -> Self {
        Self::unicode(bytes).map_or(Self::Windows1252, |(_, encoding)| encoding)
    }

    fn unicode(bytes: &[u8]) -> Option<(Cow<'_, str>, Self)> {
        let wide = match bytes {
            [0xff, 0xfe, ..] | [1..=255, 0, 1..=255, 0, ..] => Some(Self::Utf16Le),
            [0xfe, 0xff, ..] | [0, 1..=255, 0, 1..=255, ..] => Some(Self::Utf16Be),
            _ => None,
        };
        if let Some(wide) = wide
            && let Some(text) = utf16(bytes, wide == Self::Utf16Le)
        {
            return Some((Cow::Owned(text), wide));
        }
        Some((Cow::Borrowed(std::str::from_utf8(bytes).ok()?), Self::Utf8))
    }

    /// The text of a file, its encoding, and with the byte-order mark if there is one.
    pub(crate) fn read(bytes: &[u8]) -> (String, Self) {
        if let Some((text, encoding)) = Self::unicode(bytes) {
            return (text.into_owned(), encoding);
        }
        let char = |b: &u8| match b {
            0x80..=0x9f => WINDOWS_1252[usize::from(b - 0x80)],
            b => char::from(*b),
        };
        (bytes.iter().map(char).collect(), Self::Windows1252)
    }

    /// The bytes of `text` in this encoding.
    ///
    /// # Errors
    /// When Windows-1252 does not have a character of the text.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, Error> {
        Ok(match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Self::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            Self::Windows1252 => {
                let byte = |c: char| {
                    let code = match c as u32 {
                        0..=0x7f | 0xa0..=0xff => Some(c as u8),
                        _ => WINDOWS_1252
                            .iter()
                            .position(|w| *w == c)
                            .map(|i| i as u8 + 0x80),
                    };
                    code.ok_or_else(|| {
                        Error::Invalid(format!(
                            "the file is in Windows-1252, which does not have {c:?}"
                        ))
                    })
                };
                text.chars().map(byte).collect::<Result<_, _>>()?
            }
        })
    }
}

/// UTF-16 as text, or `None` when it is not valid.
fn utf16(bytes: &[u8], little: bool) -> Option<String> {
    let (units, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let unit = |b: &[u8; 2]| {
        if little {
            u16::from_le_bytes(*b)
        } else {
            u16::from_be_bytes(*b)
        }
    };
    char::decode_utf16(units.iter().map(unit))
        .collect::<Result<_, _>>()
        .ok()
}

/// Through how many levels of nested subcircuits a missing name is passed up, besides to the
/// outermost: without a limit the lists of a deeply nested file grow with its size squared.
pub const MAX_NESTING: usize = 64;

/// A line with its continuations joined.
#[derive(Debug, Clone)]
struct Line {
    /// First and last line of the file, from 0.
    span: (usize, usize),
    text: String,
    /// Where each part of `text` starts, in it and in the file, and its length.
    parts: Vec<(usize, usize, usize)>,
    /// The model it defines, by its place in the list.
    model: Option<usize>,
    /// The library section it is in, by its place in the list.
    section: Option<usize>,
}

impl Line {
    fn words(&self) -> Vec<&str> {
        words(&self.text)
    }

    /// Passes over directives can skip tokenizing the much more numerous device lines.
    fn directive_words(&self) -> Vec<&str> {
        if self.text.starts_with(char::is_alphanumeric) {
            Vec::new()
        } else {
            self.words()
        }
    }

    /// Where a word of `text` is in the file; `None` when it goes over several lines.
    fn place(&self, word: &str) -> Option<Range<usize>> {
        let at = offset(&self.text, word);
        let part = self.parts.partition_point(|p| p.0 <= at).checked_sub(1)?;
        let (start, file, len) = self.parts[part];
        let from = file + (at - start);
        (at + word.len() <= start + len).then(|| from..from + word.len())
    }
}

/// Join continuations across blank and comment lines. Include expansion needs
/// only directives, while the model reader also needs the device lines.
fn joined_lines(
    text: &str,
    ranges: &[Range<usize>],
    hspice: bool,
    prefix: &str,
) -> impl Iterator<Item = Line> {
    let mut parts = ranges
        .iter()
        .enumerate()
        .filter_map(move |(i, range)| {
            let raw = text[range.clone()].trim_start();
            if raw.starts_with('*') {
                return None;
            }
            let code = uncomment(raw, hspice).trim_end();
            (!code.is_empty()).then_some((i, code))
        })
        .peekable();
    std::iter::from_fn(move || {
        let (first, code) = parts.find(|(_, code)| code.starts_with(prefix))?;
        let mut line = Line {
            span: (first, first),
            text: code.to_owned(),
            parts: vec![(0, offset(text, code), code.len())],
            model: None,
            section: None,
        };
        while let Some((i, part)) = parts.next_if(|(_, part)| part.starts_with('+')) {
            let more = &part[1..];
            line.text.push(' ');
            line.parts
                .push((line.text.len(), offset(text, more), more.len()));
            line.text.push_str(more);
            line.span.1 = i;
        }
        Some(line)
    })
}

/// The directive in lower case. A device line has none.
fn directive(words: &[&str]) -> String {
    words
        .first()
        .filter(|w| w.starts_with('.'))
        .map_or_else(String::new, |w| w.to_ascii_lowercase())
}

/// Where `part`, a slice of `whole`, starts in it.
fn offset(whole: &str, part: &str) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

/// What the file says about a model beyond what [`Model`] tells.
#[derive(Debug, Clone, Default)]
struct Scope {
    /// The subcircuit it is inside of.
    parent: Option<usize>,
    /// The library section it is in.
    section: Option<usize>,
    /// The last of the models inside, or itself.
    last: usize,
    /// PSpice's nodes after `OPTIONAL:`.
    optional: Vec<String>,
}

/// A word that names a model.
#[derive(Debug, Clone)]
struct Use {
    /// Line, by its place in the list, and place in its text.
    line: usize,
    at: Range<usize>,
    /// The model it means.
    model: Option<usize>,
}

/// A SPICE file.
#[derive(Debug, Clone)]
pub struct Library {
    text: String,
    encoding: Encoding,
    /// Byte range of each line, without its end.
    ranges: Vec<Range<usize>>,
    /// Reporting, extraction and checks share one scan of the original lines.
    encrypted: OnceLock<Option<usize>>,
    lines: Vec<Line>,
    models: Vec<Model>,
    /// One for each of `models`.
    scopes: Vec<Scope>,
    /// In file order.
    uses: Vec<Use>,
    /// Names of the library sections, `.lib name` to `.endl`.
    sections: Vec<String>,
}

/// Splits at blanks and commas outside of braces, quotes and parentheses. `=` stands alone, and
/// `PARAMS:` and the like end at their colon.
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
                let s = *start.get_or_insert(i);
                if c == ':' && depth == 0 && keyword(&text[s..=i]) {
                    out.push(&text[s..=i]);
                    start = None;
                }
            }
        }
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    out
}

/// Whether all quotes and brackets of a value are closed.
fn is_closed(value: &str) -> bool {
    let mut open = Vec::new();
    let mut quote = None;
    for c in value.chars() {
        match (quote, c) {
            (Some(q), _) => quote = Some(q).filter(|q| *q != c),
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => open.push(')'),
            (None, '[') => open.push(']'),
            (None, '{') => open.push('}'),
            (None, ')' | ']' | '}') if open.pop() != Some(c) => return false,
            _ => {}
        }
    }
    open.is_empty() && quote.is_none()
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

/// Whether a word starts one of PSpice's lists.
fn keyword(word: &str) -> bool {
    ["params:", "optional:", "text:"]
        .iter()
        .any(|k| word.eq_ignore_ascii_case(k))
}

/// How many words come before the parameters.
fn before_params(words: &[&str]) -> usize {
    let first = words.iter().position(|w| *w == "=");
    let end = first.map_or(words.len(), |i| i.saturating_sub(1));
    let list = words[..end].iter().position(|w| keyword(w) || *w == ":");
    let end = list.unwrap_or(end);
    // `PARAMS G=1` and `PARAMS : G=1`.
    let bare = |w: &str| keyword(&format!("{w}:"));
    match end.checked_sub(1) {
        Some(last) if end < words.len() && bare(words[last]) => last,
        _ => end,
    }
}

/// The parameters of a `.subckt` and its optional nodes, from the words after its name.
fn subcircuit_pairs(words: &[&str]) -> (Vec<(String, String)>, Vec<String>) {
    let (mut params, mut optional) = (Vec::new(), Vec::new());
    let mut start = 0;
    for end in 1..=words.len() {
        if end < words.len() && !list_starts(words, end) {
            continue;
        }
        let found = pairs(&words[start..end]);
        if is_optional(words, start) {
            optional.extend(found.into_iter().map(|p| p.0));
        } else {
            params.extend(found);
        }
        start = end;
    }
    (params, optional)
}

/// Whether `PARAMS:`, `OPTIONAL:` or `TEXT:` starts at word `i`, with or without a blank before
/// the colon.
fn list_starts(words: &[&str], i: usize) -> bool {
    keyword(words[i]) || words.get(i + 1) == Some(&":") && keyword(&format!("{}:", words[i]))
}

fn is_optional(words: &[&str], i: usize) -> bool {
    let is = words.get(i).and_then(|w| w.get(..8));
    list_starts(words, i) && is.is_some_and(|w| w.eq_ignore_ascii_case("optional"))
}

/// Drops an end-of-line comment: `;` everywhere, `$` after a blank. PSpice has nodes such as
/// `$N_0001` and `$G_DPWR`, so a `$` with a name behind it is a comment only at the start of a
/// line and in an HSPICE file.
fn uncomment(line: &str, hspice: bool) -> &str {
    let mut depth = 0usize;
    let mut before = None;
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '\'' | '"' => quote = Some(c),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return &line[..i],
            '$' if depth == 0
                && before.is_none_or(|(_, b): (bool, char)| b.is_whitespace())
                && (hspice || before.is_none_or(|b| b.0) || dollar_name(&line[i..]).is_none()) =>
            {
                return &line[..i];
            }
            _ => {}
        }
        // Whether the line is blank up to here, and the last character.
        before = Some((before.is_none_or(|b| b.0) && c.is_whitespace(), c));
    }
    line
}

const CDN_START: &str = "$cdnencstart";

fn encryption_marker(raw: &str) -> bool {
    let line = raw.to_ascii_lowercase();
    line.contains(CDN_START)
        || line.contains("ltspice encrypted")
        || line.trim_start().starts_with(".prot")
}

/// A possible PSpice node after `$`. An encryption marker stays a comment
/// even after expansion removes the HSPICE section delimiters.
fn dollar_name(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('$')?;
    if text
        .get(..CDN_START.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(CDN_START))
    {
        return None;
    }
    rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
        .then_some(rest)
}

/// A section loses its delimiters when it is extracted or included. In the resulting
/// file '$note' would be a node, whereas '$ note' is still a comment.
fn push_line(out: &mut String, raw: &str, leaving_section: bool) {
    let mut tail = raw;
    if leaving_section && !raw.trim_start().starts_with('*') {
        let code = uncomment(raw, true).len();
        if let Some(note) = dollar_name(&raw[code..]) {
            out.push_str(&raw[..=code]);
            out.push(' ');
            tail = note;
        }
    }
    out.push_str(tail);
    out.push('\n');
}

/// HSPICE sections change how a dollar sign starts a comment, including on section headers.
fn is_hspice(text: &str, ranges: &[Range<usize>]) -> bool {
    ranges.iter().any(|range| {
        text[range.clone()]
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ';')
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case(".endl"))
    })
}

/// Byte range of each line without its end, which is `\n`, `\r\n` or a lone `\r`.
fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut i = start;
    while i < bytes.len() {
        let returns = bytes[i..].iter().take_while(|b| **b == b'\r').count();
        if bytes.get(i + returns) == Some(&b'\n') {
            out.push(start..i);
            i += returns + 1;
            start = i;
        } else if returns > 0 {
            for _ in 0..returns {
                out.push(start..i);
                i += 1;
                start = i;
            }
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        out.push(start..bytes.len());
    }
    out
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
    /// When the file is binary. [`Self::check`] reports encryption markers and syntax errors.
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::from_text(Cow::Borrowed(text), Encoding::Utf8)
    }

    pub(crate) fn from_text(text: Cow<'_, str>, encoding: Encoding) -> Result<Self, Error> {
        crate::check_model_text(&text)?;
        let ranges = line_ranges(&text);
        let lines = joined_lines(&text, &ranges, is_hspice(&text, &ranges), "").collect();
        let mut library = Self {
            ranges,
            encrypted: OnceLock::new(),
            text: text.into_owned(),
            encoding,
            lines,
            models: Vec::new(),
            scopes: Vec::new(),
            uses: Vec::new(),
            sections: Vec::new(),
        };
        library.find_sections();
        library.find_models();
        library.find_uses();
        Ok(library)
    }

    /// Reads a SPICE file in any [`Encoding`]. [`Self::to_bytes`] gives it back in the same.
    ///
    /// # Errors
    /// As [`Self::parse`].
    pub fn read(bytes: &[u8]) -> Result<Self, Error> {
        let (text, encoding) = Encoding::read(bytes);
        Self::from_text(Cow::Owned(text), encoding)
    }

    /// The file in the encoding it was read in. Bytes that no edit touched are as they were.
    ///
    /// # Errors
    /// When an edit brought a character that the encoding does not have.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        self.encoding.encode(&self.text)
    }

    /// The encoding of the file.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The file's text, with its byte-order mark if it has one.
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

    /// Files it includes: `.include`, and `.lib` with a file name. [`Self::read_with`] reads them too.
    pub fn includes(&self) -> Vec<String> {
        self.include_paths().map(str::to_owned).collect()
    }

    fn include_paths(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter(|line| line.text.starts_with('.'))
            .filter_map(|line| Some(included(&line.words())?.0))
    }

    fn raw(&self, line: usize) -> &str {
        &self.text[self.ranges[line].clone()]
    }

    /// Finds the sections: `.lib name` with an `.endl` of its own.
    fn find_sections(&mut self) {
        let mut names: Vec<String> = Vec::new();
        let mut known: HashMap<String, usize> = HashMap::new();
        let mut open: Option<(usize, String)> = None;
        for i in 0..self.lines.len() {
            let words = self.lines[i].directive_words();
            match directive(&words).as_str() {
                ".lib" => {
                    open = match words.as_slice() {
                        [_, name] if is_section(name) => Some((i, (*name).to_owned())),
                        // `.lib 'file' tt` inside a section takes in another one.
                        _ => open,
                    };
                }
                ".endl" => {
                    if let Some((first, name)) = open.take() {
                        let id = *known.entry(name.to_ascii_lowercase()).or_insert_with(|| {
                            names.push(name);
                            names.len() - 1
                        });
                        for line in &mut self.lines[first..=i] {
                            line.section = Some(id);
                        }
                    }
                }
                _ => {}
            }
        }
        self.sections = names;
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
        let mut scopes: Vec<Scope> = Vec::new();
        let mut defines: Vec<Option<usize>> = vec![None; self.lines.len()];
        let mut open: Vec<usize> = Vec::new();
        let mut first: HashMap<String, usize> = HashMap::new();
        for (at, line) in self.lines.iter().enumerate() {
            let words = line.directive_words();
            let lines = (line.span.0 + 1, line.span.1 + 1);
            let (kind, nodes, params, optional) = match directive(&words).as_str() {
                ".subckt" if words.len() > 1 => {
                    let rest = &words[2..];
                    // Nodes end at `PARAMS:`, `OPTIONAL:` or the name of the first parameter.
                    let end = before_params(rest);
                    let end = rest[..end]
                        .iter()
                        .position(|w| w.ends_with(':'))
                        .unwrap_or(end);
                    let nodes = rest[..end].iter().map(|w| (*w).to_owned()).collect();
                    let (params, optional) = subcircuit_pairs(rest);
                    (ModelKind::Subcircuit, nodes, params, optional)
                }
                ".model" if words.len() > 2 => {
                    let kind = match a_kind_of(&words) {
                        None => words[2].to_ascii_uppercase(),
                        Some((name, at)) => {
                            let own = words.get(at).filter(|w| device(w).is_some());
                            let theirs = first.get(&name.to_ascii_lowercase()).and_then(|i| {
                                match &models[*i].kind {
                                    ModelKind::Model(kind) => Some(kind.clone()),
                                    ModelKind::Subcircuit => None,
                                }
                            });
                            own.map(|w| w.to_ascii_uppercase())
                                .or(theirs)
                                .unwrap_or_default()
                        }
                    };
                    let nodes = device(&kind).map_or(&[][..], |d| d.1);
                    let nodes = nodes.iter().map(|n| (*n).to_owned()).collect();
                    let params = pairs(&words[3..]);
                    (ModelKind::Model(kind), nodes, params, Vec::new())
                }
                ".ends" => {
                    if let Some(i) = open.pop() {
                        models[i].lines.1 = lines.1;
                        scopes[i].last = models.len() - 1;
                    }
                    continue;
                }
                _ => continue,
            };
            let id = models.len();
            let below = kind == ModelKind::Subcircuit;
            let parent = open.last().copied();
            first.entry(words[1].to_ascii_lowercase()).or_insert(id);
            defines[at] = Some(id);
            scopes.push(Scope {
                parent,
                section: line.section,
                last: id,
                optional,
            });
            if below {
                open.push(id);
            }
            models.push(Model {
                name: words[1].to_owned(),
                kind,
                nodes,
                params,
                comment: self.comment(line.span.0, line.span.1, below),
                lines,
                parent: parent.map(|i| models[i].name.clone()),
                missing: Vec::new(),
            });
        }
        for (line, model) in self.lines.iter_mut().zip(defines) {
            line.model = model;
        }
        self.models = models;
        self.scopes = scopes;
    }

    /// Finds what each line uses, and names what is missing.
    fn find_uses(&mut self) {
        let mut names = Names::new(&self.models, &self.scopes);
        let mut params: HashSet<String> = HashSet::new();
        for m in self
            .models
            .iter()
            .filter(|m| m.kind == ModelKind::Subcircuit)
        {
            params.extend(m.params.iter().map(|p| p.0.to_ascii_lowercase()));
        }
        for line in self.lines.iter().filter(|l| l.text.starts_with('.')) {
            let words = line.words();
            if is_param(&directive(&words)) {
                params.extend(pairs(&words).into_iter().map(|p| p.0.to_ascii_lowercase()));
            }
        }
        let mut uses = Vec::new();
        let mut missing: Vec<(usize, String)> = Vec::new();
        let mut told: HashSet<(usize, String)> = HashSet::new();
        let mut open: Vec<usize> = Vec::new();
        for (at, line) in self.lines.iter().enumerate() {
            if let Some(id) = line.model
                && self.models[id].kind == ModelKind::Subcircuit
            {
                open.push(id);
                names.enter(id);
                continue;
            }
            let words = line.words();
            if words
                .first()
                .is_some_and(|w| w.eq_ignore_ascii_case(".ends"))
            {
                if let Some(id) = open.pop() {
                    names.leave(id);
                }
                continue;
            }
            for used in used_models(&words, &|n| names.has(n)) {
                let model = names.find(&used, open.last().copied(), line.section);
                if used.certain == Certain::IfOfItsKind
                    && !model.is_some_and(|m| {
                        (self.models[m].kind == ModelKind::Subcircuit) == used.subcircuit
                    })
                {
                    continue;
                }
                let start = offset(&line.text, used.name);
                uses.push(Use {
                    line: at,
                    at: start..start + used.name.len(),
                    model,
                });
                let surely = match used.certain {
                    Certain::Yes => true,
                    Certain::UnlessParameter => !params.contains(&used.name.to_ascii_lowercase()),
                    Certain::No | Certain::IfOfItsKind => false,
                };
                if model.is_some() || !surely {
                    continue;
                }
                // A `.model` names its own base; its subcircuits have the name too.
                let inner = open.iter().skip(1).rev().take(MAX_NESTING).rev();
                for id in open.first().into_iter().chain(inner).chain(&line.model) {
                    // Not one without an end: its lines are not known.
                    let within = line.span.1 < self.models[*id].lines.1;
                    if within && told.insert((*id, used.name.to_owned())) {
                        missing.push((*id, used.name.to_owned()));
                    }
                }
            }
        }
        for (id, name) in missing {
            self.models[id].missing.push(name);
        }
        self.uses = uses;
    }

    /// The words in the lines of a model that name another one.
    fn uses(&self, model: &Model) -> &[Use] {
        let (first, last) = model.lines;
        let from = self
            .uses
            .partition_point(|u| self.lines[u.line].span.0 + 1 < first);
        let to = self
            .uses
            .partition_point(|u| self.lines[u.line].span.1 < last);
        self.uses.get(from..to).unwrap_or_default()
    }

    /// The lines of a model, its first and last included.
    fn body(&self, model: &Model) -> &[Line] {
        let (first, last) = model.lines;
        let from = self.lines.partition_point(|l| l.span.0 + 1 < first);
        let to = self.lines.partition_point(|l| l.span.1 < last);
        self.lines.get(from..to).unwrap_or_default()
    }

    /// The places of the models at the file's level with the name and kind of `model`: more than
    /// one in a file with sections, or one that is wrong.
    fn twins(&self, model: usize) -> impl Iterator<Item = usize> {
        let of = &self.models[model];
        self.models
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.parent.is_none()
                    && m.name.eq_ignore_ascii_case(&of.name)
                    && (m.kind == ModelKind::Subcircuit) == (of.kind == ModelKind::Subcircuit)
            })
            .map(|(i, _)| i)
    }

    /// The place of the model `name` that instances outside can use.
    fn place(&self, name: &str) -> Result<usize, Error> {
        self.models
            .iter()
            .position(|m| m.parent.is_none() && m.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| self.unknown(name))
    }

    /// Refuses a model that is different in each section.
    fn one_section(&self, model: usize) -> Result<(), Error> {
        let sections: BTreeSet<_> = self.twins(model).map(|i| self.scopes[i].section).collect();
        if sections.len() < 2 {
            return Ok(());
        }
        let names: Vec<&str> = sections
            .iter()
            .flatten()
            .map(|s| self.sections[*s].as_str())
            .collect();
        Err(Error::Invalid(format!(
            "{} is defined more than once, in the library sections {}: put the section you need \
             into a file of its own",
            self.models[model].name,
            names.join(", ")
        )))
    }

    fn named(&self, name: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// The text of model `name` with the models, parameters and functions it needs, and nothing
    /// else of the file.
    ///
    /// Of a file with library sections, only the parameters of the model's own section go along.
    ///
    /// # Errors
    /// When the file has no such model, is encrypted, or has the model or its parameters in
    /// several sections.
    pub fn extract(&self, name: &str) -> Result<String, Error> {
        if let Some(error) = self.encryption_error() {
            return Err(error);
        }
        let model = self.place(name)?;
        self.one_section(model)?;
        let mut wanted = vec![model];
        let mut seen = HashSet::from([model]);
        let mut i = 0;
        while let Some(from) = wanted.get(i).copied() {
            for used in self.uses(&self.models[from]) {
                if let Some(m) = used.model
                    && self.scopes[m].parent.is_none()
                    && seen.insert(m)
                {
                    let section = self.scopes[m].section;
                    if section.is_some() && section != self.scopes[from].section {
                        self.one_section(m)?;
                    }
                    wanted.push(m);
                }
            }
            i += 1;
        }
        // Parameters, functions and options of the file apply to every model in it, those of a
        // section to the models in it.
        let sections: HashSet<usize> = wanted
            .iter()
            .filter_map(|m| self.scopes[*m].section)
            .collect();
        let (shared, other): (Vec<&Line>, Vec<&Line>) = self
            .shared()
            .into_iter()
            .partition(|l| l.section.is_none_or(|s| sections.contains(&s)));
        self.needs_none_of(&other, &shared, &wanted)?;
        let mut spans: Vec<(usize, usize)> = shared.iter().map(|l| l.span).collect();
        for m in wanted.iter().map(|m| &self.models[*m]) {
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
        let hspice = !self.sections.is_empty() || is_hspice(&self.text, &self.ranges);
        let mut out = String::new();
        for (first, last) in spans {
            for line in first..=last {
                push_line(&mut out, self.raw(line).trim_end(), hspice);
            }
        }
        Ok(out)
    }

    /// The file's own `.param`, `.func`, `.global` and `.option` lines, not those of a
    /// subcircuit.
    fn shared(&self) -> Vec<&Line> {
        let mut subcircuits = self
            .models
            .iter()
            .filter(|m| m.kind == ModelKind::Subcircuit)
            .peekable();
        let mut inside = 0;
        self.lines
            .iter()
            .filter(|l| {
                let at = l.span.0 + 1;
                while let Some(m) = subcircuits.next_if(|m| m.lines.0 <= at) {
                    inside = inside.max(m.lines.1);
                }
                let head = directive(&l.directive_words());
                at > inside
                    && (is_param(&head)
                        || head.starts_with(".opt")
                        || matches!(head.as_str(), ".func" | ".global"))
            })
            .collect()
    }

    /// Refuses to leave out the lines `other` when a value in the lines `shared` or the models
    /// `wanted` has a parameter or function of them.
    fn needs_none_of(
        &self,
        other: &[&Line],
        shared: &[&Line],
        wanted: &[usize],
    ) -> Result<(), Error> {
        let mut left: HashMap<String, usize> = HashMap::new();
        for line in other {
            for name in defined(&line.words()) {
                left.entry(name).or_insert(line.section.unwrap_or_default());
            }
        }
        if left.is_empty() {
            return Ok(());
        }
        let bodies = wanted.iter().flat_map(|m| self.body(&self.models[*m]));
        let lines: Vec<&Line> = shared.iter().copied().chain(bodies).collect();
        for line in &lines {
            for name in defined(&line.words()) {
                left.remove(&name);
            }
            if let Some(m) = line.model.map(|m| &self.models[m])
                && m.kind == ModelKind::Subcircuit
            {
                for (name, _) in &m.params {
                    left.remove(&name.to_ascii_lowercase());
                }
            }
        }
        for line in lines {
            let words = line.words();
            for (i, word) in words.iter().enumerate() {
                if !(i > 0 && words[i - 1] == "=" || word.starts_with(['{', '\''])) {
                    continue;
                }
                let names = word.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                for name in names {
                    if let Some(section) = left.get(&name.to_ascii_lowercase()) {
                        return Err(Error::Invalid(format!(
                            "line {} needs {name}, which is set in the library section {} and \
                             not beside the model: put both into a file of their own",
                            line.span.0 + 1,
                            self.sections.get(*section).map_or("", String::as_str)
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn unknown(&self, name: &str) -> Error {
        let known = self.models.iter().filter(|m| m.parent.is_none());
        Error::UnknownModel {
            name: name.to_owned(),
            known: known.map(|m| m.name.clone()).collect(),
        }
    }

    /// Changes a parameter of model `name`, or adds it, and leaves everything else as it is.
    ///
    /// # Errors
    /// When the file has no such model, the parameter or value is not one word, the value is
    /// spread over lines, or the model does not have it afterwards because of an open bracket or
    /// quote. The file is then as it was.
    pub fn set_param(&mut self, name: &str, param: &str, value: &str) -> Result<(), Error> {
        let id = self.place(name)?;
        let one = |w: &str| {
            !w.is_empty() && !w.contains(['\n', '\r', ';']) && words(w) == [w] && w != "="
        };
        if !one(param) || !one(value) || !is_closed(value) {
            return Err(Error::Invalid(format!(
                "{param}={value}: give a name and a number, or an expression in braces"
            )));
        }
        let model = &self.models[id];
        let subcircuit = model.kind == ModelKind::Subcircuit;
        let optional = &self.scopes[id].optional;
        if optional.iter().any(|o| o.eq_ignore_ascii_case(param)) {
            return Err(Error::Invalid(format!(
                "{param} is an optional node of {name}, not a parameter"
            )));
        }
        let line = self
            .lines
            .iter()
            .find(|l| l.model == Some(id))
            .ok_or_else(|| self.unknown(name))?;
        let found = line.words();
        let at = found
            .windows(2)
            .position(|w| w[0].eq_ignore_ascii_case(param) && w[1] == "=");
        let text = if let Some(at) = at {
            let place = found.get(at + 2).and_then(|old| line.place(old));
            let Some(place) = place else {
                return Err(Error::Invalid(format!(
                    "{param}: its value is spread over lines, or there is none; rewrite the model"
                )));
            };
            self.with(from_ref(&place), value)
        } else {
            // A new parameter goes on a line of its own.
            let (_, start, len) = line.parts.last().copied().unwrap_or_default();
            let end = start + len;
            let pspice = self.dialect() == Dialect::Pspice;
            // The words after the name, and the last list in them.
            let rest = found.get(2..).unwrap_or_default();
            let list = (0..rest.len()).rfind(|i| list_starts(rest, *i));
            let intro = match list {
                _ if !subcircuit => "",
                Some(i) if rest[i][..1].eq_ignore_ascii_case("p") => "",
                None if !model.params.is_empty() || !pspice => "",
                _ => "PARAMS: ",
            };
            let texts = list.filter(|i| rest[*i][..1].eq_ignore_ascii_case("t"));
            if let Some(place) = texts.and_then(|i| line.place(rest[i])) {
                // `TEXT:` comes last.
                let before = (0..rest.len())
                    .filter(|i| list_starts(rest, *i))
                    .rev()
                    .nth(1);
                let intro = match before {
                    Some(i) if rest[i][..1].eq_ignore_ascii_case("p") => "",
                    _ => intro,
                };
                let at = place.start;
                self.with(from_ref(&(at..at)), &format!("{intro}{param}={value} "))
            } else {
                let keep_open = !subcircuit && len > 0 && closes_list(&line.text);
                let at = if keep_open { end - 1 } else { end };
                let from = self.text[..at].trim_end().len();
                let new_line = self.line_end(line.span.1);
                self.with(
                    from_ref(&(from..at)),
                    &format!("{new_line}+ {intro}{param}={value}"),
                )
            }
        };
        let after = Self::from_text(text.into(), self.encoding)?;
        let is = |p: &&(String, String)| p.0.eq_ignore_ascii_case(param);
        let other = |p: &&(String, String)| !is(p);
        let same = self.models_match(&after, |i, a, b| {
            let params = if i == id {
                b.params.iter().filter(is).any(|p| p.1 == value)
                    && a.params
                        .iter()
                        .filter(other)
                        .eq(b.params.iter().filter(other))
            } else {
                a.params == b.params
            };
            params && a.name == b.name
        }) && self
            .scopes
            .iter()
            .map(|s| &s.optional)
            .eq(after.scopes.iter().map(|s| &s.optional));
        if !same {
            return Err(self.damaged(id));
        }
        *self = after;
        Ok(())
    }

    /// Gives model `name` another name, also where the file uses it. Nodes and parameters with
    /// that name stay, and so do the models of a subcircuit that have it too.
    ///
    /// # Errors
    /// When the file has no such model, `new` is taken or not a name, or the file does not have
    /// it afterwards because of an open bracket or quote. The file is then as it was.
    pub fn rename(&mut self, name: &str, new: &str) -> Result<(), Error> {
        let id = self.place(name)?;
        let odd = [
            '=', '*', '$', ';', '\n', '\r', '"', '\'', '(', ')', '[', ']', '{', '}',
        ];
        if words(new) != [new]
            || new.contains(odd)
            || new.starts_with(['+', '.'])
            || new.ends_with(':')
        {
            return Err(Error::Invalid(format!("{new:?} is not a model name")));
        }
        if !new.eq_ignore_ascii_case(name) && self.named(new).is_some() {
            return Err(Error::Invalid(format!("the file already has a {new}")));
        }
        // All of that name, so that every section keeps its model.
        let models: HashSet<usize> = self.twins(id).collect();
        let mut found: Vec<(&Line, &str)> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        for line in &self.lines {
            let words = line.directive_words();
            if let Some(m) = line.model {
                if models.contains(&m) {
                    found.push((line, words[1]));
                }
                if self.models[m].kind == ModelKind::Subcircuit {
                    open.push(m);
                }
            } else if words
                .first()
                .is_some_and(|w| w.eq_ignore_ascii_case(".ends"))
                && open.pop().is_some_and(|m| models.contains(&m))
                && let Some(end) = words.get(1).filter(|w| w.eq_ignore_ascii_case(name))
            {
                found.push((line, end));
            }
        }
        for used in &self.uses {
            if used.model.is_some_and(|m| models.contains(&m)) {
                let line = &self.lines[used.line];
                found.push((line, &line.text[used.at.clone()]));
            }
        }
        let places: Option<Vec<Range<usize>>> = found.iter().map(|(l, w)| l.place(w)).collect();
        let mut places = places.ok_or_else(|| self.damaged(id))?;
        places.sort_unstable_by_key(|p| p.start);
        let after = Self::from_text(self.with(&places, new).into(), self.encoding)?;
        // A digital interface has the names of its converters as values.
        let quotes = ['"', '\''];
        let same_param = |(a, b): (&(String, String), &(String, String))| {
            let renamed = a.1.starts_with(quotes)
                && a.1.trim_matches(quotes).eq_ignore_ascii_case(name)
                && b.1.trim_matches(quotes) == new;
            a.0 == b.0 && (a.1 == b.1 || renamed)
        };
        let same = self.models_match(&after, |i, a, b| {
            let name = if models.contains(&i) { new } else { &a.name };
            b.name == name
                && a.params.len() == b.params.len()
                && a.params.iter().zip(&b.params).all(same_param)
        }) && self
            .uses
            .iter()
            .map(|u| u.model)
            .eq(after.uses.iter().map(|u| u.model));
        if !same {
            return Err(self.damaged(id));
        }
        *self = after;
        Ok(())
    }

    /// An edit may change names and parameters, but must leave the same devices and nodes.
    fn models_match(&self, after: &Self, allowed: impl Fn(usize, &Model, &Model) -> bool) -> bool {
        self.models.len() == after.models.len()
            && self
                .models
                .iter()
                .zip(&after.models)
                .enumerate()
                .all(|(i, (a, b))| a.kind == b.kind && a.nodes == b.nodes && allowed(i, a, b))
    }

    fn damaged(&self, model: usize) -> Error {
        let m = &self.models[model];
        Error::Invalid(format!(
            "{} cannot be changed: look for an open bracket or quote in line {}, or where it is \
             used",
            m.name, m.lines.0
        ))
    }

    /// The text with `new` at each of `places`, which are in order.
    fn with(&self, places: &[Range<usize>], new: &str) -> String {
        let mut out = String::with_capacity(self.text.len() + places.len() * new.len());
        let mut at = 0;
        for place in places {
            out.push_str(&self.text[at..place.start]);
            out.push_str(new);
            at = place.end;
        }
        out.push_str(&self.text[at..]);
        out
    }

    /// How line `i` ends; the last line of a file may have to look at the one before.
    fn line_end(&self, i: usize) -> &str {
        let end = |i: usize| {
            let next = self.ranges.get(i + 1).map_or(self.text.len(), |r| r.start);
            &self.text[self.ranges[i].end..next]
        };
        let ends = [Some(i), i.checked_sub(1)].into_iter().flatten().map(end);
        ends.into_iter().find(|e| !e.is_empty()).unwrap_or("\n")
    }

    /// Reports and symbols need to check the extracted model and keep its text.
    pub(crate) fn extracted(&self, name: &str) -> Result<Self, Error> {
        Self::from_text(self.extract(name)?.into(), Encoding::Utf8)
    }

    pub(crate) fn into_text(self) -> String {
        self.text
    }

    /// What the file has: all its models but those inside a subcircuit, or with a name only that model, its remarks and
    /// its text.
    ///
    /// # Errors
    /// When the file is encrypted, or as [`Self::extract`].
    pub fn report(&self, model: Option<&str>) -> Result<Report, Error> {
        if let Some(error) = self.encryption_error() {
            return Err(error);
        }
        let part = model.map(|name| self.extracted(name)).transpose()?;
        let from = part.as_ref().unwrap_or(self);
        let models = from.models.iter().filter(|m| match model {
            Some(name) => m.parent.is_none() && m.name.eq_ignore_ascii_case(name),
            None => m.parent.is_none(),
        });
        let mut remarks = from.check();
        if part.is_some() {
            remarks.extend(self.left_out());
        }
        Ok(Report {
            dialect: from.dialect(),
            models: models.cloned().collect(),
            remarks,
            text: part.map(Self::into_text),
        })
    }

    /// The dialect the file is written in.
    pub fn dialect(&self) -> Dialect {
        let mut found = Dialect::Generic;
        let includes = self.include_paths().next().is_some();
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
            } else if found == Dialect::Generic && section && !includes {
                found = Dialect::Hspice;
            }
        }
        found
    }

    /// [`Error::Encrypted`] with the first encryption marker, if there is one. Check before using a
    /// model or printing its text.
    pub fn encryption_error(&self) -> Option<Error> {
        self.encrypted
            .get_or_init(|| (0..self.ranges.len()).find(|&i| encryption_marker(self.raw(i))))
            .map(|i| Error::Encrypted { line: i + 1 })
    }

    /// The lines of the file that a model taken out goes without although they can change its
    /// results: a temperature, and files that it includes.
    pub(crate) fn left_out(&self) -> Vec<Diagnostic> {
        let includes = self.include_paths().map(|path| {
            let message = format!("the file includes {path}, which was not read and is left out");
            Diagnostic::warning(codes::SPICE_LEFT_OUT, message).about(path)
        });
        let mut inside = 0usize;
        let mut temperatures = Vec::new();
        for line in &self.lines {
            match directive(&line.directive_words()).as_str() {
                ".subckt" => inside += 1,
                ".ends" => inside = inside.saturating_sub(1),
                ".temp" if inside == 0 => {
                    let message = format!("the file sets {}, which is left out", line.text);
                    let note = Diagnostic::warning(codes::SPICE_LEFT_OUT, message);
                    temperatures.push(note.about(line.text.clone()));
                }
                _ => {}
            }
        }
        includes.chain(temperatures).collect()
    }

    /// What to know before using the file: syntax errors, models that are missing, and what
    /// KiCad's ngspice or Altium's simulator reads differently.
    pub fn check(&self) -> Vec<Diagnostic> {
        if let Some(Error::Encrypted { line }) = self.encryption_error() {
            let note = Diagnostic::error(codes::SPICE_ENCRYPTED, ENCRYPTED);
            return vec![note.on_line(number_of(line))];
        }
        let mut out = Vec::new();
        let mut say = |note: Diagnostic| out.push(note);
        let syntax = |line: usize, message: String| {
            Diagnostic::error(codes::SPICE_SYNTAX, message).on_line(number_of(line))
        };
        let mut open: Vec<(usize, &str)> = Vec::new();
        for line in &self.lines {
            let at = line.span.0 + 1;
            let words = line.directive_words();
            match directive(&words).as_str() {
                ".subckt" => match words.get(1) {
                    Some(name) => open.push((at, name)),
                    None => say(syntax(at, ".subckt has no name".to_owned())),
                },
                ".ends" => {
                    let name = words.get(1);
                    match (open.pop(), name) {
                        (None, _) => say(syntax(at, ".ends without .subckt".to_owned())),
                        (Some((_, a)), Some(b)) if !a.eq_ignore_ascii_case(b) => {
                            say(syntax(at, format!(".ends {b} closes .subckt {a}")));
                        }
                        _ => {}
                    }
                }
                ".model" if words.len() < 3 => {
                    say(syntax(at, ".model needs a name and a type".to_owned()));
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
                say(syntax(at, format!("the {what} do not match")));
            }
        }
        for (at, name) in open {
            say(syntax(at, format!(".subckt {name} has no .ends")));
        }
        let mut names = BTreeSet::new();
        for (m, scope) in self.models.iter().zip(&self.scopes) {
            let key = (scope.parent, m.name.to_ascii_lowercase());
            if !names.insert(key) {
                let message = format!("{} is defined twice", m.name);
                let note = Diagnostic::error(codes::SPICE_DEFINED_TWICE, message);
                say(note.on_line(number_of(m.lines.0)).about(m.name.clone()));
            }
            let mut nodes = BTreeSet::new();
            if let Some(n) = m
                .nodes
                .iter()
                .find(|n| !nodes.insert(n.to_ascii_lowercase()))
            {
                let message = format!("{} has two nodes {n}", m.name);
                let note = Diagnostic::error(codes::SPICE_NODES, message);
                say(note.on_line(number_of(m.lines.0)).about(m.name.clone()));
            }
            // Those of the models inside are the parent's too.
            if m.parent.is_none() && !m.missing.is_empty() {
                let message = format!(
                    "{} uses {}, which the file does not have",
                    m.name,
                    m.missing.join(", ")
                );
                let mut note = Diagnostic::error(codes::SPICE_MISSING, message);
                note.items.clone_from(&m.missing);
                say(note.on_line(number_of(m.lines.0)));
            }
        }
        self.instances(&mut say);
        let mut micro = self.lines.iter().filter_map(|l| Some((l, micro(&l.text)?)));
        if let Some((line, value)) = micro.next() {
            let others = micro.count();
            let more = match others {
                0 => String::new(),
                n => format!(", and so in {n} more lines"),
            };
            let what = if value.ends_with(char::REPLACEMENT_CHARACTER) {
                "lost a character when the file was decoded, which was µ if it means micro: write u"
            } else {
                "has the character µ, which a simulator may not know and leave out: write u"
            };
            let note = Diagnostic::warning(codes::SPICE_MICRO, format!("{value} {what}{more}"));
            let note = note.on_line(number_of(line.span.0 + 1)).about(value);
            say(note.times(number_of(others + 1)));
        }
        for path in self.include_paths() {
            let message = format!("it includes {path}: put that file's models into this one");
            say(Diagnostic::error(codes::SPICE_INCLUDE, message).about(path));
        }
        match self.dialect() {
            Dialect::Ltspice => say(Diagnostic::warning(
                codes::SPICE_LTSPICE,
                "LTspice syntax: its own A devices and element parameters may fail in KiCad and \
                 Altium",
            )),
            Dialect::Hspice => say(Diagnostic::warning(
                codes::SPICE_SECTIONS,
                "HSPICE library sections: take out the section you need",
            )),
            // KiCad's default mode and Altium both read PSpice.
            Dialect::Pspice | Dialect::Generic => {}
        }
        out
    }

    /// Subcircuit instances with another number of nodes than the subcircuit.
    fn instances(&self, say: &mut impl FnMut(Diagnostic)) {
        for used in &self.uses {
            let line = &self.lines[used.line];
            let Some(id) = used.model else {
                continue;
            };
            let words = line.words();
            if !words.first().is_some_and(|w| w.starts_with(['x', 'X'])) {
                continue;
            }
            let sub = &self.models[id];
            let bare = bare_words(&words);
            let of = &line.text[used.at.clone()];
            // The name before the nodes, the subcircuit after them.
            let nodes = bare
                .iter()
                .position(|w| offset(&line.text, w) == used.at.start)
                .unwrap_or_default()
                .saturating_sub(1);
            let optional = self.scopes[id].optional.len();
            let fits = (sub.nodes.len()..=sub.nodes.len() + optional).contains(&nodes);
            if sub.kind == ModelKind::Subcircuit && !fits {
                let has = match optional {
                    0 => String::new(),
                    n => format!(", and {n} optional ones"),
                };
                let message = format!(
                    "{} connects {nodes} nodes, but {of} has {}{has}",
                    bare[0],
                    sub.nodes.len()
                );
                let note = Diagnostic::error(codes::SPICE_NODES, message);
                say(note
                    .on_line(number_of(line.span.0 + 1))
                    .about(bare[0])
                    .about(of));
            }
        }
    }
}

/// A line or a count as a diagnostic has it.
fn number_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The models of a file by name, as its lines see them one after the other.
struct Names<'a> {
    scopes: &'a [Scope],
    /// A number for each name in lower case.
    ids: HashMap<String, usize>,
    /// Name and whether it is a subcircuit, of each model.
    keys: Vec<(usize, bool)>,
    /// The models inside each subcircuit, one level down.
    children: Vec<Vec<usize>>,
    /// All models of a name, in file order.
    all: Vec<Vec<usize>>,
    /// The first of a name at the file's level, by section and in any.
    sections: HashMap<((usize, bool), Option<usize>), usize>,
    first: HashMap<(usize, bool), usize>,
    /// Those of the open subcircuits, with the subcircuit, the innermost last.
    open: HashMap<(usize, bool), Vec<(usize, usize)>>,
}

impl<'a> Names<'a> {
    fn new(models: &[Model], scopes: &'a [Scope]) -> Self {
        let mut this = Self {
            scopes,
            ids: HashMap::new(),
            keys: Vec::new(),
            children: vec![Vec::new(); models.len()],
            all: Vec::new(),
            sections: HashMap::new(),
            first: HashMap::new(),
            open: HashMap::new(),
        };
        for (i, (model, scope)) in models.iter().zip(scopes).enumerate() {
            let next = this.ids.len();
            let id = *this
                .ids
                .entry(model.name.to_ascii_lowercase())
                .or_insert(next);
            if id == next {
                this.all.push(Vec::new());
            }
            this.all[id].push(i);
            let key = (id, model.kind == ModelKind::Subcircuit);
            this.keys.push(key);
            if let Some(parent) = scope.parent {
                this.children[parent].push(i);
            } else {
                this.sections.entry((key, scope.section)).or_insert(i);
                this.first.entry(key).or_insert(i);
            }
        }
        this
    }

    /// Whether any model has the name.
    fn has(&self, name: &str) -> bool {
        self.ids.contains_key(&name.to_ascii_lowercase())
    }

    /// The lines of a subcircuit start: its own models hide those outside.
    fn enter(&mut self, model: usize) {
        for child in &self.children[model] {
            let open = self.open.entry(self.keys[*child]).or_default();
            if open.last().is_none_or(|(of, _)| *of != model) {
                open.push((model, *child));
            }
        }
    }

    fn leave(&mut self, model: usize) {
        for child in &self.children[model] {
            if let Some(open) = self.open.get_mut(&self.keys[*child])
                && open.last().is_some_and(|(of, _)| *of == model)
            {
                open.pop();
            }
        }
    }

    /// The model a word means in a line of the subcircuit `within` and of a section: one of the
    /// kind the line asks for when there is one.
    fn find(&self, used: &Used, within: Option<usize>, section: Option<usize>) -> Option<usize> {
        let id = *self.ids.get(&used.name.to_ascii_lowercase())?;
        let visible = |key: (usize, bool)| {
            let open = self.open.get(&key).and_then(|o| o.last()).map(|o| o.1);
            open.or_else(|| self.sections.get(&(key, section)).copied())
                .or_else(|| self.sections.get(&(key, None)).copied())
                .or_else(|| self.first.get(&key).copied())
        };
        visible((id, used.subcircuit))
            .or_else(|| visible((id, !used.subcircuit)))
            // One further inside, which some files count on.
            .or_else(|| {
                let within = within?;
                let next = self.all[id].partition_point(|m| *m <= within);
                let model = *self.all[id].get(next)?;
                (model <= self.scopes[within].last).then_some(model)
            })
    }
}

/// Whether a name that the file does not have is a model that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Certain {
    Yes,
    /// `R1 a b RX` may have its value from a parameter.
    UnlessParameter,
    No,
    /// Any word at its place can be something else: it counts only when the file has a model of
    /// the kind that the line asks for.
    IfOfItsKind,
}

/// The model that a line names.
struct Used<'a> {
    name: &'a str,
    /// Whether the line asks for a `.subckt`.
    subcircuit: bool,
    certain: Certain,
}

/// Words before the first parameter.
fn bare_words<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let bare = words[..before_params(words)].iter().copied();
    bare.filter(|w| !w.ends_with(':')).collect()
}

/// The words of a line that name models. `known` tells whether the file has a model of a name.
fn used_models<'a>(words: &[&'a str], known: &dyn Fn(&str) -> bool) -> Vec<Used<'a>> {
    let head = words.first().map_or("", |w| *w);
    let kind = words.get(2).map_or("", |w| *w);
    let interface = head.eq_ignore_ascii_case(".model") && kind.eq_ignore_ascii_case("uio");
    let one = used_model(words, known);
    let listed = |name: &'a str| Used {
        name,
        subcircuit: interface,
        certain: Certain::IfOfItsKind,
    };
    let letter = head.chars().next().map(|c| c.to_ascii_lowercase());
    let more: Vec<&str> = if interface {
        // PSpice's digital interfaces name their converters: `AtoD1="AtoD_LS"`.
        let values = words[3..].iter().filter(|w| w.starts_with(['"', '\'']));
        values.map(|w| w.trim_matches(['"', '\''])).collect()
    } else if one.is_none() && matches!(letter, Some('u' | 'n' | 'o' | 'p' | 'y' | 't')) {
        // Digital devices of PSpice and lines of ngspice: a varying number of nodes, then the
        // models. `DGTLNET=net MODEL` has one more behind the parameter.
        let nets = words
            .windows(4)
            .filter(|w| w[0].eq_ignore_ascii_case("dgtlnet"));
        let behind = nets.filter(|w| w[1] == "=").map(|w| w[3]);
        let bare = bare_words(words);
        bare.get(2..)
            .unwrap_or_default()
            .iter()
            .copied()
            .chain(behind)
            .collect()
    } else {
        Vec::new()
    };
    let more = more.into_iter().filter(|w| known(w)).map(listed);
    one.into_iter().chain(more).collect()
}

/// The one word of a line that names a model. `known` tells whether the file has a model of a name.
fn used_model<'a>(words: &[&'a str], known: &dyn Fn(&str) -> bool) -> Option<Used<'a>> {
    let yes = |name| Used {
        name,
        subcircuit: false,
        certain: Certain::Yes,
    };
    let head = words.first()?;
    if head.eq_ignore_ascii_case(".model") {
        return a_kind_of(words).map(|(name, _)| yes(name));
    }
    let bare = bare_words(words);
    let at = |i: usize| bare.get(i).copied();
    let letter = head.chars().next()?.to_ascii_lowercase();
    let used = match letter {
        'x' => Used {
            subcircuit: true,
            ..yes(instance_of(&bare, known)?)
        },
        'd' => yes(at(3)?),
        'j' | 'z' | 'w' => yes(at(4)?),
        // The substrate node is optional.
        'q' => match (at(4), at(5)) {
            (Some(four), Some(five)) if !known(four) && !number(five) => yes(five),
            (four, _) => yes(four?),
        },
        'm' => match (at(4), at(5)) {
            (Some(four), Some(five)) if !known(four) && !number(five) => yes(five),
            (Some(four), None) => yes(four),
            (_, five) => yes(five?),
        },
        's' | 'o' => yes(at(5)?),
        // `R1 a b MODEL 1k`, `R1 a b 1k MODEL`, and `R1 a b VALUE`, a parameter without braces.
        'r' | 'c' | 'l' => {
            let two = || [at(3), at(4)].into_iter().flatten();
            let name = two().find(|w| known(w)).or_else(|| {
                let word = two().find(|w| !number(w))?;
                (plain_name(word) && !ELEMENT_WORDS.iter().any(|k| word.eq_ignore_ascii_case(k)))
                    .then_some(word)
            });
            Used {
                certain: Certain::UnlessParameter,
                ..yes(name?)
            }
        }
        // `K1 L1 L2 0.9 CORE`: after the coupling.
        'k' => {
            let value = |w: &&str| number(w) || w.starts_with(['{', '\'']);
            let coupling = bare.iter().skip(2).position(value)? + 2;
            yes(at(coupling + 1).filter(|w| known(w) || plain_name(w))?)
        }
        'a' => {
            let name = bare.last().filter(|_| bare.len() > 1)?;
            Used {
                // An A device of LTspice has eight nodes and then a type of its own.
                certain: if bare.len() == 10 || !plain_name(name) {
                    Certain::No
                } else {
                    Certain::Yes
                },
                ..yes(name)
            }
        }
        _ => return None,
    };
    (!used.name.starts_with('{')).then_some(used)
}

/// What may follow the value of a resistor, capacitor or inductor without being a model.
const ELEMENT_WORDS: [&str; 7] = ["noiseless", "tc", "temp", "poly", "m", "ic", "value"];

/// The subcircuit of an instance: its last word, or the one before a comment such as `$note`.
fn instance_of<'a>(bare: &[&'a str], known: &dyn Fn(&str) -> bool) -> Option<&'a str> {
    let last = *bare.last().filter(|_| bare.len() > 1)?;
    if known(last) {
        return Some(last);
    }
    let note = bare.iter().skip(2).position(|w| w.starts_with('$'));
    let before = note.map(|i| bare[i + 1]).filter(|w| known(w));
    Some(before.unwrap_or(last))
}

/// Whether a word can be a name and not an expression.
fn plain_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '#' | '$' | '%' | '!'))
}

/// Whether the one argument of a `.lib` is the name of a section of this file and not a path.
fn is_section(word: &str) -> bool {
    !word.contains(['"', '\'', '.', '/', '\\'])
}

fn is_param(head: &str) -> bool {
    matches!(head, ".param" | ".params")
}

/// The parameters or the function a `.param` or `.func` line defines, in lower case.
fn defined(words: &[&str]) -> Vec<String> {
    match words {
        [head, ..] if is_param(&head.to_ascii_lowercase()) => {
            let found = pairs(words).into_iter();
            found.map(|p| p.0.to_ascii_lowercase()).collect()
        }
        [head, name, ..] if head.eq_ignore_ascii_case(".func") => vec![name.to_ascii_lowercase()],
        _ => Vec::new(),
    }
}

/// Whether a `.model` ends with the parenthesis around its parameters, not with one of a value.
fn closes_list(text: &str) -> bool {
    if !text.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    for (i, c) in text.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return !text[..i].trim_end().ends_with('=');
        }
    }
    true
}

/// The number before the first micro sign of a line, with the sign. A file that was decoded wrongly has the
/// replacement character in its place.
fn micro(text: &str) -> Option<&str> {
    let is_micro = |c: char| matches!(c, '\u{b5}' | '\u{3bc}' | char::REPLACEMENT_CHARACTER);
    text.match_indices(is_micro).find_map(|(i, sign)| {
        let before = text[..i].trim_end();
        let number = before.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        (number.len() < before.len()).then(|| &text[number.len()..i + sign.len()])
    })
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
    word.strip_prefix(['+', '-'])
        .unwrap_or(word)
        .starts_with(|c: char| c.is_ascii_digit() || c == '.')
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
        assert_eq!(remarks, []);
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
