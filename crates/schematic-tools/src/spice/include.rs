//! Model files that include others, put together into one text.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use super::{Encoding, Library, Line, is_hspice, is_section, joined_lines, line_ranges};
use crate::{Error, decode_text, model_text};

/// How deep files may include each other.
const MAX_DEPTH: usize = 16;
/// How many files are opened for one, and how many bytes they have together at most.
const MAX_FILES: usize = 1024;
const MAX_BYTES: usize = 64 << 20;

/// The file that a line includes, as written but for its quotes, and the library section it takes.
pub(super) fn included<'a>(words: &[&'a str]) -> Option<(&'a str, Option<&'a str>)> {
    let head = words.first()?;
    let word = *words.get(1)?;
    let path = word.trim_matches(['"', '\'']);
    if head
        .get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case(".inc"))
    {
        Some((path, None))
    } else {
        // `.lib tt` opens a section of its own file.
        (head.eq_ignore_ascii_case(".lib") && (words.len() > 2 || !is_section(word)))
            .then(|| (path, words.get(2).copied()))
    }
}

impl Library {
    /// Reads a SPICE file and puts each file that it includes in place of the line that names it, so
    /// that a model finds what it needs in any of them. Of `.lib "file" section` only the section comes
    /// in. `open` gives the contents of a file by its name: as the line has it, below the folder of the
    /// file that includes it (`more.lib` in `sub/base.lib` is `sub/more.lib`). A file that it does not
    /// give stays an include, and [`Self::check`] says so.
    ///
    /// [`Self::text`] is then the text of all of them, in UTF-8, and lines count from its start.
    ///
    /// # Errors
    /// As [`Self::parse`]; when a file includes itself or lacks a section; and when there are too many
    /// or too large files.
    pub fn read_with(
        bytes: &[u8],
        open: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, Error> {
        let (text, encoding) = model_text(bytes);
        Self::from_text(Cow::Owned(text), encoding)?.with_includes(open)
    }

    /// Expands includes as in [`Self::read_with`] on a library already read, such as the one
    /// in [`crate::model_file::ModelFile::Spice`]. A library without includes stays as it is.
    ///
    /// # Errors
    /// As [`Self::read_with`].
    pub fn with_includes(
        mut self,
        open: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, Error> {
        if self.include_paths().next().is_none() {
            return Ok(self);
        }
        let mut whole = Whole {
            open,
            out: String::new(),
            inside: 0,
            files: 0,
            above: Vec::new(),
            there: HashSet::new(),
        };
        let directives = self
            .lines
            .drain(..)
            .filter(|line| line.text.starts_with('.'));
        whole.add(&self.text, &self.ranges, directives, "", None, false)?;
        drop(self);
        Self::from_text(Cow::Owned(whole.out), Encoding::Utf8)
    }
}

/// The text of several files.
struct Whole<'a> {
    open: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
    out: String,
    /// How many subcircuits are open at the end of `out`.
    inside: usize,
    files: usize,
    /// The files, with the section, whose text is being added.
    above: Vec<(String, Option<String>)>,
    /// Those that are in the text and not in a subcircuit, so that every line below sees them.
    there: HashSet<(String, Option<String>)>,
}

impl Whole<'_> {
    /// Adds the text of the file `name`, or one section of it.
    fn add(
        &mut self,
        text: &str,
        ranges: &[Range<usize>],
        directives: impl Iterator<Item = Line>,
        name: &str,
        section: Option<&str>,
        leaving_section: bool,
    ) -> Result<(), Error> {
        let mut found = section.is_none();
        // Whether the lines here are wanted.
        let mut open = found;
        let mut directives = directives.peekable();
        let mut next = 0;
        while next < ranges.len() {
            let first = next;
            let line = directives.next_if(|line| line.span.0 == first);
            let last = line.as_ref().map_or(first, |line| line.span.1);
            next = last + 1;
            let raw = &text[ranges[first].start..ranges[last].end];
            let words = line.as_ref().map_or_else(Vec::new, Line::words);
            let head = super::directive(&words);
            if let Some(wanted) = section {
                match (head.as_str(), words.as_slice()) {
                    (".lib", [_, this]) if is_section(this) => {
                        open = this.eq_ignore_ascii_case(wanted);
                        found |= open;
                        if open {
                            self.preserve_marker(raw)?;
                        }
                        continue;
                    }
                    (".endl", _) => {
                        if open {
                            self.preserve_marker(raw)?;
                        }
                        open = false;
                        continue;
                    }
                    _ => {}
                }
            }
            if !open {
                continue;
            }
            if let Some((path, part)) = included(&words)
                && self.include(&below(name, path), part, raw)?
            {
                continue;
            }
            match head.as_str() {
                ".subckt" => self.inside += 1,
                ".ends" => self.inside = self.inside.saturating_sub(1),
                _ => {}
            }
            for range in &ranges[first..next] {
                self.push_line(&text[range.clone()], leaving_section)?;
            }
        }
        if found {
            Ok(())
        } else {
            Err(Error::Invalid(format!(
                "{name} has no library section {}",
                section.unwrap_or_default()
            )))
        }
    }

    fn push_line(&mut self, raw: &str, leaving_section: bool) -> Result<(), Error> {
        super::push_line(&mut self.out, raw, leaving_section);
        if self.out.len() > MAX_BYTES {
            return Err(Error::Invalid(format!(
                "the file and those it includes have more than {} MiB",
                MAX_BYTES >> 20
            )));
        }
        Ok(())
    }

    /// A directive lost during expansion can itself carry an encryption marker.
    fn preserve_marker(&mut self, raw: &str) -> Result<(), Error> {
        for line in raw
            .split(['\r', '\n'])
            .filter(|s| super::encryption_marker(s))
        {
            self.out.push_str("* ");
            self.push_line(line, false)?;
        }
        Ok(())
    }

    /// Adds an included file; `false` when it is not there.
    fn include(&mut self, name: &str, section: Option<&str>, raw: &str) -> Result<bool, Error> {
        let key = (name.to_owned(), section.map(str::to_ascii_lowercase));
        if self.above.contains(&key) {
            return Err(Error::Invalid(format!("{name} includes itself")));
        }
        if self.there.contains(&key) {
            self.preserve_marker(raw)?;
            return Ok(true);
        }
        self.files += 1;
        if self.above.len() == MAX_DEPTH || self.files > MAX_FILES {
            return Err(Error::Invalid(format!(
                "the files include each other too often to read {name}: at most {MAX_FILES} files, \
                 {MAX_DEPTH} deep"
            )));
        }
        let Some(bytes) = (self.open)(name) else {
            return Ok(false);
        };
        self.preserve_marker(raw)?;
        let text = decode_text(&bytes);
        crate::check_model_text(&text)
            .map_err(|e| Error::Parse(format!("{name}: {}", e.reason())))?;
        self.above.push(key.clone());
        let ranges = line_ranges(&text);
        let hspice = is_hspice(&text, &ranges);
        let directives = joined_lines(&text, &ranges, hspice, ".");
        self.add(
            &text,
            &ranges,
            directives,
            name,
            section,
            section.is_some() && hspice,
        )?;
        self.above.pop();
        if self.inside == 0 {
            self.there.insert(key);
        }
        Ok(true)
    }
}

/// `path` as the file `from` means it: in its folder, unless it is absolute.
fn below(from: &str, path: &str) -> String {
    let absolute = path.starts_with(['/', '\\']) || path.get(1..2) == Some(":");
    match from.rfind(['/', '\\']) {
        Some(end) if !absolute => format!("{}{path}", &from[..=end]),
        _ => path.to_owned(),
    }
}
