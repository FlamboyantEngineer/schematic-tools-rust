# Circuit simulation

`spice-run` runs a SPICE netlist in ngspice and answers questions about the results. It knows nothing of KiCad files:
[kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust) gives it the netlist and the simulator's
settings. `ngspice-host` is the small program that loads ngspice as a library.

Everything here was checked with ngspice 42, as a program and as a library, and with the netlists of KiCad 11.0.0-rc1.

## Engine

KiCad brings ngspice along as a shared library (`ngspice.dll`, `libngspice.so.0`, `libngspice.0.dylib`), not as a
program, and its API cannot run a simulation. `Engine::Library` therefore starts a worker program that loads the library,
and `Engine::Program` starts `ngspice -b`. Both run in a folder of their own that is deleted afterwards. The caller can
stop a run, and every run has a time limit. A crash of ngspice ends the worker and nothing else: the analyses behind the
one that crashed get another process. The worker ends when its standard input is closed, which happens when the host
program ends in any way (`ngspice_host::end_with_host`). `ngspice -b` has no such end.

A host program can be its own worker: call `ngspice_host::run` when it is started with an argument of its choice, and
give that argument in `Engine::Library::arguments`.

Several variants run in several processes at the same time, eight variants in each. `Engine::watched` tells how many are
done. `Job::signals` names what to keep of every variant but the first.

## Netlist

ngspice never opens a file that the netlist includes. `Deck` reads it, checks each line and puts it where the include was,
so what was checked is what runs.

| Line | What happens |
| --- | --- |
| Comments, lines that begin with `*#` among them | Left out. ngspice runs the latter as commands in some modes. |
| `.control` to `.endc` | Left out of a netlist, with a note. Refused in a file that it includes. |
| `d_process`, `d_cosim` models | Refused: ngspice starts programs or loads code for them. |
| `.include`, `.lib FILE`, `.lib FILE SECTION` | The lines of the file, or of its section. Each once. A file that is not there is an error. |
| `.lib NAME` | The start of a section when an `.endl` is behind it, a file otherwise. |
| `.tran`, `.ac`, `.dc`, `.op`, `.noise`, `.tf`, `.pz`, `.sens`, `.disto`, `.sp` | Taken out. They are the analyses when the job names none. |
| `.step`, `.temp` with several values | `Deck::sweeps`. `study::combined` makes the variants. |
| `.mc`, `.wcase` | Left out with a note. Tolerances do the same, see below. |
| `.meas` | Stays. Its values are in `Run::measures`. |
| `.model`, `.param`, `.subckt`, `.func`, `.ic`, `.options` and the like | Stay. |
| Any other line with a dot | Left out with a note, such as `.backanno` of LTspice. |

`.disto` needs to know which sources have its tones, for which schematics have no word. When no source has a `distof1`,
each source with an `AC` value gets it as its tone.

Each analysis is a run of its own, so that one that fails does not take the others with it. Each variant changes values
of elements (`C1` to `1n`), parameters of elements (`M1`, `W`), of sources (`V1`, `ampl`) or of a `.model` (`DX`, `IS`),
a `.param`, or the temperature (`TEMP`). A number in a change is read as on a schematic: `10M` is ten million, which SPICE
reads as a hundredth, and `4k7` is 4700. Numbers of the netlist itself are those of SPICE.

The currents into all pins are `i(r1)` and `i(q1:c)`, the powers `r1:power`. `.probe alli` gives the first; the powers
are asked for element by element, since ngspice 42 ignores `.probe allp`.

## Several plots

`Plot::part` names them. A `.dc` line with two sources gives a plot for each value of the second one, `.disto` one for each
harmonic or product, and `.noise` the density and the sums. The axis rises in every plot.

## Tolerances

`study` plans runs with values that are off. A `Tolerance` is a share (`5%`, `+80%/-20%`), a distance (`±0.5p`) or a range
(`-40 to 85`, for the temperature). `Spread` puts it on a value of the netlist, and a plan places each value between its
lowest (-1) and its highest (1). The first circuit of every plan is the one as drawn.

- `monte_carlo`: random places. `Normal` is a bell with three standard deviations at the ends, cut there. `Uniform` has
  every place alike. The same seed gives the same circuits on every computer.
- `corners`: every combination of ends, for up to ten values.
- `one_by_one` and `worst`: one run for each value, then the two corners that push a result furthest. It is right while
  the result only rises or only falls with each value, as in the `.WCASE` of PSpice.

`Statistics` has the extremes with their runs, the mean and the deviation of a result.

## Signals

`Wave::of` takes `V(/out)`, `V(a, b)`, `I(R1)`, `I(U1:OUT)`, `P(Q1)`, numbers, `+ - * /` and brackets. Names are those of
the schematic: ngspice has small letters, `_` for brackets in names of nets, and KiCad's letter in front of a
reference (`XU1`). `measure` gives the extremes, mean, RMS, frequency, duty cycle and edges, `response` the gain, its
-3 dB corners, and the phase where the gain is one. `harmonics` has the amplitudes at a frequency and its multiples, and the
total harmonic distortion. `envelope` has the lowest and the highest of several curves.

## Elements

`element` lists sources and basic elements with the names of their parameters in KiCad (`Sim.Params`) and in Altium (the
parameters of a `SIM` model). KiCad writes the parameters of a source in order and leaves out those that are missing, which
moves the others to a wrong place: `y1=0 y2=5 per=1m` becomes `PULSE( 0 5 1m )`, a delay of 1 ms. `Element::complete`
fills the gaps. A DC or sine voltage source takes `portnum` and `z0`, which `.sp` needs. KiCad writes them at a wrong place
for a pulse, so the table has them only for those two. ngspice 42 crashes
with fewer than two ports, which is refused before it starts. Every default of the table was exported by KiCad 11 and gave the SPICE line that it should.

The names in Altium's models come from its documentation and published libraries. They were not tried in Altium
Designer.

## Tests

`cargo test -p ngspice-host --test ngspice -- --ignored` runs circuits whose results are known from their equations. It
needs `apt install ngspice libngspice0`.
