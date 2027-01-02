//! Many runs of one circuit: values stepped through, and values within their tolerances.
//!
//! A [`Sweep`] lists values, and a [`Tolerance`] says how far a value may be off. [`Spread`] puts a tolerance on a value
//! of a [`Deck`], and plans such as [`monte_carlo`] and [`corners`] place every value between its ends. A job takes the
//! result as its variants.
//!
//! ```
//! use spice_run::deck::Deck;
//! use spice_run::study::{Distribution, Spread, changes, monte_carlo};
//!
//! let deck = Deck::read("V1 in 0 10\nR1 in out 1k\nR2 out 0 1k\n", "", &mut |_| None)?;
//! let spreads = [Spread::of(&deck, "R1", None, "1%".parse()?)?, Spread::of(&deck, "R2", None, "5%".parse()?)?];
//! let plan = monte_carlo(spreads.len(), 100, Distribution::Normal, 1);
//! let variants: Vec<_> = plan.iter().map(|places| changes(&spreads, places)).collect();
//! // The first one is the circuit as drawn.
//! assert_eq!((variants.len(), variants[0].len()), (101, 0));
//! # Ok::<(), spice_run::Error>(())
//! ```

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::analysis::{is_scale, parts};
use crate::deck::{Change, Deck};
use crate::number::{self, written};

/// The name of the temperature of the circuit in a [`Change`], in °C.
pub const TEMPERATURE: &str = "TEMP";
/// The most values of one sweep.
pub const MOST_VALUES: usize = 1000;
/// The most values for which [`corners`] takes every combination.
pub const MOST_CORNERS: usize = 10;

fn wrong(why: impl Into<String>) -> Error {
    Error::Change(why.into())
}

/// A value that takes one text after the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sweep {
    /// The name, as in [`Change::name`].
    pub name: String,
    /// The parameter, as in [`Change::parameter`].
    pub parameter: Option<String>,
    /// The values in their order.
    pub values: Vec<String>,
}

impl Sweep {
    /// A sweep of `what`, such as `R1`, `M1.W`, `TEMP` or the name of a `.param`, over `values` as [`values`] reads them.
    ///
    /// # Errors
    /// [`Error::Change`] as [`values`].
    pub fn new(what: &str, list: &str) -> Result<Self, Error> {
        let (name, parameter) = target(what)?;
        Ok(Self {
            name,
            parameter,
            values: values(list)?,
        })
    }

    /// Reads a `.step` line of LTspice or PSpice.
    pub(crate) fn of_step(line: &str) -> Result<Self, Error> {
        let mut words: Vec<&str> = line.split_whitespace().skip(1).collect();
        let mut scale = "lin";
        if let Some(first) = words.first().filter(|w| is_scale(w)) {
            scale = first;
            words.remove(0);
        }
        if words
            .first()
            .is_some_and(|w| w.eq_ignore_ascii_case("param"))
        {
            words.remove(0);
        }
        let form = || {
            wrong("It should be .step param NAME list 1 2 3, or .step param NAME start stop step")
        };
        let (name, rest) = words.split_first().ok_or_else(form)?;
        if name.contains('(') || rest.first().is_some_and(|w| w.contains('(')) {
            return Err(wrong("A parameter of a .model cannot be stepped here"));
        }
        let values = match rest {
            [list, values @ ..] if list.eq_ignore_ascii_case("list") && !values.is_empty() => {
                // SPICE reads 1M as a thousandth, and a change does not.
                let plain = |v: &&str| number::parse(v).map_or_else(|| (*v).to_owned(), written);
                values.iter().map(plain).collect()
            }
            [start, stop, step] => {
                let number = |t: &&str| number::parse(t).ok_or_else(form);
                let (start, stop, step) = (number(start)?, number(stop)?, number(step)?);
                spaced(scale, start, stop, step)?
            }
            _ => return Err(form()),
        };
        Ok(Self {
            name: (*name).to_owned(),
            parameter: None,
            values,
        })
    }

    /// Reads a `.temp` line with several temperatures.
    pub(crate) fn of_temp(line: &str) -> Option<Self> {
        let values: Vec<_> = line.split_whitespace().skip(1).map(str::to_owned).collect();
        (!values.is_empty()).then(|| Self {
            name: TEMPERATURE.to_owned(),
            parameter: None,
            values,
        })
    }

    /// What is swept, as [`Self::new`] takes it.
    pub fn what(&self) -> String {
        named(&self.name, self.parameter.as_deref())
    }
}

fn named(name: &str, parameter: Option<&str>) -> String {
    parameter.map_or_else(|| name.to_owned(), |p| format!("{name}.{p}"))
}

/// The element and its parameter in `M1.W`. `V(/out)` is the voltage that a net starts with.
///
/// # Errors
/// [`Error::Change`] for a text that names nothing.
pub fn target(what: &str) -> Result<(String, Option<String>), Error> {
    let what = what.trim();
    // The start value of a net, whose name can have a dot.
    if let Some(net) = crate::deck::net_of(what) {
        return Ok((format!("V({net})"), None));
    }
    let (name, parameter) = what
        .split_once('.')
        .map_or((what, None), |(n, p)| (n, Some(p.to_owned())));
    if name.is_empty()
        || parameter.as_ref().is_some_and(String::is_empty)
        || what.contains(char::is_whitespace)
    {
        return Err(wrong(format!(
            "{what:?} names no value: write R1, M1.W, TEMP or the name of a .param"
        )));
    }
    Ok((name.to_owned(), parameter))
}

/// The values of a list `1k, 2.2k, 4.7k`, of a range `1k to 10k in 4` with that many values in equal steps, or of
/// `1k to 100k in 9 log` with equal factors. SPICE's `dec 5 1k 100k`, `oct 3 1k 8k` and `lin 10 1 5` say how many points
/// a decade, an octave or all of it has.
///
/// # Errors
/// [`Error::Change`] for a text that is none of these, and for more than [`MOST_VALUES`].
pub fn values(text: &str) -> Result<Vec<String>, Error> {
    let fail = || {
        wrong(format!(
            "{text:?} is no list of values: write 1k, 2k, 5k or 1k to 10k in 10"
        ))
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let number = |t: &str| number::schematic(t).ok_or_else(fail);
    match words.as_slice() {
        [start, to, stop, within, count, rest @ ..]
            if to.eq_ignore_ascii_case("to") && within.eq_ignore_ascii_case("in") =>
        {
            let is_log = match rest {
                [] => false,
                [log] if log.eq_ignore_ascii_case("log") => true,
                _ => return Err(fail()),
            };
            let (start, stop) = (number(start)?, number(stop)?);
            let count: usize = count.parse().map_err(|_| fail())?;
            return evenly(start, stop, count, is_log);
        }
        [scale, count, start, stop] if is_scale(scale) => {
            let (start, stop) = (number(start)?, number(stop)?);
            if scale.eq_ignore_ascii_case("lin") {
                return evenly(start, stop, count.parse().map_err(|_| fail())?, false);
            }
            return spaced(scale, start, stop, number(count)?);
        }
        _ => {}
    }
    // A list. Spaces part values only when there are no commas, for `SIN(0 1 1k), DC 5`.
    let mut list: Vec<String> = parts(text, |c| matches!(c, ',' | ';'))
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    if list.len() == 1 && words.len() > 1 && words.iter().all(|w| number::schematic(w).is_some()) {
        list = words.iter().map(|w| (*w).to_owned()).collect();
    }
    if list.is_empty() || list.iter().any(|v| v.contains(" to ")) {
        return Err(fail());
    }
    few(list)
}

fn few(list: Vec<String>) -> Result<Vec<String>, Error> {
    if list.len() > MOST_VALUES {
        return Err(wrong(format!(
            "these are {} values, and {MOST_VALUES} are the most",
            list.len()
        )));
    }
    Ok(list)
}

fn evenly(start: f64, stop: f64, count: usize, is_log: bool) -> Result<Vec<String>, Error> {
    if count < 2 {
        return Err(wrong("a range needs at least two values"));
    }
    if count > MOST_VALUES {
        return Err(wrong(format!("{MOST_VALUES} values are the most")));
    }
    if is_log && (start <= 0.0 || stop <= 0.0) {
        return Err(wrong(
            "a range with equal factors has to start and end above zero",
        ));
    }
    let last = (count - 1) as f64;
    let all = (0..count).map(|i| {
        let share = i as f64 / last;
        written(if is_log {
            start * (stop / start).powf(share)
        } else {
            start + (stop - start) * share
        })
    });
    Ok(all.collect())
}

/// From `start` to `stop` by `step`, or with `step` points for a decade or an octave.
fn spaced(scale: &str, start: f64, stop: f64, step: f64) -> Result<Vec<String>, Error> {
    let per = if scale.eq_ignore_ascii_case("dec") {
        Some(10.0_f64)
    } else if scale.eq_ignore_ascii_case("oct") {
        Some(2.0)
    } else {
        None
    };
    let (steps, is_bad) = match per {
        Some(per) => (
            ((stop / start).ln() / per.ln() * step).abs(),
            start <= 0.0 || stop <= 0.0 || step <= 0.0,
        ),
        None => (((stop - start) / step).abs(), step == 0.0),
    };
    if is_bad || !steps.is_finite() {
        return Err(wrong("the range has no steps"));
    }
    if steps >= MOST_VALUES as f64 {
        return Err(wrong(format!("{MOST_VALUES} values are the most")));
    }
    let sign = (stop - start).signum();
    let count = (steps + 1e-9).floor() as usize;
    let mut out: Vec<f64> = (0..=count)
        .map(|i| match per {
            Some(per) => start * per.powf(sign * i as f64 / step),
            None => start + sign * step.abs() * i as f64,
        })
        .collect();
    // The end belongs to it, as in LTspice.
    let last = out.last().copied().unwrap_or(start);
    // A descending log sweep can start many decades above its last value.
    let scale = if per.is_some() { last } else { start };
    if (last - stop).abs() > 1e-9 * stop.abs().max(scale.abs()) {
        out.push(stop);
    }
    few(out.into_iter().map(written).collect())
}

/// Every combination of the values of some sweeps, with a name such as `R1=1k, TEMP=85`. The last sweep changes fastest.
///
/// # Errors
/// [`Error::Change`] when there are more than `most`.
pub fn combined(sweeps: &[Sweep], most: usize) -> Result<Vec<(String, Vec<Change>)>, Error> {
    if sweeps.iter().any(|s| s.values.is_empty()) {
        return Ok(Vec::new());
    }
    let count = sweeps
        .iter()
        .try_fold(1_usize, |n, s| n.checked_mul(s.values.len()))
        .filter(|n| *n <= most);
    if count.is_none() {
        return Err(wrong(format!(
            "the sweeps have more than {most} combinations"
        )));
    }
    let mut out = vec![(String::new(), Vec::new())];
    for sweep in sweeps {
        let what = sweep.what();
        let before = out;
        out = Vec::with_capacity(before.len() * sweep.values.len());
        for (name, changes) in before {
            for value in &sweep.values {
                let name = if name.is_empty() {
                    format!("{what}={value}")
                } else {
                    format!("{name}, {what}={value}")
                };
                let mut changes = changes.clone();
                changes.push(Change {
                    name: sweep.name.clone(),
                    parameter: sweep.parameter.clone(),
                    value: value.clone(),
                });
                out.push((name, changes));
            }
        }
    }
    Ok(out)
}

/// How far a value may be off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tolerance {
    /// Shares of the value below and above it: `±5%` is 0.05 twice.
    Share {
        /// Below.
        down: f64,
        /// Above.
        up: f64,
    },
    /// Distances in the unit of the value, `±0.5p`.
    Distance {
        /// Below.
        down: f64,
        /// Above.
        up: f64,
    },
    /// The lowest and the highest value themselves, `-40 to 85`.
    Range {
        /// The lowest.
        low: f64,
        /// The highest.
        high: f64,
    },
}

impl Tolerance {
    /// The lowest and the highest value around `nominal`.
    pub fn around(self, nominal: f64) -> (f64, f64) {
        let (low, high) = match self {
            Self::Share { down, up } => (nominal * (1.0 - down), nominal * (1.0 + up)),
            Self::Distance { down, up } => (nominal - down, nominal + up),
            Self::Range { low, high } => (low, high),
        };
        // A negative value grows downwards.
        (low.min(high), low.max(high))
    }
}

impl FromStr for Tolerance {
    type Err = Error;

    /// Reads `5%`, `±5 %`, `+80%/-20%`, `±0.5pF` and `-40 to 85`. A number alone is none: `5` could be a share or a distance.
    fn from_str(text: &str) -> Result<Self, Error> {
        let fail = || {
            wrong(format!(
                "{text:?} is no tolerance: write 5%, +80%/-20%, ±0.5p or -40 to 85"
            ))
        };
        let clean = text
            .trim()
            .replace("+/-", "±")
            .replace("+-", "±")
            .replace('\u{2212}', "-");
        if let Some((low, high)) = clean.split_once(" to ").or_else(|| clean.split_once("..")) {
            let (low, high) = (number::schematic(low), number::schematic(high));
            let (low, high) = low.zip(high).ok_or_else(fail)?;
            return if low <= high {
                Ok(Self::Range { low, high })
            } else {
                Err(fail())
            };
        }
        let is_share = clean.contains('%');
        let size = |part: &str| {
            let part = part.trim();
            let part = if is_share {
                part.trim_end_matches('%').trim_end()
            } else {
                part
            };
            let value = if is_share {
                part.parse().ok()
            } else {
                number::schematic(part)
            };
            value.filter(|v: &f64| v.is_finite()).ok_or_else(fail)
        };
        let (down, up) =
            if let Some((a, b)) = clean.split_once('/').or_else(|| clean.split_once(',')) {
                let (a, b) = (size(a)?, size(b)?);
                if a * b > 0.0 {
                    return Err(fail());
                }
                (-a.min(b), a.max(b))
            } else {
                // `5` can be a share or a distance, and nobody means five farad.
                let is_bare = clean.parse::<f64>().is_ok();
                let both = size(clean.trim_start_matches('±'))?;
                if both < 0.0 || is_bare {
                    return Err(fail());
                }
                (both, both)
            };
        Ok(if is_share {
            Self::Share {
                down: down / 100.0,
                up: up / 100.0,
            }
        } else {
            Self::Distance { down, up }
        })
    }
}

impl std::fmt::Display for Tolerance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let both = |f: &mut std::fmt::Formatter<'_>, down: f64, up: f64, unit: &str| {
            if down.total_cmp(&up).is_eq() {
                write!(f, "±{}{unit}", written(up))
            } else {
                write!(f, "+{}{unit}/-{}{unit}", written(up), written(down))
            }
        };
        match *self {
            Self::Share { down, up } => both(f, down * 100.0, up * 100.0, "%"),
            Self::Distance { down, up } => both(f, down, up, ""),
            Self::Range { low, high } => write!(f, "{} to {}", written(low), written(high)),
        }
    }
}

/// A value of a netlist with its ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    name: String,
    parameter: Option<String>,
    /// The value as the netlist has it.
    pub nominal: String,
    /// The value as a number. `None` for an expression.
    number: Option<f64>,
    /// The ends, as factors for an expression.
    ends: (f64, f64),
    /// The tolerance that made them.
    pub tolerance: Tolerance,
}

impl Spread {
    /// The tolerance on a value of the netlist, by the names of a [`Change`].
    ///
    /// # Errors
    /// [`Error::Change`] when the netlist has no such value, the tolerance needs a number and it is an expression, or a
    /// resistor, capacitor or inductor would be zero or less.
    pub fn of(
        deck: &Deck,
        name: &str,
        parameter: Option<&str>,
        tolerance: Tolerance,
    ) -> Result<Self, Error> {
        let what = named(name, parameter);
        let nominal = deck.value(name, parameter).ok_or_else(|| {
            wrong(format!("the netlist has no value {what} that could be off: name a parameter of it, or a .param"))
        })?;
        let number = number::parse(nominal);
        let ends = match (number, tolerance) {
            (Some(number), _) => tolerance.around(number),
            (None, Tolerance::Share { .. }) => tolerance.around(1.0),
            (None, _) => {
                return Err(wrong(format!(
                    "{what} is {nominal}: only a tolerance in percent fits an expression"
                )));
            }
        };
        // The value itself, and not one of its parameters.
        let element = deck.element(name).unwrap_or_default();
        let is_value =
            parameter.is_none_or(|p| element.get(..1).is_some_and(|l| l.eq_ignore_ascii_case(p)));
        let is_size = is_value && element.starts_with(['R', 'r', 'C', 'c', 'L', 'l']);
        let middle = number.unwrap_or(1.0);
        if is_size && (middle > 0.0 && ends.0 <= 0.0 || middle == 0.0 && ends.0 < 0.0) {
            return Err(wrong(format!(
                "{what} is {nominal}, and {tolerance} would make it zero or less"
            )));
        }
        if number == Some(0.0) && matches!(tolerance, Tolerance::Share { .. }) {
            return Err(wrong(format!(
                "{what} is 0, of which a share is 0: name the parameter that is off"
            )));
        }
        Ok(Self {
            name: name.to_owned(),
            parameter: parameter.map(str::to_owned),
            nominal: nominal.to_owned(),
            number,
            ends,
            tolerance,
        })
    }

    /// What it is the value of: `R1` or `M1.W`.
    pub fn what(&self) -> String {
        named(&self.name, self.parameter.as_deref())
    }

    /// The value at a place between -1, the lowest, over 0, as drawn, to 1, the highest.
    pub fn at(&self, place: f64) -> String {
        let middle = self.number.unwrap_or(1.0);
        let end = if place < 0.0 {
            self.ends.0
        } else {
            self.ends.1
        };
        let value = middle + (end - middle) * place.abs();
        if self.number.is_some() {
            return written(value);
        }
        let inner = self.nominal.trim_matches(['{', '}', '\'']);
        format!("{{({inner})*{}}}", written(value))
    }

    /// Whether the value has room above it. At 1 it is unchanged otherwise.
    pub fn has_room_above(&self) -> bool {
        self.ends.1 > self.number.unwrap_or(1.0)
    }
}

/// The changes that put each value at its place. Those at 0 stay as they are.
pub fn changes(spreads: &[Spread], places: &[f64]) -> Vec<Change> {
    let both = spreads.iter().zip(places).filter(|(_, p)| **p != 0.0);
    both.map(|(spread, place)| Change {
        name: spread.name.clone(),
        parameter: spread.parameter.clone(),
        value: spread.at(*place),
    })
    .collect()
}

/// How values lie within their tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Distribution {
    /// A bell with three standard deviations at the ends, cut there.
    #[default]
    Normal,
    /// Every place is as likely as any other.
    Uniform,
}

/// The circuit as drawn, and `runs` circuits with every value somewhere within its tolerance. The same seed gives the same.
pub fn monte_carlo(
    values: usize,
    runs: usize,
    distribution: Distribution,
    seed: u64,
) -> Vec<Vec<f64>> {
    let mut random = Random(seed);
    let mut one = || match distribution {
        Distribution::Uniform => random.next() * 2.0 - 1.0,
        Distribution::Normal => loop {
            // Box and Muller. What is outside is drawn again.
            let size = (-2.0 * (1.0 - random.next()).ln()).sqrt() / 3.0;
            let place = size * (std::f64::consts::TAU * random.next()).cos();
            if place.abs() <= 1.0 {
                break place;
            }
        },
    };
    let mut out = vec![vec![0.0; values]];
    out.extend((0..runs).map(|_| (0..values).map(|_| one()).collect()));
    out
}

/// The circuit as drawn, and every combination of lowest and highest values: `2^values` of them.
///
/// # Errors
/// [`Error::Change`] for more than [`MOST_CORNERS`] values. [`one_by_one`] finds the worst of them with fewer runs.
pub fn corners(values: usize) -> Result<Vec<Vec<f64>>, Error> {
    if values > MOST_CORNERS {
        return Err(wrong(format!(
            "{values} values have too many corners: {MOST_CORNERS} are the most"
        )));
    }
    let mut out = vec![vec![0.0; values]];
    out.extend((0..1_usize << values).map(|bits| {
        (0..values)
            .map(|i| if bits >> i & 1 == 1 { 1.0 } else { -1.0 })
            .collect()
    }));
    Ok(out)
}

/// The circuit as drawn, and one circuit for each value with only this one at an end, to see which way it pushes a result.
pub fn one_by_one(spreads: &[Spread]) -> Vec<Vec<f64>> {
    let mut out = vec![vec![0.0; spreads.len()]];
    out.extend(spreads.iter().enumerate().map(|(i, spread)| {
        let end = if spread.has_room_above() { 1.0 } else { -1.0 };
        (0..spreads.len())
            .map(|k| if k == i { end } else { 0.0 })
            .collect()
    }));
    out
}

/// The corner that makes a result largest, from its values in the circuits of [`one_by_one`]. The other corner, with every
/// sign turned, makes it smallest. That holds while the result only rises or only falls with each value.
///
/// Values that push the result by nothing stay at 0. `None` when none does.
pub fn worst(plan: &[Vec<f64>], results: &[f64]) -> Option<Vec<f64>> {
    let nominal = *results.first()?;
    let noise = nominal.abs() * 1e-9;
    let places = plan
        .iter()
        .zip(results)
        .skip(1)
        .enumerate()
        .map(|(i, (places, result))| {
            let pushed = result - nominal;
            if pushed.abs() <= noise || !pushed.is_finite() {
                0.0
            } else {
                places.get(i).copied().unwrap_or(0.0) * pushed.signum()
            }
        });
    let places: Vec<f64> = places.collect();
    places.iter().any(|p| *p != 0.0).then_some(places)
}

/// `SplitMix64`, which needs no library and gives the same numbers everywhere.
struct Random(u64);

impl Random {
    /// From 0 to below 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// What a result is over many runs.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Statistics {
    /// How many runs have the result.
    pub count: usize,
    /// The lowest.
    pub min: f64,
    /// The place of its run in the list.
    pub min_run: usize,
    /// The highest.
    pub max: f64,
    /// The place of its run in the list.
    pub max_run: usize,
    /// The mean.
    pub mean: f64,
    /// The standard deviation of a sample. 0 for one run.
    pub deviation: f64,
}

impl Statistics {
    /// Of the runs that have the result. `None` when none has.
    pub fn of(results: &[Option<f64>]) -> Option<Self> {
        let known = || {
            let all = results.iter().enumerate();
            all.filter_map(|(i, v)| Some((i, v.filter(|v| v.is_finite())?)))
        };
        let (first, value) = known().next()?;
        let mut out = Self {
            min: value,
            min_run: first,
            max: value,
            max_run: first,
            ..Self::default()
        };
        let mut squares = 0.0;
        for (i, value) in known() {
            if value < out.min {
                (out.min, out.min_run) = (value, i);
            }
            if value > out.max {
                (out.max, out.max_run) = (value, i);
            }
            // Welford's way, which keeps small deviations of large values.
            out.count += 1;
            let before = value - out.mean;
            out.mean += before / out.count as f64;
            squares += before * (value - out.mean);
        }
        if out.count > 1 {
            out.deviation = (squares / (out.count - 1) as f64).sqrt();
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(text: &str) -> Deck {
        Deck::read(text, "", &mut |_| None).unwrap()
    }

    #[test]
    fn what_a_change_names() {
        let of = |text: &str| target(text).unwrap();
        assert_eq!(of("M1.W"), ("M1".to_owned(), Some("W".to_owned())));
        assert_eq!(of("v(/3.3V)"), ("V(/3.3V)".to_owned(), None));
        assert!(target("R1.").is_err() && target("R 1").is_err());
    }

    #[test]
    fn lists_and_ranges_of_values() {
        for (text, wanted) in [
            ("1k, 2.2k,4.7k", &["1k", "2.2k", "4.7k"][..]),
            ("-40 25 85", &["-40", "25", "85"]),
            ("1k to 4k in 4", &["1000", "2000", "3000", "4000"]),
            ("1 to 100 in 3 log", &["1", "10", "100"]),
            ("dec 1 1n 100n", &["1e-9", "1e-8", "1e-7"]),
            ("oct 1 1 8", &["1", "2", "4", "8"]),
            ("lin 3 1 5", &["1", "3", "5"]),
            ("SIN(0 1 1k), {a, b}", &["SIN(0 1 1k)", "{a, b}"]),
            ("'a,b', 2", &["'a,b'", "2"]),
        ] {
            assert_eq!(values(text).unwrap(), wanted, "{text}");
        }
        for text in [
            "",
            " , ",
            "1k to 2k",
            "1 to 2 in 1",
            "0 to 1 in 3 log",
            "1 to 2 in 5000",
            "dec 0 1 10",
            "dec 999.5 1 10",
        ] {
            assert!(matches!(values(text), Err(Error::Change(_))), "{text}");
        }
        let descending = values("dec 1 1T 2").unwrap();
        assert_eq!(descending.last().map(String::as_str), Some("2"));
    }

    #[test]
    fn steps_of_a_netlist_are_sweeps() {
        let deck = deck(
            ".param X=1\n.step param X list 1 2k\n.step temp -55 125 90\n.step dec param Y 1 100 1\n.step V1 1 2 0.4\n.temp 0 25\n.step NPN Q(BF) 1 2 1\n.temp 30\n.mc 10 tran v(a) ymax\n.op",
        );
        let all: Vec<_> = deck
            .sweeps
            .iter()
            .map(|s| (s.what(), s.values.join(" ")))
            .collect();
        let wanted = [
            ("X", "1 2000"),
            ("temp", "-55 35 125"),
            ("Y", "1 10 100"),
            ("V1", "1 1.4 1.8 2"),
            ("TEMP", "0 25"),
        ];
        assert_eq!(all, wanted.map(|(a, b)| (a.to_owned(), b.to_owned())));
        let codes: Vec<_> = deck.notes.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(codes, [crate::codes::STEP, crate::codes::TOLERANCE]);
        // One temperature is no sweep.
        assert_eq!(deck.value("temp", None), Some("30"));

        let all = combined(&deck.sweeps[..2], 10).unwrap();
        assert_eq!(
            (all.len(), all[1].0.as_str(), all[1].1.len()),
            (6, "X=1, temp=35", 2)
        );
        assert!(combined(&deck.sweeps, 10).is_err());
    }

    #[test]
    fn tolerances_as_people_write_them() {
        for (text, low, high) in [
            ("5%", 95.0, 105.0),
            ("± 5 %", 95.0, 105.0),
            ("+/-1%", 99.0, 101.0),
            ("+80%/-20%", 80.0, 180.0),
            ("-20% / +80%", 80.0, 180.0),
            ("±500m", 99.5, 100.5),
            ("±0.5 V", 99.5, 100.5),
            ("-40 to 85", -40.0, 85.0),
            ("-40..85", -40.0, 85.0),
        ] {
            let read: Tolerance = text.parse().unwrap();
            let (a, b) = read.around(100.0);
            assert!(
                (a - low).abs() < 1e-9 && (b - high).abs() < 1e-9,
                "{text}: {a} {b}"
            );
            assert_eq!(
                read.to_string().parse::<Tolerance>().unwrap().around(100.0),
                (a, b),
                "{read}"
            );
        }
        for text in ["", "J", "5", "0.5", "-5%", "5%/6%", "x%", "85 to -40"] {
            assert!(
                matches!(text.parse::<Tolerance>(), Err(Error::Change(_))),
                "{text}"
            );
        }
        assert_eq!(
            "10%".parse::<Tolerance>().unwrap().around(-5.0),
            (-5.5, -4.5)
        );
    }

    #[test]
    fn a_spread_writes_values_between_its_ends() {
        let deck = deck(
            "R1 a b 10k tc1=1m\nR2 a b {R}\nV1 a 0 DC 0 SIN( 0 5 1k ) AC 1\nQ1 a b c M\n.param R=5\nC1 a b 100n\nR0 a b 0\n",
        );
        let of = |name: &str, parameter: Option<&str>, t: &str| {
            Spread::of(&deck, name, parameter, t.parse().unwrap())
        };
        let r = of("R1", None, "+10%/-20%").unwrap();
        assert_eq!(
            [-1.0, -0.5, 0.0, 1.0].map(|p| r.at(p)),
            ["8000", "9000", "10000", "11000"]
        );
        assert_eq!(of("R2", None, "10%").unwrap().at(1.0), "{(R)*1.1}");
        assert_eq!(of("V1", Some("ampl"), "10%").unwrap().at(-1.0), "4.5");
        // A negative value is meant, and so is a link of up to 0.1 Ω.
        assert_eq!(of("V1", Some("ampl"), "±10m").unwrap().at(1.0), "5.01");
        assert_eq!(of("R0", None, "0 to 0.1").unwrap().at(1.0), "0.1");
        assert_eq!(of("TEMP", None, "-40 to 85").unwrap().at(-1.0), "-40");
        for (name, parameter, t) in [
            ("R2", None, "±1"),
            ("V1", None, "1%"),
            ("Q1", None, "1%"),
            ("R9", None, "1%"),
            ("C1", None, "±5"),
            ("C1", Some("c"), "100%"),
            ("R2", None, "+1%/-100%"),
        ] {
            assert!(of(name, parameter, t).is_err(), "{name}");
        }
    }

    #[test]
    fn plans_stay_within_the_tolerance_and_repeat() {
        for kind in [Distribution::Normal, Distribution::Uniform] {
            let plan = monte_carlo(2, 2000, kind, 7);
            assert_eq!(plan, monte_carlo(2, 2000, kind, 7));
            assert_ne!(plan, monte_carlo(2, 2000, kind, 8));
            assert_eq!((plan.len(), &plan[0]), (2001, &vec![0.0, 0.0]));
            let one: Vec<_> = plan.iter().skip(1).map(|p| Some(p[1])).collect();
            let found = Statistics::of(&one).unwrap();
            // A third for the bell, which is cut at its ends, and one over the root of three for the even one.
            let wanted = if kind == Distribution::Normal {
                0.329
            } else {
                0.577
            };
            assert!(
                (found.deviation - wanted).abs() < 0.02 && found.mean.abs() < 0.04,
                "{found:?}"
            );
            assert!(found.min >= -1.0 && found.max <= 1.0);
        }
        let all = corners(3).unwrap();
        assert_eq!((all.len(), &all[2]), (9, &vec![1.0, -1.0, -1.0]));
        assert!(corners(MOST_CORNERS + 1).is_err());
    }

    #[test]
    fn the_worst_corner_follows_what_each_value_does() {
        let plan = vec![
            vec![0.0; 3],
            vec![1.0, 0.0, 0.0],
            vec![0.0, -1.0, 0.0],
            vec![0.0, 0.0, 1.0],
        ];
        assert_eq!(
            worst(&plan, &[5.0, 6.0, 5.5, 5.0]),
            Some(vec![1.0, -1.0, 0.0])
        );
        assert_eq!(worst(&plan, &[5.0; 4]), None);
    }

    #[test]
    fn statistics_leave_out_runs_without_a_result() {
        let found =
            Statistics::of(&[None, Some(2.0), Some(4.0), Some(f64::NAN), Some(6.0)]).unwrap();
        assert_eq!((found.count, found.min_run, found.max_run), (3, 1, 4));
        assert_eq!((found.mean, found.deviation), (4.0, 2.0));
        assert_eq!(Statistics::of(&[None]), None);
    }
}
