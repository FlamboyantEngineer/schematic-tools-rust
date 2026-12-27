# schematic-tools-rust

Schematic symbols with their simulation models, for KiCad and Altium libraries.

<img src="docs/tps1689.png" width="320" alt="Symbol of a TPS1689 drawn from its pin list">

- `crates/schematic-tools` (`schematic-tools`): the library. `symbol` draws a symbol from a pin
  list, `spice` reads, checks and edits SPICE model files, `simulation` connects a model to a
  symbol's pins, `ibis` reads IBIS files, `edit` changes symbols of a library, and `pads` compares a
  symbol with a footprint.
- `crates/schematic-cli` (binary `schtool`): the command line.

```sh
schtool symbol part.toml --kicad lib/Parts.kicad_sym --altium lib/Parts.SchLib
schtool models vendor.lib                 # models, nodes, and what keeps them from simulating
schtool models vendor.lib --extract AMP1  # one model with everything it needs
schtool models models/* --json --strict   # the same as data, and exit code 1 when one cannot simulate
```

The [specification](docs/spec.md) lists the input and the rules. `python ../pcb-dev.py schematic doc --open -p
schematic-tools` has the API.

## Install

The library is not on crates.io. Check it out next to
[pcb-viewer-rust](https://github.com/FlamboyantEngineer/pcb-viewer-rust), which holds `ecad-model`,
[kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust),
[altium-tools-rust](https://github.com/FlamboyantEngineer/altium-tools-rust) and
[rusty-components](https://github.com/FlamboyantEngineer/rusty-components):

```toml
[dependencies]
schematic-tools = { path = "../schematic-tools-rust/crates/schematic-tools" }
kicad-tools = { path = "../kicad-tools-rust" }     # to write KiCad libraries
altium-tools = { path = "../altium-tools-rust" }   # to write Altium libraries
```

It needs Rust 1.95 or newer, reads and writes no files itself and builds for WebAssembly. The feature
`toml`, on by default, reads specs as TOML; JSON always works.

## Example

Take a model out of a vendor file, attach it to a symbol and add the symbol to a KiCad library:

```rust
use schematic_tools::simulation::Simulation;
use schematic_tools::symbol::{SymbolSpec, build};

let vendor = b".subckt AMP1 inp inn vcc gnd out
E1 out gnd inp inn 100k
.ends";
let mut spec = SymbolSpec::from_toml(r#"
    name = "AMP1"
    pins = [
      { numbers = ["1"], name = "OUT", kind = "output" },
      { numbers = ["2"], name = "GND", kind = "power_input" },
      { numbers = ["3"], name = "IN+", kind = "input" },
      { numbers = ["4"], name = "IN-", kind = "input" },
      { numbers = ["5"], name = "VCC", kind = "power_input" },
    ]
"#)?;
let mut model = Simulation {
    model: "AMP1".into(),
    pins: [("inp".into(), "IN+".into()), ("inn".into(), "IN-".into())].into(),
    ..Simulation::default()
};
// The second argument opens the files that the vendor's file includes.
model.take_in(vendor, &mut |_name| None)?;
spec.simulation = Some(model);

let drawn = build(&spec)?;
for note in &drawn.warnings {
    println!("{}: {}", note.code, note.message);
}
let library = kicad_tools::library::put_symbol(None, &drawn.symbol, false)?;
assert!(library.text.contains("Sim.Pins"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Symbols

A spec (TOML or JSON) lists every pin with its number, name and type; see
[ti-tps1689.toml](examples/symbols/ti-tps1689.toml). Without `units` the pins are grouped by
function: inputs left, outputs right, supplies on top, grounds at the bottom. With `units` they go
where the datasheet's own symbol has them. Active-low pins get an overbar (`~{NAME}`) or a bubble
(`inverted`). The result warns about types or inversions that do not go with a pin's name; every warning has a code and
the pins it is about.
A pin without a name, as on most connectors, is named by its number: 1, 2, 3.
With `drawing` a symbol has artwork of its own in place of the box, such as a resistor's zigzag or an
op-amp's triangle: lines, polygons, rectangles, circles and arcs, with every wire end where you put it
([resistor.json](examples/symbols/resistor.json)). `shapes` draws over the automatic box.
For a mechanical part such as a spacer, use `pins = []` to draw a body with a reference and value.

`edit::apply` changes a symbol that a library reader gave: its name, fields, pins, shapes and
simulation model. A new pin goes to the next free place on its side and the body grows with it.
`edit::describe` turns a symbol of a library back into a spec, and `edit::changes` lists what is
different between two versions.

## Simulation models

```toml
[simulation]
model = "AMP1"             # a .subckt or .model
file = "vendor.lib"        # or `text` with the SPICE itself
pins = { inp = "IN+", inn = "4", temp = "" }  # model node to pin name or number; "" leaves it open
params = { GAIN = "100k" }
```

Nodes named like a pin need no entry. A resistor, capacitor or inductor needs no model:
`element = "R"` with `params = { value = "4k7" }`. Only the chosen model and what it uses go along.
Files that the model file includes are read too. For a MOSFET `.model` in a package with three pins, give
the bulk `B` the pin of `S`. The model file is named after the model. `schtool` never writes over the file it read the model
from, and over another file with other content only with `--replace`.

| | KiCad | Altium |
| --- | --- | --- |
| In the symbol | `Sim.*` fields | a SIM model with pin map, netlist template and parameters |
| Model file | beside the library, named by its path from the project | the same file; add it to the project |

A model is not put inside a KiCad symbol: KiCad 9 to 11 do not find files embedded in a symbol when
they simulate. The netlists of KiCad 9, 10 and 11 were checked with subcircuits, transistors and
plain elements, and simulated with ngspice. The Altium records follow those of real schematics and
have not been opened in Altium Designer yet.

On Windows 11, KiCad CLI 11.0.0-rc1 plotted eight generated symbols and exported a SPICE netlist
from a project with spaces in its path. The netlist preserved the transistor pin map, reordered
subcircuit nodes, an open node, gain parameters and R, L and C values. For the example amplifier,
enable PSpice compatibility in ngspice 47 so that `LIMIT` clips the output as intended.

`schtool models` lists and extracts nothing of a file with an encryption marker: it reports the
file and line, and fails.

For checks in CI, `--json` prints the list as data and `--strict` fails when a model cannot simulate.

SPICE, PSpice, LTspice and HSPICE files are read. Encrypted models are refused, since only the
simulator they were made for can run them. IBIS files are read to check a pin table; they describe
buffers for signal integrity and are not attached to symbols.

## Building

Use Python 3.11+ and check `python ../pcb-dev.py --help` for `schematic` before local builds.
With v2.2, local development and tests reuse shared incremental outputs.
Use `python ../pcb-dev.py schematic --full-debug test` when debugging.
Inspect storage with `python ../pcb-dev.py storage`. For CI or standalone work with the sibling
viewer available, replace `python ../pcb-dev.py schematic` with `python scripts/clean-build.py`
and pass `--locked` to each stage. This explicitly cleans the private target once per
invocation. Chain stages with `:::` to reuse intermediates. See [AGENTS.md](AGENTS.md).

Use `python ../pcb-dev.py schematic --preview check` to inspect the shared path
without creating a local target. Run `python ../pcb-dev.py schematic test -p schtool`
to check both library formats. Each CLI test writes to a new directory. With
the viewer fixture manager the directory is inside a marked run in this checkout.
The next managed test can recover recognized files left by an interrupted run
after checking the lease. An older standalone runner uses a fresh temporary
directory per test. Leave unfamiliar files and previous exports alone.

Clone [pcb-viewer-rust](https://github.com/FlamboyantEngineer/pcb-viewer-rust),
[kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust),
[altium-tools-rust](https://github.com/FlamboyantEngineer/altium-tools-rust) and
[rusty-components](https://github.com/FlamboyantEngineer/rusty-components) (`dev` branches) beside
this repository.

```sh
cargo fmt --all --check
python ../pcb-dev.py schematic clippy --locked --all-targets -- -D warnings
python ../pcb-dev.py schematic test --locked
```

## License

MIT or Apache-2.0, at your option: [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE).
