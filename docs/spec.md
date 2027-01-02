# Specification

What the crate promises. Field by field reference: `cargo doc --locked --no-deps --open -p schematic-tools`.

## Symbol spec

TOML or JSON, one symbol. Unknown keys are refused. `name` and `pins` are required.

| Key | Meaning |
| --- | --- |
| `name` | Name in the library. Characters that libraries reserve are replaced. |
| `reference`, `value` | Designator prefix (`U` when absent) and value (the name when absent). |
| `description`, `datasheet`, `keywords`, `footprint` | Texts of the symbol. |
| `fields` | More fields by name, written hidden. |
| `pins` | Every pin of the package. Use `[]` for a mechanical part without pins. |
| `units` | One layout per unit: `left`, `right`, `top`, `bottom` list pins by name or number; `-` is a gap. |
| `drawing` | [Artwork](#artwork) and wire ends in place of the box and its layout. |
| `shapes` | Shapes over the box, each in its `unit`. Not with `drawing`. |
| `simulation` | The simulation model. |

A pin has `numbers` (several are drawn stacked as one pin), `name`, `kind`, and optionally `group`,
`side`, `unit`, `inverted`, `clock`, `pads`, `hidden` and `hidden_net`. `kind` is one of `input`, `output`, `bidirectional`,
`tri_state`, `open_drain`, `open_emitter`, `power_input`, `power_output`, `passive` and
`no_connect`.

- Without `units`, pins go by function: inputs left, outputs right, supplies on top, grounds at
  the bottom.
- Pins sit on the 2.54 mm grid that KiCad and Altium share. `symbol::build_with` takes a `Style` with
  another distance between pins (`pitch`), pin length and text height, each from 0.127 to 25.4 mm (the
  length from 0); the body is a whole number of `pitch` large.
- `pads` are the pads of the footprint that a pin goes to, when they are not the one of its number. A
  pin with several numbers has no `pads`: they are its numbers.
- `hidden` leaves a pin out on the sheet. `hidden_net` is the net it is on there without a wire, which
  only Altium has.
- A layout and a simulation model find a pin by its number, then by its name as written, and only then
  by its name without bars: `Q` is not `~{Q}` when the part has both, and `EN` finds a lone `~{EN}`.
  A simulation model also looks past case and separators, last of all.
- A ground is a name with a word for ground in it (`AGND1`, `VSSA`, `GND_REF`, `VEE`), `V-`, or a name
  of the exposed pad alone (`EP`, `THERMAL_PAD`). A signal about one, such as `GND_SENSE` or
  `THERMAL_ALERT`, is none.
- `~{…}` in a name is an overbar.
- A pin without a name is named by its first number.
- Of a stack only the first pin is shown. The hidden ones of an output or a supply are passive:
  KiCad would join a hidden power input to the global net of its name.
- Blanks around a pin number mean nothing; a number with a blank inside is refused.
- In a layout, what is the number of one pin and the name of another (a ball `A1` and an address
  `A1`) means the number, with a warning unless the other pin has its own entry.

`PinKind::label` names a kind for people, such as `Open drain`.

`symbol::check` compares names with types and marks without drawing: a supply that is no power pin,
an `NC` that is not `no_connect`, a name that repeats the number, an active-low name without a mark, an
integrated circuit whose pins are all passive. `build` gives the same warnings. A symbol of a library is
checked by what `edit::describe` gives.

`pads::pad_map` compares the pads that the pins of all units go to with the pads of a footprint, both as
a library reader gives them. It lists pins without a pad, pads without a pin and pads that pins of
different numbers go to. Holes without copper and pads without a number do not count.
`pads::pad_map_for_numbers` makes the same comparison with the land numbers alone. The caller
leaves out non-plated holes. Both functions trim the pin and pad numbers and count repeated lands
once. A pin repeated on several units is still one pin.

## Notes and errors

Warnings are `ecad_model::Diagnostic`: a message for people, a code that stays when the words change
(`codes` lists all), the numbers of the pins or the names it is about as `items`, and for a SPICE file the
line. `Error` tells apart what a program acts on: an edit that changes nothing (`NoChange`), a pin that is
not there (`UnknownPin`), nodes without a pin (`UnmappedNodes`), a model that is not there
(`UnknownModel`) and an encrypted file (`Encrypted`).

## Artwork

With `drawing`, the given graphics and wire ends replace the automatic layout. `units` and the pin keys
`group` and `side` are then an error. The `unit` of pins and of shapes, 1 when absent, makes several
units; each has a pin and is drawn about its own origin. Pin checks, electrical types, stacked pins,
fields and the simulation model stay those of any symbol.
[resistor.json](../examples/symbols/resistor.json) is a complete example.

- `drawing.pins` has one placement for each entry in `pins`, from 0 to 4096.
  A mechanical drawing has two empty pin lists and at least one shape.
  `number` is the first number of that entry. The order of placements does not matter.
  Missing, repeated and unknown placements are errors.
- The wire connects at `at`, a point `[x, y]` in millimetres, X right and
  Y up. The pin extends from there toward the body in `direction` (`right`, `up`, `left`
  or `down`) by `length` (0 to 500 mm). Drawing coordinates range from -500 to 500 mm on
  each axis. Coordinates are converted to integer nanometres without snapping to a grid.
- Stacked pins share one placement. Separate placements in one unit must have distinct
  wire ends.
- `drawing.showPinNames` and `drawing.showPinNumbers` default to `false`.
  They control the labels independently of the electrical names and numbers.
- With one or more pins all pointing up or down, the reference and value go to the right
  of the symbol. Otherwise the reference goes above and the value below.

The caller checks that the body ends of the pins meet the artwork and that labels are clear.

- `drawing.shapes` contains 1 to 1024 shapes in drawing order.
  Each `kind` takes the geometry below. Points use the same units and axes as pins.

| `kind` | Geometry |
| --- | --- |
| `line` | Two distinct points, `start` and `end` |
| `polyline` | An open path of 2 to 4096 `points` |
| `polygon` | A closed path of 3 to 4096 `points` with nonzero signed area |
| `rect` | Opposite corners `start` and `end` with nonzero width and height, and `cornerRadius` from 0 (default) to half the shorter side |
| `circle` | `center` and `radius` |
| `arc` | `center`, `radius`, `startAngle` and `sweep` |

- `width` is the stroke width in millimetres, from 0.001 to 5, with a
  default of 0.254. `stroke` is the colour of the line, that of the theme by
  default. Polygons, rectangles and circles accept `fill` of `none` (default), `outline`,
  `background` or a colour. Both accept `#rgb`, `#rrggbb` and `#rrggbbaa` with an alpha channel.
  Open paths cannot be filled.
- Consecutive vertices must differ. All polylines and polygons together
  may have at most 16384 vertices.
- A radius is 0.001 to 500 mm. An arc starts at `startAngle`, from -360 to
  360 degrees measured counter-clockwise from positive X. A positive `sweep` runs
  counter-clockwise, a negative one clockwise. Its magnitude must be greater than zero
  and less than 360 degrees.

  `shape::Primitive` is one shape for other drawings too.

For an LED, draw the diode with a polygon, a bar on the cathode side and two outward
arrows. Check the pin numbers against the footprint and the polarity against the datasheet.

## Schemas

`symbol::schema`, `edit::schema` and `simulation::schema` give the JSON Schema of `SymbolSpec`,
`SymbolEdit` and `Simulation`. They have every field of the type and no other. `symbol::drawing_schema`
is that of the `drawing` field alone. A schema does not say whether the geometry can be drawn: `build`
does.

## Edits

`edit::SymbolEdit` holds only what changes: what is absent stays. A field set to null is removed.
The description and the datasheet change in every copy that a reader gives. `edit::describe` takes the
description from `SchSymbol::description` of `ecad-model`; an empty one or `~` does not count.

- `fields` can also set the symbol's own reference, value and footprint, by the names the tool has
  for them: `Reference`, `Value` and `Footprint`, in Altium `Designator` and `Comment`. The
  reference and the value cannot be removed. Their drawn texts follow a change.
- `pins` finds pins by the number they have now, so numbers can be swapped in one edit. When
  several pins of a unit have that number, all of them change, with a warning.
- A KiCad stack (`Pin::stack`) keeps its list of numbers unless the edit changes or removes one of its
  pins; then each pin has only its own number.
- Simulation nodes follow their pins when numbers change, including swaps. Removing a connected
  pin requires a new simulation mapping in the same edit, even if another pin takes that number.
  The edit must not connect two nodes to one number, even on different units.
- The `Sim.Pins` field of a KiCad symbol follows in the same way, unless the edit sets it. The node of a
  removed pin is open then, with a warning.
- `pads`, `hidden` and `hidden_net` change as in a spec: an empty list is the pad of the number again, and
  an empty net none.
- A pin that is named by its number is named by the new one; an empty name gives the number.
- On an ordinary symbol, adding a hidden power input, hiding a power input or making a hidden
  pin a power input makes it passive with a warning. This avoids an implicit global net in KiCad.
  An explicit Altium `hidden_net` stays in place. Other edits preserve an existing hidden supply.
  A KiCad power symbol keeps its power inputs even when hidden so its value still names the
  local or global net.
- A new pin takes its drawing style from a neighbour and starts with an empty description
  and no custom properties.
- `add_pins` and a new `side` use the next free place on that side, or `at` in millimetres. At a
  free place a pin is as long as its neighbours there, so it ends on the body, and as far from the last
  one as the closest two pins on that side are from each other, 2.54 mm when there are less than two.
  When the other pins end on the 1.27 mm grid of wires, a new one is made long enough to end on it too.
- The body grows when a pin needs room. Pins on an edge that moves go with it, with a warning, and
  so do visible fields beyond it. Units with the same body grow alike.
- `remove_shapes` takes out shapes before all else, and `add_shapes` draws the graphics of
  [Artwork](#artwork) last, over what is there. A shape is named by its index in
  `edit::describe_shapes`, through all units. An unknown index is an error.
- `edit::describe_shapes` gives each shape with its unit, geometry, line width, colours and fill, in the words of
  `add_shapes`. A shape that has none, such as an ellipse, has the box around it.
- Refused: unknown pins, a new pin number that is empty or has a blank inside, a number that
  another pin of any unit has (one pin that units share, or numbers that were double before, may
  stay), removing all pins when there are no graphics, a place more than 1000 mm out, and an edit
  that changes nothing.
- `edit::changes` lists what is different between two versions of a symbol as data (`Change`,
  `PinChange`), each with a line for people.

## Simulation

- `model` names a `.subckt` or `.model` in `file` or `text`; `element` is `R`, `C` or `L` without
  a model.
- Every node goes to a pin: by name when they agree, else by `pins`. An empty pin leaves the node
  open. A node without either is an error. A node may only be mapped once, even across spellings
  that differ in ASCII case. Both `Simulation::resolve` and `symbol::build` trim the pin numbers
  returned in the model.
- The result holds the chosen model and what it uses, no more.
- A MOSFET `.model` (`NMOS`, `PMOS`) has a fourth node, the bulk `B`. Most packages tie it to the source:
  give `B` the pin of `S`. A pin map cannot have a pin twice, so the text then gets a subcircuit with the
  name of the model and the nodes `D G S` around it. Its parameters stay on the enclosed `.model`
  alone. An open bulk gives a warning.
- Encrypted models are refused, and so is a model that several HSPICE `.lib` sections define.
- What is the number of one pin and the name of another means the number, with a warning.
- A `µ` or `μ` after a number gives a warning, even with a space between them, since some
  simulators ignore it. So does U+FFFD, the mark that a wrong decoding leaves in its place.
  The model report and the symbol ignore these characters in comments.
- `Simulation::take_in` puts the chosen model with what it uses into `text`, from the bytes of a file
  in any encoding and the files it includes, which the caller opens. A text that is there stays, and a
  plain element takes none. An error about a missing model names the included files that were not given.
- `model_file::ModelFile` tells IBIS from SPICE by what is in a file.
- `simulation::is_model_file` knows SPICE and IBIS files by the ending of their name, in any case.

## SPICE files

Names are the same in any case. A file is UTF-8, UTF-16 or Windows-1252, with or without a
byte-order mark; lines end at `\n`, `\r\n` or a lone `\r`. `spice::Library::read` and `to_bytes`
keep the encoding, so bytes that no edit touches stay. Windows-1252 edits reject characters
without a matching byte. A byte-order mark does not hide a binary file marker. Model files and
their includes are checked for binary headers before selecting a library section or reading IBIS data.

- Outside quotes and braces, `;` starts a comment, and so does `$` after a blank. A `$` with a name behind it, such as
  PSpice's `$N_0001` and `$G_DPWR`, is a node, except at the start of a line and in a file with
  HSPICE sections (`.endl`).
- A model is looked for in the subcircuit that uses it, then in those around it, then in the file.
  Local model names can repeat in distinct subcircuits even if these have the same local name.
- Devices that name a model: `X D Q J Z M S W`, `R C L` (before or after the value), `K` (after the
  coupling), `O` and `A` (the last word), and `U N P Y T` with any number of nodes. In a digital device,
  an `O` or `N` with `DGTLNET=` and a `uio` model, which names its converters in quotes, a name
  counts only when the file has a model of that kind: `IO_STD` is built in, not missing. For `R C L` a
  name that a `.param` or a subcircuit has is a value.
- A name that the file does not have is missing in the model that uses it and in up to 64
  (`MAX_NESTING`) subcircuits around it, always in the outermost.
- Nodes after `OPTIONAL:` are not in the node list; an instance may connect them or not.
- `extract` takes a model with what it uses, the file's own `.param` or `.params`, `.func`,
  `.global` and `.option` in every spelling (`.opt`, `.options`), and those of the model's own library
  section. Refused: an encrypted file, a model that several sections define, and one that needs a
  parameter only another section has.
- `set_param` and `rename` change only the value or name itself. Refused: a value spread over
  lines, a new name that does not read back as one, and an edit that the model would not have
  afterwards because of an open bracket or quote. The file is then as it was.
- `rename` leaves nodes, parameters and the models of a subcircuit that have the same name. A model
  that several sections define gets the new name in each.
- `Library::read_with` puts each file that `.include` or `.lib "file" section` names in place of the line,
  below the folder of the file that names it. A section argument also identifies an unquoted file
  with no extension. Include paths, section arguments and section delimiters can continue on
  `+` lines across comments and blank lines. HSPICE section headers allow trailing comments.
  When a section is included or extracted, a comment such as `$ports` becomes `$ ports` so it
  remains a comment outside the section. Encryption markers on replaced include lines or the
  selected section's delimiters stay in the expanded text as comments, including those on
  continuation lines. Markers in skipped sections do not come along.
  `Library::with_includes` expands includes on a library already read.
  The caller opens the files. A file comes in once. What is
  not given stays an include, with an error in `check`. Refused: files that include each other in a circle,
  more than 16 deep, more than 1024 files or 64 MiB together, and a section that is not there.
- A report on one model warns about a `.temp` line and about includes that were not read, which do not go
  along.
- `check` warns about `µ` in a value, and about U+FFFD after a number.
- `report` lists the models that are not inside a subcircuit, with the dialect and the remarks. With
  a name it has that model, its text and its remarks only. Both `report` and `extract` give the
  line of an encryption marker before looking up a model, even when its name is unknown.

## IBIS files

`ibis::Ibis::parse` gives the components with their pins, the buffer models with their kind, and the model
selectors. `Ibis::buffers` gives the buffers a pin can have, through its selector when it names one.
Power, ground and unconnected pins have no buffer. Reading ends at `[End]`.

## Command line

- Model files are read in any encoding named under "SPICE files".
- An encrypted file is refused: `schtool models` reports the file and the line of the encryption
  marker, neither lists nor extracts a model of that file, and exits with 1. Other files of the
  same run are still listed.
- Included files are read from the folder of the file that names them, with either slash.
- `schtool models` lists an IBIS file with its pins and the kinds of their buffers.
- `--json` prints one list for all files: `file`, `format` (`spice` or `ibis`), and `report` or `ibis` as the
  library gives them. A file that failed has `file` and `error`.
- `--strict` exits with 1 when a model does not simulate, that is when a remark is an error. Without it only
  a file that cannot be read fails.
- A KiCad symbol names its model file by the path from the project, with `/`: the folder `--project`, else
  the nearest folder above the library with a `.kicad_pro` file, else the current folder.
- `schtool symbol` writes nothing unless every symbol can be added to every library named. A
  damaged Altium library is not changed.
- What a library cannot hold as given is reported, and the rest is added: such as a field that
  KiCad takes for one of its own (`datasheet` beside `Datasheet`), fields that only a replaced
  symbol had, and pins more than 8.3 m from the origin in Altium.
- The model goes into a file beside the library, named after the model. A file that a spec of the
  run reads is never written over: the model then goes to `<symbol>.<model>` beside it. Any other
  file with other content is replaced only with `--replace`, and two symbols of one run that need
  different models in one file are refused.
- Without files, or with unknown options, `schtool` shows its usage and exits with 2; it exits with
  1 when any file failed.
