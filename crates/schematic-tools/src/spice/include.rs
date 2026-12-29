//! Model files that include others, put together into one text.

use std::borrow::Cow;
use std::collections::HashSet;

use super::{Encoding, Library, is_section, line_ranges, uncomment, words};
use crate::{Error, decode_text};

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
        (head.eq_ignore_ascii_case(".lib") && !is_section(word))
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
        // Only a marked file can need different text for expansion and for editing.
        // Expansion drops the mark and recovers truncated UTF-16.
        let marked = Encoding::marked(bytes);
        let library = if marked {
            Self::from_text(Cow::Owned(decode_text(bytes)), Encoding::Utf8)?
        } else {
            Self::read(bytes)?
        };
        if library.include_paths().next().is_none() {
            return if marked {
                Self::read(bytes).or(Ok(library))
            } else {
                Ok(library)
            };
        }
        let mut whole = Whole {
            open,
            out: String::new(),
            inside: 0,
            files: 0,
            above: Vec::new(),
            there: HashSet::new(),
        };
        whole.add(library.text(), "", None)?;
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
    fn add(&mut self, text: &str, name: &str, section: Option<&str>) -> Result<(), Error> {
        let mut found = section.is_none();
        // Whether the lines here are wanted.
        let mut open = found;
        for range in line_ranges(text) {
            let raw = &text[range];
            let code = raw.trim_start();
            let words = if code.starts_with('.') {
                words(uncomment(code, false))
            } else {
                Vec::new()
            };
            let head = words
                .first()
                .map_or_else(String::new, |w| w.to_ascii_lowercase());
            if let Some(wanted) = section {
                match (head.as_str(), words.as_slice()) {
                    (".lib", [_, this]) if is_section(this) => {
                        open = this.eq_ignore_ascii_case(wanted);
                        found |= open;
                        continue;
                    }
                    (".endl", _) => {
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
                && self.include(&below(name, path), part)?
            {
                continue;
            }
            match head.as_str() {
                ".subckt" => self.inside += 1,
                ".ends" => self.inside = self.inside.saturating_sub(1),
                _ => {}
            }
            self.out.push_str(raw);
            self.out.push('\n');
            if self.out.len() > MAX_BYTES {
                return Err(Error::Invalid(format!(
                    "the file and those it includes have more than {} MiB",
                    MAX_BYTES >> 20
                )));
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

    /// Adds an included file; `false` when it is not there.
    fn include(&mut self, name: &str, section: Option<&str>) -> Result<bool, Error> {
        let key = (name.to_owned(), section.map(str::to_ascii_lowercase));
        if self.above.contains(&key) {
            return Err(Error::Invalid(format!("{name} includes itself")));
        }
        if self.there.contains(&key) {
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
        self.above.push(key.clone());
        self.add(&decode_text(&bytes), name, section)?;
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
