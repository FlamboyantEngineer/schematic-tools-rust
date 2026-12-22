//! Command line front end of `schematic-tools`.
//!
//! ```text
//! schtool symbol <symbol.toml|symbol.json>... [--kicad LIB.kicad_sym] [--altium LIB.SchLib]
//!                [--replace]
//! schtool models <file.lib>... [--extract NAME]
//! ```
//!
//! `models` lists the SPICE models of files and what to know before using them; `--extract`
//! prints one with everything it needs.
//!
//! `symbol` draws schematic symbols and adds them to the named libraries, which are created
//! when they do not exist, with their simulation models; `--replace` overwrites symbols of the same name.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ecad_model::schematic::SchSymbol;
use schematic_tools::spice::{Library, ModelKind};
use schematic_tools::symbol::{self, SymbolSpec};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("symbol") => run_symbol(&args[1..]),
        Some("models") => run_models(&args[1..]),
        _ => {
            eprintln!(
                "usage:\n  schtool models <file.lib>... [--extract NAME]\n  schtool symbol <symbol.toml|symbol.json>... [--kicad LIB.kicad_sym] [--altium LIB.SchLib] [--replace]"
            );
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("schtool: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Lists the models of SPICE files, or prints one.
fn run_models(args: &[String]) -> Result<(), String> {
    let (files, name) = match args {
        [files @ .., flag, name] if flag == "--extract" => (files, Some(name)),
        files => (files, None),
    };
    for path in files {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        // Old model files are often in a Windows code page; their code is ASCII.
        let library = match Library::parse(&String::from_utf8_lossy(&bytes)) {
            Ok(library) => library,
            Err(e) if files.len() > 1 => {
                eprintln!("schtool: {path}: {e}");
                continue;
            }
            Err(e) => return Err(format!("{path}: {e}")),
        };
        if let Some(error) = library.encryption_error() {
            return Err(format!("{path}, line {}: {}", error.line, error.message));
        }
        if let Some(name) = name {
            print!("{}", library.extract(name).map_err(|e| e.to_string())?);
            continue;
        }
        println!("{path}: {:?}", library.dialect());
        for m in library.models().iter().filter(|m| m.parent.is_none()) {
            let kind = match &m.kind {
                ModelKind::Subcircuit => "SUBCKT",
                ModelKind::Model(kind) => kind,
            };
            println!("  {} ({kind}): {}", m.name, m.nodes.join(" "));
        }
        for r in library.check() {
            println!("  {:?}, line {}: {}", r.severity, r.line, r.message);
        }
    }
    Ok(())
}

/// Draws symbols and adds them to a KiCad and an Altium library.
fn run_symbol(args: &[String]) -> Result<(), String> {
    let mut specs = Vec::new();
    let (mut kicad, mut altium) = (None, None);
    let mut replace = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--kicad" => kicad = Some(PathBuf::from(it.next().ok_or("--kicad needs a file")?)),
            "--altium" => altium = Some(PathBuf::from(it.next().ok_or("--altium needs a file")?)),
            "--replace" => replace = true,
            p if !p.starts_with("--") => specs.push(PathBuf::from(p)),
            other => return Err(format!("unknown option {other}")),
        }
    }
    if specs.is_empty() || kicad.is_none() && altium.is_none() {
        return Err("give a symbol file and a library to add it to".into());
    }
    for path in specs {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let spec = if path.extension().is_some_and(|e| e == "json") {
            SymbolSpec::from_json(&text)
        } else {
            SymbolSpec::from_toml(&text)
        };
        let mut spec = spec.map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(s) = spec.simulation.as_mut().filter(|s| s.text.is_empty())
            && !s.file.is_empty()
        {
            let file = path.with_file_name(&s.file);
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            s.text = String::from_utf8_lossy(&bytes).into_owned();
        }
        let mut drawn = symbol::build(&spec).map_err(|e| format!("{}: {e}", path.display()))?;
        for w in &drawn.warnings {
            eprintln!("schtool: {}: {w}", path.display());
        }
        // KiCad finds the model by its path from the project, Altium by its name.
        if let (Some(m), Some(lib)) = (&mut drawn.symbol.simulation, &kicad)
            && !m.text.is_empty()
        {
            m.file = lib.with_file_name(&m.file).display().to_string();
        }
        let name = &drawn.symbol.lib_id;
        if let Some(lib) = &kicad {
            let old = existing(lib)?;
            let old = old.map(String::from_utf8).transpose();
            let old = old.map_err(|e| format!("{}: {e}", lib.display()))?;
            let new = kicad_tools::library::put_symbol(old.as_deref(), &drawn.symbol, replace);
            let new = new.map_err(|e| e.to_string())?;
            save(lib, new.as_bytes())?;
            save_model(lib, &drawn.symbol)?;
            println!("{name} added to {}", lib.display());
        }
        if let Some(lib) = &altium {
            use altium_tools::write;
            let written = match existing(lib)? {
                Some(old) => write::add_symbol(&old, &drawn.symbol, replace)
                    .map_err(|e| format!("{}: {e}", lib.display()))?,
                None => write::schlib(
                    std::slice::from_ref(&drawn.symbol),
                    &write::SymbolLibraryOptions::default(),
                ),
            };
            for d in &written.diagnostics {
                eprintln!("schtool: Altium: {}", d.message);
            }
            save(lib, &written.bytes)?;
            save_model(lib, &drawn.symbol)?;
            println!("{name} added to {}", lib.display());
        }
    }
    Ok(())
}

/// Saves the simulation model beside the library.
fn save_model(library: &Path, symbol: &SchSymbol) -> Result<(), String> {
    match &symbol.simulation {
        Some(m) if !m.text.is_empty() => {
            let name = Path::new(&m.file).file_name().unwrap_or_default();
            let path = library.with_file_name(name);
            save(&path, m.text.as_bytes())?;
            println!("model saved as {}: add it to the project", path.display());
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The file's bytes, or `None` when there is no such file.
fn existing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}
