//! The simulation model of a symbol: which model it is and which pin each of its nodes goes to.

use std::collections::BTreeMap;

use ecad_model::schematic::{SimModel, SimNode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::schema::{object, text, texts};
use crate::spice::{Dialect, Library, ModelKind, Severity};
use crate::symbol::SymbolSpec;
use crate::{Error, decode_text};

/// The simulation model a symbol gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Simulation {
    /// Name of the `.subckt` or `.model` in the model file. Empty for a plain element.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// A plain element without a model: `R`, `C` or `L`. Its `value` parameter is its value.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub element: String,
    /// The model file to take the model from, when `text` does not have it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// The SPICE text of the model.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The pin of each model node, by number or name; what is both means the number. An empty pin
    /// leaves the node open. Nodes named like a pin need no entry.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pins: BTreeMap<String, String>,
    /// Parameters for this part, by name. Those of a `.model` are written into it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

/// File name endings of SPICE and IBIS files.
const ENDINGS: [&str; 10] = [
    "lib", "mod", "mdl", "ckt", "cir", "sub", "spi", "spice", "sp", "ibs",
];

/// Whether a file is a simulation model by the ending of its name: SPICE, or IBIS, which
/// [`crate::ibis`] reads.
pub fn is_model_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ending)| ENDINGS.iter().any(|e| e.eq_ignore_ascii_case(ending)))
}

/// JSON Schema of [`Simulation`].
pub fn schema() -> Value {
    let mut out = object(
        &json!({
            "model": text("Name of the .subckt or .model. Leave it out for a plain element."),
            "element": {"type":"string","enum":["R","C","L"],"description":"A plain element without a model; its value goes in params.value."},
            "file": text("Model file to take the model from, with what it needs."),
            "text": text("SPICE text instead of a file."),
            "pins": texts("Pin number or name for each model node, or an empty string to leave a node open. Nodes named like a pin need no entry."),
            "params": texts("Parameter values for this part."),
        }),
        &[],
    );
    out["description"] = json!("SPICE model for KiCad and Altium simulation.");
    out
}

/// Name without case, bars over it and separators.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '+' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Simulation {
    /// Puts the model that is named, with what it needs and no more, from the bytes of its
    /// [`file`](Self::file) into [`text`](Self::text), so that a later change of the file does not
    /// matter. A text that is there already stays, and a plain element takes none.
    ///
    /// # Errors
    /// As [`Library::extract`], or when the file is not SPICE.
    pub fn take_in(&mut self, file: &[u8]) -> Result<(), Error> {
        if self.text.trim().is_empty() && !self.model.is_empty() {
            self.text = Library::parse(&decode_text(file))?.extract(&self.model)?;
        }
        Ok(())
    }

    /// Checks the model against the symbol's pins and makes the model the library writers take,
    /// with what to look at again. Its file holds the model and what it needs, no more.
    ///
    /// # Errors
    /// When the model is not in the text, does not simulate, or a node has no pin.
    pub fn resolve(&self, spec: &SymbolSpec) -> Result<(SimModel, Vec<String>), Error> {
        let mut warnings = Vec::new();
        let mut out = if self.model.is_empty() {
            self.plain_element()?
        } else {
            self.model_of_text(&mut warnings)?
        };
        let nodes = std::mem::take(&mut out.nodes);
        if let Some(unknown) = self
            .pins
            .keys()
            .find(|k| !nodes.iter().any(|n| n.name.eq_ignore_ascii_case(k)))
        {
            let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
            return Err(Error::Invalid(format!(
                "simulation: the model has no node {unknown}; its nodes are {}",
                names.join(", ")
            )));
        }
        let mut mapping = BTreeMap::new();
        for (node, pin) in &self.pins {
            if mapping
                .insert(node.to_ascii_lowercase(), pin.trim())
                .is_some()
            {
                return Err(Error::Invalid(format!(
                    "simulation: node {node} is mapped twice"
                )));
            }
        }
        let mut missing = Vec::new();
        for node in nodes {
            let pin = match mapping.get(&node.name.to_ascii_lowercase()).copied() {
                Some("") => None,
                Some(pin) => Some(find_pin(spec, pin, &mut warnings)?),
                None => {
                    let pin = same_name(spec, &node.name);
                    if pin.is_none() {
                        missing.push(node.name.clone());
                    }
                    pin
                }
            };
            out.nodes.push(SimNode {
                name: node.name,
                pin,
            });
        }
        if !missing.is_empty() {
            return Err(Error::Invalid(format!(
                "simulation: say in `pins` which pin these nodes go to, or \"\" to leave one open: {}",
                missing.join(", ")
            )));
        }
        let connected = connected_pins(&out.nodes)?;
        let open: Vec<String> = spec
            .pins
            .iter()
            .filter(|p| !p.numbers.iter().any(|n| connected.contains_key(n.as_str())))
            .map(|p| format!("{} ({})", p.numbers.join(", "), p.label()))
            .collect();
        if !open.is_empty() {
            warnings.push(format!(
                "simulation: the model does not use these pins: {}",
                open.join("; ")
            ));
        }
        // An element's value goes by its letter, as in KiCad.
        let element = out.name.is_empty().then(|| out.kind.to_lowercase());
        out.params = self
            .params
            .iter()
            .map(|(k, v)| (element.as_ref().unwrap_or(k).clone(), v.clone()))
            .collect();
        if !out.name.is_empty() && out.kind != "SUBCKT" {
            out.params.clear();
        }
        for (k, v) in &out.params {
            let odd = |s: &str| s.is_empty() || s.contains(['"', '\n', '\r', '|', ';']);
            if odd(k) || odd(v) || k.contains([' ', '=']) {
                return Err(Error::Invalid(format!(
                    "simulation: {k}={v} is not a parameter"
                )));
            }
        }
        Ok((out, warnings))
    }

    fn plain_element(&self) -> Result<SimModel, Error> {
        let kind = self.element.to_ascii_uppercase();
        if !matches!(kind.as_str(), "R" | "C" | "L") {
            return Err(Error::Invalid(
                "simulation: name the `model`, or set `element` to R, C or L".to_owned(),
            ));
        }
        if self.params.len() != 1 || !self.params.contains_key("value") {
            return Err(Error::Invalid(format!(
                "simulation: element {kind} takes one parameter, `value`"
            )));
        }
        Ok(SimModel {
            kind,
            nodes: ["+", "-"]
                .map(|n| SimNode {
                    name: n.to_owned(),
                    pin: None,
                })
                .into(),
            ..SimModel::default()
        })
    }

    fn model_of_text(&self, warnings: &mut Vec<String>) -> Result<SimModel, Error> {
        if self.text.trim().is_empty() {
            return Err(Error::Invalid(
                "simulation: give the model's SPICE `text`, or the `file` that has it".to_owned(),
            ));
        }
        let whole = Library::parse(&self.text)?;
        if let Some(r) = whole.encryption_error() {
            return Err(Error::Invalid(format!("simulation: {}", r.message)));
        }
        let same = whole
            .models()
            .iter()
            .filter(|m| m.parent.is_none() && m.name.eq_ignore_ascii_case(&self.model));
        if whole.dialect() == Dialect::Hspice && same.count() > 1 {
            return Err(Error::Invalid(format!(
                "simulation: several `.lib` sections define {}; give only the text of the one \
                 you need",
                self.model
            )));
        }
        // Only what the model needs goes along; mistakes elsewhere in the file do not matter.
        let mut library = Library::parse(&whole.extract(&self.model)?)?;
        // Not every simulator takes a `.model`'s parameters from the part, so they go into it.
        let is_model = |l: &Library| {
            l.model(&self.model)
                .is_some_and(|m| m.kind != ModelKind::Subcircuit)
        };
        if is_model(&library) {
            for (k, v) in &self.params {
                library.set_param(&self.model, k, v)?;
            }
        }
        let mut errors = Vec::new();
        for r in library.check() {
            match r.severity {
                Severity::Error => errors.push(format!("line {}: {}", r.line, r.message)),
                Severity::Warning => warnings.push(format!("simulation: {}", r.message)),
            }
        }
        let micro = |l: &str| !l.trim_start().starts_with('*') && l.contains(['µ', 'μ']);
        if let Some(line) = library.text().lines().find(|l| micro(l))
            && !warnings.iter().any(|w| w.contains('µ'))
        {
            warnings.push(format!(
                "simulation: not every simulator reads µ as micro; write u in: {}",
                line.trim()
            ));
        }
        if !errors.is_empty() {
            return Err(Error::Invalid(format!(
                "simulation: {} does not simulate: {}",
                self.model,
                errors.join("; ")
            )));
        }
        let model = library
            .model(&self.model)
            .ok_or_else(|| Error::Invalid(format!("simulation: no model {}", self.model)))?;
        let (kind, extension) = match &model.kind {
            ModelKind::Subcircuit => ("SUBCKT".to_owned(), "ckt"),
            ModelKind::Model(kind) => (kind.clone(), "mdl"),
        };
        if model.nodes.is_empty() {
            return Err(Error::Invalid(format!(
                "simulation: {} is of type {kind}, which has no pins of its own; wrap it in a \
                 .subckt",
                model.name
            )));
        }
        if model.kind == ModelKind::Subcircuit {
            for k in self.params.keys() {
                if !model.params.iter().any(|(p, _)| p.eq_ignore_ascii_case(k)) {
                    warnings.push(format!("simulation: {} has no parameter {k}", model.name));
                }
            }
        }
        let file: String = model
            .name
            .chars()
            .map(|c| match c {
                c if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') => c,
                _ => '_',
            })
            .collect();
        Ok(SimModel {
            name: model.name.clone(),
            kind,
            description: model.comment.lines().next().unwrap_or_default().to_owned(),
            nodes: model
                .nodes
                .iter()
                .map(|n| SimNode {
                    name: n.clone(),
                    pin: None,
                })
                .collect(),
            params: Vec::new(),
            file: format!("{file}.{extension}"),
            text: library.text().to_owned(),
        })
    }
}

/// Units may share a pin, but two model nodes must not share its number.
pub(crate) fn connected_pins(nodes: &[SimNode]) -> Result<BTreeMap<&str, &str>, Error> {
    let mut connected = BTreeMap::new();
    for node in nodes {
        if let Some(pin) = node.pin.as_deref()
            && let Some(other) = connected.insert(pin, node.name.as_str())
        {
            return Err(Error::Invalid(format!(
                "simulation: nodes {other} and {} both go to pin {pin}",
                node.name
            )));
        }
    }
    Ok(connected)
}

/// The number of the pin given by number or name. On a grid array, one pin's name can be
/// another's number: that is said in `warnings`.
fn find_pin(spec: &SymbolSpec, pin: &str, warnings: &mut Vec<String>) -> Result<String, Error> {
    let numbered = spec.pins.iter().find_map(|p| {
        let number = p.numbers.iter().find(|n| n.trim() == pin)?;
        Some((p, number.clone()))
    });
    if let Some((taken, _)) = &numbered
        && let Some(other) = spec
            .pins
            .iter()
            .find(|p| !std::ptr::eq(*p, *taken) && plain(p.label()) == plain(pin))
    {
        warnings.push(format!(
            "simulation: {pin} was taken as the number of pin {}; for the pin called {pin} write {}",
            taken.label(),
            other.numbers.first().map_or("", |n| n.trim())
        ));
    }
    numbered
        .map(|(_, number)| number)
        .or_else(|| same_name(spec, pin))
        .ok_or_else(|| {
            Error::Invalid(format!(
                "simulation: there is no single pin {pin}; give its number"
            ))
        })
}

/// The first number of the only pin called `name`.
fn same_name(spec: &SymbolSpec, name: &str) -> Option<String> {
    let name = plain(name);
    let mut found = spec
        .pins
        .iter()
        .filter(|p| !name.is_empty() && plain(p.label()) == name);
    let pin = found.next()?;
    found
        .next()
        .is_none()
        .then(|| pin.numbers.first().cloned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"
name = "AMP1"
reference = "U"
pins = [
  { numbers = ["1"], name = "OUT", kind = "output" },
  { numbers = ["2"], name = "GND", kind = "power_input" },
  { numbers = ["3"], name = "IN+", kind = "input" },
  { numbers = ["4"], name = "IN-", kind = "input" },
  { numbers = ["5"], name = "VCC", kind = "power_input" },
  { numbers = ["6"], name = "NC", kind = "no_connect" },
]
[simulation]
model = "amp"
text = """
* An amplifier
.subckt AMP inp inn vcc gnd out temp gain=1k
E1 out gnd inp inn {gain}
.ends
.subckt BROKEN a
"""
[simulation.pins]
inp = "IN+"
inn = "4"
temp = ""
[simulation.params]
gain = "2k"
"#;

    #[test]
    fn connects_nodes_to_pins() {
        let spec = SymbolSpec::from_toml(SPEC).unwrap();
        let s = crate::symbol::build(&spec).unwrap();
        let m = s.symbol.simulation.unwrap();
        let pins: Vec<Option<&str>> = m.nodes.iter().map(|n| n.pin.as_deref()).collect();
        assert_eq!(
            pins,
            [Some("3"), Some("4"), Some("5"), Some("2"), Some("1"), None]
        );
        assert_eq!((m.name.as_str(), m.kind.as_str()), ("AMP", "SUBCKT"));
        assert_eq!(m.file, "AMP.ckt");
        assert_eq!(m.description, "An amplifier");
        assert_eq!(m.params, [("gain".to_owned(), "2k".to_owned())]);
        assert!(!m.text.contains("BROKEN"));
        assert!(
            s.warnings.iter().any(|w| w.contains("6 (NC)")),
            "{:?}",
            s.warnings
        );
    }

    #[test]
    fn writes_parameters_into_a_model_line() {
        let spec = r#"
name = "D1"
pins = [
  { numbers = ["1"], name = "K", kind = "passive" },
  { numbers = ["2"], name = "A", kind = "passive" },
]
[simulation]
model = "DX"
text = ".model DX D(IS=1e-14 RS=5)"
params = { RS = "0.2" }
"#;
        let s = crate::symbol::build(&SymbolSpec::from_toml(spec).unwrap()).unwrap();
        let m = s.symbol.simulation.unwrap();
        assert_eq!(m.text, ".model DX D(IS=1e-14 RS=0.2)\n");
        assert_eq!((m.kind.as_str(), m.file.as_str()), ("D", "DX.mdl"));
        assert_eq!(m.params, []);
        assert_eq!(m.nodes[0].pin.as_deref(), Some("2"));
    }

    #[test]
    fn refuses_a_wrong_mapping() {
        let error = |from: &str, to: &str| {
            let spec = SymbolSpec::from_toml(&SPEC.replace(from, to)).unwrap();
            crate::symbol::build(&spec).unwrap_err().to_string()
        };
        assert!(error("temp = \"\"\n", "").contains("leave one open: temp"));
        assert!(error("inn = \"4\"", "inn = \"3\"").contains("inp and inn both go to pin 3"));
        assert!(error("inn = \"4\"", "inn = \"9\"").contains("no single pin 9"));
        assert!(error("inn = \"4\"", "minus = \"4\"").contains("no node minus"));
        assert!(error("inn = \"4\"", "inn = \"4\"\nINN = \"6\"").contains("mapped twice"));
        assert!(error("model = \"amp\"", "model = \"BROKEN\"").contains("does not simulate"));
        assert!(error("model = \"amp\"", "element = \"R\"").contains("one parameter, `value`"));
    }
}
