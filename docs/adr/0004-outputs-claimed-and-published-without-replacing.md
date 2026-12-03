---
status: accepted
---

# Outputs are claimed beside the destination and published without replacing

An output never replaces an existing file, so Toolbox never writes to a final name
directly. To save one file it claims the name with a hidden `.{name}.toolbox-reservation`
file created exclusively, writes into a dot-named temporary file in the same folder, and
publishes with a hard link, which fails rather than replace anything; where the volume
cannot make hard links it falls back to a rename that refuses to replace. Where a volume
has neither (FAT, exFAT, some network shares on macOS and Linux), publishing checks the
name and then renames, so a file another program creates at that exact name in that
instant could be replaced; the claim still keeps any two Toolbox outputs apart. A folder of
outputs (such as an icon set or extracted images) is built in a hidden
`.toolbox-staging-` folder beside the destination and published with that same
refuse-to-replace rename. Intermediate files from helpers live in a private folder
under the system temporary folder, never beside the user's files.

When a name is taken, that output moves to the next counter name on its own and the
user is told it was renamed to avoid replacing; outputs of one run do not share a set
counter. When a later output of an output set fails with an error, the outputs that run
already published are removed, so the set is complete or absent. Two deliberate
exceptions keep what was saved and say so: the time limit, and Extract "Both", which
keeps its text when images fail.

Claim, temporary and staging items carry those fixed names so Toolbox can prove they
are its own: before reserving in a folder it removes such items there older than
24 hours, left by a crash. On Windows, where a leading dot does not hide a file, claim
files and staging folders get the hidden attribute; temporary files stay visible,
because helpers open them with a truncating create, which Windows refuses on a hidden
file.

## Considered Options

- **0-byte placeholders at the final name, then a move onto them:** rejected. A
  crash leaves files with ordinary names that Toolbox cannot prove are its own, so they
  could never be cleaned up.
- **One shared numbered stem per output set:** rejected for per-output counters with a
  rename warning, which already never replace and are simpler to explain one file at a time.
- **Staging every tool's outputs in one folder:** rejected. Single files need only a
  claim and a temporary file; staging is kept for outputs that are a folder.
- **Moving to the next name if another program takes it during publish:** not done. The
  window is tiny and needs an outside program; the output fails instead of replacing.
