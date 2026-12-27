# Specification

What the crate promises. Field by field reference: `python ../pcb-dev.py schematic doc --open -p schematic-tools`.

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
| `simulation` | The simulation model. |

A pin has `numbers` (several are drawn stacked as one pin), `name`, `kind`, and optionally `group`,
`side`, `unit`, `inverted` and `clock`. `kind` is one of `input`, `output`, `bidirectional`,
`tri_state`, `open_drain`, `open_emitter`, `power_input`, `power_output`, `passive` and
`no_connect`.

- Without `units`, pins go by function: inputs left, outputs right, supplies on top, grounds at
  the bottom.
- Pins sit on the 2.54 mm grid that KiCad and Altium share.
- `~{…}` in a name is an overbar.
- A pin without a name is named by its first number.
- Of a stack only the first pin is shown. The hidden ones of an output or a supply are passive:
  KiCad would join a hidden power input to the global net of its name.
- Blanks around a pin number mean nothing; a number with a blank inside is refused.
- In a layout, what is the number of one pin and the name of another (a ball `A1` and an address
  `A1`) means the number, with a warning unless the other pin has its own entry.

`PinKind::label` names a kind for people, such as `Open drain`.

## Schemas

`symbol::schema`, `edit::schema` and `simulation::schema` give the JSON Schema of `SymbolSpec`,
`SymbolEdit` and `Simulation`. They have every field of the type and no other.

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
- A pin that is named by its number is named by the new one; an empty name gives the number.
- A hidden pin does not become a power input: it gets passive, with a warning.
- `add_pins` and a new `side` use the next free place on that side, or `at` in millimetres. At a
  free place a pin is as long as its neighbours there, so it ends on the body.
- The body grows when a pin needs room. Pins on an edge that moves go with it, with a warning, and
  so do visible fields beyond it. Units with the same body grow alike.
- Refused: unknown pins, a new pin number that is empty or has a blank inside, a number that
  another pin of any unit has (one pin that units share, or numbers that were double before, may
  stay), removing all pins when there are no graphics, a place more than 1000 mm out, and an edit
  that changes nothing.

## Simulation

- `model` names a `.subckt` or `.model` in `file` or `text`; `element` is `R`, `C` or `L` without
  a model.
- Every node goes to a pin: by name when they agree, else by `pins`. An empty pin leaves the node
  open. A node without either is an error. A node may only be mapped once, even across spellings
  that differ in ASCII case.
- The result holds the chosen model and what it uses, no more.
- Encrypted models are refused, and so is a model that several HSPICE `.lib` sections define.
- What is the number of one pin and the name of another means the number, with a warning.
- A `µ` in a value gives a warning, since not every simulator reads it as micro. So does U+FFFD, the
  mark that a wrong decoding leaves in its place.
- `Simulation::take_in` puts the chosen model with what it uses into `text`, from the bytes of a file
  in any encoding. A text that is there stays, and a plain element takes none.
- `simulation::is_model_file` knows SPICE and IBIS files by the ending of their name, in any case.

## SPICE files

Names are the same in any case. A file is UTF-8, UTF-16 or Windows-1252, with or without a
byte-order mark; lines end at `\n`, `\r\n` or a lone `\r`. `spice::Library::read` and `to_bytes`
keep the encoding, so bytes that no edit touches stay.

- `;` starts a comment, and so does `$` after a blank. A `$` with a name behind it, such as
  PSpice's `$N_0001` and `$G_DPWR`, is a node, except at the start of a line and in a file with
  HSPICE sections (`.endl`).
- A model is looked for in the subcircuit that uses it, then in those around it, then in the file.
- Devices that name a model: `X D Q J Z M S W`, `R C L` (before or after the value), `K` (after the
  coupling), `O` and `A` (the last word). For `R C L` a name that a `.param` or a subcircuit has is
  a value.
- A name that the file does not have is missing in the model that uses it and in up to 64
  (`MAX_NESTING`) subcircuits around it, always in the outermost.
- Nodes after `OPTIONAL:` are not in the node list; an instance may connect them or not.
- `extract` takes a model with what it uses, the file's own `.param`, `.func`, `.global` and
  `.options`, and those of the model's own library section. Refused: an encrypted file, a model
  that several sections define, and one that needs a parameter only another section has.
- `set_param` and `rename` change only the value or name itself. Refused: a value spread over
  lines, a new name that does not read back as one, and an edit that the model would not have
  afterwards because of an open bracket or quote. The file is then as it was.
- `rename` leaves nodes, parameters and the models of a subcircuit that have the same name. A model
  that several sections define gets the new name in each.
- `check` warns about `µ` in a value, and about U+FFFD after a number.
- `report` lists the models that are not inside a subcircuit, with the dialect and the remarks. With
  a name it has that model, its text and its remarks only. Of an encrypted file it gives an error
  with the line of the marker.

## Command line

- Model files are read in any encoding named under "SPICE files".
- An encrypted file is refused: `schtool models` reports the file and the line of the encryption
  marker, neither lists nor extracts a model of that file, and exits with 1. Other files of the
  same run are still listed.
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
