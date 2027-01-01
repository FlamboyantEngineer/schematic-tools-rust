//! The result files of ngspice, "raw" files.

use serde::{Deserialize, Serialize};

use crate::Error;

/// The most numbers that are read from one file: 64 million, which are 512 MB.
const LIMIT: usize = 64_000_000;

/// The result of one analysis.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Plot {
    /// What it is, such as `Transient Analysis`.
    pub name: String,
    /// The signals. The first one is what the others are drawn over, such as `time`, unless there is one point only.
    pub signals: Vec<Signal>,
}

/// One signal of a [`Plot`], a number for each point.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Signal {
    /// As ngspice writes it: `v(/out)`, `i(r1)`, `r1:power`, `time`.
    pub name: String,
    /// Its kind: `voltage`, `current`, `power`, `time`, `frequency` and the like.
    pub kind: String,
    /// The values, or their real parts.
    pub real: Vec<f64>,
    /// The imaginary parts. Empty for a signal that has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imaginary: Vec<f64>,
}

/// Reads the plots of a raw file, binary or as text.
///
/// # Errors
/// [`Error::Results`] for a file that is cut short or is none, and for one that is too large.
pub fn read(bytes: &[u8]) -> Result<Vec<Plot>, Error> {
    let mut rest = bytes;
    let mut plots = Vec::new();
    while !rest.trim_ascii_start().is_empty() {
        plots.push(plot(&mut rest)?);
    }
    if plots.is_empty() {
        return Err(bad("the result file is empty"));
    }
    Ok(plots)
}

fn bad(why: impl Into<String>) -> Error {
    Error::Results(why.into())
}

/// The next line, without its end.
fn line<'a>(rest: &mut &'a [u8]) -> Option<&'a str> {
    if rest.is_empty() {
        return None;
    }
    let end = rest.iter().position(|&b| b == b'\n');
    let (now, after) = rest.split_at(end.map_or(rest.len(), |at| at + 1));
    *rest = after;
    std::str::from_utf8(now).ok().map(str::trim_end)
}

fn plot(rest: &mut &[u8]) -> Result<Plot, Error> {
    let mut plot = Plot::default();
    let (mut variables, mut points, mut complex) = (0_usize, 0_usize, false);
    let count = |text: &str| text.trim().parse().map_err(|_| bad("a count is damaged"));
    loop {
        let text = line(rest).ok_or_else(|| bad("the result file is cut short"))?;
        let Some((key, value)) = text.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "plotname" => value.trim().clone_into(&mut plot.name),
            "flags" => complex = value.to_ascii_lowercase().contains("complex"),
            "no. variables" => variables = count(value)?,
            "no. points" => points = count(value)?,
            "variables" => plot.signals = signals(rest, variables)?,
            "binary" => {
                let size = size(variables, points, complex)?;
                let length = size * size_of::<f64>();
                let data = rest
                    .split_at_checked(length)
                    .ok_or_else(|| bad("the result file is cut short"))?;
                *rest = data.1;
                // ngspice writes numbers as the computer has them, and it runs on this one.
                let numbers = data.0.as_chunks::<8>().0.iter();
                fill(&mut plot, complex, numbers.map(|b| f64::from_ne_bytes(*b)));
                return Ok(plot);
            }
            "values" => {
                let size = size(variables, points, complex)?;
                let mut numbers = Vec::new();
                while numbers.len() < size {
                    let text = line(rest).ok_or_else(|| bad("the result file is cut short"))?;
                    // The first signal has the number of its point in front.
                    let Some(value) = text.split_whitespace().last() else {
                        continue;
                    };
                    for part in value.split(',') {
                        numbers.push(part.parse().map_err(|_| bad("a value is damaged"))?);
                    }
                }
                fill(&mut plot, complex, numbers.into_iter());
                return Ok(plot);
            }
            _ => {}
        }
    }
}

fn size(variables: usize, points: usize, complex: bool) -> Result<usize, Error> {
    let size = variables.checked_mul(points);
    let size = size.and_then(|n| n.checked_mul(if complex { 2 } else { 1 }));
    size.filter(|n| *n <= LIMIT).ok_or_else(|| {
        bad("there are too many points: simulate a shorter time or take longer steps")
    })
}

fn signals(rest: &mut &[u8], count: usize) -> Result<Vec<Signal>, Error> {
    let mut out = Vec::new();
    for _ in 0..count {
        let text = line(rest).ok_or_else(|| bad("the list of signals is cut short"))?;
        let mut words = text.split('\t').filter(|w| !w.is_empty()).skip(1);
        let (Some(name), Some(kind)) = (words.next(), words.next()) else {
            return Err(bad("the list of signals is damaged"));
        };
        let kind = kind.split_whitespace().next().unwrap_or_default();
        out.push(Signal {
            name: bare(name, kind),
            kind: kind.to_owned(),
            ..Signal::default()
        });
    }
    Ok(out)
}

/// The sweep of a DC analysis is written `v(v-sweep)`, and other names are put into `v()` in the same way.
fn bare(name: &str, kind: &str) -> String {
    let inner = name.strip_prefix("v(").and_then(|n| n.strip_suffix(')'));
    match inner {
        Some(inner)
            if kind == "voltage"
                && (inner.ends_with("-sweep")
                    || inner.contains('#')
                    || inner.contains('(')
                    || matches!(inner, "transfer_function" | "onoise_total" | "inoise_total")) =>
        {
            inner.to_owned()
        }
        _ => name.to_owned(),
    }
}

fn fill(plot: &mut Plot, complex: bool, mut numbers: impl Iterator<Item = f64>) {
    while let Some(first) = numbers.next() {
        let mut next = Some(first);
        for signal in &mut plot.signals {
            signal
                .real
                .push(next.or_else(|| numbers.next()).unwrap_or(f64::NAN));
            next = None;
            if complex {
                signal.imaginary.push(numbers.next().unwrap_or(f64::NAN));
            }
        }
    }
    // The frequency of an AC analysis is real, though it is written with the others.
    for signal in &mut plot.signals {
        if signal.kind == "frequency" {
            signal.imaginary.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "Title: t\nDate: today\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\n";

    #[test]
    fn a_binary_file_and_a_text_file_give_the_same() {
        let mut binary = format!("{HEAD}Binary:\n").into_bytes();
        for number in [0.0_f64, 1.5, 1e-3, -2.0] {
            binary.extend(number.to_ne_bytes());
        }
        let text = format!("{HEAD}Values:\n0\t0.0\n\t1.5\n\n1\t1e-3\n\t-2.0\n\n");
        let plots = read(&binary).unwrap();
        assert_eq!(plots, read(text.as_bytes()).unwrap());
        assert_eq!(plots[0].name, "Transient Analysis");
        assert_eq!(plots[0].signals[0].real, [0.0, 1e-3]);
        assert_eq!(plots[0].signals[1].real, [1.5, -2.0]);
        assert_eq!(plots[0].signals[1].kind, "voltage");
        // Two plots in one file.
        let both = [binary.clone(), binary.clone()].concat();
        assert_eq!(read(&both).unwrap().len(), 2);
        // Cut short anywhere, it is an error.
        for end in [0, 10, HEAD.len() - 3, HEAD.len() + 12, binary.len() - 1] {
            assert!(read(&binary[..end]).is_err(), "{end}");
        }
    }

    #[test]
    fn complex_values_and_damaged_counts() {
        let text = "Plotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: 1\nVariables:\n\t0\tfrequency\tfrequency grid=3\n\t1\tv(out)\tvoltage\nValues:\n0\t10.0,0.0\n\t1.0,-1.0\n";
        let plot = &read(text.as_bytes()).unwrap()[0];
        assert_eq!(plot.signals[0].real, [10.0]);
        assert_eq!(plot.signals[0].imaginary, [] as [f64; 0]);
        assert_eq!(plot.signals[0].kind, "frequency");
        assert_eq!(plot.signals[1].imaginary, [-1.0]);
        for (from, to) in [
            ("Points: 1", "Points: 99999999999999"),
            ("Variables: 2", "Variables: 9999999999"),
            ("Points: 1", "Points: x"),
            ("\t1\tv(out)\tvoltage", "1"),
        ] {
            assert!(read(text.replace(from, to).as_bytes()).is_err(), "{to}");
        }
    }

    #[test]
    fn results_that_are_no_voltages_lose_the_v() {
        assert_eq!(bare("v(v-sweep)", "voltage"), "v-sweep");
        assert_eq!(
            bare("v(output_impedance_at_v(out))", "voltage"),
            "output_impedance_at_v(out)"
        );
        assert_eq!(bare("v(/out)", "voltage"), "v(/out)");
    }
}
