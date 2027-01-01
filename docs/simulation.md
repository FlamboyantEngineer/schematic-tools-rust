# Circuit simulation

`spice-run` runs a SPICE netlist in ngspice and answers questions about the results. It knows nothing of KiCad files:
[kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust) gives it the netlist and the simulator's
settings. `ngspice-host` is the small program that loads ngspice as a library.

Everything here was checked with ngspice 42, as a program and as a library, and with the netlists of KiCad 11.0.0-rc1.

## Engine

KiCad brings ngspice along as a shared library (`ngspice.dll`, `libngspice.so.0`, `libngspice.0.dylib`), not as a
program, and its API cannot run a simulation. `Engine::Library` therefore starts a worker program that loads the library,
and `Engine::Program` starts `ngspice -b`. Both run in a folder of their own that is deleted afterwards. The caller can
stop a run, and every run has a time limit. A crash of ngspice ends the worker and nothing else.

A host program can be its own worker: call `ngspice_host::run` when it is started with an argument of its choice, and
give that argument in `Engine::Library::arguments`.

## Netlist

| Line | What happens |
| --- | --- |
| `.control` to `.endc` | Left out of a netlist, with a note. Refused in a file that it includes. |
| `d_process`, `d_cosim` models | Refused: ngspice starts programs or loads code for them. |
| `.include`, `.lib` | Read over all levels for the checks. A file that is not there is an error. |
| `.tran`, `.ac`, `.dc`, `.op`, `.noise`, `.tf`, `.pz`, `.sens`, `.disto`, `.sp` | Taken out. They are the analyses when the job names none. |
| `.step` | Left out with a note, since ngspice has none. Variants of the job do the same. |
| `.meas` | Stays. Its values are in `Run::measures`. |

Each analysis is a run of its own, so that one that fails does not take the others with it. Each variant changes values
of elements (`C1` to `1n`), parameters of elements (`M1`, `W`) or a `.param`.

The currents into all pins are `i(r1)` and `i(q1:c)`, the powers `r1:power`. `.probe alli` gives the first; the powers
are asked for element by element, since ngspice 42 ignores `.probe allp`.

## Signals

`Wave::of` takes `V(/out)`, `V(a, b)`, `I(R1)`, `I(U1:OUT)`, `P(Q1)`, numbers, `+ - * /` and brackets. Names are those of
the schematic: ngspice has small letters, `_` for brackets in names of nets, and KiCad's letter in front of a
reference (`XU1`). `measure` gives the extremes, mean, RMS, frequency, duty cycle and edges, `response` the gain, its
-3 dB corners, and the phase where the gain is one.

## Elements

`element` lists sources and basic elements with the names of their parameters in KiCad (`Sim.Params`) and in Altium (the
parameters of a `SIM` model). KiCad writes the parameters of a source in order and leaves out those that are missing, which
moves the others to a wrong place: `y1=0 y2=5 per=1m` becomes `PULSE( 0 5 1m )`, a delay of 1 ms. `Element::complete`
fills the gaps. Every default of the table was exported by KiCad 11 and gave the SPICE line that it should.

The names in Altium's models come from its documentation and published libraries. They were not tried in Altium
Designer.

## Tests

`cargo test -p ngspice-host --test ngspice -- --ignored` runs circuits whose results are known from their equations. It
needs `apt install ngspice libngspice0`.
