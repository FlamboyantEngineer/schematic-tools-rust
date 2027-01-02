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
    /// Which one of several it is: `V2=0.5` for each value of the second source of a sweep, or `2nd harmonic`. Empty for
    /// the only one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub part: String,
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
    let mut remaining = LIMIT;
    while !rest.trim_ascii_start().is_empty() {
        let mut plot = plot(&mut rest, &mut remaining)?;
        tidy(&mut plot);
        plots.push(plot);
    }
    if plots.is_empty() {
        return Err(bad("the result file is empty"));
    }
    Ok(plots)
}

/// Gives the signals of some analyses the names and kinds that they should have.
fn tidy(plot: &mut Plot) {
    let name = plot.name.to_ascii_lowercase();
    if name.contains("pole-zero") {
        // Writing the results adds one more, which has no meaning.
        plot.signals.retain(|s| s.name != "v(all)");
    }
    if name.contains("sensitivity") || name.contains("pole-zero") {
        for signal in plot.signals.iter_mut().filter(|s| s.kind == "voltage") {
            let inner = signal
                .name
                .strip_prefix("v(")
                .and_then(|n| n.strip_suffix(')'));
            if let Some(inner) = inner {
                signal.name = inner.to_owned();
            }
            // Volts for each unit of the value, or 1/s.
            let kind = if name.contains("sensitivity") {
                "sensitivity"
            } else {
                "root"
            };
            kind.clone_into(&mut signal.kind);
        }
    }
    if name.starts_with("transfer function") {
        // ngspice calls all three of them voltages.
        for signal in &mut plot.signals {
            let is_resistance = signal.name.contains("_impedance");
            let kind = if is_resistance { "impedance" } else { "gain" };
            kind.clone_into(&mut signal.kind);
        }
    }
    if name.starts_with("sp analysis") {
        for signal in &mut plot.signals {
            let kind = match signal.name.get(..4) {
                Some("v(s_") => "s-parameter",
                Some("v(y_") => "admittance",
                Some("v(z_") => "impedance",
                _ => continue,
            };
            // ngspice calls them S_2_1, and writes them as if they were nodes.
            signal.name = signal
                .name
                .trim_start_matches("v(")
                .trim_end_matches(')')
                .to_uppercase();
            kind.clone_into(&mut signal.kind);
        }
    }
    if name.starts_with("distortion") {
        plot.part = plot
            .name
            .split_once('-')
            .map_or("", |(_, part)| part.trim())
            .to_owned();
    }
}

#[cfg(not(target_family = "wasm"))]
impl Plot {
    /// One plot for each pass of a sweep whose axis starts again, as it does for every value of a second source. `names`
    /// gives the name of a pass by its place. The axis rises in all of them, also when the sweep went down.
    pub(crate) fn passes(mut self, names: impl Fn(usize) -> String) -> Vec<Self> {
        let Some(axis) = self.signals.first() else {
            return vec![self];
        };
        let direction = axis
            .real
            .first()
            .zip(axis.real.get(1))
            .map_or(1.0, |(a, b)| b - a);
        let backs = axis.real.array_windows::<2>().enumerate();
        let backs = backs.filter(|(_, [a, b])| (b - a) * direction < 0.0);
        let mut starts = vec![0];
        starts.extend(backs.map(|(i, _)| i + 1));
        if starts.len() == 1 {
            if direction < 0.0 {
                for signal in &mut self.signals {
                    signal.real.reverse();
                    signal.imaginary.reverse();
                }
            }
            self.part.clear();
            return vec![self];
        }
        let ends = starts.iter().skip(1).copied().chain([axis.real.len()]);
        let cut = |all: &[f64], start: usize, end: usize| {
            let mut own = all.get(start..end).unwrap_or_default().to_vec();
            if direction < 0.0 {
                own.reverse();
            }
            own
        };
        let all = starts
            .iter()
            .zip(ends)
            .enumerate()
            .map(|(i, (start, end))| Self {
                name: self.name.clone(),
                part: names(i),
                signals: self
                    .signals
                    .iter()
                    .map(|s| Signal {
                        name: s.name.clone(),
                        kind: s.kind.clone(),
                        real: cut(&s.real, *start, end),
                        imaginary: cut(&s.imaginary, *start, end),
                    })
                    .collect(),
            });
        all.collect()
    }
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

fn plot(rest: &mut &[u8], remaining: &mut usize) -> Result<Plot, Error> {
    let mut plot = Plot::default();
    let (mut variables, mut points, mut complex) = (0_usize, 0_usize, false);
    let count = |text: &str| text.trim().parse().map_err(|_| bad("a count is damaged"));
    let cut = || bad("the result file is cut short");
    let binary = loop {
        let text = line(rest).ok_or_else(cut)?;
        let Some((key, value)) = text.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "plotname" => value.trim().clone_into(&mut plot.name),
            "flags" => complex = value.to_ascii_lowercase().contains("complex"),
            "no. variables" => variables = count(value)?,
            "no. points" => points = count(value)?,
            "variables" => plot.signals = signals(rest, variables)?,
            "binary" => break true,
            "values" => break false,
            _ => {}
        }
    };
    if variables == 0 || variables != plot.signals.len() {
        return Err(bad("the number of signals does not match the list"));
    }
    let size = variables.checked_mul(points);
    let size = size.and_then(|n| n.checked_mul(if complex { 2 } else { 1 }));
    let size = size.filter(|n| *n <= *remaining).ok_or_else(|| {
        bad("there are too many points: simulate a shorter time or take longer steps")
    })?;
    *remaining -= size;
    if binary {
        let (data, after) = rest
            .split_at_checked(size * size_of::<f64>())
            .ok_or_else(cut)?;
        *rest = after;
        // The full binary payload is present. Reserve once per trace, without rounding a
        // large sweep up to the next power of two. Text headers alone cannot prove its size.
        for signal in &mut plot.signals {
            signal.real.reserve_exact(points);
            if complex && signal.kind != "frequency" {
                signal.imaginary.reserve_exact(points);
            }
        }
        // ngspice writes numbers as the computer has them, and it runs on this one.
        let mut numbers = data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_ne_bytes(*b));
        let mut next = || numbers.next().ok_or_else(cut);
        fill(&mut plot, points, || {
            Ok((next()?, complex.then(&mut next).transpose()?))
        })?;
    } else {
        let damaged = || bad("a value is damaged");
        let number = |s: &str| s.parse().map_err(|_| damaged());
        // The first signal has the number of its point in front.
        let mut values =
            std::iter::from_fn(|| line(rest)).filter_map(|s| s.split_whitespace().next_back());
        fill(&mut plot, points, || {
            let value = values.next().ok_or_else(cut)?;
            if complex {
                let (real, imaginary) = value.split_once(',').ok_or_else(damaged)?;
                Ok((number(real)?, Some(number(imaginary)?)))
            } else {
                Ok((number(value)?, None))
            }
        })?;
    }
    Ok(plot)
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

fn fill(
    plot: &mut Plot,
    points: usize,
    mut next: impl FnMut() -> Result<(f64, Option<f64>), Error>,
) -> Result<(), Error> {
    for _ in 0..points {
        for signal in &mut plot.signals {
            let (real, imaginary) = next()?;
            signal.real.push(real);
            // The frequency is real even when ngspice writes it as a complex number.
            if let Some(value) = imaginary
                && signal.kind != "frequency"
            {
                signal.imaginary.push(value);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "Title: t\nDate: today\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\n";

    #[test]
    fn a_transfer_function_has_a_gain_and_two_resistances() {
        let text = "Title: t\nDate: today\nPlotname: Transfer Function\nFlags: real\nNo. Variables: 3\nNo. Points: 1\nVariables:\n\t0\tv(Transfer_function)\tvoltage\n\t1\tv(v1#Input_impedance)\tvoltage\n\t2\tv(output_impedance_at_V(out))\tvoltage\nValues:\n0\t0.5\n\t2000\n\t500\n";
        let plots = read(text.as_bytes()).unwrap();
        let units = plots[0].signals.iter().map(crate::wave::unit_of);
        assert_eq!(units.collect::<Vec<_>>(), ["", "Ω", "Ω"]);
    }

    fn binary(header: &str, numbers: [f64; 4]) -> Vec<u8> {
        let mut bytes = format!("{header}Binary:\n").into_bytes();
        bytes.extend(numbers.into_iter().flat_map(f64::to_ne_bytes));
        bytes
    }

    #[test]
    fn a_binary_file_and_a_text_file_give_the_same() {
        let binary = binary(HEAD, [0.0, 1.5, 1e-3, -2.0]);
        let text = format!("{HEAD}Values:\n0\t0.0\n\t1.5\n\n1\t1e-3\n\t-2.0\n\n");
        let plots = read(&binary).unwrap();
        assert_eq!(plots, read(text.as_bytes()).unwrap());
        assert_eq!(plots[0].name, "Transient Analysis");
        assert_eq!(plots[0].signals[0].real, [0.0, 1e-3]);
        assert_eq!(plots[0].signals[1].real, [1.5, -2.0]);
        assert_eq!(plots[0].signals[1].kind, "voltage");
        // Two plots in one file.
        let both = binary.repeat(2);
        assert_eq!(read(&both).unwrap().len(), 2);
        let (mut rest, mut remaining) = (&both[..], 7);
        plot(&mut rest, &mut remaining).unwrap();
        assert_eq!(remaining, 3);
        assert!(plot(&mut rest, &mut remaining).is_err());
        // Cut short anywhere, it is an error.
        for end in [0, 10, HEAD.len() - 3, HEAD.len() + 12, binary.len() - 1] {
            assert!(read(&binary[..end]).is_err(), "{end}");
        }
    }

    #[test]
    fn complex_values_and_damaged_counts() {
        let text = "Plotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: 1\nVariables:\n\t0\tfrequency\tfrequency grid=3\n\t1\tv(out)\tvoltage\nValues:\n0\t10.0,0.0\n\t1.0,-1.0\n";
        let (head, _) = text.split_once("Values:").unwrap();
        let plots = read(text.as_bytes()).unwrap();
        assert_eq!(plots, read(&binary(head, [10.0, 0.0, 1.0, -1.0])).unwrap());
        let plot = &plots[0];
        assert_eq!(plot.signals[0].real, [10.0]);
        assert_eq!(plot.signals[0].imaginary, [] as [f64; 0]);
        assert_eq!(plot.signals[0].kind, "frequency");
        assert_eq!(plot.signals[1].imaginary, [-1.0]);
        for (from, to) in [
            ("Points: 1", "Points: 99999999999999"),
            ("Variables: 2", "Variables: 9999999999"),
            ("Points: 1", "Points: x"),
            ("\t1\tv(out)\tvoltage", "1"),
            ("\nVariables:", "\n"),
            ("1.0,-1.0", "1.0,-1.0,2.0"),
            ("10.0,0.0", "10.0\n0.0"),
        ] {
            assert!(read(text.replace(from, to).as_bytes()).is_err(), "{to}");
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_descending_sweep_reverses_each_signal() {
        let bytes = binary(HEAD, [3.0, -1.0, 2.0, 4.0]);
        let sweep = read(&bytes).unwrap().remove(0);
        let passes = sweep.passes(|_| String::new());
        assert_eq!(passes.len(), 1);
        assert_eq!(passes[0].signals[0].real, [2.0, 3.0]);
        assert_eq!(passes[0].signals[1].real, [4.0, -1.0]);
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
