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
