//! Running ngspice, in a program of its own so that a crash or an endless run harms nothing else.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ecad_model::Diagnostic;

use crate::analysis::{Analysis, Kind};
use crate::deck::{Change, Compatibility, Deck, Probes};
use crate::wave::{Wave, axis};
use crate::{Error, Results, Run, codes, number, raw};

/// The file with the commands, in the folder that the worker is started in. See [`Engine::Library`].
pub const SCRIPT: &str = "commands.txt";
/// How often a run is looked at.
const LOOK: Duration = Duration::from_millis(20);
/// The most variants of one job.
pub const MOST_VARIANTS: usize = 2000;
/// How many variants one process runs. Starting ngspice takes longer than many a circuit.
const BATCH: usize = 8;
/// The most processes at the same time.
const MOST_WORKERS: usize = 8;
/// The most that the result files of one process may have together.
const LARGEST: u64 = 1 << 29;
/// The most numbers that are kept of all results, 1 GB.
const MOST_NUMBERS: usize = 1 << 27;
/// How much of what ngspice says is kept.
const SAID: u64 = 4 << 20;
/// What the program says while it runs, by its own hand. Through a pipe its errors would come before the marks.
const LOG: &str = "said.txt";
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
    /// The signals and expressions to keep of every variant but the first, as [`Wave::of`] takes them. Empty for all. Many
    /// variants of a long run need much memory otherwise.
    pub signals: Vec<String>,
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
            signals: Vec::new(),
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
        self.watched(deck, job, &|_| stop())
    }

    /// As [`Self::run`], where `watch` also hears how many variants are done.
    ///
    /// # Errors
    /// As [`Self::run`].
    pub fn watched(
        &self,
        deck: &Deck,
        job: &Job,
        watch: &dyn Fn(usize) -> bool,
    ) -> Result<Results, Error> {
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
        let has_network = analyses.iter().any(|a| a.kind() == Kind::SParameters);
        if has_network && deck.ports() < 2 {
            // ngspice 42 crashes with one.
            return Err(Error::Analysis(format!(
                "S-parameters need two or more voltage sources that are RF ports, numbered from 1, and the circuit has {}: a port with \
                 nothing but a resistor at it will do for a circuit with one",
                deck.ports()
            )));
        }
        if let Some(why) = analyses.iter().find_map(Analysis::wrong_range) {
            return Err(Error::Analysis(why));
        }
        // Source and node names are the same in all variants.
        let analyses = analyses
            .iter()
            .map(|a| deck.line_for(a).map(|line| (a, line)))
            .collect::<Result<Vec<_>, _>>()?;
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
        // A change that does not fit ends it before anything is started.
        for changes in variants {
            drop(deck.changed_lines(changes)?);
        }
        let batches: Vec<(usize, &[Vec<Change>])> = variants
            .chunks(BATCH)
            .enumerate()
            .map(|(i, batch)| (i * BATCH, batch))
            .collect();
        let workers = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let workers = workers.min(MOST_WORKERS).min(batches.len());
        let shared = Shared {
            next: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            running: AtomicUsize::new(workers),
            numbers: AtomicUsize::new(0),
            halt: AtomicBool::new(false),
            found: Mutex::new(Vec::new()),
        };
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while !shared.halt.load(Ordering::Relaxed)
                        && let Some((first, batch)) =
                            batches.get(shared.next.fetch_add(1, Ordering::Relaxed))
                    {
                        let left = job.limit.saturating_sub(start.elapsed());
                        let runs = self.batch(deck, job, &analyses, (*first, batch), left, &shared);
                        // The others would work for nothing.
                        shared.halt.fetch_or(runs.is_err(), Ordering::Relaxed);
                        shared.done.fetch_add(batch.len(), Ordering::Relaxed);
                        let mut found = shared.found.lock().unwrap_or_else(PoisonError::into_inner);
                        found.push((*first, runs));
                    }
                    shared.running.fetch_sub(1, Ordering::Relaxed);
                });
            }
            while shared.running.load(Ordering::Relaxed) > 0 {
                if watch(shared.done.load(Ordering::Relaxed)) {
                    shared.halt.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(LOOK);
            }
        });
        let mut found = shared
            .found
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        // The reason comes before those that were stopped for it.
        found.sort_by_key(|(first, runs)| {
            (!runs.is_err(), matches!(runs, Err(Error::Stopped)), *first)
        });
        let mut results = Results::default();
        for (_, runs) in found {
            results.runs.extend(runs?);
        }
        if results.runs.len() < variants.len() * analyses.len() {
            return Err(Error::Stopped);
        }
        Ok(results)
    }

    /// Runs some variants in one process.
    fn batch(
        &self,
        deck: &Deck,
        job: &Job,
        analyses: &[(&Analysis, String)],
        (first, variants): (usize, &[Vec<Change>]),
        limit: Duration,
        shared: &Shared,
    ) -> Result<Vec<Run>, Error> {
        let folder = tempfile::Builder::new().prefix("spice-run-").tempdir();
        let folder =
            folder.map_err(|e| Error::Engine(format!("no folder for the simulation: {e}")))?;
        let place = folder.path();
        let write = |name: &str, text: &str| {
            std::fs::write(place.join(name), text)
                .map_err(|e| Error::Engine(format!("{name}: {e}")))
        };

        let mut head = vec!["set appendwrite".to_owned()];
        head.extend(
            deck.compatibility(job.compatibility)
                .behavior()
                .map(|b| format!("set ngbehavior={b}")),
        );
        let mut scripts = Vec::new();
        let mut runs = Vec::new();
        for (variant, changes) in variants.iter().enumerate() {
            let lines = deck.changed_lines(changes)?;
            for (analysis, command) in analyses {
                let i = runs.len();
                let text = deck.render(&lines, analysis.kind(), command, job.probes);
                write(&format!("{i}.cir"), &text)?;
                let mut script = Vec::new();
                script.extend([
                    format!("echo {MARK} {i}"),
                    format!("source {i}.cir"),
                    "run".into(),
                    format!("write {i}.raw"),
                ]);
                for _ in 1..plots_of(analysis) {
                    script.extend(["setplot previous".into(), format!("write {i}.raw")]);
                }
                script.extend(["destroy all".into(), "remcirc".into()]);
                scripts.push(script);
                let advice = deck.advice(analysis, changes, job.compatibility);
                runs.push((first + variant, *analysis, advice));
            }
        }
        let stop = || shared.halt.load(Ordering::Relaxed);
        let start = Instant::now();
        let mut said = String::new();
        let mut next = 0;
        // Some analyses crash ngspice. Those behind the one that did get another process.
        while next < scripts.len() {
            let now = head.iter().chain(scripts.iter().skip(next).flatten());
            let now: Vec<String> = now.cloned().collect();
            let mut command = self.command(&now, write)?;
            command.current_dir(place);
            let left = limit.saturating_sub(start.elapsed());
            let more = finish(&mut command, place, left, &stop).map_err(|e| match e {
                Error::TimedOut(_) => Error::TimedOut(job.limit),
                e => e,
            })?;
            let reached = (next..scripts.len())
                .rev()
                .find(|i| more.contains(&mark(*i)));
            next = reached.map_or(scripts.len(), |i| i + 1);
            said.push_str(&more);
        }

        let runs = runs.into_iter().enumerate().map(|(i, (variant, analysis, advice))| {
            let mut run = result(&place.join(format!("{i}.raw")), variant, analysis, part(&said, i));
            run.notes.extend(advice);
            if variant > 0 && !job.signals.is_empty() {
                for plot in &mut run.plots {
                    keep(plot, &job.signals);
                }
            }
            let numbers = run.plots.iter().flat_map(|p| &p.signals);
            let numbers = numbers.map(|s| s.real.len() + s.imaginary.len()).sum();
            if shared.numbers.fetch_add(numbers, Ordering::Relaxed) + numbers > MOST_NUMBERS {
                return Err(Error::Results(
                    "the results are too large: simulate a shorter time, take longer steps or run fewer variants".to_owned(),
                ));
            }
            Ok(run)
        });
        runs.collect()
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
                command.args(["-b", "-o", LOG, SCRIPT]);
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

/// What the threads of a run share.
struct Shared {
    /// The next batch.
    next: AtomicUsize,
    /// How many variants are done.
    done: AtomicUsize,
    /// How many threads still work.
    running: AtomicUsize,
    /// How many numbers the results have so far.
    numbers: AtomicUsize,
    halt: AtomicBool,
    /// The results of each batch, with the place of its first variant.
    found: Mutex<Vec<(usize, Batch)>>,
}

/// The runs of one process.
type Batch = Result<Vec<Run>, Error>;

/// How many plots ngspice makes of an analysis. It writes the last one only, unless it is asked for the others.
fn plots_of(analysis: &Analysis) -> usize {
    match analysis.kind() {
        // Two tones give three products.
        Kind::Distortion if analysis.arguments().count() > 4 => 3,
        // Two harmonics, or the density over frequency and behind it the sums.
        Kind::Distortion | Kind::Noise => 2,
        _ => 1,
    }
}

/// Takes the signals away that none of the expressions needs.
fn keep(plot: &mut raw::Plot, signals: &[String]) {
    // Sums and single values are few.
    let Some(axis) = axis(plot).map(|a| a.name.clone()) else {
        return;
    };
    let mut names: Vec<String> = vec![axis];
    for signal in signals {
        let needed = Wave::needs(plot, signal).unwrap_or_default();
        names.extend(needed.into_iter().map(str::to_owned));
    }
    plot.signals.retain(|s| names.contains(&s.name));
}

/// Runs the command to its end and returns what it said.
fn finish(
    command: &mut Command,
    place: &Path,
    limit: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<String, Error> {
    let (log, own_log) = (place.join("output.txt"), place.join(LOG));
    let failed = |e: std::io::Error| Error::Engine(format!("ngspice could not be started: {e}"));
    // That of the process before this one.
    match std::fs::remove_file(&own_log) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
        _ => {}
    }
    // A file takes any amount of output while nobody reads it.
    let out = std::fs::File::create(&log).map_err(failed)?;
    command
        // The worker ends when this pipe is closed, as it is when the host program ends in any way.
        .stdin(Stdio::piped())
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
        if size_of(place) > LARGEST {
            return Err(Error::Results(format!(
                "the results have more than {} MB: simulate a shorter time, take longer steps or run fewer variants",
                LARGEST >> 20
            )));
        }
        std::thread::sleep(LOOK);
    };
    let mut said = Vec::new();
    for log in [&log, &own_log] {
        // The library has no log of its own.
        if let Ok(file) = std::fs::File::open(log) {
            file.take(SAID).read_to_end(&mut said).map_err(failed)?;
        }
    }
    // A program on Windows ends its lines with two characters.
    let said = String::from_utf8_lossy(&said).replace("\r\n", "\n");
    if !said.contains(MARK) {
        let last = said.lines().rfind(|l| !l.trim().is_empty());
        let last = last.map_or_else(|| status.to_string(), |l| l.trim().to_owned());
        return Err(Error::Engine(format!("ngspice did not start: {last}")));
    }
    Ok(said)
}

/// The size of the files in a folder.
fn size_of(folder: &Path) -> u64 {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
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

/// The line in the output before run `i`.
fn mark(i: usize) -> String {
    format!("{MARK} {i}\n")
}

/// What ngspice said about run `i`.
fn part(said: &str, i: usize) -> &str {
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
    let read = if size == 0 {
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
            if analysis.kind() == Kind::DcSweep {
                let second = second_source(analysis);
                let name = |i: usize| {
                    second
                        .as_ref()
                        .map_or_else(String::new, |(source, start, step)| {
                            format!("{source}={}", number::written(start + step * i as f64))
                        })
                };
                plots = plots.into_iter().flat_map(|p| p.passes(name)).collect();
            }
            run.plots = plots;
        }
        Err(e) => run.failure = Some(e.to_string()),
    }
    let is_cut = said.lines().any(|l| {
        l.to_ascii_lowercase().contains("simulation(s) aborted") || l.contains("Timestep too small")
    });
    // `Warning, ngspice assumes default parameter(s) for ac simulation`.
    if said.contains("ngspice assumes default parameter") {
        run.notes.push(Diagnostic::warning(
            codes::DEFAULTS,
            format!(
                "ngspice did not take the settings of {analysis} and ran its own in their place"
            ),
        ));
    }
    if is_cut && run.failure.is_none() {
        run.notes.push(Diagnostic::warning(
            codes::CUT_SHORT,
            format!("The analysis was cut short: {}", reason(said)),
        ));
    }
    run
}

/// The second source of a sweep with its first value and its step.
fn second_source(analysis: &Analysis) -> Option<(String, f64, f64)> {
    let mut words = analysis.arguments().skip(4);
    let source = words.next()?.to_owned();
    let start = number::parse(words.next()?)?;
    let stop = number::parse(words.next()?)?;
    let step = number::parse(words.next()?)?;
    Some((source, start, step.abs() * (stop - start).signum()))
}

/// The lines that tell what went wrong, at most eight.
fn reason(said: &str) -> String {
    let lines: Vec<&str> = said
        .lines()
        .map(str::trim)
        // Said of every parameter that a model does not have, without harm.
        .filter(|l| !l.is_empty() && !l.starts_with("GET ERROR"))
        // `ngspice-42 done` is its last word in any case.
        .filter(|l| !(l.starts_with("ngspice-") && l.ends_with(" done")))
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
        for nothing in ["", "ngspice-42 done\n"] {
            assert_eq!(reason(nothing), "ngspice ended without a result");
        }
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
