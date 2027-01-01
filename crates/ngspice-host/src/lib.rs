//! Runs commands in the shared library of ngspice.
//!
//! The library keeps its state for the whole program and may end it, so a program runs [`run`] in a process of its own.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::Write;
use std::path::{Path, PathBuf};

use libloading::Library;

/// The functions of `sharedspice.h` that are used, with the callbacks that they take.
type SendChar = extern "C" fn(*mut c_char, c_int, *mut c_void) -> c_int;
type SendStatus = extern "C" fn(*mut c_char, c_int, *mut c_void) -> c_int;
type Exit = extern "C" fn(c_int, bool, bool, c_int, *mut c_void) -> c_int;
type SendData = extern "C" fn(*mut c_void, c_int, c_int, *mut c_void) -> c_int;
type SendInit = extern "C" fn(*mut c_void, c_int, *mut c_void) -> c_int;
type Background = extern "C" fn(bool, c_int, *mut c_void) -> c_int;
type Init = unsafe extern "C" fn(
    Option<SendChar>,
    Option<SendStatus>,
    Option<Exit>,
    Option<SendData>,
    Option<SendInit>,
    Option<Background>,
    *mut c_void,
) -> c_int;
type RunCommand = unsafe extern "C" fn(*mut c_char) -> c_int;

/// Prints a line of ngspice, which has the name of its stream in front.
extern "C" fn print(line: *mut c_char, _: c_int, _: *mut c_void) -> c_int {
    if line.is_null() {
        return 0;
    }
    // SAFETY: ngspice passes a string that ends with a zero and lives as long as this call.
    let line = unsafe { CStr::from_ptr(line) }.to_string_lossy();
    let line = ["stdout ", "stderr "]
        .iter()
        .find_map(|stream| line.strip_prefix(stream))
        .unwrap_or(&line);
    // Nobody can be told when the output is closed.
    let _ = writeln!(std::io::stdout().lock(), "{line}");
    0
}

/// ngspice cannot go on after it asked to end, so neither does this process.
#[expect(
    clippy::exit,
    reason = "the callback has no way to return: ngspice ends here too"
)]
extern "C" fn leave(status: c_int, _: bool, _: bool, _: c_int, _: *mut c_void) -> c_int {
    // What is not written is lost, which the reader of the results notices.
    let _ = std::io::stdout().flush();
    std::process::exit(status)
}

/// Ends this process as soon as the one that started it is gone, which closes the standard input. A simulation can take
/// hours and would go on for nobody. `spice_run::engine` starts its worker with a pipe as the standard input.
///
/// # Errors
/// A text when no thread can be started.
pub fn end_with_host() -> Result<(), String> {
    let watch = || {
        // Nothing is ever written, so this returns at the end only.
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        leave(1, true, true, 0, std::ptr::null_mut());
    };
    let started = std::thread::Builder::new()
        .name("host".to_owned())
        .spawn(watch);
    started.map(drop).map_err(|e| e.to_string())
}

/// Loads `library` and runs each line of `commands` in it. What ngspice says goes to the standard output.
///
/// # Errors
/// A text when the library cannot be loaded, is none of ngspice, or does not start.
pub fn run(library: &Path, commands: &str) -> Result<(), String> {
    let name = library.display();
    // SAFETY: loading runs the start code of the library. The caller names the ngspice that the user installed.
    let loaded = unsafe { Library::new(library) }.map_err(|e| format!("{name}: {e}"))?;
    let missing = |e: libloading::Error| format!("{name} is not the library of ngspice: {e}");
    // SAFETY: both functions have had these types since ngspice 26, and the library stays loaded while they are used.
    let (init, command) = unsafe {
        let init = loaded.get::<Init>(b"ngSpice_Init\0").map_err(missing)?;
        let command = loaded
            .get::<RunCommand>(b"ngSpice_Command\0")
            .map_err(missing)?;
        (init, command)
    };
    // SAFETY: the callbacks are functions that live as long as the program, and the others may be left out.
    let started = unsafe {
        init(
            Some(print),
            None,
            Some(leave),
            None,
            None,
            None,
            std::ptr::null_mut(),
        )
    };
    if started != 0 {
        return Err(format!("{name} did not start ({started})"));
    }
    let models = code_models(library);
    for line in models.iter().map(String::as_str).chain(commands.lines()) {
        let line = CString::new(line).map_err(|_| "a command has a zero in it".to_owned())?;
        // ngspice may write into the text, so it gets one of its own.
        let text = line.into_raw();
        // SAFETY: `text` is a string that ends with a zero, and ngspice keeps no pointer to it.
        unsafe { command(text) };
        // SAFETY: the pointer is from `into_raw` above, and ngspice does not change the length of the text.
        drop(unsafe { CString::from_raw(text) });
    }
    // The library takes its own threads down when the process ends, not before.
    let _stays = std::mem::ManuallyDrop::new(loaded);
    Ok(())
}

/// The commands that load the code models in the folders where KiCad has them beside its library. Elsewhere the setup
/// file of ngspice loads them.
fn code_models(library: &Path) -> Vec<String> {
    let Some(folder) = library.parent() else {
        return Vec::new();
    };
    let places = ["../lib/ngspice", "ngspice", "../PlugIns/sim/ngspice"];
    let is_system = [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/usr/local/lib",
        "/opt/homebrew",
    ]
    .iter()
    .any(|system| folder.starts_with(system));
    if is_system {
        return Vec::new();
    }
    for place in places {
        let Ok(entries) = std::fs::read_dir(folder.join(place)) else {
            continue;
        };
        let files = entries.flatten().map(|e| e.path());
        let mut files: Vec<PathBuf> = files
            .filter(|f| f.extension().is_some_and(|e| e == "cm"))
            .collect();
        files.sort();
        if !files.is_empty() {
            let path = |f: &PathBuf| f.to_string_lossy().replace('\\', "/");
            return files
                .iter()
                .map(|f| format!("codemodel \"{}\"", path(f)))
                .collect();
        }
    }
    Vec::new()
}
