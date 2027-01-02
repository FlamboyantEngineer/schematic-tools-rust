//! Questions to the signals of a result: values, and what a scope or network analyser would measure.

use serde::{Deserialize, Serialize};

use crate::raw::{Plot, Signal};
use crate::{Error, number};

/// A signal over the axis of its plot.
#[derive(Debug, Clone, PartialEq)]
pub struct Wave<'p> {
    /// What the values are over: seconds, hertz or the swept value. Empty for an operating point.
    pub x: &'p [f64],
    /// The values, or their real parts.
    pub real: Vec<f64>,
    /// The imaginary parts, empty when there are none.
    pub imaginary: Vec<f64>,
    /// `V`, `A`, `W`, or empty when it is something else.
    pub unit: &'static str,
}

/// What was measured on a [`Wave`]. What cannot be measured is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Measured {
    /// The lowest value.
    pub min: f64,
    /// Where it is on the axis.
    pub min_at: f64,
    /// The highest value.
    pub max: f64,
    /// Where it is on the axis.
    pub max_at: f64,
    /// The first value.
    pub first: f64,
    /// The last value.
    pub last: f64,
    /// The mean over the axis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    /// The root of the mean square over the axis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rms: Option<f64>,
    /// The frequency of the crossings of the middle between `min` and `max`, over time only and from three periods on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<f64>,
    /// The share of a period above the middle, from 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duty: Option<f64>,
    /// The time of the first rise from 10 % to 90 % between `min` and `max`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rise: Option<f64>,
    /// The time of the first fall from 90 % to 10 %.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fall: Option<f64>,
}

/// What was measured on a [`Wave`] over frequency, as a gain.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Response {
    /// The gain at the lowest frequency, in dB.
    pub start_db: f64,
    /// The highest gain, in dB.
    pub peak_db: f64,
    /// The frequency of the highest gain.
    pub peak_at: f64,
    /// The first frequency below the peak where the gain is 3 dB less.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lower_3db: Option<f64>,
    /// The first frequency above the peak where the gain is 3 dB less.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper_3db: Option<f64>,
    /// The first frequency where the gain falls through 0 dB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unity_at: Option<f64>,
    /// The phase at that frequency in degrees, continued from the phase at the start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unity_phase: Option<f64>,
}

impl<'p> Wave<'p> {
    /// Reads `expression` from a plot: signals such as `V(/out)`, `I(R1)` and `P(Q1)`, a difference `V(a, b)`, numbers,
    /// `+ - * /` and brackets.
    ///
    /// # Errors
    /// [`Error::Signal`] for a signal that the plot does not have, with those that are like it, and for text that is
    /// no expression.
    pub fn of(plot: &'p Plot, expression: &str) -> Result<Self, Error> {
        let value = Parser::read(plot, expression, None)?;
        let points = plot.signals.first().map_or(0, |s| s.real.len());
        let real = value.real.spread(points);
        let imaginary = if value.imaginary.0.is_empty() {
            Vec::new()
        } else {
            value.imaginary.spread(points)
        };
        Ok(Self {
            x: axis(plot).map_or(&[], |s| &s.real),
            real,
            imaginary,
            unit: value.unit,
        })
    }

    /// The names of the signals in a plot that `expression` needs, as in [`Self::of`].
    ///
    /// # Errors
    /// As [`Self::of`].
    pub fn needs(plot: &'p Plot, expression: &str) -> Result<Vec<&'p str>, Error> {
        let mut used = Vec::new();
        Parser::read(plot, expression, Some(&mut used))?;
        Ok(used)
    }

    /// The gain in dB at each point.
    pub fn decibels(&self) -> Vec<f64> {
        self.magnitude()
            .into_iter()
            .map(|m| 20.0 * m.log10())
            .collect()
    }

    /// The absolute value at each point.
    pub fn magnitude(&self) -> Vec<f64> {
        if self.imaginary.is_empty() {
            return self.real.iter().map(|v| v.abs()).collect();
        }
        let both = self.real.iter().zip(&self.imaginary);
        both.map(|(re, im)| re.hypot(*im)).collect()
    }

    /// The phase in degrees at each point, unwrapped within each run of finite samples.
    pub fn phase(&self) -> Vec<f64> {
        let mut turns = 0.0;
        let mut last: Option<f64> = None;
        let imaginary = self.imaginary.iter().copied().chain(std::iter::repeat(0.0));
        let both = self.real.iter().zip(imaginary);
        both.map(|(re, im)| {
            if !re.is_finite() || !im.is_finite() {
                last = None;
                turns = 0.0;
                return f64::NAN;
            }
            let angle = im.atan2(*re).to_degrees();
            if let Some(before) = last {
                turns -= ((angle - before) / 360.0).round() * 360.0;
            }
            last = Some(angle);
            angle + turns
        })
        .collect()
    }

    /// Whether the values are complex and over frequency, so that their size and phase count and not the real parts.
    pub fn is_response(&self) -> bool {
        !self.imaginary.is_empty() && !self.x.is_empty()
    }

    /// The value at a place of the axis, between two points on the line between them. `None` outside of the axis.
    pub fn at(&self, x: f64) -> Option<f64> {
        between(self.x, &self.real, x)
    }

    /// The part between two places of the axis, such as the time after a circuit has settled. Points there stay as
    /// they are.
    #[must_use]
    pub fn part(&self, from: f64, to: f64) -> Self {
        let inside = self.x.iter().map(|x| (from..=to).contains(x));
        let start = inside.clone().position(|i| i).unwrap_or(0);
        let count = inside.skip(start).take_while(|i| *i).count();
        let cut = |all: &[f64]| all.iter().skip(start).take(count).copied().collect();
        Self {
            x: self.x.get(start..start + count).unwrap_or_default(),
            real: cut(&self.real),
            imaginary: cut(&self.imaginary),
            unit: self.unit,
        }
    }

    /// Measures the real values. `None` when there are none.
    pub fn measure(&self, over_time: bool) -> Option<Measured> {
        let y = &self.real;
        let (first, last) = (*y.first()?, *y.last()?);
        let place = |i: usize| self.x.get(i).copied().unwrap_or(0.0);
        let by_value = |a: &(usize, &f64), b: &(usize, &f64)| a.1.total_cmp(b.1);
        let (low, min) = y.iter().enumerate().min_by(by_value)?;
        let (high, max) = y
            .iter()
            .enumerate()
            .max_by(|a, b| by_value(a, b).then(b.0.cmp(&a.0)))?;
        let mut out = Measured {
            min: *min,
            min_at: place(low),
            max: *max,
            max_at: place(high),
            first,
            last,
            ..Measured::default()
        };
        let length = place(y.len() - 1) - place(0);
        if self.x.len() == y.len() && length != 0.0 {
            // The square of a straight line between two points is a parabola.
            let (mut area, mut square) = (0.0, 0.0);
            for (x, y) in self.x.array_windows::<2>().zip(y.array_windows::<2>()) {
                let step = x[1] - x[0];
                area += step * f64::midpoint(y[0], y[1]);
                square += step * (y[0] * y[0] + y[0] * y[1] + y[1] * y[1]) / 3.0;
            }
            out.mean = Some(area / length);
            out.rms = Some((square / length).max(0.0).sqrt());
        }
        if over_time && max > min {
            self.edges(&mut out);
        }
        Some(out)
    }

    fn edges(&self, out: &mut Measured) {
        let level = |share: f64| out.min + share * (out.max - out.min);
        let (low, middle, high) = (level(0.1), level(0.5), level(0.9));
        // Leaving one tenth and reaching nine tenths, the other way round for a fall.
        let edge = |from: f64, to: f64, rising: bool| {
            let mut start = None;
            for (x, up) in crossings(self.x, &self.real, &[from, to]) {
                match (x, up) {
                    ((x, 0), up) if up == rising => start = Some(x),
                    ((_, 0), _) => start = None,
                    ((x, _), up) if up == rising && start.is_some() => {
                        return start.map(|s| x - s);
                    }
                    _ => {}
                }
            }
            None
        };
        out.rise = edge(low, high, true);
        out.fall = edge(high, low, false);
        // A little distance keeps noise at the middle from counting as periods.
        let gap = 0.05 * (out.max - out.min);
        let all = crossings(self.x, &self.real, &[middle - gap, middle + gap]);
        let ups: Vec<f64> = passes(&all, true);
        let downs: Vec<f64> = passes(&all, false);
        if let ([start, .., end], true) = (ups.as_slice(), ups.len() >= 4) {
            let periods = (ups.len() - 1) as f64;
            out.frequency = Some(periods / (end - start));
            let mut downs = downs.into_iter().peekable();
            let (mut total, mut count) = (0.0, 0);
            for [up, next] in ups.array_windows::<2>() {
                while downs.next_if(|d| d <= up).is_some() {}
                if let Some(down) = downs.next_if(|d| d < next) {
                    total += (down - up) / (next - up);
                    count += 1;
                }
            }
            if count > 0 {
                out.duty = Some(total / f64::from(count));
            }
        }
    }

    /// The harmonics over the last whole periods of a signal over time, at most ten of them. Without `fundamental` it is the
    /// frequency that [`Self::measure`] finds. `None` when there is none, or the signal is shorter than a period.
    ///
    /// The result is as exact as the steps are small: give `.tran` a longest step of a few hundredths of the shortest period.
    pub fn harmonics(&self, fundamental: Option<f64>, count: usize) -> Option<Harmonics> {
        let fundamental = fundamental.or_else(|| self.measure(true)?.frequency)?;
        let (first, last) = (*self.x.first()?, *self.x.last()?);
        // The end of a run can lie a rounding error before a whole period.
        let periods = ((last - first) * fundamental + 1e-6).floor().min(10.0);
        if !(fundamental > 0.0 && periods >= 1.0) {
            return None;
        }
        let length = periods / fundamental;
        let start = (last - length).max(first);
        let begin = between(self.x, &self.real, start)?;
        let inside = self.x.iter().zip(&self.real).filter(|(x, _)| **x > start);
        let points: Vec<(f64, f64)> = std::iter::once((start, begin))
            .chain(inside.map(|(x, y)| (*x, *y)))
            .collect();
        let mut out = Harmonics {
            fundamental,
            ..Harmonics::default()
        };
        for n in 0..=count.max(1) {
            let turn = std::f64::consts::TAU * fundamental * n as f64;
            let (mut cosine, mut sine) = (0.0, 0.0);
            for [(a, y), (b, z)] in points.array_windows::<2>() {
                let step = b - a;
                if step <= 0.0 {
                    continue;
                }
                if n == 0 {
                    cosine += step * f64::midpoint(*y, *z);
                    continue;
                }
                // Exact for the straight line between the points.
                let slope = (z - y) / step;
                let ((sin_a, cos_a), (sin_b, cos_b)) = (
                    (turn * (a - start)).sin_cos(),
                    (turn * (b - start)).sin_cos(),
                );
                cosine += (z * sin_b - y * sin_a) / turn + slope * (cos_b - cos_a) / (turn * turn);
                sine += (y * cos_a - z * cos_b) / turn + slope * (sin_b - sin_a) / (turn * turn);
            }
            if n == 0 {
                out.mean = cosine / length;
                continue;
            }
            let (cosine, sine) = (2.0 * cosine / length, 2.0 * sine / length);
            out.amplitudes.push(cosine.hypot(sine));
            // Of a sine at the start of the run, not at the start of the periods.
            let phase = cosine.atan2(sine).to_degrees() - 360.0 * fundamental * n as f64 * start;
            out.phases.push((phase + 180.0).rem_euclid(360.0) - 180.0);
        }
        let (one, more) = out.amplitudes.split_first()?;
        out.distortion = more.iter().map(|a| a * a).sum::<f64>().sqrt() / one;
        Some(out)
    }

    /// Measures the gain over frequency. `None` without points.
    pub fn response(&self) -> Option<Response> {
        let db = self.decibels();
        let start_db = *db.first()?;
        let (top, &peak_db) = db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(&a.0)))?;
        // Gains are straight over the logarithm of the frequency.
        let log: Vec<f64> = self.x.iter().map(|f| f.log10()).collect();
        let down = peak_db - 20.0 * 2f64.sqrt().log10();
        let cross = |level: f64, range: std::ops::Range<usize>, rising: bool| {
            let found = crossings(log.get(range.clone())?, db.get(range)?, &[level]);
            let mut found = found
                .into_iter()
                .filter(|(_, up)| *up == rising)
                .map(|((x, _), _)| x);
            if rising {
                found.next_back()
            } else {
                found.next()
            }
        };
        let unity = cross(0.0, 0..db.len(), false);
        Some(Response {
            start_db,
            peak_db,
            peak_at: self.x.get(top).copied().unwrap_or(0.0),
            lower_3db: cross(down, 0..top + 1, true).map(|x| 10f64.powf(x)),
            upper_3db: cross(down, top..db.len(), false).map(|x| 10f64.powf(x)),
            unity_at: unity.map(|x| 10f64.powf(x)),
            unity_phase: unity.and_then(|x| between(&log, &self.phase(), x)),
        })
    }
}

/// What the other signals of a plot are drawn over. `None` for an operating point.
pub fn axis(plot: &Plot) -> Option<&Signal> {
    let first = plot.signals.first()?;
    let is_axis =
        matches!(first.kind.as_str(), "time" | "frequency") || first.name.ends_with("-sweep");
    is_axis.then_some(first)
}

/// The lowest and the highest of some curves at each place of `xs`, where `curves` has the places and values of each. Places
/// outside of a curve do not count for it, and one that is outside of all has no entry.
pub fn envelope(xs: &[f64], curves: &[(&[f64], &[f64])]) -> Vec<[f64; 3]> {
    let mut ends: Vec<Option<(f64, f64)>> = vec![None; xs.len()];
    for (own, values) in curves {
        // Both axes rise, so one walk along them is enough.
        let mut after = 0;
        for (x, end) in xs.iter().zip(&mut ends) {
            while own.get(after).is_some_and(|next| next < x || next.is_nan()) {
                after += 1;
            }
            if let Some(value) = interpolate(own, values, *x, after).filter(|v| v.is_finite()) {
                *end = Some(end.map_or((value, value), |(low, high)| {
                    (low.min(value), high.max(value))
                }));
            }
        }
    }
    let known = xs
        .iter()
        .zip(ends)
        .filter_map(|(x, end)| end.map(|(low, high)| [*x, low, high]));
    known.collect()
}

/// The content of a signal at a frequency and its multiples.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Harmonics {
    /// The frequency of the first harmonic.
    pub fundamental: f64,
    /// The mean over the periods that were looked at.
    pub mean: f64,
    /// The amplitude of the first harmonic and of its multiples, as the peak of each sine.
    pub amplitudes: Vec<f64>,
    /// The phase of each sine in degrees.
    pub phases: Vec<f64>,
    /// The total harmonic distortion: the root of the squares of all but the first, as a share of the first.
    pub distortion: f64,
}

/// At most `most` points, with a minimum budget of four for the ends and both extremes. Of each group of neighbours
/// the lowest and the highest stay.
/// Returns their places.
pub fn thinned(values: &[f64], most: usize) -> Vec<usize> {
    if values.len() <= most.max(4) {
        return (0..values.len()).collect();
    }
    let groups = (most.max(4) - 2) / 2;
    let inner = values.len() - 2;
    let mut out = vec![0];
    for group in 0..groups {
        let range = 1 + group * inner / groups..1 + (group + 1) * inner / groups;
        let by_value = |a: &usize, b: &usize| {
            let value = |i: usize| values.get(i).copied().unwrap_or(f64::NAN);
            value(*a).total_cmp(&value(*b))
        };
        if let (Some(low), Some(high)) = (range.clone().min_by(by_value), range.max_by(by_value)) {
            out.push(low.min(high));
            if low != high {
                out.push(low.max(high));
            }
        }
    }
    out.push(values.len() - 1);
    out
}

fn between(xs: &[f64], ys: &[f64], x: f64) -> Option<f64> {
    let after = xs.iter().position(|v| *v >= x)?;
    interpolate(xs, ys, x, after)
}

// `after` is the first sample at or beyond x. An exact sample needs no finite neighbours.
fn interpolate(xs: &[f64], ys: &[f64], x: f64, after: usize) -> Option<f64> {
    let (end, y) = (*xs.get(after)?, *ys.get(after)?);
    if end.partial_cmp(&x)?.is_eq() {
        return Some(y);
    }
    let previous = after.checked_sub(1)?;
    let (start, before) = (*xs.get(previous)?, *ys.get(previous)?);
    Some(before + (y - before) * (x - start) / (end - start))
}

/// Where a line passes each of `levels`, which rise, with the number of the level and whether it goes up, in order.
fn crossings(xs: &[f64], ys: &[f64], levels: &[f64]) -> Vec<((f64, usize), bool)> {
    let mut out = Vec::new();
    for (x, y) in xs.array_windows::<2>().zip(ys.array_windows::<2>()) {
        let up = y[1] > y[0];
        let mut here: Vec<(f64, usize)> = Vec::new();
        for (i, level) in levels.iter().enumerate() {
            if (y[0] < *level) != (y[1] < *level) {
                here.push((x[0] + (x[1] - x[0]) * (level - y[0]) / (y[1] - y[0]), i));
            }
        }
        here.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.extend(here.into_iter().map(|at| (at, up)));
    }
    out
}

/// The places where a signal went through both of two levels in one direction: halfway between them.
fn passes(crossings: &[((f64, usize), bool)], rising: bool) -> Vec<f64> {
    let (enter, leave) = if rising { (0, 1) } else { (1, 0) };
    let mut start = None;
    let mut out = Vec::new();
    for ((x, level), up) in crossings {
        if *level == enter {
            start = (*up == rising).then_some(*x);
        } else if *level == leave && *up == rising {
            out.extend(start.take().map(|s| f64::midpoint(s, *x)));
        }
    }
    out
}

/// Values for every point, or one that holds for all.
#[derive(Debug, Clone, Default)]
struct Values(Vec<f64>);

impl Values {
    fn get(&self, i: usize) -> f64 {
        let only = if self.0.len() == 1 { 0 } else { i };
        self.0.get(only).copied().unwrap_or(0.0)
    }

    fn spread(self, points: usize) -> Vec<f64> {
        if self.0.len() == 1 && points > 1 {
            vec![self.get(0); points]
        } else {
            self.0
        }
    }
}

#[derive(Default)]
struct Term {
    real: Values,
    imaginary: Values,
    unit: &'static str,
}

impl Term {
    fn with(
        &self,
        other: &Self,
        unit: &'static str,
        each: impl Fn([f64; 2], [f64; 2]) -> [f64; 2],
    ) -> Self {
        let points = self.real.0.len().max(other.real.0.len());
        let is_complex = !self.imaginary.0.is_empty() || !other.imaginary.0.is_empty();
        let at = |t: &Self, i| [t.real.get(i), t.imaginary.get(i)];
        let all = (0..points).map(|i| each(at(self, i), at(other, i)));
        let (real, imaginary) = if is_complex {
            all.map(|[re, im]| (re, im)).unzip()
        } else {
            (all.map(|[re, _]| re).collect(), Vec::new())
        };
        Self {
            real: Values(real),
            imaginary: Values(imaginary),
            unit,
        }
    }
}

struct Parser<'p, 't> {
    plot: &'p Plot,
    text: &'t str,
    rest: &'t str,
    depth: u32,
    used: Option<&'t mut Vec<&'p str>>,
}

impl<'p, 't> Parser<'p, 't> {
    fn read(
        plot: &'p Plot,
        text: &'t str,
        used: Option<&'t mut Vec<&'p str>>,
    ) -> Result<Term, Error> {
        let mut parser = Self {
            plot,
            text,
            rest: text,
            depth: 0,
            used,
        };
        let value = parser.sum()?;
        if parser.rest.trim().is_empty() {
            Ok(value)
        } else {
            Err(parser.fail())
        }
    }

    fn fail(&self) -> Error {
        Error::Signal(format!("{:?} is no signal or expression", self.text))
    }

    fn take(&mut self, c: char) -> bool {
        let rest = self.rest.trim_start().strip_prefix(c);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn sum(&mut self) -> Result<Term, Error> {
        let mut left = self.product()?;
        loop {
            let sign = if self.take('+') {
                1.0
            } else if self.take('-') {
                -1.0
            } else {
                return Ok(left);
            };
            let right = self.product()?;
            let unit = if left.unit.is_empty() {
                right.unit
            } else {
                left.unit
            };
            left = left.with(&right, unit, |a, b| {
                [a[0] + sign * b[0], a[1] + sign * b[1]]
            });
        }
    }

    fn product(&mut self) -> Result<Term, Error> {
        let mut left = self.factor()?;
        loop {
            if self.take('*') {
                let right = self.factor()?;
                let unit = match (left.unit, right.unit) {
                    ("V", "A") | ("A", "V") => "W",
                    ("", unit) | (unit, "") => unit,
                    _ => "",
                };
                left = left.with(&right, unit, |a, b| {
                    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
                });
            } else if self.take('/') {
                let right = self.factor()?;
                let unit = match (left.unit, right.unit) {
                    ("V", "A") => "Ω",
                    (unit, "") => unit,
                    _ => "",
                };
                left = left.with(&right, unit, |a, b| {
                    let size = b[0] * b[0] + b[1] * b[1];
                    [
                        (a[0] * b[0] + a[1] * b[1]) / size,
                        (a[1] * b[0] - a[0] * b[1]) / size,
                    ]
                });
            } else {
                return Ok(left);
            }
        }
    }

    fn factor(&mut self) -> Result<Term, Error> {
        self.depth += 1;
        // Deep nesting in a text from outside must not use up the stack.
        if self.depth > 100 {
            return Err(self.fail());
        }
        let out = self.factor_inside();
        self.depth -= 1;
        out
    }

    fn factor_inside(&mut self) -> Result<Term, Error> {
        if self.take('-') {
            let zero = plain(0.0);
            let value = self.factor()?;
            return Ok(zero.with(&value, value.unit, |a, b| [a[0] - b[0], a[1] - b[1]]));
        }
        if self.take('(') {
            let inner = self.sum()?;
            return if self.take(')') {
                Ok(inner)
            } else {
                Err(self.fail())
            };
        }
        let text = self.rest.trim_start();
        if text.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let mut end = text
                .find(|c: char| !(c.is_alphanumeric() || c == '.'))
                .unwrap_or(text.len());
            // The sign of an exponent belongs to the number.
            let exponent = text.get(..end).is_some_and(|t| t.ends_with(['e', 'E']));
            if exponent && text.get(end..).is_some_and(|t| t.starts_with(['+', '-'])) {
                let digits = text.get(end + 1..).unwrap_or_default();
                end += 1 + digits
                    .find(|c: char| !c.is_alphanumeric())
                    .unwrap_or(digits.len());
            }
            let value = text
                .get(..end)
                .and_then(number::parse)
                .ok_or_else(|| self.fail())?;
            self.rest = text.get(end..).unwrap_or_default();
            return Ok(plain(value));
        }
        let (name, rest) = signal_text(text).ok_or_else(|| self.fail())?;
        self.rest = rest;
        self.signal(name)
    }

    fn signal(&mut self, name: &str) -> Result<Term, Error> {
        if let Some(found) = find(self.plot, name) {
            return Ok(self.term(found));
        }
        // V(a, b) is the difference, and ground is no signal.
        let inner = name.get(1..).filter(|_| name.starts_with(['v', 'V']));
        let inner = inner.and_then(|n| n.strip_prefix('(')?.strip_suffix(')'));
        if let Some(inner) = inner {
            let (a, b) = inner.split_once(',').unwrap_or((inner, "0"));
            if let (Some(a), Some(b)) = (self.node(a), self.node(b)) {
                return Ok(a.with(&b, "V", |a, b| [a[0] - b[0], a[1] - b[1]]));
            }
        }
        Err(Error::Signal(unknown(self.plot, name)))
    }

    fn node(&mut self, node: &str) -> Option<Term> {
        let node = node.trim();
        if node == "0" || node.eq_ignore_ascii_case("gnd") {
            return Some(plain(0.0));
        }
        find(self.plot, &format!("v({node})")).map(|s| self.term(s))
    }

    fn term(&mut self, signal: &'p Signal) -> Term {
        if let Some(used) = &mut self.used {
            // Keeping signals for a sweep only needs their names, even for a million-point plot.
            used.push(&signal.name);
            return Term::default();
        }
        Term {
            real: Values(signal.real.clone()),
            imaginary: Values(signal.imaginary.clone()),
            unit: unit_of(signal),
        }
    }
}

fn plain(value: f64) -> Term {
    Term {
        real: Values(vec![value]),
        imaginary: Values::default(),
        unit: "",
    }
}

/// The name at the start of a text, to the end of its bracket. Names of nets may have `+`, `-`, `/` and spaces.
fn signal_text(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(text.split_at(at + 1));
                }
            }
            '+' | '*' | '/' | ' ' if depth == 0 => return (at > 0).then(|| text.split_at(at)),
            _ => {}
        }
    }
    (depth == 0 && !text.is_empty()).then_some((text, ""))
}

/// The unit of a signal by its kind.
pub fn unit_of(signal: &Signal) -> &'static str {
    match signal.kind.as_str() {
        "voltage-density" => "V/√Hz",
        "current-density" => "A/√Hz",
        "voltage" => "V",
        "current" => "A",
        "power" => "W",
        "time" => "s",
        "frequency" => "Hz",
        "impedance" => "Ω",
        "admittance" => "S",
        _ => "",
    }
}

/// A name as ngspice may have written it: in small letters, and with `_` for what it cannot have in a name.
pub(crate) fn folded(name: &str) -> String {
    of_netlist(name).to_lowercase()
}

/// The name of a net as KiCad writes it into a netlist: `Net-(D1-A)` is `Net-_D1-A_`.
pub fn of_netlist(name: &str) -> String {
    let plain = |c: char| {
        if matches!(c, '(' | ')' | ' ' | '[' | ']' | '{' | '}' | '<' | '>' | '=') {
            '_'
        } else {
            c
        }
    };
    name.trim().chars().map(plain).collect()
}

/// The signal that `name` stands for. Nets may be written as in the schematic, `V(Net-(D1-A))`. An element may
/// lack the letter that KiCad puts in front of it: `I(U1:OUT)` is `i(xu1:out)`. `P(R1)` is `r1:power`.
pub fn find<'p>(plot: &'p Plot, name: &str) -> Option<&'p Signal> {
    let wanted = folded(name);
    if let Some(found) = plot.signals.iter().find(|s| folded(&s.name) == wanted) {
        return Some(found);
    }
    let element = wanted.get(2..)?.strip_suffix('_')?;
    let (before, after) = match wanted.get(..2)? {
        "i_" => ("i_", "_"),
        "p_" => ("", ":power"),
        _ => return None,
    };
    let same = |s: &&Signal| {
        let name = folded(&s.name);
        let inner = name
            .strip_prefix(before)
            .and_then(|n| n.strip_suffix(after));
        inner.is_some_and(|n| n == element)
    };
    if let Some(found) = plot.signals.iter().find(same) {
        return Some(found);
    }
    let with_letter = |s: &&Signal| {
        let name = folded(&s.name);
        let inner = name
            .strip_prefix(before)
            .and_then(|n| n.strip_suffix(after));
        let mut letters = inner.unwrap_or_default().chars();
        letters.next().is_some_and(|c| c.is_ascii_alphabetic()) && letters.as_str() == element
    };
    let mut found = plot.signals.iter().filter(with_letter);
    found.next().filter(|_| found.next().is_none())
}

/// Says that a signal is not there, with those that are like it.
fn unknown(plot: &Plot, name: &str) -> String {
    let inner = |text: &str| {
        let text = folded(text);
        let text = text
            .split_once('_')
            .map_or(text.clone(), |(_, rest)| rest.to_owned());
        text.trim_matches(['_', '/']).to_owned()
    };
    let wanted = inner(name);
    let like = |s: &&Signal| !wanted.is_empty() && inner(&s.name).contains(&wanted);
    let mut like: Vec<&str> = plot
        .signals
        .iter()
        .filter(like)
        .map(|s| s.name.as_str())
        .collect();
    if like.is_empty() {
        like = plot.signals.iter().map(|s| s.name.as_str()).collect();
    }
    let more = if like.len() > 12 { ", ..." } else { "" };
    like.truncate(12);
    format!(
        "the result has no signal {name}. It has {}{more}",
        like.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(name: &str, kind: &str, real: Vec<f64>) -> Signal {
        Signal {
            name: name.into(),
            kind: kind.into(),
            real,
            imaginary: Vec::new(),
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-3 * b.abs().max(1e-12)
    }

    #[test]
    fn phase_starts_again_after_a_missing_sample() {
        let wave = Wave {
            x: &[1.0, 2.0, 3.0, 4.0, 5.0],
            real: vec![-1.0, -1.0, f64::NAN, -1.0, -1.0],
            imaginary: vec![1.0, -1.0, 0.0, -1.0, 1.0],
            unit: "V",
        };
        let phase = wave.phase();
        assert!(near(phase[0], 135.0) && near(phase[1], 225.0));
        assert!(phase[2].is_nan());
        assert!(near(phase[3], -135.0) && near(phase[4], -225.0));
    }

    /// Ten periods of 1 kHz, 1 V about an offset of 2 V, and a square wave with a quarter high.
    fn over_time() -> Plot {
        let time: Vec<f64> = (0..=10_000).map(|i| f64::from(i) * 1e-6).collect();
        let sine = time
            .iter()
            .map(|t| 2.0 + (t * 1e3 * std::f64::consts::TAU).sin())
            .collect();
        let square = (0..=10_000)
            .map(|i| if i % 1000 < 250 { 5.0 } else { 0.0 })
            .collect();
        Plot {
            name: "Transient Analysis".into(),
            part: String::new(),
            signals: vec![
                signal("time", "time", time),
                signal("v(/a+b)", "voltage", sine),
                signal("v(net-_d1-a_)", "voltage", square),
                signal("i(xu1:out)", "current", vec![0.5; 10_001]),
                signal("r1:power", "power", vec![0.25; 10_001]),
            ],
        }
    }

    #[test]
    fn a_sine_and_a_square_wave_are_measured() {
        let plot = over_time();
        let sine = Wave::of(&plot, "V(/A+B)").unwrap().measure(true).unwrap();
        assert!(near(sine.mean.unwrap(), 2.0) && near(sine.rms.unwrap(), 4.5_f64.sqrt()));
        assert!(near(sine.frequency.unwrap(), 1e3) && near(sine.duty.unwrap(), 0.5));
        assert!(near(sine.max, 3.0) && near(sine.max_at, 250e-6) && near(sine.min, 1.0));
        // Between 10 % and 90 % a sine takes twice asin(0.8) of its turn.
        let rise = 2.0 * 0.8_f64.asin() / std::f64::consts::TAU * 1e-3;
        assert!(
            (sine.rise.unwrap() - rise).abs() < 1e-3 * 1e-3 * 2.0,
            "{sine:?}"
        );
        let square = Wave::of(&plot, "V(Net-(D1-A))")
            .unwrap()
            .measure(true)
            .unwrap();
        assert!(near(square.duty.unwrap(), 0.25), "{square:?}");
        assert!((square.fall.unwrap() - 0.8e-6).abs() < 1e-9);
        let part = Wave::of(&plot, "V(/a+b)").unwrap().part(1e-3, 1.5e-3);
        assert!(near(part.measure(true).unwrap().min, 2.0));
        assert_eq!(part.measure(true).unwrap().frequency, None);
    }

    #[test]
    fn expressions_of_signals() {
        let plot = over_time();
        let first = |text: &str| Wave::of(&plot, text).map(|w| (w.real[0], w.unit));
        assert_eq!(first("V(/a+b)").unwrap(), (2.0, "V"));
        assert_eq!(first("v(/a+b, Net-(D1-A))").unwrap(), (-3.0, "V"));
        assert_eq!(first("v(/a+b, GND) * I(U1:OUT)").unwrap(), (1.0, "W"));
        assert_eq!(first("-(v(/a+b) - 1k) / 2e+1").unwrap(), (49.9, "V"));
        assert_eq!(first("P(R1) + 1.5").unwrap(), (1.75, "W"));
        assert_eq!(first("v(/a+b)/i(u1:out)").unwrap(), (4.0, "Ω"));
        let why = first("v(d1)").unwrap_err().to_string();
        assert!(
            why.contains("net-_d1-a_") && !why.contains("r1:power"),
            "{why}"
        );
        for wrong in ["", "v(", "1 +", "2 2", "v(/a+b))", &"(".repeat(5000), "ä"] {
            let error = first(wrong).unwrap_err();
            assert_eq!(Wave::needs(&plot, wrong).unwrap_err(), error, "{wrong:.20}");
        }
        assert_eq!(Wave::of(&plot, "3").unwrap().real.len(), 10_001);
    }

    #[test]
    fn a_low_pass_is_measured_over_frequency() {
        // A gain of 100 with a corner at 1 kHz: 40 dB, unity at 100 kHz, where the phase is -89.4 degrees.
        let x: Vec<f64> = (0..=600)
            .map(|i| 10f64.powf(f64::from(i) / 100.0))
            .collect();
        let (mut real, mut imaginary) = (Vec::new(), Vec::new());
        for f in &x {
            let ratio = f / 1e3;
            let size = 1.0 + ratio * ratio;
            real.push(100.0 / size);
            imaginary.push(-100.0 * ratio / size);
        }
        let mut out = signal("v(out)", "voltage", real);
        out.imaginary = imaginary;
        let plot = Plot {
            name: "AC Analysis".into(),
            part: String::new(),
            signals: vec![signal("frequency", "frequency", x), out],
        };
        let got = Wave::of(&plot, "v(out)").unwrap().response().unwrap();
        assert!(
            near(got.start_db, 40.0) && near(got.upper_3db.unwrap(), 1e3),
            "{got:?}"
        );
        assert!(near(got.unity_at.unwrap(), 1e5) && near(got.unity_phase.unwrap(), -89.43));
        assert_eq!(got.lower_3db, None);
        // A ratio of two signals is a gain too.
        let ratio = Wave::of(&plot, "v(out) / v(out)").unwrap();
        assert!(ratio.part(1e3, 1e3).is_response());
        assert!(near(ratio.magnitude()[300], 1.0) && ratio.phase()[300].abs() < 1e-9);
    }

    #[test]
    fn thinning_keeps_the_ends_and_the_peaks() {
        let mut values = vec![0.0; 10_000];
        values[1234] = 9.0;
        values[7777] = -9.0;
        let kept = thinned(&values, 100);
        assert!(kept.len() <= 100 && kept.contains(&1234) && kept.contains(&7777));
        assert_eq!((kept[0], *kept.last().unwrap()), (0, 9999));
        assert!(kept.is_sorted());
        assert_eq!(thinned(&values[..3], 2), [0, 1, 2]);
    }

    #[test]
    fn an_operating_point_has_no_axis() {
        let plot = Plot {
            name: "Operating Point".into(),
            part: String::new(),
            signals: vec![signal("v(a)", "voltage", vec![3.0])],
        };
        let wave = Wave::of(&plot, "v(a)").unwrap();
        assert_eq!(wave.x, []);
        let got = wave.measure(false).unwrap();
        assert!(near(got.last, 3.0) && got.mean.is_none());
        assert_eq!(wave.at(0.0), None);
    }

    fn plot(signals: Vec<(&str, &str, Vec<f64>)>) -> Plot {
        let signals = signals
            .into_iter()
            .map(|(name, kind, real)| signal(name, kind, real));
        Plot {
            name: "Made".into(),
            signals: signals.collect(),
            ..Plot::default()
        }
    }

    #[test]
    fn harmonics_of_a_sum_of_sines_and_of_a_square() {
        let time: Vec<f64> = (0..=5000).map(|i| f64::from(i) * 1e-6).collect();
        let turn = |t: f64, n: f64| (std::f64::consts::TAU * 1000.0 * n * t).sin();
        let y = time
            .iter()
            .map(|t| 0.5 + 2.0 * turn(*t, 1.0) + 0.2 * turn(*t, 3.0))
            .collect();
        let plot = plot(vec![("time", "time", time), ("v(a)", "voltage", y)]);
        let wave = Wave::of(&plot, "V(a)").unwrap();
        for fundamental in [None, Some(1000.0)] {
            let found = wave.harmonics(fundamental, 5).unwrap();
            let near = |a: f64, b: f64| (a - b).abs() < 2e-3;
            assert!(
                near(found.mean, 0.5) && near(found.distortion, 0.1),
                "{found:?}"
            );
            assert!(
                near(found.amplitudes[0], 2.0)
                    && near(found.amplitudes[1], 0.0)
                    && near(found.amplitudes[2], 0.2)
            );
            assert!(found.phases[0].abs() < 0.5, "{found:?}");
        }
        assert_eq!(wave.harmonics(Some(10.0), 5), None);
    }

    #[test]
    fn an_envelope_has_the_ends_of_all_curves() {
        let (x, other) = ([0.0, 1.0, 2.0, 3.0], [0.0, 2.0]);
        let found = envelope(&x, &[(&x, &[0.0, 1.0, 2.0, 3.0]), (&other, &[4.0, 0.0])]);
        assert_eq!(
            found,
            [
                [0.0, 0.0, 4.0],
                [1.0, 1.0, 2.0],
                [2.0, 0.0, 2.0],
                [3.0, 3.0, 3.0]
            ]
        );
    }

    #[test]
    fn exact_samples_need_no_neighbours_in_a_band() {
        let x = [-1.0, 0.0, 0.5, 1.0, 2.0, 3.0];
        let values = [4.0, f64::NAN, 8.0];
        let found = envelope(&x, &[(&[-0.0, 1.0, 2.0], &values), (&[1.0], &[6.0])]);
        assert_eq!(found, [[0.0, 4.0, 4.0], [1.0, 6.0, 6.0], [2.0, 8.0, 8.0]]);
    }

    #[test]
    fn an_expression_names_what_it_needs() {
        let plot = plot(vec![
            ("time", "time", vec![0.0]),
            ("v(a)", "voltage", vec![1.0]),
            ("i(r1)", "current", vec![1.0]),
        ]);
        assert_eq!(
            Wave::needs(&plot, "V(a, 0) * I(R1) / 2").unwrap(),
            ["v(a)", "i(r1)"]
        );
        assert!(Wave::needs(&plot, "V(b)").is_err());
    }
}
