//! IBIS files (`.ibs`): the pins of a component and the buffer behind each.
//!
//! IBIS describes input and output buffers for signal integrity, not what a part does, so it
//! is read to understand it and to check a pin table, and is not attached to a symbol.

use serde::{Deserialize, Serialize};

use crate::Error;

/// An IBIS file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ibis {
    /// IBIS version.
    pub version: String,
    /// Components.
    pub components: Vec<IbisComponent>,
    /// Buffer models.
    pub models: Vec<IbisModel>,
    /// Model selectors: the pins that name one can have any of several buffers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selectors: Vec<IbisSelector>,
}

/// A choice of buffers for a pin that software sets up, such as the drive strength.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IbisSelector {
    /// Name.
    pub name: String,
    /// The names of its models, the usual one first.
    pub models: Vec<String>,
}

/// A component of an [`Ibis`] file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IbisComponent {
    /// Name.
    pub name: String,
    /// Manufacturer.
    pub manufacturer: String,
    /// Its pins.
    pub pins: Vec<IbisPin>,
}

/// A pin of an [`IbisComponent`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IbisPin {
    /// Pin number.
    pub number: String,
    /// Signal name.
    pub name: String,
    /// The buffer model or model selector, or `POWER`, `GND` or `NC`. [`Ibis::buffers`] finds the
    /// models.
    pub model: String,
}

/// A buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IbisModel {
    /// Name.
    pub name: String,
    /// `Input`, `Output`, `I/O`, `3-state`, `Open_drain` and the like.
    pub kind: String,
    /// Typical, minimum and maximum supply voltage as written.
    pub voltage: Vec<String>,
    /// Whether the buffer inverts.
    pub inverting: bool,
}

impl Ibis {
    /// Reads an IBIS file.
    ///
    /// # Errors
    /// When the text has no `[IBIS Ver]`.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut out = Self::default();
        let mut section = String::new();
        let mut comment = '|';
        // Lines end at `\n`, `\r\n` or a lone `\r`; the empty ones between do not matter.
        for raw in text.trim_start_matches('\u{feff}').split(['\n', '\r']) {
            let line = raw.split(comment).next().unwrap_or_default().trim();
            if let Some((keyword, rest)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
                section = keyword.to_lowercase().replace('_', " ");
                let value = rest.trim();
                match section.as_str() {
                    "end" => break,
                    "ibis ver" => value.clone_into(&mut out.version),
                    "comment char" => {
                        comment = value.chars().next().unwrap_or(comment);
                    }
                    "component" => out.components.push(IbisComponent {
                        name: value.to_owned(),
                        ..IbisComponent::default()
                    }),
                    "manufacturer" => {
                        if let Some(c) = out.components.last_mut() {
                            value.clone_into(&mut c.manufacturer);
                        }
                    }
                    "model" => out.models.push(IbisModel {
                        name: value.to_owned(),
                        ..IbisModel::default()
                    }),
                    "model selector" => out.selectors.push(IbisSelector {
                        name: value.to_owned(),
                        ..IbisSelector::default()
                    }),
                    "voltage range" => {
                        if let Some(m) = out.models.last_mut() {
                            m.voltage = value.split_whitespace().map(str::to_owned).collect();
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // Leave waveform and clamp tables unread. Only the first columns of pin,
            // selector and model rows describe a buffer.
            let mut words = line.split_whitespace();
            match section.as_str() {
                "pin" => {
                    if let (Some(c), Some(number), Some(name), Some(model)) = (
                        out.components.last_mut(),
                        words.next(),
                        words.next(),
                        words.next(),
                    ) {
                        c.pins.push(IbisPin {
                            number: number.to_owned(),
                            name: name.to_owned(),
                            model: model.to_owned(),
                        });
                    }
                }
                "model selector" => {
                    if let (Some(s), Some(model)) = (out.selectors.last_mut(), words.next()) {
                        s.models.push(model.to_owned());
                    }
                }
                "model" => {
                    if let (Some(m), Some(key), Some(value)) =
                        (out.models.last_mut(), words.next(), words.next())
                    {
                        if key.eq_ignore_ascii_case("Model_type") {
                            value.clone_into(&mut m.kind);
                        } else if key.eq_ignore_ascii_case("Polarity") {
                            m.inverting = value.eq_ignore_ascii_case("Inverting");
                        }
                    }
                }
                _ => {}
            }
        }
        if out.version.is_empty() {
            return Err(Error::Parse("this is not an IBIS file".to_owned()));
        }
        Ok(out)
    }

    /// The buffers a pin can have: its model, or those of its model selector. None for a supply and a
    /// pin that is not connected. IBIS tells names apart by case.
    pub fn buffers(&self, pin: &IbisPin) -> impl Iterator<Item = &IbisModel> {
        let find = |name: &str| self.models.iter().find(|m| m.name == name);
        let (direct, choices) = if matches!(pin.model.as_str(), "POWER" | "GND" | "NC") {
            (None, &[][..])
        } else if let Some(selector) = self.selectors.iter().find(|s| s.name == pin.model) {
            (None, selector.models.as_slice())
        } else {
            (find(&pin.model), &[][..])
        };
        direct
            .into_iter()
            .chain(choices.iter().filter_map(move |name| find(name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pins_and_buffers() {
        let text = "\
[IBIS Ver] 4.2 | version
[Comment char] #_char
[Component] BUF1
[Manufacturer] Example
[Pin] signal_name model_name R_pin L_pin C_pin
1 VCC POWER
2 ~OE IN1 5m 2n NA # enable
[Model] IN1
Model_type Input
Polarity Inverting
[Voltage Range] 3.3V 3.0V 3.6V
[GND Clamp]
-5 -50m NA NA
[End]
";
        let i = Ibis::parse(text).unwrap();
        assert_eq!(i.components[0].name, "BUF1");
        assert_eq!(i.components[0].pins.len(), 2);
        assert_eq!(i.components[0].pins[1].name, "~OE");
        assert_eq!(i.models[0].voltage, ["3.3V", "3.0V", "3.6V"]);
        assert!(i.models[0].inverting);
        assert!(Ibis::parse("hello").is_err());
    }

    #[test]
    fn reads_with_a_byte_order_mark_and_any_line_end() {
        for end in ["\n", "\r\n", "\r"] {
            let lines = [
                "\u{feff}[IBIS Ver] 4.2",
                "[Component] A",
                "[Pin] signal_name model_name",
                "1 VCC POWER",
                "",
            ];
            let i = Ibis::parse(&lines.join(end)).unwrap();
            assert_eq!(i.version, "4.2");
            assert_eq!(i.components[0].pins[0].name, "VCC");
        }
    }
}
