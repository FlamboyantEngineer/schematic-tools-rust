//! The analyses of a circuit, as the line of a netlist that asks for them.

use std::fmt;

use crate::Error;
#[cfg(not(target_family = "wasm"))]
use crate::number;

/// An analysis that ngspice can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// `.op`: the operating point.
    OperatingPoint,
    /// `.tran`: over time.
    Transient,
    /// `.ac`: small signals over frequency.
    Ac,
    /// `.dc`: a source, resistor or the temperature swept.
    DcSweep,
    /// `.noise`: noise over frequency.
    Noise,
    /// `.tf`: gain, input and output resistance at the operating point.
    TransferFunction,
    /// `.pz`: poles and zeros.
    PoleZero,
    /// `.sens`: sensitivity to every value.
    Sensitivity,
    /// `.sp`: S-parameters.
    SParameters,
    /// `.disto`: distortion of small signals.
    Distortion,
}

impl Kind {
    /// Every analysis.
    pub const ALL: [Self; 10] = [
        Self::OperatingPoint,
        Self::Transient,
        Self::Ac,
        Self::DcSweep,
        Self::Noise,
        Self::TransferFunction,
        Self::PoleZero,
        Self::Sensitivity,
        Self::SParameters,
        Self::Distortion,
    ];

    /// Its word in a netlist, without the dot.
    pub fn word(self) -> &'static str {
        match self {
            Self::OperatingPoint => "op",
            Self::Transient => "tran",
            Self::Ac => "ac",
            Self::DcSweep => "dc",
            Self::Noise => "noise",
            Self::TransferFunction => "tf",
            Self::PoleZero => "pz",
            Self::Sensitivity => "sens",
            Self::SParameters => "sp",
            Self::Distortion => "disto",
        }
    }

    /// The fewest and the most words behind it, and what they are.
    fn arguments(self) -> (usize, usize, &'static str) {
        match self {
            Self::OperatingPoint => (0, 0, ""),
            Self::Transient => (2, 5, "step stop [start [longest step]] [uic]"),
            Self::Ac | Self::Distortion => (4, 5, "dec|oct|lin points start stop"),
            Self::SParameters => (4, 5, "dec|oct|lin points start stop [donoise]"),
            Self::DcSweep => (4, 8, "source start stop step [source2 start2 stop2 step2]"),
            Self::Noise => (
                6,
                7,
                "v(out[,ref]) source dec|oct|lin points start stop [points per summary]",
            ),
            Self::TransferFunction => (2, 2, "output source"),
            Self::PoleZero => (6, 6, "in in- out out- cur|vol pol|zer|pz"),
            Self::Sensitivity => (1, 6, "output [ac dec|oct|lin points start stop]"),
        }
    }
}

/// One analysis with its settings.
///
/// ```
/// use spice_run::analysis::{Analysis, Kind};
///
/// let over_time: Analysis = ".tran 1u 10m".parse()?;
/// assert_eq!((over_time.kind(), over_time.to_string().as_str()), (Kind::Transient, ".tran 1u 10m"));
/// assert!(".tran 1u".parse::<Analysis>().is_err());
/// # Ok::<(), spice_run::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    kind: Kind,
    arguments: String,
}

impl Analysis {
    /// What is run.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The words behind the name of the analysis.
    pub fn arguments(&self) -> impl Iterator<Item = &str> {
        words(&self.arguments)
    }

    /// Why a range of frequencies makes no sense. ngspice runs another one then, gives nothing or crashes.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn wrong_range(&self) -> Option<String> {
        let mut range = self.arguments().skip_while(|w| !is_scale(w)).skip(2);
        let (first, last) = (range.next()?, range.next()?);
        if number::parse(last)? >= number::parse(first)? {
            return None;
        }
        let why = format!("{self}: the last frequency, {last}, is below the first");
        let is_mega = number::parse(last) != number::schematic(last);
        Some(if is_mega {
            format!("{why}. SPICE reads M as a thousandth: write Meg for a million")
        } else {
            why
        })
    }

    /// The analysis that a line of a netlist asks for. `None` when the line is something else.
    pub(crate) fn of_line(line: &str) -> Option<Result<Self, Error>> {
        let word = line.trim_start().strip_prefix('.')?;
        let word = word.split_whitespace().next()?;
        let known = Kind::ALL
            .iter()
            .any(|k| k.word().eq_ignore_ascii_case(word));
        known.then(|| line.parse())
    }
}

impl fmt::Display for Analysis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, ".{}", self.kind.word())?;
        if !self.arguments.is_empty() {
            write!(f, " {}", self.arguments)?;
        }
        Ok(())
    }
}

impl std::str::FromStr for Analysis {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        if text.contains(['\n', '\r']) {
            return Err(Error::Analysis(format!("{text:?} is more than one line")));
        }
        let (word, arguments) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let word = word.strip_prefix('.').unwrap_or(word);
        let kind = Kind::ALL
            .into_iter()
            .find(|k| k.word().eq_ignore_ascii_case(word));
        let Some(kind) = kind else {
            let all = Kind::ALL.map(|k| format!(".{}", k.word())).join(", ");
            return Err(Error::Analysis(format!(
                "{text} is no analysis. Known: {all}"
            )));
        };
        let arguments = arguments.trim();
        let count = words(arguments).count();
        let (least, most, form) = kind.arguments();
        if count < least || count > most {
            return Err(Error::Analysis(
                format!("{text}: write .{} {form}", kind.word())
                    .trim_end()
                    .to_owned(),
            ));
        }
        Ok(Self {
            kind,
            arguments: arguments.to_owned(),
        })
    }
}

pub(crate) fn is_scale(word: &str) -> bool {
    ["lin", "dec", "oct"]
        .iter()
        .any(|s| word.eq_ignore_ascii_case(s))
}

/// Words at the spaces that are outside of brackets and quotes: `v(a, b)`, `{2 * t}` and `'2 * t'` are one each.
pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    parts(text, char::is_whitespace)
}

pub(crate) fn parts(text: &str, separator: impl Fn(char) -> bool) -> impl Iterator<Item = &str> {
    let mut depth = 0_usize;
    // A single quote begins nothing.
    let has_pairs = text.matches('\'').count().is_multiple_of(2);
    let mut is_quoted = false;
    text.split(move |c: char| {
        if has_pairs && c == '\'' {
            is_quoted = !is_quoted;
        }
        if is_quoted {
            return false;
        }
        match c {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && separator(c)
    })
    .filter(|w| !w.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_of_frequencies_rises() {
        for (line, has_hint) in [
            (".ac dec 20 10 10M", true),
            (".noise v(out) V1 dec 10 1k 10", false),
            (".sens v(out) ac lin 5 10 1m", false),
        ] {
            let why = line.parse::<Analysis>().unwrap().wrong_range().unwrap();
            assert_eq!(why.contains("write Meg"), has_hint, "{why}");
        }
        for line in [
            ".ac dec 20 10 10Meg",
            ".sp lin 1 1k 1k",
            ".ac dec 20 {a} 1",
            ".op",
            ".tran 1 1m",
        ] {
            assert_eq!(
                line.parse::<Analysis>().unwrap().wrong_range(),
                None,
                "{line}"
            );
        }
    }

    #[test]
    fn quotes_keep_words_together() {
        let all = |text| words(text).collect::<Vec<_>>();
        assert_eq!(all("R='a < (b' c"), ["R='a < (b'", "c"]);
        assert_eq!(all("it's a"), ["it's", "a"]);
    }

    #[test]
    fn every_analysis_checks_its_settings() {
        for good in [
            ".op",
            "tran 1u 10m 0 1u uic",
            ".TRAN {step} {2 * stop}",
            ".ac dec 10 1 1Meg",
            ".dc V1 0 5 0.1 V2 0 1 0.5",
            ".noise v(out, ref) V1 dec 10 1 1Meg",
            ".tf v(out) V1",
            ".pz in 0 out 0 vol pz",
            ".sens v(out)",
        ] {
            let read: Analysis = good.parse().unwrap();
            assert_eq!(read.to_string().parse::<Analysis>().unwrap(), read);
        }
        for wrong in [
            "",
            ".",
            ".op 1",
            ".tran 1u",
            ".ac dec 10 1",
            ".shell ls",
            ".op\n.control",
            ".dc V1",
        ] {
            let why = wrong.parse::<Analysis>().unwrap_err().to_string();
            assert!(!why.is_empty(), "{wrong}");
        }
        assert!(Analysis::of_line(".model x D").is_none());
        assert!(Analysis::of_line("R1 a b 1k").is_none());
        assert!(Analysis::of_line(".tran 1").unwrap().is_err());
    }
}
