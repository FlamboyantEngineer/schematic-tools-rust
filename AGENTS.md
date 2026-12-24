# Agent instructions

## Build storage

From this checkout, run `python ../pcb-dev.py --help` and check for the
`schematic` alias. Use `python ../pcb-dev.py schematic check ::: test` for routine work.
The v2 launcher locks the checkout and shared host cache, validates both Cargo
directories and supplies `--locked`. Group dependent stages with `:::`.
Only PCB Copilot maintains the shared cache. Never run Cargo clean against it.

Without the launcher, explicitly run `python scripts/clean-build.py --preview check --locked`
then `python scripts/clean-build.py check --locked ::: test --locked` for a cold
standalone build. This needs the sibling viewer runner. Stop on ownership or
lock failures. Keep designs, fixtures, exports and evidence outside Cargo outputs.
Local launcher v2.2 runs incremental dev and test builds without debugging symbols.
Use `python ../pcb-dev.py schematic --full-debug test` for breakpoints.
Inspect `python ../pcb-dev.py storage` or `python ../pcb-dev.py doctor` for cache
pressure. Keep the managed lease through all consumers. Use the normal launcher
for linked checkouts. Reserve private cold builds for explicit verification or CI.

Create CLI test models and exports with `tests/fixture::Dir` in the CLI crate.
The viewer manager owns interrupted jobs. Keep the allowed filenames in
`pcb_test_scratch.py` in sync when a test needs a new output. Never clear a
temporary folder by process ID.

- Read [README.md](README.md) first. Work on a branch and open pull requests into `dev`.
- Follow the [code quality rules](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/dev/docs/code-quality.md): finished work, comments that give reasons, no hidden
  failures, no copied blocks. Run `python3 scripts/check-slop.py` before every commit; CI runs it too.
- Before a commit run the three commands under "Building" in the README. Never weaken a lint or
  skip a test.
- What a file format looks like belongs in kicad-tools-rust and altium-tools-rust; this
  repository has what is common to both: the pin list, the drawing and the simulation model.
- Do not commit manufacturers' model files or datasheets. Write small examples of your own.
- `spice` edits text in place, so comments and layout of a model stay as they were.
