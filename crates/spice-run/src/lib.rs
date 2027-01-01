//! Runs circuits in ngspice and reads what comes out.
//!
//! A [`Deck`](deck::Deck) is a netlist without what could run programs. `engine::Engine` is the ngspice of this computer:
//! the library that comes with KiCad, or the program. It gives a [`Results`] with a [`Plot`](raw::Plot) for each
//! analysis, and [`wave`] answers questions about the signals.
//!
//! ```no_run
//! # #[cfg(not(target_family = "wasm"))]
//! # fn main() -> Result<(), spice_run::Error> {
//! use spice_run::deck::Deck;
//! use spice_run::engine::{Engine, Job};
//! use spice_run::wave::Wave;
//!
//! let netlist = "V1 in 0 SIN(0 1 1k)\nR1 in out 1k\nC1 out 0 100n\n";
//! let deck = Deck::read(netlist, "", &mut |path| std::fs::read(path).ok())?;
//! let job = Job { analyses: vec![".tran 1u 5m".parse()?], ..Job::default() };
//! let results = Engine::Program("ngspice".into()).run(&deck, &job, &|| false)?;
//! let out = Wave::of(&results.runs[0].plots[0], "V(out)")?;
//! println!("{:?}", out.measure(true));
//! # Ok(())
//! # }
//! # #[cfg(target_family = "wasm")]
//! # fn main() {}
//! ```

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod analysis;
pub mod codes;
pub mod deck;
pub mod element;
#[cfg(not(target_family = "wasm"))]
pub mod engine;
pub mod number;
pub mod raw;
pub mod study;
pub mod wave;

use ecad_model::Diagnostic;
use serde::{Deserialize, Serialize};

/// Why a circuit was not simulated, or a question to its results has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A file that the netlist includes is not there.
    Missing(String),
    /// The netlist, or a file that it includes, would run a program.
    Unsafe(String),
    /// An analysis that ngspice does not know, or settings that do not fit it.
    Analysis(String),
    /// A change of a value does not fit the netlist.
    Change(String),
    /// The netlist has a part that ngspice cannot read.
    Circuit(String),
    /// ngspice could not be started.
    Engine(String),
    /// ngspice gave no result. Holds what it said about that.
    Failed(String),
    /// The run took longer than it may.
    TimedOut(std::time::Duration),
    /// The caller stopped the run.
    Stopped,
    /// A result file cannot be read.
    Results(String),
    /// A signal that is not in the results, or an expression that is none.
    Signal(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "{path}, which the netlist includes, cannot be read"),
            Self::TimedOut(limit) => write!(
                f,
                "the simulation was not done after {} s: simulate a shorter time, take longer steps or allow more time",
                limit.as_secs()
            ),
            Self::Stopped => f.write_str("the simulation was stopped"),
            Self::Unsafe(why)
            | Self::Analysis(why)
            | Self::Change(why)
            | Self::Circuit(why)
            | Self::Engine(why)
            | Self::Failed(why)
            | Self::Results(why)
            | Self::Signal(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

/// The results of one `engine::Job`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Results {
    /// Each analysis of each variant, in the order of the job: all analyses of the first variant come first.
    pub runs: Vec<Run>,
}

/// One analysis of one variant of a circuit.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Run {
    /// The place of the variant in the job. 0 when it has none.
    pub variant: usize,
    /// The line that asked for it, such as `.tran 1u 10m`.
    pub analysis: String,
    /// The results, one plot for most analyses. Empty when it failed.
    pub plots: Vec<raw::Plot>,
    /// What the `.meas` lines of the netlist measured, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<(String, f64)>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// What ngspice warned about, and results that are cut short.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Diagnostic>,
}
