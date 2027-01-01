//! Running ngspice, in a program of its own so that a crash or an endless run harms nothing else.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ecad_model::Diagnostic;

use crate::analysis::{Analysis, Kind};
use crate::deck::{Change, Compatibility, Deck, Probes};
use crate::{Error, Results, Run, codes, raw};

/// The file with the commands, in the folder that the worker is started in. See [`Engine::Library`].
pub const SCRIPT: &str = "commands.txt";
/// How often a run is looked at.
const LOOK: Duration = Duration::from_millis(20);
/// The most variants of one job.
const MOST_VARIANTS: usize = 200;
/// The largest result file that is read.
const LARGEST: u64 = 1 << 29;
/// How much of what ngspice says is kept.
const SAID: u64 = 4 << 20;
/// Stands in the output before each analysis.
const MARK: &str = "##run";

/// The ngspice that runs the circuits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// The program `ngspice`, by its path or by a name that the system finds.
    Program(PathBuf),
    /// The shared library of ngspice, which KiCad brings along, in a worker program.
    Library {
        /// The library: `ngspice.dll`, `libngspice.so.0` or `libngspice.0.dylib`.
        library: PathBuf,
        /// The program that loads it. It is started in a folder with a file [`SCRIPT`], runs its lines as commands of
        /// ngspice and prints what ngspice says. The crate `ngspice-host` does that.
        worker: PathBuf,
        /// The arguments of the worker. The path of the library comes behind them.
        arguments: Vec<String>,
    },
}

/// What to run.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// The analyses. Empty for those that the netlist asks for.
    pub analyses: Vec<Analysis>,
    /// Sets of changed values. Each is a run of its own. Empty for one run as the netlist is.
    pub variants: Vec<Vec<Change>>,
    /// For which simulator the models were written.
    pub compatibility: Compatibility,
    /// What to measure beside the voltages.
    pub probes: Probes,
    /// How long all of it may take.
    pub limit: Duration,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            analyses: Vec::new(),
            variants: Vec::new(),
            compatibility: Compatibility::default(),
            probes: Probes::default(),
            limit: Duration::from_secs(120),
        }
    }
}

impl Engine {
    /// The names that the library of ngspice has on this system, in the folders of KiCad and elsewhere.
    pub const LIBRARY_NAMES: &'static [&'static str] = if cfg!(windows) {
        &["ngspice.dll", "libngspice-0.dll"]
    } else if cfg!(target_os = "macos") {
        &["libngspice.0.dylib", "libngspice.dylib"]
    } else {
        &["libngspice.so.0", "libngspice.so"]
    };

    /// The first of `folders` that has the library.
    pub fn library_in(folders: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
        let mut files = folders.into_iter().flat_map(|folder| {
            let names = Self::LIBRARY_NAMES.iter();
            names.map(move |name| folder.join(name))
        });
        files.find(|file| file.is_file())
    }

    /// Runs every analysis of every variant. `stop` is asked many times a second and ends the run.
    ///
    /// An analysis that fails has its reason in [`Run::failure`], beside the results of the others.
    ///
    /// # Errors
    /// When nothing could be run: [`Error::Engine`], [`Error::Analysis`] without an analysis, [`Error::Change`] for a
    /// change that does not fit, [`Error::TimedOut`] and [`Error::Stopped`].
    pub fn run(&self, deck: &Deck, job: &Job, stop: &dyn Fn() -> bool) -> Result<Results, Error> {
        let analyses = if job.analyses.is_empty() {
            &deck.analyses
        } else {
            &job.analyses
        };
        if analyses.is_empty() {
            return Err(Error::Analysis(
                "nothing says what to simulate: give an analysis such as .tran 1u 10m, or write one on the schematic".to_owned(),
            ));
        }
        if job.variants.len() > MOST_VARIANTS {
            return Err(Error::Change(format!(
                "there are more than {MOST_VARIANTS} variants"
            )));
        }
        let unchanged = [Vec::new()];
        let variants = if job.variants.is_empty() {
            &unchanged[..]
        } else {
            &job.variants
        };
        let folder = tempfile::Builder::new().prefix("spice-run-").tempdir();
        let folder =
            folder.map_err(|e| Error::Engine(format!("no folder for the simulation: {e}")))?;
        let place = folder.path();
        let write = |name: &str, text: &str| {
            std::fs::write(place.join(name), text)
                .map_err(|e| Error::Engine(format!("{name}: {e}")))
        };

        let mut script = vec!["set appendwrite".to_owned()];
        script.extend(
            job.compatibility
                .behavior()
                .map(|b| format!("set ngbehavior={b}")),
        );
        let mut runs = Vec::new();
        for (variant, changes) in variants.iter().enumerate() {
            for analysis in analyses {
                let i = runs.len();
                write(
                    &format!("{i}.cir"),
                    &deck.text(analysis, changes, job.probes)?,
                )?;
                script.extend([
                    format!("echo {MARK} {i}"),
                    format!("source {i}.cir"),
                    "run".into(),
                    format!("write {i}.raw"),
                ]);
                if analysis.kind() == Kind::Noise {
                    // The density over frequency is in the plot before the sums.
                    script.extend(["setplot previous".into(), format!("write {i}.raw")]);
                }
                script.extend(["destroy all".into(), "remcirc".into()]);
                runs.push((variant, analysis));
            }
        }
        let mut command = self.command(&script, write)?;
        command.current_dir(place);
        let said = finish(&mut command, place, job.limit, stop)?;

        let mut results = Results::default();
        for (i, (variant, analysis)) in runs.into_iter().enumerate() {
            let said = part(&said, i);
            results.runs.push(result(
                &place.join(format!("{i}.raw")),
                variant,
                analysis,
                said,
            ));
        }
        // ngspice itself failed when nothing came of any run, which its output alone does not tell.
        Ok(results)
    }

    fn command(
        &self,
        script: &[String],
        write: impl Fn(&str, &str) -> Result<(), Error>,
    ) -> Result<Command, Error> {
        let lines = script.join("\n");
        match self {
            Self::Program(program) => {
                // The title is the first line of any netlist, and a control section holds the commands.
                write(
                    SCRIPT,
                    &format!("commands\n.control\n{lines}\nquit\n.endc\n.end\n"),
                )?;
                let mut command = Command::new(program);
                command.args(["-b", SCRIPT]);
                Ok(command)
            }
            Self::Library {
                library,
                worker,
                arguments,
            } => {
                write(SCRIPT, &lines)?;
                let mut command = Command::new(worker);
                command.args(arguments).arg(library);
                Ok(command)
            }
        }
    }
}

/// Runs the command to its end and returns what it said.
fn finish(
    command: &mut Command,
    place: &Path,
    limit: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<String, Error> {
    let log = place.join("output.txt");
    let failed = |e: std::io::Error| Error::Engine(format!("ngspice could not be started: {e}"));
    // A file takes any amount of output while nobody reads it.
    let out = std::fs::File::create(&log).map_err(failed)?;
    command
        .stdin(Stdio::null())
        .stderr(Stdio::from(out.try_clone().map_err(failed)?))
        .stdout(Stdio::from(out));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console would open over the user's work.
        command.creation_flags(0x0800_0000);
    }
    let mut child = Ending(command.spawn().map_err(failed)?);
    let start = Instant::now();
    let status: ExitStatus = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break status;
        }
        if stop() {
            return Err(Error::Stopped);
        }
        if start.elapsed() > limit {
            return Err(Error::TimedOut(limit));
        }
        std::thread::sleep(LOOK);
    };
    let mut said = Vec::new();
    let file = std::fs::File::open(&log).map_err(failed)?;
    file.take(SAID).read_to_end(&mut said).map_err(failed)?;
    let said = String::from_utf8_lossy(&said).into_owned();
    if !said.contains(MARK) {
        let last = said.lines().rfind(|l| !l.trim().is_empty());
        let last = last.map_or_else(|| status.to_string(), |l| l.trim().to_owned());
        return Err(Error::Engine(format!("ngspice did not start: {last}")));
    }
    Ok(said)
}

/// A program that does not outlive this value.
struct Ending(Child);

impl Drop for Ending {
    fn drop(&mut self) {
        // It may have ended on its own, which is an error here.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What ngspice said about run `i`.
fn part(said: &str, i: usize) -> &str {
    let mark = |i: usize| format!("{MARK} {i}\n");
    let Some((_, after)) = said.split_once(&mark(i)) else {
        return "";
    };
    after.split_once(&mark(i + 1)).map_or(after, |(now, _)| now)
}

fn result(file: &Path, variant: usize, analysis: &Analysis, said: &str) -> Run {
    let mut run = Run {
        variant,
        analysis: analysis.to_string(),
        measures: measures(said),
        ..Run::default()
    };
    let size = std::fs::metadata(file).map_or(0, |m| m.len());
    let read = if size > LARGEST {
        Err(Error::Results(format!(
            "the results have {} MB: simulate a shorter time or take longer steps",
            size >> 20
        )))
    } else if size == 0 {
        Err(Error::Failed(reason(said)))
    } else {
        std::fs::read(file)
            .map_err(|e| Error::Results(e.to_string()))
            .and_then(|bytes| raw::read(&bytes))
    };
    match read {
        // The sums of a noise analysis are written first.
        Ok(mut plots) => {
            // Without a result of its own ngspice writes its table of constants.
            plots.retain(|p| p.name != "constants");
            plots.reverse();
            if plots.is_empty() {
                run.failure = Some(Error::Failed(reason(said)).to_string());
            }
            run.plots = plots;
        }
        Err(e) => run.failure = Some(e.to_string()),
    }
    let is_cut = said.lines().any(|l| {
        l.to_ascii_lowercase().contains("simulation(s) aborted") || l.contains("Timestep too small")
    });
    if is_cut && run.failure.is_none() {
        run.notes.push(Diagnostic::warning(
            codes::CUT_SHORT,
            format!("The analysis was cut short: {}", reason(said)),
        ));
    }
    run
}

/// The lines that tell what went wrong, at most eight.
fn reason(said: &str) -> String {
    let lines: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let tells = |l: &str| {
        let l = l.to_ascii_lowercase();
        [
            "error",
            "fatal",
            "singular",
            "too small",
            "aborted",
            "can't",
            "cannot",
            "unknown",
            "could not",
            "no such",
            "unable",
        ]
        .iter()
        .any(|word| l.contains(word))
    };
    let mut told: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if tells(line) {
            told.push(line);
            // ngspice names the line of the netlist behind some errors.
            let next = lines
                .get(i + 1)
                .filter(|l| !tells(l) && line.ends_with(':'));
            told.extend(next);
        }
    }
    told.dedup();
    if told.is_empty() {
        told.extend(lines.last());
    }
    told.truncate(8);
    if told.is_empty() {
        "ngspice ended without a result".to_owned()
    } else {
        told.join("\n")
    }
}

/// `name = value` as the `.meas` lines print it, behind their headline.
fn measures(said: &str) -> Vec<(String, f64)> {
    let Some((_, after)) = said.split_once("Measurements for") else {
        return Vec::new();
    };
    let lines = after.lines().skip(1).filter_map(|line| {
        let (name, value) = line.split_once('=')?;
        let name = name.trim();
        let value = value.split_whitespace().next()?.parse().ok()?;
        let is_name = !name.is_empty() && !name.contains(char::is_whitespace);
        is_name.then(|| (name.to_owned(), value))
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_is_split_by_run_and_tells_why() {
        let said = "start\n##run 0\nfine\n  Measurements for Transient Analysis\n\nvmax                =  8.6e-01 at=  3.3e-04\nNo. of Data Rows : 3\nx y = 3\n##run 1\nError on line 3 or its substitute:\n  q1 a b c nomodel\n";
        assert_eq!(measures(part(said, 0)), [("vmax".to_owned(), 0.86)]);
        assert_eq!(
            reason(part(said, 1)),
            "Error on line 3 or its substitute:\nq1 a b c nomodel"
        );
        assert_eq!(part(said, 2), "");
        assert_eq!(reason(""), "ngspice ended without a result");
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let deck = Deck::read("R1 a 0 1\n.op", "", &mut |_| None).unwrap();
        let engine = Engine::Program("no-such-ngspice".into());
        let got = engine.run(&deck, &Job::default(), &|| false);
        assert!(matches!(got, Err(Error::Engine(_))), "{got:?}");
        let empty = Deck::read("R1 a 0 1", "", &mut |_| None).unwrap();
        let got = engine.run(&empty, &Job::default(), &|| false);
        assert!(matches!(got, Err(Error::Analysis(_))));
    }

    #[test]
    fn the_library_is_found_in_the_first_folder_that_has_it() {
        let folder = tempfile::tempdir().unwrap();
        let (empty, full) = (folder.path().join("a"), folder.path().join("b"));
        std::fs::create_dir(&empty).unwrap();
        std::fs::create_dir(&full).unwrap();
        let file = full.join(Engine::LIBRARY_NAMES[0]);
        std::fs::write(&file, "").unwrap();
        assert_eq!(Engine::library_in([empty.clone(), full]), Some(file));
        assert_eq!(Engine::library_in([empty]), None);
    }
}
