//! A simulation model file of any kind, told by what is in it.

use crate::ibis::Ibis;
use crate::spice::{Encoding, Library};
use crate::{Error, decode_text};

/// What a file named like a model file ([`is_model_file`](crate::simulation::is_model_file)) holds.
#[derive(Debug, Clone)]
pub enum ModelFile {
    /// SPICE models.
    Spice(Library),
    /// The buffers behind the pins of a component. They are not attached to a symbol.
    Ibis(Ibis),
}

impl ModelFile {
    /// Reads a file in any [encoding](crate::spice::Encoding), as IBIS when it says so at its start and
    /// as SPICE otherwise.
    ///
    /// # Errors
    /// When the file is binary.
    pub fn read(bytes: &[u8]) -> Result<Self, Error> {
        // Only a marked file can need different text for detection and a lossless edit.
        let (text, encoding) = if Encoding::marked(bytes) {
            (decode_text(bytes), None)
        } else {
            let (text, encoding) = Encoding::read(bytes);
            (text, Some(encoding))
        };
        // `[Comment Char]` can come before the version.
        let mut keywords = text.split(['\n', '\r']).map(str::trim);
        let is_ibis = keywords
            .by_ref()
            .filter(|l| l.starts_with('['))
            .take(2)
            .any(|l| {
                let keyword = l[1..].split(']').next().unwrap_or_default();
                keyword.replace('_', " ").eq_ignore_ascii_case("ibis ver")
            });
        if is_ibis {
            return Ibis::parse(&text).map(Self::Ibis);
        }
        match encoding {
            Some(encoding) => Library::from_text(text.into(), encoding),
            // A cut file has no encoding to keep.
            None => Library::read(bytes).or_else(|_| Library::parse(&text)),
        }
        .map(Self::Spice)
    }
}
