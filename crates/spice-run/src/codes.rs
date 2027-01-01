//! The codes of the notes of this crate ([`Diagnostic::code`](ecad_model::Diagnostic::code)).

/// The `.control` section of a netlist is not run.
pub const CONTROL: &str = "spice.run.control-section";
/// A netlist has a `.step`, which ngspice does not know.
pub const STEP: &str = "spice.run.step";
/// An analysis ended before its end, and has the results up to there.
pub const CUT_SHORT: &str = "spice.run.cut-short";
