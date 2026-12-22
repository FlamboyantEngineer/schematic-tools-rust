# Agent instructions

- Read [README.md](README.md) first. Work on a branch and open pull requests into `dev`.
- Before a commit run the three commands under "Building" in the README. Never weaken a lint or
  skip a test.
- What a file format looks like belongs in kicad-tools-rust and altium-tools-rust; this
  repository has what is common to both: the pin list, the drawing and the simulation model.
- Do not commit manufacturers' model files or datasheets. Write small examples of your own.
- `spice` edits text in place, so comments and layout of a model stay as they were.
