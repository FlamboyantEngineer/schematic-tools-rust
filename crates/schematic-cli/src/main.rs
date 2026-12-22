//! Command line front end of `schematic-tools`.
//!
//! ```text
//! schtool symbol <symbol.toml|symbol.json>... [--kicad LIB.kicad_sym] [--altium LIB.SchLib]
//!                [--replace]
//! ```
//!
//! `symbol` draws schematic symbols and adds them to the named libraries, which are created
//! when they do not exist; `--replace` overwrites symbols of the same name.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use schematic_tools::symbol::{self, SymbolSpec};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("symbol") => run_symbol(&args[1..]),
        _ => {
            eprintln!(
                "usage:\n  schtool symbol <symbol.toml|symbol.json>... [--kicad LIB.kicad_sym] [--altium LIB.SchLib] [--replace]"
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
        let drawn = spec
            .and_then(|s| symbol::build(&s))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        for w in &drawn.warnings {
            eprintln!("schtool: {}: {w}", path.display());
        }
        let name = &drawn.symbol.lib_id;
        if let Some(lib) = &kicad {
            let old = existing(lib)?;
            let old = old.map(String::from_utf8).transpose();
            let old = old.map_err(|e| format!("{}: {e}", lib.display()))?;
            let new = kicad_tools::library::put_symbol(old.as_deref(), &drawn.symbol, replace);
            save(lib, new.map_err(|e| e.to_string())?.as_bytes())?;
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
            println!("{name} added to {}", lib.display());
        }
    }
    Ok(())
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
