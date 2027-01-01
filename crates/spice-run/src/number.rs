//! Numbers as SPICE writes them, `4.7k` or `10Meg`.

/// The scale factors of SPICE. The longer names come first: `MEG` and `MIL` start as milli does.
const SCALES: [(&str, f64); 11] = [
    ("MEG", 1e6),
    ("MIL", 25.4e-6),
    ("T", 1e12),
    ("G", 1e9),
    ("K", 1e3),
    ("M", 1e-3),
    ("U", 1e-6),
    ("µ", 1e-6),
    ("N", 1e-9),
    ("P", 1e-12),
    ("F", 1e-15),
];

/// Reads a number with one of SPICE's scale factors, in any case. Letters behind the factor are a unit: `10uF` is
/// 1e-5, and so is `10u`. `M` is milli and `Meg` mega. `None` for anything else, such as an expression in braces.
///
/// ```
/// use spice_run::number::parse;
///
/// assert_eq!(parse("4.7k"), Some(4700.0));
/// assert_eq!(parse("10Meg"), Some(1e7));
/// assert_eq!(parse("5V"), Some(5.0));
/// assert_eq!(parse("{R}"), None);
/// ```
pub fn parse(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = digits(text);
    let value: f64 = text.get(..digits)?.parse().ok()?;
    let rest = text.get(digits..)?;
    if !rest
        .chars()
        .all(|c| c.is_alphabetic() || c == '%' || c == '°')
    {
        return None;
    }
    let upper = rest.to_uppercase().replace('\u{39c}', "µ");
    let scale = SCALES.iter().find(|(name, _)| upper.starts_with(name));
    let value = value * scale.map_or(1.0, |(_, by)| *by);
    value.is_finite().then_some(value)
}

/// Reads a number as it is written on a schematic. KiCad turns it into the one of SPICE in the same way: `M` is mega
/// and `m` milli, a prefix can stand for the decimal point, and a space may be in front of the unit.
///
/// ```
/// use spice_run::number::schematic;
///
/// assert_eq!((schematic("10M"), schematic("10m")), (Some(1e7), Some(0.01)));
/// assert_eq!((schematic("4k7"), schematic("2R2")), (Some(4700.0), Some(2.2)));
/// assert_eq!((schematic("2 mH"), schematic("1,5k")), (Some(0.002), Some(1500.0)));
/// assert_eq!(schematic("BC547"), None);
/// ```
pub fn schematic(text: &str) -> Option<f64> {
    let mut text = text.trim().to_owned();
    if let Some((whole, part)) = text.split_once(',')
        && !whole.is_empty()
        && part.starts_with(|c: char| c.is_ascii_digit())
    {
        text = format!("{whole}.{part}");
    }
    let (number, rest) = text.split_at(digits(&text));
    let rest = rest.trim_start();
    let mut letters = rest.chars();
    let prefix = letters.next();
    let behind = letters.as_str();
    let upper = rest.to_uppercase();
    let is_mega = prefix == Some('M') && !upper.starts_with("MEG") && !upper.starts_with("MIL");
    let prefix = match prefix {
        _ if is_mega => "Meg".to_owned(),
        // The letter of ohms is no prefix.
        Some('R' | 'r') => String::new(),
        Some(c) if behind.starts_with(|c: char| c.is_ascii_digit()) => c.to_string(),
        _ => return parse(&format!("{number}{rest}")),
    };
    let fraction = behind
        .get(..digits(behind))
        .filter(|f| f.chars().all(|c| c.is_ascii_digit()))?;
    let unit = behind.get(fraction.len()..)?;
    if fraction.is_empty() {
        return parse(&format!("{number}{prefix}{unit}"));
    }
    (!number.contains(['.', 'e', 'E']))
        .then(|| parse(&format!("{number}.{fraction}{prefix}{unit}")))?
}

/// A number as a netlist takes it, with up to twelve digits.
///
/// ```
/// assert_eq!(spice_run::number::written(4700.0), "4700");
/// assert_eq!(spice_run::number::written(1e-9), "1e-9");
/// ```
pub fn written(value: f64) -> String {
    let short = format!("{value:.11e}").parse::<f64>().unwrap_or(value);
    let size = short.abs();
    if size == 0.0 || (1e-3..1e6).contains(&size) {
        format!("{}", short + 0.0)
    } else {
        format!("{short:e}")
    }
}

/// How many bytes at the start are a plain number, with an exponent when digits follow the `e`.
fn digits(text: &str) -> usize {
    let bytes = text.as_bytes();
    let run = |from: usize, also: &[u8]| {
        let rest = bytes.iter().skip(from);
        from + rest
            .take_while(|b| b.is_ascii_digit() || also.contains(b))
            .count()
    };
    let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let end = run(start, b".");
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = run(end + 1 + sign, b"");
        if exponent > end + 1 + sign {
            return exponent;
        }
    }
    end
}

/// A number for people, with four digits and an SI prefix in front of the unit: `4.7 kΩ`, `-12.5 mV`.
///
/// ```
/// assert_eq!(spice_run::number::show(0.0125, "V"), "12.5 mV");
/// assert_eq!(spice_run::number::show(1e7, "Hz"), "10 MHz");
/// assert_eq!(spice_run::number::show(0.0, "A"), "0 A");
/// assert_eq!(spice_run::number::show(-1e-27, "A"), "0 A");
/// ```
pub fn show(value: f64, unit: &str) -> String {
    show_to(value, unit, 4)
}

/// As [`show`], with up to `digits` digits, for values that are close to each other.
///
/// ```
/// assert_eq!(spice_run::number::show_to(0.562_512_3, "V", 6), "562.512 mV");
/// ```
pub fn show_to(value: f64, unit: &str, digits: u8) -> String {
    const PREFIXES: [&str; 11] = ["f", "p", "n", "µ", "m", "", "k", "M", "G", "T", "P"];
    if !value.is_finite() {
        return "not a number".to_owned();
    }
    // Nothing that is measured is this small: it is what a calculation leaves of zero.
    if value.abs() < 1e-21 {
        return format!("0 {unit}").trim_end().to_owned();
    }
    if matches!(unit, "dB" | "°" | "%") {
        return format!("{} {unit}", short(value, digits))
            .trim_end()
            .to_owned();
    }
    // A value that rounds up to 1000 takes the next prefix.
    let rounded = (value.abs() * (1.0 + 0.5 * 10f64.powi(1 - i32::from(digits))))
        .log10()
        .div_euclid(3.0);
    let step = rounded.clamp(-5.0, 5.0);
    let prefix = PREFIXES.get((step + 5.0) as usize).copied().unwrap_or("");
    let scaled = value / 10f64.powf(step * 3.0);
    format!("{} {prefix}{unit}", short(scaled, digits))
        .trim_end()
        .to_owned()
}

/// Up to so many significant digits, without zeros at the end.
fn short(value: f64, digits: u8) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let before = value.abs().log10().floor() as i32 + 1;
    let places = (i32::from(digits) - before).clamp(0, 12) as usize;
    let text = format!("{value:.places$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, show};

    #[test]
    fn scale_factors_and_units() {
        for (text, value) in [
            ("1", 1.0),
            ("-2.5E-3", -2.5e-3),
            ("1e3k", 1e6),
            ("10MEGHz", 1e7),
            ("3mV", 3e-3),
            ("2mil", 50.8e-6),
            ("1µF", 1e-6),
            ("1μF", 1e-6),
            ("7uF", 7e-6),
            (" 1k ", 1e3),
            (".5", 0.5),
            ("1Farad", 1e-15),
        ] {
            let read = parse(text).unwrap();
            assert!(
                (read - value).abs() <= value.abs() * 1e-12,
                "{text}: {read}"
            );
        }
        for text in ["", "k", "{x}", "1 2", "4k7", "1e", "-", "nan", "1e999"] {
            // `1e` has a unit that no one uses, which SPICE ignores.
            assert_eq!(parse(text), (text == "1e").then_some(1.0), "{text}");
        }
    }

    #[test]
    fn numbers_for_people() {
        for (value, unit, text) in [
            (999.99, "V", "1 kV"),
            (-4.7e-6, "A", "-4.7 µA"),
            (123_456.0, "Ω", "123.5 kΩ"),
            (1e-20, "A", "0.00001 fA"),
            (-3.0103, "dB", "-3.01 dB"),
            (0.00005, "%", "0.00005 %"),
            (2.0, "", "2"),
            (1e3, "", "1 k"),
        ] {
            assert_eq!(show(value, unit), text);
        }
    }
}
