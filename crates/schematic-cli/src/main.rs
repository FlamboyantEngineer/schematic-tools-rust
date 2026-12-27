//! Command line front end of `schematic-tools`.
//!
//! ```text
//! schtool symbol <symbol.toml|symbol.json>... [--kicad LIB.kicad_sym] [--altium LIB.SchLib]
//!                [--project DIR] [--replace]
//! schtool models <file.lib|file.ibs>... [--extract NAME] [--json] [--strict]
//! ```
//!
//! `models` lists the SPICE models of files and what to know before using them, and the pins of IBIS
//! files; `--extract` prints one model with everything it needs, and `--json` gives either as data.
//! With `--strict` it fails when a model does not simulate. Files that a SPICE file includes are read
//! from its folder.
//!
//! `symbol` draws schematic symbols and adds them to the named libraries, which are created
//! when they do not exist, with their simulation models; `--replace` overwrites symbols of the
//! same name and model files with other content. A KiCad symbol names its model file as seen from the
//! folder `--project`: when it is not given, the nearest folder above the library with a `.kicad_pro`
//! file, or the current folder. A model file that a spec reads is never
//! overwritten, and nothing is written unless every symbol can be added.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ecad_model::Severity;
use ecad_model::schematic::SimModel;
use schematic_tools::ibis::Ibis;
use schematic_tools::model_file::ModelFile;
use schematic_tools::spice::{Library, ModelKind, Report};
use schematic_tools::symbol::{self, SymbolSpec};
use serde::Serialize;

const USAGE: &str = "usage:\n  schtool models <file.lib|file.ibs>... [--extract NAME] [--json] \
                     [--strict]\n  schtool symbol <symbol.toml|symbol.json>... [--kicad \
                     LIB.kicad_sym] [--altium LIB.SchLib] [--project DIR] [--replace]";

/// Why a command ends early.
enum Stop {
    /// The arguments make no sense.
    Usage(String),
    /// It failed.
    Failed(String),
    /// Nobody reads the output any more, as after `| head`.
    ClosedPipe,
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("symbol") => run_symbol(&args[1..]),
        Some("models") => run_models(&args[1..]),
        _ => Err(Stop::Usage(String::new())),
    };
    match done {
        Ok(()) | Err(Stop::ClosedPipe) => ExitCode::SUCCESS,
        Err(Stop::Failed(e)) => {
            eprintln!("schtool: {e}");
            ExitCode::FAILURE
        }
        Err(Stop::Usage(e)) => {
            if !e.is_empty() {
                eprintln!("schtool: {e}");
            }
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Writes to the standard output.
fn print(text: &str) -> Result<(), Stop> {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| match e.kind() {
            ErrorKind::BrokenPipe => Stop::ClosedPipe,
            _ => Stop::Failed(format!("cannot write the output: {e}")),
        })
}

/// What `models` found in one file, as `--json` gives it.
#[derive(Serialize)]
struct Listing<'a> {
    file: &'a str,
    #[serde(flatten)]
    found: Found,
}

#[derive(Serialize)]
#[serde(tag = "format", rename_all = "snake_case")]
enum Found {
    Spice {
        report: Report,
    },
    Ibis {
        ibis: Ibis,
    },
    /// The file could not be read or lacks the model.
    #[serde(untagged)]
    Failed {
        error: String,
    },
}

/// Lists the models of model files, or prints one.
fn run_models(args: &[String]) -> Result<(), Stop> {
    let mut files = Vec::new();
    let mut name = None;
    let (mut json, mut strict) = (false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--extract" => {
                let given = it.next();
                name = Some(given.ok_or_else(|| Stop::Usage("--extract needs a name".into()))?);
            }
            "--json" => json = true,
            "--strict" => strict = true,
            p if !p.starts_with("--") => files.push(p),
            other => return Err(Stop::Usage(format!("unknown option {other}"))),
        }
    }
    if files.is_empty() {
        return Err(Stop::Usage("give a model file".into()));
    }
    let mut failed = 0;
    let mut all = Vec::new();
    for file in &files {
        let found = models_of(Path::new(file), name.map(String::as_str));
        let found = found.unwrap_or_else(|error| Found::Failed { error });
        failed += usize::from(match &found {
            Found::Failed { error } => {
                eprintln!("schtool: {file}: {error}");
                true
            }
            Found::Spice { report } if strict => {
                let mut remarks = report.remarks.iter();
                let broken = remarks.any(|r| r.severity == Severity::Error);
                if broken {
                    eprintln!("schtool: {file}: has models that do not simulate");
                }
                broken
            }
            Found::Spice { .. } | Found::Ibis { .. } => false,
        });
        let listing = Listing { file, found };
        if json {
            all.push(listing);
        } else {
            print(&listing.text())?;
        }
    }
    if json {
        let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
        print(&format!("{text}\n"))?;
    }
    if failed > 0 {
        return Err(Stop::Failed(format!(
            "{failed} of {} file(s) failed",
            files.len()
        )));
    }
    Ok(())
}

/// The models of a file, or one of them.
fn models_of(path: &Path, name: Option<&str>) -> Result<Found, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let library = match ModelFile::read(&bytes).map_err(|e| e.to_string())? {
        ModelFile::Ibis(ibis) if name.is_none() => return Ok(Found::Ibis { ibis }),
        ModelFile::Ibis(_) => return Err("an IBIS file has no SPICE models to extract".into()),
        ModelFile::Spice(_) => {
            Library::read_with(&bytes, &mut |name| std::fs::read(beside(path, name)).ok())
                .map_err(|e| e.to_string())?
        }
    };
    let report = library.report(name).map_err(|e| e.reason())?;
    Ok(Found::Spice { report })
}

/// The file that `path` includes as `name`. Files from Windows have `\` between folders.
fn beside(path: &Path, name: &str) -> PathBuf {
    let given = path.with_file_name(name);
    if given.exists() {
        given
    } else {
        path.with_file_name(name.replace('\\', "/"))
    }
}

impl Listing<'_> {
    /// The list for people, or the text of the model that was asked for.
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let file = self.file;
        let mut out = String::new();
        match &self.found {
            Found::Spice { report } => {
                if let Some(text) = &report.text {
                    return text.clone();
                }
                let _ = writeln!(out, "{file}: {:?}", report.dialect);
                for m in &report.models {
                    let kind = match &m.kind {
                        ModelKind::Subcircuit => "SUBCKT",
                        ModelKind::Model(kind) => kind,
                    };
                    let _ = writeln!(out, "  {} ({kind}): {}", m.name, m.nodes.join(" "));
                }
                for r in &report.remarks {
                    let severity = match r.severity {
                        Severity::Error => "error",
                        Severity::Warning => "warning",
                        Severity::Info => "note",
                    };
                    let line = r.line.map_or_else(String::new, |n| format!(", line {n}"));
                    let _ = writeln!(out, "  {severity}{line}: {}", r.message);
                }
            }
            Found::Ibis { ibis } => {
                let _ = writeln!(out, "{file}: IBIS {}", ibis.version);
                for c in &ibis.components {
                    let _ = writeln!(out, "  {}: {} pins", c.name, c.pins.len());
                    for p in &c.pins {
                        let kinds: Vec<&str> = ibis.buffers(p).map(|m| m.kind.as_str()).collect();
                        let kinds = match kinds.as_slice() {
                            [] => String::new(),
                            kinds => format!(" ({})", kinds.join(", ")),
                        };
                        let _ = writeln!(out, "    {} {}: {}{kinds}", p.number, p.name, p.model);
                    }
                }
            }
            Found::Failed { .. } => {}
        }
        out
    }
}

/// A spec with the text of its model, and the files both came from.
fn read_spec(path: &Path, inputs: &mut BTreeSet<PathBuf>) -> Result<SymbolSpec, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|e| failed(&e))?;
    inputs.extend(path.canonicalize());
    let json = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let spec = if json {
        SymbolSpec::from_json(&text)
    } else {
        SymbolSpec::from_toml(&text)
    };
    let mut spec = spec.map_err(|e| failed(&e))?;
    if let Some(s) = spec.simulation.as_mut().filter(|s| !s.file.is_empty()) {
        let file = path.with_file_name(&s.file);
        inputs.extend(file.canonicalize());
        if s.text.trim().is_empty() {
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let mut open = |name: &str| {
                let included = beside(&file, name);
                inputs.extend(included.canonicalize());
                std::fs::read(included).ok()
            };
            s.take_in(&bytes, &mut open)
                .map_err(|e| format!("{}: {e}", file.display()))?;
        }
    }
    Ok(spec)
}

/// The model files of one run.
struct ModelFiles {
    /// Files the specs read, which are never written over.
    inputs: BTreeSet<PathBuf>,
    /// The text of each file to write. Names that differ only in case are one, as they are in
    /// SPICE and on some disks.
    planned: BTreeMap<String, (PathBuf, String)>,
    /// Whether files with other content may be overwritten.
    replace: bool,
}

impl ModelFiles {
    /// Plans to save the model of the symbol `name` beside each library, and gives its file name.
    fn add(&mut self, name: &str, model: &SimModel, libraries: &[&Path]) -> Result<String, String> {
        // A vendor's file often has the model's name: then the symbol's own goes beside it.
        let names = [model.file.clone(), format!("{name}.{}", model.file)];
        let free = |file: &&String| {
            libraries.iter().all(|lib| {
                let path = lib.with_file_name(file);
                let input = path.canonicalize().is_ok_and(|p| self.inputs.contains(&p));
                !input || std::fs::read(&path).is_ok_and(|b| b == model.text.as_bytes())
            })
        };
        let file = names.iter().find(free).ok_or_else(|| {
            format!(
                "the model {} would overwrite {}, which it was read from",
                model.name, names[1]
            )
        })?;
        for lib in libraries {
            let path = lib.with_file_name(file);
            let key = path.to_string_lossy().to_lowercase();
            if let Some((_, text)) = self.planned.get(&key) {
                if *text == model.text {
                    continue;
                }
                return Err(format!(
                    "another part of this run has a different model in {}; give one of the two \
                     models another name",
                    path.display()
                ));
            }
            let old = existing(&path)?;
            if !self.replace && old.is_some_and(|old| old != model.text.as_bytes()) {
                return Err(format!(
                    "{} already exists with other content, which other parts may use; give the \
                     model another name, or --replace to overwrite the file",
                    path.display()
                ));
            }
            self.planned.insert(key, (path, model.text.clone()));
        }
        Ok(file.clone())
    }
}

/// Draws symbols and adds them to a KiCad and an Altium library.
fn run_symbol(args: &[String]) -> Result<(), Stop> {
    let mut paths = Vec::new();
    let (mut kicad, mut altium, mut project) = (None, None, None);
    let mut replace = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut file = || {
            let file = it.next().map(PathBuf::from);
            file.ok_or_else(|| Stop::Usage(format!("{a} needs a path")))
        };
        match a.as_str() {
            "--kicad" => kicad = Some(file()?),
            "--altium" => altium = Some(file()?),
            "--project" => project = Some(file()?),
            "--replace" => replace = true,
            p if !p.starts_with("--") => paths.push(PathBuf::from(p)),
            other => return Err(Stop::Usage(format!("unknown option {other}"))),
        }
    }
    let libraries: Vec<&Path> = [&kicad, &altium]
        .into_iter()
        .flatten()
        .map(PathBuf::as_path)
        .collect();
    if paths.is_empty() || libraries.is_empty() {
        return Err(Stop::Usage(
            "give a symbol file and a library to add it to".into(),
        ));
    }
    // Every file is read, and every change made in memory, before the first one is written.
    let mut inputs = BTreeSet::new();
    let mut specs = Vec::new();
    for path in &paths {
        specs.push((path, read_spec(path, &mut inputs)?));
    }
    let mut models = ModelFiles {
        inputs,
        planned: BTreeMap::new(),
        replace,
    };
    let mut kicad_text = None;
    if let Some(lib) = &kicad {
        let old = existing(lib)?.map(String::from_utf8).transpose();
        kicad_text = old.map_err(|e| format!("{}: {e}", lib.display()))?;
    }
    let mut altium_bytes = None;
    if let Some(lib) = &altium {
        altium_bytes = existing(lib)?;
    }
    let mut done = Vec::new();
    for (path, spec) in &specs {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut drawn = symbol::build(spec).map_err(|e| failed(&e))?;
        for w in &drawn.warnings {
            eprintln!("schtool: {}: {}", path.display(), w.message);
        }
        let name = drawn.symbol.lib_id.clone();
        if let Some(m) = &mut drawn.symbol.simulation
            && !m.text.is_empty()
        {
            m.file = models.add(&name, m, &libraries).map_err(|e| failed(&e))?;
            // KiCad finds the model by its path from the project, Altium by its name.
            if let Some(lib) = &kicad {
                m.file = from_project(project.as_deref(), &lib.with_file_name(&m.file))
                    .map_err(|e| failed(&e))?;
            }
        }
        if let Some(lib) = &kicad {
            use kicad_tools::library::put_symbol;
            let written = put_symbol(kicad_text.as_deref(), &drawn.symbol, replace)
                .map_err(|e| format!("{}: {e}", lib.display()))?;
            for d in &written.diagnostics {
                eprintln!("schtool: KiCad: {}", d.message);
            }
            kicad_text = Some(written.text);
            done.push(format!("{name} added to {}\n", lib.display()));
        }
        if let Some(lib) = &altium {
            use altium_tools::library::put_symbol;
            let written = put_symbol(altium_bytes.as_deref(), &drawn.symbol, replace)
                .map_err(|e| format!("{}: {e}", lib.display()))?;
            for d in &written.diagnostics {
                eprintln!("schtool: Altium: {}", d.message);
            }
            altium_bytes = Some(written.bytes);
            done.push(format!("{name} added to {}\n", lib.display()));
        }
    }
    for (path, text) in models.planned.values() {
        let replaced = match existing(path)? {
            Some(old) if old == text.as_bytes() => None,
            old => {
                save(path, text.as_bytes())?;
                old
            }
        };
        let what = if replaced.is_some() {
            "model replaced in"
        } else {
            "model saved as"
        };
        done.push(format!(
            "{what} {}: add it to the project\n",
            path.display()
        ));
    }
    if let (Some(lib), Some(text)) = (&kicad, &kicad_text) {
        save(lib, text.as_bytes())?;
    }
    if let (Some(lib), Some(bytes)) = (&altium, &altium_bytes) {
        save(lib, bytes)?;
    }
    print(&done.concat())
}

/// The path of a model file as KiCad looks for it: from the folder of the project, with `/`.
fn from_project(project: Option<&Path>, model: &Path) -> Result<String, String> {
    let whole = |path: &Path| std::path::absolute(path).map_err(|e| e.to_string());
    let model = whole(model)?;
    let is_project = |folder: &&Path| {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut names = files.map(|f| f.path());
        names.any(|p| p.extension().is_some_and(|e| e == "kicad_pro"))
    };
    let project = match project {
        Some(project) => whole(project)?,
        None => match model.ancestors().skip(1).find(is_project) {
            Some(folder) => folder.to_owned(),
            None => whole(Path::new("."))?,
        },
    };
    Ok(kicad_tools::library::relative_path(
        &project.to_string_lossy(),
        &model.to_string_lossy(),
    ))
}

/// The file's bytes, or `None` when there is no such file.
fn existing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}
