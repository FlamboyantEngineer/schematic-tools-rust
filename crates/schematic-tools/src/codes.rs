//! The codes of the notes of this crate ([`Diagnostic::code`](ecad_model::Diagnostic::code)). They stay when
//! the words of a message change. The numbers of pins, names of models and the like that a note is about
//! are in [`Diagnostic::items`](ecad_model::Diagnostic::items).

/// The name of a pin is that of a supply, its type is another.
pub const SUPPLY_TYPE: &str = "symbol.pin.supply-type";
/// A pin called `NC` is not of the type `no_connect`.
pub const NO_CONNECT_TYPE: &str = "symbol.pin.no-connect-type";
/// The name of a pin only repeats its number.
pub const NAME_REPEATS_NUMBER: &str = "symbol.pin.name-repeats-number";
/// A pin looks active low and is not marked so.
pub const ACTIVE_LOW_UNMARKED: &str = "symbol.pin.active-low-unmarked";
/// Every pin of an integrated circuit is passive.
pub const ALL_PASSIVE: &str = "symbol.pin.all-passive";
/// Two pins that are not tied together end at one place.
pub const SAME_PLACE: &str = "symbol.pin.same-place";
/// The layout leaves a pin out, which went where its function puts it.
pub const NOT_IN_LAYOUT: &str = "symbol.layout.pin-added";
/// What was given is the number of one pin and the name of another, and was taken as the number.
pub const AMBIGUOUS_NAME: &str = "symbol.layout.ambiguous-name";
/// A field that the symbol sets itself was given with the others, and not written.
pub const OWN_FIELD: &str = "symbol.field.own";
/// A field was added beside the symbol's own field for the same thing.
pub const FIELD_BESIDE_OWN: &str = "symbol.field.beside-own";
/// The body grew, and pins on its edge moved with it.
pub const BODY_GREW: &str = "symbol.edit.body-grew";
/// Several pins have the number that an edit names, and all of them changed.
pub const SAME_NUMBER: &str = "symbol.edit.same-number";
/// A hidden pin stays where a moved one was.
pub const HIDDEN_STAYS: &str = "symbol.edit.hidden-stays";
/// A hidden pin was to become a power input and is passive.
pub const HIDDEN_POWER: &str = "symbol.edit.hidden-power";
/// The node of a removed pin is open now.
pub const NODE_LEFT_OPEN: &str = "symbol.simulation.node-left-open";
/// The simulation model does not use a pin.
pub const PIN_NOT_SIMULATED: &str = "symbol.simulation.pin-not-used";
/// The bulk of a MOSFET is not connected.
pub const BULK_OPEN: &str = "symbol.simulation.bulk-open";
/// A subcircuit does not have a parameter that was given.
pub const UNKNOWN_PARAMETER: &str = "symbol.simulation.unknown-parameter";
/// A footprint has no pad for a pin.
pub const PIN_WITHOUT_PAD: &str = "symbol.pads.pin-without-pad";
/// A symbol has no pin for a pad.
pub const PAD_WITHOUT_PIN: &str = "symbol.pads.pad-without-pin";
/// Pins of different numbers go to one pad.
pub const PAD_SHARED: &str = "symbol.pads.shared";

/// A model file is encrypted for one simulator.
pub const SPICE_ENCRYPTED: &str = "spice.model.encrypted";
/// A line of a model file does not make sense.
pub const SPICE_SYNTAX: &str = "spice.model.syntax";
/// A file defines a model twice.
pub const SPICE_DEFINED_TWICE: &str = "spice.model.defined-twice";
/// A subcircuit has a node twice, or an instance connects another number of nodes than it has.
pub const SPICE_NODES: &str = "spice.model.nodes";
/// A model uses others that the file does not have.
pub const SPICE_MISSING: &str = "spice.model.missing";
/// A file includes another one that was not read.
pub const SPICE_INCLUDE: &str = "spice.model.include";
/// A value has the character `µ`, or lost it when the file was decoded.
pub const SPICE_MICRO: &str = "spice.model.micro-sign";
/// A file uses syntax of LTspice. A host that simulates there leaves this out.
pub const SPICE_LTSPICE: &str = "spice.model.ltspice";
/// A file has library sections as HSPICE reads them.
pub const SPICE_SECTIONS: &str = "spice.model.sections";
/// A line that can change results is not taken along with a model.
pub const SPICE_LEFT_OUT: &str = "spice.model.left-out";
