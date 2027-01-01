//! Sources and basic elements with their parameters, as KiCad and Altium keep them.
//!
//! An [`Element`] says what a part is in both programs, what its parameters are called there and what they mean.
//! The values are texts: `10k`, `{R}` or an expression.

use serde::Serialize;

use crate::{Error, number};

/// A parameter of an [`Element`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    /// Its name in KiCad's `Sim.Params`.
    pub key: &'static str,
    /// Its name in Altium's model. Empty when Altium has none.
    pub altium: &'static str,
    /// Its name for people.
    pub label: &'static str,
    /// Its unit, empty without one.
    pub unit: &'static str,
    /// The value it has when nobody gives one.
    pub default: &'static str,
    /// When it is written.
    pub written: Written,
    /// What the value is.
    pub value: Value,
}

/// When a [`Parameter`] is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Written {
    /// Always. SPICE reads it by its place, and nothing works without it.
    Always,
    /// When it has a value, or one behind it has: SPICE reads it by its place.
    InPlace,
    /// Only when it has a value.
    Given,
}

/// What the value of a [`Parameter`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Value {
    /// A number, or a `.param` or expression in braces.
    Number,
    /// Pairs of a time and a value, `0 0 1m 5`.
    Pairs,
    /// An expression of voltages and currents, `V(in)*2`.
    Expression,
}

/// How Altium stores an [`Element`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AltiumModel {
    /// The `Kind` of the model.
    pub kind: &'static str,
    /// The `SubKind` of the model.
    pub sub_kind: &'static str,
    /// The `Spice Prefix`.
    pub prefix: &'static str,
    /// The template of the netlist line, with plain bars.
    pub netlist: &'static str,
}

/// A source or basic element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Element {
    /// A name of its own, such as `voltage-sine`.
    pub id: &'static str,
    /// Its name for people.
    pub label: &'static str,
    /// KiCad's `Sim.Device`.
    pub device: &'static str,
    /// KiCad's `Sim.Type`. Empty when the device has only one.
    pub kind: &'static str,
    /// The names of its pins in KiCad's `Sim.Pins`, in the order of the SPICE line.
    pub pins: &'static [&'static str],
    /// The parameters, in the order of the SPICE line.
    pub parameters: &'static [Parameter],
    /// How Altium has it, if it does.
    pub altium: Option<AltiumModel>,
}

const fn at(
    key: &'static str,
    altium: &'static str,
    label: &'static str,
    unit: &'static str,
    default: &'static str,
    written: Written,
) -> Parameter {
    Parameter {
        key,
        altium,
        label,
        unit,
        default,
        written,
        value: Value::Number,
    }
}

const fn needed(
    key: &'static str,
    altium: &'static str,
    label: &'static str,
    unit: &'static str,
    default: &'static str,
) -> Parameter {
    at(key, altium, label, unit, default, Written::Always)
}

const fn placed(
    key: &'static str,
    altium: &'static str,
    label: &'static str,
    unit: &'static str,
) -> Parameter {
    at(key, altium, label, unit, "0", Written::InPlace)
}

const fn given(
    key: &'static str,
    altium: &'static str,
    label: &'static str,
    unit: &'static str,
) -> Parameter {
    at(key, altium, label, unit, "", Written::Given)
}

const fn text(
    key: &'static str,
    altium: &'static str,
    label: &'static str,
    default: &'static str,
    value: Value,
) -> Parameter {
    Parameter {
        value,
        ..needed(key, altium, label, "", default)
    }
}

const SOURCE: &[&str] = &["+", "-"];

/// The sources, once for voltages and once for currents.
macro_rules! sources {
    ($name:ident, $id:literal, $word:literal, $device:literal, $kind:literal, $unit:literal, $letter:literal $(, $port:expr)*) => {
        const $name: &[Element] = &[
            Element {
                id: concat!($id, "-dc"),
                label: concat!("DC ", $word, " source"),
                device: $device,
                kind: "DC",
                pins: SOURCE,
                parameters: &[
                    needed("dc", "Value", "DC value", $unit, "0"),
                    given("ac", "AC Magnitude", "AC magnitude", $unit),
                    given("ph", "AC Phase", "AC phase", "°"),
                    $($port,)*
                ],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "DC Source",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 DC @VALUE ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-sine"),
                label: concat!("Sine ", $word, " source"),
                device: $device,
                kind: "SIN",
                pins: SOURCE,
                parameters: &[
                    needed("dc", "Offset", "DC offset", $unit, "0"),
                    needed("ampl", "Amplitude", "Amplitude", $unit, "1"),
                    needed("f", "Frequency", "Frequency", "Hz", "1k"),
                    placed("td", "Delay", "Delay", "s"),
                    placed("theta", "Damping Factor", "Damping factor", "1/s"),
                    placed("phase", "Phase", "Phase", "°"),
                    given("ac", "AC Magnitude", "AC magnitude", $unit),
                    given("ph", "AC Phase", "AC phase", "°"),
                    $($port,)*
                ],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Sinusoidal",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 ?\"DC MAGNITUDE\"|DC @\"DC MAGNITUDE\"| SIN(@OFFSET @AMPLITUDE @FREQUENCY &DELAY &\"DAMPING FACTOR\" &PHASE) ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-pulse"),
                label: concat!("Pulse ", $word, " source"),
                device: $device,
                kind: "PULSE",
                pins: SOURCE,
                parameters: &[
                    needed("y1", "Initial Value", "Initial value", $unit, "0"),
                    needed("y2", "Pulsed Value", "Pulsed value", $unit, "1"),
                    needed("td", "Time Delay", "Delay", "s", "0"),
                    needed("tr", "Rise Time", "Rise time", "s", "1n"),
                    needed("tf", "Fall Time", "Fall time", "s", "1n"),
                    needed("tw", "Pulse Width", "Pulse width", "s", "500u"),
                    needed("per", "Period", "Period", "s", "1m"),
                    given("np", "", "Number of pulses", ""),
                    given("ac", "AC Magnitude", "AC magnitude", $unit),
                    given("ph", "AC Phase", "AC phase", "°"),
                ],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Pulse",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 ?\"DC MAGNITUDE\"|DC @\"DC MAGNITUDE\"| PULSE(@\"INITIAL VALUE\" @\"PULSED VALUE\" @\"TIME DELAY\" @\"RISE TIME\" @\"FALL TIME\" @\"PULSE WIDTH\" @PERIOD) ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-exponential"),
                label: concat!("Exponential ", $word, " source"),
                device: $device,
                kind: "EXP",
                pins: SOURCE,
                parameters: &[
                    needed("y1", "Initial Value", "Initial value", $unit, "0"),
                    needed("y2", "Pulsed Value", "Pulsed value", $unit, "1"),
                    needed("td1", "Rise Delay Time", "Rise delay", "s", "0"),
                    needed("tau1", "Rise Time Constant", "Rise time constant", "s", "1m"),
                    needed("td2", "Fall Delay Time", "Fall delay", "s", "5m"),
                    needed("tau2", "Fall Time Constant", "Fall time constant", "s", "1m"),
                    given("ac", "AC Magnitude", "AC magnitude", $unit),
                    given("ph", "AC Phase", "AC phase", "°"),
                ],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Exponential",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 ?\"DC MAGNITUDE\"|DC @\"DC MAGNITUDE\"| EXP(@\"INITIAL VALUE\" @\"PULSED VALUE\" @\"RISE DELAY TIME\" @\"RISE TIME CONSTANT\" @\"FALL DELAY TIME\" @\"FALL TIME CONSTANT\") ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-pwl"),
                label: concat!("Piecewise linear ", $word, " source"),
                device: $device,
                kind: "PWL",
                pins: SOURCE,
                parameters: &[text(
                    "pwl",
                    "Time / Value Pairs",
                    "Time and value pairs",
                    "0 0 1m 1",
                    Value::Pairs,
                )],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Piecewise Linear",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 ?\"DC MAGNITUDE\"|DC @\"DC MAGNITUDE\"| PWL(@\"TIME / VALUE PAIRS\") ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-fm"),
                label: concat!("Frequency modulated ", $word, " source"),
                device: $device,
                kind: "SFFM",
                pins: SOURCE,
                parameters: &[
                    needed("vo", "Offset", "Offset", $unit, "0"),
                    needed("va", "Amplitude", "Amplitude", $unit, "1"),
                    needed("fm", "Carrier Frequency", "Carrier frequency", "Hz", "100k"),
                    needed("mdi", "Modulation Index", "Modulation index", "", "5"),
                    needed("fc", "Signal Frequency", "Signal frequency", "Hz", "1k"),
                    placed("phasem", "", "Phase of the modulation", "°"),
                    placed("phasec", "", "Phase of the carrier", "°"),
                    given("ac", "AC Magnitude", "AC magnitude", $unit),
                    given("ph", "AC Phase", "AC phase", "°"),
                ],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Single-Frequency FM",
                    prefix: $device,
                    netlist: "@DESIGNATOR %1 %2 ?\"DC MAGNITUDE\"|DC @\"DC MAGNITUDE\"| SFFM(@OFFSET @AMPLITUDE @\"CARRIER FREQUENCY\" @\"MODULATION INDEX\" @\"SIGNAL FREQUENCY\") ?\"AC MAGNITUDE\"|AC @\"AC MAGNITUDE\" &\"AC PHASE\"|",
                }),
            },
            Element {
                id: concat!($id, "-am"),
                label: concat!("Amplitude modulated ", $word, " source"),
                device: $device,
                kind: "AM",
                pins: SOURCE,
                parameters: &[
                    needed("vo", "", "Offset", $unit, "0"),
                    needed("vmo", "", "Offset of the modulation", $unit, "1"),
                    needed("vma", "", "Amplitude of the modulation", $unit, "0.5"),
                    needed("fm", "", "Modulating frequency", "Hz", "1k"),
                    needed("fc", "", "Carrier frequency", "Hz", "100k"),
                    placed("td", "", "Delay", "s"),
                    placed("phasem", "", "Phase of the modulation", "°"),
                    placed("phasec", "", "Phase of the carrier", "°"),
                ],
                altium: None,
            },
            Element {
                id: concat!($id, "-white-noise"),
                label: concat!("White noise ", $word, " source"),
                device: $device,
                kind: "WHITENOISE",
                pins: SOURCE,
                parameters: &[
                    needed("rms", "", "RMS value", $unit, "1m"),
                    needed("dt", "", "Time step", "s", "1u"),
                ],
                altium: None,
            },
            Element {
                id: concat!($id, "-pink-noise"),
                label: concat!("Pink noise ", $word, " source"),
                device: $device,
                kind: "PINKNOISE",
                pins: SOURCE,
                parameters: &[
                    needed("rms", "", "RMS value", $unit, "1m"),
                    needed("slope", "", "Slope of the 1/f noise", "", "1"),
                    needed("dt", "", "Time step", "s", "1u"),
                ],
                altium: None,
            },
            Element {
                id: concat!($id, "-random-normal"),
                label: concat!("Random ", $word, " source, normal distribution"),
                device: $device,
                kind: "RANDGAUSSIAN",
                pins: SOURCE,
                parameters: &[
                    needed("ts", "", "Time of each value", "s", "1u"),
                    needed("td", "", "Delay", "s", "0"),
                    needed("stddev", "", "Standard deviation", $unit, "1"),
                    needed("mean", "", "Mean", $unit, "0"),
                ],
                altium: None,
            },
            Element {
                id: concat!($id, "-random-uniform"),
                label: concat!("Random ", $word, " source, uniform distribution"),
                device: $device,
                kind: "RANDUNIFORM",
                pins: SOURCE,
                parameters: &[
                    needed("ts", "", "Time of each value", "s", "1u"),
                    needed("td", "", "Delay", "s", "0"),
                    needed("range", "", "Range", $unit, "1"),
                    needed("offset", "", "Offset", $unit, "0"),
                ],
                altium: None,
            },
            Element {
                id: concat!($id, "-equation"),
                label: concat!("Behavioral ", $word, " source"),
                device: $device,
                kind: "=",
                pins: SOURCE,
                parameters: &[text(
                    $letter,
                    "Equation",
                    "Equation",
                    "0",
                    Value::Expression,
                )],
                altium: Some(AltiumModel {
                    kind: $kind,
                    sub_kind: "Equation",
                    prefix: "B",
                    netlist: concat!("@DESIGNATOR %1 %2 ", $device, "=@EQUATION"),
                }),
            },
        ];
    };
}

sources!(
    VOLTAGE,
    "voltage",
    "voltage",
    "V",
    "Voltage Source",
    "V",
    "v",
    // KiCad writes them behind the numbers of a pulse too, where ngspice takes them for the number of pulses.
    given("portnum", "", "RF port number", ""),
    given("z0", "", "RF port impedance", "Ω")
);
sources!(
    CURRENT,
    "current",
    "current",
    "I",
    "Current Source",
    "A",
    "i"
);

const PASSIVE: &[Element] = &[
    Element {
        id: "resistor",
        label: "Resistor",
        device: "R",
        kind: "",
        pins: SOURCE,
        parameters: &[needed("r", "Value", "Resistance", "Ω", "1k")],
        altium: Some(AltiumModel {
            kind: "General",
            sub_kind: "Resistor",
            prefix: "R",
            netlist: "@DESIGNATOR %1 %2 @VALUE",
        }),
    },
    Element {
        id: "resistor-equation",
        label: "Behavioral resistor",
        device: "R",
        kind: "=",
        pins: SOURCE,
        parameters: &[text("r", "", "Resistance", "1k", Value::Expression)],
        altium: None,
    },
    Element {
        id: "potentiometer",
        label: "Potentiometer",
        device: "R",
        kind: "POT",
        pins: &["r0", "wiper", "r1"],
        parameters: &[
            needed("r", "", "Resistance", "Ω", "10k"),
            needed("pos", "", "Wiper position", "", "0.5"),
        ],
        altium: None,
    },
    Element {
        id: "capacitor",
        label: "Capacitor",
        device: "C",
        kind: "",
        pins: SOURCE,
        parameters: &[needed("c", "Value", "Capacitance", "F", "1u")],
        altium: Some(AltiumModel {
            kind: "General",
            sub_kind: "Capacitor",
            prefix: "C",
            netlist: "@DESIGNATOR %1 %2 @VALUE ?\"INITIAL VOLTAGE\"|IC=@\"INITIAL VOLTAGE\"|",
        }),
    },
    Element {
        id: "inductor",
        label: "Inductor",
        device: "L",
        kind: "",
        pins: SOURCE,
        parameters: &[needed("l", "Value", "Inductance", "H", "1u")],
        altium: Some(AltiumModel {
            kind: "General",
            sub_kind: "Inductor",
            prefix: "L",
            netlist: "@DESIGNATOR %1 %2 @VALUE ?\"INITIAL CURRENT\"|IC=@\"INITIAL CURRENT\"|",
        }),
    },
    Element {
        id: "voltage-controlled-voltage",
        label: "Voltage source controlled by a voltage",
        device: "E",
        kind: "",
        pins: &["+", "-", "C+", "C-"],
        parameters: &[needed("gain", "", "Gain", "V/V", "1")],
        altium: None,
    },
    Element {
        id: "voltage-controlled-current",
        label: "Current source controlled by a voltage",
        device: "G",
        kind: "",
        pins: &["+", "-", "C+", "C-"],
        parameters: &[needed("gain", "", "Gain", "A/V", "1m")],
        altium: None,
    },
    Element {
        id: "voltage-controlled-switch",
        label: "Switch controlled by a voltage",
        device: "SW",
        kind: "V",
        pins: &["no+", "no-", "ctrl+", "ctrl-"],
        parameters: &[
            needed("thr", "", "Threshold", "V", "2.5"),
            needed("his", "", "Hysteresis", "V", "0.1"),
            needed("ron", "", "Resistance when on", "Ω", "10m"),
            needed("roff", "", "Resistance when off", "Ω", "1G"),
        ],
        altium: None,
    },
    Element {
        id: "transmission-line",
        label: "Transmission line without losses",
        device: "TLINE",
        kind: "Z0",
        pins: &["1+", "1-", "2+", "2-"],
        parameters: &[
            needed("z0", "", "Impedance", "Ω", "50"),
            needed("td", "", "Delay", "s", "1n"),
        ],
        altium: None,
    },
];

/// Every element.
pub fn all() -> impl Iterator<Item = &'static Element> {
    VOLTAGE.iter().chain(CURRENT).chain(PASSIVE)
}

/// The element with this [`id`](Element::id).
pub fn by_id(id: &str) -> Option<&'static Element> {
    all().find(|e| e.id == id)
}

/// The element of a KiCad symbol with this `Sim.Device` and `Sim.Type`.
pub fn of_kicad(device: &str, kind: &str) -> Option<&'static Element> {
    let (device, kind) = (device.trim(), kind.trim());
    all().find(|e| e.device.eq_ignore_ascii_case(device) && e.kind.eq_ignore_ascii_case(kind))
}

/// The element of an Altium model with this `Kind` and `SubKind`.
pub fn of_altium(kind: &str, sub_kind: &str) -> Option<&'static Element> {
    all().find(|e| {
        e.altium.is_some_and(|a| {
            a.kind.eq_ignore_ascii_case(kind.trim())
                && a.sub_kind.eq_ignore_ascii_case(sub_kind.trim())
        })
    })
}

impl Element {
    /// The parameter by its name in KiCad, in Altium or for people.
    pub fn parameter(&self, name: &str) -> Option<&'static Parameter> {
        let name = name.trim();
        let is = |p: &&Parameter| {
            p.key.eq_ignore_ascii_case(name)
                || (!p.altium.is_empty() && p.altium.eq_ignore_ascii_case(name))
                || p.label.eq_ignore_ascii_case(name)
        };
        self.parameters.iter().find(is)
    }

    /// The values to write, by [`Parameter::key`] and in order: those of `values`, and the defaults of the others that
    /// SPICE needs at their place.
    ///
    /// # Errors
    /// [`Error::Change`] for a parameter that the element does not have, and for a value that is no number, pairs or
    /// expression.
    pub fn complete<'v>(
        &self,
        values: impl IntoIterator<Item = (&'v str, &'v str)>,
    ) -> Result<Vec<(&'static str, String)>, Error> {
        let mut given: Vec<Option<String>> = vec![None; self.parameters.len()];
        for (name, value) in values {
            let place = self.parameter(name).and_then(|p| {
                let place = self.parameters.iter().position(|q| q == p)?;
                given.get_mut(place).map(|slot| (p, slot))
            });
            let (parameter, slot) = place.ok_or_else(|| {
                let names: Vec<&str> = self.parameters.iter().map(|p| p.key).collect();
                Error::Change(format!(
                    "{} has no parameter {name}. It has {}",
                    self.label,
                    names.join(", ")
                ))
            })?;
            let value = value.trim();
            *slot = if value.is_empty() {
                None
            } else {
                parameter.check(value).map_err(Error::Change)?;
                Some(value.to_owned())
            };
        }
        let mut out = Vec::new();
        let mut is_followed = false;
        for (parameter, value) in self.parameters.iter().zip(given).rev() {
            let is_written = match parameter.written {
                Written::Always => true,
                Written::InPlace => value.is_some() || is_followed,
                Written::Given => value.is_some(),
            };
            if is_written {
                let value = value.unwrap_or_else(|| parameter.default.to_owned());
                out.push((parameter.key, value));
                // The number of pulses has a place too; magnitude and phase have words of their own.
                is_followed |= parameter.written == Written::InPlace;
            }
        }
        out.reverse();
        // A phase alone would stand where its magnitude belongs.
        if let Some(phase) = out.iter().position(|(k, _)| *k == "ph")
            && !out.iter().any(|(k, _)| *k == "ac")
        {
            out.insert(phase, ("ac", "0".to_owned()));
        }
        Ok(out)
    }

    /// The fields of a KiCad symbol for these [`complete`](Self::complete) values: `Sim.Device`, `Sim.Type` and
    /// `Sim.Params`. A field to take away has no value. `Sim.Pins` stays with the symbol.
    ///
    /// # Errors
    /// As [`Self::complete`].
    pub fn kicad_fields<'v>(
        &self,
        values: impl IntoIterator<Item = (&'v str, &'v str)>,
    ) -> Result<Vec<(&'static str, Option<String>)>, Error> {
        let values = self.complete(values)?;
        let pairs = values.iter().map(|(key, value)| {
            let is_plain = value
                .chars()
                .all(|c| !c.is_whitespace() && !matches!(c, '"' | '=' | '\\'));
            if is_plain && self.takes_numbers(key) {
                format!("{key}={value}")
            } else {
                format!("{key}=\"{}\"", value.replace('"', ""))
            }
        });
        Ok(vec![
            ("Sim.Device", Some(self.device.to_owned())),
            (
                "Sim.Type",
                (!self.kind.is_empty()).then(|| self.kind.to_owned()),
            ),
            ("Sim.Params", Some(pairs.collect::<Vec<_>>().join(" "))),
        ])
    }

    fn takes_numbers(&self, key: &str) -> bool {
        self.parameter(key)
            .is_some_and(|p| p.value == Value::Number)
    }

    /// The parameters of an Altium model for these [`complete`](Self::complete) values, by Altium's names.
    ///
    /// # Errors
    /// As [`Self::complete`], and [`Error::Change`] for an element or parameter that Altium does not have.
    pub fn altium_parameters<'v>(
        &self,
        values: impl IntoIterator<Item = (&'v str, &'v str)>,
    ) -> Result<Vec<(&'static str, String)>, Error> {
        if self.altium.is_none() {
            return Err(Error::Change(format!(
                "{} is not an element of Altium",
                self.label
            )));
        }
        let named = self.complete(values)?.into_iter().map(|(key, value)| {
            match self.parameter(key).map(|p| p.altium) {
                Some(name) if !name.is_empty() => Ok((name, value)),
                _ => Err(Error::Change(format!(
                    "{} has no parameter {key} in Altium",
                    self.label
                ))),
            }
        });
        named.collect()
    }
}

impl Parameter {
    /// Whether the value fits. The text says what would.
    ///
    /// # Errors
    /// The reason when it does not fit.
    pub fn check(&self, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value.contains(['\n', '\r', '"', '|']) {
            return Err(format!("{} is one line without quotes or bars", self.label));
        }
        let is_name = |t: &str| t.starts_with('{') && t.ends_with('}') && t.len() > 2;
        let fits = match self.value {
            // As the schematic has it: 4k7 and 100 nF are numbers there.
            Value::Number => {
                number::parse(value).is_some()
                    || number::schematic(value).is_some()
                    || is_name(value)
            }
            Value::Expression => !value.is_empty(),
            Value::Pairs => {
                let words: Vec<&str> = value
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|w| !w.is_empty())
                    .collect();
                let times: Vec<f64> = words
                    .iter()
                    .step_by(2)
                    .filter_map(|t| number::parse(t))
                    .collect();
                let rises = times.array_windows::<2>().all(|[a, b]| a < b);
                let all = words
                    .iter()
                    .all(|w| number::parse(w).is_some() || is_name(w));
                !words.is_empty() && words.len().is_multiple_of(2) && all && rises
            }
        };
        if fits {
            return Ok(());
        }
        let wanted = match self.value {
            Value::Number => "a number such as 10k, or a parameter in braces such as {R}",
            Value::Expression => "an expression such as V(in)*2",
            Value::Pairs => "pairs of a time and a value with rising times, such as 0 0 1m 5",
        };
        Err(format!("{} is {wanted}, not {value:?}", self.label))
    }
}

/// The values of a `Sim.Params` field: `dc=0 ampl=1 pwl="0 0 1m 1"`.
pub fn read_params(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some((key, after)) = rest.split_once('=') {
        // A word without a value stands alone.
        let key = key.split_whitespace().next_back().unwrap_or_default();
        let after = after.trim_start();
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if !key.is_empty() {
            out.push((key.to_owned(), value.to_owned()));
        }
        rest = next.trim_start();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(id: &str, values: &[(&str, &str)]) -> Result<String, String> {
        let element = by_id(id).unwrap();
        let fields = element
            .kicad_fields(values.iter().copied())
            .map_err(|e| e.to_string())?;
        Ok(fields[2].1.clone().unwrap())
    }

    #[test]
    fn every_element_is_one_of_a_kind_and_has_good_defaults() {
        let mut ids = std::collections::BTreeSet::new();
        for element in all() {
            assert!(ids.insert(element.id), "{}", element.id);
            assert_eq!(of_kicad(element.device, element.kind), Some(element));
            if let Some(a) = element.altium {
                assert_eq!(of_altium(a.kind, a.sub_kind), Some(element));
            }
            for p in element.parameters {
                assert!(p.default.is_empty() || p.check(p.default).is_ok(), "{p:?}");
            }
        }
    }

    #[test]
    fn what_spice_reads_by_its_place_is_filled_up() {
        assert_eq!(
            params("voltage-pulse", &[("y2", "5")]).unwrap(),
            "y1=0 y2=5 td=0 tr=1n tf=1n tw=500u per=1m"
        );
        assert_eq!(
            params("voltage-sine", &[("Phase", "90"), ("frequency", "10k")]).unwrap(),
            "dc=0 ampl=1 f=10k td=0 theta=0 phase=90"
        );
        assert_eq!(
            params("current-sine", &[("td", ""), ("ph", "45")]).unwrap(),
            "dc=0 ampl=1 f=1k ac=0 ph=45"
        );
        assert_eq!(
            params("voltage-pwl", &[("pwl", "0 0 1m {V}")]).unwrap(),
            "pwl=\"0 0 1m {V}\""
        );
        assert_eq!(
            params("voltage-equation", &[("v", "V(a)*2")]).unwrap(),
            "v=\"V(a)*2\""
        );
        assert_eq!(params("resistor", &[("r", "{R1}")]).unwrap(), "r={R1}");
        assert_eq!(
            params("voltage-dc", &[("portnum", "1"), ("z0", "50")]).unwrap(),
            "dc=0 portnum=1 z0=50"
        );
        assert!(params("current-dc", &[("portnum", "1")]).is_err());
        assert_eq!(params("resistor", &[("r", "4k7")]).unwrap(), "r=4k7");
    }

    #[test]
    fn values_that_do_not_fit_name_the_parameter() {
        for (id, key, value, says) in [
            ("resistor", "r", "ten", "Resistance"),
            ("resistor", "c", "1", "no parameter c"),
            ("voltage-pwl", "pwl", "0 0 1m", "pairs"),
            ("voltage-pwl", "pwl", "1m 0 0 1", "rising"),
            ("voltage-equation", "v", "a\nb", "one line"),
        ] {
            let why = params(id, &[(key, value)]).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
    }

    #[test]
    fn params_are_read_back() {
        let read = read_params("dc=0 ampl = 1 pwl=\"0 0 1m 1\" last");
        let read: Vec<(&str, &str)> = read.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(read, [("dc", "0"), ("ampl", "1"), ("pwl", "0 0 1m 1")]);
        assert_eq!(read_params("no values"), Vec::new());
    }

    #[test]
    fn altium_has_its_own_names() {
        let sine = of_altium("voltage source", "SINUSOIDAL").unwrap();
        let got = sine.altium_parameters([("ampl", "2")]).unwrap();
        assert_eq!(got[1], ("Amplitude", "2".to_owned()));
        let noise = by_id("voltage-white-noise").unwrap();
        assert!(noise.altium_parameters([]).is_err());
    }
}
