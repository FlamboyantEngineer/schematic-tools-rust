//! `ngspice-host LIBRARY`: runs the commands in `commands.txt` of the current folder in the shared library of ngspice,
//! until they are done or the standard input is closed.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let library = std::env::args_os().nth(1).map(PathBuf::from);
    let Some(library) = library else {
        eprintln!("usage: ngspice-host LIBRARY");
        return ExitCode::from(2);
    };
    let commands =
        std::fs::read_to_string("commands.txt").map_err(|e| format!("commands.txt: {e}"));
    let commands = commands.and_then(|commands| ngspice_host::end_with_host().map(|()| commands));
    match commands.and_then(|commands| ngspice_host::run(&library, &commands)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
