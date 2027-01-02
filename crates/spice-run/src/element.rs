//! Sources and basic elements with their parameters, as KiCad and Altium keep them.
//!
//! An [`Element`] says what a part is in both programs, what its parameters are called there and what they mean.
//! The values are texts: `10k`, `{R}` or an expression.

use ecad_model::schematic::{simulation_pairs, write_simulation_word};
use serde::Serialize;

use crate::analysis::words;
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
    /// `on` or `off`.
    State,
    /// The name of a voltage source, whose current is measured.
    Source,
}

/// How KiCad gets the values of an [`Element`] into a line that ngspice reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Each as `key=value`.
    Pairs,
    /// The main value with all others behind it in one text, `c="1u ic=5"`. KiCad writes `c=1u ic=5` as it is, without
    /// its letter in front of a name such as `U1`.
    Behind,
    /// `r="R='V(a)*1k'"`. KiCad writes the text as it is, and ngspice wants the letter and the quotes.
    Formula,
    /// A formula of the time.
    Timed,
    /// A formula of a current.
    OfCurrent,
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

pub(crate) const CURRENT_SWITCH: &str = "current-controlled-switch";
const TIMED_SWITCH: &str = "timed-switch";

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
        parameters: &[
            needed("c", "Value", "Capacitance", "F", "1u"),
            given("ic", "Initial Voltage", "Initial voltage", "V"),
        ],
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
        parameters: &[
            needed("l", "Value", "Inductance", "H", "1u"),
            given("ic", "Initial Current", "Initial current", "A"),
        ],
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
            Parameter {
                value: Value::State,
                ..given("ic", "", "Initial state", "")
            },
        ],
        altium: None,
    },
    Element {
        id: CURRENT_SWITCH,
        label: "Switch controlled by a current",
        device: "R",
        kind: "=",
        pins: SOURCE,
        parameters: &[
            text("source", "", "Measured in source", "", Value::Source),
            needed("thr", "", "On above", "A", "10m"),
            needed("ron", "", "Resistance when on", "Ω", "10m"),
            needed("roff", "", "Resistance when off", "Ω", "1G"),
        ],
        altium: None,
    },
    Element {
        id: TIMED_SWITCH,
        label: "Switch that changes at a time",
        device: "R",
        kind: "=",
        pins: SOURCE,
        parameters: &[
            needed("time", "", "Changes at", "s", "1m"),
            given("back", "", "Changes back at", "s"),
            needed("before", "", "Resistance before", "Ω", "1G"),
            needed("after", "", "Resistance after", "Ω", "10m"),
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

/// The element of a KiCad symbol with this `Sim.Device` and `Sim.Type`. [`read_kicad`] knows more of them: some switches
/// are resistors with a formula.
pub fn of_kicad(device: &str, kind: &str) -> Option<&'static Element> {
    let (device, kind) = (device.trim(), kind.trim());
    all().find(|e| e.device.eq_ignore_ascii_case(device) && e.kind.eq_ignore_ascii_case(kind))
}

/// What the fields `Sim.Device`, `Sim.Type` and `Sim.Params` of a KiCad symbol say: the element, if it is one, and its
/// parameters by [`Parameter::key`], with those that the element does not know under their own names.
///
/// ```
/// let (element, values) = spice_run::element::read_kicad("C", "", "c=\"1u ic=5\"");
/// assert_eq!(element.map(|e| e.id), Some("capacitor"));
/// assert_eq!(values[1], ("ic".to_owned(), "5".to_owned()));
/// ```
pub fn read_kicad(
    device: &str,
    kind: &str,
    params: &str,
) -> (Option<&'static Element>, Vec<(String, String)>) {
    let params = read_params(params);
    let Some(element) = of_kicad(device, kind) else {
        return (None, params);
    };
    let main = element.parameters.first().map_or("", |p| p.key);
    let is_main = |key: &str| key.eq_ignore_ascii_case(main);
    match element.form() {
        Form::Behind => {
            let all = params.into_iter().flat_map(|(key, value)| {
                if is_main(&key) {
                    return element.read_value(&value);
                }
                vec![(element.own_key(&key), value)]
            });
            (Some(element), all.collect())
        }
        Form::Formula => {
            let formula = params.iter().find(|(key, _)| is_main(key));
            let formula = formula.map_or("", |(_, value)| of_formula(value));
            let switch = read_timed(formula).map(|v| (TIMED_SWITCH, v));
            let switch =
                switch.or_else(|| read_current_switch(formula).map(|v| (CURRENT_SWITCH, v)));
            // A separate parameter called "back", for instance, must not change the formula.
            let others = params.iter().filter(|(key, _)| !is_main(key));
            if let Some((id, values)) = switch
                && let Some(inferred) = by_id(id)
                && others
                    .clone()
                    .all(|(key, _)| inferred.parameter(key).is_none())
            {
                let values = values
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v.to_owned()));
                return (Some(inferred), values.chain(others.cloned()).collect());
            }
            let all = params.iter().map(|(key, value)| {
                let value = if is_main(key) { formula } else { value };
                (element.own_key(key), value.to_owned())
            });
            (Some(element), all.collect())
        }
        _ => {
            let all = params.into_iter().map(|(k, v)| (element.own_key(&k), v));
            (Some(element), all.collect())
        }
    }
}

/// The formula in `R='V(a)*1k'`. A text without the letter and the quotes is one already.
fn of_formula(text: &str) -> &str {
    let text = text.trim();
    let inner = text.strip_prefix(['R', 'r']).and_then(|rest| {
        let rest = rest.trim_start().strip_prefix('=')?.trim();
        rest.strip_prefix('\'')?.strip_suffix('\'')
    });
    inner.unwrap_or(text).trim()
}

/// The time in `time < 1m`.
fn until(text: &str) -> Option<&str> {
    let behind = text.trim_start().strip_prefix("time")?.trim_start();
    Some(behind.strip_prefix('<')?.trim())
}

/// The values of a switch that changes at a time: `time < 1m ? 1G : 10m`, or `time < 1m ? 1G : time < 2m ? 10m : 1G`.
fn read_timed(formula: &str) -> Option<Vec<(&'static str, &str)>> {
    let (first, rest) = formula.split_once('?')?;
    let time = until(first)?;
    let (before, rest) = rest.split_once(':')?;
    let mut out = vec![("time", time)];
    let after = match rest.split_once('?') {
        Some((second, rest)) => {
            let (after, last) = rest.split_once(':')?;
            if last.trim() != before.trim() {
                return None;
            }
            out.push(("back", until(second)?));
            after
        }
        None => rest,
    };
    out.extend([("before", before.trim()), ("after", after.trim())]);
    out.iter().all(|(_, v)| is_number(v)).then_some(out)
}

/// The values of a switch that a current controls: `i(V1) > 10m ? 10m : 1G`.
fn read_current_switch(formula: &str) -> Option<Vec<(&'static str, &str)>> {
    let (condition, rest) = formula.split_once('?')?;
    let (current, threshold) = condition.split_once('>')?;
    let source = current.trim().strip_prefix(['i', 'I'])?.trim_start();
    let source = source.strip_prefix('(')?.strip_suffix(')')?.trim();
    let (on, off) = rest.split_once(':')?;
    let values = [threshold.trim(), on.trim(), off.trim()];
    let is_one = is_source_name(source) && values.iter().all(|v| is_number(v));
    let [thr, ron, roff] = values;
    is_one.then(|| {
        vec![
            ("source", source),
            ("thr", thr),
            ("ron", ron),
            ("roff", roff),
        ]
    })
}

/// A number as SPICE or a schematic has it, or a `.param` or expression in braces.
fn is_number(text: &str) -> bool {
    let is_within = |open, close| text.starts_with(open) && text.ends_with(close);
    let is_name = text.len() > 2 && (is_within('{', '}') || is_within('\'', '\''));
    is_name || number::parse(text).is_some() || number::schematic(text).is_some()
}

fn is_source_name(text: &str) -> bool {
    let is_fine = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '/');
    text.starts_with(char::is_alphabetic) && text.chars().all(is_fine)
}

/// A number for a text that KiCad gives to ngspice as it is, where `10M` would be a hundredth and a space an end.
fn spice(text: &str) -> String {
    let Some(value) = number::schematic(text) else {
        return text.to_owned();
    };
    let short: String = text.split_whitespace().collect();
    if number::parse(&short) == Some(value) {
        short
    } else {
        number::written(value)
    }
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
                if value.is_none() && parameter.value == Value::Source {
                    return Err(Error::Change(format!(
                        "{} needs {}: name the voltage source that measures the current",
                        self.label, parameter.key
                    )));
                }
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

    fn form(&self) -> Form {
        match self.id {
            "resistor" | "capacitor" | "inductor" => Form::Behind,
            "resistor-equation" => Form::Formula,
            TIMED_SWITCH => Form::Timed,
            CURRENT_SWITCH => Form::OfCurrent,
            _ => Form::Pairs,
        }
    }

    /// The name of a parameter in [`Self::parameters`], or as it is when the element does not know it.
    fn own_key(&self, name: &str) -> String {
        self.parameter(name).map_or(name, |p| p.key).to_owned()
    }

    /// The parameters in the value of a resistor, capacitor or inductor, which can have others behind it: `1u ic=5`.
    pub fn read_value(&self, text: &str) -> Vec<(String, String)> {
        let Some(main) = self.parameters.first() else {
            return Vec::new();
        };
        let text = text.trim();
        let mut from = 0;
        let mut last = 0;
        let mut end = text.len();
        for word in words(text) {
            let Some(at) = text.get(from..).and_then(|t| t.find(word)) else {
                break;
            };
            let at = from + at;
            if !word.starts_with(['{', '\'']) && word.contains('=') {
                // The name can stand alone in front of `= 5`.
                end = if word.starts_with('=') { last } else { at };
                break;
            }
            last = at;
            from = at + word.len();
        }
        let (value, others) = text.split_at_checked(end).unwrap_or((text, ""));
        let others = read_params(others).into_iter();
        std::iter::once((main.key.to_owned(), value.trim().to_owned()))
            .filter(|(_, value)| !value.is_empty())
            .chain(others.map(|(k, v)| (self.own_key(&k), v)))
            .collect()
    }

    /// The value of a resistor, capacitor or inductor with its other parameters behind it, as [`Self::read_value`] takes
    /// it. `None` for other elements, and for [`complete`](Self::complete) values that do not fit.
    pub fn value_text<'v>(
        &self,
        values: impl IntoIterator<Item = (&'v str, &'v str)>,
        others: &[(String, String)],
    ) -> Option<String> {
        let values = self.complete(values).ok()?;
        (self.form() == Form::Behind).then(|| behind(&values, others))
    }

    /// The fields of a KiCad symbol for these [`complete`](Self::complete) values: `Sim.Device`, `Sim.Type` and
    /// `Sim.Params`. `others` are parameters that the element does not know and has beside them. A field to take away has
    /// no value. `Sim.Pins` stays with the symbol.
    ///
    /// # Errors
    /// As [`Self::complete`].
    pub fn kicad_fields<'v>(
        &self,
        values: impl IntoIterator<Item = (&'v str, &'v str)>,
        others: &[(String, String)],
    ) -> Result<Vec<(&'static str, Option<String>)>, Error> {
        let values = self.complete(values)?;
        let of = |key: &str| {
            let found = values.iter().find(|(k, _)| *k == key);
            found.map(|(_, v)| spice(v))
        };
        let needed = |key: &str| of(key).unwrap_or_default();
        let formula = |text: String| {
            if text.contains('\'') {
                return Err(Error::Change(format!("{} has no quotes", self.label)));
            }
            Ok(vec![("r", format!("R='{text}'"))])
        };
        let is_behind = self.form() == Form::Behind && values.len() + others.len() > 1;
        let values = match self.form() {
            Form::Behind if is_behind => {
                let main = self.parameters.first().map_or("", |p| p.key);
                vec![(main, behind(&values, others))]
            }
            Form::Behind | Form::Pairs => values,
            Form::Formula => {
                let text = values.first().map_or("", |(_, value)| of_formula(value));
                formula(text.to_owned())?
            }
            Form::Timed => {
                let (time, before, after) = (needed("time"), needed("before"), needed("after"));
                let later = match of("back") {
                    Some(back) => {
                        let times = (number::parse(&time), number::parse(&back));
                        if matches!(times, (Some(first), Some(second)) if second <= first) {
                            return Err(Error::Change(format!(
                                "the switch changes at {time} first, and back at a later time than {back}"
                            )));
                        }
                        format!("time < {back} ? {after} : {before}")
                    }
                    None => after,
                };
                formula(format!("time < {time} ? {before} : {later}"))?
            }
            Form::OfCurrent => {
                let source = values.iter().find(|(k, _)| *k == "source");
                let source = source.map_or("", |(_, v)| v.as_str());
                // KiCad puts the letter in front of a source that is called `U1`.
                let letter = if source.starts_with(['v', 'V']) {
                    ""
                } else {
                    "V"
                };
                let (thr, ron, roff) = (needed("thr"), needed("ron"), needed("roff"));
                formula(format!("i({letter}{source}) > {thr} ? {ron} : {roff}"))?
            }
        };
        Ok(self.fields(&values, if is_behind { &[] } else { others }))
    }

    fn fields(
        &self,
        values: &[(&'static str, String)],
        others: &[(String, String)],
    ) -> Vec<(&'static str, Option<String>)> {
        let values = values.iter().map(|(k, v)| (*k, v));
        let others = others.iter().map(|(k, v)| (k.as_str(), v));
        let mut pairs = String::new();
        for (key, value) in values.chain(others) {
            if !pairs.is_empty() {
                pairs.push(' ');
            }
            write_simulation_word(&mut pairs, key, false);
            pairs.push('=');
            let quote = self.takes_text(key) || value.contains(['\\', '\'']);
            write_simulation_word(&mut pairs, value, quote);
        }
        vec![
            ("Sim.Device", Some(self.device.to_owned())),
            (
                "Sim.Type",
                (!self.kind.is_empty()).then(|| self.kind.to_owned()),
            ),
            ("Sim.Params", Some(pairs)),
        ]
    }

    fn takes_text(&self, key: &str) -> bool {
        self.parameter(key)
            .is_some_and(|p| matches!(p.value, Value::Pairs | Value::Expression))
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
        let fits = match self.value {
            // As the schematic has it: 4k7 and 100 nF are numbers there.
            Value::Number => is_number(value),
            Value::Expression => !value.is_empty(),
            Value::State => ["on", "off"]
                .iter()
                .any(|state| value.eq_ignore_ascii_case(state)),
            Value::Source => is_source_name(value),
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
                    .all(|w| number::parse(w).is_some() || w.starts_with('{') && is_number(w));
                !words.is_empty() && words.len().is_multiple_of(2) && all && rises
            }
        };
        if fits {
            return Ok(());
        }
        let wanted = match self.value {
            Value::Number => "a number such as 10k, or a parameter in braces such as {R}",
            Value::Expression => "an expression such as V(in)*2",
            Value::State => "on or off",
            Value::Source => "the name of a voltage source such as V1",
            Value::Pairs => "pairs of a time and a value with rising times, such as 0 0 1m 5",
        };
        Err(format!("{} is {wanted}, not {value:?}", self.label))
    }
}

/// The first value as a netlist has it, with the others as `name=value` behind it.
fn behind(values: &[(&'static str, String)], others: &[(String, String)]) -> String {
    let mut values = values.iter();
    let mut out = values.next().map_or_else(String::new, |(_, v)| spice(v));
    let others = others.iter().map(|(k, v)| (k.as_str(), v));
    for (key, value) in values.map(|(k, v)| (*k, v)).chain(others) {
        out.extend([" ", key, "=", &spice(value)]);
    }
    out
}

/// The values of a `Sim.Params` field: `dc=0 ampl=1 pwl="0 0 1m 1"`.
pub fn read_params(text: &str) -> Vec<(String, String)> {
    let mut pairs = simulation_pairs(text);
    pairs.retain(|(key, _)| !key.is_empty());
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(id: &str, values: &[(&str, &str)]) -> Result<String, String> {
        let element = by_id(id).unwrap();
        let fields = element
            .kicad_fields(values.iter().copied(), &[])
            .map_err(|e| e.to_string())?;
        Ok(fields[2].1.clone().unwrap())
    }

    #[test]
    fn every_element_is_one_of_a_kind_and_has_good_defaults() {
        let mut ids = std::collections::BTreeSet::new();
        for element in all() {
            assert!(ids.insert(element.id), "{}", element.id);
            // Only a source whose current is measured has to be named.
            let sources = element
                .parameters
                .iter()
                .filter(|p| p.value == Value::Source);
            let sources: Vec<_> = sources.map(|p| (p.key, "V1")).collect();
            assert_eq!(element.complete([]).is_ok(), sources.is_empty());
            let given = || sources.iter().copied();
            // The fields say what they were made from.
            let fields = element.kicad_fields(given(), &[]).unwrap();
            let text = |i: usize| fields[i].1.as_deref().unwrap_or_default();
            let (read, values) = read_kicad(text(0), text(1), text(2));
            assert_eq!(read, Some(element));
            let values = values.iter().map(|(k, v)| (k.as_str(), v.as_str()));
            assert_eq!(element.complete(values), element.complete(given()));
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
        let read = read_params(r#"dc=0 ampl = 1 pwl="0 0 1m 1" "a=b"="out \"A\"" last"#);
        let expected = [
            ("dc", "0"),
            ("ampl", "1"),
            ("pwl", "0 0 1m 1"),
            ("a=b", "out \"A\""),
        ];
        assert_eq!(read, expected.map(|(k, v)| (k.to_owned(), v.to_owned())));
        assert_eq!(read_params("=3 no values"), Vec::new());
    }

    #[test]
    fn unknown_parameters_keep_quotes_and_backslashes_through_an_edit() {
        let others = [("a=b".to_owned(), "out \"A\"\\".to_owned())];
        let source = by_id("voltage-dc").unwrap();
        let fields = source.kicad_fields([("dc", "3")], &others).unwrap();
        let params = read_params(fields[2].1.as_deref().unwrap());
        assert_eq!(params[1..], others);
    }

    #[test]
    fn altium_has_its_own_names() {
        let sine = of_altium("voltage source", "SINUSOIDAL").unwrap();
        let got = sine.altium_parameters([("ampl", "2")]).unwrap();
        assert_eq!(got[1], ("Amplitude", "2".to_owned()));
        let noise = by_id("voltage-white-noise").unwrap();
        assert!(noise.altium_parameters([]).is_err());
    }

    fn read(device: &str, kind: &str, text: &str) -> (&'static str, String) {
        let (element, values) = read_kicad(device, kind, text);
        let values = values.iter().map(|(k, v)| format!("{k}={v}"));
        (
            element.map_or("", |e| e.id),
            values.collect::<Vec<_>>().join("; "),
        )
    }

    #[test]
    fn start_values_stand_behind_the_value() {
        for (values, text) in [
            (&[("c", "1u")][..], "c=1u"),
            (&[("c", "1u"), ("ic", "5")], "c=\"1u ic=5\""),
            // ngspice reads this text itself: 10M would be a hundredth, and a space the end of the value.
            (
                &[("c", "4n7"), ("Initial voltage", "-2.5 V")],
                "c=\"4.7e-9 ic=-2.5V\"",
            ),
            (&[("c", "100 nF"), ("ic", "{V0}")], "c=\"100nF ic={V0}\""),
        ] {
            assert_eq!(params("capacitor", values).unwrap(), text);
        }
        let coil = by_id("inductor").unwrap();
        let others = [("m".to_owned(), "2".to_owned())];
        let fields = coil.kicad_fields([("l", "1m"), ("ic", "2")], &others);
        assert_eq!(fields.unwrap()[2].1.as_deref(), Some("l=\"1m ic=2 m=2\""));
        let text = coil.value_text([("l", "1m"), ("ic", "2")], &[]);
        assert_eq!(text.as_deref(), Some("1m ic=2"));
        assert_eq!(by_id("voltage-dc").unwrap().value_text([], &[]), None);
        assert!(params("capacitor", &[("ic", "soon")]).is_err());

        for text in ["c=\"1u ic=5\"", "c=1u ic=5", "c=1u IC=5", "c=\"1u ic = 5\""] {
            let wanted = ("capacitor", "c=1u; ic=5".to_owned());
            assert_eq!(read("C", "", text), wanted, "{text}");
        }
        assert_eq!(
            read("L", "", "l=\"{a = 1} ic=2 m=2\"").1,
            "l={a = 1}; ic=2; m=2"
        );
        assert_eq!(read("C", "", "c=\"100 nF\"").1, "c=100 nF");
        assert_eq!(read("D", "", "ic=0.6"), ("", "ic=0.6".to_owned()));
    }

    #[test]
    fn switches_that_are_formulas() {
        let once = "r=\"R='time < 2m ? 1G : 10m'\"";
        assert_eq!(params("timed-switch", &[("time", "2m")]).unwrap(), once);
        let twice = params(
            "timed-switch",
            &[("time", "{T}"), ("back", "3m"), ("before", "4k7")],
        )
        .unwrap();
        assert_eq!(
            twice,
            "r=\"R='time < {T} ? 4.7e3 : time < 3m ? 10m : 4.7e3'\"".replace("4.7e3", "4700")
        );
        assert_eq!(
            read("R", "=", &twice),
            (
                "timed-switch",
                "time={T}; back=3m; before=4700; after=10m".to_owned()
            )
        );
        for wrong in [
            [("time", "2m"), ("back", "1m")],
            [("time", ""), ("after", "x")],
        ] {
            assert!(params("timed-switch", &wrong).is_err(), "{wrong:?}");
        }

        let relay = params(
            "current-controlled-switch",
            &[("source", "U3"), ("thr", "50m")],
        );
        let relay = relay.unwrap();
        assert_eq!(relay, "r=\"R='i(VU3) > 50m ? 10m : 1G'\"");
        assert_eq!(
            read("R", "=", &relay),
            (
                "current-controlled-switch",
                "source=VU3; thr=50m; ron=10m; roff=1G".to_owned()
            )
        );
        assert!(params("current-controlled-switch", &[("source", "V 1")]).is_err());

        let state = params("voltage-controlled-switch", &[("ic", "on")]).unwrap();
        assert!(state.ends_with("roff=1G ic=on"), "{state}");
        assert!(params("voltage-controlled-switch", &[("ic", "1")]).is_err());
    }

    #[test]
    fn switches_keep_other_parameters_of_the_resistor() {
        for (formula, extra, id) in [
            ("time < 1m ? 1G : 10m", "temp=40", TIMED_SWITCH),
            ("i(V1) > 50m ? 10m : 1G", "temp=40", CURRENT_SWITCH),
            ("time < 1m ? 1G : 10m", "BACK=2m", "resistor-equation"),
        ] {
            let text = format!("r=\"R='{formula}'\" {extra}");
            let (element, values) = read_kicad("R", "=", &text);
            let element = element.unwrap();
            assert_eq!(element.id, id);
            let (known, others): (Vec<_>, Vec<_>) = values
                .into_iter()
                .partition(|(key, _)| element.parameter(key).is_some());
            let pairs = known.iter().map(|(k, v)| (k.as_str(), v.as_str()));
            let fields = element.kicad_fields(pairs, &others).unwrap();
            assert_eq!(fields[2].1.as_deref(), Some(text.as_str()));
        }
    }

    #[test]
    fn a_resistance_can_be_a_formula() {
        let written = params("resistor-equation", &[("r", "V(a)*1k + 1")]).unwrap();
        assert_eq!(written, "r=\"R='V(a)*1k + 1'\"");
        for text in [&written, "r=\"V(a)*1k + 1\"", "r=\"r = 'V(a)*1k + 1'\""] {
            let wanted = ("resistor-equation", "r=V(a)*1k + 1".to_owned());
            assert_eq!(read("R", "=", text), wanted, "{text}");
        }
        // Like a switch, but none.
        for formula in [
            "time < 1m ? V(a) : 1k",
            "time < 1m ? 1k : time < 2m ? 1 : 2",
            "i(V1) > 1 ? V(a) : 1",
            "temper > 1 ? 1 : 2",
        ] {
            let text = params("resistor-equation", &[("r", formula)]).unwrap();
            let wanted = ("resistor-equation", format!("r={formula}"));
            assert_eq!(read("R", "=", &text), wanted);
        }
        assert!(params("resistor-equation", &[("r", "a'b")]).is_err());
    }
}
