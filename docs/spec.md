# Specification

What the crate promises. Field by field reference: `cargo doc --open -p schematic-tools`.

## Symbol spec

TOML or JSON, one symbol. Unknown keys are refused. `name` and `pins` are required.

| Key | Meaning |
| --- | --- |
| `name` | Name in the library. Characters that libraries reserve are replaced. |
| `reference`, `value` | Designator prefix (`U` when absent) and value (the name when absent). |
| `description`, `datasheet`, `keywords`, `footprint` | Texts of the symbol. |
| `fields` | More fields by name, written hidden. |
| `pins` | Every pin of the package, see below. |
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

## Edits

`edit::SymbolEdit` holds only what changes: what is absent stays. A field set to null is removed.

- `pins` finds pins by the number they have now, so numbers can be swapped in one edit.
- `add_pins` and a new `side` use the next free place on that side, or `at` in millimetres.
- The body grows when a pin needs room. Pins on an edge that moves go with it, with a warning.
- Refused: unknown pins, a number used twice, a symbol without pins, a place more than 1000 mm
  out, and an edit that changes nothing.

## Simulation

- `model` names a `.subckt` or `.model` in `file` or `text`; `element` is `R`, `C` or `L` without
  a model.
- Every node goes to a pin: by name when they agree, else by `pins`. An empty pin leaves the node
  open. A node without either is an error.
- The result holds the chosen model and what it uses, no more.
- Encrypted models are refused. On an encryption marker, `schtool models` reports the file and
  line and exits with a failure before listing or extracting any model from that file.
