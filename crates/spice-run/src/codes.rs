//! The codes of the notes of this crate ([`Diagnostic::code`](ecad_model::Diagnostic::code)).

/// The `.control` section of a netlist is not run.
pub const CONTROL: &str = "spice.run.control-section";
/// A netlist has a `.step` that cannot be read.
pub const STEP: &str = "spice.run.step";
/// A netlist has a `.mc` or `.wcase`, which ngspice does not know.
pub const TOLERANCE: &str = "spice.run.tolerance";
/// A netlist has a line with a dot that describes no circuit.
pub const UNKNOWN: &str = "spice.run.unknown-line";
/// An analysis ended before its end, and has the results up to there.
pub const CUT_SHORT: &str = "spice.run.cut-short";
/// ngspice did not take the settings of an analysis and ran its own.
pub const DEFAULTS: &str = "spice.run.defaults";
/// Parts have start values that the analysis does not use.
pub const INITIAL: &str = "spice.run.initial-values";
/// A netlist has models of switches that only the mode for PSpice reads.
pub const SWITCH: &str = "spice.run.switch-model";
/// A changed value that the analysis does not use.
pub const NO_EFFECT: &str = "spice.run.no-effect";
