# What breaks if requests refuse unknown fields

Research for [#1009](https://github.com/lazzyms/toolbox/issues/1009) (map [#1007](https://github.com/lazzyms/toolbox/issues/1007)).

- Code facts are from `origin/main` at `b66b9607` (2026-12-03). Paths are relative to `ToolboxTauri/src-tauri/src/` unless they start with `ToolboxTauri/`.
- Library versions come from `ToolboxTauri/src-tauri/Cargo.lock`: serde 1.0.229, serde_json 1.0.151 and tauri 2.11.5.
- Issue states were read on 2026-12-03.

The question: what breaks if every request a view sends over `invoke` is deserialized with `#[serde(deny_unknown_fields)]`?

---

## 1. Persisted state that is read back into a request struct

The app has seven places where it keeps state. Only two hold JSON whose type is also a request type, meaning a type deserialized from an `invoke` argument.

| Store | Where | What it holds | Read back as | Also an invoke request type? |
|---|---|---|---|---|
| Formatted PDF draft | `<app_data>/formatted-pdf-draft.json`, written by `kit/pdf/formatted_draft.rs:44-50` | `FormattedDraft { document: FormattedDocument, saved_at }` | `serde_json::from_slice::<FormattedDraft>` at `kit/pdf/formatted_draft.rs:60` | **Yes.** `FormattedDocument` is the `document` argument of `save_formatted_draft` (`main.rs:414`). It is also the `document` field of `FormattedPdfRequest` (`kit/pdf/formatted.rs:255-258`) and `FormattedPreviewRequest`. |
| Output settings | `<app_data>/settings.json` (`settings.rs:7`, `settings.rs:95-97`) | `StoredSettings { output: Option<OutputSettings>, last_save_folder }` (`settings.rs:24-31`) | `serde_json::from_slice` in `read_stored`, `settings.rs:39-44` | **Yes.** `OutputSettings` (`settings.rs:17-22`) is the `settings` argument of `set_output_settings` (`settings.rs:115-119`). |
| Window geometry | `app_config_dir()/…` (`shell/window.rs:37-38`) | `WindowGeometry {x,y,width,height}` | `shell/window.rs:38` | No, it never crosses `invoke`. |
| Quick actions | `quick_action_settings_path` (`main.rs:595`) | `Vec<String>` of action ids | `quick_action.rs:143-147` | No. `set_quick_actions` takes `ids: Vec<String>` (`main.rs:615`), and a list of strings has no keys to refuse. |
| Installed pack records | `packs.rs:173-175` | `InstalledRecord` | `packs.rs:174` | No, it is internal. |
| Pack header and manifest (inside pack files) | `packs/install.rs:374-376`, `436-440` | `Header`, `PackManifest` | same lines | No. These are file contents, not invoke payloads. |
| `localStorage` (TS) | `ToolboxTauri/src/views/MainPage.tsx:81,99,141,246,347` (zoom, favourites, recent tool ids); `views/SettingsPage.tsx:31` (theme); `views/OcrLanguagePicker.tsx:28,39` (OCR language codes); `toolFlags.ts:63,98` (tool-availability snapshot); `analytics.ts:49-113` (distinct id, opt-out, install marker); `savedToolIds.ts:23-42` (tool-id migration) | Scalars or string arrays | TS only | **No.** None of these is an object sent as a request. The OCR codes enter `OcrRequest` only as values in a `languages: string[]` array (`ToolboxTauri/src/features/pdf-conversion/tools/ocr.tsx:16`), never as keys. `toolFlags.ts`, `analytics.ts` and `savedToolIds.ts` never call `invoke`. |

There is no `sessionStorage`, IndexedDB, `tauri-plugin-store`, preset store or "recent jobs" store. In `ToolboxTauri/src/`, "preset" means a wire value such as `CropResizeView.tsx:47` or `features/media/iconSet.tsx:38`, and those values are never persisted. The `rerunnable` helpers at `main.rs:4771-4808` are test code.

### 1a. Formatted PDF draft

**Already refuses unknown keys.**

- `FormattedDraft` is `deny_unknown_fields` (`kit/pdf/formatted_draft.rs:18-24`).
- So is every type reachable from `FormattedDocument`: `Run`, `ListItem`, `DocumentBlock`, `DocumentFont`, `PageSettings` and the rest (`kit/pdf/formatted.rs:38-56`, `149`, `157`, `201`, `254`, `373`).

**Failure mode, from the code.**

- `load` reads the file, and any parse error or failed `document.check()` makes it delete the file. The user then sees "Your saved draft was damaged, so it was cleared." (`kit/pdf/formatted_draft.rs:53-72`).
- The draft has no version field.
- So a draft written by a newer build that added a key would be deleted by an older build, and so would any draft carrying a key the current build no longer knows. This cost exists today and does not depend on the pattern decision.

**Could old saves carry keys that are now refused?** Not today.

- The draft shipped in #958 (`80e79709`), first released in `tauri-v1.0.30`.
- `git diff tauri-v1.0.30 origin/main -- kit/pdf/formatted.rs kit/pdf/formatted_draft.rs` shows only removed comments and test helpers. No type reachable from `FormattedDocument` changed.
- Any later rename or removal of a field in these types, or in any type they reach, will clear users' drafts on upgrade.

**Round-trip.** The view loads the draft via `load_formatted_draft` (`ToolboxTauri/src/views/FormattedPdfView.tsx:230`). It sends the document back through `save_formatted_draft` (`FormattedPdfView.tsx:654`) and `create_formatted_pdf`, so a stored draft becomes a request payload.

### 1b. `settings.json`: `OutputSettings`

**Does not refuse unknown keys today.**

- `OutputSettings` and `StoredSettings` have only `rename_all` (`settings.rs:16-31`).
- The same type is the persisted shape (inside `StoredSettings.output`) and the `set_output_settings` argument (`settings.rs:115-119`). It is also returned by `get_output_settings`, so the view echoes back what Rust stored.

**What breaks if `OutputSettings` (or `StoredSettings`) refuses unknown keys.**

- `read_stored` maps every parse error to `StoredSettings::default()` with `.ok()…unwrap_or_default()` (`settings.rs:39-44`).
- One unknown key anywhere in `settings.json` would therefore reset both the output folder choice and `last_save_folder`, with no message.
- The next `update_stored` (`settings.rs:76-82`) then writes the defaults back over the file, so the reset is permanent.

**Could old saves carry such keys?** Not yet.

- `settings.rs` was created in #712 (`69dd9ea6`, 2026-10-21).
- `git log -p` shows the `OutputSettings` and `StoredSettings` fields unchanged since then. The only later commit, `80e79709`, factored out `write_json_atomically`.
- `"settings.json"` first appears in that same commit (`git log -S`).
- Any future field removal or rename would hit the silent reset described above.

### 1c. In-memory echo: `SaveReportsRequest`

This one is not persisted, but it is the same pattern: Rust output sent straight back as a request.

- `inspect_pdf_privacy` returns each `PrivacyReport` serialized into `JobOutcome.detail`.
- The view parses it with `JSON.parse` and does not reshape it (`ToolboxTauri/src/features/pdf-editor/PrivacyReport.tsx:220-227`).
- It then sends it back unchanged as `reports[].report` in `save_privacy_reports`. The only added key is the declared sibling `markdown` (`PrivacyReport.tsx:491-497`; `kit/pdf/privacy.rs:172-187`).
- `PrivacyReport` uses `#[serde(flatten)] hidden: HiddenContent` (`kit/pdf/privacy.rs:24-35`).
- `PdfProperties` is reached through `XmpSummary`, which also flattens: `kit/pdf/document_info.rs:193-199`.
- Both ends are the same build, so a key can only be unknown if Rust serializes a field it does not also deserialize. Any `skip_deserializing` field, or any serialize-only field, in these types would make a refusing struct reject the app's own output.

---

## 2. serde limits

### 2a. What serde documents

| Feature | Documented statement | Source |
|---|---|---|
| `deny_unknown_fields` + `flatten` | "this attribute is not supported in combination with flatten, neither on the outer struct nor on the flattened field." | https://serde.rs/container-attrs.html#deny_unknown_fields |
| `flatten` + `deny_unknown_fields` | Not supported. "Neither the outer nor inner flattened struct should use that attribute." | https://serde.rs/field-attrs.html#flatten |
| Internally tagged (`tag`) | Works for struct variants, newtype variants holding structs or maps, and unit variants. Tuple variants are a compile error. No statement about `deny_unknown_fields`. | https://serde.rs/enum-representations.html#internally-tagged |
| Adjacently tagged (`tag` + `content`) | No statement about `deny_unknown_fields`. | https://serde.rs/enum-representations.html#adjacently-tagged |
| `untagged` | Tries each variant in order and takes the first that succeeds. No statement about `deny_unknown_fields`. | https://serde.rs/enum-representations.html#untagged |
| `default` (container or field) | No interaction is documented. | https://serde.rs/container-attrs.html#default |
| `deny_unknown_fields` scope | It is a container attribute, so it applies only to the struct or enum it is placed on and is not inherited by nested types. Probe N below confirms this. | https://serde.rs/container-attrs.html#deny_unknown_fields |

### 2b. What the serde issue tracker reports

Several of these issues contradict each other or the docs; section 2c shows what the pinned versions actually do.

| Issue | State | Claim |
|---|---|---|
| [serde#1358](https://github.com/serde-rs/serde/issues/1358) | open | A flattened internally-tagged enum combined with `deny_unknown_fields` gives unsatisfiable requirements. |
| [serde#1547](https://github.com/serde-rs/serde/issues/1547) | open | Nested flattens with `deny_unknown_fields` on the outer struct fail on valid input. |
| [serde#1600](https://github.com/serde-rs/serde/issues/1600) | open | `deny_unknown_fields` incorrectly fails with a flattened untagged enum. |
| [serde#2283](https://github.com/serde-rs/serde/issues/2283) | closed | Flatten bypasses the `deny_unknown_fields` check (an `Option<struct>` flatten). |
| [serde#2384](https://github.com/serde-rs/serde/issues/2384) | open | Asks the docs to say that flatten + `deny_unknown_fields` works in simple cases. |
| [serde#2749](https://github.com/serde-rs/serde/issues/2749) | open | Asks for an easier `deny_unknown_fields` with flattened structs, describing a hand-written workaround. |
| [serde#2123](https://github.com/serde-rs/serde/issues/2123) | open | An internally tagged enum with `deny_unknown_fields` accepts unknown fields on unit and newtype variants. |
| [serde#2294](https://github.com/serde-rs/serde/issues/2294) | open | `deny_unknown_fields` is ignored on unit variants of an internally tagged enum. |
| [serde#3109](https://github.com/serde-rs/serde/pull/3109) | open **PR** | Fix for #2294; not merged. |
| [serde#2666](https://github.com/serde-rs/serde/issues/2666) | open | A *struct* with `tag` plus `deny_unknown_fields` cannot deserialize its own output. |
| [serde#905](https://github.com/serde-rs/serde/pull/905) | merged PR | Adjacently tagged enums honour `deny_unknown_fields` (fix for #816). |

### 2c. What serde 1.0.229 / serde_json 1.0.151 actually do

The probe below is a throwaway binary, not committed. It pinned `serde = "=1.0.229"` and `serde_json = "=1.0.151"` and called `serde_json::from_value`. "Deny" means `#[serde(deny_unknown_fields)]`. The shapes copy the app's types.

| # | Shape | Input | Result |
|---|---|---|---|
| A | Outer deny + `flatten` of a plain struct with defaulted fields (`OpenPasswords`-like) | known keys | OK |
| A | same | extra `bogus` | ERR `unknown field 'bogus'` |
| A | same | typo `passwrd` | ERR `unknown field 'passwrd'` |
| M | same | flattened fields all absent | OK (defaults) |
| D | Outer deny + `flatten` of a `#[serde(default)]` container (`StageSections`-like) | known keys | OK |
| D | same | extra `bogus` | ERR `unknown field 'bogus'` |
| L | Outer deny + `flatten` of `Option<struct>` (#2283 shape) | stray key | ERR (the #2283 bypass does not reproduce here) |
| C | **Inner** deny on the flattened struct, outer without deny | known keys | OK |
| C2 | same | extra `bogus` | **OK, so the inner deny has no effect.** The flattened struct is offered only its own fields. |
| J | Outer deny + `flatten` of an internally tagged enum (#1358 shape) | **valid** `{"paths":[],"kind":"ranges","ranges":"1-2"}` | **ERR `unknown field 'kind'`**, so valid input is refused |
| K | Outer deny + nested flatten (#1547 shape) | **valid** `{"c":"s"}` | **ERR `unknown field 'c'`**, so valid input is refused |
| E | Internally tagged enum with deny, struct variant | extra key | ERR `unknown field 'bogus', expected 'a'` |
| E | same, **unit** variant | extra key | **OK, the key is accepted** (#2294) |
| E | same, **newtype** variant whose inner struct has no deny | extra key | **OK, the key is accepted** (#2123) |
| F | Internally tagged enum without deny, newtype variant whose inner struct has deny | known keys | OK (the tag is not passed to the inner struct) |
| F | same | extra key | ERR `unknown field 'bogus', expected 'user'` |
| G | Adjacently tagged with deny (`FieldEdit` shape) | extra sibling key | ERR `invalid value: string "bogus", expected "action" or "value"` |
| G | Adjacently tagged without deny | extra sibling key | OK (ignored) |
| G2 | Adjacently tagged, unit variant sent with `value` (with or without deny) | `{"action":"clear","value":"x"}` | ERR `expected unit variant` |
| H | `untagged`, no deny (`WatermarkPosition` shape) | `{"x":1,"y":2,"anchorX":0.5}` | OK, read as `Offset`, with `anchorX` silently dropped |
| H | `untagged` with deny | same | ERR `data did not match any variant of untagged enum` |
| H | `untagged` with deny | valid `Anchor` | OK |
| I | Field `#[serde(default)]` + container deny | key omitted | OK |
| I | same | extra key | ERR `unknown field 'bogus', expected 'format' or 'out'` |
| N | Deny on the outer struct only, extra key inside a nested non-deny struct | `{"inner":{"user":"u","bogus":1}}` | OK, so deny is not recursive |
| O | No deny; `flatten` plain struct **plus** `#[serde(flatten)] rest: HashMap<String, Value>` | extra key | OK, with `rest == {"bogus":1}`. Keys taken by the other flattened struct are not in `rest`. |
| P | Same catch-all map inside an internally tagged struct variant | extra key | OK, with `rest == {"bogus":1}` |

**Error messages.** Where flatten is involved, the error message drops the `expected …` list; compare A and I.

**Summary.**

- With flatten, a single level of flattening into an outer deny struct works on these versions (A, D, L, M), against what the docs say. This matches #2384, so it is undocumented behaviour.
- Putting deny on the inner flattened struct has no effect (C2).
- Flattening an enum, or flattening through two levels, refuses valid input (J, K).
- Internally tagged unit and newtype variants let unknown keys through even when the enum has deny (E).

### 2d. Tauri: what deny cannot reach at the argument level

- Tauri's blanket `impl<D: Deserialize> CommandArg for D` deserializes each argument by looking up its key (`v.get(self.key)`) in the invoke payload object ([`crates/tauri/src/ipc/command.rs` at `tauri-v2.11.5`, lines 62-104](https://github.com/tauri-apps/tauri/blob/tauri-v2.11.5/crates/tauri/src/ipc/command.rs#L62-L104)).
- Argument names are camelCased by the command macro.
- So **extra top-level keys in the `invoke` payload are never checked**, whatever attributes the request struct has. For example, `invoke("save_formatted_draft", { document, stray: 1 })` succeeds.
- Commands that take scalar or list arguments instead of a struct have nothing a struct attribute could attach to. Examples: `check_output_folder(folder)`, `estimate_compressed_size(path, strip_exif)`, `install_pack(pack_id, run_id)` and `set_quick_actions(ids)`.
- `RunEvents` reads `runId` through its own `CommandArg` impl (`main.rs:36-40`).

### 2e. Current request structs that use these features

This covers types reachable from an `invoke` argument; serialize-only types are left out. The commands come from `#[tauri::command]` in `main.rs`, `settings.rs`, `intake.rs`, `file_actions.rs`, `packs*.rs`, `shell/mod.rs` and `kit/compress_estimate.rs`.

**`#[serde(flatten)]`.** Each is a single flatten of a plain struct; none flattens an enum or chains flattens.

| Request struct | Flattened field | Location | Notes |
|---|---|---|---|
| `EditPropertiesRequest` | `passwords: OpenPasswords` | `kit/pdf/properties.rs:93-99` | `OpenPasswords` (`kit/contracts.rs:75-82`) has only defaulted fields, which is shape A/M. |
| `ReadPropertiesRequest` | `passwords: OpenPasswords` | `kit/pdf/properties.rs:103-107` | same |
| `PrivacyRequest` | `passwords: OpenPasswords` | `kit/pdf/privacy.rs:17-21` | same |
| `ImagesToPdfRequest` | `layout: PageLayout` | `kit/pdf/remaining.rs:107-114` | `PageLayout` has only defaulted fields (`remaining.rs:118-125`). |
| `BatesRequest` | `format: BatesFormat` | `kit/pdf/bates.rs:35-42` | `BatesFormat` (`bates.rs:23-31`) has required fields. |
| `scene::PreviewRequest` | `sections: StageSections` | `kit/pdf/scene.rs:96` | `StageSections` is a `#[serde(default)]` container (`scene.rs:108-115`), which is shape D. |
| `scene::PreviewPagesRequest` | `sections: StageSections` | `kit/pdf/scene.rs:99` | same |
| `scene::ExportRequest` | `sections: StageSections` | `kit/pdf/scene.rs:102-107` | same |
| `HeaderFooterOptions` (inside `PdfScene` → `ScenePage` → `SceneObject.header_footer`) | `text: HeaderFooterText` | `kit/pdf/scene.rs:55-62` | `HeaderFooterText` and `HeaderFooterSlots` have only defaulted fields (`scene.rs:48-51`). |
| `PrivacyReport` (inside `SaveReportsRequest.reports[].report`) | `hidden: HiddenContent` | `kit/pdf/privacy.rs:32-33` | This is Rust output echoed back (§1c). |
| `XmpSummary` (inside `PrivacyReport`) | `values: PdfProperties` | `kit/pdf/document_info.rs:193-199` | same |

**Internally tagged (`tag`).**

| Enum | Location | Variant kinds | Reached from | Deny today |
|---|---|---|---|---|
| `DocumentBlock` | `kit/pdf/formatted.rs:55-66` | struct + **unit `PageBreak`** | `FormattedDocument` (draft, create, preview) | Yes. Unit `PageBreak` still accepts stray keys (E, #2294). The refusal lists at `formatted.rs:880-889` and `1137-1145` have no `pageBreak` case. |
| `SplitMode` | `kit/pdf/remaining.rs:40-45` | struct | `SplitPdfRequest.mode` via the hand-written `RequestedSplitMode` (`remaining.rs:60-65`) | Yes |
| `ImageEdit` | `kit/images/tools.rs:29-55` | struct + **newtype `Watermark(WatermarkOptions)`** | `ImageEditPlan` → `ImageEditPreviewRequest` and `ImageEditExportRequest` (`tools.rs:57-76`) | No. A deny on the enum alone would not check `Watermark` keys (E); `WatermarkOptions` needs its own deny (F). |
| `CropSpec` | `kit/pdf/editor.rs:50-55` | struct | `CropPdfRequest.spec` (`editor.rs:40-45`) | No |

**Adjacently tagged (`tag` + `content`).**

| Enum | Location | Reached from | Deny today |
|---|---|---|---|
| `FieldEdit` | `kit/pdf/properties.rs:21-28` | `PropertiesPatch` → `EditPropertiesRequest.patch` | No. Deny works here (G). |

`ErrorKind` (`kit/contracts.rs:133-142`) and `WarningKind` (`contracts.rs:572-576`) are adjacently tagged too. They are only in `JobOutcome`/`ToolError`, which no command takes as an argument.

**`untagged`.**

| Enum | Location | Reached from | Deny today |
|---|---|---|---|
| `WatermarkPosition` | `kit/common/watermark.rs:18-30` | `WatermarkOptions.position`, which reaches `ImageEditSteps.watermark` (`tools.rs:188`), `ImageEdit::Watermark` and `SceneObject.watermark` (`scene.rs:30`) | No. Today a mixed `Offset`+`Anchor` object is silently read as `Offset` (H). With deny it would be refused with a generic "did not match any variant" message. |

**Already `deny_unknown_fields` but holding a non-deny child.**

- `ImageEditSteps` (`kit/images/tools.rs:181-190`) denies, but its `watermark: Option<WatermarkOptions>` does not (`watermark.rs:5-16`), so watermark keys are unchecked (N).

**Deserialization a derive attribute cannot cover.**

- `convert_to_pdf` takes `request: serde_json::Value` (`main.rs:358`). It is parsed by hand in `kit/pdf/convert.rs:281-292` into `deny_unknown_fields` structs (`convert.rs:94-224`), after first checking that the section keys are known.
- `RequestedSplitMode` has a hand-written `Deserialize` that goes through `serde_json::Value` and turns errors into a per-file outcome (`kit/pdf/remaining.rs:47-65`).
- `StageSections.form_values: Option<Vec<serde_json::Value>>` (`kit/pdf/scene.rs:111`) and `forms.rs:49` `value: serde_json::Value` are open-ended, so no key inside them can be refused.
- `PdfDate` has a hand-written `Deserialize` (`kit/pdf/document_info.rs:119`).

**Existing tests that assert unknown keys are refused.**

- `kit/pdf/formatted.rs:880-889` and `1137-1145` check `FormattedPdfRequest`, using `"caption"`, `"src"`, `"width"`, `"data"` and `"header_row"`.
- `kit/images/tools.rs:2673` and `2885` refuse bad values; these are not unknown-key tests.

### 2f. Workarounds, as documented or observed

1. **Deny only on the outer struct, never on the flattened inner struct.** On these versions this works for single-level flatten of plain structs (A, D, L, M). It is undocumented behaviour (#2384), so it needs a test per struct.
2. **Inline the flattened fields instead of flattening.** This removes the flatten/deny interaction entirely; the wire shape is unchanged.
3. **Catch-all map instead of deny.** Use `#[serde(flatten)] rest: HashMap<String, serde_json::Value>`, then refuse when `rest` is non-empty. It works alongside other flattened fields and inside tagged struct variants (O, P); see https://serde.rs/attr-flatten.html ("Capture additional fields"). The rejection has to be written by hand, for example in a validate step, and it can produce a per-file error instead of a whole-invoke error.
4. **Deny on the inner type of newtype variants** in internally tagged enums, such as `WatermarkOptions` for `ImageEdit::Watermark` (F). Unit variants can be changed to empty struct variants (`PageBreak {}`), which #2294 lists as a workaround. The fix PR #3109 is not merged.
5. **Explicit refusal tests.** For each request struct, assert that an unknown key is refused, as `formatted.rs:880-889` already does. These tests are what catch the cases the attribute silently misses (C2, E, N).
6. **`serde_ignored`** ([docs.rs/serde_ignored](https://docs.rs/serde_ignored/latest/serde_ignored/), 0.1.14) wraps a `Deserializer` and calls back with the path of every ignored key.
   - It could be attached through a `Strict<T>` wrapper whose `Deserialize` calls `serde_ignored::deserialize`, because Tauri accepts any `Deserialize` argument (§2d).
   - Its open issues say it misses keys under flatten ([serde-ignored#10](https://github.com/dtolnay/serde-ignored/issues/10), [#17](https://github.com/dtolnay/serde-ignored/issues/17)) and in internally tagged enums ([#15](https://github.com/dtolnay/serde-ignored/issues/15)).
   - The crate is not in `Cargo.lock` and was not probed here.
7. **Hand-written `Deserialize` that buffers to `serde_json::Value`** and checks keys, as `convert::parse_request` and `RequestedSplitMode` already do.

---

## Implications: constraints a pattern decision must respect

- **Persisted drafts are deleted on any parse error.** `formatted_draft::load` removes the file. Any rename or removal in a type reachable from `FormattedDocument` destroys users' drafts on upgrade, and so does adding a key and then running an older build. The draft has no version field.
- **`settings.json` resets silently on any parse error.** `read_stored` defaults and `update_stored` writes the defaults back. Refusing unknown keys in `OutputSettings`/`StoredSettings` turns any future schema change into a silent reset unless the persisted shape is decoupled from the request shape or migrated.
- **Rust output echoed back as a request** (`SaveReportsRequest` → `PrivacyReport`, and `FormattedDraft` → `FormattedDocument`) must deserialize everything it serializes. Serialize-only or `skip_deserializing` fields would make the app reject its own data.
- **Flattening an enum, or flattening through two levels, cannot be combined with an outer deny** (J, K). No request does either today, so a pattern must keep it that way or avoid flatten.
- **Inner-only deny on a flattened struct does nothing** (C2), so a convention of "put deny on every struct" gives false confidence for `OpenPasswords`, `PageLayout`, `BatesFormat`, `StageSections` and `HeaderFooterText`.
- **Deny on internally tagged enums misses unit and newtype variants** (E). That covers `DocumentBlock::PageBreak` today and `ImageEdit::Watermark` if it is adopted. Only per-variant tests detect this.
- **`untagged` + deny changes matching and error text.** `WatermarkPosition` mixed input stops being silently read as `Offset`, and the error becomes "did not match any variant" with no field named.
- **Deny is not recursive, and Tauri ignores stray top-level invoke keys.** Each nested request type needs its own attribute or check. Scalar-argument commands and `serde_json::Value` fields (`convert_to_pdf`, `form_values`, form `value`) are outside any derive-based scheme.
- **A deserialization failure rejects the whole `invoke` before any file runs.** The repo rule requires per-file error isolation, and `RequestedSplitMode` and `convert::parse_request` exist to produce per-file or typed errors instead. A refusal mechanism has to decide which of the two it produces.
- **Error text differs by shape.** Flatten drops the "expected …" list, and `untagged` names no field. Any user-visible copy or tests that match on serde messages depend on the mechanism chosen.
- **The behaviour relied on is version-specific and partly undocumented** (serde 1.0.229; #2384, #2294 and PR #3109 are open). Refusal tests per request struct are the only guard against upgrade drift.
