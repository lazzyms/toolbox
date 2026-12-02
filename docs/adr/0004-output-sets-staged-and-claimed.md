---
status: accepted
---

# Output sets are staged, then claimed by placeholder

Every tool writes its output set into a private `.toolbox-staging-*` folder inside
the destination folder, then each output's final name is claimed by exclusively
creating an empty placeholder (moving to the next counter name if it is taken) and
the staged file is moved onto it. A failure anywhere drops the whole output set for
that original. We do this because checking a name and writing later let parallel
runs and helper-chosen file names overwrite outputs, which breaks the rule that an
output never replaces an existing file.

## Considered Options

- **Move that refuses to replace** (`renamex_np` with `RENAME_EXCL` on macOS,
  `MoveFileExW` without replace on Windows) instead of placeholders: no 0-byte files,
  but unsupported on some network shares and older USB formats, so it would still
  need the placeholder path as a fallback. Rejected for one code path.
- **System temp folder** instead of the destination folder: moving across volumes
  becomes a copy, which is not instant, so outputs could appear half-written.
- **One folder per output set** (`a-split/`): rejected as a user-visible change;
  an output set instead shares one numbered name stem.

## Consequences

A crash can leave a hidden staging folder or 0-byte placeholders in the user's
folder. Toolbox removes its own staging folders older than 24 hours the next time a
tool runs there, and never deletes placeholders, because it cannot prove a 0-byte
file is its own.
