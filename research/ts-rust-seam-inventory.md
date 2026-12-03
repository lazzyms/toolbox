# TS↔Rust request and refusal seam: inventory

Research for lazzyms/toolbox#1008 (child of #1007). This file states facts only, with no recommendations.

- **Snapshot:** `origin/main` at `b66b9607`. All line numbers refer to that commit.
- **Paths:** TS paths are relative to `ToolboxTauri/src/`. Rust paths are relative to `ToolboxTauri/src-tauri/src/`. Test paths are relative to `ToolboxTauri/`.
- **Method:** reading the source only. Nothing was executed.

## Summary

- **Registered commands:** 82 in `generate_handler!` (main.rs:642-725).
- **Commands invoked from TS:** 78. Four registered commands are never invoked from `src/`: `blur_faces`, `remove_image_background`, `inspect_image_metadata` and `preview_pdf_scene`.
  - 69 command names appear as string literals in `invoke(...)`.
  - 9 are reached through a variable command:
    - `SecurityWorkspaceView` → `protect_files`, `remove_password`.
    - `PropertiesSurface` → `edit_pdf_properties`.
    - `BatchSurface` → `inspect_pdf_privacy`.
    - `MediaWorkspaceView` → `convert_images`, `generate_icon_set`, `create_gif`, `extract_gif_frames`, `process_tiff_pages`.
- **How commands take their input:**
  - 48 of the 78 take a `request` argument: a struct, or `serde_json::Value` in the case of `convert_to_pdf`.
  - 2 take a single struct argument under another name: `save_formatted_draft(document)` and `set_output_settings(settings)`.
  - 28 take only scalar or `Vec` arguments, or no arguments.
- **`deny_unknown_fields` on the top-level input:** 5 commands.
  - `convert_pasted_html` (`PastedHtmlRequest`).
  - `convert_to_pdf` (`ConvertToPdfRequest`, parsed from a `Value`).
  - `create_formatted_pdf` (`FormattedPdfRequest`).
  - `preview_formatted_pdf` (`FormattedPreviewRequest`).
  - `save_formatted_draft` (the `document: FormattedDocument` argument).

  The other 45 struct-taking commands accept unknown fields at the top level. Four of them apply `deny_unknown_fields` only on nested types:
  - `split_pdf` (`SplitMode`).
  - `export_image_edit_stack` (`ImageEditSteps`, `RemoveMetadataStep`).
  - `export_pdf_scene` and `preview_pdf_scene_pages` (nested `TextEdit`).
- **`#[serde(flatten)]` on a top-level request of an invoked command:** 7 structs.
  - `ExportRequest`, `PreviewPagesRequest` (`StageSections`).
  - `BatesRequest` (`BatesFormat`).
  - `PrivacyRequest`, `ReadPropertiesRequest`, `EditPropertiesRequest` (`OpenPasswords`).
  - `ImagesToPdfRequest` (`PageLayout`).

  None of these 7 also has `deny_unknown_fields`. An eighth, `PreviewRequest`, belongs to a command that is never invoked.
- **Shared TS+Rust request artifacts:** one, `shared/ocr-request-sample.json`, consumed by `tests/ocr-request.test.ts:8` and `kit/vision.rs:2026` (`the_shared_ocr_request_sample_parses_and_passes_the_boundary`). No other request shape is checked on both sides.
  - Rust-only "view payload" tests use hand-written `json!` literals for 21 more commands (20 structs).
  - Playwright specs mock `window.__TAURI_INTERNALS__.invoke`, record `{ command, args }` and assert against hand-written literals. Those assertions are TS-side only. For example, `tests/ui/pdf-conversion-requests.spec.ts:18` records each call and `:85` asserts the `images_to_pdf` args.
  - **Other places checked for a two-sided test:**
    - `tests/desktop-smoke/windows-smoke.ts` drives the real app through tauri-driver. It opens each tool and checks that the view renders (:124-152); it runs no tool with a payload.
    - TS tests that read Rust source (`tests/analytics.test.ts:279`, `tests/retired-tool-ids.test.ts:210`, `tests/ui/intake.spec.ts:976`) cover packs, retired IDs and resources, not request shapes.
    - No Rust test reads TS source under `src/`.
- **No generated bindings:** `src-tauri/Cargo.toml` has no `ts-rs`, `specta`, `typeshare` or `schemars`. TS request types (`contracts.ts`, `ocrRequest.ts` and others) are maintained by hand.
- **UI sites that read meaning out of native error or refusal text:** 11 pattern sites in 4 files, in 4 functions. Section 2 lists them.
  - 1 site's regex (row 10) runs on `String(error)` of a `ToolError` object rejection.
  - 1 `pdfEditorErrorMessage` regex (row 7) matches only a Rust message that is not reachable from the commands that feed it.
  - 1 more (row 8) has one reachable producer and one unreachable producer.
- **Adjacent sites:** 4 sites parse data from `JobOutcome.detail` text (one suffix match, three `JSON.parse`). 2 sites strip an `Error:` prefix. Section 3 lists them.
- **`runId` sent to commands that do not read it:** TS sends `runId` to `merge_pdfs`, `compare_pdfs`, `images_to_pdf` and `create_gif`. None of these four signatures takes `RunEvents` (main.rs:305, 277, 446, 484), and `RunEvents` is the only reader of `runId` (main.rs:36-39). Tauri ignores the unused key.

## 1. Invoke commands and their Rust request structs

**Column legend**

- **Test, both sides:** a single artifact that both the TS and the Rust code consume.
- **Rust-only JSON test:** Rust test code that deserializes a hand-written JSON literal into the request struct. Nothing ties it to the TS code. Entries marked *(helper)* are helper fns that tests call, not `#[test]` fns. "none" means a single-line grep for `from_value`/`from_str` into that struct found nothing.
- **Playwright specs naming the command:** specs whose mocked `invoke` references the command string. These are TS-side only. Naming the command does not always mean the spec asserts the args; per-row assertion was not verified.
- **Nesting rule:** each row lists the top-level struct and any flattened struct. Nested types are noted only when they use `deny_unknown_fields`, `tag`, `untagged` or a container-level `default`.
- **`OutputLocation`** (contracts.rs:9-14) is an externally tagged enum. Its wire forms are `"alongsideInput"` and `{ "customFolder": path }`. Every `outputLocation` field uses it.
- **Payloads:** every `request` struct uses `rename_all = "camelCase"`.

### 1a. Commands that take a `request` struct

| Command (Rust fn) | Rust request struct | `deny_unknown_fields` | `serde(default)` fields | flatten / tagged / untagged | TS site that builds the literal | Test, both sides | Rust-only JSON test | Playwright specs naming the command |
|---|---|---|---|---|---|---|---|---|
| `remove_password` (main.rs:62)<br>`protect_files` (main.rs:71) | `PasswordRequest` (kit/contracts.rs:43) | no | `password_overrides` | none | views/SecurityWorkspaceView.tsx:17 via `passwordRequest` (components/PasswordFields.tsx:23) | none | `password_requests_prefer_the_override_and_never_print_a_password` (kit/contracts.rs:761) | intake, file-security-a11y, live-progress |
| `convert_images` (main.rs:80) | `ConvertImagesRequest` (kit/contracts.rs:104) | no | `tiff_compression` | none | features/media/convertImages.tsx:65 via `convertImagesRequest` (registry/convertTargets.ts:22); invoked at views/MediaWorkspaceView.tsx:82 | none | `convert_rejects_tiff_compression_for_a_non_tiff_target` (main.rs:10562) | intake |
| `inspect_pdf` (main.rs:111) | `InspectPdfRequest` (main.rs:99) | no | none | none | features/pdf-conversion/ConversionPanel.tsx:133 | none | none | pdf-conversion-requests, intake, ocr-language-picker |
| `inspect_pdf_scene` (main.rs:116) | `InspectPdfRequest` (main.rs:99) | no | none | none | features/pdf-conversion/ConversionPanel.tsx:158<br>features/pdf-crop/CropPreview.tsx:24<br>views/BatesView.tsx:78<br>views/PDFEditorWorkspaceView.tsx:534 | none | none | pdf-scene, pdf-organize, crop-resize, pdf-conversion-requests, others |
| `inspect_pdf_form` (main.rs:121) | `InspectPdfRequest` | no | none | none | views/PDFEditorWorkspaceView.tsx:495 | none | none | pdf-form-fill, pdf-scene |
| `inspect_pdf_watermark_image` (main.rs:144) | `InspectPdfRequest` | no | none | none | views/PDFEditorWorkspaceView.tsx:811 | none | none | pdf-scene |
| `inspect_signature_image` (main.rs:149) | `InspectPdfRequest` | no | none | none | views/PDFEditorWorkspaceView.tsx:758 | none | none | pdf-editor-followup |
| `inspect_pdf_scene_page` (main.rs:126) | `InspectPdfScenePageRequest` (main.rs:105) | no | none | none | features/pdf-crop/CropPreview.tsx:40<br>views/PDFEditorWorkspaceView.tsx:556 | none | none | pdf-scene, crop-resize, pdf-organize |
| `find_pdf_scene_text` (main.rs:139) | `FindPdfSceneTextRequest` (main.rs:132) | no | none | none | views/PDFEditorWorkspaceView.tsx:705 | none | none | pdf-scene |
| `preview_pdf_scene_pages` (main.rs:168) | `scene::PreviewPagesRequest` (kit/pdf/scene.rs:99) | no | none at the top level; `StageSections` has a container-level `#[serde(default)]` (scene.rs:109) | flatten `StageSections` (scene.rs:110); nested `TextEdit` has `deny_unknown_fields` (kit/pdf/text_edit.rs:13) | views/PDFEditorWorkspaceView.tsx:620 via `sceneSections` (features/pdf-editor/subtools.ts:69) | none | none | pdf-scene, pdf-organize, pdf-form-fill, others |
| `render_pdf_source_thumbnails` (main.rs:178) | `scene::SourceThumbnailsRequest` (scene.rs:127) | no | none | none | views/PDFEditorWorkspaceView.tsx:389 | none | none | pdf-organize, pdf-scene |
| `classify_pdf_blank_pages` (main.rs:183) | `scene::BlankPagesRequest` (scene.rs:134) | no | none | none | views/PDFEditorWorkspaceView.tsx:405 | none | none | pdf-organize |
| `export_pdf_scene` (main.rs:188) | `scene::ExportRequest` (scene.rs:102) | no | `output_path`; `StageSections` defaults at container level | flatten `StageSections`; `HeaderFooterText` is flattened inside scene objects (scene.rs:56); nested `TextEdit` has `deny_unknown_fields` | views/PDFEditorWorkspaceView.tsx:276; literal built in `planSceneExport` (features/pdf-editor/subtools.ts:88) | none | `wire_request` *(helper)* (scene.rs:4034)<br>`edit_request` *(helper)* (scene.rs:4851)<br>`one_export_chains_every_stage_in_the_fixed_order_and_redaction_removes_what_came_before` (kit/pdf/scene/forms.rs:1162) | pdf-scene-export, pdf-scene, pdf-organize, pdf-form-fill, others |
| `crop_pdf` (main.rs:209) | `editor::CropPdfRequest` (kit/pdf/editor.rs:40) | no | none | `CropSpec` is tagged `kind` (editor.rs:51); `RangedPageScope` is externally tagged (editor.rs:32) | views/CropResizeView.tsx:154-157 | none | `crop_command_applies_one_relative_rectangle_from_the_view_payload_to_every_page_size` (main.rs:2532) | crop-resize |
| `resize_pdf` (main.rs:216) | `editor::ResizePdfRequest` (editor.rs:84) | no | none | `RangedPageScope` is externally tagged | views/CropResizeView.tsx:165-168 | none; `shared/resize-placement-cases.json` covers placement geometry, not the request shape | `resize_command_applies_the_view_payload_to_a_mixed_batch_with_skipped_signed_and_failed_files_isolated` (main.rs:2278)<br>`resize_command_applies_a_custom_size_payload_and_rejects_one_out_of_bounds_for_every_file` (main.rs:2448) | crop-resize |
| `bates_number_pdfs` (main.rs:223) | `bates::BatesRequest` (kit/pdf/bates.rs:35) | no | `run`; inside `BatesFormat`, `font_family` | flatten `BatesFormat` (bates.rs:23) | views/BatesView.tsx:137-140 (`...format` spread) | none | none | feature-navigation |
| `rotate_pdf` (main.rs:232) | `remaining::RotatePdfRequest` (kit/pdf/remaining.rs:253) | no | `pages` | none | features/pdf-conversion/tools/rotate.tsx:25-27 | none | none | pdf-conversion-requests |
| `inspect_pdf_privacy` (main.rs:240) | `privacy::PrivacyRequest` (kit/pdf/privacy.rs:17) | no | inside `OpenPasswords` (contracts.rs:77): `password`, `password_overrides` | flatten `OpenPasswords` | features/pdf-editor/PrivacyReport.tsx:546 (`privacyCheckTool.request`); invoked at features/pdf-editor/BatchSurface.tsx:40 and :42 | none | `privacy_requests_prefer_the_override_treat_an_empty_password_as_none_and_never_print_one` (privacy.rs:776) | pdf-privacy-check, pdf-details-keyboard |
| `read_pdf_properties` (main.rs:246) | `properties::ReadPropertiesRequest` (kit/pdf/properties.rs:103) | no | inside `OpenPasswords`: `password`, `password_overrides` | flatten `OpenPasswords` | features/pdf-editor/PropertiesSurface.tsx:136 via `passwordsFor` (components/PasswordFields.tsx:18)<br>views/PdfToEpubView.tsx:28 | none | none | pdf-edit-properties, pdf-to-epub, pdf-privacy-check |
| `edit_pdf_properties` (main.rs:252) | `properties::EditPropertiesRequest` (properties.rs:93) | no | every field of `PropertiesPatch` (properties.rs:32-43); `OpenPasswords` fields | flatten `OpenPasswords`; `FieldEdit` is tagged `action` with content `value` (properties.rs:22) | features/pdf-editor/PropertiesSurface.tsx:199 and :201; patch built by `patchFor` (PropertiesSurface.tsx:109) | none | `deserializes_the_wire_patch` (properties.rs:720)<br>`every_registered_command_runs_with_real_fixtures_in_isolated_sandboxes` (main.rs:5876) | pdf-edit-properties, pdf-details-keyboard |
| `save_privacy_reports` (main.rs:260) | `privacy::SaveReportsRequest` (privacy.rs:183) | no | inside `ReportToSave` (privacy.rs:174): `markdown` | `ReportToSave.report` is `PrivacyReport`, a Rust-serialized report sent back, with flatten at privacy.rs:32 and kit/pdf/document_info.rs:196 | features/pdf-editor/PrivacyReport.tsx:491-497 | none | `save_request` *(helper)* (privacy.rs:852)<br>main.rs:5880 | pdf-privacy-check |
| `repair_pdf` (main.rs:265) | `remaining::RepairPdfRequest` (remaining.rs:237) | no | none | none | features/pdf-conversion/tools/repair.tsx:9-11 | none | none | pdf-conversion-requests |
| `redact_pdf` (main.rs:271) | `editor::RedactPdfRequest` (editor.rs:189) | no | `scope` (`default = "default_scope"`) | `PageScope` is externally tagged (editor.rs:25) | features/pdf-conversion/tools/redact.tsx:34-40 | none | none | pdf-conversion-requests |
| `compare_pdfs` (main.rs:277) | `remaining::ComparePdfsRequest` (remaining.rs:244) | no | `output_path` | none | features/pdf-conversion/tools/compare.tsx:20-22 | none | none | pdf-conversion-requests |
| `compress_files` (main.rs:290) | `CompressFilesRequest` (kit/compress.rs:23) | no | `strip_exif` | none | views/CompressFilesWorkspaceView.tsx:147 (`satisfies CompressFilesRequest`) | none | main.rs:5851 | compress-files |
| `extract_pdf_pages` (main.rs:296) | `remaining::PageSelectionRequest` (remaining.rs:25) | no | `page_ranges` | none | features/pdf-conversion/tools/extractPages.tsx:16-22 | none | none | pdf-conversion-requests |
| `merge_pdfs` (main.rs:305) | `remaining::MergePdfRequest` (remaining.rs:69) | no | `output_path` | none | features/pdf-conversion/tools/merge.tsx:26-28 | none | none | merge-list, pdf-conversion-requests |
| `split_pdf` (main.rs:342) | `remaining::SplitPdfRequest` (remaining.rs:34) | no on the struct; yes on nested `SplitMode` (remaining.rs:41) | `mode` (`RequestedSplitMode`) | `SplitMode` is tagged `kind`. `RequestedSplitMode` has a custom `Deserialize` (remaining.rs:60-64) that stores a parse error instead of failing deserialization | features/pdf-conversion/tools/split.tsx:109-115 | none | `split_pdf_every_n_requests_from_the_view_write_page_named_parts_or_reject_invalid_n` (main.rs:10172)<br>`split_request_keeps_only_the_selected_mode_fields` (remaining.rs:2984) | pdf-conversion-requests |
| `pdf_to_images` (main.rs:349) | `remaining::PdfToImagesRequest` (remaining.rs:78) | no | `page_range`, `pages`, `picks` | none | features/pdf-conversion/tools/pdfToImages.tsx:227-235 | none | none | pdf-conversion-requests |
| `convert_to_pdf` (main.rs:358) | `serde_json::Value`, parsed into `convert::ConvertToPdfRequest` (kit/pdf/convert.rs:225) by `parse_request` (convert.rs:280-292) | **yes** on the struct and on every option struct (convert.rs:94, 101, 115, 153, 171, 183, 190, 202) | `page_defaults`, `plain_text`, `markdown`, `tables`, `spreadsheets`, `presentations`, `web_pages`, `ebooks` | none | features/pdf-conversion/tools/convertToPdf.tsx:29 via `convertToPdfRequest` (views/ConvertToPdfControls.tsx:77) | none | main.rs:5757, 5760, 5771, 5790 (`every_registered_command_runs_with_real_fixtures_in_isolated_sandboxes`) | convert-to-pdf, convert-to-pdf-run |
| `convert_pasted_html` (main.rs:367) | `convert::PastedHtmlRequest` (convert.rs:216) | **yes** | `page_defaults`, `web_pages` | none | features/pdf-conversion/tools/convertToPdf.tsx:12 | none | none | convert-to-pdf |
| `create_formatted_pdf` (main.rs:381) | `formatted::FormattedPdfRequest` (kit/pdf/formatted.rs:255) | **yes**, nested throughout: `FormattedDocument` :201, `Run` :39, `ListItem` :47, `DocumentBlock` :56, `DocumentFont` :149, `PageSettings` :157 | none at the top level | `DocumentBlock` is tagged `kind` with `deny_unknown_fields` (formatted.rs:56) | views/FormattedPdfView.tsx:731-732 | none | `formatted_request` *(helper)* (main.rs:4754)<br>`request` *(helper)* (formatted.rs:595)<br>`the_request_is_a_structured_model_not_markup` (formatted.rs:868) | formatted-pdf |
| `preview_formatted_pdf` (main.rs:396) | `formatted::FormattedPreviewRequest` (formatted.rs:374) | **yes** | none | same as above | views/FormattedPdfPreview.tsx:69 | none | none | formatted-pdf |
| `extract_from_pdf` (main.rs:431) | `remaining::ExtractFromPdfRequest` (remaining.rs:784) | no | `page_range`, `preserve_layout`, `min_image_size` | none | views/ExtractFromPdfView.tsx:75-85 | none | none | feature-navigation |
| `pdf_to_epub` (main.rs:438) | `to_epub::PdfToEpubRequest` (kit/pdf/to_epub.rs:43) | no | `remove_headers_and_footers` (`default = "on"`), `cover`, `title`, `author`, `page_range` | none | views/PdfToEpubView.tsx:91-98; `overrides` at :78 | none | `a_request_without_the_new_choices_makes_a_cover_and_keeps_the_pdfs_details` (to_epub.rs:1643) | pdf-to-epub |
| `images_to_pdf` (main.rs:446) | `remaining::ImagesToPdfRequest` (remaining.rs:107) | no | `output_path`; inside `PageLayout` (remaining.rs:120): `page_size`, `margin`, `fit`, `orientation` | flatten `PageLayout` | features/pdf-conversion/tools/imagesToPdf.tsx:129-131 via `layoutRequest` (imagesToPdf.tsx:23) | none | `combine_with` *(helper)* (main.rs:1525) | pdf-conversion-requests, images-to-pdf-ordering |
| `ocr_pdf` (main.rs:458) | `vision::OcrRequest` (kit/vision.rs:57) | no | `page_range`, `force`, `language_overrides` | none | features/pdf-conversion/tools/ocr.tsx:113 via `ocrRequest` (ocrRequest.ts:12) | **`shared/ocr-request-sample.json`**: `tests/ocr-request.test.ts:8` and `the_shared_ocr_request_sample_parses_and_passes_the_boundary` (vision.rs:2026) | the same | ocr-language-picker, intake |
| `generate_icon_set` (main.rs:479) | `tools::IconSetRequest` (kit/images/tools.rs:575) | no | `square_rule` | none | features/media/iconSet.tsx:490-498; invoked at views/MediaWorkspaceView.tsx:82 | none | `the_square_rule_defaults_to_pad_when_the_request_leaves_it_out` (tools.rs:2880) | media-requests, intake |
| `create_gif` (main.rs:484) | `tools::GifCreateRequest` (tools.rs:629) | no | `frame_delay_ms` (`default_gif_delay_ms`), `loop_forever` (`default_gif_loop`), `frame_delay_overrides`, `output_path` | none | features/media/gifCreate.tsx:201-212; invoked at views/MediaWorkspaceView.tsx:82 | none | `gif_request_reads_the_ui_shape_and_defaults_to_no_overrides` (tools.rs:2185) | media-requests |
| `extract_gif_frames` (main.rs:495) | `tools::GifExtractRequest` (tools.rs:646) | no | none | none | features/media/gifExtract.tsx:70-73; invoked at views/MediaWorkspaceView.tsx:82 | none | none | gif-extract-results, media-requests |
| `process_tiff_pages` (main.rs:500) | `tools::TiffRequest` (tools.rs:656) | no | `pages`, `output_path`, `compression` | none | features/media/tiffPages.tsx:88-99; invoked at views/MediaWorkspaceView.tsx:82 | none | `tiff_requests_require_an_explicit_mode` (tools.rs:1831) | media-requests |
| `inspect_image_preview` (main.rs:525) | `tools::ImagePreviewRequest` (tools.rs:17) | no | none | none | features/pdf-conversion/tools/imagesToPdf.tsx:33<br>features/media/iconSet.tsx:235<br>features/media/GifPlayback.tsx:27<br>views/ImageEditorWorkspaceView.tsx:335<br>views/ImageEditStackPanel.tsx:266, :291 | none | none | image-edit-stack, media-requests, others |
| `inspect_tiff_pages` (main.rs:528) | `tools::TiffPreviewRequest` (tools.rs:670) | no | none | none | features/media/TiffPageInspector.tsx:113 | none | none | media-requests |
| `inspect_image_pages` (main.rs:531) | `tools::ImagePagesRequest` (tools.rs:673) | no | none | none | views/PDFConversionWorkspaceView.tsx:70 | none | none | intake |
| `inspect_image_edit_preview` (main.rs:534) | `tools::ImageEditPreviewRequest` (tools.rs:66) | no | none | `ImageEditPlan.edits`: `ImageEdit` is tagged `kind` (tools.rs:30) | views/ImageEditorWorkspaceView.tsx:357-358<br>views/ImageEditStackPanel.tsx:278-279; plan built by `imageEditRequestPlan` (features/image-editor/session.ts:34) | none | none. `image_plan` *(helper)* (kit/common/watermark.rs:78) deserializes only the nested `ImageEditPlan` | image-edit-stack, others |
| `export_image_edit_plan` (main.rs:537) | `tools::ImageEditExportRequest` (tools.rs:73); `output_location` lives inside `ImageEditPlan` (tools.rs:59) | no | none | `ImageEdit` is tagged `kind` | views/ImageEditorWorkspaceView.tsx:207-209 via `imageEditRequestPlan` | none | none. `image_plan` *(helper)* (watermark.rs:78) deserializes only the nested `ImageEditPlan` | intake, feature-navigation |
| `export_image_edit_stack` (main.rs:543) | `tools::ImageEditStackRequest` (tools.rs:171) | no on the struct; **yes** on nested `ImageEditSteps` (tools.rs:182) and `RemoveMetadataStep` (tools.rs:194) | `format`; every `ImageEditSteps` field | `WatermarkPosition` is `untagged` (watermark.rs:19), reached via `steps.watermark.position` | views/ImageEditorWorkspaceView.tsx:200-205 via `imageEditStackRequestSteps` (features/image-editor/session.ts:133) | none | `image_stack` *(helper)* (watermark.rs:73) | image-edit-stack, image-edit-destination, image-edit-limits |
| `save_formatted_draft` (main.rs:414) | `document: formatted::FormattedDocument` (formatted.rs:202), a direct argument rather than a `request` | **yes** | none | `DocumentBlock` is tagged `kind` | views/FormattedPdfView.tsx:654 | none | none | formatted-pdf |
| `set_output_settings` (settings.rs:116) | `settings: OutputSettings` (settings.rs:19), a direct argument | no | none | none | App.tsx:59 | none | none | crop-resize, pdf-scene-export, others |

### 1b. Commands that take only scalar or `Vec` arguments, or none

None of these has a request struct, so the serde columns do not apply. "Payload" is the TS argument object.

| Command | Rust signature | TS call sites | Playwright specs naming the command |
|---|---|---|---|
| `get_output_settings` | settings.rs:110, no arguments | App.tsx:52 | many |
| `get_last_save_folder` | settings.rs:122, no arguments | components/saveStep.ts:78 | many |
| `check_output_folder` | main.rs:57, `folder: PathBuf` | components/ToolScaffold.tsx:277, :400 | many |
| `cancel_run` | main.rs:52, `run_id: String` | components/CancelRun.tsx:47<br>views/PacksSection.tsx:393 | many |
| `inspect_intake_paths` | intake.rs:43, `paths: Vec<PathBuf>` | components/ToolScaffold.tsx:484 | many |
| `describe_intake_files` | intake.rs:76, `paths: Vec<PathBuf>` | components/ToolScaffold.tsx:604<br>views/PDFConversionWorkspaceView.tsx:52<br>views/CompressFilesWorkspaceView.tsx:86 | compress-files, merge-list, images-to-pdf-ordering |
| `estimate_compressed_size` | kit/compress_estimate.rs:81, `path`, `strip_exif: bool` | views/CompressFilesWorkspaceView.tsx:107 | compress-files |
| `acknowledge_activation` | shell/mod.rs:50, `activation_id` | components/ToolScaffold.tsx:527 | desktop-shell |
| `shell_ready` | shell/mod.rs:36, no arguments | hooks/useShellBridge.ts:55 | many |
| `open_paths` | shell/mod.rs:57, `paths: Vec<String>` | views/MainPage.tsx:221, :283 | desktop-shell |
| `set_document_title` | shell/mod.rs:62, `title` | views/MainPage.tsx:343 | desktop-shell |
| `open_output_path` | file_actions.rs:94, `path` | components/ResultList.tsx:244, 351, 451, 612 | many |
| `reveal_output_path` | file_actions.rs:100, `path` | components/ResultList.tsx:248, 362, 454, 615<br>features/pdf-editor/PrivacyReport.tsx:429 | many |
| `reveal_output_paths` | file_actions.rs:106, `paths` | components/ResultList.tsx:269 | compress-files |
| `open_third_party_notices` | file_actions.rs:125, no arguments | views/SettingsPage.tsx:294 | feature-navigation |
| `open_sponsor_page` | file_actions.rs:135, no arguments | views/SettingsPage.tsx:317 | feature-navigation |
| `get_quick_actions` | main.rs:607, no arguments | views/SettingsPage.tsx:142 | many |
| `set_quick_actions` | main.rs:615, `ids: Vec<String>` | views/SettingsPage.tsx:150 | feature-navigation |
| `list_packs` | packs.rs:220, no arguments | views/PacksSection.tsx:318, :343 | settings-packs |
| `ocr_languages` | packs.rs:213, no arguments | views/OcrLanguagePicker.tsx:96 | ocr-language-picker |
| `script_packs` | packs.rs:206, no arguments | features/pdf-editor/ScriptPackPrompt.tsx:26 | formatted-pdf, pdf-scene |
| `install_pack` | packs/download.rs:111, `pack_id`, `run_id` | features/pdf-editor/ScriptPackPrompt.tsx:49<br>components/ResultList.tsx:200<br>views/PacksSection.tsx:363<br>views/OcrLanguagePicker.tsx:149 | settings-packs, pack-results, others |
| `uninstall_pack` | packs/uninstall.rs:233, `pack_id` | views/PacksSection.tsx:381 | settings-packs |
| `inspect_pack_file` | packs/install.rs:224, `path` | views/PacksSection.tsx:401 | settings-packs |
| `install_pack_file` | packs/install.rs:233, `path` | views/PacksSection.tsx:412 | settings-packs |
| `list_formatted_pdf_fonts` | main.rs:402, no arguments | views/FormattedPdfFonts.tsx:36 | formatted-pdf |
| `load_formatted_draft` | main.rs:408, no arguments | views/FormattedPdfView.tsx:230 | formatted-pdf |
| `clear_formatted_draft` | main.rs:420, no arguments | views/FormattedPdfView.tsx:653, :666 | formatted-pdf |

`save_formatted_draft` and `set_output_settings` take one struct argument and are listed in 1a. Section 1a has 50 commands (48 `request` commands plus these 2). Adding the 28 commands above gives 78.

### 1c. Registered but never invoked from TS

| Command | Rust fn | Request struct |
|---|---|---|
| `blur_faces` | main.rs:469 | `vision::VisionRequest` |
| `remove_image_background` | main.rs:474 | `vision::VisionRequest` |
| `inspect_image_metadata` | main.rs:522 | `tools::MetadataRequest` |
| `preview_pdf_scene` | main.rs:158 | `scene::PreviewRequest` (scene.rs:96, flatten `StageSections`) |

`registry/index.ts:47-48` defines the `blur_faces` and `remove_image_background` tools. `views/MainPage.tsx:752` renders `PlannedToolView` for a utility without a workspace; whether that branch is the one these two tools take was not traced. `inspect_image_metadata` appears in Playwright mock handlers, for example `tests/ui/feature-navigation.spec.ts:165`.

## 2. UI sites that read meaning from native error or refusal text

"Arrives as" records the form the TS code receives. A `String`-error command rejects with a string. A `ToolError` command rejects with a serialized object `{ kind, details?, message, pointer }`, as defined at kit/contracts.rs:122-130 with `kind` flattened. A `JobOutcome` failure carries `failure.message`.

| # | TS file:line | Pattern | Fed by (command, and how the text arrives) | Rust producer(s) | What the UI derives |
|---|---|---|---|---|---|
| 1 | features/pdf-editor/pageSelection.ts:158 | `message.split("\n")`: first line is the title, the rest are reasons | `export_pdf_scene` → `failure.message` with `kind === 'invalidInput'` (views/PDFEditorWorkspaceView.tsx:277, :281) | kit/pdf/scene.rs:1605-1606 joins the title and reasons with `\n`. Reasons come from scene.rs:1560-1603, for example :1563. | The refusal title and the list of reasons for the "restore pages" dialog |
| 2 | features/pdf-editor/pageSelection.ts:159 | `/^Pages? (.+) can’t be removed\.$/`. The pattern uses a U+2019 apostrophe. | same as #1 | `format!("{} can’t be removed.", capitalized(&page_numbers(&blocked)))` (scene.rs:1605); `page_numbers` at scene.rs:1438 | Whether the failure is a removal refusal at all. When it is, the export failure is not rewritten (PDFEditorWorkspaceView.tsx:281) and `setRefused` opens the dialog (:278). |
| 3 | features/pdf-editor/pageSelection.ts:161 | `/(\d+) to (\d+)\|(\d+)/g` over the captured page list | same as #1 | `page_numbers` (scene.rs:1438-1450) emits `page N`, or ranges as `A to B` joined by `,` and `and` | The original page numbers that must stay; ranges are expanded |
| 4 | views/pdfPreviewHelpers.ts:26 (`isLockedPdfError`), also used at :30 | `/password-protected/i` | `pdfEditorErrorMessage` at PDFEditorWorkspaceView.tsx:282 (`export_pdf_scene` `failure.message`), :544 (`inspect_pdf_scene`, `ToolError` object; `errorText` reads `.message` at pdfPreviewHelpers.ts:19), :566 (`inspect_pdf_scene_page`, string), :634 (`preview_pdf_scene_pages`, string) | `LOCKED_PDF_MESSAGE` (scene.rs:180), returned by `load` (scene.rs:185) and `locked_pdf()` (scene.rs:182). The TS file keeps a copy of the string at pdfPreviewHelpers.ts:25. | Replaces the text with `LOCKED_PDF_MESSAGE` |
| 5 | views/pdfPreviewHelpers.ts:31 | `/bookmarks? or destinations?/i` | same four call sites as #4 | scene.rs:932, in `scene_preflight` (scene.rs:880). That runs on both the export and the preview path: `preview_pages` → `compose_with` (scene.rs:1432) → `run_stages` → `stage_preflight` (:1383) → `overlay_preflight` (:1374) → `scene_preflight` (:1379) | Fixed message: bookmarks or destinations cannot be preserved |
| 6 | views/pdfPreviewHelpers.ts:34 | `/annotations?\|form widgets?/i` | same | scene.rs:921, :924, :927 (`scene_preflight`). Because the pattern also matches the bare word `annotation`, it catches the annotation-validation messages at scene.rs:995, 1000, 1011, 1031, 1040, 1044 and 1087, and at kit/pdf/mod.rs:327 (`invalid_annotation`, reached via `validate_page_annotations` in `preflight`, mod.rs:934). Reachability of each of these was not traced one by one. **This list is not exhaustive.** | Fixed message: annotations or form fields cannot be preserved |
| 7 | views/pdfPreviewHelpers.ts:37 | `/navigation or form structures?/i` | same | The only text match is kit/pdf/mod.rs:285 (`enforce_policy`, for `PdfMutationIntent::General` only). `scene_preflight` calls `signed_mutation_preflight(…, ValidateOnly)` (scene.rs:881), so the General branch is not reached on these paths. **The text matches, but no producer is reachable from the four feeding commands.** | Fixed message: the page edit could break bookmarks or form fields |
| 8 | views/pdfPreviewHelpers.ts:40 | `/tagged pdf\|structure mappings?\|structtreeroot\|parenttree/i` | same | scene.rs:897 (`scene_preflight`) is reachable. mod.rs:288 is skipped for `ValidateOnly` (mod.rs:287), so it is not reachable through `scene_preflight`. | Fixed message: tagged structure cannot be preserved |
| 9 | views/pdfPreviewHelpers.ts:43 | `/nested or unsupported page tree\|page-tree/i` | same | scene.rs:882; `preflight` page-tree checks at mod.rs:898, 908, 911-915, 928, reached via `signed_mutation_preflight` (mod.rs:887-891); scene.rs:1860-1861 (`apply_overlays`) | Fixed message: the page structure cannot be edited safely |
| 10 | features/pdf-conversion/ConversionPanel.tsx:48 (`countFailure`, used at :160) | `/password\|encrypt/i` on `String(error)` | `inspect_pdf_scene` (ConversionPanel.tsx:158), which returns `Result<_, ToolError>` (main.rs:116). Rejection is a `ToolError` **object**, and `String()` of a plain object is `"[object Object]"`. The Playwright mock rejects with the plain string `"This PDF needs a password."` (tests/ui/pdf-conversion-requests.spec.ts:27). | `LOCKED_PDF_MESSAGE` (scene.rs:180), via `locked_pdf()` (:182), which `scene::inspect` returns on a decryption or password load error and on `is_encrypted()` (scene.rs:2232-2241) | Page count `"locked"` versus `"unreadable"` in the PDF to Images estimate (features/pdf-conversion/tools/pdfToImages.tsx:72) |
| 11 | views/FormattedPdfView.tsx:268 (`missingImage`) | `failure.message.includes(\`It was at ${block.path}.\`)` | `create_formatted_pdf` → `failure.message` with `kind === 'invalidInput'` (:732) | kit/pdf/formatted.rs:135, `"{name} is missing. It was at {path}. Nothing was written. …"` | Which image block is missing, so the UI can point at it |

The total is 11 pattern rows across 4 files, in 4 functions:

| File | Function | Rows |
|---|---|---|
| pageSelection.ts | `removalRefusal` | 1-3 |
| pdfPreviewHelpers.ts | `pdfEditorErrorMessage` / `isLockedPdfError` | 4-9 |
| ConversionPanel.tsx | `countFailure` | 10 |
| FormattedPdfView.tsx | `missingImage` | 11 |

**Tests on each side of these parses**

- **`removalRefusal`:** tested in TS with hand-written strings (tests/pdf-page-selection.test.ts:145-152). The Rust message is asserted separately (scene.rs:5514-5516). No fixture is shared.
- **`pdfEditorErrorMessage` regexes:** no TS unit test matches them against Rust strings. `LOCKED_PDF_MESSAGE` is duplicated verbatim in TS (pdfPreviewHelpers.ts:25) and Rust (scene.rs:180).

**Swept with no hits**

- `=== "…"` comparisons against message, error, reason, detail, note or warning strings.
- `.toLowerCase()` on those values.
- String operations on `warnings`, `outcome.reason` or `note`. Warnings are structured: `OutcomeWarning` (contracts.rs:611) and `WarningKind`, tagged `code` (contracts.rs:573).
- `views/FormattedPdfPreview.tsx:34-42` reads structured fields (`script`, `pointer.kind`, `pointer.packId`), not text.
- `views/PDFEditorWorkspaceView.tsx:154` reads `error.kind` and `error.details.limit`, not text.

## 3. Adjacent sites (outside the Section 2 count)

### 3a. Data recovered from `JobOutcome.detail` text on success

| TS file:line | Pattern | Command | Rust producer | Derived |
|---|---|---|---|---|
| views/BatesView.tsx:34-36 (`UNUSED = " unused"` at :24) | `detail.endsWith(" unused")`, then a slice | `bates_number_pdfs` | kit/pdf/bates.rs:172: `range` on success, `format!("{range} unused")` otherwise | The stamped range and whether it went unused |
| features/pdf-editor/PropertiesSurface.tsx:115 | `JSON.parse(detail)` | `read_pdf_properties` | kit/pdf/properties.rs:164, `serde_json::to_string(&CurrentProperties { … })` | Current title, author and dates, plus `signed` |
| views/PdfToEpubView.tsx:30 | `JSON.parse(outcome.detail)` | `read_pdf_properties` | properties.rs:164 | Title and author defaults for the EPUB |
| features/pdf-editor/PrivacyReport.tsx:223 | `JSON.parse(outcome.detail)` | `inspect_pdf_privacy` | kit/pdf/privacy.rs:147-148, `serde_json::to_string(&report)` | The privacy report. It is sent back to Rust inside `save_privacy_reports` (`ReportToSave.report`) |

### 3b. Display-only cleanup of error text

| TS file:line | Pattern | Command |
|---|---|---|
| views/pdfPreviewHelpers.ts:21 | `replace(/^(?:Error:\s*)+/i, '')` | PDF Editor errors (feeds Section 2 rows 4-9) |
| features/pdf-editor/RedactInspector.tsx:53 | `replace(/^(?:Error:\s*)+/i, '')` | `find_pdf_scene_text` (string error, main.rs:139) |
