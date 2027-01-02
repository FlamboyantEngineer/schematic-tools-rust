# Circuit simulation

`spice-run` runs a SPICE netlist in ngspice and answers questions about the results. It knows nothing of KiCad files:
[kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust) gives it the netlist and the simulator's
settings. `ngspice-host` is the small program that loads ngspice as a library.

Everything here was checked with ngspice 42, as a program and as a library, and with the netlists of KiCad 11.0.0-rc1.

## Engine

KiCad brings ngspice along as a shared library (`ngspice.dll`, `libngspice.so.0`, `libngspice.0.dylib`), not as a
program, and its API cannot run a simulation. `Engine::Library` therefore starts a worker program that loads the library,
and `Engine::Program` starts `ngspice -b -o`, whose log has the errors at the run that they belong to. Both run in a folder of their own that is deleted afterwards. The caller can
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
a `.param`, the temperature (`TEMP`), which takes the place of a `.temp` line, or the voltage that a net starts with (`V(/out)`). A number in a change is read as on a schematic: `10M` is ten million, which SPICE
reads as a hundredth, and `4k7` is 4700. Numbers of the netlist itself are those of SPICE.
The value of `R9 a b R='time < 5m ? 1G : 10m'` is the whole formula. `Deck::is_behavioral` tells such values.

Frequencies that fall, as in `.ac dec 20 10 10M`, are refused before the start: ngspice runs another range then, gives nothing
or crashes. Other settings that it does not take give a note, `spice.run.defaults`.

ngspice takes a net that the circuit does not have as a new one, and gives 0 for it in `.noise`, `.tf` and `.sens`. So the nets and
sources in the line of an analysis get the names of the netlist (`Net-(C1-Pad1)` is `Net-_C1-Pad1_`, `BT1` is `VBT1`), and one
that is not there is refused. A resistor value or source option alone cannot name a net. Nets called `DC` or `AC` keep their
names when the source values change. In a transient a source with `SIN`, `PULSE` or another function of time does not use its DC value:
a change of it gives a note, `spice.run.no-effect`, with the parameters to change instead. In all other analyses a change of a
parameter of that function, such as `V1.ampl`, gives this note, unless the source has no DC value and ngspice takes that of the
function at the start.

The currents into all pins are `i(r1)` and `i(q1:c)`, the powers `r1:power`. `.probe alli` gives the first; the powers
are asked for element by element, since ngspice 42 ignores `.probe allp`.

## Several plots

`Plot::part` names them. A `.dc` line with two sources gives a plot for each value of the second one, `.disto` one for each
harmonic or product, and `.noise` the density and the sums. The axis rises in every plot.

## Tolerances

`study` plans runs with values that are off. A `Tolerance` is a share (`5%`, `+80%/-20%`), a distance (`±0.5p`) or a range
(`-40 to 85`, for the temperature). `5` alone is refused, for it could be a share or a distance. So is a tolerance that makes
a resistor, capacitor or inductor zero or less. `Spread` puts it on a value of the netlist, and a plan places each value between its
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

The field reader and the symbol editor share the rules for `Sim.Pins` and `Sim.Params` with KiCad
Tools. Spaces around `=` are optional. A double-quoted name or value can contain spaces, equals
signs and escaped quotes. Editing a pin preserves unrelated entries.

`element` lists sources and basic elements with the names of their parameters in KiCad (`Sim.Params`) and in Altium (the
parameters of a `SIM` model). KiCad writes the parameters of a source in order and leaves out those that are missing, which
moves the others to a wrong place: `y1=0 y2=5 per=1m` becomes `PULSE( 0 5 1m )`, a delay of 1 ms. `Element::complete`
fills the gaps. A DC or sine voltage source takes `portnum` and `z0`, which `.sp` needs. KiCad writes them at a wrong place
for a pulse, so the table has them only for those two. ngspice 42 crashes
with fewer than two ports, which is refused before it starts. Every default of the table was exported by KiCad 11 and gave the SPICE line that it should.

The names in Altium's models come from its documentation and published libraries. They were not tried in Altium
Designer.

## Initial conditions

| Given as | Counts |
| --- | --- |
| Initial voltage of a capacitor, initial current of an inductor (`C1`, `ic`) | In `.tran … uic` only. ngspice ignores it without a word otherwise, and `Run::notes` says so. |
| `.ic V(/out)=3` on the schematic, or a change of `V(/out)` | In every `.tran`: with `uic` as the start, without it held while the operating point is found. |
| `.nodeset V(/out)=3` | As a first guess of the operating point. |

KiCad has no field for the initial voltage of a capacitor. With `c=1u ic=5` it writes both as they are, which ngspice
reads, but it leaves the `C` out in front of a name such as `U1`. `c="1u ic=5"` gives the right line, so
`Element::kicad_fields` writes that, and `read_kicad` takes both. ngspice reads such a text itself, so its numbers are
written for SPICE: `10M` as `1e7`. Changing the initial voltage of a net affects the top level only.
A net with the same name inside a subcircuit keeps its own initial voltage. A net of `.ic` or `.nodeset` that is not in the circuit gives a note.

## Switches

| Element | In KiCad | Notes |
| --- | --- | --- |
| `voltage-controlled-switch` | `SW`, `V` | The initial state (`ic=on`) counts while the control is inside of the hysteresis. |
| `current-controlled-switch` | `R`, `=` with `R='i(V1) > 10m ? 10m : 1G'` | It names the voltage source that measures the current, which has no default, and has no hysteresis. |
| `timed-switch` | `R`, `=` with `R='time < 1m ? 1G : 10m'` | It can change back at a second time. |

KiCad 11.0.0-rc1 has a switch that a current controls (`SW`, `I`), but its netlist lacks the name of the measuring source and the
nets of the control pins. A missing source at the top level gives `Error::Circuit`. A subcircuit can have its own
measuring source. The two formulas are resistors for KiCad, so its own simulator runs them as well. `read_kicad` finds
the switch in the formula and keeps any other parameters in `Sim.Params`. If a separate parameter has the same name as
a switch setting, `read_kicad` leaves the resistor as is to avoid changing its meaning. The formula of a resistor has to be in
`R='…'`: KiCad writes the text as it is, and ngspice does not read a bare formula.

`VSWITCH` and `ISWITCH` are models of PSpice, which ngspice reads only in a mode for PSpice. `Deck::compatibility` adds that
mode to the one that was asked for, and `Run::notes` says so.

Altium's own switches, and its parts for initial conditions (`.IC`, `.NS`), are not in the table: how its files name them
was not found in its documentation.

## Tests

`cargo test -p ngspice-host --test ngspice -- --ignored` runs circuits whose results are known from their equations. It
needs `apt install ngspice libngspice0`.
