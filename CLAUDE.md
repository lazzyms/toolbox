# Toolbox repository guide

The primary application is the cross-platform Tauri app under `ToolboxTauri/`.
The legacy Swift app and its release workflow were removed during the migration.
The static `docs/` website is independent and must remain unchanged unless a task
explicitly targets it.

## Commands

```bash
cd ToolboxTauri
npm ci
npm run test:all
npm run test:ui
npm run test:analytics
npm run test:native:e2e
npm run check:release
npm run build
npm run tauri build
```

`npm run test:all` is the whole suite, and only the pre-commit hook runs it.
CI runs two small checks on pull requests (`pr-checks.yml`) and, on release, the
tests of the built OCR and conversion artifacts.

Native tests can be run with:

```bash
cargo test --manifest-path ToolboxTauri/src-tauri/Cargo.toml
```

## UI design

`ToolboxTauri/design/` is the source of truth for the UI. Read
`ToolboxTauri/design/README.md`, plus the relevant board and its screens, before
any UI change. When the app and a board disagree, the board is correct. Build
the boards with the shadcn rules in `AGENTS.md`. After a board changes, refresh
the screens with `npm run design:screens`.

## Code layout

- `ToolboxTauri/src/` — React shell, settings, shared components, and feature views
- `ToolboxTauri/src-tauri/src/` — Rust commands, processing kit, helper discovery,
  and native fixture tests
- `ToolboxTauri/tests/` — Playwright and analytics tests
- `ToolboxTauri/src-tauri/tauri.conf.json` — window, bundle, and updater settings
- `.github/workflows/tauri-release.yml` — macOS and Windows release matrix

Keep processing local and deterministic, never modify originals, avoid output
overwrites, and preserve per-file error isolation. Every user-visible behavior
change needs automated coverage.

## Branches and releases

`main` is the default branch and primary release line. Its release workflow
publishes signed macOS and Windows artifacts and updater metadata. Do not add
Swift package files, sources, tests, or workflows to this branch.

Release notes come from the `## Release notes` section of each merged PR (see `.github/pull_request_template.md`); fill it in for users, or write `- None`.
