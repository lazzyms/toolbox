#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod file_actions;
mod intake;
mod kit;
mod packs;
mod quick_action;
mod settings;
mod shell;

use crate::file_actions::{open_output_path, open_sponsor_page, open_third_party_notices, reveal_output_path, reveal_output_paths};
use crate::kit::common::{note_renamed, JobOutcome};
use crate::kit::images::ImageProcessor;
use crate::kit::images::tools;
use crate::kit::compress::{compress_file, CompressFilesRequest};
use crate::kit::pdf::{bates, convert, editor, formatted, formatted_draft, metadata, privacy, properties, remaining, scene, to_epub, PDFProcessor};
use crate::kit::pdf::page_ranges::{require_page_ranges, validate_page_ranges};
use crate::kit::vision;
use crate::packs::uninstall::RunPacks;
use crate::kit::contracts::{command_supports_preview, validate_command_inputs, validate_page_selection, ConvertImagesRequest, OutcomeState, PasswordRequest, ToolError};
use crate::kit::common::batch_runner::{BatchRunner, FileEvent, FolderCheck, RunEvents};
use crate::kit::password::PasswordProcessor;
use std::sync::Arc;

const BATCH_PROGRESS_EVENT: &str = "batch-progress";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchProgress<'a> {
    run_id: &'a str,
    #[serde(flatten)]
    event: &'a FileEvent,
}

// Callers that send no runId keep the old silent behavior.
impl<'de> tauri::ipc::CommandArg<'de, tauri::Wry> for RunEvents {
    fn from_command(command: tauri::ipc::CommandItem<'de, tauri::Wry>) -> Result<Self, tauri::ipc::InvokeError> {
        let webview = command.message.webview();
        let run_id = <Option<String> as tauri::ipc::CommandArg<'de, tauri::Wry>>::from_command(tauri::ipc::CommandItem { key: "runId", ..command })?;
        Ok(match run_id {
            None => RunEvents::silent(),
            Some(run_id) => RunEvents::for_run(run_id.clone(), move |event| {
                use tauri::Emitter;
                let _ = webview.emit(BATCH_PROGRESS_EVENT, BatchProgress { run_id: &run_id, event: &event });
            }),
        })
    }
}
use tauri::Manager;

#[tauri::command]
fn cancel_run(run_id: String) -> bool {
    crate::kit::common::batch_runner::cancel_run(&run_id)
}

#[tauri::command]
fn check_output_folder(folder: std::path::PathBuf) -> FolderCheck {
    crate::kit::common::batch_runner::check_output_folder(&folder)
}

#[tauri::command]
async fn remove_password(events: RunEvents, request: PasswordRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "remove_password", request.paths.clone(), &request.output_location, &request, |request, path| {
        let password = request.password_for(&path);
        PasswordProcessor::remove_password(path, password, &request.output_location)
    })
}

#[tauri::command]
async fn protect_files(events: RunEvents, request: PasswordRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "protect_files", request.paths.clone(), &request.output_location, &request, |request, path| {
        let password = request.password_for(&path);
        PasswordProcessor::protect(path, password, &request.output_location)
    })
}

#[tauri::command]
async fn convert_images(events: RunEvents, request: ConvertImagesRequest) -> Vec<JobOutcome> {
    let img_format = match tools::parse_convert_target(&request.format, request.tiff_compression) {
        Ok(format) => format,
        Err(error) => {
            if request.paths.is_empty() {
                return vec![JobOutcome::failure(std::path::PathBuf::new(), ToolError::invalid_input(error))];
            }
            return request.paths.into_iter().map(|path| JobOutcome::failure(path, ToolError::invalid_input(error.clone()))).collect();
        }
    };

    let request = Arc::new(request);
    BatchRunner::run(&events, "convert_images", request.paths.clone(), &request.output_location, &request, move |request, path| {
        ImageProcessor::convert(path, img_format, request.output_location.clone())
    })
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectPdfRequest {
    path: std::path::PathBuf,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectPdfScenePageRequest {
    path: std::path::PathBuf,
    page_index: usize,
}

#[tauri::command]
fn inspect_pdf(request: InspectPdfRequest) -> Result<metadata::PdfDocumentMetadata, String> {
    metadata::inspect(&request.path)
}

#[tauri::command]
async fn inspect_pdf_scene(request: InspectPdfRequest) -> Result<metadata::PdfDocumentMetadata, ToolError> {
    tauri::async_runtime::spawn_blocking(move || scene::inspect(&request.path)).await.map_err(|error| ToolError::processing(error.to_string()))?
}

#[tauri::command]
async fn inspect_pdf_form(request: InspectPdfRequest) -> Result<scene::FormInspection, String> {
    tauri::async_runtime::spawn_blocking(move || scene::inspect_form(&request.path)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn inspect_pdf_scene_page(request: InspectPdfScenePageRequest) -> Result<metadata::PdfPageMetadata, String> {
    tauri::async_runtime::spawn_blocking(move || scene::inspect_page(&request.path, request.page_index)).await.map_err(|error| error.to_string())?
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindPdfSceneTextRequest {
    path: std::path::PathBuf,
    query: String,
    match_case: bool,
}

#[tauri::command]
async fn find_pdf_scene_text(request: FindPdfSceneTextRequest) -> Result<Vec<scene::PdfTextMatch>, String> {
    tauri::async_runtime::spawn_blocking(move || scene::find_text(&request.path, &request.query, request.match_case)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn inspect_pdf_watermark_image(request: InspectPdfRequest) -> Result<scene::WatermarkImageInfo, String> {
    tauri::async_runtime::spawn_blocking(move || scene::inspect_watermark_image(&request.path)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn inspect_signature_image(request: InspectPdfRequest) -> Result<scene::SignatureSize, String> {
    tauri::async_runtime::spawn_blocking(move || scene::inspect_signature_image(&request.path)).await.map_err(|error| error.to_string())?
}

fn run_packs(app: &tauri::AppHandle) -> RunPacks {
    RunPacks::new(packs::app_data(app), app.package_info().version.to_string(), packs::load_catalog())
}

#[tauri::command]
async fn preview_pdf_scene(app: tauri::AppHandle, request: scene::PreviewRequest) -> Result<scene::ScenePreview, String> {
    run_preview_pdf_scene(request, run_packs(&app)).await
}

async fn run_preview_pdf_scene(request: scene::PreviewRequest, packs: RunPacks) -> Result<scene::ScenePreview, String> {
    if !command_supports_preview("export_pdf_scene") { return Err("PDF scene preview is unavailable in this build.".to_string()); }
    tauri::async_runtime::spawn_blocking(move || scene::preview(&request, &packs)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn preview_pdf_scene_pages(app: tauri::AppHandle, request: scene::PreviewPagesRequest) -> Result<Vec<scene::IndexedScenePreview>, String> {
    run_preview_pdf_scene_pages(request, run_packs(&app)).await
}

async fn run_preview_pdf_scene_pages(request: scene::PreviewPagesRequest, packs: RunPacks) -> Result<Vec<scene::IndexedScenePreview>, String> {
    if !command_supports_preview("export_pdf_scene") { return Err("PDF scene preview is unavailable in this build.".to_string()); }
    tauri::async_runtime::spawn_blocking(move || scene::preview_pages(&request, &packs)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn render_pdf_source_thumbnails(request: scene::SourceThumbnailsRequest) -> Result<Vec<scene::SourceThumbnail>, ToolError> {
    tauri::async_runtime::spawn_blocking(move || scene::source_thumbnails(&request)).await.map_err(|error| ToolError::processing(error.to_string()))?
}

#[tauri::command]
async fn classify_pdf_blank_pages(request: scene::BlankPagesRequest) -> Result<Vec<scene::BlankPageClassification>, ToolError> {
    tauri::async_runtime::spawn_blocking(move || scene::blank_pages(&request)).await.map_err(|error| ToolError::processing(error.to_string()))?
}

#[tauri::command]
async fn export_pdf_scene(app: tauri::AppHandle, events: RunEvents, request: scene::ExportRequest) -> Vec<JobOutcome> {
    let chosen = request.output_path.clone();
    let outcomes = run_export_pdf_scene(events, request, run_packs(&app)).await;
    settings::remember_chosen_save(&app, chosen.as_deref(), outcomes)
}

async fn run_export_pdf_scene(events: RunEvents, request: scene::ExportRequest, packs: RunPacks) -> Vec<JobOutcome> {
    let run = Arc::new(scene::SceneRun { request, packs });
    BatchRunner::run(&events, "export_pdf_scene", run.request.paths.clone(), &run.request.output_location, &run, scene::export)
}

/// Rejects the whole run when a ranged page scope can't apply to any file, before any file is read.
fn check_ranged_scope(command: &str, paths: &[std::path::PathBuf], scope: &editor::RangedPageScope) -> Result<(), Vec<JobOutcome>> {
    match scope {
        editor::RangedPageScope::All => Ok(()),
        editor::RangedPageScope::Selected { pages } => validate_page_selection(command, paths, Some(pages.as_slice())),
        editor::RangedPageScope::Range { ranges } => require_page_ranges(paths, ranges).map(drop),
    }
}

#[tauri::command]
async fn crop_pdf(events: RunEvents, request: editor::CropPdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = check_ranged_scope("crop_pdf", &request.paths, &request.scope) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "crop_pdf", request.paths.clone(), &request.output_location, &request, editor::crop)
}

#[tauri::command]
async fn resize_pdf(events: RunEvents, request: editor::ResizePdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = check_ranged_scope("resize_pdf", &request.paths, &request.scope) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "resize_pdf", request.paths.clone(), &request.output_location, &request, editor::resize)
}

#[tauri::command]
async fn bates_number_pdfs(events: RunEvents, request: bates::BatesRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("bates_number_pdfs", &request.paths) { return outcomes; }
    let (plan, run) = match bates::plan(&request) { Ok(planned) => planned, Err(outcomes) => return outcomes };
    let plan = Arc::new(plan);
    let outcomes = BatchRunner::run(&events, "bates_number_pdfs", run, &request.output_location, &plan, bates::number);
    bates::report(&plan, outcomes)
}

#[tauri::command]
async fn rotate_pdf(events: RunEvents, request: remaining::RotatePdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_page_selection("rotate_pdf", &request.paths, request.pages.as_deref()) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "rotate_pdf", request.paths.clone(), &request.output_location, &request, remaining::rotate)
}

/// Reads each PDF and returns one report per file. It saves nothing, so it never touches an output folder.
#[tauri::command]
async fn inspect_pdf_privacy(events: RunEvents, request: privacy::PrivacyRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::inspect(&events, "inspect_pdf_privacy", request.paths.clone(), &request, privacy::inspect_job)
}

#[tauri::command]
async fn read_pdf_properties(events: RunEvents, request: properties::ReadPropertiesRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::inspect(&events, "edit_pdf_properties", request.paths.clone(), &request, properties::read_job)
}

#[tauri::command]
async fn edit_pdf_properties(events: RunEvents, request: properties::EditPropertiesRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = properties::validate(&request) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "edit_pdf_properties", request.paths.clone(), &request.output_location, &request, properties::edit_job)
}

/// Saves the reports the view already holds, one "-details" file per PDF. It never opens a PDF.
#[tauri::command]
async fn save_privacy_reports(request: privacy::SaveReportsRequest) -> Vec<JobOutcome> {
    privacy::save_reports(&request)
}

#[tauri::command]
async fn repair_pdf(events: RunEvents, request: remaining::RepairPdfRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "repair_pdf", request.paths.clone(), &request.output_location, &request, remaining::repair)
}

#[tauri::command]
async fn redact_pdf(events: RunEvents, request: editor::RedactPdfRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "redact_pdf", request.paths.clone(), &request.output_location, &request, editor::redact)
}

#[tauri::command]
async fn compare_pdfs(app: tauri::AppHandle, request: remaining::ComparePdfsRequest) -> Vec<JobOutcome> {
    let outcomes = run_compare_pdfs(&request).await;
    settings::remember_chosen_save(&app, request.output_path.as_deref(), outcomes)
}

async fn run_compare_pdfs(request: &remaining::ComparePdfsRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("compare_pdfs", &request.paths) { return outcomes; }
    let request = request.clone();
    aggregate_outcomes("compare_pdfs", &request.paths.clone(), move || note_renamed(remaining::compare(&request), request.output_path.as_deref()))
}

/// Each file is checked and compressed on its own, so an unsupported or locked file fails alone.
#[tauri::command]
async fn compress_files(events: RunEvents, request: CompressFilesRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "compress_files", request.paths.clone(), &request.output_location, &request, compress_file)
}

#[tauri::command]
async fn extract_pdf_pages(events: RunEvents, request: remaining::PageSelectionRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("extract_pdf_pages", &request.paths) { return outcomes; }
    let explicit_pages = request.page_ranges.as_deref().filter(|range| !range.trim().is_empty()).is_none().then_some(request.pages.as_slice());
    if let Err(outcomes) = validate_page_selection("extract_pdf_pages", &request.paths, explicit_pages) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "extract_pdf_pages", request.paths.clone(), &request.output_location, &request, remaining::extract_pages)
}

#[tauri::command]
async fn merge_pdfs(app: tauri::AppHandle, request: remaining::MergePdfRequest) -> Vec<JobOutcome> {
    let outcomes = run_merge_pdfs(&request).await;
    settings::remember_chosen_save(&app, request.output_path.as_deref(), outcomes)
}

async fn run_merge_pdfs(request: &remaining::MergePdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("merge_pdfs", &request.paths) { return outcomes; }
    let request = request.clone();
    aggregate_entries("merge_pdfs", &request.paths.clone(), request.output_path.clone(), move || remaining::merge(&request))
}

/// Runs a many-to-one job under its recorded limits. The combined outcome stands for the run, but when the job
/// also reports one entry per input, each input gets its own row with its own notes or reason instead.
fn aggregate_entries<F>(command: &str, paths: &[std::path::PathBuf], chosen: Option<std::path::PathBuf>, job: F) -> Vec<JobOutcome>
where
    F: FnOnce() -> remaining::Merged + Send + 'static,
{
    let reported = Arc::new(std::sync::Mutex::new(None));
    let sink = Arc::clone(&reported);
    let aggregate = run_aggregate(command, paths, move || {
        let merged = job();
        let combined = merged.combined.clone();
        *sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(merged);
        combined
    });
    let reported = reported.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    let speaks_for_run = |merged: &remaining::Merged| merged.combined == aggregate && merged.entries.len() == paths.len();
    let Some(remaining::Merged { mut entries, .. }) = reported.filter(speaks_for_run) else {
        return combine_aggregate(paths, note_renamed(aggregate, chosen.as_deref()));
    };
    if let Some(first_added) = entries.iter_mut().find(|entry| matches!(entry.state, OutcomeState::Succeeded { .. })) {
        *first_added = note_renamed(first_added.clone(), chosen.as_deref());
    }
    entries
}

#[tauri::command]
async fn split_pdf(events: RunEvents, request: remaining::SplitPdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("split_pdf", &request.paths) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "split_pdf", request.paths.clone(), &request.output_location, &request, remaining::split)
}

#[tauri::command]
async fn pdf_to_images(events: RunEvents, request: remaining::PdfToImagesRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("pdf_to_images", &request.paths) { return outcomes; }
    if let Err(outcomes) = validate_page_selection("pdf_to_images", &request.paths, request.pages.as_deref()) { return outcomes; }
    if let Err(outcomes) = validate_page_ranges(&request.paths, request.page_range()) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "pdf_to_images", request.paths.clone(), &request.output_location, &request, remaining::to_images)
}

#[tauri::command]
async fn convert_to_pdf(app: tauri::AppHandle, events: RunEvents, request: serde_json::Value) -> Vec<JobOutcome> {
    run_convert_to_pdf(events, request, run_packs(&app)).await
}

async fn run_convert_to_pdf(events: RunEvents, request: serde_json::Value, packs: RunPacks) -> Vec<JobOutcome> {
    convert::run(&events, request, packs)
}

#[tauri::command]
async fn convert_pasted_html(app: tauri::AppHandle, request: convert::PastedHtmlRequest) -> Vec<JobOutcome> {
    let outcomes = run_convert_pasted_html(request.clone(), run_packs(&app)).await;
    settings::remember_chosen_save(&app, Some(&request.output_path), outcomes)
}

async fn run_convert_pasted_html(request: convert::PastedHtmlRequest, packs: RunPacks) -> Vec<JobOutcome> {
    let output_path = request.output_path.clone();
    let limits = convert::pasted_html_limits();
    let mut outcome = limits.run_in_memory(move || convert::pasted_html(request, &packs));
    outcome.input_path = output_path;
    vec![outcome]
}

#[tauri::command]
async fn create_formatted_pdf(app: tauri::AppHandle, request: formatted::FormattedPdfRequest) -> Vec<JobOutcome> {
    let outcomes = run_create_formatted_pdf(request.clone(), run_packs(&app)).await;
    settings::remember_chosen_save(&app, Some(&request.output_path), outcomes)
}

async fn run_create_formatted_pdf(request: formatted::FormattedPdfRequest, packs: RunPacks) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs(formatted::COMMAND, &[]) { return outcomes; }
    let output_path = request.output_path.clone();
    let mut outcome = formatted::limits().run_in_memory(move || formatted::create(&request, &packs));
    outcome.input_path = output_path;
    vec![outcome]
}

/// Draws the document's first pages as saving would lay them out, without writing anything.
#[tauri::command]
async fn preview_formatted_pdf(app: tauri::AppHandle, request: formatted::FormattedPreviewRequest) -> Result<formatted::FormattedPreview, formatted::PreviewError> {
    run_preview_formatted_pdf(request, run_packs(&app)).await
}

/// The families the Formatted PDF font picker offers: bundled first, then the ones installed on this computer.
#[tauri::command]
async fn list_formatted_pdf_fonts() -> Result<formatted::FontChoices, String> {
    tauri::async_runtime::spawn_blocking(formatted::font_choices).await.map_err(|error| error.to_string())?
}

/// The Formatted PDF draft kept on this device, if there is one, or why the stored one couldn't be used.
#[tauri::command]
async fn load_formatted_draft(app: tauri::AppHandle) -> Result<formatted_draft::DraftLoad, String> {
    let path = settings::app_data_file(&app, formatted_draft::DRAFT_FILE)?;
    tauri::async_runtime::spawn_blocking(move || formatted_draft::load(&path)).await.map_err(|error| error.to_string())
}

#[tauri::command]
async fn save_formatted_draft(app: tauri::AppHandle, document: formatted::FormattedDocument) -> Result<formatted_draft::FormattedDraft, String> {
    let path = settings::app_data_file(&app, formatted_draft::DRAFT_FILE)?;
    tauri::async_runtime::spawn_blocking(move || formatted_draft::save(&path, document)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn clear_formatted_draft(app: tauri::AppHandle) -> Result<(), String> {
    let path = settings::app_data_file(&app, formatted_draft::DRAFT_FILE)?;
    tauri::async_runtime::spawn_blocking(move || formatted_draft::clear(&path)).await.map_err(|error| error.to_string())?
}

async fn run_preview_formatted_pdf(request: formatted::FormattedPreviewRequest, packs: RunPacks) -> Result<formatted::FormattedPreview, formatted::PreviewError> {
    if !command_supports_preview(formatted::COMMAND) { return Err("Formatted PDF preview is unavailable in this build.".into()); }
    tauri::async_runtime::spawn_blocking(move || formatted::preview(&request, &packs)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn extract_from_pdf(events: RunEvents, request: remaining::ExtractFromPdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("extract_from_pdf", &request.paths) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "extract_from_pdf", request.paths.clone(), &request.output_location, &request, remaining::extract)
}

#[tauri::command]
async fn pdf_to_epub(events: RunEvents, request: to_epub::PdfToEpubRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("pdf_to_epub", &request.paths) { return outcomes; }
    if let Err(outcomes) = validate_page_ranges(&request.paths, request.page_range.as_deref()) { return outcomes; }
    let request = Arc::new(request);
    BatchRunner::run(&events, "pdf_to_epub", request.paths.clone(), &request.output_location, &request, to_epub::convert)
}

#[tauri::command]
async fn images_to_pdf(app: tauri::AppHandle, request: remaining::ImagesToPdfRequest) -> Vec<JobOutcome> {
    let outcomes = run_images_to_pdf(&request).await;
    settings::remember_chosen_save(&app, request.output_path.as_deref(), outcomes)
}

async fn run_images_to_pdf(request: &remaining::ImagesToPdfRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("images_to_pdf", &request.paths) { return outcomes; }
    let request = request.clone();
    aggregate_entries("images_to_pdf", &request.paths.clone(), request.output_path.clone(), move || remaining::images_to_pdf(&request))
}

#[tauri::command]
async fn ocr_pdf(app: tauri::AppHandle, events: RunEvents, request: vision::OcrRequest) -> Vec<JobOutcome> {
    run_ocr_pdf(events, request, run_packs(&app)).await
}

async fn run_ocr_pdf(events: RunEvents, request: vision::OcrRequest, packs: RunPacks) -> Vec<JobOutcome> {
    if let Err(outcomes) = vision::validate_ocr_request(&request, &packs) { return outcomes; }
    if let Err(outcomes) = validate_command_inputs("ocr_pdf", &request.paths) { return outcomes; }
    let run = Arc::new(vision::OcrRun { request, packs });
    BatchRunner::run(&events, "ocr_pdf", run.request.paths.clone(), &run.request.output_location, &run, vision::ocr_pdf)
}
#[tauri::command]
async fn blur_faces(events: RunEvents, request: vision::VisionRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "blur_faces", request.paths.clone(), &request.output_location, &request, vision::blur_faces)
}
#[tauri::command]
async fn remove_image_background(events: RunEvents, request: vision::VisionRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "remove_image_background", request.paths.clone(), &request.output_location, &request, vision::remove_background)
}
#[tauri::command]
async fn generate_icon_set(events: RunEvents, request: tools::IconSetRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "generate_icon_set", request.paths.clone(), &request.output_location, &request, tools::icon_set)
}
#[tauri::command]
async fn create_gif(app: tauri::AppHandle, request: tools::GifCreateRequest) -> Vec<JobOutcome> {
    let outcomes = run_create_gif(&request).await;
    settings::remember_chosen_save(&app, request.output_path.as_deref(), outcomes)
}

async fn run_create_gif(request: &tools::GifCreateRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("create_gif", &request.paths) { return outcomes; }
    let request = request.clone();
    aggregate_outcomes("create_gif", &request.paths.clone(), move || note_renamed(tools::gif_create(&request), request.output_path.as_deref()))
}
#[tauri::command]
async fn extract_gif_frames(events: RunEvents, request: tools::GifExtractRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "extract_gif_frames", request.paths.clone(), &request.output_location, &request, tools::gif_extract)
}
#[tauri::command]
async fn process_tiff_pages(app: tauri::AppHandle, events: RunEvents, request: tools::TiffRequest) -> Vec<JobOutcome> {
    match request.mode {
        tools::TiffMode::Split => run_split_tiff_pages(&events, request),
        tools::TiffMode::Combine => {
            let outcomes = run_combine_tiff_pages(&request).await;
            settings::remember_chosen_save(&app, request.output_path.as_deref(), outcomes)
        }
    }
}

/// Split is a per-file batch: a corrupt or one-page TIFF settles alone and the rest still run.
fn run_split_tiff_pages(events: &RunEvents, request: tools::TiffRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(events, "process_tiff_pages", request.paths.clone(), &request.output_location, &request, tools::tiff_split)
}

async fn run_combine_tiff_pages(request: &tools::TiffRequest) -> Vec<JobOutcome> {
    if let Err(outcomes) = validate_command_inputs("process_tiff_pages", &request.paths) { return outcomes; }
    let request = request.clone();
    aggregate_outcomes("process_tiff_pages", &request.paths.clone(), move || note_renamed(tools::tiff_combine(&request), request.output_path.as_deref()))
}
#[tauri::command]
fn inspect_image_metadata(request: tools::MetadataRequest) -> Vec<crate::kit::images::metadata::MetadataInspection> { request.paths.into_iter().map(crate::kit::images::metadata::inspect).collect() }

#[tauri::command]
fn inspect_image_preview(request: tools::ImagePreviewRequest) -> Result<tools::ImagePreview, String> { tools::inspect_preview(&request) }

#[tauri::command]
fn inspect_tiff_pages(request: tools::TiffPreviewRequest) -> Result<Vec<tools::ImagePreview>, String> { tools::inspect_tiff_pages(&request) }

#[tauri::command]
fn inspect_image_pages(request: tools::ImagePagesRequest) -> Vec<Option<usize>> { tools::inspect_image_pages(&request) }

#[tauri::command]
fn inspect_image_edit_preview(request: tools::ImageEditPreviewRequest) -> Result<tools::ImagePreview, String> { tools::inspect_edit_preview(&request) }

#[tauri::command]
async fn export_image_edit_plan(events: RunEvents, request: tools::ImageEditExportRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "export_image_edit_plan", request.paths.clone(), &request.plan.output_location, &request, |request, path| tools::export_edit_plan(&request.plan, path))
}

#[tauri::command]
async fn export_image_edit_stack(events: RunEvents, request: tools::ImageEditStackRequest) -> Vec<JobOutcome> {
    let request = Arc::new(request);
    BatchRunner::run(&events, "export_image_edit_stack", request.paths.clone(), &request.output_location, &request, tools::export_edit_stack)
}

fn aggregate_outcomes<F>(command: &str, paths: &[std::path::PathBuf], job: F) -> Vec<JobOutcome>
where
    F: FnOnce() -> JobOutcome + Send + 'static,
{
    combine_aggregate(paths, run_aggregate(command, paths, job))
}

fn run_aggregate<F>(command: &str, paths: &[std::path::PathBuf], job: F) -> JobOutcome
where
    F: FnOnce() -> JobOutcome + Send + 'static,
{
    match crate::kit::common::limits::recorded(command) {
        Some(limits) => limits.run_all(paths, job),
        None => JobOutcome::failure(paths.first().cloned().unwrap_or_default(), ToolError::processing(format!("No processing limits are recorded for {command}."))),
    }
}

/// One output from many inputs: success is one outcome, failure is one outcome per entry so every row explains itself.
/// Inputs are checked in list order, so the first entry with the failing path is the one that stopped the run.
fn combine_aggregate(paths: &[std::path::PathBuf], aggregate: JobOutcome) -> Vec<JobOutcome> {
    let (output_paths, unavailable) = match &aggregate.state {
        OutcomeState::Succeeded { .. } => return vec![aggregate],
        OutcomeState::Failed { output_paths, error } => (output_paths.clone(), error.kind == crate::kit::contracts::ErrorKind::Unavailable),
        OutcomeState::Skipped { .. } => return paths.iter().cloned().map(|input_path| JobOutcome { input_path, ..aggregate.clone() }).collect(),
    };
    let failed_index = paths.iter().position(|path| *path == aggregate.input_path).unwrap_or(0);
    let failed_name = aggregate.input_path.file_name().map_or_else(|| aggregate.input_path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let repeated = paths.iter().filter(|path| **path == aggregate.input_path).count() > 1;
    let cause = if repeated { format!("{failed_name} (entry {})", failed_index + 1) } else { failed_name };
    paths.iter().cloned().enumerate().map(|(index, input_path)| {
        let state = if index == failed_index { aggregate.state.clone() } else {
            OutcomeState::Failed {
                output_paths: output_paths.clone(),
                error: {
                    let message = format!("Stopped because {cause} failed. Nothing was saved.");
                    if unavailable { ToolError::unavailable(message) } else { ToolError::processing(message) }
                },
            }
        };
        JobOutcome { input_path, state, ..aggregate.clone() }
    }).collect()
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct QuickActionSetting { id: &'static str, title: &'static str, enabled: bool }

fn quick_action_settings_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    app.path().app_config_dir().map(|dir| dir.join("quick-actions.json")).map_err(|e| e.to_string())
}

/// Debug builds skip registration so the menus never point at a throwaway dev binary.
fn register_quick_actions(enabled: &[quick_action::QuickAction]) -> Result<(), String> {
    if cfg!(debug_assertions) { return Ok(()); }
    quick_action::register(&std::env::current_exe().map_err(|e| e.to_string())?, enabled)
}

#[tauri::command]
fn get_quick_actions(app: tauri::AppHandle) -> Result<Vec<QuickActionSetting>, String> {
    let enabled = quick_action::load_enabled(&quick_action_settings_path(&app)?);
    Ok(quick_action::QuickAction::ALL.into_iter()
        .map(|action| QuickActionSetting { id: action.id(), title: action.title(), enabled: enabled.contains(&action) })
        .collect())
}

#[tauri::command]
async fn set_quick_actions(app: tauri::AppHandle, ids: Vec<String>) -> Result<(), String> {
    let enabled: Vec<_> = quick_action::QuickAction::ALL.into_iter().filter(|action| ids.iter().any(|id| id == action.id())).collect();
    quick_action::save_enabled(&quick_action_settings_path(&app)?, &enabled)?;
    register_quick_actions(&enabled)
}

fn run_quick_action(invocation: Result<quick_action::Invocation, String>) -> bool {
    match invocation {
        Ok(quick_action::Invocation { action, paths }) => {
            let outcomes = action.run(paths);
            quick_action::notify("Toolbox", &quick_action::summary(action, &outcomes));
            outcomes.iter().all(|outcome| outcome.error().is_none())
        }
        Err(error) => {
            quick_action::notify("Toolbox", &error);
            false
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(invocation) = quick_action::parse_args(&args) {
        std::process::exit(if run_quick_action(invocation) { 0 } else { 1 });
    }

    let builder = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            shell::shell_ready,
            shell::acknowledge_activation,
            shell::open_paths,
            shell::set_document_title,
            open_output_path,
            reveal_output_path,
            reveal_output_paths,
            open_third_party_notices,
            open_sponsor_page,
            intake::inspect_intake_paths,
            intake::describe_intake_files,
            settings::get_output_settings,
            settings::set_output_settings,
            settings::get_last_save_folder,
            check_output_folder,
            cancel_run,
            remove_password,
            protect_files,
            convert_images,
            inspect_pdf,
            inspect_pdf_scene,
            inspect_pdf_scene_page,
            find_pdf_scene_text,
            inspect_pdf_watermark_image,
            inspect_pdf_form,
            inspect_signature_image,
            preview_pdf_scene,
            preview_pdf_scene_pages,
            render_pdf_source_thumbnails,
            classify_pdf_blank_pages,
            export_pdf_scene,
            crop_pdf,
            resize_pdf,
            bates_number_pdfs,
            compress_files,
            kit::compress_estimate::estimate_compressed_size,
            rotate_pdf,
            repair_pdf,
            inspect_pdf_privacy,
            read_pdf_properties,
            edit_pdf_properties,
            save_privacy_reports,
            redact_pdf,
            compare_pdfs,
            extract_pdf_pages
            ,merge_pdfs,
            split_pdf,
            pdf_to_images,
            extract_from_pdf,
            pdf_to_epub,
            convert_to_pdf,
            convert_pasted_html,
            create_formatted_pdf,
            preview_formatted_pdf,
            list_formatted_pdf_fonts,
            load_formatted_draft,
            save_formatted_draft,
            clear_formatted_draft,
            images_to_pdf,
            ocr_pdf,
            blur_faces,
            remove_image_background,
            generate_icon_set,
            create_gif,
            extract_gif_frames,
            process_tiff_pages,
            inspect_image_metadata,
            inspect_image_preview,
            inspect_tiff_pages,
            inspect_image_pages,
            inspect_image_edit_preview,
            export_image_edit_plan,
            export_image_edit_stack,
            get_quick_actions,
            set_quick_actions,
            packs::list_packs,
            packs::ocr_languages,
            packs::script_packs,
            packs::install::inspect_pack_file,
            packs::install::install_pack_file,
            packs::download::install_pack,
            packs::uninstall::uninstall_pack
        ])
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            shell::focus(app);
            let paths = argv.into_iter().skip(1).collect::<Vec<_>>();
            if !paths.is_empty() {
                shell::dispatch(app, shell::parse_paths(paths));
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init());
    #[cfg(feature = "updater")]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    builder
        .setup(|app| {
            app.manage(shell::ShellState::default());
            shell::install_geometry(app)?;
            shell::menu(app)?;
            let quick_action_settings = quick_action_settings_path(app.handle())?;
            std::thread::spawn(move || {
                if let Err(error) = register_quick_actions(&quick_action::load_enabled(&quick_action_settings)) {
                    eprintln!("Quick actions could not be registered: {error}");
                }
            });
            let startup_paths = std::env::args().skip(1).collect::<Vec<_>>();
            if !startup_paths.is_empty() {
                shell::dispatch(app.handle(), shell::parse_paths(startup_paths));
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            shell::handle_window_event(window, event);
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position }) = event {
                let point = position.to_logical::<f64>(window.scale_factor().unwrap_or(1.));
                shell::handle_drop(window.app_handle(), paths.clone(), shell::DropPoint { x: point.x, y: point.y });
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| shell::handle_run_event(app, &event));
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use crate::kit::common::OutputLocation;
    use crate::kit::common::watermark::{WatermarkOptions, WatermarkPosition};
    use crate::kit::contracts::{ErrorKind, LimitKind, OutcomePointer, WarningKind};
    use crate::kit::images::tools::{CropStep, ImageEditStackRequest, ImageEditSteps, GifCreateRequest, GifExtractRequest, ImageEdit, ImageEditExportRequest, ImageEditPlan, ImageEditPreviewRequest, IconPlatform, IconSetRequest, MetadataRequest, SquareRule, RemoveMetadataStep, ResizeStep, RotateStep, TiffMode, TiffRequest, ToneStep};
    use crate::kit::office::{test_minimal_ooxml_package, OfficeProcessor};
    use crate::kit::pdf::editor::{CropPdfRequest, CropSpec, PageScope, PdfRect, RangedPageScope, RedactPdfRequest, ResizeOrientation, ResizePdfRequest, ResizePlacement, TargetSize};
    use crate::kit::compress::CompressLevel;
    use crate::kit::pdf::remaining::{ImagesToPdfRequest, MergePdfRequest, PageSelectionRequest, PdfToImagesRequest, RepairPdfRequest, RotatePdfRequest, ComparePdfsRequest, ExtractFromPdfRequest, ExtractMode, SplitMode, SplitPdfRequest};
    use crate::kit::vision::{OcrRequest, VisionRequest};
    use crate::kit::EnvOverride;

    fn no_packs() -> RunPacks { RunPacks::new(Err("No packs in this test.".into()), "0.0.0", Err("No catalog in this test.".into())) }

    /// Convert to PDF as a fresh install runs it, with no script pack or catalog to find.
    async fn convert_to_pdf(events: RunEvents, request: serde_json::Value) -> Vec<JobOutcome> {
        run_convert_to_pdf(events, request, no_packs()).await
    }
    use base64::{engine::general_purpose::STANDARD, Engine};
    use image::Rgba;
    use std::path::{Path, PathBuf};
    use std::future::Future;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("toolbox_cmd_{}_{}", std::process::id(), name))
    }

    fn cleanup(paths: &[PathBuf]) {
        for p in paths {
            let _ = std::fs::remove_file(p);
        }
    }

    fn write_png(path: &PathBuf, size: u32, byte: u8) {
        image::RgbaImage::from_fn(size, size, |x, y| Rgba([byte, x as u8, y as u8, 255]))
            .save(path)
            .unwrap();
    }

    fn sandbox(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("toolbox_native_e2e_{}_{}", std::process::id(), name));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn location(root: &PathBuf, name: &str) -> OutputLocation {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        OutputLocation::CustomFolder(folder)
    }

    fn make_pdf(path: &PathBuf, page_count: usize) {
        let pages = (1..=page_count).map(|number| format!("BT /F1 24 Tf 72 720 Td (Toolbox page {number}) Tj ET")).collect::<Vec<_>>();
        pdf_of_pages(path, &pages);
    }

    /// Writes a PDF with one page per content stream. Every page can use Helvetica as /F1.
    fn pdf_of_pages(path: &PathBuf, pages: &[String]) {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let font_id = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let mut kids = Vec::new();
        for content in pages {
            let content_id = document.add_object(Stream::new(dictionary! {}, content.clone().into_bytes()));
            let page_id = document.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![Object::Real(0.5), Object::Real(0.5), Object::Real(612.5), Object::Real(792.5)],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } }, "Contents" => content_id,
            });
            kids.push(Object::Reference(page_id));
        }
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages.len() as i64 }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
    }

    /// A page with a drawing and no text at all, the way a scan looks before OCR.
    fn drawn_page(number: usize) -> String { format!("q 0 0 0 rg 72 720 {} 10 re f Q", 40 * number) }

    /// Writes a PDF whose pages have no text, so OCR recognises every one of them.
    fn drawn_pdf(path: &PathBuf, page_count: usize) {
        pdf_of_pages(path, &(1..=page_count).map(drawn_page).collect::<Vec<_>>());
    }

    fn assert_success<F>(name: &str, future: F) -> Vec<PathBuf>
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.len(), 1, "{name} should return one input outcome");
        let outcome = &outcomes[0];
        assert!(outcome.error().is_none(), "{name} failed: {}", outcome.error().cloned().unwrap_or_default());
        assert!(!outcome.output_paths().is_empty(), "{name} must report an output");
        for output in outcome.output_paths() { assert!(output.is_file() || output.is_dir(), "{name} reported missing output {}", output.display()); }
        outcome.output_paths().to_vec()
    }

    fn assert_aggregate_success<F>(name: &str, paths: &[PathBuf], future: F) -> Vec<PathBuf>
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.len(), 1, "{name} makes one file, so it reports one outcome");
        let outcome = &outcomes[0];
        assert_eq!(outcome.input_path, paths[0], "{name} reports the combined file against the first input");
        assert!(outcome.error().is_none(), "{name} failed: {}", outcome.error().cloned().unwrap_or_default());
        assert!(!outcome.output_paths().is_empty(), "{name} must report an aggregate output");
        for output in outcome.output_paths() { assert!(output.is_file(), "{name} reported missing output {}", output.display()); }
        outcome.output_paths().to_vec()
    }

    /// Merge makes one file but reports it once per entry, in list order, so each entry's row can carry its own notes.
    fn assert_merge_success<F>(name: &str, paths: &[PathBuf], future: F) -> Vec<PathBuf>
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths, "{name} reports one outcome per entry in list order");
        assert!(outcomes.iter().all(|outcome| outcome.error().is_none()), "{name} failed: {:?}", outcomes.iter().find_map(JobOutcome::error));
        let output = outcomes[0].output_paths().to_vec();
        assert_eq!(output.len(), 1, "{name} makes one file");
        assert!(output[0].is_file(), "{name} reported missing output {}", output[0].display());
        assert!(outcomes.iter().all(|outcome| outcome.output_paths() == output), "{name} reports the same merged file on every entry");
        output
    }

    fn assert_aggregate_failure<F>(name: &str, paths: &[PathBuf], failed_path: &PathBuf, future: F)
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.len(), paths.len(), "{name} should return one outcome per input");
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths, "{name} must preserve input order");
        assert!(outcomes.iter().all(|outcome| outcome.output_paths().is_empty() && outcome.error().is_some()), "{name} must fail every input when the aggregate cannot run");
        let failed = outcomes.iter().find(|outcome| outcome.input_path == *failed_path).expect("missing input must have an outcome");
        assert!(failed.error().is_some_and(|error| error.message.contains(&failed_path.display().to_string())), "{name} must identify the failed input");
    }

    #[test]
    fn many_to_one_commands_never_replace_an_explicitly_chosen_existing_path() {
        use crate::kit::contracts::WarningKind;
        let root = sandbox("chosen-path");
        let image = root.join("first.png"); write_png(&image, 32, 44);
        let image_two = root.join("second.png"); write_png(&image_two, 32, 88);
        let pdf = root.join("first.pdf"); make_pdf(&pdf, 1);
        let pdf_two = root.join("second.pdf"); make_pdf(&pdf_two, 2);
        let tiff = root.join("first.tiff"); image::open(&image).unwrap().save(&tiff).unwrap();
        let tiff_two = root.join("second.tiff"); image::open(&image_two).unwrap().save(&tiff_two).unwrap();
        let chosen_folder = root.join("chosen");
        std::fs::create_dir_all(&chosen_folder).unwrap();
        let inputs = [&image, &image_two, &pdf, &pdf_two, &tiff, &tiff_two].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        let chosen = |name: &str| {
            let path = chosen_folder.join(name);
            std::fs::write(&path, format!("existing {name}")).unwrap();
            path
        };
        let merge = chosen("statement.pdf");
        let combined = chosen("scans.pdf");
        let gif = chosen("loop.gif");
        let tiff_out = chosen("pages.tiff");
        let pasted = chosen("receipt.pdf");
        let checklist = chosen("checklist.pdf");
        let runs = [
            (checklist.clone(), "checklist-1.pdf", 1, tauri::async_runtime::block_on(run_create_formatted_pdf(formatted_request(&checklist), no_packs()))),
            (pasted.clone(), "receipt-1.pdf", 1, tauri::async_runtime::block_on(run_convert_pasted_html(convert::PastedHtmlRequest { markup: "<h1>Receipt</h1><p>Paid</p>".into(), output_path: pasted.clone(), page_defaults: Default::default(), web_pages: None }, no_packs()))),
            (merge.clone(), "statement-1.pdf", 2, tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: vec![pdf.clone(), pdf_two.clone()], output_location: OutputLocation::AlongsideInput, output_path: Some(merge.clone()) }))),
            (combined.clone(), "scans-1.pdf", 1, tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(), paths: vec![image.clone(), image_two.clone()], output_location: OutputLocation::AlongsideInput, output_path: Some(combined.clone()) }))),
            (gif.clone(), "loop-1.gif", 1, tauri::async_runtime::block_on(run_create_gif(&GifCreateRequest { paths: vec![image.clone(), image_two.clone()], frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: OutputLocation::AlongsideInput, output_path: Some(gif.clone()) }))),
            (tiff_out.clone(), "pages-1.tiff", 1, tauri::async_runtime::block_on(run_combine_tiff_pages(&TiffRequest { mode: TiffMode::Combine, paths: vec![tiff.clone(), tiff_two.clone()], pages: None, output_location: OutputLocation::AlongsideInput, output_path: Some(tiff_out.clone()), compression: Default::default() }))),
        ];
        for (existing, expected_name, entries, outcomes) in runs {
            let chosen_name = existing.file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(outcomes.len(), entries, "{chosen_name} makes one file; only merge reports it once per entry");
            assert!(outcomes[1..].iter().all(|entry| entry.warnings.is_empty() && entry.output_paths() == [chosen_folder.join(expected_name)]), "the rename is noted once, on the first entry");
            let outcome = &outcomes[0];
            assert!(outcome.error().is_none(), "{chosen_name} failed: {:?}", outcome.error());
            assert_eq!(outcome.output_paths(), [chosen_folder.join(expected_name)]);
            assert_eq!(outcome.warnings.iter().map(|warning| warning.kind.clone()).collect::<Vec<_>>(), [WarningKind::RenamedToAvoidReplacing { chosen_name: chosen_name.clone(), final_name: expected_name.into() }]);
            assert_eq!(std::fs::read(&existing).unwrap(), format!("existing {chosen_name}").into_bytes(), "{chosen_name} must stay byte-identical");
            assert!(chosen_folder.join(expected_name).metadata().unwrap().len() > 0);
        }
        for (path, bytes) in inputs { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must not change", path.display()); }

        let fresh = chosen_folder.join("fresh.pdf");
        let outcomes = tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: vec![pdf.clone(), pdf_two.clone()], output_location: OutputLocation::AlongsideInput, output_path: Some(fresh.clone()) }));
        assert_eq!(outcomes[0].output_paths(), [fresh]);
        assert!(outcomes[0].warnings.is_empty());

        let missing_folder = root.join("gone/out.pdf");
        let outcomes = tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: vec![pdf.clone(), pdf_two.clone()], output_location: OutputLocation::AlongsideInput, output_path: Some(missing_folder.clone()) }));
        assert!(outcomes.iter().all(|outcome| outcome.error().is_some() && outcome.output_paths().is_empty()));
        assert!(!missing_folder.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_writes_the_chosen_path_in_the_requested_order_and_numbers_around_existing_files() {
        use crate::kit::contracts::WarningKind;
        let root = sandbox("images-to-pdf-chosen-path");
        let narrow = root.join("a-narrow.png"); write_png(&narrow, 16, 10);
        let wide = root.join("b-wide.png"); write_png(&wide, 48, 20);
        let middle = root.join("c-middle.png"); write_png(&middle, 32, 30);
        let paths = vec![wide.clone(), narrow.clone(), middle.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let chosen_folder = root.join("elsewhere");
        std::fs::create_dir_all(&chosen_folder).unwrap();
        let run = |output_path: &PathBuf| tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest {
            layout: Default::default(), paths: paths.clone(), output_location: OutputLocation::AlongsideInput, output_path: Some(output_path.clone()),
        }));

        let fresh = chosen_folder.join("b-wide-combined.pdf");
        let outcomes = run(&fresh);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        assert_eq!(outcomes[0].output_paths(), [fresh.clone()]);
        assert!(outcomes[0].warnings.is_empty());
        let widths = pdf_images(&fresh).iter().map(|image| image.media_width).collect::<Vec<_>>();
        assert_eq!(widths.len(), 3);
        assert!(widths[0] > widths[2] && widths[2] > widths[1], "pages follow the request order: {widths:?}");
        assert!(std::fs::read_dir(&root).unwrap().all(|entry| entry.unwrap().path().extension().map_or(true, |extension| extension != "pdf")), "nothing is written next to the inputs");

        let taken = chosen_folder.join("scans.pdf");
        std::fs::write(&taken, b"existing scans.pdf").unwrap();
        let taken_once = chosen_folder.join("scans-1.pdf");
        std::fs::write(&taken_once, b"existing scans-1.pdf").unwrap();
        let first_bytes = std::fs::read(&fresh).unwrap();
        let outcomes = run(&taken);
        assert_eq!(outcomes[0].output_paths(), [chosen_folder.join("scans-2.pdf")]);
        assert_eq!(outcomes[0].warnings.iter().map(|warning| warning.kind.clone()).collect::<Vec<_>>(), [WarningKind::RenamedToAvoidReplacing { chosen_name: "scans.pdf".into(), final_name: "scans-2.pdf".into() }]);
        assert_eq!(pdf_images(&chosen_folder.join("scans-2.pdf")).len(), 3);
        assert_eq!(std::fs::read(&taken).unwrap(), b"existing scans.pdf");
        assert_eq!(std::fs::read(&taken_once).unwrap(), b"existing scans-1.pdf");
        assert_eq!(std::fs::read(&fresh).unwrap(), first_bytes);
        for (path, bytes) in paths.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), bytes, "{} must not change", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    // The bundled x265 only encodes 8-bit HEVC, so a 10-bit HEIC is made by
    // rewriting the encoded parameter sets: the hvcC record and the SPS both
    // declare 10-bit samples. The SPS keeps its length by also shortening the
    // picture-order-count field, which a single intra frame never reads.
    fn ten_bit_heic(image: &image::DynamicImage) -> Vec<u8> {
        struct Reader<'a> { data: &'a [u8], at: usize }
        impl Reader<'_> {
            fn bit(&mut self) -> u32 { let bit = (self.data[self.at / 8] >> (7 - self.at % 8)) & 1; self.at += 1; u32::from(bit) }
            fn bits(&mut self, count: usize) -> u32 { (0..count).fold(0, |value, _| (value << 1) | self.bit()) }
            fn ue(&mut self) -> u32 { let mut zeros = 0; while self.bit() == 0 { zeros += 1; } ((1 << zeros) - 1) + self.bits(zeros) }
        }
        #[derive(Default)]
        struct Writer { out: Vec<u8>, written: usize }
        impl Writer {
            fn bit(&mut self, bit: u32) {
                if self.written % 8 == 0 { self.out.push(0); }
                if bit & 1 == 1 { *self.out.last_mut().unwrap() |= 1 << (7 - self.written % 8); }
                self.written += 1;
            }
            fn bits(&mut self, value: u32, count: usize) { for shift in (0..count).rev() { self.bit(value >> shift); } }
            fn ue(&mut self, value: u32) { let coded = value + 1; let len = 32 - coded.leading_zeros() as usize; self.bits(0, len - 1); self.bits(coded, len); }
        }
        fn unescape(data: &[u8]) -> Vec<u8> {
            let (mut out, mut zeros) = (Vec::new(), 0);
            for &byte in data { if zeros >= 2 && byte == 3 { zeros = 0; continue; } zeros = if byte == 0 { zeros + 1 } else { 0 }; out.push(byte); }
            out
        }
        fn escape(data: &[u8]) -> Vec<u8> {
            let (mut out, mut zeros) = (Vec::new(), 0);
            for &byte in data { if zeros >= 2 && byte <= 3 { out.push(3); zeros = 0; } zeros = if byte == 0 { zeros + 1 } else { 0 }; out.push(byte); }
            out
        }
        fn ten_bit_sps(nal: &[u8]) -> Vec<u8> {
            let rbsp = unescape(&nal[2..]);
            let last = rbsp.iter().rposition(|&byte| byte != 0).unwrap();
            let stop_bit = last * 8 + 7 - rbsp[last].trailing_zeros() as usize;
            let (mut reader, mut writer) = (Reader { data: &rbsp, at: 0 }, Writer::default());
            let head = reader.bits(8);
            assert_eq!((head >> 1) & 7, 0, "fixture expects a single temporal layer");
            writer.bits(head, 8);
            for _ in 0..96 { let bit = reader.bit(); writer.bit(bit); }
            let id = reader.ue(); writer.ue(id);
            let chroma = reader.ue(); writer.ue(chroma);
            if chroma == 3 { let bit = reader.bit(); writer.bit(bit); }
            for _ in 0..2 { let size = reader.ue(); writer.ue(size); }
            let window = reader.bit(); writer.bit(window);
            if window == 1 { for _ in 0..4 { let offset = reader.ue(); writer.ue(offset); } }
            let (luma, chroma_depth, poc) = (reader.ue(), reader.ue(), reader.ue());
            assert_eq!((luma, chroma_depth, poc), (0, 0, 4), "fixture expects 8-bit x265 parameters");
            writer.ue(2); writer.ue(2); writer.ue(0);
            while reader.at < stop_bit { let bit = reader.bit(); writer.bit(bit); }
            writer.bit(1);
            while writer.written % 8 != 0 { writer.bit(0); }
            [&nal[..2], escape(&writer.out).as_slice()].concat()
        }
        let mut bytes = heif::encode(image).unwrap();
        let name = bytes.windows(4).position(|window| window == b"hvcC").unwrap();
        let size = u32::from_be_bytes(bytes[name - 4..name].try_into().unwrap()) as usize;
        let body = bytes[name + 4..name - 4 + size].to_vec();
        let mut patched = body[..23].to_vec();
        patched[17] = (patched[17] & 0xF8) | 2;
        patched[18] = (patched[18] & 0xF8) | 2;
        let mut at = 23;
        for _ in 0..body[22] {
            let kind = body[at] & 0x3F;
            let count = u16::from_be_bytes([body[at + 1], body[at + 2]]);
            patched.extend_from_slice(&body[at..at + 3]);
            at += 3;
            for _ in 0..count {
                let len = usize::from(u16::from_be_bytes([body[at], body[at + 1]]));
                let nal = &body[at + 2..at + 2 + len];
                at += 2 + len;
                let nal = if kind == 33 { ten_bit_sps(nal) } else { nal.to_vec() };
                patched.extend_from_slice(&(nal.len() as u16).to_be_bytes());
                patched.extend_from_slice(&nal);
            }
        }
        assert_eq!(patched.len(), body.len(), "the patched hvcC record must keep its size");
        bytes[name + 4..name - 4 + size].copy_from_slice(&patched);
        assert_eq!(heif::probe(&bytes).unwrap().bit_depth, heif::BitDepth::Ten);
        bytes
    }

    struct PdfImage { dict: lopdf::Dictionary, content: Vec<u8>, mask: Option<Vec<u8>>, media_width: f32 }

    fn pdf_images(path: &PathBuf) -> Vec<PdfImage> {
        let document = lopdf::Document::load(path).unwrap();
        let inflate = |stream: &lopdf::Stream| {
            assert_eq!(stream.dict.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode");
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(stream.content.as_slice()), &mut out).unwrap();
            out
        };
        document.get_pages().values().map(|page_id| {
            let page = document.get_dictionary(*page_id).unwrap();
            let media_width = page.get(b"MediaBox").unwrap().as_array().unwrap()[2].as_float().unwrap();
            let resources = page.get(b"Resources").unwrap().as_dict().unwrap();
            let image_id = resources.get(b"XObject").unwrap().as_dict().unwrap().get(b"Im0").unwrap().as_reference().unwrap();
            let stream = document.get_object(image_id).unwrap().as_stream().unwrap();
            let content = if stream.dict.get(b"Filter").unwrap().as_name().unwrap() == b"DCTDecode" { stream.content.clone() } else { inflate(stream) };
            let mask = stream.dict.get(b"SMask").ok().map(|mask| inflate(document.get_object(mask.as_reference().unwrap()).unwrap().as_stream().unwrap()));
            PdfImage { dict: stream.dict.clone(), content, mask, media_width }
        }).collect()
    }

    fn filter_of(image: &PdfImage) -> &[u8] { image.dict.get(b"Filter").unwrap().as_name().unwrap() }

    #[test]
    fn images_to_pdf_embeds_jpeg_as_is_and_stores_every_other_image_without_loss() {
        use image::{DynamicImage, Rgb, RgbImage, RgbaImage};
        let root = sandbox("images-to-pdf-embed");
        let rgb = |width: u32, seed: u8| RgbImage::from_fn(width, 12, |x, y| Rgb([seed, (x * 9) as u8, (y * 17) as u8]));
        let jpeg = root.join("photo.jpg");
        let mut jpeg_bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 80).encode_image(&rgb(20, 10)).unwrap();
        std::fs::write(&jpeg, &jpeg_bytes).unwrap();
        let png = root.join("chart.png"); rgb(21, 40).save(&png).unwrap();
        let clear = root.join("logo.png");
        let clear_pixels = RgbaImage::from_fn(22, 12, |x, y| Rgba([200, x as u8, y as u8, (x * 11) as u8]));
        clear_pixels.save(&clear).unwrap();
        let webp = root.join("still.webp"); rgb(23, 70).save(&webp).unwrap();
        let heic = root.join("camera.heic"); std::fs::write(&heic, heif::encode(&DynamicImage::ImageRgb8(rgb(24, 90))).unwrap()).unwrap();
        let heif_file = root.join("camera.heif"); std::fs::write(&heif_file, heif::encode(&DynamicImage::ImageRgb8(rgb(25, 120))).unwrap()).unwrap();
        let paths = vec![jpeg.clone(), png.clone(), clear.clone(), webp.clone(), heic.clone(), heif_file.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: location(&root, "out"), output_path: None,
        }));

        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        assert!(outcomes[0].warnings.is_empty(), "8-bit sources need no precision note: {:?}", outcomes[0].warnings);
        let images = pdf_images(&outcomes[0].output_paths()[0]);
        assert_eq!(images.iter().map(|image| image.media_width).collect::<Vec<_>>(), [20.0, 21.0, 22.0, 23.0, 24.0, 25.0], "one page per image, in the requested order");
        assert_eq!(filter_of(&images[0]), b"DCTDecode");
        assert_eq!(images[0].content, jpeg_bytes, "the JPEG is embedded byte for byte");
        assert_eq!(images[1].content, image::open(&png).unwrap().to_rgb8().into_raw(), "the PNG decodes back to the same pixels");
        assert!(images[1].mask.is_none(), "an opaque PNG needs no soft mask");
        assert_eq!(images[2].content, image::open(&clear).unwrap().to_rgb8().into_raw());
        assert_eq!(images[2].mask.as_deref(), Some(clear_pixels.pixels().map(|pixel| pixel[3]).collect::<Vec<_>>().as_slice()), "a transparent PNG keeps its alpha as a soft mask");
        assert_eq!(images[3].content, image::open(&webp).unwrap().to_rgb8().into_raw(), "the WebP is stored without loss");
        for (image, source) in images[4..].iter().zip([&heic, &heif_file]) {
            assert_eq!(image.content, heif::decode(&std::fs::read(source).unwrap()).unwrap().to_rgb8().into_raw(), "{} is decoded in-process and stored without loss", source.display());
        }
        for image in &images[1..] {
            assert_eq!(filter_of(image), b"FlateDecode");
            assert_eq!(image.dict.get(b"BitsPerComponent").unwrap().as_i64().unwrap(), 8);
        }
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original, "{} must stay unchanged", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_reduces_high_bit_depth_heic_to_eight_bit_with_a_note() {
        use crate::kit::contracts::{OutcomeWarning, WarningKind};
        use image::{DynamicImage, Rgb, RgbImage};
        let root = sandbox("images-to-pdf-ten-bit");
        let png = root.join("cover.png"); write_png(&png, 16, 30);
        let sample = DynamicImage::ImageRgb8(RgbImage::from_fn(32, 24, |x, y| Rgb([(x * 8) as u8, (y * 10) as u8, 128])));
        let deep = root.join("deep.heic"); std::fs::write(&deep, ten_bit_heic(&sample)).unwrap();
        let deeper = root.join("deep-two.heif"); std::fs::write(&deeper, ten_bit_heic(&sample)).unwrap();
        let paths = vec![png.clone(), deep.clone(), deeper.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: location(&root, "out"), output_path: None,
        }));

        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        assert_eq!(outcomes[0].warnings, [OutcomeWarning {
            kind: WarningKind::PrecisionReduced,
            message: "Reduced to 8-bit sRGB to fit in the PDF: page 2 (10-bit), page 3 (10-bit).".into(),
        }], "the combined row carries one note naming every reduced page");
        let images = pdf_images(&outcomes[0].output_paths()[0]);
        assert_eq!(images.len(), 3);
        for image in &images[1..] {
            assert_eq!(image.dict.get(b"BitsPerComponent").unwrap().as_i64().unwrap(), 8);
            assert_eq!(image.content.len(), 32 * 24 * 3, "the 10-bit page is stored as 8-bit RGB");
        }
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    const PLIST_HEIC: &[u8] = b"bplist00\xd4\x01\x02\x03X$versionY$archiverT$top";
    const NOT_A_HEIC: &str = "This file isn't a HEIC image. It looks like an Apple property list, not a photo. Export the original from Photos and try again.";

    #[test]
    fn images_to_pdf_leaves_out_an_unreadable_first_image_and_names_the_pdf_after_the_first_included_one() {
        use crate::kit::contracts::OutcomeWarning;
        let root = sandbox("images-to-pdf-unreadable");
        let broken = root.join("HEIF Image-44FF.heic"); std::fs::write(&broken, PLIST_HEIC).unwrap();
        let photo = root.join("photo.png"); write_png(&photo, 16, 30);
        let paths = vec![broken.clone(), photo.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let out = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: out, output_path: None,
        }));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths, "one row per input, in input order");
        let combined = folder.join("photo-combined.pdf");
        assert_eq!(outcomes[0].output_paths(), Vec::<PathBuf>::new());
        assert_eq!(outcomes[0].error().map(|error| error.message.clone()), Some(format!("Left out of photo-combined.pdf. {NOT_A_HEIC}")));
        assert!(outcomes[1].error().is_none(), "{:?}", outcomes[1].error());
        assert_eq!(outcomes[1].output_paths(), [combined.clone()]);
        assert_eq!(outcomes[1].detail, "Page 1 of photo-combined.pdf.");
        assert_eq!(outcomes[1].warnings, [OutcomeWarning {
            kind: WarningKind::OmittedContent,
            message: "1 image left out because it couldn't be read: HEIF Image-44FF.heic.".into(),
        }]);
        assert_eq!(pdf_images(&combined).len(), 1, "the PDF has the one readable image");
        assert_eq!(lopdf::Document::load(&combined).unwrap().get_pages().len(), 1);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "only the combined PDF is written");
        let again = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: location(&root, "out"), output_path: None,
        }));
        assert_eq!(again[1].output_paths(), [folder.join("photo-combined-1.pdf")], "a second run never replaces the first PDF");
        let chosen = root.join("scans.pdf");
        let picked = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: location(&root, "out"), output_path: Some(chosen.clone()),
        }));
        assert_eq!(picked[1].output_paths(), [chosen.clone()], "a chosen path is used as given");
        assert_eq!(picked[0].error().map(|error| error.message.clone()), Some(format!("Left out of scans.pdf. {NOT_A_HEIC}")));
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_fails_with_each_reason_and_publishes_nothing_when_no_image_can_be_read() {
        let root = sandbox("images-to-pdf-none-readable");
        let plist = root.join("HEIF Image-1.heic"); std::fs::write(&plist, PLIST_HEIC).unwrap();
        let text = root.join("notes.heic"); std::fs::write(&text, b"not really a HEIC file").unwrap();
        let paths = vec![plist.clone(), text.clone()];
        let out = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: paths.clone(), output_location: out, output_path: None,
        }));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        assert!(outcomes.iter().all(|outcome| outcome.output_paths().is_empty()));
        assert_eq!(outcomes.iter().map(|outcome| outcome.error().unwrap().message.clone()).collect::<Vec<_>>(), [NOT_A_HEIC, "This file isn't a valid HEIC image."]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "no PDF and no partial file is left behind");
        let _ = std::fs::remove_dir_all(root);
    }

    type RawTiffPage = (u32, u32, Vec<(u16, Vec<u32>)>, Vec<u8>);

    /// A little-endian TIFF with one IFD per page. Each page's data is one strip, unless the page lists its own
    /// StripByteCounts (279) and RowsPerStrip (278), which split the data into consecutive strips.
    fn raw_tiff(pages: &[RawTiffPage]) -> Vec<u8> {
        const SHORT_TAGS: [u16; 7] = [258, 259, 262, 266, 277, 284, 530];
        // JPEGTables is an UNDEFINED byte string.
        const BYTE_TAGS: [u16; 1] = [347];
        let mut out = vec![b'I', b'I', 42, 0, 0, 0, 0, 0];
        let mut link = 4;
        for (width, height, tags, strip) in pages {
            let strip_offset = out.len() as u32;
            out.extend_from_slice(strip);
            if out.len() % 2 == 1 { out.push(0); }
            let mut entries = tags.clone();
            entries.extend([(256, vec![*width]), (257, vec![*height])]);
            match tags.iter().find(|(tag, _)| *tag == 279) {
                Some((_, counts)) => entries.push((273, counts.iter().scan(strip_offset, |at, count| { let offset = *at; *at += count; Some(offset) }).collect())),
                None => entries.extend([(273, vec![strip_offset]), (278, vec![*height]), (279, vec![strip.len() as u32])]),
            }
            entries.sort_by_key(|(tag, _)| *tag);
            let ifd = out.len();
            out[link..link + 4].copy_from_slice(&(ifd as u32).to_le_bytes());
            let tail_start = ifd + 2 + entries.len() * 12 + 4;
            let mut tail = Vec::new();
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            for (tag, values) in &entries {
                let (short, byte) = (SHORT_TAGS.contains(tag), BYTE_TAGS.contains(tag));
                let mut bytes = values.iter().flat_map(|value| if byte { vec![*value as u8] } else if short { (*value as u16).to_le_bytes().to_vec() } else { value.to_le_bytes().to_vec() }).collect::<Vec<_>>();
                out.extend_from_slice(&tag.to_le_bytes());
                out.extend_from_slice(&(if byte { 7u16 } else if short { 3 } else { 4 }).to_le_bytes());
                out.extend_from_slice(&(values.len() as u32).to_le_bytes());
                if bytes.len() <= 4 {
                    bytes.resize(4, 0);
                    out.extend_from_slice(&bytes);
                } else {
                    out.extend_from_slice(&((tail_start + tail.len()) as u32).to_le_bytes());
                    tail.extend_from_slice(&bytes);
                }
            }
            link = out.len();
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&tail);
        }
        out
    }

    fn gray_tiff_page(width: u32, height: u32, compression: u32, pixels: Vec<u8>) -> RawTiffPage {
        (width, height, vec![(258, vec![8]), (259, vec![compression]), (262, vec![1]), (277, vec![1])], pixels)
    }

    #[test]
    fn images_to_pdf_adds_every_tiff_page_in_order_at_the_tiff_position() {
        use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage, RgbaImage};
        let root = sandbox("images-to-pdf-tiff-pages");
        let first = root.join("first.png"); write_png(&first, 16, 30);
        let gray = GrayImage::from_fn(5, 2, |x, y| Luma([(x * 40 + y * 7) as u8]));
        let rgb = RgbImage::from_fn(4, 3, |x, y| Rgb([(x * 50) as u8, (y * 60) as u8, 77]));
        let rgba = RgbaImage::from_fn(3, 2, |x, y| Rgba([10, (x * 70) as u8, (y * 90) as u8, (x * 80 + 20) as u8]));
        let scan = root.join("scan.tiff");
        write_tiff(&scan, &[DynamicImage::ImageLuma8(gray.clone()), DynamicImage::ImageRgb8(rgb.clone()), DynamicImage::ImageRgba8(rgba.clone())]);
        let last = root.join("last.png"); write_png(&last, 18, 90);
        let paths = vec![first.clone(), scan.clone(), last.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let output = assert_aggregate_success("images to pdf tiff pages", &paths, run_images_to_pdf(&ImagesToPdfRequest {
            paths: paths.clone(), output_location: location(&root, "out"), output_path: None, layout: Default::default(),
        }));

        let images = pdf_images(&output[0]);
        assert_eq!(images.iter().map(|image| image.media_width).collect::<Vec<_>>(), [16.0, 5.0, 4.0, 3.0, 18.0], "each TIFF page becomes one PDF page at the TIFF's place in the list");
        assert_eq!(images[1].content, gray.into_raw());
        assert_eq!(images[1].dict.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceGray");
        assert_eq!(images[2].content, rgb.into_raw());
        assert!(images[2].mask.is_none());
        assert_eq!(images[3].content, DynamicImage::ImageRgba8(rgba.clone()).to_rgb8().into_raw());
        assert_eq!(images[3].mask.as_deref(), Some(rgba.pixels().map(|pixel| pixel[3]).collect::<Vec<_>>().as_slice()), "an alpha TIFF page keeps its soft mask");
        for image in &images[1..4] { assert_eq!(filter_of(image), b"FlateDecode"); }
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_decodes_group_four_fax_tiff_pixel_for_pixel() {
        use fax::{encoder::Encoder, Color, VecWriter};
        let root = sandbox("images-to-pdf-g4");
        let (width, height) = (37u32, 9u32);
        let ink = |x: u32, y: u32| (x * 3 + y * 5) % 7 < 3 || x == y;
        let mut encoder = Encoder::new(VecWriter::new());
        for y in 0..height {
            encoder.encode_line((0..width).map(|x| if ink(x, y) { Color::Black } else { Color::White }), width as u16).unwrap();
        }
        let fax = root.join("fax.tif");
        std::fs::write(&fax, fax::tiff::wrap(&encoder.finish().unwrap().finish(), width, height)).unwrap();

        let output = assert_aggregate_success("images to pdf g4", &[fax.clone()], run_images_to_pdf(&ImagesToPdfRequest {
            paths: vec![fax.clone()], output_location: location(&root, "out"), output_path: None, layout: Default::default(),
        }));

        let images = pdf_images(&output[0]);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].dict.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceGray");
        let expected = (0..height).flat_map(|y| (0..width).map(move |x| if ink(x, y) { 0 } else { 255 })).collect::<Vec<u8>>();
        assert_eq!(images[0].content, expected, "black fax pixels stay black and white stay white");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_decodes_one_dimensional_group_three_fax_tiff_pixel_for_pixel() {
        const WHITE: [&str; 9] = ["00110101", "000111", "0111", "1000", "1011", "1100", "1110", "1111", "10011"];
        const BLACK: [&str; 9] = ["0000110111", "010", "11", "10", "011", "0011", "0010", "00011", "000101"];
        let root = sandbox("images-to-pdf-g3");
        let rows: [&[usize]; 5] = [&[8], &[2, 3, 3], &[0, 8], &[1, 1, 1, 1, 1, 1, 1, 1], &[5, 2, 1]];
        let mut bits = String::new();
        let mut white_is_one = Vec::new();
        for runs in rows {
            bits.push_str("000000000001");
            for (index, run) in runs.iter().enumerate() {
                bits.push_str(if index % 2 == 0 { WHITE[*run] } else { BLACK[*run] });
                white_is_one.extend(std::iter::repeat_n(index % 2 == 0, *run));
            }
        }
        while bits.len() % 8 != 0 { bits.push('0'); }
        let data = bits.as_bytes().chunks(8).map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 2).unwrap()).collect::<Vec<_>>();
        let page = |photometric: u32, fill_order: u32, strip: Vec<u8>| -> RawTiffPage {
            (8, rows.len() as u32, vec![(258, vec![1]), (259, vec![3]), (262, vec![photometric]), (266, vec![fill_order]), (277, vec![1]), (292, vec![0])], strip)
        };
        let fax = root.join("fax.tiff");
        std::fs::write(&fax, raw_tiff(&[page(0, 1, data.clone()), page(1, 2, data.iter().map(|byte| byte.reverse_bits()).collect())])).unwrap();

        let output = assert_aggregate_success("images to pdf g3", &[fax.clone()], run_images_to_pdf(&ImagesToPdfRequest {
            paths: vec![fax.clone()], output_location: location(&root, "out"), output_path: None, layout: Default::default(),
        }));

        let images = pdf_images(&output[0]);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].content, white_is_one.iter().map(|white| if *white { 255 } else { 0 }).collect::<Vec<u8>>(), "WhiteIsZero Group 3 runs decode to their pixels");
        assert_eq!(images[1].content, white_is_one.iter().map(|white| if *white { 0 } else { 255 }).collect::<Vec<u8>>(), "BlackIsZero and reversed bit order are honoured");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_decodes_jpeg_compressed_tiff() {
        use image::{Rgb, RgbImage};
        let root = sandbox("images-to-pdf-jpeg-tiff");
        let source = RgbImage::from_fn(16, 8, |x, y| Rgb([(x * 15) as u8, (y * 30) as u8, 160]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&source).unwrap();
        let expected = image::load_from_memory(&jpeg).unwrap().to_rgb8().into_raw();
        let tiff = root.join("photo.tif");
        std::fs::write(&tiff, raw_tiff(&[(16, 8, vec![(258, vec![8, 8, 8]), (259, vec![7]), (262, vec![6]), (277, vec![3]), (530, vec![1, 1])], jpeg)])).unwrap();

        let output = assert_aggregate_success("images to pdf jpeg tiff", &[tiff.clone()], run_images_to_pdf(&ImagesToPdfRequest {
            paths: vec![tiff.clone()], output_location: location(&root, "out"), output_path: None, layout: Default::default(),
        }));

        let images = pdf_images(&output[0]);
        assert_eq!(images.len(), 1);
        assert_eq!(filter_of(&images[0]), b"FlateDecode");
        assert_eq!(images[0].content.len(), expected.len());
        let worst = images[0].content.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 3, "the JPEG-in-TIFF page matches the decoded JPEG, worst channel difference {worst}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_leaves_out_a_tiff_with_an_unreadable_page_and_names_the_page() {
        let root = sandbox("images-to-pdf-tiff-bad-page");
        let first = root.join("first.png"); write_png(&first, 16, 30);
        let scan = root.join("scan.tiff");
        std::fs::write(&scan, raw_tiff(&[gray_tiff_page(2, 2, 1, vec![1, 2, 3, 4]), gray_tiff_page(2, 2, 32809, vec![5, 6, 7, 8]), gray_tiff_page(2, 2, 1, vec![9, 10, 11, 12])])).unwrap();
        let paths = vec![first.clone(), scan.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let out = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { paths: paths.clone(), output_location: out, output_path: None, layout: Default::default() }));

        assert_eq!(outcomes.len(), 2);
        let message = &outcomes[1].error().unwrap().message;
        assert!(message.starts_with("Left out of first-combined.pdf. TIFF page 2 of 3 can't be read"), "{message}");
        let combined = folder.join("first-combined.pdf");
        assert_eq!(outcomes[0].output_paths(), [combined.clone()]);
        assert_eq!(outcomes[0].warnings[0].message, "1 image left out because it couldn't be read: scan.tiff.");
        assert_eq!(pdf_images(&combined).len(), 1, "none of the TIFF's pages are in the PDF");
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn inspect_image_pages_counts_tiff_pages_and_one_page_for_other_images() {
        use crate::kit::images::tools::ImagePagesRequest;
        let root = sandbox("inspect-image-pages");
        let png = root.join("photo.png"); write_png(&png, 8, 30);
        let scan = root.join("scan.tiff");
        std::fs::write(&scan, raw_tiff(&[gray_tiff_page(1, 1, 1, vec![0]), gray_tiff_page(1, 1, 1, vec![1]), gray_tiff_page(1, 1, 1, vec![2])])).unwrap();
        let missing = root.join("missing.tif");

        assert_eq!(inspect_image_pages(ImagePagesRequest { paths: vec![png, scan, missing] }), [Some(1), Some(3), None]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_stops_at_the_recorded_tiff_page_limit() {
        use crate::kit::common::limits::MAX_IMAGE_PAGES;
        let root = sandbox("images-to-pdf-tiff-limit");
        let first = root.join("first.png"); write_png(&first, 16, 30);
        let long = root.join("long.tiff");
        std::fs::write(&long, raw_tiff(&(0..=MAX_IMAGE_PAGES).map(|page| gray_tiff_page(1, 1, 1, vec![page as u8])).collect::<Vec<_>>())).unwrap();
        let paths = vec![first.clone(), long.clone()];
        let out = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();

        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { paths: paths.clone(), output_location: out, output_path: None, layout: Default::default() }));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        let error = outcomes[1].error().expect("the TIFF over the page limit must fail");
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::PageCount }, "{}", error.message);
        assert!(error.message.contains("1,000"), "{}", error.message);
        assert!(outcomes[0].error().is_some_and(|error| error.message.contains("Stopped because long.tiff failed")), "the other image names the TIFF that stopped the combine");
        assert!(outcomes.iter().all(|outcome| outcome.output_paths().is_empty()));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[derive(Debug)]
    struct LaidOutPage { media: Vec<f32>, clip: Option<[f32; 4]>, matrix: [f32; 6], drawn: [f32; 4], image_dict: lopdf::Dictionary, image_bytes: Vec<u8> }

    fn laid_out_pages(path: &PathBuf) -> Vec<LaidOutPage> {
        use lopdf::content::Content;
        let document = lopdf::Document::load(path).unwrap();
        let number = |object: &lopdf::Object| object.as_float().or_else(|_| object.as_i64().map(|value| value as f32)).unwrap();
        document.get_pages().values().map(|page_id| {
            let page = document.get_dictionary(*page_id).unwrap();
            let media = page.get(b"MediaBox").unwrap().as_array().unwrap().iter().map(number).collect::<Vec<_>>();
            let operations = Content::decode(&document.get_page_content(*page_id)).unwrap().operations;
            let operands = |operator: &str| operations.iter().find(|operation| operation.operator == operator).map(|operation| operation.operands.iter().map(number).collect::<Vec<_>>());
            let clip = operands("re").map(|values| [values[0], values[1], values[2], values[3]]);
            if clip.is_some() { assert!(operations.iter().any(|operation| operation.operator == "W"), "a fill clips to its rectangle"); }
            let cm = operands("cm").expect("every page places its image with cm");
            let matrix = [cm[0], cm[1], cm[2], cm[3], cm[4], cm[5]];
            let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(u, v)| (cm[0] * u + cm[2] * v + cm[4], cm[1] * u + cm[3] * v + cm[5]));
            let (left, bottom) = corners.iter().fold((f32::MAX, f32::MAX), |(x, y), corner| (x.min(corner.0), y.min(corner.1)));
            let (right, top) = corners.iter().fold((f32::MIN, f32::MIN), |(x, y), corner| (x.max(corner.0), y.max(corner.1)));
            let resources = page.get(b"Resources").unwrap().as_dict().unwrap();
            let image_id = resources.get(b"XObject").unwrap().as_dict().unwrap().get(b"Im0").unwrap().as_reference().unwrap();
            let stream = document.get_object(image_id).unwrap().as_stream().unwrap();
            LaidOutPage { media, clip, matrix, drawn: [left, bottom, right - left, top - bottom], image_dict: stream.dict.clone(), image_bytes: stream.content.clone() }
        }).collect()
    }

    fn assert_close(actual: &[f32], expected: &[f32], context: &str) {
        assert_eq!(actual.len(), expected.len(), "{context}: {actual:?} vs {expected:?}");
        for (actual_value, expected_value) in actual.iter().zip(expected) {
            assert!((actual_value - expected_value).abs() < 0.01, "{context}: {actual:?} should be {expected:?}");
        }
    }

    fn layout_fixtures(root: &PathBuf) -> (Vec<PathBuf>, Vec<u8>) {
        use image::{Rgb, RgbImage};
        let wide = root.join("wide.jpg");
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&RgbImage::from_fn(40, 20, |x, y| Rgb([(x * 6) as u8, (y * 12) as u8, 90]))).unwrap();
        std::fs::write(&wide, &jpeg).unwrap();
        let tall = root.join("tall.png");
        RgbImage::from_fn(20, 30, |x, y| Rgb([30, (x * 12) as u8, (y * 8) as u8])).save(&tall).unwrap();
        let square = root.join("square.png"); write_png(&square, 24, 140);
        (vec![wide, tall, square], jpeg)
    }

    fn combine_with(root: &PathBuf, name: &str, paths: &[PathBuf], layout: serde_json::Value) -> Vec<LaidOutPage> {
        let mut request = serde_json::json!({ "paths": paths, "outputLocation": location(root, name) });
        request.as_object_mut().unwrap().extend(layout.as_object().unwrap().clone());
        let request = serde_json::from_value::<ImagesToPdfRequest>(request).expect("PDF Conversion view payload for images_to_pdf");
        let outcomes = tauri::async_runtime::block_on(run_images_to_pdf(&request));
        assert_eq!(outcomes.len(), 1, "{name}");
        assert!(outcomes[0].error().is_none(), "{name}: {:?}", outcomes[0].error());
        laid_out_pages(&outcomes[0].output_paths()[0])
    }

    #[test]
    fn images_to_pdf_match_image_makes_each_page_the_size_of_its_image() {
        let root = sandbox("images-to-pdf-layout-match");
        let (paths, _) = layout_fixtures(&root);
        for (name, layout) in [("default", serde_json::json!({})), ("explicit", serde_json::json!({ "pageSize": "matchImage" }))] {
            let pages = combine_with(&root, name, &paths, layout);
            for (page, (width, height)) in pages.iter().zip([(40.0, 20.0), (20.0, 30.0), (24.0, 24.0)]) {
                assert_close(&page.media, &[0.0, 0.0, width, height], name);
                assert_close(&page.drawn, &[0.0, 0.0, width, height], name);
                assert!(page.clip.is_none(), "{name}: a matched page draws the whole image with no clip");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_lays_out_a4_and_letter_for_every_margin_fit_and_orientation() {
        let root = sandbox("images-to-pdf-layout-paper");
        let (paths, jpeg) = layout_fixtures(&root);
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let matched = combine_with(&root, "matched", &paths, serde_json::json!({}));
        let sources = [(40.0_f32, 20.0_f32), (20.0, 30.0), (24.0, 24.0)];
        // Recorded paper sizes (portrait, points) and margins (points on every side).
        let sizes = [("a4", 595.2756_f32, 841.8898_f32), ("letter", 612.0, 792.0)];
        let margins = [("none", 0.0_f32), ("small", 36.0), ("large", 72.0)];
        let mut combinations = 0;
        for (size, short, long) in sizes {
            for (margin, inset) in margins {
                for fit in ["fit", "fill"] {
                    for orientation in ["automatic", "portrait", "landscape"] {
                        let name = format!("{size}-{margin}-{fit}-{orientation}");
                        let pages = combine_with(&root, &name, &paths, serde_json::json!({ "pageSize": size, "margin": margin, "fit": fit, "orientation": orientation }));
                        assert_eq!(pages.len(), 3, "{name}: one page per image");
                        for ((page, (width, height)), plain) in pages.iter().zip(sources).zip(&matched) {
                            let landscape = match orientation { "automatic" => width > height, "landscape" => true, _ => false };
                            let (page_width, page_height) = if landscape { (long, short) } else { (short, long) };
                            assert_close(&page.media, &[0.0, 0.0, page_width, page_height], &name);
                            let content = [inset, inset, page_width - 2.0 * inset, page_height - 2.0 * inset];
                            let [x, y, drawn_width, drawn_height] = page.drawn;
                            assert_eq!((page.matrix[1], page.matrix[2]), (0.0, 0.0), "{name}: untagged images are placed without rotation or skew");
                            assert!(((drawn_width / drawn_height) - (width / height)).abs() < 0.001, "{name}: the image keeps its aspect ratio");
                            assert_close(&[x + drawn_width / 2.0, y + drawn_height / 2.0], &[content[0] + content[2] / 2.0, content[1] + content[3] / 2.0], &format!("{name}: centred in the margin box"));
                            if fit == "fit" {
                                assert!(page.clip.is_none(), "{name}: fit needs no clip");
                                assert!(x >= inset - 0.01 && y >= inset - 0.01 && drawn_width <= content[2] + 0.01 && drawn_height <= content[3] + 0.01, "{name}: fit stays inside the margins");
                                assert!((drawn_width - content[2]).abs() < 0.01 || (drawn_height - content[3]).abs() < 0.01, "{name}: fit touches two sides of the margin box");
                            } else {
                                assert_close(&page.clip.expect("fill clips to the margin box"), &content, &name);
                                assert!(drawn_width >= content[2] - 0.01 && drawn_height >= content[3] - 0.01, "{name}: fill covers the margin box");
                                assert!((drawn_width - content[2]).abs() < 0.01 || (drawn_height - content[3]).abs() < 0.01, "{name}: fill trims only one direction");
                            }
                            assert_eq!(page.image_bytes, plain.image_bytes, "{name}: the embedded image data is unchanged by layout");
                            assert_eq!(page.image_dict, plain.image_dict, "{name}: the image keeps its own size and encoding");
                        }
                        assert_eq!(pages[0].image_bytes, jpeg, "{name}: the JPEG is still embedded byte for byte");
                        combinations += 1;
                    }
                }
            }
        }
        assert_eq!(combinations, 36);
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original, "{} must stay unchanged", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_records_the_exact_placement_for_paper_pages() {
        let root = sandbox("images-to-pdf-layout-recorded");
        let (paths, _) = layout_fixtures(&root);
        let pages = combine_with(&root, "a4-small-fill", &paths[..1], serde_json::json!({ "pageSize": "a4", "margin": "small", "fit": "fill", "orientation": "automatic" }));
        assert_close(&pages[0].media, &[0.0, 0.0, 841.8898, 595.2756], "A4 landscape for the wide image");
        assert_close(&pages[0].clip.unwrap(), &[36.0, 36.0, 769.8898, 523.2756], "a small margin is 36 pt");
        assert_close(&pages[0].drawn, &[-102.3306, 36.0, 1046.5512, 523.2756], "fill trims the left and right edges equally");
        let pages = combine_with(&root, "letter-large-fit", &paths[1..2], serde_json::json!({ "pageSize": "letter", "margin": "large", "fit": "fit", "orientation": "automatic" }));
        assert_close(&pages[0].media, &[0.0, 0.0, 612.0, 792.0], "Letter portrait for the tall image");
        assert!(pages[0].clip.is_none());
        assert_close(&pages[0].drawn, &[90.0, 72.0, 432.0, 648.0], "a large margin is 72 pt and fit letterboxes the sides");
        let pages = combine_with(&root, "letter-none-fit", &paths[..1], serde_json::json!({ "pageSize": "letter", "margin": "none", "fit": "fit", "orientation": "automatic" }));
        assert_close(&pages[0].media, &[0.0, 0.0, 792.0, 612.0], "Letter landscape");
        assert_close(&pages[0].drawn, &[0.0, 108.0, 792.0, 396.0], "no margin reaches the page edge");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_automatic_orientation_turns_wide_images_landscape_and_others_portrait() {
        let root = sandbox("images-to-pdf-layout-orientation");
        let (paths, _) = layout_fixtures(&root);
        for size in ["a4", "letter"] {
            let pages = combine_with(&root, size, &paths, serde_json::json!({ "pageSize": size, "margin": "small", "fit": "fit", "orientation": "automatic" }));
            let shapes = pages.iter().map(|page| if page.media[2] > page.media[3] { "landscape" } else { "portrait" }).collect::<Vec<_>>();
            assert_eq!(shapes, ["landscape", "portrait", "portrait"], "{size}: wide, tall and square images");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    // An upright 48 × 80 portrait with a different colour in each quadrant,
    // so every rotation or mirror of it is told apart.
    fn quadrant_portrait() -> image::RgbImage {
        let colours = [[220, 30, 30], [30, 200, 40], [30, 40, 220], [230, 220, 30]];
        image::RgbImage::from_fn(48, 80, |x, y| image::Rgb(colours[usize::from(x >= 24) + 2 * usize::from(y >= 40)]))
    }

    // The pixels a camera stores for an upright image under EXIF orientation
    // `tag`, written out per value from the EXIF definition.
    fn stored_for_tag(upright: &image::RgbImage, tag: u16) -> image::RgbImage {
        let (width, height) = upright.dimensions();
        let (stored_width, stored_height) = if tag >= 5 { (height, width) } else { (width, height) };
        image::RgbImage::from_fn(stored_width, stored_height, |x, y| *upright.get_pixel(match tag {
            1 => x, 2 => width - 1 - x, 3 => width - 1 - x, 4 => x, 5 => y, 6 => width - 1 - y, 7 => width - 1 - y, _ => y,
        }, match tag {
            1 | 2 => y, 3 | 4 => height - 1 - y, 5 | 6 => x, _ => height - 1 - x,
        }))
    }

    fn exif_orientation(tag: u16) -> Vec<u8> {
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        tiff.extend_from_slice(&tag.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        tiff
    }

    fn tagged_jpeg(image: &image::RgbImage, tag: u16) -> Vec<u8> {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(image).unwrap();
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend(exif_orientation(tag));
        let mut segment = vec![0xFF, 0xE1];
        segment.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        segment.extend(exif);
        jpeg.splice(2..2, segment);
        jpeg
    }

    fn tagged_png(image: &image::RgbImage, tag: u16) -> Vec<u8> {
        let mut png = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut body = b"eXIf".to_vec();
        body.extend(exif_orientation(tag));
        let mut crc = flate2::Crc::new();
        crc.update(&body);
        let mut chunk = ((body.len() - 4) as u32).to_be_bytes().to_vec();
        chunk.extend(body);
        chunk.extend_from_slice(&crc.sum().to_be_bytes());
        png.splice(33..33, chunk);
        png
    }

    // Samples the centre of each quadrant of the upright rectangle the page
    // draws into, follows the `cm` matrix back into the embedded pixels, and
    // checks each one shows that quadrant's colour.
    fn assert_upright_on_page(page: &LaidOutPage, stored: &image::RgbImage, upright: &image::RgbImage, context: &str) {
        let [a, b, c, d, e, f] = page.matrix;
        let [x, y, width, height] = page.drawn;
        let determinant = a * d - b * c;
        for (across, down) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let (page_x, page_y) = (x + width * across - e, y + height * (1.0 - down) - f);
            let (u, v) = ((d * page_x - c * page_y) / determinant, (a * page_y - b * page_x) / determinant);
            let actual = stored.get_pixel((u * stored.width() as f32) as u32, ((1.0 - v) * stored.height() as f32) as u32);
            let expected = upright.get_pixel((across * upright.width() as f32) as u32, (down * upright.height() as f32) as u32);
            assert!(actual.0.iter().zip(expected.0).all(|(actual, expected)| actual.abs_diff(expected) < 40), "{context}: quadrant ({across}, {down}) shows {actual:?}, expected {expected:?}");
        }
    }

    #[test]
    fn images_to_pdf_places_every_orientation_tag_upright_and_keeps_the_jpeg_byte_identical() {
        let root = sandbox("images-to-pdf-orientation-jpeg");
        let upright = quadrant_portrait();
        for tag in 1..=8 {
            let stored = stored_for_tag(&upright, tag);
            let path = root.join(format!("exif-{tag}.jpg"));
            let jpeg = tagged_jpeg(&stored, tag);
            std::fs::write(&path, &jpeg).unwrap();
            for (name, layout) in [("match", serde_json::json!({})), ("a4", serde_json::json!({ "pageSize": "a4", "margin": "small", "fit": "fit", "orientation": "automatic" }))] {
                let context = format!("tag {tag} on {name}");
                let pages = combine_with(&root, &format!("{tag}-{name}"), std::slice::from_ref(&path), layout);
                let page = &pages[0];
                assert_eq!(page.image_bytes, jpeg, "{context}: the JPEG is embedded byte for byte");
                assert_eq!(page.image_dict.get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode");
                assert_eq!((page.image_dict.get(b"Width").unwrap().as_i64().unwrap(), page.image_dict.get(b"Height").unwrap().as_i64().unwrap()), (i64::from(stored.width()), i64::from(stored.height())), "{context}: the embedded data keeps its stored size");
                if name == "match" {
                    assert_close(&page.media, &[0.0, 0.0, 48.0, 80.0], &format!("{context}: the page is the upright size"));
                    assert_close(&page.drawn, &[0.0, 0.0, 48.0, 80.0], &context);
                } else {
                    assert!(page.media[3] > page.media[2], "{context}: an upright portrait gets a portrait page");
                }
                assert_upright_on_page(page, &image::load_from_memory(&page.image_bytes).unwrap().to_rgb8(), &upright, &context);
            }
            assert_eq!(std::fs::read(&path).unwrap(), jpeg, "the source stays unchanged");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_orients_tagged_png_pixels_before_embedding_them() {
        use std::io::Read;
        let root = sandbox("images-to-pdf-orientation-png");
        let upright = quadrant_portrait();
        for tag in 1..=8 {
            let path = root.join(format!("exif-{tag}.png"));
            let png = tagged_png(&stored_for_tag(&upright, tag), tag);
            std::fs::write(&path, &png).unwrap();
            let pages = combine_with(&root, &format!("png-{tag}"), std::slice::from_ref(&path), serde_json::json!({}));
            let page = &pages[0];
            assert_close(&page.media, &[0.0, 0.0, 48.0, 80.0], &format!("tag {tag}: the page is the upright size"));
            assert_eq!((page.matrix[1], page.matrix[2]), (0.0, 0.0), "tag {tag}: oriented pixels need no turn on the page");
            assert_eq!(page.image_dict.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode");
            let mut samples = Vec::new();
            flate2::read::ZlibDecoder::new(page.image_bytes.as_slice()).read_to_end(&mut samples).unwrap();
            let decoded = image::RgbImage::from_raw(page.image_dict.get(b"Width").unwrap().as_i64().unwrap() as u32, page.image_dict.get(b"Height").unwrap().as_i64().unwrap() as u32, samples).unwrap();
            assert_eq!(decoded, upright, "tag {tag}: the PDF holds the upright pixels exactly");
            assert_eq!(std::fs::read(&path).unwrap(), png, "the source stays unchanged");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn images_to_pdf_gives_a_tagged_portrait_photo_a_portrait_a4_page() {
        let root = sandbox("images-to-pdf-orientation-a4");
        let upright = quadrant_portrait();
        let stored = stored_for_tag(&upright, 6);
        assert!(stored.width() > stored.height(), "the camera stored the portrait sideways");
        let path = root.join("portrait.jpg");
        std::fs::write(&path, tagged_jpeg(&stored, 6)).unwrap();
        let pages = combine_with(&root, "a4", std::slice::from_ref(&path), serde_json::json!({ "pageSize": "a4", "margin": "none", "fit": "fit", "orientation": "automatic" }));
        assert_close(&pages[0].media, &[0.0, 0.0, 595.2756, 841.8898], "portrait A4");
        assert_close(&pages[0].drawn, &[(595.2756 - 841.8898 * 48.0 / 80.0) / 2.0, 0.0, 841.8898 * 48.0 / 80.0, 841.8898], "the upright photo fits the page height");
        assert_upright_on_page(&pages[0], &image::load_from_memory(&pages[0].image_bytes).unwrap().to_rgb8(), &upright, "portrait A4");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A PDF whose pages each draw one text label, so a merged file's page order can be read back.
    fn make_labeled_pdf(path: &PathBuf, labels: &[&str]) {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let font_id = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let kids = labels.iter().map(|label| {
            let content_id = document.add_object(Stream::new(dictionary! {}, format!("BT /F1 24 Tf 72 720 Td (label:{label}) Tj ET").into_bytes()));
            Object::Reference(document.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } }, "Contents" => content_id,
            }))
        }).collect::<Vec<_>>();
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => labels.len() as i64 }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
    }

    fn page_labels(path: &PathBuf) -> Vec<String> {
        let document = lopdf::Document::load(path).unwrap();
        document.get_pages().values().map(|page_id| {
            let content = String::from_utf8_lossy(&document.get_page_content(*page_id)).into_owned();
            let start = content.find("(label:").expect("every merged page keeps its label") + "(label:".len();
            content[start..start + content[start..].find(')').unwrap()].to_string()
        }).collect()
    }

    fn merged(root: &PathBuf, folder: &str, paths: &[&PathBuf]) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest {
            paths: paths.iter().map(|path| (*path).clone()).collect(), output_location: location(root, folder), output_path: None,
        }))
    }

    fn folder_files(root: &PathBuf, folder: &str) -> Vec<PathBuf> {
        std::fs::read_dir(root.join(folder)).unwrap().map(|entry| entry.unwrap().path()).collect()
    }

    #[test]
    fn merge_joins_every_page_of_each_entry_in_list_order() {
        let root = sandbox("merge-order");
        let a = root.join("a.pdf"); make_labeled_pdf(&a, &["A1", "A2"]);
        let b = root.join("b.pdf"); make_labeled_pdf(&b, &["B1", "B2"]);
        let originals = [&a, &b].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        let forward = merged(&root, "forward", &[&a, &b]);
        assert_eq!(forward.len(), 2, "each entry gets its own row");
        assert!(forward.iter().all(|outcome| outcome.error().is_none()), "{:?}", forward[0].error());
        let name = forward[0].output_paths()[0].file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(forward.iter().map(|outcome| outcome.detail.clone()).collect::<Vec<_>>(), [format!("Pages 1–2 of {name}."), format!("Pages 3–4 of {name}.")]);
        assert_eq!(page_labels(&forward[0].output_paths()[0]), ["A1", "A2", "B1", "B2"]);

        let reversed = merged(&root, "reversed", &[&b, &a]);
        assert_eq!(page_labels(&reversed[0].output_paths()[0]), ["B1", "B2", "A1", "A2"]);
        assert_eq!(reversed.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), [b.clone(), a.clone()], "rows follow the list order");

        // The page-count check counts a repeated file once per entry, so a repeat passes it.
        let repeated = merged(&root, "repeated", &[&a, &b, &a]);
        assert!(repeated[0].error().is_none(), "{:?}", repeated[0].error());
        assert_eq!(page_labels(&repeated[0].output_paths()[0]), ["A1", "A2", "B1", "B2", "A1", "A2"]);

        for (path, bytes) in originals { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn merge_fails_every_entry_and_writes_nothing_when_one_input_is_missing_or_damaged() {
        let root = sandbox("merge-failure");
        let a = root.join("a.pdf"); make_labeled_pdf(&a, &["A1", "A2"]);
        let b = root.join("b.pdf"); make_labeled_pdf(&b, &["B1"]);
        let damaged = root.join("damaged.pdf"); std::fs::write(&damaged, b"%PDF-1.7\nthis is not a PDF body").unwrap();
        let missing = root.join("missing.pdf");
        let originals = [&a, &b, &damaged].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        for (folder, bad) in [("missing", &missing), ("damaged", &damaged)] {
            let paths = [&a, bad, &b, bad];
            let outcomes = merged(&root, folder, &paths);
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths.map(|path| path.clone()), "{folder}: one outcome per entry, in order");
            assert!(outcomes.iter().all(|outcome| outcome.error().is_some() && outcome.output_paths().is_empty()), "{folder}: every entry fails");
            let messages = outcomes.iter().map(|outcome| outcome.error().unwrap().message.clone()).collect::<Vec<_>>();
            assert!(messages[1].contains(&bad.display().to_string()), "{folder}: the failing entry carries its own error: {}", messages[1]);
            let bad_name = bad.file_name().unwrap().to_string_lossy();
            let stopped = format!("Stopped because {bad_name} (entry 2) failed. Nothing was saved.");
            for index in [0, 2, 3] { assert_eq!(messages[index], stopped, "{folder}: entry {} names the entry that stopped the merge", index + 1); }
            assert!(folder_files(&root, folder).is_empty(), "{folder}: no output, partial or final, is left behind");
        }

        let single = merged(&root, "single-missing", &[&a, &missing]);
        assert_eq!(single[0].error().unwrap().message, "Stopped because missing.pdf failed. Nothing was saved.");

        for (path, bytes) in originals { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn merge_accepts_structured_and_signed_pdfs_and_notes_each_entry_on_its_own_row() {
        use crate::kit::contracts::WarningKind;
        use crate::kit::pdf::remaining::tests::{assert_nothing_carried, media_boxes, structured_pdf, warning_kinds, Structure};
        let root = sandbox("merge-structured");
        let signed = root.join("signed.pdf");
        structured_pdf(&signed, Structure { sizes: &[(842, 595)], form: true, signed: true, ..Structure::default() });
        let plain = root.join("plain.pdf");
        structured_pdf(&plain, Structure { sizes: &[(595, 842), (612, 792)], ..Structure::default() });
        let marked = root.join("marked.pdf");
        structured_pdf(&marked, Structure { sizes: &[(420, 595)], bookmarks: true, tags: true, form: true, ..Structure::default() });
        let originals = [&signed, &plain, &marked].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        let outcomes = merged(&root, "out", &[&signed, &plain, &marked]);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), [signed.clone(), plain.clone(), marked.clone()]);
        assert!(outcomes.iter().all(|outcome| outcome.error().is_none()), "{:?}", outcomes.iter().find_map(JobOutcome::error));
        let output = outcomes[0].output_paths()[0].clone();
        assert!(outcomes.iter().all(|outcome| outcome.output_paths() == [output.clone()]));
        assert_eq!(warning_kinds(&outcomes[0]), [WarningKind::SignatureRemoved], "only the signed entry says its signature was removed");
        assert!(outcomes[1].warnings.is_empty(), "an entry with nothing lost has no notes");
        assert_eq!(warning_kinds(&outcomes[2]), [
            WarningKind::BookmarksNotCarried { into: "the merged file".into() },
            WarningKind::TagsNotCarried { into: "the merged file".into() },
        ]);
        let name = output.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(outcomes.iter().map(|outcome| outcome.detail.clone()).collect::<Vec<_>>(), [format!("Page 1 of {name}."), format!("Pages 2–3 of {name}."), format!("Page 4 of {name}.")]);
        assert_eq!(media_boxes(&output), [(842, 595), (595, 842), (612, 792), (420, 595)], "each page keeps its own size and orientation");
        assert_nothing_carried(&output);
        for (path, bytes) in originals { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn merge_refuses_a_password_protected_or_empty_entry_and_writes_nothing() {
        use crate::kit::contracts::{ErrorKind, OutcomePointer};
        use crate::kit::pdf::remaining::tests::{password_protected_pdf, zero_page_pdf};
        let root = sandbox("merge-refused");
        let a = root.join("a.pdf"); make_labeled_pdf(&a, &["A1"]);
        let b = root.join("b.pdf"); make_labeled_pdf(&b, &["B1"]);
        let locked = root.join("locked.pdf"); password_protected_pdf(&locked);
        let empty = root.join("empty.pdf"); zero_page_pdf(&empty);
        let originals = [&a, &b, &locked, &empty].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        for (folder, bad, pointer) in [("locked", &locked, Some(OutcomePointer::Tool { tool_id: "lock-unlock".into() })), ("empty", &empty, None)] {
            let outcomes = merged(&root, folder, &[&a, bad, &b]);
            assert!(outcomes.iter().all(|outcome| outcome.output_paths().is_empty() && outcome.warnings.is_empty()), "{folder}");
            let failed = outcomes[1].error().expect("the bad entry fails");
            assert_eq!(failed.kind, ErrorKind::InvalidInput, "{folder}");
            assert_eq!(failed.pointer, pointer, "{folder}");
            if pointer.is_some() { assert_eq!(failed.message, remaining::PASSWORD_PROTECTED); }
            let stopped = format!("Stopped because {}.pdf failed. Nothing was saved.", folder);
            for index in [0, 2] { assert_eq!(outcomes[index].error().unwrap().message, stopped, "{folder}"); }
            assert!(folder_files(&root, folder).is_empty(), "{folder}: nothing is written");
        }
        for (path, bytes) in originals { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn create_gif_with_an_unreadable_frame_names_that_frame_and_saves_nothing() {
        let root = sandbox("gif-unreadable-frame");
        let first = root.join("first.png"); write_png(&first, 24, 10);
        let broken = root.join("IMG_2212.heic"); std::fs::write(&broken, b"not a heic image").unwrap();
        let last = root.join("last.png");
        image::RgbaImage::from_pixel(48, 12, Rgba([1, 2, 3, 40])).save(&last).unwrap();
        let chosen_folder = root.join("chosen");
        std::fs::create_dir_all(&chosen_folder).unwrap();
        let paths = vec![first.clone(), broken.clone(), last.clone()];
        let inputs = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_create_gif(&GifCreateRequest {
            paths: paths.clone(), frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: OutputLocation::AlongsideInput, output_path: Some(chosen_folder.join("first-animated.gif")),
        }));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        assert!(outcomes.iter().all(|outcome| outcome.output_paths().is_empty() && outcome.error().is_some()));
        assert_eq!(
            outcomes[1].error().unwrap().message,
            "Frame 2, IMG_2212.heic, isn't a readable HEIC image. Replace or remove frame 2, then make the GIF again. Nothing was saved."
        );
        assert_eq!(std::fs::read_dir(&chosen_folder).unwrap().count(), 0, "nothing is published");
        for (path, bytes) in paths.iter().zip(inputs) { assert_eq!(std::fs::read(path).unwrap(), bytes); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn aggregate_commands_report_one_combined_success_and_each_missing_input() {
        let root = sandbox("aggregate-outcomes");
        let image = root.join("first.png"); write_png(&image, 32, 44);
        let image_two = root.join("second.png"); write_png(&image_two, 32, 88);
        let pdf = root.join("first.pdf"); make_pdf(&pdf, 1);
        let pdf_two = root.join("second.pdf"); make_pdf(&pdf_two, 1);
        let tiff = root.join("first.tiff"); image::open(&image).unwrap().save(&tiff).unwrap();
        let tiff_two = root.join("second.tiff"); image::open(&image_two).unwrap().save(&tiff_two).unwrap();
        let missing_pdf = root.join("missing.pdf");
        let missing_image = root.join("missing.png");
        let missing_gif_frame = root.join("missing.gif.png");
        let missing_tiff = root.join("missing.tiff");

        assert_merge_success("merge valid inputs", &[pdf.clone(), pdf_two.clone()], run_merge_pdfs(&MergePdfRequest {
            paths: vec![pdf.clone(), pdf_two.clone()], output_location: location(&root, "merge-valid"), output_path: None,
        }));
        assert_aggregate_failure("merge missing later input", &[pdf.clone(), missing_pdf.clone()], &missing_pdf, run_merge_pdfs(&MergePdfRequest {
            paths: vec![pdf.clone(), missing_pdf.clone()], output_location: location(&root, "merge-missing"), output_path: None,
        }));
        assert_aggregate_success("images-to-pdf valid inputs", &[image.clone(), image_two.clone()], run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: vec![image.clone(), image_two.clone()], output_location: location(&root, "images-valid"), output_path: None,
        }));
        let images_missing = tauri::async_runtime::block_on(run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(),
            paths: vec![image.clone(), missing_image.clone()], output_location: location(&root, "images-missing"), output_path: None,
        }));
        assert_eq!(images_missing.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), [image.clone(), missing_image.clone()]);
        let combined = root.join("images-missing").join("first-combined.pdf");
        assert_eq!(images_missing[0].output_paths(), [combined.clone()], "images-to-pdf keeps the readable image when a later one is missing");
        assert_eq!(images_missing[0].warnings.iter().map(|warning| warning.message.as_str()).collect::<Vec<_>>(), ["1 image left out because it couldn't be read: missing.png."]);
        assert_eq!(images_missing[1].error().map(|error| error.message.as_str()), Some("Left out of first-combined.pdf. This file can't be found. It may have been moved or deleted."));
        assert_eq!(lopdf::Document::load(&combined).unwrap().get_pages().len(), 1);
        assert_aggregate_success("GIF valid inputs", &[image.clone(), image_two.clone()], run_create_gif(&GifCreateRequest {
            paths: vec![image.clone(), image_two.clone()], frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: location(&root, "gif-valid"), output_path: None,
        }));
        assert_aggregate_failure("GIF missing later input", &[image.clone(), missing_gif_frame.clone()], &missing_gif_frame, run_create_gif(&GifCreateRequest {
            paths: vec![image.clone(), missing_gif_frame.clone()], frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: location(&root, "gif-missing"), output_path: None,
        }));
        assert_aggregate_success("TIFF valid inputs", &[tiff.clone(), tiff_two.clone()], run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![tiff.clone(), tiff_two.clone()], pages: None, output_location: location(&root, "tiff-valid"), output_path: None, compression: Default::default(),
        }));
        assert_aggregate_failure("TIFF missing later input", &[tiff.clone(), missing_tiff.clone()], &missing_tiff, run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![tiff.clone(), missing_tiff.clone()], pages: None, output_location: location(&root, "tiff-missing"), output_path: None, compression: Default::default(),
        }));

        let _ = std::fs::remove_dir_all(root);
    }

    fn write_gray_tiff(path: &std::path::Path, pages: &[&[u8]]) {
        let mut encoder = tiff::encoder::TiffEncoder::new(std::fs::File::create(path).unwrap()).unwrap();
        for data in pages { encoder.write_image::<tiff::encoder::colortype::Gray8>(data.len() as u32, 1, data).unwrap(); }
    }

    #[test]
    fn tiff_split_removes_the_pages_it_published_when_a_later_page_fails_and_the_batch_continues() {
        let root = sandbox("tiff-split-rollback");
        let failing = root.join("scan-0042.tiff"); write_gray_tiff(&failing, &[&[1, 2], &[3, 4], &[5, 6]]);
        let other = root.join("scan-0043.tiff"); write_gray_tiff(&other, &[&[7], &[8]]);
        let out = location(&root, "split");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("scan-0042-page-01.tif"), b"earlier run").unwrap();
        std::fs::write(folder.join("notes.txt"), b"unrelated").unwrap();
        crate::kit::common::publish_faults::fail_publishing_to(folder.join("scan-0042-page-03.tif"));

        let outcomes = run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: vec![failing.clone(), other.clone()], pages: None, output_location: out, output_path: None, compression: Default::default() });

        assert!(outcomes[0].error().is_some(), "{:?}", outcomes[0]);
        assert!(outcomes[0].output_paths().is_empty(), "the failed TIFF reports no pages");
        assert!(matches!(outcomes[1].state, OutcomeState::Succeeded { .. }), "{:?}", outcomes[1]);
        let mut written = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["notes.txt", "scan-0042-page-01.tif", "scan-0043-page-01.tif", "scan-0043-page-02.tif"], "only the failed run's own pages are removed");
        assert_eq!(std::fs::read(folder.join("scan-0042-page-01.tif")).unwrap(), b"earlier run");
        assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"unrelated");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tiff_split_batch_settles_each_file_on_its_own() {
        let root = sandbox("tiff-split-batch");
        let two = root.join("scan-0042.tiff"); write_gray_tiff(&two, &[&[1, 2], &[3, 4]]);
        let three = root.join("scan-0043.tiff"); write_gray_tiff(&three, &[&[5], &[6], &[7]]);
        let single = root.join("cover.tiff"); write_gray_tiff(&single, &[&[8]]);
        let corrupt = root.join("broken.tiff"); std::fs::write(&corrupt, b"II*\0not a real tiff").unwrap();
        let paths = vec![two.clone(), single.clone(), corrupt.clone(), three.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let out = location(&root, "split");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();

        let outcomes = run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: paths.clone(), pages: None, output_location: out, output_path: None, compression: Default::default() });

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths, "each file settles in its own row, in order");
        let names = |outcome: &JobOutcome| outcome.output_paths().iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(matches!(outcomes[0].state, OutcomeState::Succeeded { .. }), "{:?}", outcomes[0]);
        assert_eq!(names(&outcomes[0]), ["scan-0042-page-01.tif", "scan-0042-page-02.tif"]);
        let OutcomeState::Skipped { reason } = &outcomes[1].state else { panic!("one-page TIFF must be skipped: {:?}", outcomes[1]) };
        assert_eq!(reason.message, tools::TIFF_SINGLE_PAGE_SKIP);
        assert!(outcomes[1].output_paths().is_empty());
        assert!(outcomes[2].error().is_some(), "the corrupt TIFF fails alone: {:?}", outcomes[2]);
        assert!(outcomes[2].output_paths().is_empty());
        assert!(matches!(outcomes[3].state, OutcomeState::Succeeded { .. }), "{:?}", outcomes[3]);
        assert_eq!(names(&outcomes[3]), ["scan-0043-page-01.tif", "scan-0043-page-02.tif", "scan-0043-page-03.tif"]);

        let mut written = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["scan-0042-page-01.tif", "scan-0042-page-02.tif", "scan-0043-page-01.tif", "scan-0043-page-02.tif", "scan-0043-page-03.tif"], "several files in Split mode are never combined, and skipped or failed files write nothing");
        for (path, original) in paths.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), original, "split must not modify {}", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tiff_combine_with_one_file_still_combines() {
        let root = sandbox("tiff-combine-one");
        let two = root.join("scan.tiff"); write_gray_tiff(&two, &[&[1, 2], &[3, 4]]);
        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&TiffRequest { mode: TiffMode::Combine, paths: vec![two.clone()], pages: None, output_location: location(&root, "combine"), output_path: None, compression: Default::default() }));
        assert_eq!(outcomes.len(), 1);
        let outputs = outcomes[0].output_paths();
        assert_eq!(outputs.len(), 1, "one file in Combine mode makes one TIFF: {:?}", outcomes[0]);
        assert_eq!(outputs[0].file_name().unwrap(), "scan-combined.tif");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tiff_combine_builds_pages_in_the_requested_cross_file_order_and_never_replaces_the_chosen_name() {
        use crate::kit::contracts::WarningKind;
        use crate::kit::images::tools::TiffPageRef;
        let root = sandbox("tiff-combine-page-refs");
        let cover = root.join("cover.tif"); write_gray_tiff(&cover, &[&[1, 1]]);
        let scan = root.join("scan.tiff"); write_gray_tiff(&scan, &[&[2, 2], &[3, 3], &[4, 4]]);
        let paths = vec![cover.clone(), scan.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let chosen = root.join("cover-combined.tif");
        std::fs::write(&chosen, b"existing cover-combined.tif").unwrap();
        let pages = vec![
            TiffPageRef { path: scan.clone(), page: 2 },
            TiffPageRef { path: cover.clone(), page: 0 },
            TiffPageRef { path: scan.clone(), page: 0 },
        ];

        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: paths.clone(), pages: Some(pages), output_location: OutputLocation::AlongsideInput, output_path: Some(chosen.clone()), compression: Default::default(),
        }));

        assert_eq!(outcomes.len(), 1, "one combined TIFF is one outcome: {outcomes:?}");
        let outcome = &outcomes[0];
        assert!(outcome.error().is_none(), "{:?}", outcome.error());
        let output = root.join("cover-combined-1.tif");
        assert_eq!(outcome.output_paths(), [output.clone()]);
        assert_eq!(warning_codes(outcome), [WarningKind::RenamedToAvoidReplacing { chosen_name: "cover-combined.tif".into(), final_name: "cover-combined-1.tif".into() }]);
        assert_eq!(tiff_pages(&output).into_iter().map(|(_, _, bytes)| bytes).collect::<Vec<_>>(), [vec![4, 4], vec![1, 1], vec![2, 2]], "pages follow the request, across files, and a left-out page stays out");
        assert_eq!(std::fs::read(&chosen).unwrap(), b"existing cover-combined.tif", "the chosen path stays byte-identical");
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tiff_combine_names_the_file_and_page_it_cannot_read_and_publishes_nothing() {
        use crate::kit::images::tools::TiffPageRef;
        let root = sandbox("tiff-combine-bad-page");
        let cover = root.join("cover.tif"); write_gray_tiff(&cover, &[&[1, 1]]);
        let scan = root.join("scan.tiff");
        std::fs::write(&scan, raw_tiff(&[gray_tiff_page(2, 1, 1, vec![2, 2]), gray_tiff_page(2, 1, 32809, vec![3, 3]), gray_tiff_page(2, 1, 1, vec![4, 4])])).unwrap();
        let paths = vec![cover.clone(), scan.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let out = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();
        let request = |pages: Vec<TiffPageRef>| TiffRequest { mode: TiffMode::Combine, paths: paths.clone(), pages: Some(pages), output_location: out.clone(), output_path: None, compression: Default::default() };
        let with_bad_page = vec![TiffPageRef { path: cover.clone(), page: 0 }, TiffPageRef { path: scan.clone(), page: 1 }, TiffPageRef { path: scan.clone(), page: 2 }];

        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&request(with_bad_page.clone())));
        let message = &outcomes.iter().find(|outcome| outcome.input_path == scan).unwrap().error().unwrap().message;
        assert!(message.contains(&scan.display().to_string()) && message.contains("TIFF page 2 of 3 can't be read"), "{message}");
        assert_aggregate_failure("tiff combine bad page", &paths, &scan, run_combine_tiff_pages(&request(with_bad_page)));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "no TIFF and no partial file is left behind");

        let left_out = assert_aggregate_success("tiff combine without the bad page", &paths, run_combine_tiff_pages(&request(vec![TiffPageRef { path: scan.clone(), page: 2 }, TiffPageRef { path: cover.clone(), page: 0 }])));
        assert_eq!(tiff_pages(&left_out[0]).into_iter().map(|(_, _, bytes)| bytes).collect::<Vec<_>>(), [vec![4, 4], vec![1, 1]], "a page left out is never read");
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn aggregate_failures_preserve_partial_outputs_for_result_list_consumers() {
        let paths = vec![PathBuf::from("first.tiff"), PathBuf::from("second.tiff")];
        let published = PathBuf::from("first-page-1.tiff");
        let outcomes = combine_aggregate(&paths, JobOutcome::failure_with_outputs(
            paths[0].clone(),
            vec![published.clone()],
            ToolError::processing("The next TIFF page could not be published."),
        ));

        assert_eq!(outcomes.len(), paths.len());
        assert!(outcomes.iter().all(|outcome| outcome.error().is_some()));
        assert!(outcomes.iter().all(|outcome| outcome.output_paths() == vec![published.clone()]));
    }

    #[test]
    fn crop_command_rejects_empty_selected_scope_before_processing() {
        let root = sandbox("crop-empty-selection");
        let input = root.join("source.pdf"); make_pdf(&input, 1);
        let original = std::fs::read(&input).unwrap();
        let outcomes = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), CropPdfRequest {
            paths: vec![input.clone()],
            spec: CropSpec::Margins { top: 10.0, right: 10.0, bottom: 10.0, left: 10.0 },
            scope: RangedPageScope::Selected { pages: vec![] },
            output_location: location(&root, "crop-empty"),
        }));

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].input_path, input);
        assert!(outcomes[0].output_paths().is_empty());
        assert!(outcomes[0].error().is_some_and(|error| matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput)));
        assert!(outcomes[0].error().is_some_and(|error| error.message.contains("at least one page")));
        assert_eq!(std::fs::read(&input).unwrap(), original);
        assert_eq!(std::fs::read_dir(root.join("crop-empty")).unwrap().count(), 0);

        let _ = std::fs::remove_dir_all(root);
    }

    fn crop_request(paths: Vec<PathBuf>, scope: RangedPageScope, output_location: OutputLocation) -> CropPdfRequest {
        CropPdfRequest { paths, spec: CropSpec::Margins { top: 392.5, right: 312.5, bottom: 99.5, left: 99.5 }, scope, output_location }
    }

    fn cropped_pages(path: &std::path::Path) -> Vec<usize> {
        let document = lopdf::Document::load(path).unwrap();
        document.get_pages().into_iter().filter(|(_, page)| {
            let crop_box = document.get_dictionary(*page).unwrap().get(b"CropBox").ok().and_then(|value| value.as_array().ok()).cloned().unwrap_or_default();
            crop_box.iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>() == vec![100.0, 100.0, 300.0, 400.0]
        }).map(|(number, _)| number as usize).collect()
    }

    #[test]
    fn crop_command_clamps_a_typed_range_per_file_and_skips_files_with_no_pages_left() {
        assert!(matches!(serde_json::from_value::<RangedPageScope>(serde_json::json!({ "range": { "ranges": "2-4, 9-" } })).unwrap(), RangedPageScope::Range { ranges } if ranges == "2-4, 9-"));
        let root = sandbox("crop-clamped-range");
        let (long, medium, short) = (root.join("long.pdf"), root.join("medium.pdf"), root.join("short.pdf"));
        make_pdf(&long, 10); make_pdf(&medium, 3); make_pdf(&short, 1);
        let originals = [&long, &medium, &short].map(|path| std::fs::read(path).unwrap());
        let request = crop_request(vec![long.clone(), medium.clone(), short.clone()], RangedPageScope::Range { ranges: "2-4, 9-".into() }, location(&root, "out"));
        let outcomes = request.paths.iter().map(|path| editor::crop(&request, path.clone())).collect::<Vec<_>>();

        assert_eq!(cropped_pages(&outcomes[0].output_paths()[0]), vec![2, 3, 4, 9, 10]);
        assert_eq!(outcomes[0].detail, "PDF saved");
        assert_eq!(cropped_pages(&outcomes[1].output_paths()[0]), vec![2, 3]);
        assert_eq!(outcomes[1].detail, "PDF saved. Shortened pages 2-4 to 2-3 because the PDF has 3 pages. Skipped pages 9- because the PDF has 3 pages.");
        match &outcomes[2].state {
            OutcomeState::Skipped { reason } => {
                assert_eq!(reason.code, crate::kit::contracts::SkipCode::RangeEmptyAfterClamping);
                assert_eq!(reason.message, "No pages in 2-4, 9- are in this PDF, which has 1 page.");
            }
            state => panic!("expected the short file to be skipped, got {state:?}"),
        }
        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, vec!["long-cropped.pdf", "medium-cropped.pdf"]);

        let through_command = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), crop_request(vec![short.clone()], RangedPageScope::Range { ranges: "2-4, 9-".into() }, location(&root, "command"))));
        assert!(matches!(&through_command[..], [outcome] if outcome.input_path == short && matches!(&outcome.state, OutcomeState::Skipped { reason } if reason.code == crate::kit::contracts::SkipCode::RangeEmptyAfterClamping)));
        assert_eq!(std::fs::read_dir(root.join("command")).unwrap().count(), 0);
        assert_eq!([&long, &medium, &short].map(|path| std::fs::read(path).unwrap()), originals);

        let _ = std::fs::remove_dir_all(root);
    }

    /// Each page's CropBox (if any), MediaBox and content bytes, by page number.
    fn page_boxes_and_contents(path: &std::path::Path) -> Vec<(Option<Vec<f32>>, Vec<f32>, Vec<u8>)> {
        let document = lopdf::Document::load(path).unwrap();
        let floats = |value: &lopdf::Object| value.as_array().unwrap().iter().map(|number| number.as_float().unwrap()).collect::<Vec<_>>();
        document.get_pages().into_values().map(|page_id| {
            let page = document.get_dictionary(page_id).unwrap();
            (page.get(b"CropBox").ok().map(floats), floats(page.get(b"MediaBox").unwrap()), document.get_page_content(page_id))
        }).collect()
    }

    #[test]
    fn crop_command_scopes_a_mixed_batch_to_the_typed_range_with_skipped_signed_and_failed_files_isolated() {
        use crate::kit::contracts::{OutcomeWarning, SkipCode, WarningKind};
        let root = sandbox("crop-scoped-batch");
        let (lease, nda, cover, broken) = (root.join("lease.pdf"), root.join("vendor-nda.pdf"), root.join("cover.pdf"), root.join("broken.pdf"));
        make_pdf(&lease, 5); make_pdf(&nda, 4); make_pdf(&cover, 2);
        let mut document = lopdf::Document::load(&nda).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&nda).unwrap();
        std::fs::write(&broken, b"%PDF-1.7 not really").unwrap();
        let inputs = vec![lease.clone(), nda.clone(), cover.clone(), broken.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let before = [&lease, &nda].map(|path| page_boxes_and_contents(path));

        let outcomes = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), crop_request(inputs.clone(), RangedPageScope::Range { ranges: "3-".into() }, location(&root, "out"))));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);

        let removed = vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }];
        for ((outcome, before), (pages, warnings)) in outcomes.iter().zip(&before).zip([(5, vec![]), (4, removed)]) {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.detail, "PDF saved");
            assert_eq!(outcome.warnings, warnings);
            let after = page_boxes_and_contents(&outcome.output_paths()[0]);
            assert_eq!(after.len(), pages);
            for (number, (page_after, page_before)) in after.iter().zip(before).enumerate() {
                if number < 2 {
                    assert_eq!(page_after, page_before, "page {} is outside 3- and must be unchanged", number + 1);
                    assert!(page_after.0.is_none());
                } else {
                    assert_eq!(page_after.0.as_deref(), Some(&[100.0, 100.0, 300.0, 400.0][..]), "page {}", number + 1);
                    assert_eq!((&page_after.1, &page_after.2), (&page_before.1, &page_before.2), "page {} keeps its MediaBox and content", number + 1);
                }
            }
        }
        assert!(!crate::kit::pdf::has_signed_signature_field(&lopdf::Document::load(&outcomes[1].output_paths()[0]).unwrap()));

        match &outcomes[2].state {
            OutcomeState::Skipped { reason } => {
                assert_eq!(reason.code, SkipCode::RangeEmptyAfterClamping);
                assert_eq!(reason.message, "No pages in 3- are in this PDF, which has 2 pages.");
            }
            state => panic!("expected cover.pdf to be skipped, got {state:?}"),
        }
        assert!(outcomes[2].output_paths().is_empty() && outcomes[2].warnings.is_empty());
        assert!(outcomes[3].error().is_some() && outcomes[3].output_paths().is_empty());

        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, vec!["lease-cropped.pdf", "vendor-nda-cropped.pdf"]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resize_command_applies_the_view_payload_to_a_mixed_batch_with_skipped_signed_and_failed_files_isolated() {
        use crate::kit::contracts::{OutcomeWarning, SkipCode, WarningKind};
        let root = sandbox("resize-scoped-batch");
        let (lease, nda, already, broken) = (root.join("lease.pdf"), root.join("vendor-nda.pdf"), root.join("already-a4.pdf"), root.join("broken.pdf"));
        make_pdf(&lease, 5); make_pdf(&nda, 4); make_pdf(&already, 3);
        let mut document = lopdf::Document::load(&nda).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&nda).unwrap();
        let mut document = lopdf::Document::load(&already).unwrap();
        for page in document.get_pages().into_values() {
            document.get_dictionary_mut(page).unwrap().set("MediaBox", vec![lopdf::Object::Integer(0), 0.into(), lopdf::Object::Real(595.2756), lopdf::Object::Real(841.8898)]);
        }
        document.save(&already).unwrap();
        std::fs::write(&broken, b"%PDF-1.7 not really").unwrap();
        let inputs = vec![lease.clone(), nda.clone(), already.clone(), broken.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let before = [&lease, &nda].map(|path| page_boxes_and_contents(path));

        // The exact request the Crop and Resize view sends in Resize mode.
        let request = serde_json::from_value::<ResizePdfRequest>(serde_json::json!({
            "paths": inputs.clone(),
            "size": { "preset": "a4" },
            "orientation": "match",
            "placement": "fit",
            "scope": { "range": { "ranges": "3-" } },
            "outputLocation": location(&root, "out"),
        })).expect("Crop and Resize view payload for resize_pdf");
        let outcomes = tauri::async_runtime::block_on(resize_pdf(RunEvents::silent(), request));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);

        let removed = vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }];
        for ((outcome, before), (pages, detail, warnings)) in outcomes.iter().zip(&before).zip([(5, "Pages 3\u{2013}5 changed to A4.", vec![]), (4, "Pages 3\u{2013}4 changed to A4.", removed)]) {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.detail, detail);
            assert_eq!(outcome.warnings, warnings);
            let after = page_boxes_and_contents(&outcome.output_paths()[0]);
            assert_eq!(after.len(), pages);
            for (number, (page_after, page_before)) in after.iter().zip(before).enumerate() {
                if number < 2 {
                    assert_eq!(page_after, page_before, "page {} is outside 3- and must be unchanged", number + 1);
                } else {
                    let a4 = [0.0, 0.0, 595.2756, 841.8898];
                    assert!(page_after.1.iter().zip(a4).all(|(actual, expected)| (actual - expected).abs() < 1e-3), "page {}: {:?}", number + 1, page_after.1);
                    assert_eq!(page_after.0.as_deref(), Some(&page_after.1[..]), "page {} crop box is the new paper", number + 1);
                }
            }
        }
        assert!(!crate::kit::pdf::has_signed_signature_field(&lopdf::Document::load(&outcomes[1].output_paths()[0]).unwrap()));

        match &outcomes[2].state {
            OutcomeState::Skipped { reason } => {
                assert_eq!(reason.code, SkipCode::NoEffectiveChange);
                assert_eq!(reason.message, "Page 3 is already A4. Nothing was saved.");
            }
            state => panic!("expected already-a4.pdf to be skipped, got {state:?}"),
        }
        assert!(outcomes[2].output_paths().is_empty());
        assert!(outcomes[3].error().is_some() && outcomes[3].output_paths().is_empty());

        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, vec!["lease-resized.pdf", "vendor-nda-resized.pdf"]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }

        let outcomes = tauri::async_runtime::block_on(resize_pdf(RunEvents::silent(), ResizePdfRequest {
            paths: vec![lease.clone(), nda.clone()], size: TargetSize::Preset("letter".into()), orientation: ResizeOrientation::Match,
            placement: ResizePlacement::Fit, scope: RangedPageScope::Range { ranges: "4-2".into() }, output_location: location(&root, "bad-range"),
        }));
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|outcome| outcome.error().is_some_and(|error| error.message.contains("\"4-2\" runs backwards"))), "{outcomes:?}");
        assert!(!root.join("bad-range").exists() || std::fs::read_dir(root.join("bad-range")).unwrap().count() == 0);
        let _ = std::fs::remove_dir_all(root);
    }

    /// One batch of good, locked, damaged, malformed and over-limit PDFs for Crop and for Resize: each bad file fails
    /// alone with its reason, the good ones are saved next to their originals or in the chosen folder, a second run
    /// takes the next free name with the same bytes, and no original changes.
    #[test]
    fn crop_and_resize_isolate_locked_damaged_malformed_and_over_limit_pdfs_in_either_output_location() {
        use crate::kit::contracts::OutcomePointer;
        let root = sandbox("crop-resize-safety");
        let folder = root.join("in");
        std::fs::create_dir_all(&folder).unwrap();
        let (lease, scan, broken, no_media_box, orphan, archive, huge) = (
            folder.join("lease.pdf"), folder.join("scan.pdf"), folder.join("broken.pdf"), folder.join("no-media-box.pdf"),
            folder.join("orphan-page.pdf"), folder.join("archive.pdf"), folder.join("huge.pdf"),
        );
        make_pdf(&lease, 3); make_pdf(&scan, 2); make_pdf(&no_media_box, 3); make_pdf(&orphan, 3); make_pdf(&archive, 5_001);
        let locked = locked_pdf(&root, "payroll", crate::kit::TEST_PASSWORD);
        std::fs::write(&broken, b"%PDF-1.7 not really").unwrap();
        std::fs::write(&huge, b"%PDF-1.7\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(&huge).unwrap().set_len(1_000_000_001).unwrap();
        let mut document = lopdf::Document::load(&no_media_box).unwrap();
        let second = document.get_pages()[&2];
        document.get_dictionary_mut(second).unwrap().remove(b"MediaBox");
        document.save(&no_media_box).unwrap();
        let mut document = lopdf::Document::load(&orphan).unwrap();
        let second = document.get_pages()[&2];
        document.get_dictionary_mut(second).unwrap().set("Parent", lopdf::Object::Reference(second));
        document.save(&orphan).unwrap();

        let inputs = vec![lease.clone(), locked.clone(), broken.clone(), no_media_box.clone(), orphan.clone(), archive.clone(), scan.clone(), huge.clone()];
        let small = inputs.iter().filter(|input| **input != huge).map(|input| (input.clone(), std::fs::read(input).unwrap())).collect::<Vec<_>>();
        let huge_original = Original::of(&huge);
        let assert_originals = || {
            for (input, original) in &small { assert_eq!(&std::fs::read(input).unwrap(), original, "original was modified: {}", input.display()); }
            huge_original.assert_untouched();
        };

        let assert_batch = |outcomes: &[JobOutcome], tool: &str| {
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "{tool}");
            for good in [&outcomes[0], &outcomes[6]] {
                assert!(good.error().is_none(), "{tool}: {}", good.error().cloned().unwrap_or_default());
                assert!(good.output_paths().len() == 1 && good.output_paths()[0].is_file(), "{tool}");
            }
            let error = |index: usize| outcomes[index].error().cloned().unwrap_or_else(|| panic!("{tool}: {} must fail", inputs[index].display()));
            for index in 1..6 { assert!(outcomes[index].output_paths().is_empty(), "{tool}: {}", inputs[index].display()); }
            assert!(outcomes[7].output_paths().is_empty(), "{tool}");

            let locked_error = error(1);
            assert_eq!((locked_error.kind, locked_error.message.as_str()), (ErrorKind::InvalidInput, editor::LOCKED_PDF), "{tool}");
            assert_eq!(locked_error.pointer, Some(OutcomePointer::Tool { tool_id: "lock-unlock".into() }), "{tool}");
            assert_eq!(error(2).kind, ErrorKind::Processing, "{tool}");
            assert_eq!(error(3).message, "Page 2 can't be read: PDF page has no media box.", "{tool}");
            assert!(error(4).message.starts_with("Page 2 has a missing or wrong /Parent, so the PDF page-tree is malformed"), "{tool}: {}", error(4).message);
            let pages = error(5);
            assert_eq!(pages.kind, ErrorKind::LimitExceeded { limit: LimitKind::PageCount }, "{tool}");
            assert_eq!(pages.message, "More than 5,000 pages, over the limit for one PDF. Use fewer pages and try again.", "{tool}");
            let size = error(7);
            assert_eq!(size.kind, ErrorKind::LimitExceeded { limit: LimitKind::FileSize }, "{tool}");
            assert_eq!(size.message, "Larger than the 1 GB limit for one PDF. Reduce its size and try again.", "{tool}");
        };

        type Run = Box<dyn Fn(OutputLocation) -> Vec<JobOutcome>>;
        let crop: Run = Box::new({
            let inputs = inputs.clone();
            move |output_location| tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), crop_request(inputs.clone(), RangedPageScope::All, output_location)))
        });
        let resize: Run = Box::new({
            let inputs = inputs.clone();
            move |output_location| tauri::async_runtime::block_on(resize_pdf(RunEvents::silent(), ResizePdfRequest {
                paths: inputs.clone(), size: TargetSize::Preset("a4".into()), orientation: ResizeOrientation::Match,
                placement: ResizePlacement::Fit, scope: RangedPageScope::All, output_location,
            }))
        });
        for (tool, suffix, run) in [("crop", "-cropped", crop), ("resize", "-resized", resize)] {
            let chosen = location(&root, &format!("{tool}-out"));
            for (output_location, destination) in [(chosen.clone(), root.join(format!("{tool}-out"))), (OutputLocation::AlongsideInput, folder.clone())] {
                let first = run(output_location.clone());
                assert_batch(&first, tool);
                assert_originals();
                let second = run(output_location);
                assert_batch(&second, tool);
                assert_originals();
                for (index, name) in [(0, "lease"), (6, "scan")] {
                    assert_eq!(first[index].output_paths()[0], destination.join(format!("{name}{suffix}.pdf")), "{tool}");
                    assert_eq!(second[index].output_paths()[0], destination.join(format!("{name}{suffix}-1.pdf")), "{tool}: a taken name gets -1");
                    assert_eq!(std::fs::read(&first[index].output_paths()[0]).unwrap(), std::fs::read(&second[index].output_paths()[0]).unwrap(), "{tool}: {name} runs are byte-identical");
                }
                let written = file_names(&destination).into_iter().filter(|name| name.contains(suffix)).collect::<Vec<_>>();
                assert_eq!(written, [format!("lease{suffix}-1.pdf"), format!("lease{suffix}.pdf"), format!("scan{suffix}-1.pdf"), format!("scan{suffix}.pdf")], "{tool}: only the good files are written");
            }
        }
        assert!(file_names(&root.join("locked")).iter().all(|name| !name.contains("-cropped") && !name.contains("-resized")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resize_command_applies_a_custom_size_payload_and_rejects_one_out_of_bounds_for_every_file() {
        use crate::kit::contracts::ErrorKind;
        let root = sandbox("resize-custom-batch");
        let (lease, broken) = (root.join("lease.pdf"), root.join("broken.pdf"));
        make_pdf(&lease, 2);
        std::fs::write(&broken, b"%PDF-1.7 not really").unwrap();
        let original = std::fs::read(&lease).unwrap();
        let payload = |width: f64, height: f64, out: &str| serde_json::from_value::<ResizePdfRequest>(serde_json::json!({
            "paths": [lease.clone(), broken.clone()],
            "size": { "custom": { "width": width, "height": height } },
            "orientation": "landscape",
            "placement": "actualSize",
            "scope": "all",
            "outputLocation": location(&root, out),
        })).expect("Crop and Resize view payload for a custom resize");

        // 200 x 250 mm in points, turned landscape, at actual size.
        let outcomes = tauri::async_runtime::block_on(resize_pdf(RunEvents::silent(), payload(566.9291, 708.6614, "out")));
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        assert_eq!(outcomes[0].detail, "Pages 1\u{2013}2 changed to 200 \u{d7} 250 mm.");
        for (_, media, _) in page_boxes_and_contents(&outcomes[0].output_paths()[0]) {
            assert!(media.iter().zip([0.0, 0.0, 708.6614, 566.9291]).all(|(actual, expected)| (actual - expected).abs() < 1e-3), "{media:?}");
        }
        assert!(outcomes[1].error().is_some() && outcomes[1].output_paths().is_empty(), "the broken file fails on its own");

        let outcomes = tauri::async_runtime::block_on(resize_pdf(RunEvents::silent(), payload(71.0, 708.6614, "too-small")));
        assert!(outcomes[0].error().is_some_and(|error| matches!(error.kind, ErrorKind::InvalidInput) && error.message == "Width must be at least 25.4 mm (72 pt)."), "{:?}", outcomes[0]);
        assert!(outcomes.iter().all(|outcome| outcome.error().is_some() && outcome.output_paths().is_empty()));
        assert!(!root.join("too-small").exists() || std::fs::read_dir(root.join("too-small")).unwrap().count() == 0);
        assert_eq!(std::fs::read(&lease).unwrap(), original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn crop_command_rejects_malformed_ranges_for_every_file_before_writing() {
        let root = sandbox("crop-malformed-range");
        let (first, second) = (root.join("first.pdf"), root.join("second.pdf"));
        make_pdf(&first, 3); make_pdf(&second, 3);
        for (ranges, reason) in [("4-2", "\"4-2\" runs backwards"), ("0", "\"0\" uses page 0"), ("2, x", "\"x\" isn't a page or range"), (" ", "Enter at least one page or range")] {
            let outcomes = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), crop_request(
                vec![first.clone(), second.clone()],
                RangedPageScope::Range { ranges: ranges.into() },
                location(&root, "out"),
            )));
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), vec![first.clone(), second.clone()], "{ranges}");
            assert!(outcomes.iter().all(|outcome| outcome.error().is_some_and(|error| error.kind == ErrorKind::InvalidInput && error.message.contains(reason))), "{ranges}: {outcomes:?}");
        }
        assert_eq!(std::fs::read_dir(root.join("out")).unwrap().count(), 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn crop_command_fails_only_the_pdf_whose_margins_leave_no_area() {
        use lopdf::{Document, Object};
        let root = sandbox("crop-margins-batch");
        let (letter, narrow) = (root.join("letter.pdf"), root.join("narrow.pdf"));
        make_pdf(&letter, 2); make_pdf(&narrow, 2);
        let mut document = Document::load(&narrow).unwrap();
        let second = document.get_pages().values().copied().nth(1).unwrap();
        document.get_dictionary_mut(second).unwrap().set("MediaBox", vec![Object::Real(0.0), Object::Real(0.0), Object::Real(300.0), Object::Real(792.0)]);
        document.save(&narrow).unwrap();
        let narrow_original = std::fs::read(&narrow).unwrap();
        let outcomes = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), CropPdfRequest {
            paths: vec![narrow.clone(), letter.clone()],
            spec: CropSpec::Margins { top: 0.0, right: 160.0, bottom: 0.0, left: 160.0 },
            scope: RangedPageScope::All,
            output_location: location(&root, "crop-batch"),
        }));

        assert_eq!(outcomes.len(), 2);
        let error = outcomes[0].error().expect("the narrow PDF must fail");
        assert!(matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput), "{error:?}");
        assert!(error.message.contains("Page 2"), "{}", error.message);
        assert!(outcomes[0].output_paths().is_empty());
        assert_eq!(std::fs::read(&narrow).unwrap(), narrow_original);
        assert!(outcomes[1].error().is_none(), "{:?}", outcomes[1].error());
        assert_eq!(outcomes[1].output_paths(), vec![root.join("crop-batch").join("letter-cropped.pdf")]);
        assert_eq!(std::fs::read_dir(root.join("crop-batch")).unwrap().count(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn crop_command_applies_one_relative_rectangle_from_the_view_payload_to_every_page_size() {
        use lopdf::{Document, Object};
        let root = sandbox("crop-rectangle-batch");
        let (a4, letter, turned) = (root.join("a4.pdf"), root.join("letter.pdf"), root.join("turned.pdf"));
        for (path, media, rotate) in [(&a4, [595.2756, 841.8898], None), (&letter, [612.0, 792.0], None), (&turned, [612.0, 792.0], Some(90))] {
            make_pdf(path, 1);
            let mut document = Document::load(path).unwrap();
            let page = document.get_pages().values().copied().next().unwrap();
            let page = document.get_dictionary_mut(page).unwrap();
            page.set("MediaBox", vec![Object::Real(0.0), Object::Real(0.0), Object::Real(media[0]), Object::Real(media[1])]);
            if let Some(rotate) = rotate { page.set("Rotate", rotate); }
            document.save(path).unwrap();
        }
        let originals = [&a4, &letter, &turned].map(|path| std::fs::read(path).unwrap());
        // The exact request the Crop and Resize view sends: displayed-page fractions with a top-left origin.
        let request = serde_json::from_value::<CropPdfRequest>(serde_json::json!({
            "paths": [a4.clone(), letter.clone(), turned.clone()],
            "spec": { "kind": "rectangle", "left": 0.25, "top": 0.125, "width": 0.5, "height": 0.75 },
            "scope": "all",
            "outputLocation": location(&root, "crop-rectangle"),
        })).expect("Crop and Resize view payload for crop_pdf");
        let outcomes = tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), request));

        assert_eq!(outcomes.len(), 3);
        for ((outcome, original), path) in outcomes.iter().zip(&originals).zip([&a4, &letter, &turned]) {
            assert!(outcome.error().is_none(), "{path:?}: {:?}", outcome.error());
            assert_eq!(&std::fs::read(path).unwrap(), original, "{path:?}: original must stay");
        }
        let crop_box = |outcome: &JobOutcome| {
            let document = Document::load(outcome.output_paths().first().unwrap()).unwrap();
            let page = document.get_pages().values().copied().next().unwrap();
            let values = document.get_dictionary(page).unwrap().get(b"CropBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
            [values[0], values[1], values[2], values[3]]
        };
        let near = |actual: [f32; 4], expected: [f32; 4]| actual.iter().zip(expected).all(|(a, e)| (a - e).abs() < 0.01);
        // The same quarter-in, eighth-down area of each upright page, in its own points.
        let a4_box = crop_box(&outcomes[0]);
        assert!(near(a4_box, [148.8189, 105.2362, 446.4567, 736.6536]), "{a4_box:?}");
        let letter_box = crop_box(&outcomes[1]);
        assert!(near(letter_box, [153.0, 99.0, 459.0, 693.0]), "{letter_box:?}");
        // On screen the turned page is 792 x 612; its displayed top is the user-space left edge.
        let turned_box = crop_box(&outcomes[2]);
        assert!(near(turned_box, [76.5, 198.0, 535.5, 594.0]), "{turned_box:?}");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ocr_command_rejects_bad_languages_modes_and_ranges_before_any_helper_runs() {
        let root = sandbox("ocr-boundary");
        // A valid request must still run nothing here, so the engine is made missing on purpose.
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-resources")).set("TOOLBOX_TESSERACT_PATH", root.join("missing-tesseract"));
        let input = root.join("scan.pdf");
        make_pdf(&input, 1);
        let request = |change: fn(&mut vision::OcrRequest)| {
            let mut request = vision::OcrRequest { paths: vec![input.clone()], page_range: Some("1".into()), mode: "text".into(), force: false, languages: vec!["eng".into()], output_location: location(&root, "ocr"), language_overrides: Default::default() };
            change(&mut request);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), request, no_packs()))
        };
        let cases: [(fn(&mut vision::OcrRequest), &str); 4] = [
            (|request| request.languages.clear(), "Choose at least one recognition language."),
            (|request| request.languages = vec!["eng".into(), "xx".into()], "\"xx\" is not a recognition language Toolbox knows."),
            (|request| request.mode = "pdfa".into(), "\"pdfa\" is not an OCR output. Choose a searchable PDF or a text file."),
            (|request| request.page_range = Some("3-1".into()), "runs backwards"),
        ];
        for (change, message) in cases {
            let outcomes = request(change);
            assert_eq!(outcomes.len(), 1);
            assert_eq!(outcomes[0].input_path, input);
            let error = outcomes[0].error().expect(message);
            assert!(matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput), "{message}: {:?}", error.kind);
            assert!(error.message.contains(message), "{message}: {}", error.message);
        }
        let valid = request(|_| {});
        assert!(valid[0].error().is_some_and(|error| matches!(error.kind, crate::kit::contracts::ErrorKind::Unavailable)));
        assert!(!root.join("ocr").read_dir().is_ok_and(|mut entries| entries.next().is_some()));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A white letter page at 150 pixels per inch with `lines` inked in black from the
    /// bundled font, the way a scanner sees printed text. Returns the raster and where
    /// each word is inked, as left, top, right and bottom pixels.
    fn scanned_page(lines: &[&str]) -> (image::GrayImage, Vec<(String, [i32; 4])>) {
        const WIDTH: usize = 1275;
        const HEIGHT: usize = 1650;
        const SIZE: f32 = 56.0;
        let font = fontdue::Font::from_bytes(include_bytes!("../resources/fonts/DejaVuSans.ttf") as &[u8], fontdue::FontSettings::default()).unwrap();
        let mut pixels = vec![255u8; WIDTH * HEIGHT];
        let mut words = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let baseline = 200 + row * 120;
            let mut pen = 120.0f32;
            let mut word: Option<(String, [i32; 4])> = None;
            for character in line.chars() {
                let (metrics, coverage) = font.rasterize(character, SIZE);
                let top = baseline as i32 - metrics.height as i32 - metrics.ymin;
                if character == ' ' {
                    words.extend(word.take());
                } else {
                    let (left, right) = (pen as i32 + metrics.xmin, pen as i32 + metrics.xmin + metrics.width as i32);
                    let (text, bounds) = word.get_or_insert_with(|| (String::new(), [left, top, right, top + metrics.height as i32]));
                    text.push(character);
                    *bounds = [bounds[0].min(left), bounds[1].min(top), bounds[2].max(right), bounds[3].max(top + metrics.height as i32)];
                }
                for y in 0..metrics.height {
                    for x in 0..metrics.width {
                        let (px, py) = (pen as i32 + metrics.xmin + x as i32, top + y as i32);
                        if px < 0 || py < 0 || px as usize >= WIDTH || py as usize >= HEIGHT { continue; }
                        let index = py as usize * WIDTH + px as usize;
                        pixels[index] = pixels[index].min(255 - coverage[y * metrics.width + x]);
                    }
                }
                pen += metrics.advance_width;
            }
            words.extend(word);
        }
        (image::GrayImage::from_raw(WIDTH as u32, HEIGHT as u32, pixels).unwrap(), words)
    }

    /// Writes a PDF whose pages are only pictures of text, the way a scanner makes them.
    /// There is no text layer, so the words can come back only through OCR. A page with
    /// no lines is a blank white scan. Returns where each page's words are inked, as
    /// left, top, right and bottom in points from the page's top left.
    fn scanned_pdf(path: &PathBuf, pages: &[&[&str]]) -> Vec<Vec<(String, [f32; 4])>> {
        use flate2::{write::ZlibEncoder, Compression};
        use lopdf::{dictionary, Document, Object, Stream};
        use std::io::Write;
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let mut kids = Vec::new();
        let mut inked = Vec::new();
        for lines in pages {
            let (raster, words) = scanned_page(lines);
            let points = 612.0 / raster.width() as f32;
            inked.push(words.into_iter().map(|(text, bounds)| (text, bounds.map(|pixel| pixel as f32 * points))).collect::<Vec<_>>());
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(raster.as_raw()).unwrap();
            let mut scan = Stream::new(dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => raster.width() as i64, "Height" => raster.height() as i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "FlateDecode",
            }, encoder.finish().unwrap());
            scan.allows_compression = false;
            let scan_id = document.add_object(scan);
            let content_id = document.add_object(Stream::new(dictionary! {}, b"q 612 0 0 792 0 0 cm /Scan Do Q".to_vec()));
            let page_id = document.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Scan" => scan_id } }, "Contents" => content_id,
            });
            kids.push(Object::Reference(page_id));
        }
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages.len() as i64 }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
        inked
    }

    /// Points OCR at a real engine. Staged bundle resources win; otherwise the engine and
    /// renderer come from PATH and the English data is the copy committed with the app.
    /// Returns None, so the caller can skip, only when no engine exists and
    /// TOOLBOX_REQUIRE_OCR_RESOURCES is unset.
    fn real_ocr_engine() -> Option<EnvOverride> {
        let env = EnvOverride::new();
        let resources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        if resources.join("ocr/manifest.json").is_file() { return Some(env); }
        let runs = |program: &str, flag: &str| std::process::Command::new(program).arg(flag).output().is_ok_and(|result| result.status.success());
        if runs("tesseract", "--version") && runs("pdftoppm", "-v") {
            return Some(env.set("TOOLBOX_RESOURCE_ROOT", &resources).set("TOOLBOX_TESSDATA_PATH", resources.join("ocr/tessdata/eng.traineddata")));
        }
        assert!(std::env::var_os("TOOLBOX_REQUIRE_OCR_RESOURCES").is_none(), "OCR resources are required but neither a staged bundle nor tesseract and pdftoppm on PATH were found");
        eprintln!("skipping: no OCR engine is staged or on PATH");
        None
    }

    fn ocr_text_request(paths: Vec<PathBuf>, output_location: OutputLocation) -> vision::OcrRequest {
        vision::OcrRequest { paths, page_range: None, mode: "text".into(), force: false, languages: vec!["eng".into()], output_location, language_overrides: Default::default() }
    }

    #[test]
    fn ocr_reads_an_image_only_scan_into_page_ordered_text_and_repeats_it_byte_for_byte() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-scan");
        let input = root.join("scan.pdf");
        scanned_pdf(&input, &[&["Quarterly invoice summary", "Northwind shipping ledger"], &["Second page closing remarks", "Thank you for reading"]]);
        let original = std::fs::read(&input).unwrap();
        let folder = location(&root, "ocr");

        let first = assert_success("ocr first run", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![input.clone()], folder.clone()), no_packs()));
        let second = assert_success("ocr second run", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![input.clone()], folder), no_packs()));
        let text = std::fs::read_to_string(&first[0]).unwrap();
        let again = std::fs::read(&second[0]).unwrap();
        let names = [&first[0], &second[0]].map(|path| path.file_name().unwrap().to_string_lossy().into_owned());
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(names, ["scan-ocr.txt".to_string(), "scan-ocr-1.txt".to_string()], "a second run gets a numbered name instead of overwriting");
        assert_eq!(text.as_bytes(), again.as_slice(), "the same scan gives the same text");
        assert_eq!(input_after, original, "the scan is never changed");
        assert!(!text.contains('\r'), "lines end in LF: {text:?}");
        assert!(text.ends_with('\n'), "{text:?}");
        let pages = text.split('\u{c}').collect::<Vec<_>>();
        assert_eq!(pages.len(), 2, "one form feed between two pages: {text:?}");
        for (page, words) in pages.iter().zip([["Quarterly", "invoice", "Northwind", "ledger"], ["Second", "closing", "Thank", "reading"]]) {
            for word in words { assert!(page.contains(word), "{word} is missing from {page:?}"); }
        }
        assert!(pages[0].find("Quarterly") < pages[0].find("Northwind"), "lines keep reading order: {:?}", pages[0]);
    }

    #[test]
    fn ocr_reads_english_and_a_development_override_language_together_through_the_real_engine() {
        let Some(engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-two-languages");
        let input = root.join("scan.pdf");
        scanned_pdf(&input, &[&["Quarterly invoice summary", "Northwind shipping ledger"]]);
        // The fixture Hindi language is English's data under Hindi's code, so the real engine
        // reads both languages from the folder they are gathered into.
        let languages = root.join("languages");
        std::fs::create_dir_all(&languages).unwrap();
        let english = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/ocr/tessdata/eng.traineddata");
        std::fs::copy(&english, languages.join("hin.traineddata")).unwrap();
        let _engine = engine.set("TOOLBOX_OCR_LANGUAGE_DIR", languages);
        let folder = location(&root, "ocr");
        let run = |folder: OutputLocation| {
            let mut request = ocr_text_request(vec![input.clone()], folder);
            request.languages = vec!["eng".into(), "hin".into()];
            let packs = RunPacks::new(Ok(root.join("app-data")), "1.0.14", Ok(crate::packs::install::tests::Fixture::new().catalog()));
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), request, packs))
        };

        let first = run(folder.clone());
        let second = run(folder);
        let texts = [&first, &second].map(|outcomes| {
            assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0]);
            assert_eq!(outcomes[0].detail, "1 page recognized. English and Hindi.");
            std::fs::read(&outcomes[0].output_paths()[0]).unwrap()
        });
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(texts[0], texts[1], "the same languages give the same text");
        let text = String::from_utf8(texts[0].clone()).unwrap();
        for word in ["Quarterly", "invoice", "Northwind", "ledger"] { assert!(text.contains(word), "{word} is missing from {text:?}"); }
    }

    #[test]
    fn ocr_reports_locked_and_blank_scans_beside_a_readable_one() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-batch");
        let locked = root.join("locked.pdf");
        let blank = root.join("blank.pdf");
        let readable = root.join("readable.pdf");
        std::fs::write(&locked, crate::kit::password::tests::pdf(Some(("owner", "user")))).unwrap();
        scanned_pdf(&blank, &[&[]]);
        scanned_pdf(&readable, &[&["Toolbox reads this scan"]]);
        let paths = vec![locked.clone(), blank.clone(), readable.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "ocr")), no_packs()));
        let written = std::fs::read_dir(root.join("ocr")).unwrap().count();
        let text = outcomes.get(2).and_then(|outcome| outcome.output_paths().first()).and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        let locked_error = outcomes[0].error().expect("a locked scan fails");
        assert_eq!(locked_error.kind, ErrorKind::InvalidInput);
        assert_eq!(locked_error.message, "It's password-protected. Remove its password in File Security, then run OCR again.");
        assert_eq!(locked_error.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "lock-unlock".into() }));
        let blank_error = outcomes[1].error().expect("a blank scan fails");
        assert_eq!(blank_error.kind, ErrorKind::Processing);
        assert_eq!(blank_error.message, "OCR completed but found no readable text.");
        assert!(outcomes[0].output_paths().is_empty() && outcomes[1].output_paths().is_empty());
        assert!(outcomes[2].error().is_none(), "the readable scan still runs: {:?}", outcomes[2].error());
        assert!(text.contains("Toolbox reads this scan"), "{text:?}");
        assert_eq!(written, 1, "only the readable scan writes a file");
        assert_eq!(after, originals);
    }

    fn epub_request(paths: Vec<PathBuf>, output_location: OutputLocation) -> to_epub::PdfToEpubRequest {
        to_epub::PdfToEpubRequest { paths, output_location, remove_headers_and_footers: true, cover: to_epub::EpubCover::NoCover, title: None, author: None, page_range: None }
    }

    fn epub_entries(path: &PathBuf) -> Vec<(String, zip::CompressionMethod, Vec<u8>)> {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..archive.len()).map(|index| {
            let mut entry = archive.by_index(index).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert_eq!(entry.last_modified(), Some(zip::DateTime::default()), "{} has a fixed timestamp", entry.name());
            (entry.name().to_string(), entry.compression(), bytes)
        }).collect()
    }

    #[test]
    fn pdf_to_epub_writes_a_well_formed_epub3_named_after_each_pdf() {
        let root = sandbox("pdf-to-epub");
        let pdf = root.join("field notes.pdf");
        make_pdf(&pdf, 3);
        let original = std::fs::read(&pdf).unwrap();

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![pdf.clone()], location(&root, "books"))));
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0]);
        assert_eq!(outcomes[0].detail, "3 pages. No bookmarks or headings, so the contents list the title only.");
        assert!(outcomes[0].warnings.is_empty(), "{:?}", outcomes[0].warnings);
        let epub = outcomes[0].output_paths()[0].clone();
        assert_eq!(epub, root.join("books").join("field notes.epub"), "the chosen folder holds stem.epub");

        let entries = epub_entries(&epub);
        let names = entries.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["mimetype", "META-INF/container.xml", "OEBPS/content.opf", "OEBPS/nav.xhtml", "OEBPS/chapter-1.xhtml"]);
        assert_eq!((entries[0].1, entries[0].2.as_slice()), (zip::CompressionMethod::Stored, b"application/epub+zip".as_slice()), "mimetype comes first, uncompressed");
        assert!(!names.iter().any(|name| [".ttf", ".otf", ".woff", ".woff2"].iter().any(|font| name.ends_with(font))), "no embedded fonts");
        let part = |name: &str| String::from_utf8(entries.iter().find(|(entry, _, _)| entry == name).unwrap().2.clone()).unwrap();
        let opf = part("OEBPS/content.opf");
        assert!(opf.contains("version=\"3.0\"") && opf.contains("<dc:title>field notes</dc:title>") && opf.contains("properties=\"nav\""), "{opf}");
        assert!(opf.contains("<dc:identifier id=\"book-id\">urn:uuid:"), "{opf}");
        assert!(part("OEBPS/nav.xhtml").contains("<nav epub:type=\"toc\""));
        let chapter = part("OEBPS/chapter-1.xhtml");
        assert!(chapter.contains("<p>Toolbox page 1</p>\n<p>Toolbox page 2</p>\n<p>Toolbox page 3</p>"), "each page's sentence stays its own paragraph, in page order: {chapter}");
        let book = crate::kit::pdf::epub::parse(&std::fs::read(&epub).unwrap(), u64::MAX, ToolError::processing("too big"), 1.).unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!((book.chapters.len(), book.navigation.len(), book.title.as_deref()), (1, 1, Some("field notes")), "a book without headings is one chapter listed by its title");

        let again = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![pdf.clone()], location(&root, "books"))));
        let third = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![pdf.clone()], location(&root, "books"))));
        assert_eq!(again[0].output_paths(), [root.join("books").join("field notes-1.epub")]);
        assert_eq!(third[0].output_paths(), [root.join("books").join("field notes-2.epub")]);
        assert!(again[0].warnings.iter().any(|warning| warning.message == "Saved as field notes-1.epub so the existing field notes.epub was not replaced."), "{:?}", again[0].warnings);
        let first_bytes = std::fs::read(&epub).unwrap();
        assert_eq!(std::fs::read(&again[0].output_paths()[0]).unwrap(), first_bytes, "repeat runs are byte-identical");
        assert_eq!(std::fs::read(&third[0].output_paths()[0]).unwrap(), first_bytes, "repeat runs are byte-identical");

        let beside = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![pdf.clone()], OutputLocation::AlongsideInput)));
        assert_eq!(beside[0].output_paths(), [root.join("field notes.epub")]);
        assert_eq!(std::fs::read(&beside[0].output_paths()[0]).unwrap(), first_bytes);
        assert_eq!(std::fs::read(&pdf).unwrap(), original, "the original PDF is never changed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pdf_to_epub_gives_each_pdf_its_own_outcome() {
        use crate::kit::contracts::{OutcomePointer, SkipCode};
        let root = sandbox("pdf-to-epub-batch");
        let scan = root.join("scan.pdf");
        let text_pdf = root.join("text.pdf");
        let locked = root.join("locked.pdf");
        let damaged = root.join("damaged.pdf");
        let truncated = root.join("truncated.pdf");
        let signed = root.join("signed.pdf");
        scanned_pdf(&scan, &[&["Only pixels here"]]);
        make_pdf(&text_pdf, 2);
        remaining::tests::password_protected_pdf(&locked);
        std::fs::write(&damaged, b"%PDF-1.7 not really").unwrap();
        let whole = std::fs::read(&text_pdf).unwrap();
        std::fs::write(&truncated, &whole[..whole.len() / 3]).unwrap();
        remaining::tests::structured_pdf(&signed, remaining::tests::Structure { sizes: &[(612, 792), (612, 792)], signed: true, ..Default::default() });
        let paths = vec![scan.clone(), text_pdf.clone(), locked.clone(), damaged.clone(), truncated.clone(), signed.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(paths.clone(), location(&root, "books"))));
        let mut written = std::fs::read_dir(root.join("books")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths, "one outcome per PDF, in order");
        let OutcomeState::Skipped { reason } = &outcomes[0].state else { panic!("the scan needs OCR: {:?}", outcomes[0]) };
        assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NeedsOcr, to_epub::NO_SELECTABLE_TEXT));
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-ocr".into() }));
        assert!(outcomes[1].error().is_none(), "the text PDF still converts: {:?}", outcomes[1]);
        let locked_error = outcomes[2].error().unwrap();
        assert_eq!(locked_error.kind, ErrorKind::InvalidInput, "an encrypted PDF is the user's to unlock");
        assert_eq!((locked_error.message.as_str(), locked_error.pointer.clone()), (to_epub::PASSWORD_PROTECTED, Some(OutcomePointer::Tool { tool_id: "lock-unlock".into() })));
        for damaged in &outcomes[3..5] {
            let error = damaged.error().unwrap_or_else(|| panic!("{} must fail: {damaged:?}", damaged.input_path.display()));
            assert_eq!((error.kind.clone(), error.message.as_str(), error.pointer.clone()), (ErrorKind::Processing, remaining::PDF_DAMAGED, None), "{}", damaged.input_path.display());
            assert!(damaged.output_paths().is_empty());
        }
        assert!(outcomes[5].error().is_none(), "the signed PDF converts: {:?}", outcomes[5]);
        assert!(outcomes[5].warnings.is_empty(), "an EPUB has no signature to remove, so nothing is said about one: {:?}", outcomes[5].warnings);
        assert_eq!(written, ["signed.epub", "text.epub"], "only the readable PDFs make books, and nothing partial is left");
        assert_eq!(after, originals);
    }

    /// Converts `offender` beside a good two-page PDF and checks neither original changed.
    fn epub_pair(root: &PathBuf, offender: &PathBuf) -> Vec<JobOutcome> {
        let good = root.join("good.pdf");
        make_pdf(&good, 2);
        let originals = [Original::of(offender), Original::of(&good)];
        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![offender.clone(), good.clone()], location(root, "books"))));
        for original in &originals { original.assert_untouched(); }
        outcomes
    }

    fn written_books(root: &PathBuf) -> Vec<String> {
        let mut names = std::fs::read_dir(root.join("books")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn pdf_to_epub_fails_a_pdf_over_the_recorded_size_alone() {
        let root = sandbox("epub-limit-size");
        let offender = root.join("oversized.pdf");
        std::fs::write(&offender, b"%PDF-1.7\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(&offender).unwrap().set_len(1_000_000_001).unwrap();
        let outcomes = epub_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::FileSize, "1 GB");
        assert_eq!(written_books(&root), ["good.epub"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_epub_fails_a_pdf_over_the_recorded_page_count_alone_and_points_at_split() {
        use crate::kit::contracts::OutcomePointer;
        let root = sandbox("epub-limit-pages");
        let offender = root.join("long.pdf");
        make_pdf(&offender, 5_001);
        let outcomes = epub_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::PageCount, "5,000");
        let error = outcomes[0].error().unwrap();
        assert_eq!(error.message, "5,001 pages is over the limit of 5,000 pages for one PDF. Split it, then convert each part.");
        assert_eq!(error.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-split".into() }));
        assert_eq!(written_books(&root), ["good.epub"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_epub_fails_a_stream_expanding_past_the_recorded_size_alone() {
        let root = sandbox("epub-limit-expansion");
        let offender = root.join("bomb.pdf");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::pdf_with_stream(&crate::kit::common::limits::fixtures::zlib_of_zeros(500_000_001))).unwrap();
        let outcomes = epub_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Decompression, "500 MB");
        assert_eq!(written_books(&root), ["good.epub"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_epub_fails_a_pdf_past_its_time_limit_alone_and_saves_nothing_for_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = sandbox("epub-limit-time");
        let slow = root.join("slow.pdf");
        let good = root.join("good.pdf");
        make_pdf(&slow, 2);
        make_pdf(&good, 2);
        let originals = [Original::of(&slow), Original::of(&good)];
        let request = Arc::new(epub_request(vec![slow.clone(), good.clone()], location(&root, "books")));
        let recorded = crate::kit::common::limits::recorded("pdf_to_epub").unwrap();
        assert_eq!(recorded.max_duration, std::time::Duration::from_secs(5 * 60), "PDF to EPUB records five minutes per PDF");
        let limits = crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(1), ..recorded };
        let (released, finished) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (job_released, job_finished, job_slow) = (Arc::clone(&released), Arc::clone(&finished), slow.clone());
        let outcomes = BatchRunner::run_with_limits(&RunEvents::silent(), "pdf_to_epub", request.paths.clone(), &request.output_location, Some(limits), &request, move |request, path| {
            let is_slow = path == job_slow;
            while is_slow && !job_released.load(Ordering::SeqCst) { std::thread::sleep(std::time::Duration::from_millis(10)); }
            let outcome = to_epub::convert(request, path);
            if is_slow { job_finished.store(true, Ordering::SeqCst); }
            outcome
        });
        released.store(true, Ordering::SeqCst);
        // The stopped job runs on detached; wait for it so a late publish would show.
        let waited = std::time::Instant::now();
        while !finished.load(Ordering::SeqCst) && waited.elapsed() < std::time::Duration::from_secs(30) { std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(finished.load(Ordering::SeqCst), "the stopped conversion finished");
        assert_only_offender_limited(&outcomes, &slow, LimitKind::Time, "1 second");
        assert!(outcomes[0].error().unwrap().message.contains("Nothing was saved"), "{}", outcomes[0].error().unwrap().message);
        assert_eq!(written_books(&root), ["good.epub"], "the stopped conversion's late publish is refused");
        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    fn ranged_epub_request(paths: Vec<PathBuf>, output_location: OutputLocation, range: &str) -> to_epub::PdfToEpubRequest {
        to_epub::PdfToEpubRequest { page_range: Some(range.into()), ..epub_request(paths, output_location) }
    }

    fn epub_chapter(path: &PathBuf) -> String {
        String::from_utf8(epub_entries(path).into_iter().find(|(name, _, _)| name == "OEBPS/chapter-1.xhtml").unwrap().2).unwrap()
    }

    fn epub_detail(outcome: &JobOutcome, label: &str) -> Option<String> {
        outcome.page_details.iter().find(|detail| detail.label == label).map(|detail| detail.value.clone())
    }

    #[test]
    fn pdf_to_epub_converts_only_the_pages_in_range() {
        let root = sandbox("pdf-to-epub-range");
        let pdf = root.join("notes.pdf");
        make_pdf(&pdf, 6);

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), ranged_epub_request(vec![pdf.clone()], location(&root, "books"), " 2-3, 5 ")));
        let chapter = outcomes[0].output_paths().first().map(epub_chapter).unwrap_or_default();
        let all = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(vec![pdf.clone()], location(&root, "all"))));
        let _ = std::fs::remove_dir_all(&root);

        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0]);
        assert_eq!(outcomes[0].detail, "3 pages. No bookmarks or headings, so the contents list the title only.", "only the pages in the range are counted");
        assert_eq!(epub_detail(&outcomes[0], "Pages converted").as_deref(), Some("2-3, 5"));
        assert!(chapter.contains("<p>Toolbox page 2</p>\n<p>Toolbox page 3</p>\n<p>Toolbox page 5</p>"), "{chapter}");
        for left_out in [1, 4, 6] { assert!(!chapter.contains(&format!("Toolbox page {left_out}<")), "page {left_out} is outside the range: {chapter}"); }
        assert!(outcomes[0].warnings.is_empty(), "{:?}", outcomes[0].warnings);
        assert_eq!(epub_detail(&all[0], "Pages converted").as_deref(), Some("1-6"), "without a range every page is converted");
    }

    #[test]
    fn pdf_to_epub_clamps_one_range_to_each_pdf_and_skips_a_pdf_it_leaves_empty() {
        use crate::kit::contracts::SkipCode;
        let root = sandbox("pdf-to-epub-range-batch");
        let long = root.join("long.pdf");
        let short = root.join("short.pdf");
        make_pdf(&long, 5);
        make_pdf(&short, 2);
        let paths = vec![long.clone(), short.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), ranged_epub_request(paths.clone(), location(&root, "books"), "3-")));
        let chapter = outcomes[0].output_paths().first().map(epub_chapter).unwrap_or_default();
        let written = std::fs::read_dir(root.join("books")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0]);
        assert_eq!(epub_detail(&outcomes[0], "Pages converted").as_deref(), Some("3-5"), "an open range ends at this PDF's last page");
        assert!(outcomes[0].detail.starts_with("3 pages. "), "{}", outcomes[0].detail);
        assert!(chapter.contains("Toolbox page 3") && chapter.contains("Toolbox page 5") && !chapter.contains("Toolbox page 2<"), "{chapter}");
        let OutcomeState::Skipped { reason } = &outcomes[1].state else { panic!("the short PDF has no pages in range: {:?}", outcomes[1]) };
        assert_eq!((reason.code, reason.message.as_str()), (SkipCode::RangeEmptyAfterClamping, "No pages in range 3-. This PDF has 2 pages. No EPUB was made."));
        assert_eq!(reason.pointer, None);
        assert!(outcomes[1].output_paths().is_empty());
        assert_eq!(written, vec!["long.epub".to_string()], "the skipped PDF makes no book");
        assert_eq!(after, originals);
    }

    #[test]
    fn pdf_to_epub_skips_an_image_only_pdf_for_ocr_and_lists_image_only_pages_of_a_mixed_one() {
        use crate::kit::contracts::{OutcomePointer, SkipCode, WarningKind};
        let root = sandbox("pdf-to-epub-image-only");
        let scan = root.join("scan.pdf");
        let mixed = root.join("mixed.pdf");
        scanned_pdf(&scan, &[&["Only pixels here"], &["And here"]]);
        pdf_of_pages(&mixed, &[
            "BT /F1 24 Tf 72 720 Td (Toolbox page 1) Tj ET".to_string(),
            drawn_page(2),
            "BT /F1 24 Tf 72 720 Td (Toolbox page 3) Tj ET".to_string(),
            drawn_page(4),
        ]);
        let paths = vec![scan.clone(), mixed.clone()];

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), epub_request(paths.clone(), location(&root, "books"))));
        let chapter = outcomes[1].output_paths().first().map(epub_chapter).unwrap_or_default();
        let written = std::fs::read_dir(root.join("books")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let only_blank = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), ranged_epub_request(vec![mixed.clone()], location(&root, "blank"), "2, 4")));
        let blank_written = root.join("blank").read_dir().map(|entries| entries.count()).unwrap_or(0);
        let _ = std::fs::remove_dir_all(&root);

        let OutcomeState::Skipped { reason } = &outcomes[0].state else { panic!("the scan needs OCR: {:?}", outcomes[0]) };
        assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NeedsOcr, to_epub::NO_SELECTABLE_TEXT));
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-ocr".into() }));
        assert!(outcomes[0].output_paths().is_empty());

        assert!(outcomes[1].error().is_none(), "the mixed PDF converts: {:?}", outcomes[1]);
        assert!(outcomes[1].detail.starts_with("2 pages. "), "only pages with text are converted: {}", outcomes[1].detail);
        assert_eq!(epub_detail(&outcomes[1], "Pages converted").as_deref(), Some("1, 3"));
        let blank = outcomes[1].warnings.iter().find(|warning| matches!(warning.kind, WarningKind::PagesWithoutText { .. })).unwrap_or_else(|| panic!("{:?}", outcomes[1].warnings));
        assert_eq!((&blank.kind, blank.message.as_str()), (&WarningKind::PagesWithoutText { pages: vec![2, 4] }, "Pages 2, 4 have no selectable text. OCR can read them."));
        assert!(chapter.contains("Toolbox page 1") && chapter.contains("Toolbox page 3"), "{chapter}");
        assert_eq!(written, vec!["mixed.epub".to_string()], "the image-only PDF makes no book");

        let OutcomeState::Skipped { reason } = &only_blank[0].state else { panic!("no selected page has text: {:?}", only_blank[0]) };
        assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NeedsOcr, to_epub::NO_SELECTABLE_TEXT));
        assert_eq!(blank_written, 0);
    }

    #[test]
    fn pdf_to_epub_rejects_a_malformed_range_before_running() {
        let root = sandbox("pdf-to-epub-bad-range");
        let first = root.join("first.pdf");
        let second = root.join("second.pdf");
        make_pdf(&first, 3);
        make_pdf(&second, 3);

        let outcomes = tauri::async_runtime::block_on(pdf_to_epub(RunEvents::silent(), ranged_epub_request(vec![first.clone(), second.clone()], location(&root, "books"), "3-1")));
        let written = std::fs::read_dir(root.join("books")).unwrap().count();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.len(), 2);
        for outcome in &outcomes {
            let error = outcome.error().unwrap_or_else(|| panic!("a malformed range fails every PDF: {outcome:?}"));
            assert_eq!(error.message, "\"3-1\" runs backwards. Put the lower page first, for example 1-3.");
            assert!(matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput));
            assert!(outcome.output_paths().is_empty());
        }
        assert_eq!(written, 0, "nothing runs, so nothing is written");
    }

    #[test]
    fn extract_from_pdf_hands_a_scan_to_ocr_while_a_text_pdf_in_the_same_batch_succeeds() {
        if !pdftotext_available() { return; }
        use crate::kit::contracts::{OutcomePointer, SkipCode};
        let root = sandbox("pdf-to-text-needs-ocr");
        let scan = root.join("scan.pdf");
        let text_pdf = root.join("text.pdf");
        scanned_pdf(&scan, &[&["Only pixels here"]]);
        make_pdf(&text_pdf, 2);
        let paths = vec![scan.clone(), text_pdf.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), extract_request(paths.clone(), ExtractMode::Text, None, location(&root, "text"))));
        let written = std::fs::read_dir(root.join("text")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let text = outcomes.get(1).and_then(|outcome| outcome.output_paths().first()).and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        let OutcomeState::Skipped { reason } = &outcomes[0].state else { panic!("the scan needs OCR: {:?}", outcomes[0]) };
        assert_eq!(reason.code, SkipCode::NeedsOcr);
        assert_eq!(reason.message, remaining::NEEDS_OCR_MESSAGE);
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-ocr".into() }));
        assert!(outcomes[0].output_paths().is_empty());
        assert!(outcomes[1].error().is_none(), "the text PDF still runs: {:?}", outcomes[1].error());
        assert!(text.contains("Toolbox page 1") && text.contains("Toolbox page 2"), "{text:?}");
        assert_eq!(written, vec!["text-text.txt".to_string()], "only the text PDF writes a file");
        assert_eq!(after, originals);
    }

    #[cfg(unix)]
    fn fake_ocr_helpers(root: &PathBuf) -> [PathBuf; 3] {
        use std::os::unix::fs::PermissionsExt;
        let renderer = root.join("fake-pdftoppm");
        let engine = root.join("fake-tesseract");
        let tessdata = root.join("eng.traineddata");
        std::fs::write(&renderer, "#!/bin/sh\nfor prefix; do :; done\ntouch \"$prefix.png\"\n").unwrap();
        std::fs::write(&engine, "#!/bin/sh\nprintf 'recognized words\\n'\n").unwrap();
        std::fs::write(&tessdata, b"fake tessdata").unwrap();
        for helper in [&renderer, &engine] { std::fs::set_permissions(helper, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        [renderer, engine, tessdata]
    }

    #[cfg(unix)]
    #[test]
    fn ocr_names_the_missing_engine_renderer_or_english_data_for_every_file() {
        let root = sandbox("ocr-missing");
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let missing = root.join("missing");
        let inputs = vec![root.join("first.pdf"), root.join("second.pdf")];
        for input in &inputs { drawn_pdf(input, 1); }
        let cases = [
            ("TOOLBOX_TESSERACT_PATH", "The text recognition engine is missing. Reinstall Toolbox."),
            ("TOOLBOX_PDFTOPPM_PATH", "The PDF page renderer is missing. Reinstall Toolbox."),
            ("TOOLBOX_TESSDATA_PATH", "The English recognition data is missing. Reinstall Toolbox."),
        ];
        let run = |name: &str| tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(inputs.clone(), location(&root, name)), no_packs()));
        for (variable, message) in cases {
            let env = [("TOOLBOX_PDFTOPPM_PATH", &renderer), ("TOOLBOX_TESSERACT_PATH", &engine), ("TOOLBOX_TESSDATA_PATH", &tessdata)]
                .into_iter()
                .fold(EnvOverride::new(), |env, (key, value)| env.set(key, if key == variable { &missing } else { value }));
            let outcomes = run(variable);
            drop(env);
            assert_eq!(outcomes.len(), 2, "{variable}");
            for outcome in &outcomes {
                let error = outcome.error().unwrap_or_else(|| panic!("{variable}: {} ran without its resource", outcome.input_path.display()));
                assert_eq!(error.kind, ErrorKind::Unavailable, "{variable}");
                assert_eq!(error.message, message, "{variable}");
                assert!(outcome.output_paths().is_empty());
            }
            assert_eq!(std::fs::read_dir(root.join(variable)).unwrap().count(), 0, "{variable} left an output behind");
        }
        let env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let restored = run("restored");
        drop(env);
        let _ = std::fs::remove_dir_all(&root);
        assert!(restored.iter().all(|outcome| outcome.error().is_none()), "the same files run once every resource is back: {restored:?}");
    }

    #[cfg(unix)]
    #[test]
    fn ocr_fails_only_the_locked_file_in_a_batch() {
        let root = sandbox("ocr-locked");
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let first = root.join("first.pdf");
        let locked = root.join("locked.pdf");
        let last = root.join("last.pdf");
        drawn_pdf(&first, 1);
        std::fs::write(&locked, crate::kit::password::tests::pdf(Some(("owner", "user")))).unwrap();
        drawn_pdf(&last, 2);
        let locked_original = std::fs::read(&locked).unwrap();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![first, locked.clone(), last], location(&root, "ocr")), no_packs()));
        let locked_after = std::fs::read(&locked).unwrap();
        let texts = [&outcomes[0], &outcomes[2]].map(|outcome| outcome.output_paths().first().and_then(|path| std::fs::read_to_string(path).ok()));
        let _ = std::fs::remove_dir_all(&root);

        let error = outcomes[1].error().expect("the locked file fails");
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert_eq!(error.message, "It's password-protected. Remove its password in File Security, then run OCR again.");
        assert_eq!(error.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "lock-unlock".into() }));
        assert!(outcomes[1].output_paths().is_empty());
        assert_eq!(texts, [Some("recognized words\n".to_string()), Some("recognized words\n\u{c}recognized words\n".to_string())]);
        assert_eq!(locked_after, locked_original);
    }

    /// Fake OCR helpers that act on markers in the input's name: the renderer tags the
    /// page it renders, and the engine stalls on a STALL page or prints 6 MB for a WORDY
    /// one. A HUGE input renders a page past the rendered-page limit. Every other page
    /// reads "recognized words".
    #[cfg(unix)]
    fn marked_ocr_helpers(root: &PathBuf) -> EnvOverride {
        use std::os::unix::fs::PermissionsExt;
        let renderer = root.join("marked-pdftoppm");
        let engine = root.join("marked-tesseract");
        let tessdata = root.join("eng.traineddata");
        std::fs::write(&renderer, "#!/bin/sh\nfor prefix; do :; done\ncase \"$*\" in\n  *HUGE*) dd if=/dev/zero of=\"$prefix.png\" bs=1 count=0 seek=52428801 2>/dev/null ;;\n  *STALL*) echo STALL > \"$prefix.png\" ;;\n  *WORDY*) echo WORDY > \"$prefix.png\" ;;\n  *) touch \"$prefix.png\" ;;\nesac\n").unwrap();
        std::fs::write(&engine, "#!/bin/sh\nif grep -q STALL \"$1\" 2>/dev/null; then exec sleep 30; fi\nif grep -q WORDY \"$1\" 2>/dev/null; then head -c 6000000 /dev/zero | tr '\\0' a; exit 0; fi\nprintf 'recognized words\\n'\n").unwrap();
        std::fs::write(&tessdata, b"fake tessdata").unwrap();
        for helper in [&renderer, &engine] { std::fs::set_permissions(helper, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata)
    }

    fn names_in(folder: &std::path::Path) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn ocr_writes_next_to_the_original_or_into_the_chosen_folder_and_numbers_a_second_run() {
        let root = sandbox("ocr-destination");
        let _env = marked_ocr_helpers(&root);
        let inputs = root.join("inputs");
        std::fs::create_dir_all(&inputs).unwrap();
        let scan = inputs.join("scan.pdf");
        drawn_pdf(&scan, 1);
        let original = std::fs::read(&scan).unwrap();
        let chosen = root.join("chosen");
        std::fs::create_dir_all(&chosen).unwrap();

        for (location, folder) in [(OutputLocation::AlongsideInput, inputs.clone()), (OutputLocation::CustomFolder(chosen.clone()), chosen.clone())] {
            let first = assert_success("first OCR run", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![scan.clone()], location.clone()), no_packs()));
            let first_text = std::fs::read(&first[0]).unwrap();
            let second = assert_success("second OCR run", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![scan.clone()], location), no_packs()));
            assert_eq!(first, vec![folder.join("scan-ocr.txt")]);
            assert_eq!(second, vec![folder.join("scan-ocr-1.txt")], "a second run gets the next number");
            assert_eq!(std::fs::read(&first[0]).unwrap(), first_text, "the first output is not overwritten");
        }
        assert_eq!(names_in(&inputs), ["scan-ocr-1.txt", "scan-ocr.txt", "scan.pdf"]);
        assert_eq!(names_in(&chosen), ["scan-ocr-1.txt", "scan-ocr.txt"]);
        assert_eq!(std::fs::read(&scan).unwrap(), original);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Runs OCR on the offender beside a good one-page scan, and checks that only the
    /// offender fails, with its limit and recorded value, and that neither original changed.
    #[cfg(unix)]
    fn assert_ocr_limits_only(root: &PathBuf, offender: &PathBuf, limit: LimitKind, recorded_value: &str) {
        let good = root.join("good.pdf");
        if !good.exists() { drawn_pdf(&good, 1); }
        let originals = [Original::of(offender), Original::of(&good)];
        let name = offender.file_stem().unwrap().to_string_lossy().into_owned();
        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![offender.clone(), good], location(root, &name)), no_packs()));
        for original in &originals { original.assert_untouched(); }
        assert_only_offender_limited(&outcomes, offender, limit, recorded_value);
        assert_eq!(std::fs::read_dir(root.join(&name)).unwrap().count(), 1, "{name}: only the good file's text is written");
    }

    #[cfg(unix)]
    #[test]
    fn ocr_holds_each_file_to_its_recorded_limits_alone() {
        let root = sandbox("ocr-limits");
        let _env = marked_ocr_helpers(&root);

        let oversized = root.join("oversized.pdf");
        drawn_pdf(&oversized, 1);
        std::fs::OpenOptions::new().write(true).open(&oversized).unwrap().set_len(100 * 1024 * 1024 + 1).unwrap();
        assert_ocr_limits_only(&root, &oversized, LimitKind::FileSize, "100 MiB");

        let long = root.join("long.pdf");
        make_pdf(&long, 5_001);
        assert_ocr_limits_only(&root, &long, LimitKind::PageCount, "5,000");

        let bomb = root.join("bomb.pdf");
        std::fs::write(&bomb, crate::kit::common::limits::fixtures::pdf_with_stream(&crate::kit::common::limits::fixtures::zlib_of_zeros(500_000_001))).unwrap();
        assert_ocr_limits_only(&root, &bomb, LimitKind::Decompression, "500 MB");

        let poster = root.join("poster.pdf");
        drawn_pdf(&poster, 1);
        let mut document = lopdf::Document::load(&poster).unwrap();
        let page = document.get_pages().values().next().copied().unwrap();
        document.get_dictionary_mut(page).unwrap().set("MediaBox", vec![0.into(), 0.into(), 14400.into(), 14400.into()]);
        document.save(&poster).unwrap();
        assert_ocr_limits_only(&root, &poster, LimitKind::Decompression, "40 million pixel");

        let huge = root.join("HUGE.pdf");
        drawn_pdf(&huge, 1);
        assert_ocr_limits_only(&root, &huge, LimitKind::Decompression, "50 MiB");

        let wordy = root.join("WORDY.pdf");
        drawn_pdf(&wordy, 2);
        assert_ocr_limits_only(&root, &wordy, LimitKind::FileSize, "10 MiB");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_stops_a_stalled_page_or_file_at_its_deadline_and_finishes_the_others() {
        let root = sandbox("ocr-deadlines");
        let _env = marked_ocr_helpers(&root);
        let stalled = root.join("STALL.pdf");
        let good = root.join("good.pdf");
        drawn_pdf(&stalled, 2);
        drawn_pdf(&good, 1);
        let originals = [Original::of(&stalled), Original::of(&good)];
        let run = |name: &str, limits: crate::kit::common::limits::ToolLimits, deadline: crate::kit::common::limits::HelperDeadline| {
            let run = Arc::new(vision::OcrRun { request: ocr_text_request(vec![stalled.clone(), good.clone()], location(&root, name)), packs: no_packs() });
            BatchRunner::run_with_limits(&RunEvents::silent(), "ocr_pdf", run.request.paths.clone(), &run.request.output_location, Some(limits), &run, move |run, path| {
                vision::ocr_pdf_within(run, path, deadline)
            })
        };
        let recorded = crate::kit::common::limits::recorded("ocr_pdf").unwrap();
        let short = crate::kit::common::limits::HelperDeadline { per_file: std::time::Duration::from_secs(1), per_page: std::time::Duration::from_secs(3) };

        let by_page = run("by-page", recorded, short);
        assert_only_offender_limited(&by_page, &stalled, LimitKind::Time, "4 seconds");
        assert_eq!(by_page[0].error().unwrap().message, "Stopped at page 1 of 2: that page took longer than 4 seconds. Nothing was saved.");

        let generous = crate::kit::common::limits::HelperDeadline { per_file: std::time::Duration::from_secs(60), per_page: std::time::Duration::from_secs(60) };
        let by_file = run("by-file", crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(1), ..recorded }, generous);
        assert_only_offender_limited(&by_file, &stalled, LimitKind::Time, "time limit for one file");
        assert_eq!(by_file[0].error().unwrap().message, "Stopped at page 1 of 2: it reached the time limit for one file. Nothing was saved. Split it into smaller PDFs, then try again.");

        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn an_ocr_batch_fails_one_file_skips_one_and_finishes_the_rest_without_touching_originals() {
        let root = sandbox("ocr-mixed");
        let _env = marked_ocr_helpers(&root);
        let first = root.join("first.pdf");
        let broken = root.join("broken.pdf");
        let has_text = root.join("has-text.pdf");
        let photo = root.join("photo.png");
        let last = root.join("last.pdf");
        drawn_pdf(&first, 2);
        std::fs::write(&broken, b"%PDF-1.7\nthis is not a PDF body\n").unwrap();
        make_pdf(&has_text, 1);
        write_png(&photo, 32, 9);
        drawn_pdf(&last, 1);
        let paths = vec![first, broken.clone(), has_text.clone(), photo, last];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "out")), no_packs()));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        assert_eq!(paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>(), originals, "originals stay byte for byte");
        let failed = outcomes.iter().filter(|outcome| outcome.error().is_some()).map(|outcome| &outcome.input_path).collect::<Vec<_>>();
        let skipped = outcomes.iter().filter(|outcome| matches!(outcome.state, crate::kit::contracts::OutcomeState::Skipped { .. })).map(|outcome| &outcome.input_path).collect::<Vec<_>>();
        assert_eq!(failed, [&broken]);
        assert_eq!(skipped, [&has_text]);
        for index in [0, 3, 4] {
            let output = outcomes[index].output_paths().first().unwrap_or_else(|| panic!("{} must succeed: {:?}", paths[index].display(), outcomes[index]));
            assert!(std::fs::read_to_string(output).unwrap().contains("recognized words"));
        }
        assert_eq!(std::fs::read_dir(root.join("out")).unwrap().count(), 3, "only the three good files are written");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_streams_page_progress_for_a_multi_page_file() {
        let root = sandbox("ocr-progress");
        let _env = marked_ocr_helpers(&root);
        let single = root.join("single.pdf");
        let long = root.join("long.pdf");
        drawn_pdf(&single, 1);
        drawn_pdf(&long, 3);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::new(move |event| sink.lock().unwrap().push(event)), ocr_text_request(vec![single, long], location(&root, "out")), no_packs()));
        let _ = std::fs::remove_dir_all(&root);

        assert!(outcomes.iter().all(|outcome| outcome.error().is_none()), "{outcomes:?}");
        let events = events.lock().unwrap();
        let of = |index: usize| events.iter().filter(|event| match *event {
            FileEvent::Started { index: at } | FileEvent::Progress { index: at, .. } | FileEvent::Finished { index: at, .. } => *at == index,
        }).cloned().collect::<Vec<_>>();
        let long_events = of(1);
        assert_eq!(long_events[0], FileEvent::Started { index: 1 });
        assert_eq!(long_events[1..5], (0..=3).map(|completed| FileEvent::Progress { index: 1, completed, total: 3 }).collect::<Vec<_>>());
        assert!(matches!(long_events[5], FileEvent::Finished { index: 1, .. }));
        assert_eq!(long_events.len(), 6);
        assert_eq!(of(0)[1..3], [FileEvent::Progress { index: 0, completed: 0, total: 1 }, FileEvent::Progress { index: 0, completed: 1, total: 1 }]);
    }

    fn searchable_pdf_request(paths: Vec<PathBuf>, output_location: OutputLocation) -> vision::OcrRequest {
        vision::OcrRequest { mode: "searchablePdf".into(), ..ocr_text_request(paths, output_location) }
    }

    /// Gives a PDF the same title in its Info dictionary and in its XMP metadata.
    fn give_title(path: &PathBuf, title: &str) {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut document = Document::load(path).unwrap();
        let xmp = format!(r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#);
        let metadata = document.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, xmp.into_bytes()));
        let info = document.add_object(dictionary! { "Title" => Object::string_literal(title) });
        document.trailer.set("Info", info);
        let catalog = document.trailer.get(b"Root").and_then(Object::as_reference).unwrap();
        document.get_dictionary_mut(catalog).unwrap().set("Metadata", metadata);
        document.save(path).unwrap();
    }

    /// Each page's MediaBox and raw content streams, to compare a copy against its original.
    fn page_boxes_and_streams(path: &PathBuf) -> Vec<(Vec<lopdf::Object>, Vec<Vec<u8>>)> {
        let document = lopdf::Document::load(path).unwrap();
        document.get_pages().values().map(|id| {
            let media_box = document.get_dictionary(*id).unwrap().get(b"MediaBox").unwrap().as_array().unwrap().clone();
            let streams = document.get_page_contents(*id).into_iter().map(|stream| document.get_object(stream).unwrap().as_stream().unwrap().content.clone()).collect();
            (media_box, streams)
        }).collect()
    }

    fn extracted_text(root: &PathBuf, pdf: &PathBuf, folder: &str) -> String {
        let text = assert_success("extract text from the searchable PDF", extract_from_pdf(RunEvents::silent(), extract_request(vec![pdf.clone()], ExtractMode::Text, None, location(root, folder))));
        std::fs::read_to_string(&text[0]).unwrap()
    }

    #[test]
    fn searchable_pdf_keeps_the_scan_and_title_gives_back_its_words_and_repeats_byte_for_byte() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-searchable");
        let input = root.join("scan.pdf");
        scanned_pdf(&input, &[&["Quarterly invoice summary", "Northwind shipping ledger"], &["Second page closing remarks", "Thank you for reading"]]);
        give_title(&input, "Northwind scans");
        let original = std::fs::read(&input).unwrap();
        let folder = location(&root, "ocr");

        let first = assert_success("searchable first run", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], folder.clone()), no_packs()));
        let second = assert_success("searchable second run", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], folder), no_packs()));
        let names = [&first[0], &second[0]].map(|path| path.file_name().unwrap().to_string_lossy().into_owned());
        let (bytes, again) = (std::fs::read(&first[0]).unwrap(), std::fs::read(&second[0]).unwrap());
        let (before, after) = (page_boxes_and_streams(&input), page_boxes_and_streams(&first[0]));
        let text = extracted_text(&root, &first[0], "text");
        let info = crate::kit::pdf::document_info::read(&first[0], None).unwrap();
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(names, ["scan-ocr.pdf".to_string(), "scan-ocr-1.pdf".to_string()], "a second run gets a numbered name instead of overwriting");
        assert!(bytes == again, "the same scan gives the same PDF bytes");
        assert_eq!(input_after, original, "the scan is never changed");
        assert_eq!(after.len(), before.len(), "same page count");
        for (page, ((old_box, old_streams), (new_box, new_streams))) in before.iter().zip(&after).enumerate() {
            assert_eq!(new_box, old_box, "page {} keeps its MediaBox", page + 1);
            assert!(new_streams.windows(old_streams.len()).any(|window| window == old_streams.as_slice()), "page {} keeps its content streams byte for byte", page + 1);
        }
        let found = ["Quarterly", "invoice", "Northwind", "ledger", "Second", "closing", "Thank", "reading"].map(|word| text.find(word));
        assert!(found.iter().all(Option::is_some), "every word comes back: {text:?}");
        assert!(found.windows(2).all(|pair| pair[0] < pair[1]), "words keep page and reading order: {text:?}");
        assert_eq!(info.info.title.as_deref(), Some("Northwind scans"));
        assert_eq!(info.xmp.and_then(|xmp| xmp.values.title).as_deref(), Some("Northwind scans"));
    }

    /// Fake helpers whose engine prints the same TSV word boxes for every page.
    #[cfg(unix)]
    fn word_box_ocr_helpers(root: &PathBuf, words: &[(&str, u32, u32)]) -> EnvOverride {
        word_box_ocr_helpers_on(root, (1700, 2200), words)
    }

    /// Fake helpers whose engine reports a `width` by `height` pixel page with one line of
    /// `words`, each a text, left and width, 300 pixels down and 80 tall.
    #[cfg(unix)]
    fn word_box_ocr_helpers_on(root: &PathBuf, (width, height): (u32, u32), words: &[(&str, u32, u32)]) -> EnvOverride {
        let [renderer, engine, tessdata] = fake_ocr_helpers(root);
        let mut tsv = format!("level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t{width}\t{height}\t-1\t\n4\t1\t1\t1\t1\t0\t200\t300\t1200\t80\t-1\t\n");
        for (index, (word, left, width)) in words.iter().enumerate() {
            tsv.push_str(&format!("5\t1\t1\t1\t1\t{}\t{left}\t300\t{width}\t80\t95.0\t{word}\n", index + 1));
        }
        std::fs::write(&engine, format!("#!/bin/sh\ncat <<'TSV'\n{tsv}TSV\n")).unwrap();
        EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata)
    }

    #[cfg(unix)]
    #[test]
    fn searchable_pdf_fails_only_the_file_whose_output_fails_its_check_while_a_rotated_page_succeeds() {
        let root = sandbox("ocr-searchable-batch");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let [first, broken, rotated, last] = ["first", "broken", "rotated", "last"].map(|name| root.join(format!("{name}.pdf")));
        drawn_pdf(&first, 1);
        drawn_pdf(&broken, 1);
        drawn_pdf(&rotated, 1);
        drawn_pdf(&last, 2);
        let mut turned = lopdf::Document::load(&rotated).unwrap();
        let page = *turned.get_pages().get(&1).unwrap();
        turned.get_dictionary_mut(page).unwrap().set("Rotate", 90);
        turned.save(&rotated).unwrap();
        let paths = vec![first.clone(), broken.clone(), rotated.clone(), last.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        *vision::BREAK_SEARCHABLE_OUTPUT_FOR.lock().unwrap() = Some(broken.clone());
        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(paths.clone(), location(&root, "ocr")), no_packs()));
        *vision::BREAK_SEARCHABLE_OUTPUT_FOR.lock().unwrap() = None;
        let mut written = std::fs::read_dir(root.join("ocr")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        let texts = [&outcomes[0], &outcomes[2], &outcomes[3]].map(|outcome| outcome.output_paths().first().map(|pdf| extracted_text(&root, pdf, "text").split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default());
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        for index in [0, 2, 3] { assert!(outcomes[index].error().is_none(), "{} still runs: {:?}", paths[index].display(), outcomes[index].error()); }
        let broken_error = outcomes[1].error().expect("an output that fails its check fails its row");
        assert_eq!(broken_error.kind, ErrorKind::Processing);
        assert!(broken_error.message.starts_with("The searchable PDF didn't pass its check, so it wasn't saved: it could not be reopened"), "{}", broken_error.message);
        assert!(outcomes[1].output_paths().is_empty());
        assert_eq!(written, vec!["first-ocr.pdf".to_string(), "last-ocr.pdf".to_string(), "rotated-ocr.pdf".to_string()], "nothing is left behind for the failed file");
        assert_eq!(texts[0], "Searchable words", "the drawn page gains only the new text layer");
        assert_eq!(texts[1], "Searchable words", "a rotated page gets its text layer too");
        assert_eq!(texts[2].matches("Searchable words").count(), 2, "both pages get a text layer: {:?}", texts[2]);
        assert_eq!(after, originals);
    }

    #[cfg(unix)]
    #[test]
    fn searchable_pdf_round_trips_non_latin_words_through_the_embedded_font() {
        let root = sandbox("ocr-searchable-unicode");
        let _env = word_box_ocr_helpers(&root, &[("Привет", 200, 420), ("κόσμε", 700, 380), ("café", 1150, 300)]);
        let input = root.join("letter.pdf");
        drawn_pdf(&input, 1);

        let output = assert_success("searchable non-Latin", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "ocr")), no_packs()));
        let text = extracted_text(&root, &output[0], "text");
        let _ = std::fs::remove_dir_all(&root);

        assert!(text.split_whitespace().collect::<Vec<_>>().join(" ").contains("Привет κόσμε café"), "{text:?}");
    }

    /// A baseline JPEG of `image`, with an EXIF orientation tag after its JFIF header
    /// when `orientation` is given.
    fn jpeg_of(image: &image::DynamicImage, orientation: Option<u16>) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95).encode_image(image).unwrap();
        if let Some(orientation) = orientation {
            let payload = [b"Exif\0\0".as_slice(), &crate::kit::images::metadata::fixtures::exif(Some(orientation), false)].concat();
            let mut segment = vec![0xFF, 0xE1];
            segment.extend(((payload.len() + 2) as u16).to_be_bytes());
            segment.extend(payload);
            let after_jfif = 4 + u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
            bytes.splice(after_jfif..after_jfif, segment);
        }
        bytes
    }

    /// The image a one-page PDF draws, with its decoded samples, and the page's MediaBox.
    fn drawn_image(path: &PathBuf) -> (lopdf::Dictionary, Vec<u8>, Vec<u8>, Vec<f32>) { drawn_image_on(path, 1) }

    /// The /Im0 image a page draws: its dictionary, raw and decoded samples, and the page's MediaBox.
    fn drawn_image_on(path: &PathBuf, number: u32) -> (lopdf::Dictionary, Vec<u8>, Vec<u8>, Vec<f32>) {
        let document = lopdf::Document::load(path).unwrap();
        let page = *document.get_pages().get(&number).unwrap();
        let page = document.get_dictionary(page).unwrap();
        let media_box = page.get(b"MediaBox").unwrap().as_array().unwrap().iter().map(|value| match value {
            lopdf::Object::Integer(value) => *value as f32,
            value => value.as_float().unwrap(),
        }).collect();
        let resources = page.get(b"Resources").and_then(lopdf::Object::as_dict).unwrap();
        let image = resources.get(b"XObject").and_then(lopdf::Object::as_dict).unwrap().get(b"Im0").and_then(lopdf::Object::as_reference).unwrap();
        let stream = document.get_object(image).unwrap().as_stream().unwrap();
        let samples = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
        (stream.dict.clone(), stream.content.clone(), samples, media_box)
    }

    #[test]
    fn ocr_reads_png_and_jpeg_scans_and_keeps_their_pixels_in_the_searchable_pdf() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-images");
        let (raster, _) = scanned_page(&["Quarterly invoice summary", "Northwind shipping ledger"]);
        let png = root.join("page.png");
        let jpeg = root.join("photo.jpg");
        raster.save(&png).unwrap();
        std::fs::write(&jpeg, jpeg_of(&image::DynamicImage::ImageLuma8(raster.clone()), None)).unwrap();
        let paths = vec![png.clone(), jpeg.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let texts = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "text")), no_packs()));
        let pdfs = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(paths.clone(), location(&root, "pdf")), no_packs()));
        let names = texts.iter().chain(&pdfs).map(|outcome| outcome.output_paths().first().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).unwrap_or_default()).collect::<Vec<_>>();
        let words = texts.iter().map(|outcome| std::fs::read_to_string(&outcome.output_paths()[0]).unwrap()).collect::<Vec<_>>();
        let (png_page, jpeg_page) = (drawn_image(&pdfs[0].output_paths()[0]), drawn_image(&pdfs[1].output_paths()[0]));
        let searchable = pdfs.iter().map(|outcome| extracted_text(&root, &outcome.output_paths()[0], "extracted")).collect::<Vec<_>>();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        for outcome in texts.iter().chain(&pdfs) { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        assert_eq!(names, ["page-ocr.txt", "photo-ocr.txt", "page-ocr.pdf", "photo-ocr.pdf"]);
        assert_eq!(texts[0].detail, "1 page recognized. English.");
        for text in words.iter().chain(&searchable) {
            for word in ["Quarterly", "invoice", "Northwind", "ledger"] { assert!(text.contains(word), "{word} is missing from {text:?}"); }
        }
        let (dictionary, _, samples, media_box) = png_page;
        assert_eq!(dictionary.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode", "a PNG is stored losslessly");
        assert_eq!(dictionary.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceGray");
        assert!(samples == raster.as_raw().as_slice(), "the PNG's pixels are kept exactly");
        assert_eq!(media_box, [0., 0., 1275., 1650.]);
        let (dictionary, content, _, media_box) = jpeg_page;
        assert_eq!(dictionary.get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode", "a JPEG is embedded as it is");
        assert!(content == originals[1], "the JPEG's bytes are kept exactly");
        assert_eq!(media_box, [0., 0., 1275., 1650.]);
        assert_eq!(after, originals, "originals are never changed");
    }

    #[test]
    fn ocr_reads_a_jpeg_the_way_its_orientation_tag_shows_it() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-image-orientation");
        let (raster, _) = scanned_page(&["Quarterly invoice summary", "Northwind shipping ledger"]);
        // Orientation 6 shows the stored pixels turned a quarter clockwise, so store them turned back.
        let stored = image::DynamicImage::ImageLuma8(image::imageops::rotate270(&raster));
        let input = root.join("sideways.jpg");
        std::fs::write(&input, jpeg_of(&stored, Some(6))).unwrap();
        let original = std::fs::read(&input).unwrap();

        let text = assert_success("ocr sideways text", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![input.clone()], location(&root, "text")), no_packs()));
        let pdf = assert_success("ocr sideways pdf", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "pdf")), no_packs()));
        let text = std::fs::read_to_string(&text[0]).unwrap();
        let (dictionary, content, _, media_box) = drawn_image(&pdf[0]);
        let searchable = extracted_text(&root, &pdf[0], "extracted");
        let after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        for words in [&text, &searchable] {
            for word in ["Quarterly", "invoice", "Northwind", "ledger"] { assert!(words.contains(word), "{word} is missing from {words:?}"); }
        }
        assert!(text.find("Quarterly") < text.find("Northwind"), "lines read top to bottom: {text:?}");
        assert_eq!(dictionary.get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode");
        assert!(content == original, "the JPEG is embedded as it is, tag included");
        assert_eq!(media_box, [0., 0., 1275., 1650.], "the page is the upright size");
        assert_eq!(after, original);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_holds_each_image_to_the_pixel_and_decompression_limits_on_its_own() {
        use crate::kit::common::limits::fixtures::png_header;
        let root = sandbox("ocr-image-limits");
        let [_, engine, tessdata] = fake_ocr_helpers(&root);
        // An image needs no page renderer, so a missing one fails nothing here.
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", root.join("missing")).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let [first, many_pixels, huge, last] = ["first", "many-pixels", "huge", "last"].map(|name| root.join(format!("{name}.png")));
        write_png(&first, 32, 10);
        std::fs::write(&many_pixels, png_header(8000, 6000)).unwrap();
        std::fs::write(&huge, png_header(20000, 20000)).unwrap();
        write_png(&last, 32, 20);
        let paths = vec![first, many_pixels, huge, last];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "ocr")), no_packs()));
        let mut written = std::fs::read_dir(root.join("ocr")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        for index in [0, 3] { assert!(outcomes[index].error().is_none(), "{} still runs: {:?}", paths[index].display(), outcomes[index].error()); }
        let pixels = outcomes[1].error().expect("an image over the pixel limit fails");
        assert_eq!(pixels.kind, ErrorKind::LimitExceeded { limit: LimitKind::Decompression });
        assert_eq!(pixels.message, "This image has more than 40 million pixels, which is over the OCR limit. Use a smaller image and try again.");
        let decompressed = outcomes[2].error().expect("an image over the decompression limit fails");
        assert_eq!(decompressed.kind, ErrorKind::LimitExceeded { limit: LimitKind::Decompression });
        assert!(outcomes[1].output_paths().is_empty() && outcomes[2].output_paths().is_empty());
        assert_eq!(written, ["first-ocr.txt", "last-ocr.txt"]);
        assert_eq!(after, originals);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_gives_one_output_per_file_in_a_batch_of_pdfs_and_every_image_type() {
        let root = sandbox("ocr-image-batch");
        let scan = root.join("scan.pdf");
        let png = root.join("page.png");
        let jpeg = root.join("photo.jpg");
        let webp = root.join("screen.webp");
        let heic = root.join("phone.heic");
        drawn_pdf(&scan, 1);
        write_png(&png, 64, 30);
        let colour = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, 90])));
        std::fs::write(&jpeg, jpeg_of(&colour, None)).unwrap();
        colour.save(&webp).unwrap();
        std::fs::write(&heic, heif::encode(&colour).unwrap()).unwrap();
        let paths = vec![scan, png, jpeg.clone(), webp, heic];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);

        let pdfs = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(paths.clone(), location(&root, "pdf")), no_packs()));
        drop(env);
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let texts = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "text")), no_packs()));
        drop(env);
        let pdf_names = pdfs.iter().map(|outcome| outcome.output_paths().iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()).collect::<Vec<_>>();
        let text_contents = texts.iter().map(|outcome| outcome.output_paths().iter().map(|path| std::fs::read_to_string(path).unwrap()).collect::<Vec<_>>()).collect::<Vec<_>>();
        let searchable = pdfs.iter().map(|outcome| outcome.output_paths().first().map(|pdf| extracted_text(&root, pdf, "extracted").split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()).collect::<Vec<_>>();
        let images = pdfs[1..].iter().map(|outcome| drawn_image(&outcome.output_paths()[0]).0).collect::<Vec<_>>();
        let jpeg_content = drawn_image(&pdfs[2].output_paths()[0]).1;
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        for outcome in pdfs.iter().chain(&texts) { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        assert_eq!(pdf_names, [["scan-ocr.pdf"], ["page-ocr.pdf"], ["photo-ocr.pdf"], ["screen-ocr.pdf"], ["phone-ocr.pdf"]], "one output per input");
        assert_eq!(text_contents, vec![vec!["recognized words\n".to_string()]; 5]);
        assert!(searchable.iter().all(|text| text == "Searchable words"), "{searchable:?}");
        assert!(images[0].get(b"SMask").is_ok(), "the PNG's transparency is kept as a soft mask");
        assert_eq!(images[1].get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode");
        assert!(jpeg_content == originals[2], "the JPEG is embedded as it is");
        for image in [&images[2], &images[3]] {
            assert_eq!(image.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode", "WebP and HEIC are stored losslessly");
            assert_eq!(image.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceRGB");
        }
        assert_eq!(after, originals, "originals are never changed");
    }

    #[cfg(unix)]
    #[test]
    fn ocr_notes_a_high_bit_depth_image_saved_as_8_bit_and_skips_an_image_a_range_leaves_empty() {
        use crate::kit::contracts::WarningKind;
        let root = sandbox("ocr-image-precision");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let deep = root.join("deep.png");
        let plain = root.join("plain.png");
        image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(64, 48, |x, y| image::Rgb([x as u16 * 1000, y as u16 * 1300, 40000]))).save(&deep).unwrap();
        write_png(&plain, 64, 40);
        let deep_tiff = root.join("deep-scan.tiff");
        write_tiff(&deep_tiff, &[image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(64, 48, |x, y| image::Rgb([x as u16 * 1000, y as u16 * 1300, 40000])))]);
        let paths = vec![deep.clone(), plain.clone(), deep_tiff.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(paths.clone(), location(&root, "pdf")), no_packs()));
        let ranged = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), vision::OcrRequest { page_range: Some("2-".into()), ..searchable_pdf_request(vec![plain.clone()], location(&root, "ranged")) }, no_packs()));
        let (deep_image, _, samples, _) = drawn_image(&outcomes[0].output_paths()[0]);
        let ranged_written = std::fs::read_dir(root.join("ranged")).unwrap().count();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        for outcome in &outcomes { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        assert_eq!(outcomes[0].warnings.len(), 1, "{:?}", outcomes[0].warnings);
        assert_eq!(outcomes[0].warnings[0].kind, WarningKind::PrecisionReduced);
        assert_eq!(outcomes[0].warnings[0].message, "Saved as 8-bit colour, because the image is 16-bit.");
        assert_eq!(outcomes[0].detail, "1 page recognized. English.");
        assert!(outcomes[1].warnings.is_empty(), "an 8-bit image needs no note");
        assert_eq!(outcomes[2].warnings.iter().map(|warning| (warning.kind.clone(), warning.message.as_str())).collect::<Vec<_>>(), [(WarningKind::PrecisionReduced, "Saved as 8-bit colour, because the image is 16-bit.")], "a 16-bit TIFF page gets the same note");
        assert_eq!(deep_image.get(b"BitsPerComponent").unwrap().as_i64().unwrap(), 8);
        assert_eq!(samples.len(), 64 * 48 * 3);
        let OutcomeState::Skipped { reason } = &ranged[0].state else { panic!("a range past its one page skips the image: {:?}", ranged[0]) };
        assert_eq!(reason.message, "No pages left in 2-. It has 1 page, so nothing was made.");
        assert_eq!(ranged_written, 0);
        assert_eq!(after, originals);
    }

    /// A Group 4 fax TIFF of `raster`, inked where a pixel is darker than mid gray.
    /// Returns the file's bytes and the black and white pixels it holds.
    fn group_four_tiff(raster: &image::GrayImage) -> (Vec<u8>, Vec<u8>) {
        use fax::{encoder::Encoder, Color, VecWriter};
        let (width, height) = raster.dimensions();
        let mut encoder = Encoder::new(VecWriter::new());
        for y in 0..height {
            encoder.encode_line((0..width).map(|x| if raster.get_pixel(x, y)[0] < 128 { Color::Black } else { Color::White }), width as u16).unwrap();
        }
        let bilevel = raster.pixels().map(|pixel| if pixel[0] < 128 { 0 } else { 255 }).collect();
        (fax::tiff::wrap(&encoder.finish().unwrap().finish(), width, height), bilevel)
    }

    /// A one-page TIFF holding a JPEG of `image` as its one strip (compression 7, YCbCr).
    fn jpeg_tiff(image: &image::RgbImage) -> Vec<u8> {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(image).unwrap();
        raw_tiff(&[(image.width(), image.height(), vec![(258, vec![8, 8, 8]), (259, vec![7]), (262, vec![6]), (277, vec![3]), (530, vec![1, 1])], jpeg)])
    }

    #[test]
    fn ocr_reads_a_multi_page_tiff_frame_by_frame_into_text_and_one_searchable_page_per_frame() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-tiff-pages");
        let frames: [&[&str]; 3] = [&["Quarterly invoice summary"], &["Northwind shipping ledger"], &["Closing remarks attached"]];
        let rasters = frames.map(|lines| scanned_page(lines).0);
        let colour = image::DynamicImage::ImageLuma8(rasters[1].clone()).to_rgb8();
        let input = root.join("flatbed-scan.tiff");
        write_tiff(&input, &[image::DynamicImage::ImageLuma8(rasters[0].clone()), image::DynamicImage::ImageRgb8(colour.clone()), image::DynamicImage::ImageLuma8(rasters[2].clone())]);
        let original = std::fs::read(&input).unwrap();

        let text = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![input.clone()], location(&root, "text")), no_packs()));
        let pdf = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "pdf")), no_packs()));
        for outcome in text.iter().chain(&pdf) { assert!(outcome.error().is_none(), "{:?}", outcome.error()); }
        let words = std::fs::read_to_string(&text[0].output_paths()[0]).unwrap();
        let output = pdf[0].output_paths()[0].clone();
        let page_count = lopdf::Document::load(&output).unwrap().get_pages().len();
        let pages = (1..=3).map(|number| drawn_image_on(&output, number)).collect::<Vec<_>>();
        let searchable = extracted_text(&root, &output, "extracted");
        let after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(text[0].output_paths()[0].file_name().unwrap(), "flatbed-scan-ocr.txt");
        assert_eq!(output.file_name().unwrap(), "flatbed-scan-ocr.pdf");
        assert_eq!(text[0].detail, "3 TIFF pages recognized.");
        assert_eq!(pdf[0].detail, "3 TIFF pages recognized, saved as one 3-page PDF.");
        let parts = words.split('\u{c}').collect::<Vec<_>>();
        assert_eq!(parts.len(), 3, "a form feed separates each frame: {words:?}");
        let expected = [["Quarterly", "invoice"], ["Northwind", "ledger"], ["Closing", "remarks"]];
        for (index, part) in parts.iter().enumerate() {
            for (other, frame_words) in expected.iter().enumerate() {
                for word in frame_words { assert_eq!(part.contains(word), index == other, "frame {} and {word}: {part:?}", index + 1); }
            }
        }
        assert_eq!(page_count, 3, "one PDF page per frame");
        for (index, (dictionary, _, samples, media_box)) in pages.iter().enumerate() {
            assert_eq!(dictionary.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode", "frame {} is stored losslessly", index + 1);
            assert_eq!(media_box, &[0., 0., 1275., 1650.]);
            let frame: &[u8] = if index == 1 { colour.as_raw() } else { rasters[index].as_raw() };
            assert!(samples == frame, "frame {}'s pixels are kept exactly", index + 1);
        }
        assert_eq!(pages[1].0.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceRGB");
        let found = ["Quarterly", "Northwind", "Closing"].map(|word| searchable.find(word));
        assert!(found.iter().all(Option::is_some) && found.windows(2).all(|pair| pair[0] < pair[1]), "the searchable PDF keeps frame order: {searchable:?}");
        assert_eq!(after, original, "the TIFF is never changed");
    }

    #[test]
    fn ocr_recognises_group_four_fax_and_jpeg_compressed_tiff_scans() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-tiff-compressions");
        let (raster, _) = scanned_page(&["Quarterly invoice summary", "Northwind shipping ledger"]);
        let (fax_bytes, bilevel) = group_four_tiff(&raster);
        let fax = root.join("fax.tif");
        let photo = root.join("photo.tif");
        std::fs::write(&fax, fax_bytes).unwrap();
        std::fs::write(&photo, jpeg_tiff(&image::DynamicImage::ImageLuma8(raster.clone()).to_rgb8())).unwrap();
        let paths = vec![fax.clone(), photo.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let texts = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "text")), no_packs()));
        let pdfs = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(paths.clone(), location(&root, "pdf")), no_packs()));
        for outcome in texts.iter().chain(&pdfs) { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        let words = texts.iter().map(|outcome| std::fs::read_to_string(&outcome.output_paths()[0]).unwrap()).collect::<Vec<_>>();
        let searchable = pdfs.iter().map(|outcome| extracted_text(&root, &outcome.output_paths()[0], "extracted")).collect::<Vec<_>>();
        let (fax_image, _, fax_samples, _) = drawn_image(&pdfs[0].output_paths()[0]);
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(texts.iter().map(|outcome| outcome.detail.as_str()).collect::<Vec<_>>(), ["1 TIFF page recognized.", "1 TIFF page recognized."]);
        for text in words.iter().chain(&searchable) {
            for word in ["Quarterly", "invoice", "Northwind", "ledger"] { assert!(text.contains(word), "{word} is missing from {text:?}"); }
        }
        assert_eq!(fax_image.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceGray");
        assert!(fax_samples == bilevel, "the fax page keeps every black and white pixel");
        assert_eq!(after, originals, "originals are never changed");
    }

    #[cfg(unix)]
    #[test]
    fn ocr_keeps_group_three_fax_tiff_pages_pixel_for_pixel_in_the_searchable_pdf() {
        const WHITE: [&str; 9] = ["00110101", "000111", "0111", "1000", "1011", "1100", "1110", "1111", "10011"];
        const BLACK: [&str; 9] = ["0000110111", "010", "11", "10", "011", "0011", "0010", "00011", "000101"];
        let root = sandbox("ocr-tiff-g3");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let rows: [&[usize]; 5] = [&[8], &[2, 3, 3], &[0, 8], &[1, 1, 1, 1, 1, 1, 1, 1], &[5, 2, 1]];
        let mut bits = String::new();
        let mut white = Vec::new();
        for runs in rows {
            bits.push_str("000000000001");
            for (index, run) in runs.iter().enumerate() {
                bits.push_str(if index % 2 == 0 { WHITE[*run] } else { BLACK[*run] });
                white.extend(std::iter::repeat_n(index % 2 == 0, *run));
            }
        }
        while bits.len() % 8 != 0 { bits.push('0'); }
        let data = bits.as_bytes().chunks(8).map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 2).unwrap()).collect::<Vec<_>>();
        let page = |photometric: u32, fill_order: u32, strip: Vec<u8>| -> RawTiffPage {
            (8, rows.len() as u32, vec![(258, vec![1]), (259, vec![3]), (262, vec![photometric]), (266, vec![fill_order]), (277, vec![1]), (292, vec![0])], strip)
        };
        let input = root.join("fax.tiff");
        std::fs::write(&input, raw_tiff(&[page(0, 1, data.clone()), page(1, 2, data.iter().map(|byte| byte.reverse_bits()).collect())])).unwrap();
        let original = std::fs::read(&input).unwrap();

        let output = assert_success("ocr group 3 fax", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "pdf")), no_packs()));
        let pages = [1, 2].map(|number| drawn_image_on(&output[0], number).2);
        let searchable = extracted_text(&root, &output[0], "extracted").split_whitespace().collect::<Vec<_>>().join(" ");
        let after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(pages[0], white.iter().map(|white| if *white { 255 } else { 0 }).collect::<Vec<u8>>(), "WhiteIsZero Group 3 runs keep their pixels");
        assert_eq!(pages[1], white.iter().map(|white| if *white { 0 } else { 255 }).collect::<Vec<u8>>(), "BlackIsZero and reversed bit order are honoured");
        assert_eq!(searchable, "Searchable words Searchable words");
        assert_eq!(after, original);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_applies_the_page_range_to_tiff_frames_in_order_and_skips_a_tiff_it_leaves_empty() {
        let root = sandbox("ocr-tiff-range");
        let input = root.join("flatbed-scan.tiff");
        // Each frame is a different width, so the PDF shows which frames it holds.
        std::fs::write(&input, raw_tiff(&[10, 20, 30].map(|width| gray_tiff_page(width, 4, 1, vec![200; width as usize * 4])))).unwrap();
        let original = std::fs::read(&input).unwrap();
        let ranged = |range: &str, request: vision::OcrRequest| tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), vision::OcrRequest { page_range: Some(range.into()), ..request }, no_packs()));

        let env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let pdf = ranged("2-", searchable_pdf_request(vec![input.clone()], location(&root, "pdf")));
        drop(env);
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let text = ranged("3, 2", ocr_text_request(vec![input.clone()], location(&root, "text")));
        let clamped = ranged("1, 9", ocr_text_request(vec![input.clone()], location(&root, "clamped")));
        let skipped = ranged("4-", ocr_text_request(vec![input.clone()], location(&root, "skipped")));
        for outcome in pdf.iter().chain(&text).chain(&clamped) { assert!(outcome.error().is_none(), "{:?}", outcome.error()); }
        let pdf_output = pdf[0].output_paths()[0].clone();
        let page_widths = lopdf::Document::load(&pdf_output).unwrap().get_pages().len();
        let widths = (1..=2).map(|number| drawn_image_on(&pdf_output, number).3[2]).collect::<Vec<_>>();
        let words = std::fs::read_to_string(&text[0].output_paths()[0]).unwrap();
        let clamped_words = std::fs::read_to_string(&clamped[0].output_paths()[0]).unwrap();
        let skipped_written = std::fs::read_dir(root.join("skipped")).map(|entries| entries.count()).unwrap_or(0);
        let after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(page_widths, 2);
        assert_eq!(widths, [20., 30.], "frames 2 and 3, in document order");
        assert_eq!(pdf[0].detail, "TIFF pages 2 and 3 recognized, saved as one 2-page PDF.");
        assert_eq!(words, "recognized words\n\u{c}recognized words\n");
        assert_eq!(text[0].detail, "TIFF pages 2 and 3 recognized.");
        assert_eq!(clamped_words, "recognized words\n", "a range past the TIFF's end is clamped to its pages");
        assert_eq!(clamped[0].detail, "TIFF page 1 recognized.");
        let OutcomeState::Skipped { reason } = &skipped[0].state else { panic!("a range past every frame skips the TIFF: {:?}", skipped[0]) };
        assert_eq!(reason.message, "No pages left in 4-. It has 3 pages, so nothing was made.");
        assert_eq!(skipped_written, 0);
        assert_eq!(after, original);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_holds_each_tiff_page_and_all_its_pages_together_to_the_pixel_limits_on_their_own() {
        let root = sandbox("ocr-tiff-limits");
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let [first, big_page, many_pages, last] = ["first.tiff", "big-page.tiff", "many-pages.tif", "last.png"].map(|name| root.join(name));
        let small = || gray_tiff_page(8, 4, 1, vec![200; 32]);
        std::fs::write(&first, raw_tiff(&[small(), small()])).unwrap();
        // Only the headers are read before the limits apply, so the strips can be short.
        std::fs::write(&big_page, raw_tiff(&[small(), gray_tiff_page(8000, 6000, 1, vec![0; 16])])).unwrap();
        std::fs::write(&many_pages, raw_tiff(&[(); 4].map(|_| gray_tiff_page(6000, 6000, 1, vec![0; 16])))).unwrap();
        write_png(&last, 32, 20);
        let paths = vec![first, big_page, many_pages, last];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(paths.clone(), location(&root, "ocr")), no_packs()));
        let mut written = std::fs::read_dir(root.join("ocr")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        written.sort();
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        for index in [0, 3] { assert!(outcomes[index].error().is_none(), "{} still runs: {:?}", paths[index].display(), outcomes[index].error()); }
        let page = outcomes[1].error().expect("a TIFF page over the pixel limit fails its file");
        assert_eq!(page.kind, ErrorKind::LimitExceeded { limit: LimitKind::Decompression });
        assert_eq!(page.message, "TIFF page 2 has more than 40 million pixels, which is over the OCR limit. Use a smaller image and try again.");
        let total = outcomes[2].error().expect("TIFF pages over the total pixel limit fail their file");
        assert_eq!(total.kind, ErrorKind::LimitExceeded { limit: LimitKind::Decompression });
        assert_eq!(total.message, "The TIFF pages in scope have more than 120 million pixels together, which is over the OCR limit. Choose a page range or split the TIFF, then try again.");
        assert_eq!(written, ["first-ocr.txt", "last-ocr.txt"]);
        assert_eq!(after, originals);
    }

    /// Turns each page of a `scanned_pdf` so it is shown with /Rotate `rotation` yet still
    /// reads upright, then crops it to the rectangle `[left, top, width, height]`, in
    /// fractions of the displayed page. Returns the crop's displayed top left in points.
    fn turn_and_crop_scan(path: &PathBuf, rotation: i64, [left, top, width, height]: [f32; 4]) -> (f32, f32) {
        let mut document = lopdf::Document::load(path).unwrap();
        let (media, placement) = match rotation {
            0 => ([0., 0., 612., 792.], "612 0 0 792 0 0"),
            90 => ([0., 0., 792., 612.], "0 612 -792 0 792 0"),
            180 => ([0., 0., 612., 792.], "-612 0 0 -792 612 792"),
            270 => ([0., 0., 792., 612.], "0 -612 792 0 0 612"),
            rotation => panic!("no fixture for a rotation of {rotation}"),
        };
        let crop = crate::kit::pdf::editor::crop_box_within(media, rotation, 1., 0, &CropSpec::Rectangle { left, top, width, height }).unwrap();
        for page in document.get_pages().into_values() {
            let content = document.get_page_contents(page)[0];
            document.get_object_mut(content).unwrap().as_stream_mut().unwrap().set_plain_content(format!("q {placement} cm /Scan Do Q").into_bytes());
            let dictionary = document.get_dictionary_mut(page).unwrap();
            dictionary.set("MediaBox", media.iter().map(|value| lopdf::Object::Real(*value)).collect::<Vec<_>>());
            dictionary.set("CropBox", crop.iter().map(|value| lopdf::Object::Real(*value)).collect::<Vec<_>>());
            dictionary.set("Rotate", rotation);
        }
        document.save(path).unwrap();
        (left * 612., top * 792.)
    }

    /// Page 1's words and where a reader selects them on the page as shown, turned and
    /// cropped: left, top, right and bottom in points from the displayed top left.
    fn displayed_word_boxes(pdf: &PathBuf) -> Vec<(String, [f32; 4])> {
        let reader = crate::kit::resources::resolve_helper(&crate::kit::resources::PDF_TEXT_EXTRACTOR).expect("pdftotext");
        let output = std::process::Command::new(reader).args(["-bbox", "-cropbox", "-f", "1", "-l", "1"]).arg(pdf).arg("-").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().split("<word ").skip(1).map(|word| {
            let number = |name: &str| word.split(&format!("{name}=\"")).nth(1).and_then(|rest| rest.split('"').next()).unwrap().parse::<f32>().unwrap();
            let text = word.split('>').nth(1).and_then(|rest| rest.split('<').next()).unwrap().to_string();
            (text, [number("xMin"), number("yMin"), number("xMax"), number("yMax")])
        }).collect()
    }

    #[cfg(unix)]
    #[test]
    fn searchable_pdf_places_each_word_where_it_shows_on_rotated_and_cropped_pages() {
        let root = sandbox("ocr-searchable-turned");
        // The crop shows 459 by 594 points; the engine reports a picture twice that size.
        let crop = [0.125, 0.125, 0.75, 0.75];
        let words = [("Northwind", 100, 300), ("ledger", 500, 200)];
        let _env = word_box_ocr_helpers_on(&root, (918, 1188), &words);

        for rotation in [0, 90, 180, 270] {
            let input = root.join(format!("turned-{rotation}.pdf"));
            scanned_pdf(&input, &[&[]]);
            turn_and_crop_scan(&input, rotation, crop);
            let original = std::fs::read(&input).unwrap();
            let output = assert_success("searchable turned page", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "ocr")), no_packs()));
            let found = displayed_word_boxes(&output[0]);

            assert_eq!(found.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["Northwind", "ledger"], "rotation {rotation}");
            // Each word box is 300 to 380 pixels down the picture, so 150 to 190 points.
            for ((_, left, width), (text, actual)) in words.iter().zip(&found) {
                let drawn = [*left as f32 / 2., 150., (left + width) as f32 / 2., 190.];
                assert!(actual.iter().zip(drawn).all(|(actual, drawn)| (actual - drawn).abs() < 1.5), "rotation {rotation}: {text} is selected at {actual:?} but drawn at {drawn:?}");
            }
            assert_eq!(std::fs::read(&input).unwrap(), original, "rotation {rotation}: the original is never changed");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn searchable_pdf_puts_recognized_words_over_their_ink_on_rotated_and_cropped_scans() {
        let Some(_engine) = real_ocr_engine() else { return };
        let root = sandbox("ocr-searchable-turned-scan");
        let crop = [0.05, 0.05, 0.9, 0.5];

        for rotation in [0, 90, 180, 270] {
            let input = root.join(format!("scan-{rotation}.pdf"));
            let inked = scanned_pdf(&input, &[&["Quarterly invoice summary", "Northwind shipping ledger"]]).remove(0);
            let (offset_x, offset_y) = turn_and_crop_scan(&input, rotation, crop);
            let original = std::fs::read(&input).unwrap();
            let output = assert_success("searchable turned scan", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![input.clone()], location(&root, "ocr")), no_packs()));
            let found = displayed_word_boxes(&output[0]);

            assert_eq!(std::fs::read(&input).unwrap(), original, "rotation {rotation}: the scan is never changed");
            for (word, [left, top, right, bottom]) in &inked {
                let ink = [left - offset_x - 1., top - offset_y - 1., right - offset_x + 1., bottom - offset_y + 1.];
                let (_, actual) = found.iter().find(|(text, _)| text == word).unwrap_or_else(|| panic!("rotation {rotation}: {word} is missing from {found:?}"));
                let (x, y) = ((actual[0] + actual[2]) / 2., (actual[1] + actual[3]) / 2.);
                assert!(ink[0] < x && x < ink[2] && ink[1] < y && y < ink[3], "rotation {rotation}: {word} is selected at {actual:?} but inked at {ink:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_of_a_signed_pdf_removes_the_signature_and_warns_only_in_searchable_mode() {
        use crate::kit::contracts::{OutcomeWarning, WarningKind};
        let root = sandbox("ocr-signed");
        let signed = root.join("signed-contract.pdf");
        drawn_pdf(&signed, 1);
        let mut document = lopdf::Document::load(&signed).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed).unwrap();
        let original = std::fs::read(&signed).unwrap();

        let searchable = {
            let _env = word_box_ocr_helpers(&root, &[("Signed", 200, 400), ("contract", 700, 500)]);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![signed.clone()], location(&root, "searchable")), no_packs())).remove(0)
        };
        let text = {
            let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
            let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![signed.clone()], location(&root, "text")), no_packs())).remove(0)
        };
        let copy = searchable.output_paths().first().map(|path| lopdf::Document::load(path).unwrap());
        let words = searchable.output_paths().first().map(|path| extracted_text(&root, path, "extracted").split_whitespace().collect::<Vec<_>>().join(" "));
        let saved_text = text.output_paths().first().map(|path| std::fs::read_to_string(path).unwrap());
        let after = std::fs::read(&signed).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert!(searchable.error().is_none(), "{:?}", searchable.error());
        assert_eq!(searchable.warnings, [OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }]);
        assert!(copy.is_some_and(|copy| !crate::kit::pdf::has_signed_signature_field(&copy)), "the searchable copy is not signed");
        assert_eq!(words.as_deref(), Some("Signed contract"));
        assert!(text.error().is_none(), "{:?}", text.error());
        assert!(text.warnings.is_empty(), "a text file carries no warning: {:?}", text.warnings);
        assert_eq!(saved_text.as_deref(), Some("recognized words\n"));
        assert_eq!(after, original, "the signed original is never changed");
        assert!(crate::kit::pdf::has_signed_signature_field(&lopdf::Document::load_mem(&after).unwrap()));
    }

    /// Four pages, one of each kind and a second scan: 1 and 4 have no text, 2 has
    /// visible text and 3 is a scan with an invisible layer from an earlier OCR run.
    fn mixed_text_pdf(path: &PathBuf) {
        pdf_of_pages(path, &[
            drawn_page(1),
            "BT /F1 24 Tf 72 720 Td (Toolbox page 2) Tj ET".to_string(),
            format!("{} BT 3 Tr /F1 24 Tf 72 720 Td (Earlier layer 3) Tj ET", drawn_page(3)),
            drawn_page(4),
        ]);
    }

    fn ocr_request_with(mode: &str, force: bool, paths: Vec<PathBuf>, output_location: OutputLocation) -> vision::OcrRequest {
        vision::OcrRequest { mode: mode.into(), force, ..ocr_text_request(paths, output_location) }
    }

    fn page_details(outcome: &JobOutcome) -> Vec<(String, String)> {
        outcome.page_details.iter().map(|detail| (detail.label.clone(), detail.value.clone())).collect()
    }

    fn rows(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter().map(|(label, value)| (label.to_string(), value.to_string())).collect()
    }

    #[cfg(unix)]
    #[test]
    fn ocr_text_reads_only_pages_without_text_and_adds_the_rest_as_they_are_in_page_order() {
        let root = sandbox("ocr-existing-text");
        let [renderer, engine, tessdata] = fake_ocr_helpers(&root);
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata);
        let input = root.join("mixed.pdf");
        mixed_text_pdf(&input);
        let original = std::fs::read(&input).unwrap();

        let run = |force: bool, folder: &str| {
            let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_request_with("text", force, vec![input.clone()], location(&root, folder)), no_packs()));
            let text = outcomes[0].output_paths().first().map(|path| std::fs::read_to_string(path).unwrap()).unwrap_or_default();
            (outcomes.into_iter().next().unwrap(), text)
        };
        let (kept, kept_text) = run(false, "kept");
        let (forced, forced_text) = run(true, "forced");
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert!(kept.error().is_none(), "{:?}", kept.error());
        assert_eq!(kept.detail, "2 pages recognized, 2 pages of text added as they are");
        assert_eq!(page_details(&kept), rows(&[("Recognized", "Pages 1 and 4"), ("Visible text, added as it is", "Page 2"), ("Earlier OCR text, added as it is", "Page 3"), ("Languages", "English")]));
        assert_eq!(kept_text, "recognized words\n\u{c}Toolbox page 2\n\u{c}Earlier layer 3\n\u{c}recognized words\n", "every page's words once, in page order");

        assert!(forced.error().is_none(), "{:?}", forced.error());
        assert_eq!(forced.detail, "3 pages recognized, 1 page of text added as it is");
        assert_eq!(page_details(&forced), rows(&[("Recognized", "Pages 1 and 4"), ("Earlier OCR text replaced", "Page 3"), ("Visible text, added as it is", "Page 2"), ("Languages", "English")]));
        assert_eq!(forced_text, "recognized words\n\u{c}Toolbox page 2\n\u{c}recognized words\n\u{c}recognized words\n", "a replaced page gives only its new text");
        assert_eq!(input_after, original);
    }

    #[cfg(unix)]
    #[test]
    fn searchable_pdf_skips_pages_with_text_and_force_replaces_only_an_earlier_invisible_layer() {
        let root = sandbox("ocr-searchable-existing-text");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let input = root.join("mixed.pdf");
        mixed_text_pdf(&input);
        let original = std::fs::read(&input).unwrap();
        let before = page_boxes_and_streams(&input);

        let run = |force: bool, folder: &str| {
            let outcome = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_request_with("searchablePdf", force, vec![input.clone()], location(&root, folder)), no_packs())).remove(0);
            let output = outcome.output_paths().first().cloned().unwrap_or_else(|| panic!("{folder} made no PDF: {:?}", outcome.error()));
            let text = extracted_text(&root, &output, &format!("{folder}-text")).split_whitespace().collect::<Vec<_>>().join(" ");
            let document = lopdf::Document::load(&output).unwrap();
            let page_three = document.get_page_contents(document.get_pages()[&3]).into_iter()
                .map(|id| { let stream = document.get_object(id).unwrap().as_stream().unwrap(); String::from_utf8_lossy(&stream.decompressed_content().unwrap_or_else(|_| stream.content.clone())).into_owned() })
                .collect::<Vec<_>>().join("\n");
            (outcome, page_boxes_and_streams(&output), text, page_three)
        };
        let (kept, kept_pages, kept_text, _) = run(false, "kept");
        let (forced, forced_pages, forced_text, page_three) = run(true, "forced");
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(kept.detail, "2 of 4 pages recognized, 2 skipped for their text.");
        assert_eq!(page_details(&kept), rows(&[("Recognized", "Pages 1 and 4"), ("Skipped, visible text", "Page 2"), ("Skipped, earlier OCR text", "Page 3. Turn on Force to replace it."), ("Languages", "English")]));
        assert_eq!(kept_pages[1..3], before[1..3], "pages that keep their text are not changed");
        assert_eq!(kept_text.matches("Searchable words").count(), 2, "{kept_text:?}");
        assert_eq!(kept_text.matches("Earlier layer 3").count(), 1, "{kept_text:?}");
        assert_eq!(kept_text.matches("Toolbox page 2").count(), 1, "{kept_text:?}");

        assert_eq!(forced.detail, "3 of 4 pages recognized, 1 skipped for its text.");
        assert_eq!(page_details(&forced), rows(&[("Recognized", "Pages 1 and 4"), ("Earlier OCR text replaced", "Page 3"), ("Skipped, visible text", "Page 2"), ("Languages", "English")]));
        assert_eq!(forced_pages[1], before[1], "the visible page's content streams are unchanged");
        assert!(!page_three.contains("Earlier"), "the earlier layer is removed: {page_three:?}");
        assert!(page_three.contains("72 720 120 10 re") && page_three.contains("/ToolboxOcr"), "the scan is kept and the new layer added: {page_three:?}");
        assert_eq!(forced_text.matches("Searchable words").count(), 3, "each word is found once: {forced_text:?}");
        assert!(!forced_text.contains("Earlier"), "{forced_text:?}");
        assert_eq!(forced_text.matches("Toolbox page 2").count(), 1, "{forced_text:?}");
        assert_eq!(input_after, original);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_skips_a_file_whose_pages_all_keep_their_text_and_force_redoes_only_an_earlier_layer() {
        use crate::kit::contracts::SkipCode;
        let root = sandbox("ocr-whole-file-text");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let invisible = |number| format!("{} BT 3 Tr /F1 24 Tf 72 720 Td (Earlier layer {number}) Tj ET", drawn_page(number));
        let [all_text, all_visible, earlier] = ["all-text", "all-visible", "earlier"].map(|name| root.join(format!("{name}.pdf")));
        pdf_of_pages(&all_text, &["BT /F1 24 Tf 72 720 Td (Toolbox page 1) Tj ET".to_string(), invisible(2)]);
        make_pdf(&all_visible, 2);
        pdf_of_pages(&earlier, &[invisible(1)]);
        let paths = [all_text.clone(), all_visible.clone(), earlier.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let run = |mode: &str, force: bool, input: &PathBuf, folder: &str| tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_request_with(mode, force, vec![input.clone()], location(&root, folder)), no_packs())).remove(0);
        let skipped = [
            (run("text", false, &all_text, "all-text-file"), "Every page already has text: page 1 visible, page 2 from an earlier OCR run. Nothing was made. Turn on Force to replace the earlier OCR text."),
            (run("searchablePdf", false, &all_text, "all-text-pdf"), "Every page already has text: page 1 visible, page 2 from an earlier OCR run. Nothing was made. Turn on Force to replace the earlier OCR text."),
            (run("text", true, &all_visible, "all-visible-file"), "Every page already has text: pages 1 and 2 visible. Nothing was made."),
            (run("searchablePdf", true, &all_visible, "all-visible-pdf"), "Every page already has text: pages 1 and 2 visible. Nothing was made."),
        ];
        let written = ["all-text-file", "all-text-pdf", "all-visible-file", "all-visible-pdf"].map(|folder| std::fs::read_dir(root.join(folder)).unwrap().count());
        let redone = run("searchablePdf", true, &earlier, "earlier");
        let redone_text = redone.output_paths().first().map(|pdf| extracted_text(&root, pdf, "earlier-text").split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let without_force = run("searchablePdf", false, &earlier, "earlier-without-force");
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        for (outcome, message) in &skipped {
            let OutcomeState::Skipped { reason } = &outcome.state else { panic!("expected Skipped: {outcome:?}") };
            assert_eq!(reason.code, SkipCode::TextAlreadyPresent);
            assert_eq!(reason.message, *message);
            assert!(outcome.output_paths().is_empty());
        }
        assert_eq!(written, [0; 4], "a skipped file writes nothing");
        assert!(redone.error().is_none(), "{:?}", redone.error());
        assert_eq!(redone.detail, "1 page recognized, 1 with earlier OCR text replaced.");
        assert_eq!(page_details(&redone), rows(&[("Earlier OCR text replaced", "Page 1"), ("Languages", "English")]));
        assert_eq!(redone_text, "Searchable words", "only the new layer is left");
        assert!(matches!(&without_force.state, OutcomeState::Skipped { reason } if reason.message == "Every page already has text: page 1 from an earlier OCR run. Nothing was made. Turn on Force to replace the earlier OCR text."), "{without_force:?}");
        assert_eq!(after, originals);
    }

    /// Fake helpers whose engine reads each rendered page back as "page N", so a text
    /// file shows which pages were recognized and in what order.
    #[cfg(unix)]
    fn page_number_ocr_helpers(root: &PathBuf) -> EnvOverride {
        let [renderer, engine, tessdata] = fake_ocr_helpers(root);
        std::fs::write(&engine, "#!/bin/sh\nn=${1##*page-}\nprintf 'page %s\\n' \"${n%.png}\"\n").unwrap();
        EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-bundle")).set("TOOLBOX_PDFTOPPM_PATH", renderer).set("TOOLBOX_TESSERACT_PATH", engine).set("TOOLBOX_TESSDATA_PATH", tessdata)
    }

    fn ranged_ocr_request(mode: &str, range: &str, paths: Vec<PathBuf>, output_location: OutputLocation) -> vision::OcrRequest {
        vision::OcrRequest { page_range: Some(range.into()), ..ocr_request_with(mode, false, paths, output_location) }
    }

    fn written(folder: &PathBuf) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn ocr_range_runs_in_page_order_copies_pages_outside_it_and_leaves_them_out_of_a_text_file() {
        let root = sandbox("ocr-range-scope");
        let input = root.join("scan.pdf");
        drawn_pdf(&input, 4);
        let original = std::fs::read(&input).unwrap();
        let before = page_boxes_and_streams(&input);

        let searchable = {
            let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ranged_ocr_request("searchablePdf", "4, 1-2", vec![input.clone()], location(&root, "pdf")), no_packs())).remove(0)
        };
        let pdf = searchable.output_paths().first().cloned().unwrap_or_else(|| panic!("no searchable PDF: {:?}", searchable.state));
        let after = page_boxes_and_streams(&pdf);
        let reopened = lopdf::Document::load(&pdf).unwrap();
        let layered = (1..=4).map(|page| reopened.extract_text(&[page]).unwrap_or_default().contains("Searchable")).collect::<Vec<_>>();
        let text = {
            let _env = page_number_ocr_helpers(&root);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ranged_ocr_request("text", "4, 1-2", vec![input.clone()], location(&root, "text")), no_packs())).remove(0)
        };
        let text_file = text.output_paths().first().map(|path| std::fs::read_to_string(path).unwrap()).unwrap_or_default();
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert!(searchable.error().is_none(), "{:?}", searchable.error());
        assert_eq!(searchable.detail, "3 pages recognized. English.");
        assert_eq!(after.len(), 4, "the searchable PDF is still the whole document");
        assert_eq!(after[2], before[2], "page 3 is outside the range and is copied byte for byte");
        assert_eq!(layered, [true, true, false, true], "only pages in the range gain a text layer");
        assert!(text.error().is_none(), "{:?}", text.error());
        assert_eq!(text.detail, "3 pages recognized. English.");
        assert_eq!(text_file, "page 1\n\u{c}page 2\n\u{c}page 4\n", "a range typed out of order runs in page order and page 3 is left out");
        assert_eq!(input_after, original);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_clamps_one_range_to_each_file_and_skips_the_file_with_no_pages_left() {
        use crate::kit::contracts::SkipCode;
        let root = sandbox("ocr-range-batch");
        let (long, medium, short) = (root.join("long.pdf"), root.join("medium.pdf"), root.join("short.pdf"));
        drawn_pdf(&long, 10); drawn_pdf(&medium, 3); drawn_pdf(&short, 1);
        let paths = vec![long.clone(), medium.clone(), short.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let texts = {
            let _env = page_number_ocr_helpers(&root);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ranged_ocr_request("text", "9-, 2-4", paths.clone(), location(&root, "text")), no_packs()))
        };
        let pdfs = {
            let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
            tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ranged_ocr_request("searchablePdf", "9-, 2-4", paths.clone(), location(&root, "pdf")), no_packs()))
        };
        let text_of = |outcome: &JobOutcome| outcome.output_paths().first().map(|path| std::fs::read_to_string(path).unwrap()).unwrap_or_default();
        let (long_text, medium_text) = (text_of(&texts[0]), text_of(&texts[1]));
        let layered = |outcome: &JobOutcome| outcome.output_paths().first().map(|pdf| {
            let document = lopdf::Document::load(pdf).unwrap();
            document.get_pages().keys().filter(|page| document.extract_text(&[**page]).unwrap_or_default().contains("Searchable")).copied().collect::<Vec<_>>()
        }).unwrap_or_default();
        let (long_layers, medium_layers) = (layered(&pdfs[0]), layered(&pdfs[1]));
        let written_files = [written(&root.join("text")), written(&root.join("pdf"))];
        let after = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let _ = std::fs::remove_dir_all(&root);

        for outcomes in [&texts, &pdfs] {
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
            for outcome in &outcomes[..2] { assert!(outcome.error().is_none(), "{:?}", outcome.error()); }
            let OutcomeState::Skipped { reason } = &outcomes[2].state else { panic!("expected short.pdf to be skipped: {:?}", outcomes[2]) };
            assert_eq!(reason.code, SkipCode::RangeEmptyAfterClamping);
            assert_eq!(reason.message, "No pages left in 9-, 2-4. It has 1 page, so nothing was made.");
            assert!(outcomes[2].output_paths().is_empty());
        }
        assert_eq!(long_text, "page 2\n\u{c}page 3\n\u{c}page 4\n\u{c}page 9\n\u{c}page 10\n");
        assert_eq!(medium_text, "page 2\n\u{c}page 3\n", "the range is shortened to the pages medium.pdf has");
        assert_eq!(long_layers, vec![2, 3, 4, 9, 10]);
        assert_eq!(medium_layers, vec![2, 3]);
        assert_eq!(written_files, [vec!["long-ocr.txt".to_string(), "medium-ocr.txt".to_string()], vec!["long-ocr.pdf".to_string(), "medium-ocr.pdf".to_string()]], "the skipped file writes nothing");
        assert_eq!(after, originals);
    }

    #[cfg(unix)]
    #[test]
    fn ocr_range_over_only_text_pages_is_skipped_and_one_with_a_scanned_page_succeeds() {
        use crate::kit::contracts::SkipCode;
        let root = sandbox("ocr-range-mixed");
        let _env = word_box_ocr_helpers(&root, &[("Searchable", 200, 500), ("words", 750, 400)]);
        let input = root.join("mixed.pdf");
        mixed_text_pdf(&input);
        let original = std::fs::read(&input).unwrap();

        let run = |mode: &str, range: &str, folder: &str| tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ranged_ocr_request(mode, range, vec![input.clone()], location(&root, folder)), no_packs())).remove(0);
        let text_only = [run("searchablePdf", "3, 2", "text-only-pdf"), run("text", "3, 2", "text-only-file")];
        let with_scan = run("searchablePdf", "2-4", "with-scan-pdf");
        let with_scan_text = run("text", "2-4", "with-scan-file");
        let written_files = ["text-only-pdf", "text-only-file", "with-scan-pdf", "with-scan-file"].map(|folder| written(&root.join(folder)).len());
        let input_after = std::fs::read(&input).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        for outcome in &text_only {
            let OutcomeState::Skipped { reason } = &outcome.state else { panic!("expected Skipped: {outcome:?}") };
            assert_eq!(reason.code, SkipCode::TextAlreadyPresent);
            assert_eq!(reason.message, "Every page already has text: page 2 visible, page 3 from an earlier OCR run. Nothing was made. Turn on Force to replace the earlier OCR text.");
            assert!(outcome.output_paths().is_empty());
        }
        assert!(with_scan.error().is_none(), "{:?}", with_scan.error());
        assert_eq!(with_scan.detail, "1 of 3 pages recognized, 2 skipped for their text.");
        assert_eq!(page_details(&with_scan), rows(&[("Recognized", "Page 4"), ("Skipped, visible text", "Page 2"), ("Skipped, earlier OCR text", "Page 3. Turn on Force to replace it."), ("Languages", "English")]));
        assert!(with_scan_text.error().is_none(), "{:?}", with_scan_text.error());
        assert_eq!(page_details(&with_scan_text), rows(&[("Recognized", "Page 4"), ("Visible text, added as it is", "Page 2"), ("Earlier OCR text, added as it is", "Page 3"), ("Outside 2-4, left out", "Page 1"), ("Languages", "English")]));
        assert_eq!(written_files, [0, 0, 1, 1]);
        assert_eq!(input_after, original);
    }

    fn split_ranges_request(paths: Vec<PathBuf>, ranges: &str, output_location: OutputLocation) -> SplitPdfRequest {
        SplitPdfRequest { paths, mode: SplitMode::Ranges { ranges: ranges.into() }.into(), output_location }
    }

    fn images_range_request(paths: Vec<PathBuf>, range: &str, output_location: OutputLocation) -> PdfToImagesRequest {
        PdfToImagesRequest { paths, dpi: 72, format: "png".into(), page_range: Some(range.into()), pages: None, picks: Vec::new(), output_location }
    }

    #[test]
    fn split_and_pdf_to_images_reject_malformed_ranges_before_any_file_runs() {
        let root = sandbox("malformed-page-ranges");
        let inputs = vec![root.join("first.pdf"), root.join("second.pdf")];
        std::fs::write(&inputs[0], b"not a pdf yet").unwrap();
        make_pdf(&inputs[1], 3);
        // Split names the offending entry in its own words; the shared grammar quotes it.
        for (range, split_named, named) in [("3-1", "3-1 runs backwards (write 1-3).", "\"3-1\""), ("0-2", "0-2 isn't a range. Pages start at 1.", "\"0-2\""), ("1,,2", "Entry 2 is empty.", "Entry 2"), ("1, two", "two isn't a page.", "\"two\"")] {
            let split = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), split_ranges_request(inputs[..1].to_vec(), range, location(&root, "split"))));
            let images = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), images_range_request(inputs.clone(), range, location(&root, "images"))));
            for (tool, outcomes, expected, named) in [("split", split, &inputs[..1], split_named), ("pdf to images", images, &inputs[..], named)] {
                assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), expected, "{tool} {range}");
                for outcome in &outcomes {
                    let error = outcome.error().unwrap_or_else(|| panic!("{tool} accepted {range}"));
                    assert_eq!(error.kind, ErrorKind::InvalidInput, "{tool} {range}");
                    assert!(error.message.contains(named), "{tool} {range}: {}", error.message);
                    assert!(outcome.output_paths().is_empty(), "{tool} {range}");
                }
            }
        }
        assert_eq!(std::fs::read_dir(root.join("split")).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(root.join("images")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn split_and_pdf_to_images_accept_pages_spans_and_open_ends() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap();
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("page-range-grammar");
        let input = root.join("document.pdf");
        make_pdf(&input, 9);

        let parts = assert_success("split ranges", split_pdf(RunEvents::silent(), split_ranges_request(vec![input.clone()], "1-3, 5, 8-", location(&root, "split"))));
        let names = parts.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names, ["document-pages-1-3.pdf", "document-page-5.pdf", "document-pages-8-9.pdf"]);
        let page_counts = parts.iter().map(|path| lopdf::Document::load(path).unwrap().get_pages().len()).collect::<Vec<_>>();
        assert_eq!(page_counts, [3, 1, 2]);

        let images = assert_success("pdf to images ranges", pdf_to_images(RunEvents::silent(), images_range_request(vec![input.clone()], "1-3, 5, 8-", location(&root, "images"))));
        let names = images.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names, ["document-page-01.png", "document-page-02.png", "document-page-03.png", "document-page-05.png", "document-page-08.png", "document-page-09.png"]);

        let outcomes = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), split_ranges_request(vec![input.clone()], "1, 8-12", location(&root, "split-past-end"))));
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        assert_eq!(outcomes[0].output_paths().len(), 2);
        assert!(outcomes[0].detail.contains("8-12 was past page 9 and was shortened to 8\u{2013}9."), "{}", outcomes[0].detail);
        let _ = std::fs::remove_dir_all(root);
    }

    fn sorted_names(folder: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn split_pdf_removes_the_parts_it_published_when_a_later_part_fails_and_the_batch_continues() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("split-pdf-rollback");
        let failing = root.join("report.pdf"); make_pdf(&failing, 3);
        let other = root.join("memo.pdf"); make_pdf(&other, 2);
        let originals = [std::fs::read(&failing).unwrap(), std::fs::read(&other).unwrap()];
        let out = location(&root, "split");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();
        std::fs::write(folder.join("report-page-1.pdf"), b"earlier run").unwrap();
        std::fs::write(folder.join("notes.txt"), b"unrelated").unwrap();
        crate::kit::common::publish_faults::fail_publishing_to(folder.join("report-page-3.pdf"));

        let outcomes = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), SplitPdfRequest { paths: vec![failing.clone(), other.clone()], mode: SplitMode::EveryN { pages: 1 }.into(), output_location: out }));

        let error = outcomes[0].error().unwrap_or_else(|| panic!("the faulted split succeeded: {:?}", outcomes[0]));
        assert!(error.message.contains("Could not publish split output"), "{}", error.message);
        assert!(outcomes[0].output_paths().is_empty(), "the failed PDF reports no parts");
        assert!(outcomes[1].error().is_none(), "{:?}", outcomes[1]);
        assert_eq!(outcomes[1].output_paths(), [folder.join("memo-page-1.pdf"), folder.join("memo-page-2.pdf")]);
        assert_eq!(sorted_names(&folder), ["memo-page-1.pdf", "memo-page-2.pdf", "notes.txt", "report-page-1.pdf"], "only the failed PDF's own parts are removed");
        assert_eq!(std::fs::read(folder.join("report-page-1.pdf")).unwrap(), b"earlier run");
        assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"unrelated");
        assert_eq!([std::fs::read(&failing).unwrap(), std::fs::read(&other).unwrap()], originals, "originals stay untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_images_removes_the_pages_it_published_when_a_later_page_fails_and_the_batch_continues() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("pdf-to-images-rollback");
        let failing = root.join("report.pdf"); make_pdf(&failing, 3);
        let other = root.join("memo.pdf"); make_pdf(&other, 2);
        let originals = [std::fs::read(&failing).unwrap(), std::fs::read(&other).unwrap()];
        let out = location(&root, "images");
        let OutputLocation::CustomFolder(folder) = &out else { unreachable!() };
        let folder = folder.clone();
        std::fs::write(folder.join("report-page-01.png"), b"earlier run").unwrap();
        std::fs::write(folder.join("notes.txt"), b"unrelated").unwrap();
        crate::kit::common::publish_faults::fail_publishing_to(folder.join("report-page-03.png"));

        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), PdfToImagesRequest { paths: vec![failing.clone(), other.clone()], dpi: 72, format: "png".into(), page_range: None, pages: None, picks: Vec::new(), output_location: out }));

        let error = outcomes[0].error().unwrap_or_else(|| panic!("the faulted conversion succeeded: {:?}", outcomes[0]));
        assert!(error.message.contains("Could not publish rendered PDF image"), "{}", error.message);
        assert!(outcomes[0].output_paths().is_empty(), "the failed PDF reports no pages");
        assert!(outcomes[1].error().is_none(), "{:?}", outcomes[1]);
        assert_eq!(outcomes[1].output_paths(), [folder.join("memo-page-01.png"), folder.join("memo-page-02.png")]);
        assert_eq!(sorted_names(&folder), ["memo-page-01.png", "memo-page-02.png", "notes.txt", "report-page-01.png"], "only the failed PDF's own pages are removed");
        assert_eq!(std::fs::read(folder.join("report-page-01.png")).unwrap(), b"earlier run");
        assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"unrelated");
        assert_eq!([std::fs::read(&failing).unwrap(), std::fs::read(&other).unwrap()], originals, "originals stay untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_images_clamps_one_range_to_each_pdf_and_skips_empty_ones() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap();
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("pdf-to-images-clamp");
        let (long, memo, letter) = (root.join("long.pdf"), root.join("memo.pdf"), root.join("letter.pdf"));
        make_pdf(&long, 9);
        make_pdf(&memo, 4);
        make_pdf(&letter, 2);
        let originals = [&long, &memo, &letter].map(|path| std::fs::read(path).unwrap());

        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), images_range_request(vec![long.clone(), memo.clone(), letter.clone()], "3-5, 8-", location(&root, "images"))));

        let names = |outcome: &crate::kit::contracts::JobOutcome| outcome.output_paths().iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0]);
        assert_eq!(names(&outcomes[0]), ["long-page-03.png", "long-page-04.png", "long-page-05.png", "long-page-08.png", "long-page-09.png"]);
        assert_eq!(outcomes[0].detail, "5 images, pages 3-5, 8 and 9");
        assert!(outcomes[1].error().is_none(), "{:?}", outcomes[1]);
        assert_eq!(names(&outcomes[1]), ["memo-page-03.png", "memo-page-04.png"]);
        assert_eq!(outcomes[1].detail, "2 images. Range shortened to pages 3 and 4, because memo.pdf has 4 pages.");
        match &outcomes[2].state {
            crate::kit::contracts::OutcomeState::Skipped { reason } => {
                assert_eq!(reason.code, crate::kit::contracts::SkipCode::RangeEmptyAfterClamping);
                assert_eq!(reason.message, "No pages left in 3-5, 8-. It has 2 pages, so nothing was made.");
            }
            state => panic!("letter.pdf must be skipped, got {state:?}"),
        }
        let made = std::fs::read_dir(root.join("images")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(made.iter().all(|name| !name.starts_with("letter")), "{made:?}");
        assert_eq!(made.len(), 7, "{made:?}");
        assert_eq!([&long, &memo, &letter].map(|path| std::fs::read(path).unwrap()), originals);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_images_uses_one_pdfs_picks_instead_of_the_shared_range() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap();
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("pdf-to-images-picks");
        let (picked, ranged) = (root.join("picked.pdf"), root.join("ranged.pdf"));
        make_pdf(&picked, 2);
        make_pdf(&ranged, 6);
        let mut request = images_range_request(vec![picked.clone(), ranged.clone()], "5-", location(&root, "images"));
        request.picks = vec![remaining::PagePicks { path: picked.clone(), pages: vec![0] }];

        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), request));

        let names = outcomes.iter().map(|outcome| outcome.output_paths().iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(names, [vec!["picked-page-01.png"], vec!["ranged-page-05.png", "ranged-page-06.png"]]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pdf_to_images_rejects_a_malformed_range_for_every_pdf_before_rendering() {
        let root = sandbox("pdf-to-images-malformed");
        let (first, second) = (root.join("first.pdf"), root.join("second.pdf"));
        make_pdf(&first, 3);
        make_pdf(&second, 3);
        let originals = [&first, &second].map(|path| std::fs::read(path).unwrap());

        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), images_range_request(vec![first.clone(), second.clone()], "5-3", location(&root, "images"))));

        assert_eq!(outcomes.len(), 2);
        for outcome in &outcomes {
            let error = outcome.error().expect("a backwards range must be rejected");
            assert_eq!(error.kind, ErrorKind::InvalidInput, "{}", error.message);
            assert!(error.message.contains("runs backwards"), "{}", error.message);
            assert!(outcome.output_paths().is_empty());
        }
        assert!(std::fs::read_dir(root.join("images")).map_or(true, |mut entries| entries.next().is_none()));
        assert_eq!([&first, &second].map(|path| std::fs::read(path).unwrap()), originals);
        let _ = std::fs::remove_dir_all(root);
    }

    fn assert_vision_adapter<F>(name: &str, future: F) -> Vec<PathBuf>
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.len(), 1, "{name} should return one input outcome");
        let outcome = &outcomes[0];
        let resources_staged = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/vision/manifest.json").is_file();
        if let Some(error) = outcome.error() {
            if matches!(error.kind, crate::kit::contracts::ErrorKind::Unavailable) {
                assert!(!resources_staged && std::env::var_os("TOOLBOX_REQUIRE_VISION_RESOURCES").is_none(), "{name} resources were staged but the adapter was unavailable: {error}");
            }
            assert!(outcome.output_paths().is_empty(), "{name} must not report an output after an adapter failure");
        } else {
            assert!(!outcome.output_paths().is_empty(), "{name} adapter reported success without an output");
            for output in outcome.output_paths() { assert!(output.is_file(), "{name} reported missing output {}", output.display()); }
        }
        outcome.output_paths().to_vec()
    }

    fn assert_ocr_adapter<F>(name: &str, future: F) -> Vec<PathBuf>
    where F: Future<Output = Vec<JobOutcome>> {
        let outcomes = tauri::async_runtime::block_on(future);
        assert_eq!(outcomes.len(), 1, "{name} should return one input outcome");
        let outcome = &outcomes[0];
        let resources_staged = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/ocr/manifest.json").is_file();
        check_ocr_outcome(name, outcome, resources_staged, std::env::var_os("TOOLBOX_REQUIRE_OCR_RESOURCES").is_some());
        outcome.output_paths().to_vec()
    }

    /// Release runs set TOOLBOX_REQUIRE_OCR_RESOURCES, so OCR must recognize the fixture there.
    /// A local run without staged resources may get Unavailable and still pass.
    fn check_ocr_outcome(name: &str, outcome: &JobOutcome, resources_staged: bool, release_strict: bool) {
        if let Some(error) = outcome.error() {
            let unavailable = matches!(error.kind, crate::kit::contracts::ErrorKind::Unavailable);
            assert!(!(unavailable && release_strict), "{name}: release checks require OCR, but it was unavailable: {error}");
            assert!(!(unavailable && resources_staged), "{name} resources were staged but OCR was unavailable: {error}");
            assert!(!release_strict, "{name}: release checks require OCR to recognize the fixture, but it failed: {error}");
        } else {
            assert!(!outcome.output_paths().is_empty(), "{name} reported success without an output");
            for output in outcome.output_paths() { assert!(output.is_file(), "{name} reported missing output {}", output.display()); }
            let output = &outcome.output_paths()[0];
            assert!(output.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with("-ocr.txt")), "{name} must save a -ocr text file: {}", output.display());
            let text = std::fs::read_to_string(output).unwrap_or_default();
            assert!(text.contains("Toolbox page"), "{name} did not extract the fixture text: {text:?}");
            assert!(!text.contains('\r'), "{name} must end lines in LF: {text:?}");
        }
    }

    #[test]
    fn release_strictness_fails_the_ocr_check_on_unavailable_while_local_runs_without_resources_accept_it() {
        let root = sandbox("ocr-strict");
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", root.join("no-resources")).set("TOOLBOX_TESSERACT_PATH", root.join("missing-tesseract"));
        let scan = root.join("scan.pdf");
        make_pdf(&scan, 1);
        let outcomes = tauri::async_runtime::block_on(run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![scan], location(&root, "ocr")), no_packs()));
        let _ = std::fs::remove_dir_all(&root);
        let outcome = &outcomes[0];
        assert!(outcome.error().is_some_and(|error| matches!(error.kind, ErrorKind::Unavailable)), "{outcome:?}");

        let fails = |staged: bool, strict: bool| std::panic::catch_unwind(|| check_ocr_outcome("ocr", outcome, staged, strict)).is_err();
        assert!(!fails(false, false), "a local run without staged resources accepts Unavailable");
        assert!(fails(false, true), "release strictness fails on Unavailable even when nothing was staged");
        assert!(fails(true, false), "staged resources must make OCR available");
        assert!(fails(true, true));
    }

    /// Recognizes the English fixture with a Release artifact's own OCR resources, as text and
    /// as a searchable PDF, and saves both with their SHA-256 for the cross-target comparison.
    /// Runs only when TOOLBOX_OCR_RELEASE_ROOT names the artifact's resource folder (a Windows
    /// install folder or Toolbox.app/Contents/Resources) and TOOLBOX_OCR_RELEASE_OUT the folder
    /// to save into. It never accepts Unavailable.
    #[test]
    fn release_artifact_recognizes_the_english_fixture_with_its_own_resources() {
        let (Some(artifact), Some(out)) = (std::env::var_os("TOOLBOX_OCR_RELEASE_ROOT").map(PathBuf::from), std::env::var_os("TOOLBOX_OCR_RELEASE_OUT").map(PathBuf::from)) else {
            eprintln!("skipping: TOOLBOX_OCR_RELEASE_ROOT and TOOLBOX_OCR_RELEASE_OUT are not set");
            return;
        };
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", artifact.clone()).remove("TOOLBOX_TESSERACT_PATH").remove("TOOLBOX_TESSDATA_PATH").remove("TOOLBOX_PDFTOPPM_PATH").remove("TOOLBOX_OCR_LANGUAGE_DIR");
        assert!(["ocr/manifest.json", "resources/ocr/manifest.json"].iter().any(|path| artifact.join(path).is_file()), "the artifact at {} has no OCR resource manifest", artifact.display());
        let rasterizer = if cfg!(windows) { "pdftoppm.exe" } else { "pdftoppm" };
        assert!(["pdf-bin", "resources", ""].iter().any(|folder| artifact.join(folder).join(rasterizer).is_file()), "the artifact at {} has no PDF rasterizer", artifact.display());

        let root = sandbox("ocr-release");
        let scan = root.join("scan.pdf");
        scanned_pdf(&scan, &[&["Toolbox page one", "Quarterly invoice summary"]]);
        let text = assert_success("release OCR text", run_ocr_pdf(RunEvents::silent(), ocr_text_request(vec![scan.clone()], location(&root, "text")), no_packs()));
        let searchable = assert_success("release searchable PDF", run_ocr_pdf(RunEvents::silent(), searchable_pdf_request(vec![scan.clone()], location(&root, "searchable")), no_packs()));
        let recognized = std::fs::read_to_string(&text[0]).unwrap();
        for word in ["Toolbox", "page", "Quarterly", "invoice"] { assert!(recognized.contains(word), "{word} is missing from {recognized:?}"); }
        assert_eq!(lopdf::Document::load(&searchable[0]).unwrap().get_pages().len(), 1, "the searchable PDF keeps the scan's one page");

        std::fs::create_dir_all(&out).unwrap();
        let mut fingerprints = serde_json::Map::new();
        for (name, path) in [("text.txt", &text[0]), ("searchable.pdf", &searchable[0])] {
            let bytes = std::fs::read(path).unwrap();
            std::fs::write(out.join(name), &bytes).unwrap();
            let digest = <sha2::Sha256 as sha2::Digest>::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
            fingerprints.insert(name.into(), digest.into());
        }
        let summary = serde_json::json!({ "os": std::env::consts::OS, "architecture": std::env::consts::ARCH, "files": fingerprints });
        std::fs::write(out.join("fingerprints.json"), format!("{}\n", serde_json::to_string_pretty(&summary).unwrap())).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Converts one document of every family with a Release artifact's own bundled fonts and no packs, and saves each
    /// output's extracted text and page geometry for the cross-target comparison. Installed system fonts are left out,
    /// because they are the stated platform difference. Runs only when TOOLBOX_CONVERT_RELEASE_ROOT names the artifact's
    /// resource folder (a Windows install folder or Toolbox.app/Contents/Resources) and TOOLBOX_CONVERT_RELEASE_OUT the
    /// folder to save into.
    #[test]
    fn release_artifact_converts_every_family_with_its_own_fonts() {
        use crate::kit::pdf::font_resolver::{BundledFonts, FontResolver, SystemFace, SystemFontLookup};
        struct NoSystemFonts;
        impl SystemFontLookup for NoSystemFonts {
            fn faces(&self, _family: &str) -> Vec<SystemFace> { Vec::new() }
        }
        let (Some(artifact), Some(out)) = (std::env::var_os("TOOLBOX_CONVERT_RELEASE_ROOT").map(PathBuf::from), std::env::var_os("TOOLBOX_CONVERT_RELEASE_OUT").map(PathBuf::from)) else {
            eprintln!("skipping: TOOLBOX_CONVERT_RELEASE_ROOT and TOOLBOX_CONVERT_RELEASE_OUT are not set");
            return;
        };
        let _env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", artifact.clone());
        let bundled = BundledFonts::discover_installed().unwrap_or_else(|error| panic!("the artifact at {} has no usable fallback fonts: {error:?}", artifact.display()));

        let root = sandbox("convert-release");
        let files = convert::fixtures::family_documents("Toolbox converts Café Привет κόσμε № 5 – Ωmega");
        let inputs: Vec<PathBuf> = files.iter().map(|(name, bytes)| {
            let family = name.trim_start_matches("note.");
            let path = root.join(format!("note-{family}.{family}"));
            std::fs::write(&path, bytes).unwrap();
            path
        }).collect();
        let request = serde_json::json!({ "paths": inputs, "outputLocation": { "customFolder": root.join("out") } });
        std::fs::create_dir(root.join("out")).unwrap();
        let outcomes = convert::run_with(&RunEvents::silent(), request, move || Ok(FontResolver::new(bundled, NoSystemFonts)), no_packs(), crate::kit::common::limits::convert_to_pdf);

        let mut families = serde_json::Map::new();
        for ((name, _), outcome) in files.iter().zip(&outcomes) {
            let family = name.trim_start_matches("note.");
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{family}: {outcome:?}");
            let document = lopdf::Document::load(&outcome.output_paths()[0]).unwrap();
            let mut pages = Vec::new();
            for (number, id) in document.get_pages() {
                let media_box = document.get_object(id).and_then(|page| page.as_dict()).and_then(|page| page.get(b"MediaBox")).and_then(|media_box| media_box.as_array()).unwrap();
                let size: Vec<f32> = media_box.iter().map(|value| value.as_float().unwrap()).collect();
                let text = document.extract_text(&[number]).unwrap_or_default();
                pages.push(serde_json::json!({ "width": (size[2] - size[0]).round(), "height": (size[3] - size[1]).round(), "text": text.split_whitespace().collect::<Vec<_>>().join(" ") }));
            }
            families.insert(family.into(), serde_json::json!({ "pages": pages }));
        }
        std::fs::create_dir_all(&out).unwrap();
        let summary = serde_json::json!({ "os": std::env::consts::OS, "architecture": std::env::consts::ARCH, "families": families });
        std::fs::write(out.join("snapshots.json"), format!("{}\n", serde_json::to_string_pretty(&summary).unwrap())).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The structured document Formatted PDF's view sends.
    fn formatted_request(output_path: &Path) -> formatted::FormattedPdfRequest {
        serde_json::from_value(serde_json::json!({
            "document": {
                "title": "Move-out checklist", "author": "Sam Lee",
                "blocks": [{ "kind": "heading1", "text": "Move-out checklist" }, { "kind": "paragraph", "runs": [{ "text": "Return the ", "bold": false, "italic": false }, { "text": "keys", "bold": true, "italic": false }, { "text": ".", "bold": false, "italic": false }] }],
                "page": { "pageSize": "a4", "orientation": "portrait", "margins": "normal", "header": "", "footer": "", "pageNumbers": false }, "font": { "family": "Liberation Serif", "size": 11 },
            },
            "outputPath": output_path,
        })).unwrap()
    }

    fn named(naming: &mut Vec<(&'static str, PathBuf, Vec<PathBuf>)>, command: &'static str, input: PathBuf, outputs: Vec<PathBuf>) -> Vec<PathBuf> {
        naming.push((command, input, outputs.clone()));
        outputs
    }

    /// Each kept command with how many outputs its first run made.
    type Reruns<'a> = Vec<(&'static str, usize, Box<dyn Fn() -> Vec<PathBuf> + 'a>)>;

    /// Runs a command once and keeps it so the matrix can run it again into the same folder.
    fn rerunnable<'a>(reruns: &mut Reruns<'a>, command: &'static str, run: impl Fn() -> Vec<PathBuf> + 'a) -> Vec<PathBuf> {
        let outputs = run();
        reruns.push((command, outputs.len(), Box::new(run)));
        outputs
    }

    /// Like `rerunnable`, for a command whose outcomes the matrix inspects beyond their paths.
    fn rerunnable_outcomes<'a>(reruns: &mut Reruns<'a>, command: &'static str, run: impl Fn() -> Vec<JobOutcome> + 'a) -> Vec<JobOutcome> {
        let outcomes = run();
        let made = outcomes.iter().map(|outcome| outcome.output_paths().len()).sum();
        reruns.push((command, made, Box::new(move || run().iter().flat_map(|outcome| outcome.output_paths().to_vec()).collect())));
        outcomes
    }

    fn files_under(folder: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut entries = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                entries.insert(path.clone(), None);
                entries.extend(files_under(&path));
            } else {
                entries.insert(path.clone(), Some(std::fs::read(&path).unwrap()));
            }
        }
        entries
    }

    /// Runs every kept command a second time and checks that it only adds: every file and
    /// folder the first run left, originals included, is unchanged, and every new output is a
    /// path that did not exist before.
    fn assert_reruns_only_add(root: &Path, reruns: &Reruns<'_>) {
        let covered = reruns.iter().map(|(command, _, _)| *command).collect::<std::collections::BTreeSet<_>>();
        let registered = crate::kit::contracts::native_capabilities().iter().map(|capability| capability.command.as_str()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(covered, registered, "the rerun must cover every registered command");
        let before = files_under(root);
        for (command, made, run) in reruns {
            let outputs = run();
            assert_eq!(outputs.len(), *made, "{command} made a different number of outputs when it ran again: {outputs:?}");
            for output in outputs {
                assert!(!before.contains_key(&output), "{command} reran into {}, which its first run already had", output.display());
                assert!(output.exists(), "{command} reported a missing rerun output {}", output.display());
            }
        }
        let after = files_under(root);
        for (path, contents) in &before {
            match contents {
                Some(bytes) => assert_eq!(after.get(path), Some(&Some(bytes.clone())), "{} changed when its command ran again", path.display()),
                None => assert_eq!(after.get(path), Some(&None), "{} is no longer a folder after the rerun", path.display()),
            }
        }
    }

    // TIFF Split mode predates declared suffixes and keeps its shipped names.
    // Extract from PDF declares its text suffix and names its images folder -images.
    // Extract GIF Frames writes one timings file beside its frames. These are the only
    // outputs allowed a different suffix family.
    const LEGACY_SUFFIX_FAMILIES: &[(&str, &str)] = &[("process_tiff_pages", "-page"), ("extract_from_pdf", "-images"), ("extract_gif_frames", "-timings")];

    fn assert_outputs_use_declared_suffixes(naming: &[(&'static str, PathBuf, Vec<PathBuf>)]) {
        let covered = naming.iter().map(|(command, _, _)| *command).collect::<std::collections::BTreeSet<_>>();
        let registered = crate::kit::contracts::native_capabilities().iter().map(|capability| capability.command.as_str()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(covered, registered, "the sweep must exercise every registered command");
        for (command, input, outputs) in naming {
            let capability = crate::kit::contracts::native_capability(command).unwrap();
            let stem = input.file_stem().and_then(|value| value.to_str()).unwrap();
            let declared = format!("{stem}{}", capability.output_suffix);
            let legacy = LEGACY_SUFFIX_FAMILIES.iter().find(|(legacy_command, _)| legacy_command == command).map(|(_, suffix)| format!("{stem}{suffix}"));
            for output in outputs {
                let name = output.file_name().and_then(|value| value.to_str()).unwrap();
                let follows = |prefix: &str| name.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(['.', '-']) || rest.is_empty());
                assert!(
                    follows(&declared) || legacy.as_deref().is_some_and(follows),
                    "{command} wrote {name}, which does not use its declared suffix {}", capability.output_suffix
                );
            }
        }
    }

    struct Original { path: PathBuf, len: u64, modified: std::time::SystemTime }

    impl Original {
        fn of(path: &PathBuf) -> Self {
            let metadata = std::fs::metadata(path).unwrap();
            Self { path: path.clone(), len: metadata.len(), modified: metadata.modified().unwrap() }
        }

        fn assert_untouched(&self) {
            let metadata = std::fs::metadata(&self.path).unwrap();
            assert_eq!((metadata.len(), metadata.modified().unwrap()), (self.len, self.modified), "{} was modified", self.path.display());
        }
    }

    fn assert_only_offender_limited(outcomes: &[JobOutcome], offender: &PathBuf, limit: LimitKind, recorded_value: &str) {
        assert_eq!(outcomes.len(), 2);
        let (limited, other) = if outcomes[0].input_path == *offender { (&outcomes[0], &outcomes[1]) } else { (&outcomes[1], &outcomes[0]) };
        assert_eq!(limited.input_path, *offender);
        let error = limited.error().expect("the over-limit file must fail");
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit }, "{}", error.message);
        assert!(error.message.contains(recorded_value), "{} should state {recorded_value}", error.message);
        assert!(limited.output_paths().is_empty());
        assert!(other.error().is_none(), "the other file must still succeed: {}", other.error().cloned().unwrap_or_default());
        assert!(other.output_paths().iter().all(|output| output.is_file() || output.is_dir()) && !other.output_paths().is_empty());
    }

    fn extract_request(paths: Vec<PathBuf>, mode: ExtractMode, page_range: Option<&str>, output_location: OutputLocation) -> ExtractFromPdfRequest {
        ExtractFromPdfRequest { paths, mode, page_range: page_range.map(str::to_string), output_location, preserve_layout: false, min_image_size: None }
    }

    fn pdftotext_available() -> bool {
        crate::kit::resources::resolve_helper(&crate::kit::resources::PDF_TEXT_EXTRACTOR).is_ok()
    }

    fn extract_pair(root: &PathBuf, offender: &PathBuf, name: &str) -> (PathBuf, Vec<JobOutcome>) {
        let good = root.join("good.pdf");
        make_extract_pdf(&good, &[(false, true)]);
        let originals = [Original::of(offender), Original::of(&good)];
        let outcomes = tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), extract_request(vec![offender.clone(), good.clone()], ExtractMode::Images, None, location(root, name))));
        for original in &originals { original.assert_untouched(); }
        (good, outcomes)
    }

    #[test]
    fn heic_and_oriented_sources_run_through_the_icon_and_gif_commands() {
        use crate::kit::images::fixtures;
        let root = sandbox("heic-media-sources");
        let source = fixtures::red_left_blue_right(64, 32);
        let heic = root.join("master.heic");
        let deep = root.join("deep.heif");
        let oriented = root.join("oriented.jpg");
        std::fs::write(&heic, fixtures::heic(&source)).unwrap();
        std::fs::write(&deep, fixtures::heic_10bit(&source)).unwrap();
        std::fs::write(&oriented, fixtures::jpeg_with_orientation(&source, 6)).unwrap();
        let inputs = [&heic, &deep, &oriented].map(|path| (path.clone(), std::fs::read(path).unwrap()));

        for (input, warned) in [(&heic, false), (&deep, true), (&oriented, false)] {
            let outcomes = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), IconSetRequest {
                paths: vec![input.clone()], platforms: vec![IconPlatform { preset: "favicon".into(), sizes: vec![16, 32], containers: None }], square_rule: SquareRule::Pad, output_location: location(&root, "icons"),
            }));
            assert!(outcomes[0].error().is_none(), "{}: {:?}", input.display(), outcomes[0].error());
            assert_eq!(outcomes[0].warnings.len(), usize::from(warned), "{}", input.display());
            let first = image::open(outcomes[0].output_paths()[0].join("web/favicon-16.png")).unwrap();
            assert!(matches!(first.color(), image::ColorType::Rgb8 | image::ColorType::Rgba8));
            assert_eq!(fixtures::red_edge(&first), if input == &oriented { "top" } else { "left" });
        }
        let gif = assert_aggregate_success("GIF from HEIC frames", &[heic.clone(), deep.clone(), oriented.clone()], run_create_gif(&GifCreateRequest {
            paths: vec![heic.clone(), deep.clone(), oriented.clone()], frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: location(&root, "gif"), output_path: None,
        }));
        assert!(gif[0].extension().is_some_and(|extension| extension == "gif"));
        for (path, bytes) in inputs { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_over_the_recorded_size_fails_alone() {
        let root = sandbox("limit-size");
        let offender = root.join("oversized.pdf");
        std::fs::write(&offender, b"%PDF-1.7\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(&offender).unwrap().set_len(1_000_000_001).unwrap();
        let (_, outcomes) = extract_pair(&root, &offender, "out");
        assert_only_offender_limited(&outcomes, &offender, LimitKind::FileSize, "1 GB");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_over_the_recorded_page_count_fails_alone() {
        let root = sandbox("limit-pages");
        let offender = root.join("long.pdf");
        make_pdf(&offender, 5_001);
        let (_, outcomes) = extract_pair(&root, &offender, "out");
        assert_only_offender_limited(&outcomes, &offender, LimitKind::PageCount, "5,000");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_stream_expanding_past_the_recorded_size_fails_alone() {
        let root = sandbox("limit-pdf-expansion");
        let offender = root.join("bomb.pdf");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::pdf_with_stream(&crate::kit::common::limits::fixtures::zlib_of_zeros(500_000_001))).unwrap();
        let (_, outcomes) = extract_pair(&root, &offender, "out");
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Decompression, "500 MB");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_image_over_the_recorded_decoded_size_is_reported_alone_and_the_rest_extracts() {
        let root = sandbox("limit-pdf-image-decoded");
        let offender = root.join("poster.pdf");
        make_extract_pdf(&offender, &[(false, true)]);
        let mut document = lopdf::Document::load(&offender).unwrap();
        // 10,000 x 16,667 RGB declares 500,010,000 decoded bytes, just over the recorded 500,000,000.
        // The stream is a few hundred bytes, so only the declared size can trip the limit.
        let poster = document.add_object(lopdf::Stream::new(lopdf::dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 10_000, "Height" => 16_667, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, crate::kit::common::limits::fixtures::zlib_of_zeros(30_000)));
        let page = *document.get_pages().get(&1).unwrap();
        let resources = document.get_object(page).unwrap().as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap().clone();
        let mut xobjects = resources;
        xobjects.set("Im1", poster);
        document.get_object_mut(page).unwrap().as_dict_mut().unwrap().get_mut(b"Resources").unwrap().as_dict_mut().unwrap().set("XObject", xobjects);
        document.save(&offender).unwrap();

        let (_, outcomes) = extract_pair(&root, &offender, "out");

        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|outcome| outcome.error().is_none()), "both PDFs must still succeed");
        let limited = outcomes.iter().find(|outcome| outcome.input_path == offender).unwrap();
        assert_eq!(limited.warnings, [crate::kit::contracts::OutcomeWarning { kind: crate::kit::contracts::WarningKind::ImageTooLarge { page: 1, image: 2, width: 10_000, height: 16_667 }, message: "Page 1, image 2 — Would be 10,000 × 16,667 px when decoded, over the size limit. Not saved.".into() }]);
        assert_eq!(files_in(&limited.output_paths()[0]), ["page-1-image-1.jpg"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_image_decoding_past_the_recorded_size_fails_alone() {
        let root = sandbox("limit-image-expansion");
        let offender = root.join("huge.png");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::png_header(11_200, 11_200)).unwrap();
        let good = root.join("good.png");
        write_png(&good, 32, 9);
        let originals = [std::fs::read(&offender).unwrap(), std::fs::read(&good).unwrap()];
        let outcomes = rotate_stack(vec![offender.clone(), good.clone()], location(&root, "out"));
        assert_eq!([std::fs::read(&offender).unwrap(), std::fs::read(&good).unwrap()], originals);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Decompression, "500 MB");
        let _ = std::fs::remove_dir_all(root);
    }

    fn rotate_stack(paths: Vec<PathBuf>, output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
            paths,
            steps: ImageEditSteps { rotate: Some(RotateStep { degrees: 90, flip: "none".into() }), ..ImageEditSteps::default() },
            format: None,
            output_location,
        }))
    }

    fn folder_entries(folder: &PathBuf) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn the_edit_stack_records_its_per_file_limits() {
        let limits = crate::kit::common::limits::recorded("export_image_edit_stack").expect("the edit stack records limits");
        assert_eq!(limits.max_bytes, 250_000_000, "input file size");
        assert_eq!(limits.max_side, Some(16_384), "decoded side, the largest Resize can make");
        assert_eq!(limits.max_expanded_bytes, 500_000_000, "decoded pixels and decompression");
        assert_eq!(limits.max_pages, Some(1_000), "GIF frames");
        assert_eq!(limits.max_duration, std::time::Duration::from_secs(300), "processing time per file");
    }

    #[test]
    fn an_image_past_the_edit_side_limit_fails_alone_before_anything_is_reserved() {
        let root = sandbox("limit-edit-side");
        let offender = root.join("panorama.png");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::png_header(42_000, 9_000)).unwrap();
        let good = root.join("good.png");
        write_png(&good, 32, 9);
        let originals = [Original::of(&offender), Original::of(&good)];
        let outcomes = rotate_stack(vec![offender.clone(), good.clone()], location(&root, "out"));
        for original in &originals { original.assert_untouched(); }
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Dimensions, "16384 px");
        let message = &outcomes[0].error().unwrap().message;
        assert_eq!(message, "Too large to edit: 42000 × 9000. The limit is 16384 px on a side.");
        assert_eq!(folder_entries(&root.join("out")), ["good-rotated.png"], "nothing is reserved for the over-limit file");

        let just_over = root.join("strip.png");
        std::fs::write(&just_over, crate::kit::common::limits::fixtures::png_header(10, 16_385)).unwrap();
        let at_limit = root.join("tall.png");
        image::RgbaImage::from_pixel(1, 16_384, Rgba([1, 2, 3, 255])).save(&at_limit).unwrap();
        let outcomes = rotate_stack(vec![just_over.clone(), at_limit.clone()], location(&root, "edge"));
        assert_only_offender_limited(&outcomes, &just_over, LimitKind::Dimensions, "10 × 16385");
        assert_eq!(folder_entries(&root.join("edge")), ["tall-rotated.png"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_image_over_the_edit_size_or_expansion_limit_fails_alone() {
        let root = sandbox("limit-edit-size");
        let oversized = root.join("oversized.png");
        std::fs::write(&oversized, crate::kit::common::limits::fixtures::png_header(64, 64)).unwrap();
        std::fs::OpenOptions::new().write(true).open(&oversized).unwrap().set_len(250_000_001).unwrap();
        let good = root.join("good.png");
        write_png(&good, 32, 9);
        let outcomes = rotate_stack(vec![oversized.clone(), good.clone()], location(&root, "size"));
        assert_only_offender_limited(&outcomes, &oversized, LimitKind::FileSize, "250 MB");
        assert_eq!(folder_entries(&root.join("size")), ["good-rotated.png"]);

        let expanding = root.join("expanding.png");
        std::fs::write(&expanding, crate::kit::common::limits::fixtures::png_header(11_200, 11_200)).unwrap();
        let outcomes = rotate_stack(vec![expanding.clone(), good.clone()], location(&root, "expansion"));
        assert_only_offender_limited(&outcomes, &expanding, LimitKind::Decompression, "500 MB");
        assert_eq!(folder_entries(&root.join("expansion")), ["good-rotated.png"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_animated_gif_fails_alone_and_points_to_extract_gif_frames() {
        let root = sandbox("edit-animated-gif");
        let animated = root.join("walkthrough.gif");
        std::fs::write(&animated, crate::kit::common::limits::fixtures::gif_with_frames(4, 4, 3)).unwrap();
        let still = root.join("still.gif");
        image::RgbaImage::from_fn(6, 4, |x, y| Rgba([x as u8 * 40, y as u8 * 60, 0, 255])).save(&still).unwrap();
        let good = root.join("good.png");
        write_png(&good, 32, 9);
        let originals = [Original::of(&animated), Original::of(&still), Original::of(&good)];
        let outcomes = rotate_stack(vec![animated.clone(), still.clone(), good.clone()], location(&root, "out"));
        for original in &originals { original.assert_untouched(); }
        let error = outcomes[0].error().expect("an animated GIF fails");
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.starts_with("Animated GIF.") && error.message.contains("Extract GIF Frames"), "{}", error.message);
        assert_eq!(error.pointer, Some(OutcomePointer::Tool { tool_id: "gif-extract".into() }));
        assert!(outcomes[0].output_paths().is_empty());
        for outcome in &outcomes[1..] {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
        }
        let still_output = image::open(&outcomes[1].output_paths()[0]).unwrap();
        assert_eq!((still_output.width(), still_output.height()), (4, 6), "a still GIF is edited like any image");
        assert_eq!(folder_entries(&root.join("out")), ["good-rotated.png", "still-rotated.png"], "nothing is reserved for the animated GIF");
        let _ = std::fs::remove_dir_all(root);
    }

    fn gray_tiff(path: &PathBuf, pages: usize) {
        std::fs::write(path, raw_tiff(&(0..pages).map(|page| gray_tiff_page(2, 1, 1, vec![page as u8, 9])).collect::<Vec<_>>())).unwrap();
    }

    fn sparse_file(path: &PathBuf, head: &[u8], len: u64) {
        std::fs::write(path, head).unwrap();
        std::fs::OpenOptions::new().write(true).open(path).unwrap().set_len(len).unwrap();
    }

    fn icon_request(paths: Vec<PathBuf>, sizes: Vec<u32>, output_location: OutputLocation) -> IconSetRequest {
        IconSetRequest { paths, platforms: vec![IconPlatform { preset: "custom".into(), sizes, containers: None }], square_rule: SquareRule::Pad, output_location }
    }

    fn gif_request(paths: Vec<PathBuf>, output_location: OutputLocation) -> GifCreateRequest {
        GifCreateRequest { paths, frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location, output_path: None }
    }

    fn tiff_request(mode: TiffMode, paths: Vec<PathBuf>, pages: Option<Vec<crate::kit::images::tools::TiffPageRef>>, output_location: OutputLocation) -> TiffRequest {
        TiffRequest { mode, paths, pages, output_location, output_path: None, compression: Default::default() }
    }

    /// An aggregate run that one input stopped: that input carries the limit, the rest say what stopped them, and nothing is saved.
    fn assert_aggregate_limited(outcomes: &[JobOutcome], paths: &[PathBuf], offender: &PathBuf, limit: LimitKind, recorded_value: &str, folder: &PathBuf) {
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        let stopped = format!("Stopped because {} failed. Nothing was saved.", offender.file_name().unwrap().to_string_lossy());
        for outcome in outcomes {
            assert!(outcome.output_paths().is_empty());
            let error = outcome.error().expect("every entry of a stopped aggregate fails");
            if outcome.input_path == *offender {
                assert_eq!(error.kind, ErrorKind::LimitExceeded { limit }, "{}", error.message);
                assert!(error.message.contains(recorded_value), "{} should state {recorded_value}", error.message);
            } else {
                assert_eq!(error.message, stopped);
            }
        }
        assert!(folder_entries(folder).is_empty(), "nothing is saved: {:?}", folder_entries(folder));
    }

    #[test]
    fn creation_tools_save_into_the_chosen_folder_and_number_every_collision() {
        use crate::kit::images::tools::TiffPageRef;
        let root = sandbox("creation-chosen-folder");
        let sources = root.join("sources");
        std::fs::create_dir_all(&sources).unwrap();
        let logo = sources.join("logo.png"); write_png(&logo, 40, 3);
        let second = sources.join("second.png"); write_png(&second, 40, 90);
        let animated = sources.join("spinner.gif");
        std::fs::write(&animated, crate::kit::common::limits::fixtures::gif_with_frames(4, 4, 2)).unwrap();
        let scan = sources.join("scan.tiff"); gray_tiff(&scan, 2);
        let fax = sources.join("fax.tiff"); gray_tiff(&fax, 1);
        let originals = [&logo, &second, &animated, &scan, &fax].map(|path| (path.clone(), std::fs::read(path).unwrap()));
        let chosen = location(&root, "chosen");
        let OutputLocation::CustomFolder(folder) = chosen.clone() else { unreachable!() };

        for run in 0..2 {
            let icons = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), icon_request(vec![logo.clone()], vec![16], chosen.clone())));
            assert!(icons[0].error().is_none(), "{:?}", icons[0].error());
            let gif = assert_aggregate_success("Create GIF", &[logo.clone(), second.clone()], run_create_gif(&gif_request(vec![logo.clone(), second.clone()], chosen.clone())));
            let frames = tauri::async_runtime::block_on(extract_gif_frames(RunEvents::silent(), GifExtractRequest { paths: vec![animated.clone()], output_location: chosen.clone() }));
            assert!(frames[0].error().is_none(), "{:?}", frames[0].error());
            let split = run_split_tiff_pages(&RunEvents::silent(), tiff_request(TiffMode::Split, vec![scan.clone()], None, chosen.clone()));
            assert!(split[0].error().is_none(), "{:?}", split[0].error());
            let order = vec![TiffPageRef { path: fax.clone(), page: 0 }, TiffPageRef { path: scan.clone(), page: 1 }];
            let combined = assert_aggregate_success("Combine TIFF", &[scan.clone(), fax.clone()], run_combine_tiff_pages(&tiff_request(TiffMode::Combine, vec![scan.clone(), fax.clone()], Some(order), chosen.clone())));
            let tail = if run == 0 { String::new() } else { format!("-{run}") };
            let name = |path: &PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(icons[0].output_paths(), [folder.join(format!("logo-icons{tail}"))], "run {run}: the icon folder lands in the chosen folder");
            assert!(icons[0].output_paths()[0].join("custom").is_dir());
            assert_eq!(name(&gif[0]), format!("logo-animated{tail}.gif"));
            assert_eq!(frames[0].output_paths().iter().map(name).collect::<Vec<_>>(), [format!("spinner-frame-001{tail}.png"), format!("spinner-frame-002{tail}.png"), format!("spinner-timings{tail}.json")]);
            assert_eq!(split[0].output_paths().iter().map(name).collect::<Vec<_>>(), [format!("scan-page-01{tail}.tif"), format!("scan-page-02{tail}.tif")]);
            assert_eq!(name(&combined[0]), format!("scan-combined{tail}.tif"));
            for output in [&gif[0], &combined[0]].into_iter().chain(frames[0].output_paths()).chain(split[0].output_paths()) {
                assert_eq!(output.parent(), Some(folder.as_path()), "{} lands in the chosen folder", output.display());
            }
        }
        assert_eq!(std::fs::read_dir(&sources).unwrap().count(), originals.len(), "nothing is written next to the originals");
        for (path, bytes) in originals { assert_eq!(std::fs::read(&path).unwrap(), bytes, "{} must stay byte-identical", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn app_icon_set_stops_a_master_over_its_limits_and_the_rest_continue() {
        use crate::kit::common::limits::fixtures::png_header;
        let root = sandbox("limit-icon-set");
        let good = root.join("good.png"); write_png(&good, 32, 9);
        let oversized = root.join("oversized.png"); sparse_file(&oversized, &png_header(64, 64), 250_000_001);
        let expanding = root.join("expanding.png"); std::fs::write(&expanding, png_header(11_200, 11_200)).unwrap();
        let originals = [Original::of(&good), Original::of(&oversized), Original::of(&expanding)];
        for (offender, limit, value, name) in [(&oversized, LimitKind::FileSize, "250 MB", "size"), (&expanding, LimitKind::Decompression, "500 MB", "expansion")] {
            let outcomes = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), icon_request(vec![offender.clone(), good.clone()], vec![16], location(&root, name))));
            assert_only_offender_limited(&outcomes, offender, limit, value);
            assert_eq!(folder_entries(&root.join(name)), ["good-icons"]);
        }
        // 3,000 to 3,100 pixels is 101 sizes and about 3.8 GB of icons, over the 2 GB a run may make for one master.
        let outcomes = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), icon_request(vec![good.clone()], (3_000..=3_100).collect(), location(&root, "output"))));
        let error = outcomes[0].error().expect("an icon set over the output limit fails");
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::OutputSize }, "{}", error.message);
        assert_eq!(error.message, "Would make more than 2 GB of image data, over the limit for one icon set. Use fewer or smaller sizes and try again.");
        assert!(folder_entries(&root.join("output")).is_empty(), "no icon folder is reserved");
        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn extract_gif_frames_stops_a_gif_over_its_limits_and_the_rest_continue() {
        use crate::kit::common::limits::fixtures::gif_with_frames;
        let root = sandbox("limit-gif-extract");
        let good = root.join("good.gif"); std::fs::write(&good, gif_with_frames(4, 4, 2)).unwrap();
        let oversized = root.join("oversized.gif"); sparse_file(&oversized, &gif_with_frames(4, 4, 2), 250_000_001);
        let long = root.join("long.gif"); std::fs::write(&long, gif_with_frames(4, 4, 1_001)).unwrap();
        let wide = root.join("wide.gif"); std::fs::write(&wide, gif_with_frames(12_000, 12_000, 1)).unwrap();
        // 501 full 1,000 × 1,000 frames hold about 2.004 GB, over the 2 GB the frames of one GIF may make.
        let heavy = root.join("heavy.gif"); std::fs::write(&heavy, gif_with_frames(1_000, 1_000, 501)).unwrap();
        let originals = [&good, &oversized, &long, &wide, &heavy].map(Original::of);
        for (offender, limit, value, name) in [
            (&oversized, LimitKind::FileSize, "250 MB", "size"),
            (&long, LimitKind::PageCount, "More than 1,000 frames", "frames"),
            (&wide, LimitKind::Decompression, "500 MB", "expansion"),
            (&heavy, LimitKind::OutputSize, "Would make more than 2 GB of image data, over the limit for one GIF.", "output"),
        ] {
            let outcomes = tauri::async_runtime::block_on(extract_gif_frames(RunEvents::silent(), GifExtractRequest { paths: vec![offender.clone(), good.clone()], output_location: location(&root, name) }));
            assert_only_offender_limited(&outcomes, offender, limit, value);
            assert_eq!(folder_entries(&root.join(name)), ["good-frame-001.png", "good-frame-002.png", "good-timings.json"], "{name}");
        }
        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tiff_split_stops_a_tiff_over_its_limits_and_the_rest_continue() {
        let root = sandbox("limit-tiff-split");
        let good = root.join("good.tiff"); gray_tiff(&good, 2);
        let oversized = root.join("oversized.tiff"); sparse_file(&oversized, &std::fs::read(&good).unwrap(), 250_000_001);
        let long = root.join("long.tiff"); gray_tiff(&long, 1_001);
        let originals = [&good, &oversized, &long].map(Original::of);
        for (offender, limit, value, name) in [(&oversized, LimitKind::FileSize, "250 MB", "size"), (&long, LimitKind::PageCount, "More than 1,000 pages", "pages")] {
            let outcomes = run_split_tiff_pages(&RunEvents::silent(), tiff_request(TiffMode::Split, vec![offender.clone(), good.clone()], None, location(&root, name)));
            assert_only_offender_limited(&outcomes, offender, limit, value);
            assert_eq!(folder_entries(&root.join(name)), ["good-page-01.tif", "good-page-02.tif"], "{name}");
        }
        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn create_gif_and_tiff_combine_stop_at_their_limits_and_save_nothing() {
        use crate::kit::common::limits::fixtures::png_header;
        use crate::kit::images::tools::TiffPageRef;
        let root = sandbox("limit-creation-aggregates");
        let frames_folder = root.join("frames");
        std::fs::create_dir_all(&frames_folder).unwrap();
        let frame = |index: usize| frames_folder.join(format!("frame-{index:04}.png"));
        for index in 0..=1_000 { write_png(&frame(index), 1, index as u8); }
        let first = frame(0);
        let oversized = root.join("oversized.png"); sparse_file(&oversized, &png_header(4, 4), 250_000_001);
        let canvas = root.join("canvas.png");
        image::RgbaImage::from_pixel(800, 700, Rgba([9, 8, 7, 255])).save(&canvas).unwrap();
        let half = root.join("half.tiff"); gray_tiff(&half, 501);
        let other_half = root.join("other-half.tiff"); gray_tiff(&other_half, 501);
        let tiff_oversized = root.join("oversized.tiff"); sparse_file(&tiff_oversized, &std::fs::read(&half).unwrap(), 250_000_001);
        let originals = [&first, &canvas, &oversized, &half, &other_half, &tiff_oversized].map(Original::of);

        // Frame 1,001 is one past the 1,000 frames a GIF may hold, so the run stops on it before reading any frame.
        let paths = (0..=1_000).map(frame).collect::<Vec<_>>();
        let out = location(&root, "gif-frames");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_create_gif(&gif_request(paths.clone(), out)));
        assert_aggregate_limited(&outcomes, &paths, &paths[1_000], LimitKind::PageCount, "More than 1,000 frames, over the limit for one GIF.", &folder);

        // Frame 1 sets an 800 × 700 canvas, so 1,000 frames would hold about 2.24 GB.
        let paths = std::iter::once(canvas.clone()).chain((1..1_000).map(frame)).collect::<Vec<_>>();
        let out = location(&root, "gif-output");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_create_gif(&gif_request(paths.clone(), out)));
        assert_aggregate_limited(&outcomes, &paths, &canvas, LimitKind::OutputSize, "Would make more than 2 GB of image data, over the limit for one GIF.", &folder);

        let paths = vec![first.clone(), oversized.clone()];
        let out = location(&root, "gif-size");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_create_gif(&gif_request(paths.clone(), out)));
        assert_aggregate_limited(&outcomes, &paths, &oversized, LimitKind::FileSize, "250 MB", &folder);

        let paths = vec![half.clone(), other_half.clone()];
        let out = location(&root, "tiff-pages");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&tiff_request(TiffMode::Combine, paths.clone(), None, out)));
        assert_aggregate_limited(&outcomes, &paths, &other_half, LimitKind::PageCount, "More than 1,000 pages, over the limit for one TIFF.", &folder);

        let order = (0..1_001).map(|index| TiffPageRef { path: if index < 501 { half.clone() } else { other_half.clone() }, page: index % 501 }).collect();
        let out = location(&root, "tiff-order");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&tiff_request(TiffMode::Combine, paths.clone(), Some(order), out)));
        assert_aggregate_limited(&outcomes, &paths, &other_half, LimitKind::PageCount, "More than 1,000 pages", &folder);

        let paths = vec![half.clone(), tiff_oversized.clone()];
        let out = location(&root, "tiff-size");
        let OutputLocation::CustomFolder(folder) = out.clone() else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(run_combine_tiff_pages(&tiff_request(TiffMode::Combine, paths.clone(), None, out)));
        assert_aggregate_limited(&outcomes, &paths, &tiff_oversized, LimitKind::FileSize, "250 MB", &folder);

        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_past_its_time_limit_fails_alone_and_others_finish() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = sandbox("limit-time");
        let slow = root.join("slow.pdf");
        let good = root.join("good.pdf");
        make_extract_pdf(&slow, &[(false, true)]);
        make_extract_pdf(&good, &[(false, true)]);
        let originals = [std::fs::read(&slow).unwrap(), std::fs::read(&good).unwrap()];
        let request = Arc::new(extract_request(vec![slow.clone(), good.clone()], ExtractMode::Images, None, location(&root, "out")));
        let released = Arc::new(AtomicBool::new(false));
        let limits = crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(1), ..crate::kit::common::limits::recorded("extract_from_pdf").unwrap() };
        let job_released = Arc::clone(&released);
        let job_slow = slow.clone();
        let outcomes = BatchRunner::run_with_limits(&RunEvents::silent(), "extract_from_pdf", request.paths.clone(), &request.output_location, Some(limits), &request, move |request, path| {
            while path == job_slow && !job_released.load(Ordering::SeqCst) { std::thread::sleep(std::time::Duration::from_millis(10)); }
            remaining::extract(request, path)
        });
        released.store(true, Ordering::SeqCst);
        assert_eq!([std::fs::read(&slow).unwrap(), std::fs::read(&good).unwrap()], originals);
        assert_only_offender_limited(&outcomes, &slow, LimitKind::Time, "1 second");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The PDF Details tools: Privacy Check, Edit Properties (reading and saving) and Unlock, which also removes restrictions.
    #[derive(Clone, Copy, Debug)]
    enum DetailsTool { Privacy, ReadProperties, EditProperties, Unlock }

    impl DetailsTool {
        const ALL: [DetailsTool; 4] = [DetailsTool::Privacy, DetailsTool::ReadProperties, DetailsTool::EditProperties, DetailsTool::Unlock];

        fn command(self) -> &'static str {
            match self {
                DetailsTool::Privacy => "inspect_pdf_privacy",
                DetailsTool::ReadProperties | DetailsTool::EditProperties => "edit_pdf_properties",
                DetailsTool::Unlock => "remove_password",
            }
        }

        fn saves(self) -> bool { matches!(self, DetailsTool::EditProperties | DetailsTool::Unlock) }

        /// A file the tool handles: a plain PDF, or for Unlock one with print and copy restrictions.
        fn good_input(self, root: &PathBuf) -> PathBuf {
            let good = root.join("good.pdf");
            match self {
                DetailsTool::Unlock => std::fs::write(&good, crate::kit::password::tests::pdf(Some(("owner-secret", "")))).unwrap(),
                _ => make_pdf(&good, 1),
            }
            good
        }

        fn edit_request(paths: &[PathBuf], root: &PathBuf) -> properties::EditPropertiesRequest {
            serde_json::from_value(serde_json::json!({ "paths": paths, "patch": { "title": { "action": "set", "value": "Hardened" } }, "outputLocation": location(root, "out") })).unwrap()
        }

        fn password_request(paths: &[PathBuf], root: &PathBuf) -> PasswordRequest {
            PasswordRequest { paths: paths.to_vec(), password: String::new(), password_overrides: Default::default(), output_location: location(root, "out") }
        }

        /// Runs the tool's command with its recorded limits.
        fn run(self, root: &PathBuf, paths: Vec<PathBuf>) -> Vec<JobOutcome> {
            let events = RunEvents::silent();
            tauri::async_runtime::block_on(async move {
                match self {
                    DetailsTool::Privacy => inspect_pdf_privacy(events, privacy::PrivacyRequest { paths, passwords: Default::default() }).await,
                    DetailsTool::ReadProperties => read_pdf_properties(events, properties::ReadPropertiesRequest { paths, passwords: Default::default() }).await,
                    DetailsTool::EditProperties => edit_pdf_properties(events, Self::edit_request(&paths, root)).await,
                    DetailsTool::Unlock => remove_password(events, Self::password_request(&paths, root)).await,
                }
            })
        }

        /// Runs the tool's job with `limits`, holding `slow` until `released` is set.
        fn run_holding(self, root: &PathBuf, paths: Vec<PathBuf>, limits: crate::kit::common::limits::ToolLimits, slow: PathBuf, released: Arc<std::sync::atomic::AtomicBool>) -> Vec<JobOutcome> {
            let hold = move |path: &PathBuf| { while *path == slow && !released.load(std::sync::atomic::Ordering::SeqCst) { std::thread::sleep(std::time::Duration::from_millis(10)); } };
            let events = RunEvents::silent();
            let command = self.command();
            match self {
                DetailsTool::Privacy => {
                    let request = Arc::new(privacy::PrivacyRequest { paths: paths.clone(), passwords: Default::default() });
                    BatchRunner::inspect_with_limits(&events, command, paths, Some(limits), &request, move |request, path| { hold(&path); privacy::inspect_job(request, path) })
                }
                DetailsTool::ReadProperties => {
                    let request = Arc::new(properties::ReadPropertiesRequest { paths: paths.clone(), passwords: Default::default() });
                    BatchRunner::inspect_with_limits(&events, command, paths, Some(limits), &request, move |request, path| { hold(&path); properties::read_job(request, path) })
                }
                DetailsTool::EditProperties => {
                    let request = Arc::new(Self::edit_request(&paths, root));
                    BatchRunner::run_with_limits(&events, command, paths, &request.output_location, Some(limits), &request, move |request, path| { hold(&path); properties::edit_job(request, path) })
                }
                DetailsTool::Unlock => {
                    let request = Arc::new(Self::password_request(&paths, root));
                    BatchRunner::run_with_limits(&events, command, paths, &request.output_location, Some(limits), &request, move |request, path| {
                        hold(&path);
                        let password = request.password_for(&path);
                        PasswordProcessor::remove_password(path, password, &request.output_location)
                    })
                }
            }
        }
    }

    /// Runs `tool` on `offender` beside a file it handles, and checks the offender alone fails with `expected` while
    /// the other file succeeds and both originals stay byte-identical.
    fn assert_details_offender_fails_alone(tool: DetailsTool, root: &PathBuf, offender: &PathBuf, expected: ErrorKind, message: &str, run: impl FnOnce(Vec<PathBuf>) -> Vec<JobOutcome>) {
        let good = tool.good_input(root);
        let originals = [std::fs::read(offender).unwrap(), std::fs::read(&good).unwrap()];
        let outcomes = run(vec![offender.clone(), good.clone()]);
        assert_eq!([std::fs::read(offender).unwrap(), std::fs::read(&good).unwrap()], originals, "{tool:?} modified an original");
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), vec![offender.clone(), good.clone()], "{tool:?}");
        let error = outcomes[0].error().unwrap_or_else(|| panic!("{tool:?} must fail {}", offender.display()));
        assert_eq!(error.kind, expected, "{tool:?}: {}", error.message);
        assert!(error.message.contains(message), "{tool:?}: {} should contain {message}", error.message);
        assert!(outcomes[0].output_paths().is_empty(), "{tool:?} saved output for the failed file");
        assert!(outcomes[1].error().is_none(), "{tool:?}: the other file must still succeed: {}", outcomes[1].error().cloned().unwrap_or_default());
        if tool.saves() {
            assert_eq!(outcomes[1].output_paths().len(), 1, "{tool:?}");
            assert!(outcomes[1].output_paths()[0].is_file(), "{tool:?}");
        } else {
            assert!(outcomes[1].output_paths().is_empty(), "{tool:?} is read-only");
            assert!(!outcomes[1].detail.is_empty(), "{tool:?} returns a report for the good file");
        }
    }

    #[test]
    fn a_pdf_details_batch_with_more_files_than_cores_finishes_every_file() {
        // Each file waits on its own job thread, and lopdf parses on rayon; waiting on rayon workers once starved those
        // parses, so a batch of as many files as cores ran every file out to its time limit.
        let root = sandbox("details-many-files");
        let paths = (0..rayon::current_num_threads() * 3 + 1).map(|i| { let path = root.join(format!("file-{i}.pdf")); make_pdf(&path, 3); path }).collect::<Vec<_>>();
        let request = Arc::new(privacy::PrivacyRequest { paths: paths.clone(), passwords: Default::default() });
        let limits = crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(30), ..crate::kit::common::limits::recorded("inspect_pdf_privacy").unwrap() };
        let outcomes = BatchRunner::inspect_with_limits(&RunEvents::silent(), "inspect_pdf_privacy", paths.clone(), Some(limits), &request, privacy::inspect_job);
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        for outcome in &outcomes { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn every_pdf_details_tool_records_the_shared_pdf_limits() {
        for tool in DetailsTool::ALL {
            let limits = crate::kit::common::limits::recorded(tool.command()).unwrap_or_else(|| panic!("{tool:?} has recorded limits"));
            assert_eq!(limits.max_bytes, 1_000_000_000, "{tool:?}");
            assert_eq!(limits.max_pages, Some(5_000), "{tool:?}");
            assert_eq!(limits.max_expanded_bytes, 500_000_000, "{tool:?}");
            assert_eq!(limits.max_duration, std::time::Duration::from_secs(300), "{tool:?}");
        }
    }

    #[test]
    fn every_pdf_details_tool_fails_a_pdf_over_the_size_limit_alone() {
        for tool in DetailsTool::ALL {
            let root = sandbox(&format!("details-size-{tool:?}"));
            let offender = root.join("oversized.pdf");
            std::fs::write(&offender, b"%PDF-1.7\n").unwrap();
            std::fs::OpenOptions::new().write(true).open(&offender).unwrap().set_len(1_000_000_001).unwrap();
            let (len, modified) = { let metadata = std::fs::metadata(&offender).unwrap(); (metadata.len(), metadata.modified().unwrap()) };
            let good = tool.good_input(&root);
            let good_bytes = std::fs::read(&good).unwrap();
            let outcomes = tool.run(&root, vec![offender.clone(), good.clone()]);
            let metadata = std::fs::metadata(&offender).unwrap();
            assert_eq!((metadata.len(), metadata.modified().unwrap()), (len, modified), "{tool:?} modified the oversized original");
            assert_eq!(std::fs::read(&good).unwrap(), good_bytes, "{tool:?} modified the good original");
            let error = outcomes[0].error().expect("the oversized PDF fails");
            assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::FileSize }, "{tool:?}: {}", error.message);
            assert!(error.message.contains("Larger than the 1 GB limit for one PDF."), "{tool:?}: {}", error.message);
            assert!(outcomes[1].error().is_none(), "{tool:?}: {:?}", outcomes[1].error());
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn every_pdf_details_tool_fails_a_pdf_over_the_page_limit_alone() {
        for tool in DetailsTool::ALL {
            let root = sandbox(&format!("details-pages-{tool:?}"));
            let offender = root.join("long.pdf");
            make_pdf(&offender, 5_001);
            assert_details_offender_fails_alone(tool, &root, &offender, ErrorKind::LimitExceeded { limit: LimitKind::PageCount }, "More than 5,000 pages, over the limit for one PDF.", |paths| tool.run(&root, paths));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn every_pdf_details_tool_fails_a_pdf_expanding_past_the_limit_alone() {
        use crate::kit::common::limits::fixtures::{pdf_with_stream, zlib_of_zeros};
        let bomb = pdf_with_stream(&zlib_of_zeros(500_000_001));
        for tool in DetailsTool::ALL {
            let root = sandbox(&format!("details-expansion-{tool:?}"));
            let offender = root.join("bomb.pdf");
            std::fs::write(&offender, &bomb).unwrap();
            assert_details_offender_fails_alone(tool, &root, &offender, ErrorKind::LimitExceeded { limit: LimitKind::Decompression }, "500 MB", |paths| tool.run(&root, paths));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn every_pdf_details_tool_fails_a_pdf_past_its_time_limit_alone() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // Five seconds leaves the good file room under a loaded test run; the tools run side by side to keep it short.
        std::thread::scope(|scope| {
            for tool in DetailsTool::ALL {
                scope.spawn(move || {
                    let root = sandbox(&format!("details-time-{tool:?}"));
                    let offender = root.join("slow.pdf");
                    make_pdf(&offender, 1);
                    let limits = crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(5), ..crate::kit::common::limits::recorded(tool.command()).unwrap() };
                    let released = Arc::new(AtomicBool::new(false));
                    assert_details_offender_fails_alone(tool, &root, &offender, ErrorKind::LimitExceeded { limit: LimitKind::Time }, "5 seconds", |paths| {
                        let outcomes = tool.run_holding(&root, paths, limits, offender.clone(), Arc::clone(&released));
                        released.store(true, Ordering::SeqCst);
                        outcomes
                    });
                    let _ = std::fs::remove_dir_all(root);
                });
            }
        });
    }

    #[test]
    fn every_pdf_details_tool_fails_a_damaged_pdf_alone() {
        for tool in DetailsTool::ALL {
            let root = sandbox(&format!("details-damaged-{tool:?}"));
            let offender = root.join("damaged.pdf");
            std::fs::write(&offender, b"%PDF-1.7 not really a PDF").unwrap();
            assert_details_offender_fails_alone(tool, &root, &offender, ErrorKind::Processing, "", |paths| tool.run(&root, paths));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    fn assert_merge_stopped_by(outcomes: &[JobOutcome], paths: &[PathBuf], offender: &PathBuf, output: &PathBuf, message: &str) {
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), paths);
        for outcome in outcomes {
            let error = outcome.error().expect("every merge input fails");
            assert!(outcome.output_paths().is_empty());
            if outcome.input_path == *offender {
                assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::PageCount }, "{}", error.message);
                assert!(error.message.contains(message), "{} should contain {message}", error.message);
            } else {
                assert_eq!(error.kind, ErrorKind::Processing);
                let name = offender.file_name().unwrap().to_string_lossy();
                assert!(error.message.contains(&format!("Stopped because {name} failed")), "{}", error.message);
            }
        }
        assert_eq!(std::fs::read_dir(output).unwrap().count(), 0, "no merged output is published");
    }

    #[test]
    fn a_merge_crossing_the_recorded_page_total_fails_on_the_input_that_crossed_it() {
        let root = sandbox("limit-merge-total");
        let paths = ["first", "crosses", "last"].map(|stem| root.join(format!("{stem}.pdf"))).to_vec();
        for (path, pages) in paths.iter().zip([2_500, 2_501, 1]) { make_pdf(path, pages); }
        let originals = paths.iter().map(Original::of).collect::<Vec<_>>();
        let output = root.join("out");
        let outcomes = tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: paths.clone(), output_location: location(&root, "out"), output_path: None }));
        for original in &originals { original.assert_untouched(); }
        assert_eq!(crate::kit::common::limits::recorded("merge_pdfs").unwrap().max_pages, Some(5_000));
        assert_merge_stopped_by(&outcomes, &paths, &paths[1], &output, "Adding crosses.pdf takes the merged PDF past 5,000 pages, over the limit for one PDF.");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_merge_input_over_the_recorded_page_count_fails_the_merge_on_that_input() {
        let root = sandbox("limit-merge-input");
        let paths = vec![root.join("short.pdf"), root.join("long.pdf")];
        make_pdf(&paths[0], 1);
        make_pdf(&paths[1], 5_001);
        let output = root.join("out");
        let outcomes = tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: paths.clone(), output_location: location(&root, "out"), output_path: None }));
        assert_merge_stopped_by(&outcomes, &paths, &paths[1], &output, "More than 5,000 pages, over the limit for one PDF.");
        let _ = std::fs::remove_dir_all(root);
    }

    // Split takes one input per run, so a batch is a run per file into the same folder.
    #[test]
    fn a_split_batch_fails_only_the_pdf_over_the_recorded_page_count() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap();
        let root = sandbox("limit-split");
        let offender = root.join("long.pdf");
        let good = root.join("good.pdf");
        make_pdf(&offender, 5_001);
        make_pdf(&good, 2);
        let originals = [Original::of(&offender), Original::of(&good)];
        let output = location(&root, "out");
        let outcomes = [&offender, &good].into_iter().flat_map(|path| tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), SplitPdfRequest {
            paths: vec![path.clone()], mode: SplitMode::EveryN { pages: 1 }.into(), output_location: output.clone(),
        }))).collect::<Vec<_>>();
        for original in &originals { original.assert_untouched(); }
        assert_only_offender_limited(&outcomes, &offender, LimitKind::PageCount, "5,000");
        assert_eq!(outcomes[1].output_paths().len(), 2);
        assert_eq!(std::fs::read_dir(root.join("out")).unwrap().count(), 2, "only the good PDF's parts are written");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn every_registered_command_runs_with_real_fixtures_in_isolated_sandboxes() {
        let _split = remaining::tests::SPLIT_TEST_LOCK.lock().unwrap();
        let _guard = crate::kit::lock_process_env();
        let root = sandbox("all");
        let image = root.join("image.png"); write_png(&image, 256, 44);
        let image_two = root.join("image-two.png"); write_png(&image_two, 256, 88);
        let lossy_image = root.join("lossy-image.jpg");
        image::RgbImage::from_fn(64, 64, |x, y| {
            if (x / 2 + y / 2) % 2 == 0 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 255, 255]) }
        }).save_with_format(&lossy_image, image::ImageFormat::Jpeg).unwrap();
        let animated = root.join("animated.gif");
        {
            use image::codecs::gif::{GifEncoder, Repeat};
            use image::{Frame, RgbaImage};
            let file = std::fs::File::create(&animated).unwrap();
            let mut encoder = GifEncoder::new(file); encoder.set_repeat(Repeat::Infinite).unwrap();
            encoder.encode_frame(Frame::new(RgbaImage::from_pixel(256, 256, Rgba([255, 0, 0, 255])))).unwrap();
            encoder.encode_frame(Frame::new(RgbaImage::from_pixel(256, 256, Rgba([0, 0, 255, 255])))).unwrap();
        }
        let tiff = root.join("image.tiff"); image::open(&image).unwrap().save(&tiff).unwrap();
        let pdf = root.join("document.pdf"); make_pdf(&pdf, 2);
        let pdf_two = root.join("document-two.pdf"); make_pdf(&pdf_two, 1);
        // OCR skips pages that already have text, so it reads a scan whose words are only pixels.
        let scan = root.join("scan.pdf"); scanned_pdf(&scan, &[&["Toolbox page one"]]);
        let compressible_pdf = root.join("compressible.pdf"); make_compressible_pdf(&compressible_pdf);
        let plain_pdf_bytes = std::fs::read(&pdf).unwrap();
        let plain_image_bytes = std::fs::read(&image).unwrap();
        let plain_lossy_image_bytes = std::fs::read(&lossy_image).unwrap();
        let animated_bytes = std::fs::read(&animated).unwrap();
        let tiff_bytes = std::fs::read(&tiff).unwrap();
        let text = root.join("notes.txt"); std::fs::write(&text, b"Caf\xe9 notes\n\tindented line\n").unwrap();
        let text_bytes = std::fs::read(&text).unwrap();
        let markdown = root.join("release-notes.md"); std::fs::write(&markdown, "# Release notes\n\n| Step | Result |\n|---|---|\n| build | ok |\n\n```\ncargo test\n```\n\n![chart](image.png)\n\n![logo](https://example.com/logo.png)\n\nSee [the site](https://example.com).\n").unwrap();
        let markdown_bytes = std::fs::read(&markdown).unwrap();
        let rich_text = root.join("memo.rtf"); std::fs::write(&rich_text, r"{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f1 Arial;}}{\info{\title Team memo}}{\f1\b\fs32 Team memo\par}{\i Ship} the {\ul release}.\par\trowd\cellx2000\cellx4000\pard\intbl Owner\cell Date\cell\row\pard Done.\par}").unwrap();
        let rich_text_bytes = std::fs::read(&rich_text).unwrap();
        let word = root.join("brief.docx"); std::fs::write(&word, crate::kit::pdf::docx::fixtures::docx(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Project brief</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">Scope and </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>timeline</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>Phase</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Week</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#, &[("rIdStyles", "styles", "styles.xml", false)], &[("word/styles.xml", br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style></w:styles>"#)])).unwrap();
        let open_document = root.join("minutes.odt"); std::fs::write(&open_document, crate::kit::pdf::odt::fixtures::odt("", r#"<text:h text:outline-level="1">Meeting minutes</text:h><text:p>Agreed <text:span>actions</text:span></text:p><table:table><table:table-row><table:table-cell><text:p>Owner</text:p></table:table-cell><table:table-cell><text:p>Due</text:p></table:table-cell></table:table-row></table:table>"#, &[], &[])).unwrap();
        let workbook = root.join("budget.xlsx"); std::fs::write(&workbook, crate::kit::pdf::xlsx::fixtures::xlsx(&[("Budget", "visible", &crate::kit::pdf::xlsx::fixtures::sheet("", r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Quarter</t></is></c><c r="B1" t="inlineStr"><is><t>Spend</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Q1</t></is></c><c r="B2"><f>SUM(1,2)</f><v>3</v></c></row>"#, "")), ("Draft", "hidden", &crate::kit::pdf::xlsx::fixtures::sheet("", r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Scratch</t></is></c></row>"#, ""))], "", "", &[])).unwrap();
        let deck = root.join("launch-deck.pptx"); std::fs::write(&deck, crate::kit::pdf::pptx::fixtures::pptx((960, 540), &[
            crate::kit::pdf::pptx::fixtures::FixtureSlide { shapes: &crate::kit::pdf::pptx::fixtures::text_shape(Some("title"), (36, 24, 600, 60), "Launch plan", ""), notes: Some("Thank the team"), ..Default::default() },
            crate::kit::pdf::pptx::fixtures::FixtureSlide { shapes: &crate::kit::pdf::pptx::fixtures::text_shape(Some("title"), (36, 24, 600, 60), "Draft pricing", ""), hidden: true, ..Default::default() },
        ], &[])).unwrap();
        let table = root.join("orders.csv"); std::fs::write(&table, "Order;Customer;Note\n1001;\"Smith; Jo\";\"said \"\"hi\"\"\"\n1002;Lee;plain\n").unwrap();
        let table_bytes = std::fs::read(&table).unwrap();

        let protected = root.join("protected.pdf");
        let protected_result = protect_files(RunEvents::silent(), PasswordRequest { paths: vec![pdf.clone()], password: crate::kit::TEST_PASSWORD.into(), password_overrides: Default::default(), output_location: OutputLocation::AlongsideInput });
        let protected_output = assert_success("protect fixture", protected_result)[0].clone();
        std::fs::rename(protected_output, &protected).unwrap();

        let image_pdf = root.join("image-pdf.pdf");
        // Images to PDF embeds a JPEG as-is, which is the one kind of image PDF extraction returns without recompression.
        let photo = root.join("photo.jpg"); image::open(&image).unwrap().to_rgb8().save(&photo).unwrap();
        let image_pdf_request = ImagesToPdfRequest { layout: Default::default(), paths: vec![photo.clone()], output_location: OutputLocation::AlongsideInput, output_path: None };
        let image_pdf_result = run_images_to_pdf(&image_pdf_request);
        let image_pdf_output = assert_success("images-to-pdf fixture", image_pdf_result)[0].clone();
        std::fs::rename(image_pdf_output, &image_pdf).unwrap();

        let signature_size = tauri::async_runtime::block_on(inspect_signature_image(InspectPdfRequest { path: image.clone() })).unwrap();
        assert_eq!((signature_size.width, signature_size.height), (256, 256));
        assert!(tauri::async_runtime::block_on(inspect_signature_image(InspectPdfRequest { path: lossy_image.clone() })).is_ok());
        let refused = tauri::async_runtime::block_on(inspect_signature_image(InspectPdfRequest { path: tiff.clone() })).unwrap_err();
        assert!(refused.contains("Choose a PNG or JPG"), "{refused}");
        let mut outputs = Vec::new();
        let mut naming = Vec::new();
        let inspected_scene = tauri::async_runtime::block_on(inspect_pdf_scene(InspectPdfRequest { path: pdf.clone() })).unwrap();
        assert_eq!(inspected_scene.pages.len(), 2);
        let found = tauri::async_runtime::block_on(find_pdf_scene_text(FindPdfSceneTextRequest { path: pdf.clone(), query: "toolbox PAGE".into(), match_case: false })).unwrap();
        assert_eq!(found.iter().map(|found| (found.page_index, found.text.as_str())).collect::<Vec<_>>(), vec![(0, "Toolbox page"), (1, "Toolbox page")]);
        assert!(tauri::async_runtime::block_on(find_pdf_scene_text(FindPdfSceneTextRequest { path: pdf.clone(), query: "toolbox PAGE".into(), match_case: true })).unwrap().is_empty());
        let visual_scene: scene::PdfScene = serde_json::from_value(serde_json::json!({ "pages": [
            { "sourceIndex": 0, "width": 612, "height": 792, "rotation": 0, "crop": null, "objects": [
                { "kind": "highlight", "rect": { "x": 65, "y": 62, "width": 200, "height": 30 }, "text": "", "fontSize": 18, "color": "#FFD700", "opacity": 0.35 },
                { "kind": "text", "rect": { "x": 72, "y": 150, "width": 360, "height": 40 }, "text": "Edited entirely on this device", "fontSize": 18, "color": "#1455AA", "opacity": 1 },
                { "kind": "shape", "rect": { "x": 65, "y": 145, "width": 380, "height": 50 }, "text": "", "fontSize": 18, "color": "#1455AA", "opacity": 1 },
                { "kind": "watermark", "rect": { "x": 0, "y": 0, "width": 612, "height": 792 }, "text": "", "fontSize": 18, "color": "#000000", "opacity": 1, "watermark": { "text": "PRIVATE DRAFT", "opacity": 40, "color": "#AAAAAA", "rotation": -45 }, "layer": "behind", "pageRange": "all" },
                { "kind": "signature", "rect": { "x": 90, "y": 580, "width": 200, "height": 50 }, "text": "", "fontSize": 18, "color": "#202020", "opacity": 1, "signatureMode": "image", "signaturePath": image, "pageRange": "1-2" },
                { "kind": "signature", "rect": { "x": 320, "y": 580, "width": 200, "height": 50 }, "text": "A. Signer", "fontSize": 18, "color": "#1A3A8F", "opacity": 1, "signatureMode": "text" }
            ] },
            { "sourceIndex": null, "width": 612, "height": 792, "rotation": 90, "crop": {"x": 20, "y": 20, "width": 550, "height": 700}, "objects": [
                { "kind": "text", "rect": { "x": 72, "y": 100, "width": 350, "height": 40 }, "text": "New page in the same session", "fontSize": 18, "color": "#202020", "opacity": 1 }
            ] }
        ] })).unwrap();
        let rendered_scene = tauri::async_runtime::block_on(run_preview_pdf_scene(scene::PreviewRequest { path: pdf.clone(), scene: visual_scene.clone(), page_index: 0, sections: Default::default() }, no_packs())).unwrap();
        assert!(rendered_scene.data_url.starts_with("data:image/png;base64,"));
        let rendered_scene_pages = tauri::async_runtime::block_on(run_preview_pdf_scene_pages(scene::PreviewPagesRequest { path: pdf.clone(), scene: visual_scene.clone(), page_indices: vec![1, 0], sections: Default::default() }, no_packs())).unwrap();
        assert_eq!(rendered_scene_pages.iter().map(|preview| preview.page_index).collect::<Vec<_>>(), vec![1, 0]);
        assert!(rendered_scene_pages.iter().all(|preview| preview.preview.data_url.starts_with("data:image/png;base64,")));
        let wire = serde_json::to_value(&rendered_scene_pages).unwrap();
        assert_eq!(wire[0]["pageIndex"], 1);
        let preview = &wire[0]["preview"];
        let preview_width = preview["width"].as_u64().expect("preview width must be numeric");
        let preview_height = preview["height"].as_u64().expect("preview height must be numeric");
        assert!(preview_width > 0 && preview_height > 0, "preview dimensions must be positive");
        assert!(preview_width > preview_height, "a 90-degree page should preview in landscape orientation");
        assert!(preview["dataUrl"].as_str().is_some_and(|value| value.starts_with("data:image/png;base64,")));
        let thumbnails = tauri::async_runtime::block_on(render_pdf_source_thumbnails(scene::SourceThumbnailsRequest { path: pdf.clone(), page_indices: vec![1, 0] })).unwrap();
        let thumbnail_wire = serde_json::to_value(&thumbnails).unwrap();
        assert_eq!(thumbnail_wire.as_array().unwrap().iter().map(|item| item["pageIndex"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1, 0]);
        for item in thumbnail_wire.as_array().unwrap() {
            assert!(item["error"].is_null(), "thumbnail failed: {}", item["error"]);
            assert!(item["thumbnail"]["dataUrl"].as_str().is_some_and(|value| value.starts_with("data:image/png;base64,")));
            assert!(item["thumbnail"]["width"].as_u64().unwrap() <= 320 && item["thumbnail"]["height"].as_u64().unwrap() <= 320);
        }
        let out_of_range = tauri::async_runtime::block_on(render_pdf_source_thumbnails(scene::SourceThumbnailsRequest { path: pdf.clone(), page_indices: vec![2] })).err().expect("an out-of-range page must be rejected");
        assert!(matches!(out_of_range.kind, ErrorKind::InvalidInput), "kind: {:?}", out_of_range.kind);
        assert_eq!(std::fs::read(&pdf).unwrap(), plain_pdf_bytes, "thumbnails must not change the source PDF");
        if pdftotext_available() {
            let classify = || tauri::async_runtime::block_on(classify_pdf_blank_pages(scene::BlankPagesRequest { path: pdf.clone(), page_indices: vec![1, 0] })).unwrap();
            let blank_wire = serde_json::to_value(classify()).unwrap();
            assert_eq!(blank_wire, serde_json::json!([{ "pageIndex": 1, "blank": false, "note": null }, { "pageIndex": 0, "blank": false, "note": null }]));
            assert_eq!(serde_json::to_value(classify()).unwrap(), blank_wire, "blank-page classification must be deterministic");
        } else {
            let unavailable = tauri::async_runtime::block_on(classify_pdf_blank_pages(scene::BlankPagesRequest { path: pdf.clone(), page_indices: vec![0] })).err().expect("blank pages need pdftotext");
            assert!(matches!(unavailable.kind, ErrorKind::Unavailable), "kind: {:?}", unavailable.kind);
        }
        let blank_out_of_range = tauri::async_runtime::block_on(classify_pdf_blank_pages(scene::BlankPagesRequest { path: pdf.clone(), page_indices: vec![2] })).err().expect("an out-of-range page must be rejected");
        assert!(matches!(blank_out_of_range.kind, ErrorKind::InvalidInput), "kind: {:?}", blank_out_of_range.kind);
        assert_eq!(std::fs::read(&pdf).unwrap(), plain_pdf_bytes, "blank-page classification must not change the source PDF");
        let mixed_pdf = root.join("mixed.pdf");
        let formatted_folder = root.join("formatted pdf");
        let formatted_path = formatted_folder.join("Move-out checklist.pdf");
        let web_page = root.join("menu.html");
        let ebook = root.join("lighthouse.epub");
        let mut reruns: Reruns = Vec::new();
        outputs.extend(named(&mut naming, "export_pdf_scene", pdf.clone(), rerunnable(&mut reruns, "export_pdf_scene", || assert_success("PDF scene", run_export_pdf_scene(RunEvents::silent(), scene::ExportRequest { paths: vec![pdf.clone()], scene: visual_scene.clone(), output_location: OutputLocation::AlongsideInput, output_path: None, sections: Default::default() }, no_packs())))));
        outputs.extend(named(&mut naming, "remove_password", protected.clone(), rerunnable(&mut reruns, "remove_password", || assert_success("unlock", remove_password(RunEvents::silent(), PasswordRequest { paths: vec![protected.clone()], password: crate::kit::TEST_PASSWORD.into(), password_overrides: Default::default(), output_location: location(&root, "unlock") })))));
        outputs.extend(named(&mut naming, "bates_number_pdfs", pdf.clone(), rerunnable(&mut reruns, "bates_number_pdfs", || assert_success("bates", bates_number_pdfs(RunEvents::silent(), bates::BatesRequest { paths: vec![pdf.clone()], run: None, format: bates::BatesFormat { prefix: "HL".into(), suffix: String::new(), start: 1, digits: 6, position: bates::BatesPosition::BottomRight, font_family: None, font_size: 10. }, output_location: location(&root, "bates") })))));
        outputs.extend(named(&mut naming, "merge_pdfs", pdf.clone(), rerunnable(&mut reruns, "merge_pdfs", || assert_merge_success("merge", &[pdf.clone(), pdf_two.clone()], run_merge_pdfs(&MergePdfRequest { paths: vec![pdf.clone(), pdf_two.clone()], output_location: location(&root, "merge"), output_path: None })))));
        outputs.extend(named(&mut naming, "crop_pdf", pdf.clone(), rerunnable(&mut reruns, "crop_pdf", || assert_success("crop pdf", crop_pdf(RunEvents::silent(), CropPdfRequest { paths: vec![pdf.clone()], spec: CropSpec::Margins { top: 36.0, right: 18.0, bottom: 36.0, left: 18.0 }, scope: RangedPageScope::All, output_location: location(&root, "crop pdf") })))));
        outputs.extend(named(&mut naming, "resize_pdf", pdf.clone(), rerunnable(&mut reruns, "resize_pdf", || assert_success("resize pdf", resize_pdf(RunEvents::silent(), ResizePdfRequest { paths: vec![pdf.clone()], size: TargetSize::Preset("a4".into()), orientation: ResizeOrientation::Match, placement: ResizePlacement::Fit, scope: RangedPageScope::All, output_location: location(&root, "resize pdf") })))));
        outputs.extend(named(&mut naming, "protect_files", pdf_two.clone(), rerunnable(&mut reruns, "protect_files", || assert_success("lock", protect_files(RunEvents::silent(), PasswordRequest { paths: vec![pdf_two.clone()], password: crate::kit::TEST_OVERRIDE_PASSWORD.into(), password_overrides: Default::default(), output_location: location(&root, "protect") })))));
        outputs.extend(named(&mut naming, "images_to_pdf", image.clone(), rerunnable(&mut reruns, "images_to_pdf", || assert_aggregate_success("images to pdf", &[image.clone(), image_two.clone()], run_images_to_pdf(&ImagesToPdfRequest { layout: Default::default(), paths: vec![image.clone(), image_two.clone()], output_location: location(&root, "images to pdf"), output_path: None })))));
        outputs.extend(named(&mut naming, "pdf_to_images", pdf.clone(), rerunnable(&mut reruns, "pdf_to_images", || assert_success("pdf to images", pdf_to_images(RunEvents::silent(), PdfToImagesRequest { paths: vec![pdf.clone()], dpi: 72, format: "png".into(), page_range: None, pages: None, picks: Vec::new(), output_location: location(&root, "pdf to images") })))));
        let selected_image_outputs = rerunnable(&mut reruns, "pdf_to_images", || assert_success("pdf selected pages to images", pdf_to_images(RunEvents::silent(), PdfToImagesRequest { paths: vec![pdf.clone()], dpi: 72, format: "png".into(), page_range: None, pages: Some(vec![1]), picks: Vec::new(), output_location: location(&root, "pdf selected pages to images") })));
        assert_eq!(selected_image_outputs.len(), 1, "selected PDF page rendering must produce only the selected page");
        outputs.extend(named(&mut naming, "pdf_to_images", pdf.clone(), selected_image_outputs));
        make_extract_pdf(&mixed_pdf, &[(true, true)]);
        let mixed_pdf_bytes = std::fs::read(&mixed_pdf).unwrap();
        if pdftotext_available() {
            outputs.extend(named(&mut naming, "extract_from_pdf", pdf.clone(), rerunnable(&mut reruns, "extract_from_pdf", || assert_success("extract text from pdf", extract_from_pdf(RunEvents::silent(), extract_request(vec![pdf.clone()], ExtractMode::Text, None, location(&root, "extract text")))))));
            let both = rerunnable(&mut reruns, "extract_from_pdf", || assert_success("extract text and images from pdf", extract_from_pdf(RunEvents::silent(), extract_request(vec![mixed_pdf.clone()], ExtractMode::Both, None, location(&root, "extract both")))));
            assert_eq!(both, [root.join("extract both").join("mixed-text.txt"), root.join("extract both").join("mixed-images")], "Both saves the text file and the images folder together");
            outputs.extend(named(&mut naming, "extract_from_pdf", mixed_pdf.clone(), both));
        }
        // PDF to EPUB reads text in-process, so it needs no helper or pack.
        let epub = rerunnable(&mut reruns, "pdf_to_epub", || assert_success("pdf to epub", pdf_to_epub(RunEvents::silent(), to_epub::PdfToEpubRequest { paths: vec![pdf.clone()], output_location: location(&root, "pdf to epub"), remove_headers_and_footers: true, cover: to_epub::EpubCover::NoCover, title: None, author: None, page_range: None })));
        assert_eq!(epub, [root.join("pdf to epub").join("document.epub")], "PDF to EPUB names its book after the PDF with no suffix");
        outputs.extend(named(&mut naming, "pdf_to_epub", pdf.clone(), epub));
        std::fs::create_dir_all(&formatted_folder).unwrap();
        let formatted_pdf = rerunnable(&mut reruns, "create_formatted_pdf", || assert_aggregate_success("formatted pdf", std::slice::from_ref(&formatted_path), run_create_formatted_pdf(formatted_request(&formatted_path), no_packs())));
        assert_eq!(formatted_pdf, [formatted_path.clone()]);
        // The bold run is its own text object, which lopdf ends with a line break.
        assert!(lopdf::Document::load(&formatted_path).unwrap().extract_text(&[1]).unwrap().replace('\n', "").contains("Return the keys."));
        let formatted_files = std::fs::read_dir(&formatted_folder).unwrap().count();
        let formatted_preview = tauri::async_runtime::block_on(run_preview_formatted_pdf(formatted::FormattedPreviewRequest { document: formatted_request(&formatted_path).document }, no_packs())).unwrap();
        assert_eq!((formatted_preview.page_count, formatted_preview.pages.len()), (1, 1), "the preview has the saved PDF's one page");
        assert!(formatted_preview.pages[0].data_url.starts_with("data:image/png;base64,"));
        assert_eq!(std::fs::read_dir(&formatted_folder).unwrap().count(), formatted_files, "the preview writes no files");
        let font_choices = tauri::async_runtime::block_on(list_formatted_pdf_fonts()).unwrap();
        assert_eq!(font_choices.bundled, ["Liberation Sans", "Liberation Serif", "Liberation Mono", "Carlito", "Caladea", "DejaVu Sans"], "the picker lists the shared bundled fonts first");
        assert!(font_choices.system.iter().all(|family| !font_choices.bundled.contains(family)), "an installed font with a bundled name is listed once");
        outputs.extend(named(&mut naming, "create_formatted_pdf", formatted_path.clone(), formatted_pdf));
        let converted = rerunnable(&mut reruns, "convert_to_pdf", || assert_success("convert to pdf", convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [text.clone()], "outputLocation": location(&root, "convert to pdf"), "plainText": { "font": "monospace", "encoding": "detect", "wrapLines": true } }))));
        assert!(lopdf::Document::load(&converted[0]).unwrap().extract_text(&[1]).unwrap().contains("Caf\u{e9} notes"), "converted text must stay searchable");
        outputs.extend(named(&mut naming, "convert_to_pdf", text.clone(), converted));
        let markdown_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [markdown.clone()], "outputLocation": location(&root, "convert markdown to pdf"), "markdown": { "bodyFont": "sans", "codeStyle": "shaded", "tableOfContents": true } }))));
        assert_eq!(markdown_outcomes[0].detail, "2 pages. Remote content left out: 1 image from the internet wasn't loaded.", "{markdown_outcomes:?}");
        let converted_markdown = markdown_outcomes[0].output_paths().to_vec();
        let markdown_pdf = lopdf::Document::load(&converted_markdown[0]).unwrap();
        assert!(markdown_pdf.extract_text(&[1]).unwrap().contains("Contents"), "the table of contents comes first");
        let markdown_text = markdown_pdf.extract_text(&[2]).unwrap();
        assert!(["Release notes", "build", "cargo test", "the site"].iter().all(|expected| markdown_text.contains(expected)), "converted Markdown must stay searchable: {markdown_text}");
        assert!(markdown_pdf.catalog().unwrap().has(b"Outlines"), "headings become bookmarks");
        outputs.extend(named(&mut naming, "convert_to_pdf", markdown.clone(), converted_markdown));
        std::fs::write(root.join("menu.css"), "h1 { color: #ff0000 } body { background-color: #eeeeee }").unwrap();
        std::fs::write(&web_page, "<html><head><title>Menu</title><link rel=stylesheet href=menu.css><link rel=stylesheet href=https://example.com/site.css><script>document.write('SCRIPT RAN')</script></head><body><h1>Menu</h1><p>Soup <b>4</b></p><img src=https://example.com/photo.png alt=Photo></body></html>").unwrap();
        let web_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [web_page.clone()], "outputLocation": location(&root, "convert html to pdf"), "webPages": { "backgroundGraphics": true } }))));
        assert_eq!(web_outcomes[0].detail, "1 page. Remote content left out: 1 image and 1 stylesheet from the internet weren't loaded.", "{web_outcomes:?}");
        let converted_web_page = web_outcomes[0].output_paths().to_vec();
        let web_text = lopdf::Document::load(&converted_web_page[0]).unwrap().extract_text(&[1]).unwrap();
        assert!(["Menu", "Soup", "Photo"].iter().all(|expected| web_text.contains(expected)) && !web_text.contains("SCRIPT RAN"), "converted HTML must stay searchable without running scripts: {web_text}");
        outputs.extend(named(&mut naming, "convert_to_pdf", web_page.clone(), converted_web_page));
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in [
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/book.opf"/></rootfiles></container>"#),
            ("OEBPS/book.opf", r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Lighthouse</dc:title><dc:creator>Ada</dc:creator></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="one" href="one.xhtml" media-type="application/xhtml+xml"/><item id="two" href="two.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="one"/><itemref idref="two"/></spine></package>"#),
            ("OEBPS/nav.xhtml", r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="one.xhtml">Arrival</a></li><li><a href="two.xhtml">Departure</a></li></ol></nav></body></html>"#),
            ("OEBPS/one.xhtml", "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>Arrival</h1><p>The keeper lit the lamp.</p></body></html>"),
            ("OEBPS/two.xhtml", "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>Departure</h1><p>The ship sailed on.</p></body></html>"),
        ] {
            archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut archive, data.as_bytes()).unwrap();
        }
        std::fs::write(&ebook, archive.finish().unwrap().into_inner()).unwrap();
        let ebook_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [ebook.clone()], "outputLocation": location(&root, "convert epub to pdf"), "ebooks": { "pageSize": "a4", "fontScale": 100 } }))));
        assert_eq!(ebook_outcomes[0].detail, "2 pages.", "{ebook_outcomes:?}");
        let converted_ebook = ebook_outcomes[0].output_paths().to_vec();
        let ebook_pdf = lopdf::Document::load(&converted_ebook[0]).unwrap();
        assert!(ebook_pdf.extract_text(&[1]).unwrap().contains("keeper lit the lamp") && ebook_pdf.extract_text(&[2]).unwrap().contains("ship sailed on"), "each chapter starts its own searchable page");
        assert!(ebook_pdf.catalog().unwrap().has(b"Outlines"), "the table of contents becomes bookmarks");
        outputs.extend(named(&mut naming, "convert_to_pdf", ebook.clone(), converted_ebook));
        let rich_text_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [rich_text.clone()], "outputLocation": location(&root, "convert rich text to pdf") }))));
        assert_eq!(rich_text_outcomes[0].detail, "1 page.", "{rich_text_outcomes:?}");
        assert!(["Times New Roman", "Arial"].iter().all(|family| rich_text_outcomes[0].fonts.iter().any(|font| font.requested_family == *family)), "requested RTF fonts are reported: {rich_text_outcomes:?}");
        let converted_rich_text = rich_text_outcomes[0].output_paths().to_vec();
        let rich_text_text = lopdf::Document::load(&converted_rich_text[0]).unwrap().extract_text(&[1]).unwrap();
        assert!(["Team memo", "Ship", "release", "Owner", "Date", "Done."].iter().all(|expected| rich_text_text.contains(expected)), "converted RTF must stay searchable: {rich_text_text}");
        outputs.extend(named(&mut naming, "convert_to_pdf", rich_text.clone(), converted_rich_text));
        let word_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [word.clone()], "outputLocation": location(&root, "convert word to pdf") }))));
        assert_eq!(word_outcomes[0].detail, "1 page.", "{word_outcomes:?}");
        let converted_word = word_outcomes[0].output_paths().to_vec();
        let word_pdf = lopdf::Document::load(&converted_word[0]).unwrap();
        let word_text = word_pdf.extract_text(&[1]).unwrap();
        assert!(["Project brief", "Scope and", "timeline", "Phase", "Week"].iter().all(|expected| word_text.contains(expected)), "converted DOCX must stay searchable: {word_text}");
        assert!(word_pdf.catalog().unwrap().has(b"Outlines"), "Word headings become bookmarks");
        outputs.extend(named(&mut naming, "convert_to_pdf", word.clone(), converted_word));
        let odt_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [open_document.clone()], "outputLocation": location(&root, "convert odt to pdf") }))));
        assert_eq!(odt_outcomes[0].detail, "1 page.", "{odt_outcomes:?}");
        let converted_odt = odt_outcomes[0].output_paths().to_vec();
        let odt_pdf = lopdf::Document::load(&converted_odt[0]).unwrap();
        let odt_text = odt_pdf.extract_text(&[1]).unwrap();
        assert!(["Meeting minutes", "Agreed", "actions", "Owner", "Due"].iter().all(|expected| odt_text.contains(expected)), "converted ODT must stay searchable: {odt_text}");
        assert!(odt_pdf.catalog().unwrap().has(b"Outlines"), "ODT headings become bookmarks");
        outputs.extend(named(&mut naming, "convert_to_pdf", open_document.clone(), converted_odt));
        let sheet_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [workbook.clone()], "outputLocation": location(&root, "convert xlsx to pdf"), "spreadsheets": { "sheets": "visible", "printAreas": true, "fitToWidth": true } }))));
        assert_eq!(sheet_outcomes[0].detail, "1 page. 1 sheet. 1 hidden sheet left out.", "{sheet_outcomes:?}");
        let converted_sheet = sheet_outcomes[0].output_paths().to_vec();
        let sheet_text = lopdf::Document::load(&converted_sheet[0]).unwrap().extract_text(&[1]).unwrap();
        assert!(["Quarter", "Spend", "Q1", "3"].iter().all(|expected| sheet_text.contains(expected)) && !sheet_text.contains("Scratch") && !sheet_text.contains("SUM"), "converted XLSX shows stored values of visible sheets: {sheet_text}");
        outputs.extend(named(&mut naming, "convert_to_pdf", workbook.clone(), converted_sheet));
        let deck_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [deck.clone()], "outputLocation": location(&root, "convert pptx to pdf"), "presentations": { "speakerNotes": true, "hiddenSlides": false } }))));
        assert_eq!(deck_outcomes[0].detail, "2 pages. 1 slide. 1 hidden slide left out.", "{deck_outcomes:?}");
        let converted_deck = deck_outcomes[0].output_paths().to_vec();
        let deck_pdf = lopdf::Document::load(&converted_deck[0]).unwrap();
        let deck_text = deck_pdf.extract_text(&[1, 2]).unwrap();
        assert!(["Launch plan", "Speaker notes", "Thank the team"].iter().all(|expected| deck_text.contains(expected)) && !deck_text.contains("Draft pricing"), "converted PPTX prints visible slides and their notes: {deck_text}");
        outputs.extend(named(&mut naming, "convert_to_pdf", deck.clone(), converted_deck));
        let table_outcomes = rerunnable_outcomes(&mut reruns, "convert_to_pdf", || tauri::async_runtime::block_on(convert_to_pdf(RunEvents::silent(), serde_json::json!({ "paths": [table.clone()], "outputLocation": location(&root, "convert table to pdf"), "tables": { "delimiter": "semicolon", "headerRow": true, "encoding": "detect", "orientation": "landscape", "fit": "width" } }))));
        assert_eq!(table_outcomes[0].detail, "1 page. 2 rows, semicolon. Read as UTF-8.", "{table_outcomes:?}");
        let converted_table = table_outcomes[0].output_paths().to_vec();
        let table_pdf = lopdf::Document::load(&converted_table[0]).unwrap();
        let table_text = table_pdf.extract_text(&[1]).unwrap();
        let mut rest = table_text.as_str();
        assert!(["Order", "Customer", "Note", "1001", "Smith; Jo", "said \"hi\"", "1002", "Lee", "plain"].iter().all(|expected| rest.find(expected).map(|at| rest = &rest[at + expected.len()..]).is_some()), "converted CSV cells stay in order: {table_text}");
        outputs.extend(named(&mut naming, "convert_to_pdf", table.clone(), converted_table));
        outputs.extend(named(&mut naming, "split_pdf", pdf.clone(), rerunnable(&mut reruns, "split_pdf", || assert_success("split", split_pdf(RunEvents::silent(), SplitPdfRequest { paths: vec![pdf.clone()], mode: SplitMode::EveryN { pages: 1 }.into(), output_location: location(&root, "split") })))));
        outputs.extend(named(&mut naming, "extract_from_pdf", image_pdf.clone(), rerunnable(&mut reruns, "extract_from_pdf", || assert_success("extract images from pdf", extract_from_pdf(RunEvents::silent(), extract_request(vec![image_pdf.clone()], ExtractMode::Images, None, location(&root, "extract images")))))));
        outputs.extend(named(&mut naming, "ocr_pdf", scan.clone(), rerunnable(&mut reruns, "ocr_pdf", || assert_ocr_adapter("ocr", run_ocr_pdf(RunEvents::silent(), OcrRequest { paths: vec![scan.clone()], page_range: None, mode: "text".into(), force: false, languages: vec!["eng".into()], output_location: location(&root, "ocr"), language_overrides: Default::default() }, no_packs())))));
        outputs.extend(named(&mut naming, "extract_pdf_pages", pdf.clone(), rerunnable(&mut reruns, "extract_pdf_pages", || assert_success("extract pages", extract_pdf_pages(RunEvents::silent(), PageSelectionRequest { paths: vec![pdf.clone()], pages: vec![], page_ranges: Some("1".into()), output_location: location(&root, "extract pages") })))));
        // One mixed batch, as the Compress Files view sends it: a PDF and each supported image format.
        let compress_photo_jpeg = root.join("compress-photo.jpg"); write_jpeg(&compress_photo_jpeg, &photo_rgb(320, 240, 21), 100, None, false);
        let compress_photo_png = root.join("compress-photo.png"); write_compress_png(&compress_photo_png, &photo_rgba(160, 120, 5), false);
        let compress_photo_webp = root.join("compress-photo.webp"); write_webp(&compress_photo_webp, &photo_rgba(240, 180, 85).to_rgba8(), true, 0, false);
        let compress_batch = vec![compressible_pdf.clone(), compress_photo_jpeg, compress_photo_png, compress_photo_webp];
        let compress_payload = serde_json::json!({ "paths": compress_batch.clone(), "level": "medium", "stripExif": false, "outputLocation": location(&root, "compress files") });
        let compress_outcomes = rerunnable_outcomes(&mut reruns, "compress_files", move || tauri::async_runtime::block_on(compress_files(RunEvents::silent(), serde_json::from_value::<CompressFilesRequest>(compress_payload.clone()).expect("Compress Files view payload for compress_files"))));
        assert_eq!(compress_outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), compress_batch, "compress files returns one outcome per input, in order");
        for outcome in compress_outcomes {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "compress files {}: {:?}", outcome.input_path.display(), outcome.state);
            assert_eq!(outcome.output_paths().len(), 1, "compress files {} must report one output", outcome.input_path.display());
            assert!(outcome.output_paths()[0].is_file(), "compress files reported missing output {}", outcome.output_paths()[0].display());
            outputs.extend(named(&mut naming, "compress_files", outcome.input_path.clone(), outcome.output_paths().to_vec()));
        }
        outputs.extend(named(&mut naming, "rotate_pdf", pdf.clone(), rerunnable(&mut reruns, "rotate_pdf", || assert_success("rotate pdf", rotate_pdf(RunEvents::silent(), RotatePdfRequest { paths: vec![pdf.clone()], degrees: 90, pages: Some(vec![1]), output_location: location(&root, "rotate pdf") })))));
        outputs.extend(named(&mut naming, "repair_pdf", pdf.clone(), rerunnable(&mut reruns, "repair_pdf", || assert_success("repair pdf", repair_pdf(RunEvents::silent(), RepairPdfRequest { paths: vec![pdf.clone()], output_location: location(&root, "repair pdf") })))));
        outputs.extend(named(&mut naming, "redact_pdf", pdf.clone(), rerunnable(&mut reruns, "redact_pdf", || assert_success("redact pdf", redact_pdf(RunEvents::silent(), RedactPdfRequest { paths: vec![pdf.clone()], rectangle: PdfRect { x: 40.0, y: 650.0, width: 220.0, height: 60.0 }, scope: PageScope::All, output_location: location(&root, "redact pdf") })))));
        outputs.extend(named(&mut naming, "compare_pdfs", pdf.clone(), rerunnable(&mut reruns, "compare_pdfs", || assert_aggregate_success("compare pdfs", &[pdf.clone(), pdf_two.clone()], run_compare_pdfs(&ComparePdfsRequest { paths: vec![pdf.clone(), pdf_two.clone()], output_location: location(&root, "compare pdfs"), output_path: None })))));
        let entries_before_inspection = std::fs::read_dir(&root).unwrap().count();
        let privacy_reports = rerunnable_outcomes(&mut reruns, "inspect_pdf_privacy", || tauri::async_runtime::block_on(inspect_pdf_privacy(RunEvents::silent(), privacy::PrivacyRequest { paths: vec![pdf.clone(), pdf_two.clone()], passwords: Default::default() })));
        assert_eq!(privacy_reports.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), [pdf.clone(), pdf_two.clone()]);
        for (outcome, pages) in privacy_reports.iter().zip([2, 1]) {
            assert!(outcome.error().is_none(), "privacy check failed: {:?}", outcome.error());
            assert!(outcome.output_paths().is_empty(), "privacy check reports name no output");
            let report: serde_json::Value = serde_json::from_str(&outcome.detail).expect("privacy check detail is its JSON report");
            assert_eq!(report["pageCount"], pages);
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), entries_before_inspection, "privacy check must create nothing");
        named(&mut naming, "inspect_pdf_privacy", pdf.clone(), Vec::new());
        let current = tauri::async_runtime::block_on(read_pdf_properties(RunEvents::silent(), properties::ReadPropertiesRequest { paths: vec![pdf.clone()], passwords: Default::default() }));
        assert!(current[0].error().is_none() && current[0].output_paths().is_empty(), "reading properties saves nothing: {:?}", current[0]);
        let edit_request = serde_json::from_value::<properties::EditPropertiesRequest>(serde_json::json!({ "paths": [pdf.clone()], "patch": { "title": { "action": "set", "value": "Sweep title" }, "author": { "action": "clear" }, "creationDate": { "action": "set", "value": "2026-02-28T09:00:00+05:30" }, "modificationDate": { "action": "clear" } }, "outputLocation": location(&root, "edit pdf properties") })).expect("Edit Properties view payload");
        outputs.extend(named(&mut naming, "edit_pdf_properties", pdf.clone(), rerunnable(&mut reruns, "edit_pdf_properties", move || assert_success("edit pdf properties", edit_pdf_properties(RunEvents::silent(), edit_request.clone())))));
        let pdf_bytes = std::fs::read(&pdf).unwrap();
        let reports = privacy_reports.iter().map(|outcome| serde_json::json!({ "inputPath": outcome.input_path, "report": serde_json::from_str::<serde_json::Value>(&outcome.detail).unwrap() })).collect::<Vec<_>>();
        let save_request = serde_json::from_value::<privacy::SaveReportsRequest>(serde_json::json!({ "reports": reports, "format": "json", "outputLocation": location(&root, "privacy reports") })).expect("Privacy Check save payload");
        let saved_reports = rerunnable_outcomes(&mut reruns, "inspect_pdf_privacy", move || tauri::async_runtime::block_on(save_privacy_reports(save_request.clone())));
        let saved_names = saved_reports.iter().map(|outcome| outcome.output_paths().first().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned())).collect::<Vec<_>>();
        let stems = [&pdf, &pdf_two].map(|path| Some(format!("{}-details.json", path.file_stem().unwrap().to_string_lossy())));
        assert_eq!(saved_names, stems, "privacy reports save as one -details file per PDF");
        assert_eq!(std::fs::read(&pdf).unwrap(), pdf_bytes, "saving a report must not touch its PDF");
        outputs.extend(named(&mut naming, "convert_images", image.clone(), rerunnable(&mut reruns, "convert_images", || assert_success("convert", convert_images(RunEvents::silent(), ConvertImagesRequest { paths: vec![image.clone()], format: "jpg".into(), tiff_compression: None, output_location: location(&root, "convert") })))));
        outputs.extend(named(&mut naming, "export_image_edit_stack", image.clone(), rerunnable(&mut reruns, "export_image_edit_stack", || assert_success("edit stack", export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest { paths: vec![image.clone()], steps: ImageEditSteps { crop: Some(CropStep { x: 0, y: 0, width: 0, height: 0, mode: "aspectRatio".into(), aspect_width: 4, aspect_height: 5, anchor: "center".into() }), resize: Some(ResizeStep { width: 0, height: 0, mode: "longestSide".into(), resampling: "lanczos".into(), keep_aspect_ratio: true, percentage: 100, longest_side: 64 }), rotate: Some(RotateStep { degrees: 90, flip: "horizontal".into() }), tone: Some(ToneStep { brightness: 10, contrast: 0.0, saturation: -20.0, exposure: 0.0 }), watermark: Some(WatermarkOptions { text: Some("TEST".into()), logo_path: None, size: Some(0.3), opacity: 70, color: Some("#FFFFFF".into()), position: Some(WatermarkPosition::Anchor { anchor_x: 1.0, anchor_y: 1.0 }), rotation: -8.0 }), metadata: Some(RemoveMetadataStep {}) }, format: None, output_location: location(&root, "edit stack") })))));
        let icon_outputs = named(&mut naming, "generate_icon_set", image.clone(), rerunnable(&mut reruns, "generate_icon_set", || assert_success("icons", generate_icon_set(RunEvents::silent(), IconSetRequest { paths: vec![image.clone()], platforms: vec![IconPlatform { preset: "favicon".into(), sizes: vec![16, 32, 48, 64, 128, 256], containers: None }], square_rule: SquareRule::Pad, output_location: location(&root, "icons") }))));
        assert_eq!(icon_outputs.len(), 1, "an icon set is one folder per master");
        assert_eq!(std::fs::read_dir(&icon_outputs[0]).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>(), ["web"]);
        assert_eq!(std::fs::read_dir(icon_outputs[0].join("web")).unwrap().count(), 7, "the Website preset saves its six sizes and favicon.ico");
        outputs.extend(icon_outputs);
        let damaged_master = root.join("damaged-master.png"); std::fs::write(&damaged_master, b"\x89PNG\r\n\x1a\nnot an image").unwrap();
        let icon_batch = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), IconSetRequest { paths: vec![image.clone(), damaged_master.clone(), image_two.clone()], platforms: vec![IconPlatform { preset: "macos".into(), sizes: vec![16, 32, 64, 128, 256, 512, 1024], containers: None }], square_rule: SquareRule::Crop, output_location: location(&root, "icon batch") }));
        let icon_batch_folder = root.join("icon batch");
        assert_eq!(icon_batch.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), [image.clone(), damaged_master.clone(), image_two.clone()]);
        assert_eq!(icon_batch[0].output_paths(), [icon_batch_folder.join("image-icons")]);
        assert_eq!(icon_batch[2].output_paths(), [icon_batch_folder.join("image-two-icons")]);
        assert_eq!(icon_batch[1].error().map(|error| error.message.as_str()), Some("Not a readable PNG image. The file may be damaged. Nothing was saved."));
        let mut batch_entries = std::fs::read_dir(&icon_batch_folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        batch_entries.sort();
        assert_eq!(batch_entries, ["image-icons", "image-two-icons"], "a failed master leaves nothing behind");
        for set in ["image-icons", "image-two-icons"] { assert_eq!(std::fs::read_dir(icon_batch_folder.join(set).join("macos")).unwrap().count(), 9, "seven macOS sizes, AppIcon.appiconset and the ICNS"); }
        // Both masters are 256 pixels, so the 512 and 1024 sizes are upscaled, and each outcome says so.
        let upscaled = [(crate::kit::contracts::WarningKind::Upscaled { from: 256, to: 1024 }, "Upscaled to 1024 from 256 pixels.".to_string())];
        for index in [0, 2] { assert_eq!(icon_batch[index].warnings.iter().map(|warning| (warning.kind.clone(), warning.message.clone())).collect::<Vec<_>>(), upscaled); }
        assert_eq!(std::fs::read(&damaged_master).unwrap(), b"\x89PNG\r\n\x1a\nnot an image");
        let wide_master = root.join("wide-master.png");
        let wide = image::RgbaImage::from_fn(96, 48, |x, y| Rgba([(x * 2) as u8, (y * 4) as u8, 90, 255]));
        wide.save(&wide_master).unwrap();
        let wide_bytes = std::fs::read(&wide_master).unwrap();
        let cropped = tauri::async_runtime::block_on(generate_icon_set(RunEvents::silent(), IconSetRequest { paths: vec![wide_master.clone()], platforms: vec![IconPlatform { preset: "custom".into(), sizes: vec![48], containers: None }], square_rule: SquareRule::Crop, output_location: location(&root, "icon crop") }));
        let cropped_icon = image::open(cropped[0].output_paths()[0].join("custom/custom-48.png")).unwrap().to_rgba8();
        assert_eq!(cropped_icon, image::imageops::crop_imm(&wide, 24, 0, 48, 48).to_image(), "centre-crop keeps the centred 48 px square");
        assert_eq!(std::fs::read(&wide_master).unwrap(), wide_bytes);
        outputs.extend(named(&mut naming, "create_gif", image.clone(), rerunnable(&mut reruns, "create_gif", || assert_aggregate_success("create gif", &[image.clone(), image_two.clone()], run_create_gif(&GifCreateRequest { paths: vec![image.clone(), image_two.clone()], frame_delay_ms: 100, loop_forever: true, frame_delay_overrides: Vec::new(), output_location: location(&root, "create gif"), output_path: None })))));
        outputs.extend(named(&mut naming, "extract_gif_frames", animated.clone(), rerunnable(&mut reruns, "extract_gif_frames", || assert_success("extract gif", extract_gif_frames(RunEvents::silent(), GifExtractRequest { paths: vec![animated.clone()], output_location: location(&root, "extract gif") })))));
        let image_plan = ImageEditPlan {
            edits: vec![
                ImageEdit::Resize { width: 128, height: 128, mode: "exact".into(), percentage: 100, longest_side: 128, resampling: "lanczos".into(), keep_aspect_ratio: false },
                ImageEdit::Crop { x: 0, y: 10, width: 16, height: 9, mode: "aspectRatio".into(), aspect_width: 16, aspect_height: 9, anchor: "custom".into() },
                ImageEdit::Rotate { degrees: 90, flip: "horizontal".into() },
                ImageEdit::Tone { brightness: 12, contrast: 6.0, saturation: 8.0, exposure: 4.0 },
            ],
            output_location: location(&root, "composed image editor"),
        };
        let image_preview = inspect_image_edit_preview(ImageEditPreviewRequest { path: image.clone(), plan: image_plan.clone() }).expect("composed image preview should be available");
        assert_eq!((image_preview.width, image_preview.height), (72, 128), "composed image preview must reflect the complete edit plan");
        let preview_bytes = STANDARD.decode(image_preview.data_url.split_once(',').expect("preview must contain a data URL payload").1).unwrap();
        let preview_pixels = image::load_from_memory(&preview_bytes).unwrap().to_rgba8();
        let composed_image_outputs = rerunnable(&mut reruns, "export_image_edit_plan", { let image = &image; move || assert_success("composed image editor", export_image_edit_plan(RunEvents::silent(), ImageEditExportRequest { paths: vec![image.clone()], plan: image_plan.clone() })) });
        let exported_pixels = image::open(&composed_image_outputs[0]).unwrap().to_rgba8();
        assert_eq!(exported_pixels.dimensions(), preview_pixels.dimensions(), "exported image dimensions must match the verified edit preview");
        let differing_pixels = exported_pixels.pixels().zip(preview_pixels.pixels()).enumerate()
            .filter_map(|(index, (exported, previewed))| (exported.0 != previewed.0).then_some((index, exported.0, previewed.0)))
            .take(5)
            .collect::<Vec<_>>();
        assert!(differing_pixels.is_empty(), "native image export pixels must match the verified edit preview; first differences: {differing_pixels:?}");
        outputs.extend(named(&mut naming, "export_image_edit_plan", image.clone(), composed_image_outputs));
        let lossy_image_plan = ImageEditPlan {
            edits: vec![ImageEdit::Tone { brightness: 12, contrast: 6.0, saturation: 8.0, exposure: 4.0 }],
            output_location: location(&root, "lossy image editor"),
        };
        let lossy_image_preview = inspect_image_edit_preview(ImageEditPreviewRequest { path: lossy_image.clone(), plan: lossy_image_plan.clone() }).expect("lossy image preview should be available");
        let lossy_preview_bytes = STANDARD.decode(lossy_image_preview.data_url.split_once(',').expect("lossy preview must contain a data URL payload").1).unwrap();
        let lossy_preview_pixels = image::load_from_memory(&lossy_preview_bytes).unwrap().to_rgba8();
        let lossy_image_outputs = rerunnable(&mut reruns, "export_image_edit_plan", { let lossy_image = &lossy_image; move || assert_success("lossy composed image editor", export_image_edit_plan(RunEvents::silent(), ImageEditExportRequest { paths: vec![lossy_image.clone()], plan: lossy_image_plan.clone() })) });
        let lossy_export_pixels = image::open(&lossy_image_outputs[0]).unwrap().to_rgba8();
        assert_eq!(lossy_export_pixels.dimensions(), lossy_preview_pixels.dimensions(), "lossy export dimensions must match the verified edit preview");
        let lossy_differing_pixels = lossy_export_pixels.pixels().zip(lossy_preview_pixels.pixels()).enumerate()
            .filter_map(|(index, (exported, previewed))| (exported.0 != previewed.0).then_some((index, exported.0, previewed.0)))
            .take(5)
            .collect::<Vec<_>>();
        assert!(lossy_differing_pixels.is_empty(), "lossy image export pixels must match the verified edit preview; first differences: {lossy_differing_pixels:?}");
        outputs.extend(named(&mut naming, "export_image_edit_plan", lossy_image.clone(), lossy_image_outputs));
        outputs.extend(named(&mut naming, "process_tiff_pages", tiff.clone(), rerunnable(&mut reruns, "process_tiff_pages", || assert_aggregate_success("tiff", &[tiff.clone()], run_combine_tiff_pages(&TiffRequest { mode: TiffMode::Combine, paths: vec![tiff.clone()], pages: None, output_location: location(&root, "tiff"), output_path: None, compression: Default::default() })))));
        outputs.extend(named(&mut naming, "blur_faces", image.clone(), rerunnable(&mut reruns, "blur_faces", || assert_vision_adapter("face blur", blur_faces(RunEvents::silent(), VisionRequest { paths: vec![image.clone()], output_location: location(&root, "face blur") })))));
        outputs.extend(named(&mut naming, "remove_image_background", image.clone(), rerunnable(&mut reruns, "remove_image_background", || assert_vision_adapter("background removal", remove_image_background(RunEvents::silent(), VisionRequest { paths: vec![image.clone()], output_location: location(&root, "background removal") })))));
        let docx = root.join("document.docx");
        std::fs::write(&docx, test_minimal_ooxml_package("docx")).unwrap();
        let docx_bytes = std::fs::read(&docx).unwrap();
        let locked_docx = rerunnable(&mut reruns, "protect_files", { let docx = docx.clone(); let root = &root; move || assert_success("lock word", protect_files(RunEvents::silent(), PasswordRequest { paths: vec![docx.clone()], password: crate::kit::TEST_PASSWORD.into(), password_overrides: Default::default(), output_location: location(root, "lock word") })) });
        assert_eq!(locked_docx[0].file_name().and_then(|name| name.to_str()), Some("document-protected.docx"));
        assert_eq!(std::fs::read(&docx).unwrap(), docx_bytes, "native E2E commands must not modify their Word input");
        assert_outputs_use_declared_suffixes(&naming);

        assert_eq!(std::fs::read(&pdf).unwrap(), plain_pdf_bytes, "native E2E commands must not modify their PDF input");
        assert_eq!(std::fs::read(&mixed_pdf).unwrap(), mixed_pdf_bytes, "native E2E commands must not modify the PDF they extract from");
        assert_eq!(std::fs::read(&image).unwrap(), plain_image_bytes, "native E2E commands must not modify their image input");
        assert_eq!(std::fs::read(&lossy_image).unwrap(), plain_lossy_image_bytes, "native E2E commands must not modify their lossy image input");
        assert_eq!(std::fs::read(&animated).unwrap(), animated_bytes, "native E2E commands must not modify their GIF input");
        assert_eq!(std::fs::read(&tiff).unwrap(), tiff_bytes, "native E2E commands must not modify their TIFF input");
        assert_eq!(std::fs::read(&text).unwrap(), text_bytes, "native E2E commands must not modify their text input");
        assert_eq!(std::fs::read(&markdown).unwrap(), markdown_bytes, "native E2E commands must not modify their Markdown input");
        assert_eq!(std::fs::read(&rich_text).unwrap(), rich_text_bytes, "native E2E commands must not modify their RTF input");
        assert_eq!(std::fs::read(&table).unwrap(), table_bytes, "native E2E commands must not modify their CSV input");
        assert!(!outputs.is_empty(), "native E2E matrix must exercise every producing command");
        assert_reruns_only_add(&root, &reruns);
        drop(reruns);
        if std::env::var_os("TOOLBOX_KEEP_NATIVE_E2E").is_none() {
            let _ = std::fs::remove_dir_all(root);
        } else {
            eprintln!("native e2e artifacts retained at {}", root.display());
        }
    }

    #[test]
    fn convert_command_heic_and_webp() {
        let src = temp_path("cmd_convert.png");
        write_png(&src, 256, 44);

        let heic = tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: vec![src.clone()], format: "heic".to_string(), tiff_compression: None, output_location: OutputLocation::AlongsideInput,
        }));
        assert!(heic[0].error().is_none(), "{}", heic[0].error().cloned().unwrap_or_default());
        assert_eq!(
            heic[0].output_paths()[0].extension().and_then(|e| e.to_str()),
            Some("heic")
        );
        let bytes = std::fs::read(&heic[0].output_paths()[0]).unwrap();
        assert!(heif::decode(&bytes).is_ok(), "command output must be real HEIC");

        let webp = tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: vec![src.clone()], format: "webp".to_string(), tiff_compression: None, output_location: OutputLocation::AlongsideInput,
        }));
        assert!(webp[0].error().is_none(), "{}", webp[0].error().cloned().unwrap_or_default());
        let bytes = std::fs::read(&webp[0].output_paths()[0]).unwrap();
        assert_eq!(&bytes[..4], b"RIFF", "command output must be real WebP");

        cleanup(&heic[0].output_paths());
        cleanup(&webp[0].output_paths());
        let _ = std::fs::remove_file(&src);
    }

    fn convert_batch(paths: &[PathBuf], format: &str, output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: paths.to_vec(), format: format.to_string(), tiff_compression: None, output_location,
        }))
    }

    fn skip_message(outcome: &JobOutcome) -> Option<&str> {
        match &outcome.state {
            OutcomeState::Skipped { reason } if reason.code == crate::kit::contracts::SkipCode::AlreadyInTargetFormat => Some(reason.message.as_str()),
            _ => None,
        }
    }

    fn decoded_as(bytes: &[u8], format: &str) -> (u32, u32) {
        if format == "heic" {
            let image = heif::decode(bytes).expect("output decodes as HEIC");
            return (image.width(), image.height());
        }
        let expected = match format { "jpg" => image::ImageFormat::Jpeg, "png" => image::ImageFormat::Png, "tiff" => image::ImageFormat::Tiff, _ => image::ImageFormat::WebP };
        assert_eq!(image::guess_format(bytes).unwrap(), expected, "output is real {format}");
        let image = image::load_from_memory_with_format(bytes, expected).unwrap();
        (image.width(), image.height())
    }

    fn convert_sources(root: &PathBuf) -> Vec<PathBuf> {
        let picture = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, (x ^ y) as u8])));
        let heic = root.join("d.heic");
        std::fs::write(&heic, crate::kit::images::encode(&picture, crate::kit::images::OutputFormat::Heic, 80).unwrap()).unwrap();
        let mut sources = Vec::new();
        for name in ["a.png", "b.jpg", "c.webp"] {
            let path = root.join(name);
            picture.save(&path).unwrap();
            sources.push(path);
        }
        sources.push(heic);
        sources
    }

    #[test]
    fn edit_stack_crops_a_mixed_batch_through_one_encode_per_file() {
        let root = sandbox("edit_stack_batch");
        let png = root.join("wide.png");
        let jpeg = root.join("tall.jpg");
        let webp = root.join("square.webp");
        let heic = root.join("photo.heic");
        let small = root.join("small.png");
        let corrupt = root.join("corrupt.jpg");
        let pattern = |width: u32, height: u32, seed: u8| image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| Rgba([seed, (x * 3) as u8, (y * 5) as u8, 255])));
        pattern(240, 120, 1).save(&png).unwrap();
        pattern(90, 200, 2).to_rgb8().save(&jpeg).unwrap();
        std::fs::write(&webp, crate::kit::images::encode(&pattern(160, 160, 3), crate::kit::images::OutputFormat::WebP, 90).unwrap()).unwrap();
        std::fs::write(&heic, crate::kit::images::encode(&pattern(128, 96, 4), crate::kit::images::OutputFormat::Heic, 90).unwrap()).unwrap();
        pattern(40, 40, 5).save(&small).unwrap();
        std::fs::write(&corrupt, b"not a jpeg").unwrap();
        let inputs = vec![png.clone(), jpeg.clone(), small.clone(), webp.clone(), corrupt.clone(), heic.clone()];
        let originals = inputs.iter().map(|path| (Original::of(path), std::fs::read(path).unwrap())).collect::<Vec<_>>();
        let rectangle = CropStep { x: 10, y: 20, width: 64, height: 48, mode: "rectangle".into(), aspect_width: 0, aspect_height: 0, anchor: "custom".into() };
        let run = |folder: &str| tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
            paths: inputs.clone(), steps: ImageEditSteps { crop: Some(rectangle.clone()), resize: None, rotate: None, tone: None, watermark: None, metadata: None }, format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
        }));
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::create_dir_all(root.join("again")).unwrap();

        let first = run("out");
        assert_eq!(first.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        let small_error = first[2].error().expect("a rectangle outside the small image fails only that file");
        assert!(small_error.message.contains("fit inside"), "{}", small_error.message);
        assert!(first[4].error().is_some(), "the unreadable file fails on its own");
        assert!(first[2].output_paths().is_empty() && first[4].output_paths().is_empty());
        let expected_names = [("wide.png", "wide-cropped.png"), ("tall.jpg", "tall-cropped.jpg"), ("square.webp", "square-cropped.webp"), ("photo.heic", "photo-cropped.heic")];
        let successes = [&first[0], &first[1], &first[3], &first[5]];
        for (outcome, (_, expected)) in successes.iter().zip(expected_names) {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.output_paths(), [root.join("out").join(expected)]);
        }
        for path in [&first[0].output_paths()[0], &first[1].output_paths()[0], &first[3].output_paths()[0]] {
            let cropped = image::open(path).unwrap();
            assert_eq!((cropped.width(), cropped.height()), (64, 48), "{} keeps the source-space crop", path.display());
        }
        assert_eq!(image::guess_format(&std::fs::read(&first[0].output_paths()[0]).unwrap()).unwrap(), image::ImageFormat::Png);
        assert_eq!(image::guess_format(&std::fs::read(&first[1].output_paths()[0]).unwrap()).unwrap(), image::ImageFormat::Jpeg);
        assert_eq!(&std::fs::read(&first[3].output_paths()[0]).unwrap()[..4], b"RIFF");
        let heic_output = heif::decode(&std::fs::read(&first[5].output_paths()[0]).unwrap()).expect("HEIC input stays HEIC");
        assert_eq!((heic_output.width(), heic_output.height()), (64, 48));

        let jpeg_source = crate::kit::images::decode(&jpeg).unwrap().into_first_page().crop_imm(10, 20, 64, 48);
        assert_eq!(std::fs::read(&first[1].output_paths()[0]).unwrap(), crate::kit::images::encode(&jpeg_source, crate::kit::images::OutputFormat::Jpeg, 90).unwrap(), "JPEG is decoded and encoded once at quality 90");

        let repeated = run("out");
        for (index, expected) in [(0, "wide-cropped-1.png"), (1, "tall-cropped-1.jpg"), (3, "square-cropped-1.webp"), (5, "photo-cropped-1.heic")] {
            assert_eq!(repeated[index].output_paths(), [root.join("out").join(expected)], "a second run never overwrites");
        }
        let elsewhere = run("again");
        for index in [0, 1, 3, 5] {
            assert_eq!(std::fs::read(&first[index].output_paths()[0]).unwrap(), std::fs::read(&elsewhere[index].output_paths()[0]).unwrap(), "the same stack gives the same bytes");
        }
        for (original, bytes) in &originals {
            original.assert_untouched();
            assert_eq!(&std::fs::read(&original.path).unwrap(), bytes);
        }
        let empty = tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
            paths: vec![png.clone()], steps: ImageEditSteps::default(), format: None, output_location: OutputLocation::CustomFolder(root.join("out")),
        }));
        assert!(empty[0].error().is_some_and(|error| matches!(error.kind, ErrorKind::InvalidInput)), "an empty stack never writes");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_stack_writes_into_the_per_run_custom_folder_and_streams_each_file() {
        let root = sandbox("edit_stack_per_run_folder");
        let holiday = root.join("holiday");
        let work = root.join("work");
        std::fs::create_dir_all(&holiday).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let inputs = vec![holiday.join("IMG_4012.png"), work.join("scan.jpg"), holiday.join("IMG_4013.png")];
        for (index, path) in inputs.iter().enumerate() {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(120, 80, |x, y| Rgba([index as u8, x as u8, y as u8, 255]))).to_rgb8().save(path).unwrap();
        }
        let originals = inputs.iter().map(Original::of).collect::<Vec<_>>();
        let before = |folder: &PathBuf| std::fs::read_dir(folder).unwrap().count();
        let (holiday_files, work_files) = (before(&holiday), before(&work));
        let chosen = root.join("chosen for this run");
        std::fs::create_dir_all(&chosen).unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let outcomes = tauri::async_runtime::block_on(export_image_edit_stack(
            RunEvents::new(move |event| sink.lock().unwrap().push(event)),
            ImageEditStackRequest {
                paths: inputs.clone(),
                steps: ImageEditSteps { resize: Some(ResizeStep { width: 60, height: 40, mode: "exact".into(), resampling: "lanczos".into(), keep_aspect_ratio: true, percentage: 100, longest_side: 0 }), ..ImageEditSteps::default() },
                format: None,
                output_location: OutputLocation::CustomFolder(chosen.clone()),
            },
        ));

        assert_eq!(outcomes.len(), inputs.len());
        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            for output in outcome.output_paths() {
                assert_eq!(output.parent(), Some(chosen.as_path()), "{} is written into the folder chosen for this run", output.display());
                assert!(output.is_file());
            }
        }
        assert_eq!(std::fs::read_dir(&chosen).unwrap().count(), inputs.len(), "one output per input lands in the chosen folder");
        assert_eq!((before(&holiday), before(&work)), (holiday_files, work_files), "nothing is written next to the originals");
        for original in &originals { original.assert_untouched(); }
        let events = seen.lock().unwrap();
        for index in 0..inputs.len() {
            assert!(events.iter().any(|event| matches!(event, FileEvent::Started { index: started } if *started == index)), "file {index} reports that it started");
            assert!(events.iter().any(|event| matches!(event, FileEvent::Finished { index: finished, .. } if *finished == index)), "file {index} streams its row when it finishes");
        }
        drop(events);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn convert_batch_converts_every_cross_format_pair_into_a_custom_folder() {
        let root = sandbox("convert-batch-pairs");
        let mut sources = convert_sources(&root);
        let tiff = root.join("e.tiff");
        image::open(&sources[0]).unwrap().save(&tiff).unwrap();
        sources.push(tiff);
        let originals: Vec<Vec<u8>> = sources.iter().map(|path| std::fs::read(path).unwrap()).collect();
        let mut converted = 0;
        for format in ["jpg", "png", "webp", "heic", "tiff"] {
            let folder = root.join(format!("out-{format}"));
            let outcomes = convert_batch(&sources, format, location(&root, &format!("out-{format}")));
            assert_eq!(outcomes.len(), sources.len());
            for (source, outcome) in sources.iter().zip(&outcomes) {
                let name = source.file_name().unwrap().to_string_lossy();
                assert_eq!(outcome.input_path, *source);
                if source.extension().unwrap() == format {
                    assert!(skip_message(outcome).is_some(), "{name} to {format} is skipped");
                    assert!(outcome.output_paths().is_empty());
                    continue;
                }
                assert!(outcome.error().is_none(), "{name} to {format}: {}", outcome.error().cloned().unwrap_or_default());
                let stem = source.file_stem().unwrap().to_string_lossy();
                assert_eq!(outcome.output_paths(), [folder.join(format!("{stem}-converted.{format}"))]);
                assert_eq!(decoded_as(&std::fs::read(&outcome.output_paths()[0]).unwrap(), format), (64, 48), "{name} to {format} keeps its size");
                converted += 1;
            }
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), sources.len() - 1, "only converted files land in {format}");
        }
        assert_eq!(converted, 20, "every cross-format pair among HEIC, JPEG, PNG, WebP and TIFF converts");
        for (source, original) in sources.iter().zip(&originals) {
            assert_eq!(&std::fs::read(source).unwrap(), original, "{} stays untouched", source.display());
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().filter(|entry| entry.as_ref().unwrap().path().is_file()).count(), sources.len(), "nothing is written next to the originals");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn converting_same_stem_inputs_to_one_format_keeps_both_outputs() {
        let root = sandbox("convert-same-stem");
        let red = root.join("a.png");
        let blue = root.join("a.webp");
        image::RgbImage::from_pixel(32, 24, image::Rgb([230, 20, 20])).save(&red).unwrap();
        image::RgbImage::from_pixel(32, 24, image::Rgb([20, 20, 230])).save(&blue).unwrap();
        let originals = [std::fs::read(&red).unwrap(), std::fs::read(&blue).unwrap()];
        let folder = root.join("out");
        let outcomes = convert_batch(&[red.clone(), blue.clone()], "jpg", location(&root, "out"));
        // The two inputs convert in parallel, so either may get the plain name.
        let outputs = outcomes.iter().map(|outcome| match outcome.output_paths() {
            [output] => output.clone(),
            paths => panic!("expected one output, got {paths:?}"),
        }).collect::<Vec<_>>();
        let names = outputs.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names, ["a-converted-1.jpg", "a-converted.jpg"].map(String::from).into(), "two distinct outputs");
        for (output, expected) in outputs.iter().zip([[230, 20, 20], [20, 20, 230]]) {
            assert_eq!(output.parent(), Some(folder.as_path()));
            let bytes = std::fs::read(output).unwrap();
            assert_eq!(decoded_as(&bytes, "jpg"), (32, 24));
            let centre = image::load_from_memory(&bytes).unwrap().to_rgb8().get_pixel(16, 12).0;
            assert!(centre.iter().zip(expected).all(|(got, want)| got.abs_diff(want) <= 12), "{} holds {expected:?}, found {centre:?}", output.display());
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "both conversions are kept");
        assert_eq!([std::fs::read(&red).unwrap(), std::fs::read(&blue).unwrap()], originals, "originals stay untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn edit_stack_runs_crop_then_resize_in_one_encode_whatever_order_they_arrive_in() {
        let root = sandbox("edit_stack_resize");
        let jpeg = root.join("tall.jpg");
        let png = root.join("wide.png");
        let pattern = |width: u32, height: u32, seed: u8| image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| Rgba([seed, (x * 7) as u8, (y * 3) as u8, 255])));
        pattern(200, 300, 1).to_rgb8().save(&jpeg).unwrap();
        pattern(300, 200, 2).save(&png).unwrap();
        let originals = [&jpeg, &png].map(|path| (Original::of(path), std::fs::read(path).unwrap()));
        let run = |steps: &str, paths: Vec<PathBuf>, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths, steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
            }))
        };
        let crop = r#"{"mode":"rectangle","x":10,"y":20,"width":120,"height":160,"aspectWidth":0,"aspectHeight":0,"anchor":"custom"}"#;
        let resize = r#"{"mode":"longestSide","longestSide":80,"width":0,"height":0,"percentage":100,"resampling":"lanczos","keepAspectRatio":true}"#;

        let crop_first = run(&format!(r#"{{"crop":{crop},"resize":{resize}}}"#), vec![jpeg.clone(), png.clone()], "crop-first");
        let resize_first = run(&format!(r#"{{"resize":{resize},"crop":{crop}}}"#), vec![jpeg.clone(), png.clone()], "resize-first");
        for (index, name) in [(0, "tall-edited.jpg"), (1, "wide-edited.png")] {
            assert!(crop_first[index].error().is_none(), "{:?}", crop_first[index].error());
            assert_eq!(crop_first[index].output_paths(), [root.join("crop-first").join(name)], "more than one step is named -edited");
            assert_eq!(resize_first[index].output_paths(), [root.join("resize-first").join(name)]);
            assert_eq!(std::fs::read(&crop_first[index].output_paths()[0]).unwrap(), std::fs::read(&resize_first[index].output_paths()[0]).unwrap(), "the order steps were added never changes the output");
        }

        // Crop is measured in source pixels and runs first; resize then fits the 120 x 160 crop to 80 px on its longer side.
        let edited = std::fs::read(&crop_first[0].output_paths()[0]).unwrap();
        let cropped = crate::kit::images::decode(&jpeg).unwrap().into_first_page().crop_imm(10, 20, 120, 160);
        let once = crate::kit::images::encode(&cropped.resize_exact(60, 80, image::imageops::FilterType::Lanczos3), crate::kit::images::OutputFormat::Jpeg, 90).unwrap();
        assert_eq!(edited, once, "JPEG is decoded once, cropped, resized and encoded once at quality 90");
        let chained_crop = image::load_from_memory(&crate::kit::images::encode(&cropped, crate::kit::images::OutputFormat::Jpeg, 90).unwrap()).unwrap();
        let chained = crate::kit::images::encode(&chained_crop.resize_exact(60, 80, image::imageops::FilterType::Lanczos3), crate::kit::images::OutputFormat::Jpeg, 90).unwrap();
        assert_ne!(edited, chained, "a stack is not two chained exports");

        let resized = run(r#"{"resize":{"mode":"exact","width":150,"height":150,"keepAspectRatio":true,"resampling":"bicubic"}}"#, vec![jpeg.clone(), png.clone()], "resize-only");
        assert_eq!(resized[0].output_paths(), [root.join("resize-only").join("tall-resized.jpg")], "a single Resize step is named -resized");
        assert_eq!(resized[1].output_paths(), [root.join("resize-only").join("wide-resized.png")]);
        assert_eq!(image::image_dimensions(&resized[0].output_paths()[0]).unwrap(), (100, 150), "the aspect lock fits each image inside the box");
        assert_eq!(image::image_dimensions(&resized[1].output_paths()[0]).unwrap(), (150, 100));
        let stretched = run(r#"{"resize":{"mode":"exact","width":150,"height":150,"keepAspectRatio":false}}"#, vec![png.clone()], "stretched");
        assert_eq!(image::image_dimensions(&stretched[0].output_paths()[0]).unwrap(), (150, 150), "turning the lock off gives the exact size");

        for (steps, message) in [
            (r#"{"resize":{"mode":"exact","width":0,"height":150}}"#, "between 1 and 16384"),
            (r#"{"resize":{"mode":"exact","width":16385,"height":150}}"#, "between 1 and 16384"),
            (r#"{"resize":{"mode":"longestSide","longestSide":16385}}"#, "between 1 and 16384"),
            (r#"{"resize":{"mode":"percentage","percentage":0}}"#, "between 1 and 1000"),
            (r#"{"resize":{"mode":"percentage","percentage":1001}}"#, "between 1 and 1000"),
        ] {
            let outcomes = run(steps, vec![jpeg.clone(), png.clone()], "invalid");
            assert_eq!(outcomes.len(), 2, "{steps}");
            for outcome in &outcomes {
                let error = outcome.error().unwrap_or_else(|| panic!("{steps} must fail"));
                assert!(matches!(error.kind, ErrorKind::InvalidInput), "{steps}: {:?}", error.kind);
                assert!(error.message.contains(message), "{steps}: {}", error.message);
                assert!(outcome.output_paths().is_empty());
            }
        }
        assert_eq!(std::fs::read_dir(root.join("invalid")).unwrap().count(), 0, "an invalid size never writes");

        let strip = root.join("strip.png");
        pattern(2000, 10, 3).save(&strip).unwrap();
        let mixed = run(r#"{"resize":{"mode":"percentage","percentage":1000}}"#, vec![png.clone(), strip.clone()], "mixed");
        assert_eq!(image::image_dimensions(&mixed[0].output_paths()[0]).unwrap(), (3000, 2000));
        assert!(mixed[1].error().is_some_and(|error| matches!(error.kind, ErrorKind::InvalidInput)), "20000 px wide is past the limit");
        assert!(mixed[1].output_paths().is_empty());

        for (original, bytes) in &originals {
            original.assert_untouched();
            assert_eq!(&std::fs::read(&original.path).unwrap(), bytes);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_stack_rotates_and_flips_in_one_step_and_reports_the_re_encode() {
        use crate::kit::images::tools::REENCODED_AFTER_ROTATING;
        let root = sandbox("edit_stack_rotate");
        let jpeg = root.join("photo.jpg");
        let grid = root.join("grid.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(120, 80, |x, y| Rgba([(x * 2) as u8, (y * 3) as u8, 90, 255]))).to_rgb8().save(&jpeg).unwrap();
        // Every pixel of the 3 x 2 grid is distinct, so the top-left output pixel names its source.
        let source = |x: u32, y: u32| Rgba([10 + x as u8 * 80, 20 + y as u8 * 120, 7, 255]);
        image::RgbaImage::from_fn(3, 2, source).save(&grid).unwrap();
        let originals = [&jpeg, &grid].map(|path| (Original::of(path), std::fs::read(path).unwrap()));
        let run = |steps: &str, paths: Vec<PathBuf>, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths, steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
            }))
        };

        let turned = run(r#"{"rotate":{"degrees":90,"flip":"none"}}"#, vec![jpeg.clone()], "jpeg");
        assert!(turned[0].error().is_none(), "{:?}", turned[0].error());
        assert_eq!(turned[0].output_paths(), [root.join("jpeg").join("photo-rotated.jpg")], "a single Rotate and Flip step is named -rotated");
        let reference = crate::kit::images::encode(&crate::kit::images::decode(&jpeg).unwrap().into_first_page().rotate90(), crate::kit::images::OutputFormat::Jpeg, 90).unwrap();
        assert_eq!(std::fs::read(&turned[0].output_paths()[0]).unwrap(), reference, "JPEG is decoded, rotated and encoded once at quality 90");
        assert_eq!(turned[0].detail, REENCODED_AFTER_ROTATING, "the outcome reports the re-encode");

        for (degrees, flip, size, corner) in [
            (0, "none", (3, 2), (0, 0)), (0, "horizontal", (3, 2), (2, 0)), (0, "vertical", (3, 2), (0, 1)),
            (90, "none", (2, 3), (0, 1)), (90, "horizontal", (2, 3), (0, 0)), (90, "vertical", (2, 3), (2, 1)),
            (180, "none", (3, 2), (2, 1)), (180, "horizontal", (3, 2), (0, 1)), (180, "vertical", (3, 2), (2, 0)),
            (270, "none", (2, 3), (2, 0)), (270, "horizontal", (2, 3), (2, 1)), (270, "vertical", (2, 3), (0, 0)),
        ] {
            let folder = format!("{degrees}-{flip}");
            let outcome = &run(&format!(r#"{{"rotate":{{"degrees":{degrees},"flip":"{flip}"}}}}"#), vec![grid.clone()], &folder)[0];
            if degrees == 0 && flip == "none" {
                assert!(matches!(outcome.state, crate::kit::contracts::OutcomeState::Skipped { .. }), "{folder}: {:?}", outcome.state);
                assert_eq!(std::fs::read_dir(root.join(&folder)).unwrap().count(), 0, "{folder}");
                continue;
            }
            assert!(outcome.error().is_none(), "{folder}: {:?}", outcome.error());
            assert_eq!(outcome.output_paths(), [root.join(&folder).join("grid-rotated.png")]);
            let output = image::open(&outcome.output_paths()[0]).unwrap().to_rgba8();
            assert_eq!(output.dimensions(), size, "{folder}");
            assert_eq!(*output.get_pixel(0, 0), source(corner.0, corner.1), "{folder}");
            assert_eq!(outcome.detail, REENCODED_AFTER_ROTATING, "{folder}: a step that changes the pixels reports a re-encode");
        }

        let crop = r#"{"mode":"rectangle","x":10,"y":10,"width":80,"height":40,"aspectWidth":0,"aspectHeight":0,"anchor":"custom"}"#;
        let resize = r#"{"mode":"longestSide","longestSide":40,"resampling":"lanczos","keepAspectRatio":true}"#;
        let rotate = r#"{"degrees":270,"flip":"vertical"}"#;
        let rotate_first = run(&format!(r#"{{"rotate":{rotate},"resize":{resize},"crop":{crop}}}"#), vec![jpeg.clone()], "rotate-first");
        let crop_first = run(&format!(r#"{{"crop":{crop},"resize":{resize},"rotate":{rotate}}}"#), vec![jpeg.clone()], "crop-first");
        assert_eq!(rotate_first[0].output_paths(), [root.join("rotate-first").join("photo-edited.jpg")], "more than one step is named -edited");
        assert_eq!(rotate_first[0].detail, REENCODED_AFTER_ROTATING);
        let stacked = std::fs::read(&rotate_first[0].output_paths()[0]).unwrap();
        assert_eq!(stacked, std::fs::read(&crop_first[0].output_paths()[0]).unwrap(), "the order steps were added never changes the output");
        let edited = crate::kit::images::decode(&jpeg).unwrap().into_first_page().crop_imm(10, 10, 80, 40).resize_exact(40, 20, image::imageops::FilterType::Lanczos3).rotate270();
        let once = crate::kit::images::encode(&image::DynamicImage::ImageRgba8(image::imageops::flip_vertical(&edited.to_rgba8())), crate::kit::images::OutputFormat::Jpeg, 90).unwrap();
        assert_eq!(stacked, once, "crop, resize, then rotate and flip, encoded once");

        for (steps, message) in [(r#"{"rotate":{"degrees":45,"flip":"none"}}"#, "0, 90, 180, or 270"), (r#"{"rotate":{"degrees":90,"flip":"diagonal"}}"#, "none, horizontal, or vertical")] {
            let outcomes = run(steps, vec![jpeg.clone(), grid.clone()], "invalid");
            for outcome in &outcomes {
                let error = outcome.error().unwrap_or_else(|| panic!("{steps} must fail"));
                assert!(matches!(error.kind, ErrorKind::InvalidInput), "{steps}: {:?}", error.kind);
                assert!(error.message.contains(message), "{steps}: {}", error.message);
            }
        }
        assert_eq!(std::fs::read_dir(root.join("invalid")).unwrap().count(), 0, "an invalid rotation never writes");

        for (original, bytes) in &originals {
            original.assert_untouched();
            assert_eq!(&std::fs::read(&original.path).unwrap(), bytes);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn convert_skips_files_already_in_the_target_family_without_writing() {
        let root = sandbox("convert-skip-family");
        let sources = convert_sources(&root);
        let jpeg = root.join("e.jpeg");
        let heif = root.join("f.heif");
        std::fs::copy(&sources[1], &jpeg).unwrap();
        std::fs::copy(&sources[3], &heif).unwrap();
        let tiff = root.join("g.tiff");
        let tif = root.join("h.tif");
        image::open(&sources[0]).unwrap().save(&tiff).unwrap();
        std::fs::copy(&tiff, &tif).unwrap();
        let cases = [
            (&sources[0], "png", "Already PNG, so no file was made."),
            (&sources[1], "jpg", "Already JPEG, so no file was made."),
            (&jpeg, "jpg", "Already JPEG. JPG and JPEG count as one format."),
            (&jpeg, "jpeg", "Already JPEG. JPG and JPEG count as one format."),
            (&sources[2], "webp", "Already WebP, so no file was made."),
            (&sources[3], "heic", "Already HEIC, so no file was made."),
            (&heif, "heic", "Already HEIC. HEIC and HEIF count as one format."),
            (&tiff, "tiff", "Already TIFF, so no file was made."),
            (&tif, "tiff", "Already TIFF. TIF and TIFF count as one format."),
            (&tif, "tif", "Already TIFF. TIF and TIFF count as one format."),
        ];
        for (index, (source, format, message)) in cases.into_iter().enumerate() {
            let original = std::fs::read(source).unwrap();
            let folder = format!("out-{index}");
            let outcomes = convert_batch(&[source.clone()], format, location(&root, &folder));
            assert_eq!(skip_message(&outcomes[0]), Some(message), "{} to {format}", source.display());
            assert!(outcomes[0].output_paths().is_empty());
            assert_eq!(std::fs::read_dir(root.join(&folder)).unwrap().count(), 0, "a skipped file makes no output");
            assert_eq!(std::fs::read(source).unwrap(), original);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn edit_stack_tone_is_deterministic_keeps_alpha_and_rejects_out_of_range_values() {
        let root = sandbox("edit_stack_tone");
        let png = root.join("logo.png");
        let source = image::RgbaImage::from_fn(64, 32, |x, y| Rgba([(x * 4) as u8, (y * 8) as u8, 120, (x * 4) as u8]));
        source.save(&png).unwrap();
        let original = (Original::of(&png), std::fs::read(&png).unwrap());
        let run = |steps: &str, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: vec![png.clone()], steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
            }))
        };

        let tone = r#"{"tone":{"brightness":10,"contrast":15,"saturation":-20,"exposure":25}}"#;
        let first = run(tone, "first");
        let second = run(tone, "second");
        assert!(first[0].error().is_none(), "{:?}", first[0].error());
        assert_eq!(first[0].output_paths(), [root.join("first").join("logo-tone.png")], "a single Colour and Tone step is named -tone");
        let bytes = std::fs::read(&first[0].output_paths()[0]).unwrap();
        assert_eq!(bytes, std::fs::read(&second[0].output_paths()[0]).unwrap(), "two runs give the same bytes");
        let output = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(output.dimensions(), source.dimensions());
        assert!(output.pixels().zip(source.pixels()).all(|(out, src)| out.0[3] == src.0[3]), "tone leaves PNG alpha unchanged");
        assert!(output.pixels().zip(source.pixels()).any(|(out, src)| out.0[..3] != src.0[..3]), "tone changes the colour");

        let flip = r#""rotate":{"degrees":180,"flip":"vertical"}"#;
        let zero_tone = r#""tone":{"brightness":0,"contrast":0,"saturation":0,"exposure":0}"#;
        let with_zero_tone = run(&format!("{{{flip},{zero_tone}}}"), "zero-tone");
        let without_tone = run(&format!("{{{flip}}}"), "no-tone");
        assert_eq!(image::open(&with_zero_tone[0].output_paths()[0]).unwrap().to_rgba8(), image::open(&without_tone[0].output_paths()[0]).unwrap().to_rgba8());
        let neutral = run(&format!("{{{zero_tone}}}"), "neutral");
        assert!(matches!(neutral[0].state, crate::kit::contracts::OutcomeState::Skipped { .. }), "{:?}", neutral[0].state);

        let rotate = r#"{"degrees":90,"flip":"none"}"#;
        let tone_step = r#"{"brightness":10,"contrast":15,"saturation":-20,"exposure":25}"#;
        let tone_first = run(&format!(r#"{{"tone":{tone_step},"rotate":{rotate}}}"#), "tone-first");
        let rotate_first = run(&format!(r#"{{"rotate":{rotate},"tone":{tone_step}}}"#), "rotate-first");
        assert_eq!(tone_first[0].output_paths(), [root.join("tone-first").join("logo-edited.png")]);
        assert_eq!(std::fs::read(&tone_first[0].output_paths()[0]).unwrap(), std::fs::read(&rotate_first[0].output_paths()[0]).unwrap());

        for (steps, message) in [
            (r#"{"tone":{"brightness":101,"contrast":0,"saturation":0,"exposure":0}}"#, "Brightness must be between -100 and 100."),
            (r#"{"tone":{"brightness":0,"contrast":-100.5,"saturation":0,"exposure":0}}"#, "Contrast must be between -100 and 100."),
            (r#"{"tone":{"brightness":0,"contrast":0,"saturation":150,"exposure":0}}"#, "Saturation must be between -100 and 100."),
            (r#"{"tone":{"brightness":0,"contrast":0,"saturation":0,"exposure":-101}}"#, "Exposure must be between -100 and 100."),
        ] {
            let outcome = &run(steps, "invalid")[0];
            let error = outcome.error().unwrap_or_else(|| panic!("{steps} must fail"));
            assert!(matches!(error.kind, ErrorKind::InvalidInput), "{steps}: {:?}", error.kind);
            assert_eq!(error.message, message);
        }
        assert_eq!(std::fs::read_dir(root.join("invalid")).unwrap().count(), 0, "an out-of-range value never writes");

        original.0.assert_untouched();
        assert_eq!(std::fs::read(&png).unwrap(), original.1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The box around every pixel the watermark changed, as (left, top, right, bottom), exclusive.
    fn changed_box(output: &image::RgbaImage, source: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
        let mut found: Option<(u32, u32, u32, u32)> = None;
        for (x, y, pixel) in output.enumerate_pixels() {
            let before = source.get_pixel(x, y);
            if pixel.0[..3].iter().zip(&before.0[..3]).all(|(a, b)| (*a as i32 - *b as i32).abs() <= 2) { continue; }
            found = Some(match found {
                None => (x, y, x + 1, y + 1),
                Some((left, top, right, bottom)) => (left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)),
            });
        }
        found
    }

    #[test]
    fn edit_stack_watermark_renders_every_option_deterministically_and_fails_before_reserving() {
        let root = sandbox("edit_stack_watermark");
        let small = root.join("photo.png");
        let large = root.join("wide.png");
        let logo = root.join("logo-mark.png");
        // Mid grey with a partly clear alpha, so the mark shows and the alpha must survive.
        let grey = |width: u32, height: u32| image::RgbaImage::from_pixel(width, height, Rgba([128, 128, 128, 200]));
        grey(240, 120).save(&small).unwrap();
        grey(480, 240).save(&large).unwrap();
        image::RgbaImage::from_pixel(20, 10, Rgba([0, 0, 255, 255])).save(&logo).unwrap();
        let originals = [&small, &large, &logo].map(|path| (Original::of(path), std::fs::read(path).unwrap()));
        let run = |paths: &[&PathBuf], steps: &str, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: paths.iter().map(|path| (*path).clone()).collect(), steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
            }))
        };
        let step = |overrides: &str| {
            let mut step = serde_json::json!({ "text": "Toolbox", "size": 0.3, "opacity": 70, "color": "#FF0000", "rotation": 0, "position": { "anchorX": 1, "anchorY": 1 } });
            step.as_object_mut().unwrap().extend(serde_json::from_str::<serde_json::Value>(overrides).unwrap().as_object().unwrap().clone());
            step
        };
        let mark = |overrides: &str| format!(r#"{{"watermark":{}}}"#, step(overrides));
        let output = |outcome: &JobOutcome| image::open(&outcome.output_paths()[0]).unwrap().to_rgba8();

        let first = run(&[&small, &large], &mark("{}"), "first");
        let second = run(&[&small, &large], &mark("{}"), "second");
        assert!(first.iter().all(|outcome| outcome.error().is_none()), "{:?}", first.iter().map(JobOutcome::error).collect::<Vec<_>>());
        assert_eq!(first[0].output_paths(), [root.join("first").join("photo-watermarked.png")], "a single Watermark step is named -watermarked");
        for index in 0..2 {
            assert_eq!(std::fs::read(&first[index].output_paths()[0]).unwrap(), std::fs::read(&second[index].output_paths()[0]).unwrap(), "two runs give the same bytes");
        }
        let base = output(&first[0]);
        assert!(base.pixels().all(|pixel| pixel.0[3] == 200), "the watermark keeps the source alpha");
        assert!(base.pixels().any(|pixel| pixel.0[0] > pixel.0[1] + 40), "the colour is applied to the text");
        let (left, top, right, bottom) = changed_box(&base, &grey(240, 120)).expect("a watermark is never neutral");
        assert!(left >= 120 && top >= 60, "bottom-right anchor keeps the mark in the bottom-right quarter: {left},{top}");
        // The margin is 3% of the shorter side, 4 pixels here.
        assert!((230..=236).contains(&right) && (108..=116).contains(&bottom), "the anchor keeps a margin from the edge: {right},{bottom}");
        let width = right - left;
        assert!((60..=80).contains(&width), "size 0.3 makes the text about 30% of the width, got {width}");
        let (wide_left, _, wide_right, _) = changed_box(&output(&first[1]), &grey(480, 240)).unwrap();
        assert!(((wide_right - wide_left) as i32 - 2 * width as i32).abs() <= 4, "the size is relative, so it lands the same on every size");

        let variants = [
            ("{}", "base"),
            (r#"{"size":0.5}"#, "size"),
            (r#"{"opacity":30}"#, "opacity"),
            (r##"{"color":"#0000FF"}"##, "colour"),
            (r#"{"rotation":-30}"#, "angle"),
            (r#"{"position":{"anchorX":0,"anchorY":0}}"#, "position"),
            (r#"{"position":"tile"}"#, "tile"),
            (&format!(r#"{{"text":null,"color":null,"logoPath":{}}}"#, serde_json::to_string(&logo).unwrap()), "picture"),
        ];
        let mut rendered = Vec::new();
        for (overrides, folder) in variants {
            let outcome = &run(&[&small], &mark(overrides), folder)[0];
            assert!(outcome.error().is_none(), "{folder}: {:?}", outcome.error());
            let image = output(outcome);
            assert!(rendered.iter().all(|(_, other)| other != &image), "{folder} matches another option's result");
            rendered.push((folder, image));
        }
        let find = |name: &str| &rendered.iter().find(|(folder, _)| *folder == name).unwrap().1;
        let (_, _, _, top_bottom) = changed_box(find("position"), &grey(240, 120)).unwrap();
        assert!(top_bottom <= 60, "top-left anchor keeps the mark in the top half");
        let (angle_left, angle_top, angle_right, angle_bottom) = changed_box(find("angle"), &grey(240, 120)).unwrap();
        assert!(angle_bottom - angle_top > bottom - top + 10 && angle_right - angle_left < width + 10, "an angle turns the mark");
        let tiled = find("tile");
        for (x0, y0) in [(0, 0), (120, 0), (0, 60), (120, 60)] {
            let quarter = |image: &image::RgbaImage| image::imageops::crop_imm(image, x0, y0, 120, 60).to_image();
            assert!(changed_box(&quarter(tiled), &quarter(&grey(240, 120))).is_some(), "tiles cover the quarter at {x0},{y0}");
        }
        let picture = find("picture");
        let (picture_left, _, picture_right, _) = changed_box(picture, &grey(240, 120)).unwrap();
        assert_eq!(picture_right - picture_left, 72, "a picture is scaled to 30% of the width");
        assert!(picture.pixels().any(|pixel| pixel.0[2] > pixel.0[0] + 40), "a picture keeps its own colours");

        let resized = run(&[&small], &format!(r#"{{"resize":{{"width":0,"height":0,"mode":"percentage","resampling":"lanczos","keepAspectRatio":true,"percentage":200,"longestSide":0}},"watermark":{}}}"#, step("{}")), "resized");
        assert_eq!(resized[0].output_paths(), [root.join("resized").join("photo-edited.png")]);
        let (resized_left, _, resized_right, _) = changed_box(&output(&resized[0]), &grey(480, 240)).unwrap();
        assert!(((resized_right - resized_left) as i32 - 2 * width as i32).abs() <= 4, "the mark is not scaled with the photo");

        std::fs::create_dir_all(root.join("unsupported")).unwrap();
        std::fs::write(root.join("unsupported").join("photo-watermarked.png"), b"existing").unwrap();
        let outcome = &run(&[&small], &mark(r#"{"text":"Home 🏡"}"#), "unsupported")[0];
        let error = outcome.error().expect("an emoji must fail");
        assert!(matches!(error.kind, ErrorKind::InvalidInput), "{:?}", error.kind);
        assert_eq!(error.message, "The watermark font can't draw \u{201c}🏡\u{201d}.");
        assert_eq!(std::fs::read_dir(root.join("unsupported")).unwrap().count(), 1, "nothing is reserved or written");
        assert_eq!(std::fs::read(root.join("unsupported").join("photo-watermarked.png")).unwrap(), b"existing");

        for (original, bytes) in &originals { original.assert_untouched(); assert!(!bytes.is_empty()); }
        assert_eq!(std::fs::read(&small).unwrap(), originals[0].1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An upright 96 x 64 photo with four solid quadrants, stored the way a camera with the
    /// given EXIF orientation writes it, as a JPEG that carries that orientation tag.
    fn oriented_jpeg(path: &PathBuf, orientation: u16) {
        const W: u32 = 96;
        const H: u32 = 64;
        let upright = |x: u32, y: u32| quadrant_colour(x < W / 2, y < H / 2);
        // Where each stored pixel lands in the upright image, written out independently of the
        // code under test.
        let (stored_w, stored_h) = if orientation >= 5 { (H, W) } else { (W, H) };
        let stored = image::RgbImage::from_fn(stored_w, stored_h, |sx, sy| {
            let (ux, uy) = match orientation {
                1 => (sx, sy),
                2 => (W - 1 - sx, sy),
                3 => (W - 1 - sx, H - 1 - sy),
                4 => (sx, H - 1 - sy),
                5 => (sy, sx),
                6 => (W - 1 - sy, sx),
                7 => (W - 1 - sy, H - 1 - sx),
                8 => (sy, H - 1 - sx),
                _ => unreachable!(),
            };
            upright(ux, uy)
        });
        let encoded = crate::kit::images::encode(&image::DynamicImage::ImageRgb8(stored), crate::kit::images::OutputFormat::Jpeg, 95).unwrap();
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend(crate::kit::images::metadata::fixtures::exif(Some(orientation), false));
        let mut bytes = encoded[..2].to_vec();
        bytes.extend([0xFF, 0xE1]);
        bytes.extend(((payload.len() + 2) as u16).to_be_bytes());
        bytes.extend(payload);
        bytes.extend(&encoded[2..]);
        std::fs::write(path, bytes).unwrap();
    }

    fn quadrant_colour(left: bool, top: bool) -> image::Rgb<u8> {
        match (left, top) {
            (true, true) => image::Rgb([255, 0, 0]),
            (false, true) => image::Rgb([0, 255, 0]),
            (true, false) => image::Rgb([0, 0, 255]),
            (false, false) => image::Rgb([255, 255, 255]),
        }
    }

    /// The four corners of an upright result show red, green, blue and white, as the upright photo does.
    fn assert_upright_corners(image: &image::DynamicImage, label: &str) {
        let rgb = image.to_rgb8();
        let (w, h) = rgb.dimensions();
        for (x, y, left, top) in [(2, 2, true, true), (w - 3, 2, false, true), (2, h - 3, true, false), (w - 3, h - 3, false, false)] {
            let actual = rgb.get_pixel(x, y).0;
            let expected = quadrant_colour(left, top).0;
            assert!(actual.iter().zip(expected).all(|(a, e)| (*a as i32 - e as i32).abs() <= 48), "{label}: pixel ({x}, {y}) is {actual:?}, the upright photo has {expected:?} there");
        }
    }

    fn preview_image(preview: &crate::kit::images::tools::ImagePreview) -> image::DynamicImage {
        let encoded = preview.data_url.strip_prefix("data:image/png;base64,").expect("previews are PNG data URLs");
        image::load_from_memory(&STANDARD.decode(encoded).unwrap()).unwrap()
    }

    #[test]
    fn edit_stack_bakes_every_camera_orientation_once_before_crop_and_resize() {
        use crate::kit::images::tools::{inspect_edit_preview, inspect_preview, ImageEditPreviewRequest, ImagePreviewRequest, ORIENTATION_APPLIED_FIRST};
        let root = sandbox("edit_stack_orientation");
        let crop = r#"{"crop":{"x":0,"y":0,"width":72,"height":48,"mode":"rectangle","aspectWidth":0,"aspectHeight":0,"anchor":"custom"}}"#;
        let resize = r#"{"resize":{"width":0,"height":0,"mode":"longestSide","percentage":100,"longestSide":48,"resampling":"lanczos","keepAspectRatio":true}}"#;
        let crop_edit = ImageEdit::Crop { x: 0, y: 0, width: 72, height: 48, mode: "rectangle".into(), aspect_width: 0, aspect_height: 0, anchor: "custom".into() };
        let resize_edit = ImageEdit::Resize { width: 0, height: 0, mode: "longestSide".into(), percentage: 100, longest_side: 48, resampling: "lanczos".into(), keep_aspect_ratio: true };

        for orientation in 2..=8u16 {
            let photo = root.join(format!("camera-{orientation}.jpg"));
            oriented_jpeg(&photo, orientation);
            assert_eq!(crate::kit::images::metadata::read_file(&photo).unwrap().orientation, Some(orientation as u8), "the fixture carries orientation {orientation}");
            let original = (Original::of(&photo), std::fs::read(&photo).unwrap());

            let source = inspect_preview(&ImagePreviewRequest { path: photo.clone() }).unwrap();
            assert_eq!((source.width, source.height), (96, 64), "orientation {orientation}: the source preview is upright, so crop coordinates are upright");
            assert_upright_corners(&preview_image(&source), &format!("orientation {orientation} source preview"));

            for (label, steps, edit, size) in [("crop", crop, crop_edit.clone(), (72, 48)), ("resize", resize, resize_edit.clone(), (48, 32))] {
                let folder = root.join(format!("{label}-{orientation}"));
                std::fs::create_dir_all(&folder).unwrap();
                let outcome = tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                    paths: vec![photo.clone()], steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(folder.clone()),
                }));
                assert!(outcome[0].error().is_none(), "orientation {orientation} {label}: {:?}", outcome[0].error());
                assert_eq!(outcome[0].detail, ORIENTATION_APPLIED_FIRST, "orientation {orientation} {label}: the result says the orientation was applied");
                let output = &outcome[0].output_paths()[0];
                let exported = image::open(output).unwrap();
                assert_eq!((exported.width(), exported.height()), size, "orientation {orientation} {label}: the output has the upright size");
                assert_upright_corners(&exported, &format!("orientation {orientation} {label} export"));
                let tag = crate::kit::images::metadata::read_file(output).unwrap().orientation;
                assert!(matches!(tag, None | Some(1)), "orientation {orientation} {label}: the output carries orientation {tag:?}, so a viewer would turn it again");

                let preview = inspect_edit_preview(&ImageEditPreviewRequest { path: photo.clone(), plan: ImageEditPlan { edits: vec![edit], output_location: OutputLocation::CustomFolder(folder) } }).unwrap();
                assert_eq!((preview.width, preview.height), size, "orientation {orientation} {label}: preview and export agree on size");
                assert_upright_corners(&preview_image(&preview), &format!("orientation {orientation} {label} preview"));
            }
            original.0.assert_untouched();
            assert_eq!(std::fs::read(&photo).unwrap(), original.1);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_stack_reports_orientation_only_when_it_changed_the_pixels() {
        use crate::kit::images::tools::{ORIENTATION_APPLIED_FIRST, REENCODED_AFTER_ROTATING};
        let root = sandbox("edit_stack_orientation_notes");
        let sideways = root.join("sideways.jpg");
        let neutral = root.join("neutral.jpg");
        let damaged = root.join("damaged.jpg");
        oriented_jpeg(&sideways, 6);
        oriented_jpeg(&neutral, 1);
        let plain = crate::kit::images::encode(&image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(96, 64, |x, y| quadrant_colour(x < 48, y < 32))), crate::kit::images::OutputFormat::Jpeg, 95).unwrap();
        let mut broken = plain[..2].to_vec();
        broken.extend([0xFF, 0xE1, 0x00, 0x0A]);
        broken.extend(b"Exif\0\0MM");
        broken.extend(&plain[2..]);
        std::fs::write(&damaged, broken).unwrap();
        let run = |steps: &str, path: &PathBuf, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: vec![path.clone()], steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: None, output_location: OutputLocation::CustomFolder(root.join(folder)),
            })).remove(0)
        };

        let turned = run(r#"{"rotate":{"degrees":90,"flip":"none"}}"#, &sideways, "turned");
        assert_eq!(turned.detail, format!("{ORIENTATION_APPLIED_FIRST} {REENCODED_AFTER_ROTATING}"), "both notes show when the stack rotates an oriented photo");
        let rotated = image::open(&turned.output_paths()[0]).unwrap();
        assert_eq!((rotated.width(), rotated.height()), (64, 96), "the rotate step turns the upright photo, not the stored pixels");
        // Upright red top-left turns to the top-right after a clockwise quarter turn.
        let rgb = rotated.to_rgb8();
        assert!(rgb.get_pixel(61, 2).0[0] > 200 && rgb.get_pixel(61, 2).0[1] < 60, "{:?}", rgb.get_pixel(61, 2));

        let level = run(r#"{"resize":{"width":0,"height":0,"mode":"longestSide","percentage":100,"longestSide":48,"resampling":"lanczos","keepAspectRatio":true}}"#, &neutral, "level");
        assert_eq!(level.detail, "Image saved", "a neutral tag changes nothing, so there is nothing to report");
        assert_upright_corners(&image::open(&level.output_paths()[0]).unwrap(), "neutral orientation");

        assert!(crate::kit::images::metadata::read_file(&damaged).is_err(), "the fixture's EXIF is unreadable");
        let kept = run(r#"{"resize":{"width":0,"height":0,"mode":"longestSide","percentage":100,"longestSide":48,"resampling":"lanczos","keepAspectRatio":true}}"#, &damaged, "damaged");
        assert!(kept.error().is_none(), "damaged metadata never fails a decodable image: {:?}", kept.error());
        assert_eq!(kept.detail, "Image saved");
        assert_upright_corners(&image::open(&kept.output_paths()[0]).unwrap(), "damaged metadata");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn convert_encodes_lossy_targets_at_the_shared_quality_of_90() {
        let root = sandbox("convert-quality");
        let sources = convert_sources(&root);
        // WebP from a PNG is lossless, so the lossy WebP rule is read from the JPEG source.
        for (source, format, target) in [(&sources[0], "jpg", crate::kit::images::OutputFormat::Jpeg), (&sources[1], "webp", crate::kit::images::OutputFormat::WebP)] {
            let picture = image::open(source).unwrap();
            let outcomes = convert_batch(&[source.clone()], format, location(&root, format));
            let bytes = std::fs::read(&outcomes[0].output_paths()[0]).unwrap();
            assert_eq!(bytes, crate::kit::images::encode(&picture, target, crate::kit::images::DEFAULT_QUALITY).unwrap(), "{format} uses quality 90");
            assert_ne!(bytes, crate::kit::images::encode(&picture, target, 80).unwrap(), "{format} no longer uses quality 80");
        }
        assert_eq!(crate::kit::images::DEFAULT_QUALITY, 90);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn edit_stack_keeps_or_converts_the_output_format_and_reports_flattening_and_8_bit() {
        use crate::kit::contracts::WarningKind;
        use crate::kit::images::tools::{REDUCED_TO_8_BIT, TRANSPARENCY_FLATTENED};
        use crate::kit::images::{encode, has_transparency, OutputFormat};
        let root = sandbox("edit_stack_output_format");
        let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 32, |x, y| if x < 32 { Rgba([255, 0, 0, (y * 4) as u8]) } else { Rgba([0, 0, 255, 255]) }));
        let opaque = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 32, |x, y| Rgba([(x * 4) as u8, (y * 8) as u8, 90, 255])));
        let badge = root.join("badge.png");
        let jpeg = root.join("photo.jpg");
        let webp = root.join("still.webp");
        let heic = root.join("phone.heic");
        let deep = root.join("deep.png");
        transparent.save(&badge).unwrap();
        opaque.to_rgb8().save(&jpeg).unwrap();
        std::fs::write(&webp, encode(&opaque, OutputFormat::WebP, 90).unwrap()).unwrap();
        std::fs::write(&heic, encode(&opaque, OutputFormat::Heic, 90).unwrap()).unwrap();
        image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(64, 32, |x, y| image::Rgb([(x * 1000) as u16, (y * 2000) as u16, 40_000]))).save(&deep).unwrap();
        let inputs = [badge.clone(), jpeg.clone(), webp.clone(), heic.clone(), deep.clone()];
        let originals = inputs.iter().map(|path| (Original::of(path), std::fs::read(path).unwrap())).collect::<Vec<_>>();
        // A crop that keeps all but the last two columns, so no input is left as it is.
        let crop = r#"{"crop":{"x":0,"y":0,"width":62,"height":32,"mode":"rectangle","aspectWidth":0,"aspectHeight":0,"anchor":"custom"}}"#;
        let run = |paths: &[PathBuf], steps: &str, format: Option<&str>, folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: paths.to_vec(), steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: format.map(str::to_string), output_location: OutputLocation::CustomFolder(root.join(folder)),
            }))
        };
        let warnings = |outcome: &JobOutcome| outcome.warnings.iter().map(|warning| (warning.kind.clone(), warning.message.clone())).collect::<Vec<_>>();
        let flattened = (WarningKind::TransparencyFlattened, TRANSPARENCY_FLATTENED.to_string());
        let reduced = (WarningKind::PrecisionReduced, REDUCED_TO_8_BIT.to_string());
        let decoded_format = |path: &PathBuf| {
            let bytes = std::fs::read(path).unwrap();
            match image::guess_format(&bytes) {
                Ok(format) => format!("{format:?}"),
                Err(_) => { heif::decode(&bytes).expect("decodes as HEIC"); "Heic".to_string() }
            }
        };

        for (format, extension, expected) in [(None, None, None), (Some("jpg"), Some("jpg"), Some("Jpeg")), (Some("png"), Some("png"), Some("Png")), (Some("webp"), Some("webp"), Some("WebP")), (Some("heic"), Some("heic"), Some("Heic"))] {
            let folder = format!("as-{}", format.unwrap_or("original"));
            let outcomes = run(&inputs, crop, format, &folder);
            for ((outcome, input), keep) in outcomes.iter().zip(&inputs).zip(["png", "jpg", "webp", "heic", "png"]) {
                assert!(outcome.error().is_none(), "{} as {folder}: {:?}", input.display(), outcome.error());
                let extension = extension.unwrap_or(keep);
                let stem = input.file_stem().unwrap().to_str().unwrap();
                assert_eq!(outcome.output_paths(), [root.join(&folder).join(format!("{stem}-cropped.{extension}"))]);
                let expected = expected.unwrap_or(match keep { "jpg" => "Jpeg", "webp" => "WebP", "heic" => "Heic", _ => "Png" });
                assert_eq!(decoded_format(&outcome.output_paths()[0]), expected, "{} as {folder}", input.display());
            }
            assert_eq!(warnings(&outcomes[0]), if format == Some("jpg") { vec![flattened.clone()] } else { vec![] }, "badge as {folder}");
            for index in 1..4 { assert!(outcomes[index].warnings.is_empty(), "{} as {folder}", inputs[index].display()); }
            assert_eq!(warnings(&outcomes[4]), if matches!(format, None | Some("png")) { vec![] } else { vec![reduced.clone()] }, "deep as {folder}");
        }

        let flat = image::open(root.join("as-jpg").join("badge-cropped.jpg")).unwrap().to_rgb8();
        let clear = flat.get_pixel(8, 0).0;
        assert!(clear.iter().all(|channel| *channel > 245), "fully clear pixels become white, not their hidden colour: {clear:?}");
        let half = flat.get_pixel(8, 30).0;
        assert!(half[0] > 230 && (100..175).contains(&half[1]), "half-clear red mixes with white: {half:?}");
        let blue = flat.get_pixel(56, 16).0;
        assert!(blue[2] > 200 && blue[0] < 40, "opaque pixels keep their colour: {blue:?}");

        let every_step = r#"{"crop":{"x":0,"y":0,"width":0,"height":0,"mode":"aspectRatio","aspectWidth":1,"aspectHeight":1,"anchor":"start"},"resize":{"width":0,"height":0,"mode":"percentage","percentage":50,"longestSide":0,"resampling":"lanczos","keepAspectRatio":true},"rotate":{"degrees":90,"flip":"horizontal"},"tone":{"brightness":10,"contrast":15,"saturation":-20,"exposure":0}}"#;
        for format in ["png", "webp", "heic"] {
            let outcome = run(std::slice::from_ref(&badge), every_step, Some(format), &format!("alpha-{format}")).remove(0);
            assert!(outcome.error().is_none() && outcome.warnings.is_empty(), "{format}: {:?} {:?}", outcome.error(), outcome.warnings);
            let bytes = std::fs::read(&outcome.output_paths()[0]).unwrap();
            let output = if format == "heic" { heif::decode(&bytes).unwrap() } else { image::load_from_memory(&bytes).unwrap() };
            assert!(output.color().has_alpha() && has_transparency(&output), "{format} keeps transparency");
            assert_eq!((output.width(), output.height()), (16, 16));
            if format == "png" {
                // Alpha in the 32 × 32 crop rises down the rows; turned a quarter and mirrored, it rises along the top row.
                let rgba = output.to_rgba8();
                assert!(rgba.get_pixel(0, 0).0[3] < 16 && rgba.get_pixel(15, 0).0[3] > 100, "{:?} {:?}", rgba.get_pixel(0, 0), rgba.get_pixel(15, 0));
            }
        }

        let toned = run(std::slice::from_ref(&jpeg), r#"{"tone":{"brightness":10,"contrast":0,"saturation":0,"exposure":0}}"#, Some("jpg"), "toned").remove(0);
        assert!(toned.error().is_none() && toned.warnings.is_empty(), "{:?}", toned.warnings);

        let deep_png = image::open(&run(std::slice::from_ref(&deep), crop, Some("png"), "deep-png")[0].output_paths()[0]).unwrap();
        assert_eq!(deep_png.color(), image::ColorType::Rgb16);
        let deep_toned = run(std::slice::from_ref(&deep), r#"{"tone":{"brightness":10,"contrast":0,"saturation":0,"exposure":0}}"#, None, "deep-toned").remove(0);
        assert_eq!(warnings(&deep_toned), vec![reduced.clone()]);
        assert_eq!(image::open(&deep_toned.output_paths()[0]).unwrap().color(), image::ColorType::Rgba8);
        let deep_heic = heif::decode(&std::fs::read(root.join("as-heic").join("deep-cropped.heic")).unwrap()).unwrap();
        assert!(!crate::kit::images::has_high_bit_depth(deep_heic.color()), "HEIC output is 8 bits per channel: {:?}", deep_heic.color());

        let unknown = run(std::slice::from_ref(&badge), crop, Some("tiff"), "unknown").remove(0);
        assert!(unknown.error().is_some_and(|error| matches!(error.kind, ErrorKind::InvalidInput)));
        assert_eq!(std::fs::read_dir(root.join("unknown")).unwrap().count(), 0);

        for (original, bytes) in &originals {
            original.assert_untouched();
            assert_eq!(&std::fs::read(&original.path).unwrap(), bytes);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_stack_skips_each_file_it_cannot_change_unless_the_format_changes() {
        use crate::kit::contracts::{OutcomeState, SkipCode};
        use crate::kit::images::tools::NO_CHANGES;
        use crate::kit::images::{encode, OutputFormat};
        let root = sandbox("edit_stack_neutral");
        let pattern = |width: u32, height: u32| image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| Rgba([(x * 3) as u8, (y * 5) as u8, 90, 255])));
        let wide = root.join("wide.png");
        let large = root.join("large.png");
        let small = root.join("small.png");
        let photo = root.join("photo.jpeg");
        let still = root.join("still.webp");
        let phone = root.join("phone.heic");
        let sideways = root.join("sideways.jpg");
        pattern(64, 32).save(&wide).unwrap();
        pattern(96, 48).save(&large).unwrap();
        pattern(40, 20).save(&small).unwrap();
        pattern(64, 32).to_rgb8().save(&photo).unwrap();
        std::fs::write(&still, encode(&pattern(64, 32), OutputFormat::WebP, 90).unwrap()).unwrap();
        std::fs::write(&phone, encode(&pattern(64, 32), OutputFormat::Heic, 90).unwrap()).unwrap();
        // Stored 64 x 96 with orientation 6, so it is 96 x 64 upright.
        oriented_jpeg(&sideways, 6);
        let originals = [&wide, &large, &small, &photo, &still, &phone, &sideways].map(|path| (Original::of(path), std::fs::read(path).unwrap()));
        let run = |paths: &[&PathBuf], steps: &str, format: Option<&str>, folder: &str| {
            let folder = root.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: paths.iter().map(|path| (*path).clone()).collect(), steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: format.map(str::to_string), output_location: OutputLocation::CustomFolder(folder),
            }))
        };
        let written = |folder: &str| std::fs::read_dir(root.join(folder)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        let assert_skipped = |outcome: &JobOutcome, label: &str| {
            let OutcomeState::Skipped { reason } = &outcome.state else { panic!("{label}: {} should be Skipped, got {:?}", outcome.input_path.display(), outcome.state) };
            assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NoEffectiveChange, NO_CHANGES), "{label}");
            assert!(outcome.output_paths().is_empty(), "{label}");
        };
        let crop_all = r#""crop":{"x":0,"y":0,"width":64,"height":32,"mode":"rectangle","aspectWidth":0,"aspectHeight":0,"anchor":"custom"}"#;
        let crop_ratio = r#""crop":{"x":0,"y":0,"width":0,"height":0,"mode":"aspectRatio","aspectWidth":2,"aspectHeight":1,"anchor":"center"}"#;
        let resize_exact = r#""resize":{"width":64,"height":32,"mode":"exact","percentage":100,"longestSide":0,"resampling":"lanczos","keepAspectRatio":false}"#;
        let resize_box = r#""resize":{"width":200,"height":32,"mode":"exact","percentage":100,"longestSide":0,"resampling":"lanczos","keepAspectRatio":true}"#;
        let resize_percent = r#""resize":{"width":0,"height":0,"mode":"percentage","percentage":100,"longestSide":0,"resampling":"lanczos","keepAspectRatio":true}"#;
        let resize_longest = r#""resize":{"width":0,"height":0,"mode":"longestSide","percentage":100,"longestSide":64,"resampling":"nearest","keepAspectRatio":true}"#;
        let rotate_none = r#""rotate":{"degrees":0,"flip":"none"}"#;
        let rotate_full = r#""rotate":{"degrees":360,"flip":"none"}"#;
        let tone_zero = r#""tone":{"brightness":0,"contrast":0,"saturation":0,"exposure":0}"#;
        let every = format!("{crop_ratio},{resize_longest},{rotate_none},{tone_zero}");

        let same_size = [&wide, &photo, &still, &phone];
        for (label, steps) in [("crop-all", crop_all), ("crop-ratio", crop_ratio), ("resize-exact", resize_exact), ("resize-box", resize_box), ("resize-percent", resize_percent), ("resize-longest", resize_longest), ("rotate-none", rotate_none), ("rotate-full", rotate_full), ("tone-zero", tone_zero), ("every", every.as_str())] {
            for format in [None, Some("same")] {
                let folder = format!("{label}-{}", format.unwrap_or("original"));
                let outcomes = match format {
                    // Choosing the format each input already has is the same as keeping it.
                    Some(_) => same_size.iter().zip(["png", "jpg", "webp", "heic"]).map(|(path, ext)| run(&[path], &format!("{{{steps}}}"), Some(ext), &folder).remove(0)).collect::<Vec<_>>(),
                    None => run(&same_size, &format!("{{{steps}}}"), None, &folder),
                };
                assert_eq!(outcomes.iter().map(|outcome| &outcome.input_path).collect::<Vec<_>>(), same_size.to_vec(), "{folder}: in input order");
                for outcome in &outcomes { assert_skipped(outcome, &folder); }
                assert!(written(&folder).is_empty(), "{folder}: nothing is written or reserved, found {:?}", written(&folder));
            }
        }

        for (label, steps) in [
            ("crop-smaller", r#""crop":{"x":0,"y":0,"width":63,"height":32,"mode":"rectangle","aspectWidth":0,"aspectHeight":0,"anchor":"custom"}"#.to_string()),
            ("resize-up", r#""resize":{"width":0,"height":0,"mode":"percentage","percentage":101,"longestSide":0,"resampling":"lanczos","keepAspectRatio":true}"#.to_string()),
            ("rotate-turn", r#""rotate":{"degrees":180,"flip":"none"}"#.to_string()),
            ("rotate-mirror", r#""rotate":{"degrees":0,"flip":"horizontal"}"#.to_string()),
            ("tone-exposure", format!(r#"{crop_all},"tone":{{"brightness":0,"contrast":0,"saturation":0,"exposure":1}}"#)),
            ("watermark-text", format!(r#"{every},"watermark":{{"text":"T","size":0.3,"opacity":70,"rotation":0,"position":{{"anchorX":1,"anchorY":1}}}}"#)),
        ] {
            let outcome = run(&[&wide], &format!("{{{steps}}}"), None, label).remove(0);
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{label}: {:?}", outcome.state);
            assert_eq!(written(label).len(), 1, "{label}");
        }
        let outside = run(&[&small], &format!("{{{crop_all}}}"), None, "outside").remove(0);
        assert!(outside.error().is_some_and(|error| matches!(error.kind, ErrorKind::InvalidInput)), "{:?}", outside.state);

        let mixed = run(&[&large, &wide, &small], &format!("{{{resize_longest}}}"), None, "mixed");
        assert_eq!(mixed.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), vec![large.clone(), wide.clone(), small.clone()]);
        assert_skipped(&mixed[1], "mixed");
        for (outcome, name, size) in [(&mixed[0], "large-resized.png", (64, 32)), (&mixed[2], "small-resized.png", (64, 32))] {
            assert_eq!(outcome.output_paths(), [root.join("mixed").join(name)]);
            let resized = image::open(&outcome.output_paths()[0]).unwrap();
            assert_eq!((resized.width(), resized.height()), size);
        }
        let mut names = written("mixed");
        names.sort();
        assert_eq!(names, ["large-resized.png", "small-resized.png"], "the skipped file has no output");

        let decoded_format = |path: &PathBuf| {
            let bytes = std::fs::read(path).unwrap();
            match image::guess_format(&bytes) {
                Ok(format) => format!("{format:?}"),
                Err(_) => { heif::decode(&bytes).expect("decodes as HEIC"); "Heic".to_string() }
            }
        };
        for (input, format, name, expected) in [(&wide, "jpg", "wide-edited.jpg", "Jpeg"), (&photo, "png", "photo-edited.png", "Png"), (&still, "heic", "still-edited.heic", "Heic"), (&phone, "webp", "phone-edited.webp", "WebP")] {
            let folder = format!("convert-{format}");
            let outcome = run(&[input], &format!("{{{every}}}"), Some(format), &folder).remove(0);
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{} as {format}: {:?}", input.display(), outcome.state);
            assert_eq!(outcome.output_paths(), [root.join(&folder).join(name)]);
            assert_eq!(written(&folder), [name], "exactly one file is written");
            assert_eq!(decoded_format(&outcome.output_paths()[0]), expected);
        }

        // Neutrality is measured on the upright image: the stored 64 x 96 size is a change, the upright 96 x 64 is not.
        let upright = r#"{"resize":{"width":96,"height":64,"mode":"exact","percentage":100,"longestSide":0,"resampling":"lanczos","keepAspectRatio":false}}"#;
        let stored = r#"{"resize":{"width":64,"height":96,"mode":"exact","percentage":100,"longestSide":0,"resampling":"lanczos","keepAspectRatio":false}}"#;
        assert_skipped(&run(&[&sideways], upright, None, "upright").remove(0), "upright size");
        assert!(written("upright").is_empty());
        let turned = run(&[&sideways], stored, None, "stored").remove(0);
        let resized = image::open(&turned.output_paths()[0]).unwrap();
        assert_eq!((resized.width(), resized.height()), (64, 96), "the stored size is a real resize of the upright photo");

        for (original, bytes) in &originals {
            original.assert_untouched();
            assert_eq!(&std::fs::read(&original.path).unwrap(), bytes);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_stack_removes_metadata_keeping_orientation_and_colour_profile() {
        use crate::kit::contracts::{OutcomeState, SkipCode};
        use crate::kit::images::metadata::{self, fixtures::{self, Wanted}};
        use crate::kit::images::strip::{self, CLEANED_LOSSLESSLY, NO_METADATA, REENCODED_TO_CLEAN};
        let root = sandbox("edit_stack_metadata");
        let everything = Wanted { exif: true, gps: true, orientation: Some(6), xmp: true, iptc: true, comments: true, icc: true };
        let files = [
            ("tagged.jpg", fixtures::jpeg(everything)),
            ("tagged.png", fixtures::png(everything)),
            ("tagged.webp", fixtures::webp(Wanted { exif: true, gps: true, xmp: true, icc: true, ..Wanted::default() })),
            ("tagged.heic", fixtures::heic(Wanted { exif: true, gps: true, xmp: true, ..Wanted::default() })),
            ("profile-only.png", fixtures::png(Wanted { icc: true, ..Wanted::default() })),
            ("upright.jpg", strip::clean_jpeg(&fixtures::jpeg(Wanted::default()), Some(3)).unwrap()),
        ];
        let paths = files.iter().map(|(name, bytes)| { let path = root.join(name); std::fs::write(&path, bytes).unwrap(); path }).collect::<Vec<_>>();
        let originals = paths.iter().map(Original::of).collect::<Vec<_>>();
        let run = |paths: &[PathBuf], steps: &str, format: Option<&str>, folder: &str| {
            let folder = root.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            tauri::async_runtime::block_on(export_image_edit_stack(RunEvents::silent(), ImageEditStackRequest {
                paths: paths.to_vec(), steps: serde_json::from_str::<ImageEditSteps>(steps).unwrap(), format: format.map(str::to_string), output_location: OutputLocation::CustomFolder(folder),
            }))
        };
        let clean = |path: &PathBuf| {
            let found = metadata::read_file(path).unwrap();
            assert!(strip::removable(&found).is_empty() && !found.gps, "{} still holds {found:?}", path.display());
            found
        };

        let outcomes = run(&paths, r#"{"metadata":{}}"#, None, "strip");
        assert_eq!(outcomes.iter().map(|outcome| &outcome.input_path).collect::<Vec<_>>(), paths.iter().collect::<Vec<_>>(), "in input order");
        for (outcome, name) in [(&outcomes[0], "tagged-stripped.jpg"), (&outcomes[1], "tagged-stripped.png")] {
            assert_eq!(outcome.output_paths(), [root.join("strip").join(name)], "{:?}", outcome.state);
            assert_eq!(outcome.detail, format!("{CLEANED_LOSSLESSLY} Removed: Camera details, GPS location, XMP, IPTC, comments. Kept: Orientation, colour profile."));
            let saved = clean(&outcome.output_paths()[0]);
            assert_eq!((saved.orientation, saved.icc), (Some(6), true), "{name}");
            let source = image::open(&outcome.input_path).unwrap().to_rgb8();
            assert_eq!(image::open(&outcome.output_paths()[0]).unwrap().to_rgb8(), source, "{name}: the pixels are copied, not re-encoded");
        }
        // WebP and HEIC are re-encoded at quality 90. WebP keeps its profile; HEIC can't hold one here.
        assert_eq!(outcomes[2].output_paths(), [root.join("strip").join("tagged-stripped.webp")]);
        assert_eq!(outcomes[2].detail, format!("{REENCODED_TO_CLEAN} Removed: Camera details, GPS location, XMP. Kept: Colour profile."));
        assert!(clean(&outcomes[2].output_paths()[0]).icc);
        assert_eq!(outcomes[3].output_paths(), [root.join("strip").join("tagged-stripped.heic")]);
        assert_eq!(outcomes[3].detail, format!("{REENCODED_TO_CLEAN} Removed: Camera details, GPS location, XMP."));
        clean(&outcomes[3].output_paths()[0]);
        heif::decode(&std::fs::read(&outcomes[3].output_paths()[0]).unwrap()).expect("the cleaned HEIC decodes");
        // A profile or an orientation alone is nothing to remove, so no copy is made.
        for outcome in &outcomes[4..] {
            let OutcomeState::Skipped { reason } = &outcome.state else { panic!("{} should be Skipped, got {:?}", outcome.input_path.display(), outcome.state) };
            assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NoEffectiveChange, NO_METADATA));
        }
        let mut written = std::fs::read_dir(root.join("strip")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["tagged-stripped.heic", "tagged-stripped.jpg", "tagged-stripped.png", "tagged-stripped.webp"]);

        let resize = r#""resize":{"width":0,"height":0,"mode":"longestSide","percentage":100,"longestSide":8,"resampling":"lanczos","keepAspectRatio":true}"#;
        let combined = run(&paths[..1], &format!(r#"{{{resize},"metadata":{{}}}}"#), None, "combined").remove(0);
        assert_eq!(combined.output_paths(), [root.join("combined").join("tagged-edited.jpg")], "{:?}", combined.state);
        assert!(combined.detail.ends_with("Removed: Camera details, GPS location, XMP, IPTC, comments. Kept: Orientation, colour profile."), "{}", combined.detail);
        let saved = clean(&combined.output_paths()[0]);
        assert_eq!((saved.orientation, saved.icc), (None, true));
        let converted = run(&paths[1..2], r#"{"metadata":{}}"#, Some("jpg"), "converted").remove(0);
        assert_eq!(converted.output_paths(), [root.join("converted").join("tagged-stripped.jpg")], "{:?}", converted.state);
        assert!(clean(&converted.output_paths()[0]).icc);
        let profile_only = run(&paths[4..5], r#"{"metadata":{}}"#, Some("webp"), "profile-only").remove(0);
        assert_eq!(profile_only.output_paths(), [root.join("profile-only").join("profile-only-stripped.webp")], "{:?}", profile_only.state);

        let broken = root.join("broken.png");
        let mut bytes = files[1].1.clone();
        // The XMP text chunk no longer matches its checksum, though the pixels still decode.
        let xmp = bytes.windows(17).position(|window| window == b"XML:com.adobe.xmp").unwrap();
        bytes[xmp + 25] ^= 0xFF;
        std::fs::write(&broken, &bytes).unwrap();
        image::open(&broken).expect("the pixels still decode");
        let failed = run(std::slice::from_ref(&broken), r#"{"metadata":{}}"#, None, "broken").remove(0);
        assert!(failed.error().is_some_and(|error| error.message.starts_with("Could not read this image's metadata")), "{:?}", failed.state);
        assert_eq!(std::fs::read_dir(root.join("broken")).unwrap().count(), 0);

        for original in &originals { original.assert_untouched(); }
        for ((_, bytes), path) in files.iter().zip(&paths) { assert_eq!(&std::fs::read(path).unwrap(), bytes); }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn jpeg_encoding_flattens_transparency_onto_white_for_every_image_tool() {
        let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0])));
        let bytes = crate::kit::images::encode(&transparent, crate::kit::images::OutputFormat::Jpeg, 90).unwrap();
        assert!(image::load_from_memory(&bytes).unwrap().to_rgb8().pixels().all(|pixel| pixel.0.iter().all(|channel| *channel > 245)), "clear black becomes white, not black");
    }

    #[test]
    fn convert_fails_an_unreadable_image_alone() {
        let root = sandbox("convert-unreadable");
        let sources = convert_sources(&root);
        let broken = root.join("broken.jpg");
        std::fs::write(&broken, b"not an image").unwrap();
        let batch = vec![sources[0].clone(), broken.clone(), sources[2].clone()];
        let outcomes = convert_batch(&batch, "heic", location(&root, "out"));
        assert_eq!(outcomes.len(), 3);
        assert!(outcomes[0].error().is_none() && outcomes[2].error().is_none(), "the readable images still convert");
        assert_eq!(outcomes[1].input_path, broken);
        assert!(outcomes[1].error().is_some(), "the unreadable image fails");
        assert!(outcomes[1].output_paths().is_empty());
        let mut written: Vec<String> = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        written.sort();
        assert_eq!(written, ["a-converted.heic", "c-converted.heic"]);
        assert_eq!(std::fs::read(&broken).unwrap(), b"not an image");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_numbers_outputs_instead_of_replacing_existing_files() {
        let root = sandbox("convert-collision");
        let source = convert_sources(&root).remove(0);
        let folder = root.join("out");
        let existing = folder.join("a-converted.jpg");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&existing, b"keep me").unwrap();
        for expected in ["a-converted-1.jpg", "a-converted-2.jpg"] {
            let outcomes = convert_batch(&[source.clone()], "jpg", OutputLocation::CustomFolder(folder.clone()));
            assert_eq!(outcomes[0].output_paths(), [folder.join(expected)]);
        }
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep me");
        let _ = std::fs::remove_dir_all(root);
    }

    fn decoded_pixels(path: &PathBuf, format: &str) -> image::RgbaImage {
        let bytes = std::fs::read(path).unwrap();
        if format == "heic" { return heif::decode(&bytes).unwrap().to_rgba8(); }
        image::load_from_memory(&bytes).unwrap().to_rgba8()
    }

    fn worst_channel_difference(a: &image::RgbaImage, b: &image::RgbaImage) -> u8 {
        assert_eq!(a.dimensions(), b.dimensions());
        a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
    }

    #[test]
    fn convert_turns_fax_and_jpeg_compressed_tiff_into_every_target() {
        use fax::{encoder::Encoder, Color, VecWriter};
        use image::{Luma, Rgb, RgbImage};
        let root = sandbox("convert-tiff-compressions");
        let (width, height) = (37u32, 9u32);
        let ink = |x: u32, y: u32| (x * 3 + y * 5) % 7 < 3 || x == y;
        let mut encoder = Encoder::new(VecWriter::new());
        for y in 0..height {
            encoder.encode_line((0..width).map(|x| if ink(x, y) { Color::Black } else { Color::White }), width as u16).unwrap();
        }
        let g4 = root.join("g4.tif");
        std::fs::write(&g4, fax::tiff::wrap(&encoder.finish().unwrap().finish(), width, height)).unwrap();
        let g4_pixels = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(width, height, |x, y| Luma([if ink(x, y) { 0 } else { 255 }]))).to_rgba8();

        // One white run of 8 per row, as Group 3 one-dimensional codes.
        let row = "000000000001".to_string() + "10011";
        let mut bits = row.repeat(4);
        while bits.len() % 8 != 0 { bits.push('0'); }
        let data = bits.as_bytes().chunks(8).map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 2).unwrap()).collect::<Vec<_>>();
        let g3 = root.join("g3.tiff");
        std::fs::write(&g3, raw_tiff(&[(8, 4, vec![(258, vec![1]), (259, vec![3]), (262, vec![0]), (266, vec![1]), (277, vec![1]), (292, vec![0])], data)])).unwrap();
        let g3_pixels = image::RgbaImage::from_pixel(8, 4, Rgba([255, 255, 255, 255]));

        let photo = RgbImage::from_fn(16, 8, |x, y| Rgb([(x * 15) as u8, (y * 30) as u8, 160]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&photo).unwrap();
        let jpeg_pixels = image::load_from_memory(&jpeg).unwrap().to_rgba8();
        let jpeg_tiff = root.join("photo.tif");
        std::fs::write(&jpeg_tiff, raw_tiff(&[(16, 8, vec![(258, vec![8, 8, 8]), (259, vec![7]), (262, vec![6]), (277, vec![3]), (530, vec![1, 1])], jpeg)])).unwrap();

        let sources = [(g4.clone(), g4_pixels), (g3.clone(), g3_pixels), (jpeg_tiff.clone(), jpeg_pixels)];
        let paths = sources.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        for format in ["jpg", "png", "webp", "heic"] {
            let outcomes = convert_batch(&paths, format, location(&root, &format!("out-{format}")));
            for ((source, expected), outcome) in sources.iter().zip(&outcomes) {
                assert!(outcome.error().is_none(), "{} to {format}: {}", source.display(), outcome.error().cloned().unwrap_or_default());
                let stem = source.file_stem().unwrap().to_string_lossy();
                assert_eq!(outcome.output_paths(), [root.join(format!("out-{format}")).join(format!("{stem}-converted.{format}"))], "a one-page TIFF keeps the plain name");
                let written = decoded_pixels(&outcome.output_paths()[0], format);
                match format {
                    "png" | "webp" => assert_eq!(worst_channel_difference(&written, expected), 0, "{} to {format} keeps every pixel", source.display()),
                    _ => {
                        let mean = written.as_raw().iter().zip(expected.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>() / written.as_raw().len() as u64;
                        assert!(mean <= 16, "{} to {format} stays close to the source, mean channel difference {mean}", source.display());
                    }
                }
                if format == "webp" {
                    assert!(webp_is_lossless(&std::fs::read(&outcome.output_paths()[0]).unwrap()), "WebP from TIFF is lossless");
                }
            }
        }
        for (path, original) in paths.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_writes_one_file_per_tiff_page_in_page_order_on_one_result() {
        use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage, RgbaImage};
        let root = sandbox("convert-tiff-pages");
        let pages = [
            DynamicImage::ImageLuma8(GrayImage::from_fn(5, 2, |x, y| Luma([(x * 40 + y * 7) as u8]))),
            DynamicImage::ImageRgb8(RgbImage::from_fn(4, 3, |x, y| Rgb([(x * 50) as u8, (y * 60) as u8, 77]))),
            DynamicImage::ImageRgba8(RgbaImage::from_fn(3, 2, |x, y| Rgba([10, (x * 70) as u8, (y * 90) as u8, (x * 80 + 20) as u8]))),
        ];
        let scan = root.join("scan.tiff");
        write_tiff(&scan, &pages);
        let original = std::fs::read(&scan).unwrap();

        for format in ["png", "webp"] {
            let folder = root.join(format!("out-{format}"));
            let outcomes = convert_batch(&[scan.clone()], format, location(&root, &format!("out-{format}")));
            assert_eq!(outcomes.len(), 1, "every page is listed on the file's one result");
            let outcome = &outcomes[0];
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.output_paths(), (1..=3).map(|page| folder.join(format!("scan-converted-p{page}.{format}"))).collect::<Vec<_>>());
            assert_eq!(outcome.detail, "3 files, one per page.");
            for (path, page) in outcome.output_paths().iter().zip(&pages) {
                assert_eq!(decoded_pixels(path, format), page.to_rgba8(), "{} holds its page's pixels", path.display());
            }
            if format == "webp" {
                for path in outcome.output_paths() { assert!(webp_is_lossless(&std::fs::read(path).unwrap())); }
            }
            assert_eq!(file_names(&folder).len(), 3);
        }
        let jpeg = convert_batch(&[scan.clone()], "jpg", location(&root, "out-jpg"));
        assert_eq!(jpeg[0].output_paths().len(), 3);
        assert_eq!(warning_codes(&jpeg[0]), [WarningKind::TransparencyFlattened], "a warning shared by pages is listed once, from the translucent third page");
        assert_eq!(std::fs::read(&scan).unwrap(), original, "the TIFF stays untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_numbers_each_tiff_page_name_on_its_own() {
        let root = sandbox("convert-tiff-page-collision");
        let scan = root.join("scan.tif");
        std::fs::write(&scan, raw_tiff(&[gray_tiff_page(2, 1, 1, vec![1, 2]), gray_tiff_page(2, 1, 1, vec![3, 4]), gray_tiff_page(2, 1, 1, vec![5, 6])])).unwrap();
        let folder = root.join("out");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("scan-converted-p2.png"), b"keep me").unwrap();

        let first = convert_batch(&[scan.clone()], "png", OutputLocation::CustomFolder(folder.clone()));
        assert_eq!(first[0].output_paths(), ["scan-converted-p1.png", "scan-converted-p2-1.png", "scan-converted-p3.png"].map(|name| folder.join(name)));
        let second = convert_batch(&[scan.clone()], "png", OutputLocation::CustomFolder(folder.clone()));
        assert_eq!(second[0].output_paths(), ["scan-converted-p1-1.png", "scan-converted-p2-2.png", "scan-converted-p3-1.png"].map(|name| folder.join(name)));
        assert_eq!(std::fs::read(folder.join("scan-converted-p2.png")).unwrap(), b"keep me", "an existing page name is never replaced");
        assert_eq!(decoded_pixels(&folder.join("scan-converted-p2-1.png"), "png"), image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![3, 4]).unwrap()).to_rgba8());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_fails_a_tiff_at_its_unreadable_page_and_removes_the_pages_it_saved() {
        let root = sandbox("convert-tiff-bad-page");
        let sources = convert_sources(&root);
        let one_saved = root.join("fax.tif");
        std::fs::write(&one_saved, raw_tiff(&[gray_tiff_page(2, 2, 1, vec![1, 2, 3, 4]), gray_tiff_page(2, 2, 32809, vec![5, 6, 7, 8]), gray_tiff_page(2, 2, 1, vec![9, 10, 11, 12])])).unwrap();
        let two_saved = root.join("scan.tiff");
        std::fs::write(&two_saved, raw_tiff(&[gray_tiff_page(1, 1, 1, vec![1]), gray_tiff_page(1, 1, 1, vec![2]), gray_tiff_page(1, 1, 32809, vec![3])])).unwrap();
        let batch = vec![sources[0].clone(), one_saved.clone(), two_saved.clone(), sources[1].clone()];
        let originals = batch.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let folder = root.join("out");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("scan-converted-p1.webp"), b"earlier run").unwrap();

        let outcomes = convert_batch(&batch, "webp", location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), batch);
        assert!(outcomes[0].error().is_none() && outcomes[3].error().is_none(), "the other images still convert");
        let error = outcomes[1].error().expect("the TIFF with an unreadable page fails");
        assert_eq!(error.kind, ErrorKind::Processing);
        assert!(error.message.contains("TIFF page 2 of 3 can't be read") && !error.message.contains("saved"), "{}", error.message);
        assert!(outcomes[1].output_paths().is_empty(), "the failed row lists no pages");
        let error = outcomes[2].error().expect("the TIFF with an unreadable last page fails");
        assert!(error.message.contains("TIFF page 3 of 3 can't be read") && !error.message.contains("saved"), "{}", error.message);
        assert!(outcomes[2].output_paths().is_empty());
        assert_eq!(file_names(&folder), ["a-converted.webp", "b-converted.webp", "scan-converted-p1.webp"], "a failed TIFF leaves none of its pages");
        assert_eq!(std::fs::read(folder.join("scan-converted-p1.webp")).unwrap(), b"earlier run", "an earlier run's page is untouched");
        for (path, original) in batch.iter().zip(&originals) { assert_eq!(&std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_fails_a_tiff_over_the_recorded_page_limit_and_continues_the_batch() {
        use crate::kit::common::limits::MAX_IMAGE_PAGES;
        let root = sandbox("convert-tiff-limit");
        let sources = convert_sources(&root);
        let long = root.join("long.tiff");
        std::fs::write(&long, raw_tiff(&(0..=MAX_IMAGE_PAGES).map(|page| gray_tiff_page(1, 1, 1, vec![page as u8])).collect::<Vec<_>>())).unwrap();
        let batch = vec![long.clone(), sources[0].clone()];
        let folder = root.join("out");

        let outcomes = convert_batch(&batch, "jpg", location(&root, "out"));

        let error = outcomes[0].error().expect("the TIFF over the page limit must fail");
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::PageCount }, "{}", error.message);
        assert!(error.message.contains("1,000"), "{}", error.message);
        assert!(outcomes[0].output_paths().is_empty());
        assert!(outcomes[1].error().is_none(), "the batch continues past the over-limit TIFF");
        assert_eq!(file_names(&folder), ["a-converted.jpg"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lock_skips_already_protected_files_and_fails_each_legacy_file_with_its_save_as_message_while_modern_files_lock() {
        use crate::kit::contracts::{OutcomeState, SkipCode};
        use crate::kit::office::tests::ppt_plain_fixture;
        use crate::kit::password::tests::{pdf, word_document, workbook};
        enum Expect { Locked, AlreadyProtected, Legacy(&'static str) }
        let already = "Already password-protected. Unlock it first, then lock it again.";
        let fixtures = sandbox("lock-skip-fixtures");
        let root = sandbox("lock-skip-and-legacy");
        let cases: Vec<(&str, Vec<u8>, Expect)> = vec![
            ("signed.pdf", pdf(Some(("owner", "user"))), Expect::AlreadyProtected),
            ("invoice.pdf", std::fs::read(locked_pdf(&fixtures, "invoice", crate::kit::TEST_OVERRIDE_PASSWORD)).unwrap(), Expect::AlreadyProtected),
            ("offer.docx", test_minimal_ooxml_package("docx"), Expect::Locked),
            ("payroll.docx", std::fs::read(locked_docx(&fixtures, "payroll", crate::kit::TEST_OVERRIDE_PASSWORD)).unwrap(), Expect::AlreadyProtected),
            ("minutes.doc", word_document(0), Expect::Legacy("Legacy .doc files can't be locked. Save it as .docx in Word, then add it again.")),
            ("budget.xlsx", test_minimal_ooxml_package("xlsx"), Expect::Locked),
            ("ledger.xls", workbook(false), Expect::Legacy("Legacy .xls files can't be locked. Save it as .xlsx in Excel, then add it again.")),
            ("old-deck.ppt", ppt_plain_fixture(), Expect::Legacy("Legacy .ppt files can't be locked. Save it as .pptx in PowerPoint, then add it again.")),
            ("deck.pptx", test_minimal_ooxml_package("pptx"), Expect::Locked),
        ];
        let inputs = cases.iter().map(|(name, bytes, _)| {
            let input = root.join(name);
            std::fs::write(&input, bytes).unwrap();
            input
        }).collect::<Vec<_>>();

        let outcomes = lock(&inputs, location(&root, "output"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "BatchRunner must preserve the requested input order");
        for ((name, original, expect), outcome) in cases.iter().zip(&outcomes) {
            match (expect, &outcome.state) {
                (Expect::Locked, OutcomeState::Succeeded { output_paths }) => {
                    let stem = name.rsplit_once('.').unwrap();
                    assert_eq!(output_paths, &[root.join("output").join(format!("{}-protected.{}", stem.0, stem.1))], "{name}");
                }
                (Expect::AlreadyProtected, OutcomeState::Skipped { reason }) => {
                    assert_eq!((&reason.code, reason.message.as_str()), (&SkipCode::AlreadyProtected, already), "{name}");
                }
                (Expect::Legacy(message), OutcomeState::Failed { output_paths, error }) => {
                    assert!(output_paths.is_empty(), "{name}");
                    assert_eq!((&error.kind, error.message.as_str()), (&ErrorKind::InvalidInput, *message), "{name}");
                }
                (_, state) => panic!("{name} ended as {state:?}"),
            }
            assert_eq!(&std::fs::read(root.join(name)).unwrap(), original, "original was modified: {name}");
        }
        let mut written = std::fs::read_dir(root.join("output")).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["budget-protected.xlsx", "deck-protected.pptx", "offer-protected.docx"], "skipped and refused files write and reserve nothing");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), cases.len() + 1, "nothing is written beside the inputs");

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(fixtures);
    }

    #[test]
    fn batch_events_start_and_finish_every_file_once_and_match_the_ordered_response() {
        let root = sandbox("batch-events-mixed");
        let first = root.join("first.pdf");
        let broken = root.join("broken.pdf");
        let office = root.join("notes.docx");
        let last = root.join("last.pdf");
        make_pdf(&first, 2);
        std::fs::write(&broken, b"not a pdf").unwrap();
        std::fs::write(&office, b"Office fixture").unwrap();
        make_pdf(&last, 1);
        let inputs = vec![first.clone(), broken.clone(), office.clone(), last.clone()];
        let originals = inputs.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let (outcomes, events) = recorded(|events| protect_files(events, PasswordRequest {
            paths: inputs.clone(),
            password: "secret".into(),
            password_overrides: Default::default(),
            output_location: location(&root, "protected"),
        }));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);
        assert!(outcomes[0].error().is_none() && outcomes[3].error().is_none());
        assert!(outcomes[1].error().is_some());
        assert!(outcomes[2].error().is_some_and(|error| matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput)));
        assert_every_file_streams(&events, &outcomes);
        for (path, original) in inputs.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), original); }
        assert_eq!(std::fs::read_dir(root.join("protected")).unwrap().count(), 2);
    }

    fn recorded<F>(command: impl FnOnce(RunEvents) -> F) -> (Vec<JobOutcome>, Vec<FileEvent>)
    where F: Future<Output = Vec<JobOutcome>> {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let outcomes = tauri::async_runtime::block_on(command(RunEvents::new(move |event| sink.lock().unwrap().push(event))));
        let events = seen.lock().unwrap().clone();
        (outcomes, events)
    }

    fn assert_every_file_streams(events: &[FileEvent], outcomes: &[JobOutcome]) {
        assert_eq!(events.len(), outcomes.len() * 2, "two events per file and nothing else");
        for index in 0..outcomes.len() {
            let started = events.iter().filter(|event| **event == FileEvent::Started { index }).count();
            assert_eq!(started, 1, "file {index} starts exactly once");
            let started_at = events.iter().position(|event| *event == FileEvent::Started { index }).unwrap();
            let finished = events.iter().enumerate().filter_map(|(position, event)| match event {
                FileEvent::Finished { index: finished, outcome } if *finished == index => Some((position, outcome)),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(finished.len(), 1, "file {index} finishes exactly once");
            assert!(started_at < finished[0].0, "file {index} starts before it finishes");
            assert_eq!(finished[0].1, &outcomes[index], "the streamed outcome for file {index} is the final outcome");
        }
    }

    #[test]
    fn scene_export_streams_page_progress_between_start_and_finish() {
        let root = sandbox("scene-export-progress");
        let pdf = root.join("document.pdf"); make_pdf(&pdf, 2);
        let scene: scene::PdfScene = serde_json::from_value(serde_json::json!({ "pages": [
            { "sourceIndex": 1, "width": 612, "height": 792, "rotation": 90, "crop": null, "objects": [] },
            { "sourceIndex": null, "width": 612, "height": 792, "rotation": 0, "crop": null, "objects": [] },
            { "sourceIndex": 0, "width": 612, "height": 792, "rotation": 0, "crop": null, "objects": [] }
        ] })).unwrap();
        let (outcomes, events) = recorded(|events| run_export_pdf_scene(events, scene::ExportRequest { paths: vec![pdf.clone()], scene, output_location: OutputLocation::AlongsideInput, output_path: None, sections: Default::default() }, no_packs()));
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        let progress = events.iter().filter_map(|event| match event {
            FileEvent::Progress { index, completed, total } => Some((*index, *completed, *total)),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(progress, [(0, 0, 3), (0, 1, 3), (0, 2, 3), (0, 3, 3)]);
        assert_eq!(events.first(), Some(&FileEvent::Started { index: 0 }));
        assert!(matches!(events.last(), Some(FileEvent::Finished { index: 0, .. })));
    }

    #[test]
    fn lock_and_unlock_stream_a_progress_event_for_every_file_in_a_mixed_batch() {
        use crate::kit::{TEST_OVERRIDE_PASSWORD, TEST_PASSWORD};
        let root = sandbox("lock-unlock-events");
        let mut lock_inputs = mixed_lock_batch(&root);
        let broken = root.join("broken.pdf");
        let legacy = root.join("minutes.doc");
        std::fs::write(&broken, b"not a pdf").unwrap();
        std::fs::write(&legacy, b"legacy word file").unwrap();
        lock_inputs.extend([broken.clone(), legacy.clone()]);
        let lock_originals = lock_inputs.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let (locked, lock_events) = recorded(|events| protect_files(events, PasswordRequest {
            paths: lock_inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: Default::default(),
            output_location: location(&root, "protected"),
        }));

        assert_eq!(locked.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), lock_inputs);
        assert_every_file_streams(&lock_events, &locked);
        for outcome in &locked[..4] { assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default()); }
        assert!(locked[4].error().is_some() && locked[5].error().is_some(), "the broken and legacy files fail on their own");
        for (path, original) in lock_inputs.iter().zip(&lock_originals) { assert_eq!(&std::fs::read(path).unwrap(), original, "original was modified: {}", path.display()); }

        let own = locked_pdf(&root, "own", TEST_OVERRIDE_PASSWORD);
        let plain = root.join("plain.pdf");
        make_pdf(&plain, 1);
        let mut unlock_inputs = locked[..4].iter().map(|outcome| outcome.output_paths()[0].clone()).collect::<Vec<_>>();
        unlock_inputs.extend([own.clone(), plain.clone(), broken.clone()]);
        let unlock_originals = unlock_inputs.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let (unlocked, unlock_events) = recorded(|events| remove_password(events, PasswordRequest {
            paths: unlock_inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: overrides(&[(&own, "not-the-password")]),
            output_location: location(&root, "unlocked"),
        }));

        assert_eq!(unlocked.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), unlock_inputs);
        assert_every_file_streams(&unlock_events, &unlocked);
        for outcome in &unlocked[..4] {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert!(opens_without_password(&outcome.output_paths()[0]));
        }
        assert!(unlocked[4].error().is_some_and(|error| error.kind == ErrorKind::WrongPassword), "a wrong override fails only its own file");
        assert!(matches!(unlocked[5].state, crate::kit::contracts::OutcomeState::Skipped { .. }), "an unprotected file is skipped");
        assert!(unlocked[6].error().is_some(), "a broken file fails on its own");
        for (path, original) in unlock_inputs.iter().zip(&unlock_originals) { assert_eq!(&std::fs::read(path).unwrap(), original, "input was modified: {}", path.display()); }
        assert_eq!(file_names(&root.join("unlocked")).len(), 4, "only the unlocked files are written");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn refused_password_inputs_never_reserve_an_output_in_any_password_command() {
        let root = sandbox("password-refusals");
        let pdf = root.join("source.pdf");
        let locked = root.join("locked.pdf");
        let docx = root.join("source.docx");
        let text = root.join("notes.txt");
        let damaged_pdf = root.join("damaged.pdf");
        let damaged_docx = root.join("damaged.docx");
        let damaged_xls = root.join("damaged.xls");
        make_pdf(&pdf, 1);
        std::fs::write(&locked, crate::kit::password::tests::pdf(Some(("owner", "user")))).unwrap();
        std::fs::write(&docx, test_minimal_ooxml_package("docx")).unwrap();
        std::fs::write(&text, b"plain text").unwrap();
        std::fs::write(&damaged_pdf, b"%PDF-1.7 damaged").unwrap();
        std::fs::write(&damaged_docx, b"not an office package").unwrap();
        std::fs::write(&damaged_xls, b"not a workbook").unwrap();
        let unreservable = root.join("missing-output-folder");
        let request = |paths: Vec<PathBuf>, password: &str| PasswordRequest {
            paths,
            password: password.into(),
            password_overrides: Default::default(),
            output_location: OutputLocation::CustomFolder(unreservable.clone()),
        };

        let cases = [
            ("remove_password wrong type", ErrorKind::InvalidInput, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![text.clone()], "secret")))),
            ("remove_password empty pdf password", ErrorKind::InvalidInput, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![locked.clone()], "")))),
            ("remove_password empty office password", ErrorKind::InvalidInput, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![docx.clone()], "")))),
            ("protect_files wrong type", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![text.clone()], "secret")))),
            ("protect_files empty password", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![pdf.clone()], "")))),
            ("protect_files password with a line break", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![pdf.clone()], "two\nlines")))),
            ("protect_files empty office password", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![docx.clone()], "")))),
            ("remove_password damaged pdf", ErrorKind::Processing, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![damaged_pdf.clone()], "secret")))),
            ("remove_password damaged docx", ErrorKind::Processing, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![damaged_docx.clone()], "secret")))),
            ("remove_password damaged xls", ErrorKind::Processing, tauri::async_runtime::block_on(remove_password(RunEvents::silent(), request(vec![damaged_xls.clone()], "secret")))),
            ("protect_files damaged pdf", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![damaged_pdf.clone()], "secret")))),
            ("protect_files damaged docx", ErrorKind::InvalidInput, tauri::async_runtime::block_on(protect_files(RunEvents::silent(), request(vec![damaged_docx.clone()], "secret")))),
        ];

        for (name, kind, outcomes) in cases {
            let error = outcomes[0].error().unwrap_or_else(|| panic!("{name} must be refused"));
            assert_eq!(error.kind, kind, "{name} is refused before any output is reserved: {}", error.message);
            assert!(outcomes[0].output_paths().is_empty(), "{name} has no output");
        }
        assert!(!unreservable.exists(), "a refused input never touches the output location");
        let mut left = std::fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, ["damaged.docx", "damaged.pdf", "damaged.xls", "locked.pdf", "notes.txt", "source.docx", "source.pdf"], "nothing is written beside the inputs");
        let _ = std::fs::remove_dir_all(root);
    }

    fn mixed_lock_batch(root: &PathBuf) -> Vec<PathBuf> {
        let inputs = vec![root.join("report.pdf"), root.join("lease.docx"), root.join("budget.xlsx"), root.join("deck.pptx")];
        make_pdf(&inputs[0], 1);
        std::fs::write(&inputs[1], test_minimal_ooxml_package("docx")).unwrap();
        std::fs::write(&inputs[2], test_minimal_ooxml_package("xlsx")).unwrap();
        std::fs::write(&inputs[3], test_minimal_ooxml_package("pptx")).unwrap();
        inputs
    }

    fn lock(inputs: &[PathBuf], output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(protect_files(RunEvents::silent(), PasswordRequest {
            paths: inputs.to_vec(),
            password: crate::kit::TEST_PASSWORD.into(),
            password_overrides: Default::default(),
            output_location,
        }))
    }

    #[test]
    fn protect_files_locks_a_mixed_pdf_word_excel_and_powerpoint_batch_that_each_reopen_with_the_password() {
        let root = sandbox("protect-files-mixed-office");
        let inputs = mixed_lock_batch(&root);
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = lock(&inputs, location(&root, "protected"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);
        let locked = outcomes.iter().map(|outcome| {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            outcome.output_paths()[0].clone()
        }).collect::<Vec<_>>();
        assert_eq!(locked, ["report-protected.pdf", "lease-protected.docx", "budget-protected.xlsx", "deck-protected.pptx"].map(|name| root.join("protected").join(name)));
        for output in &locked {
            let format = crate::kit::password::ProtectedFormat::from_path(output).unwrap();
            assert_eq!(crate::kit::password::probe(&std::fs::read(output).unwrap(), format).unwrap(), crate::kit::password::ProtectionState::OpenPassword, "{} needs a password", output.display());
        }
        for (input, original) in inputs.iter().zip(&originals) {
            assert_eq!(&std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }

        let unlock = |password: &str, folder: &str| tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: locked.clone(),
            password: password.into(),
            password_overrides: Default::default(),
            output_location: location(&root, folder),
        }));
        for wrong in unlock(crate::kit::TEST_OVERRIDE_PASSWORD, "wrong") {
            assert_eq!(wrong.error().map(|error| error.kind.clone()), Some(ErrorKind::WrongPassword), "{}", wrong.input_path.display());
        }
        for (unlocked, original) in unlock(crate::kit::TEST_PASSWORD, "unlocked").iter().zip(&originals) {
            assert!(unlocked.error().is_none(), "{}", unlocked.error().cloned().unwrap_or_default());
            let output = &unlocked.output_paths()[0];
            assert!(opens_without_password(output), "{} still needs a password", output.display());
            if output.extension().is_some_and(|extension| extension != "pdf") {
                assert_eq!(&std::fs::read(output).unwrap(), original, "{} unlocks to the original package", output.display());
            }
        }
        let reopened = lopdf::Document::load(root.join("unlocked").join("report-protected-unlocked.pdf")).unwrap();
        assert_eq!(reopened.get_pages().len(), 1);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cropping_a_signed_pdf_removes_the_signature_and_warns_on_that_file_only() {
        use crate::kit::contracts::{OutcomeWarning, WarningKind};
        let root = sandbox("crop-signed");
        let signed = root.join("vendor-nda.pdf");
        let certified = root.join("certified.pdf");
        let plain = root.join("lease.pdf");
        for path in [&signed, &certified, &plain] {
            make_pdf(path, 1);
        }
        let mut document = lopdf::Document::load(&signed).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed).unwrap();
        let mut document = lopdf::Document::load(&certified).unwrap();
        let signature = document.add_object(lopdf::dictionary! { "Type" => "Sig" });
        document.catalog_mut().unwrap().set("Perms", lopdf::dictionary! { "DocMDP" => signature });
        document.save(&certified).unwrap();
        let inputs = vec![signed.clone(), certified.clone(), plain.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = inputs.iter().flat_map(|input| tauri::async_runtime::block_on(crop_pdf(RunEvents::silent(), CropPdfRequest {
            paths: vec![input.clone()],
            spec: CropSpec::Margins { top: 382.5, right: 302.5, bottom: 9.5, left: 9.5 },
            scope: RangedPageScope::All,
            output_location: location(&root, "cropped"),
        }))).collect::<Vec<_>>();

        let removed = vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }];
        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.output_paths().len(), 1);
            let output = lopdf::Document::load(&outcome.output_paths()[0]).unwrap();
            assert!(!crate::kit::pdf::has_signed_signature_field(&output));
            let catalog = output.catalog().unwrap();
            assert!(catalog.get(b"Perms").is_err() && catalog.get(b"AcroForm").is_err());
            assert!(!output.objects.values().any(|object| object.as_dict().or_else(|_| object.as_stream().map(|stream| &stream.dict))
                .is_ok_and(|dictionary| dictionary.has(b"ByteRange") || dictionary.get(b"Type").and_then(|value| value.as_name()).is_ok_and(|name| name == b"Sig") || dictionary.has(b"FT"))));
            let page = output.get_dictionary(*output.get_pages().values().next().unwrap()).unwrap();
            assert!(page.get(b"Annots").is_err());
            assert_eq!(page.get(b"CropBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), [10.0, 10.0, 310.0, 410.0]);
        }
        assert_eq!(outcomes.iter().map(|outcome| outcome.warnings.clone()).collect::<Vec<_>>(), [removed.clone(), removed, vec![]]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn locking_and_unlocking_a_signed_pdf_warns_that_the_signature_was_removed_on_that_file_only() {
        use crate::kit::contracts::{OutcomeWarning, WarningKind};
        let root = sandbox("signature-removed");
        let signed = root.join("vendor-nda.pdf");
        let plain = root.join("lease.pdf");
        let deck = root.join("deck.pptx");
        make_pdf(&signed, 1);
        let mut document = lopdf::Document::load(&signed).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed).unwrap();
        make_pdf(&plain, 1);
        std::fs::write(&deck, test_minimal_ooxml_package("pptx")).unwrap();
        let inputs = vec![signed.clone(), plain.clone(), deck.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let removed = vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }];
        let assert_warned_only_on_signed = |outcomes: &[JobOutcome]| {
            assert_eq!(outcomes.len(), 3);
            for outcome in outcomes {
                assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
                assert_eq!(outcome.output_paths().len(), 1);
            }
            assert_eq!(outcomes.iter().map(|outcome| outcome.warnings.clone()).collect::<Vec<_>>(), [removed.clone(), vec![], vec![]]);
        };

        let locked = lock(&inputs, location(&root, "locked"));
        assert_warned_only_on_signed(&locked);
        let unlocked = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: locked.iter().map(|outcome| outcome.output_paths()[0].clone()).collect(),
            password: crate::kit::TEST_PASSWORD.into(),
            password_overrides: Default::default(),
            output_location: location(&root, "unlocked"),
        }));
        assert_warned_only_on_signed(&unlocked);
        assert!(opens_without_password(&unlocked[0].output_paths()[0]));
        for outcome in &unlocked[..2] {
            assert!(!crate::kit::pdf::tests::holds_a_signature(&lopdf::Document::load(&outcome.output_paths()[0]).unwrap()), "{} still holds a signature", outcome.input_path.display());
        }
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    const NO_HELPERS_CHILD: &str = "TOOLBOX_TEST_NO_HELPERS_CHILD";

    // Convert to PDF renders in the app, so every family converts with no Bundled helper anywhere: not beside the app,
    // not in its resources and not on PATH, and with no packs. Other tests resolve helpers without the env lock, so the helpers are hidden
    // only in a child test process.
    #[test]
    fn convert_to_pdf_converts_every_family_with_every_helper_hidden() {
        if std::env::var_os(NO_HELPERS_CHILD).is_none() {
            let _guard = crate::kit::lock_process_env();
            let root = sandbox("convert-no-helpers");
            let resources = root.join("resources");
            let fonts = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources").join("fonts");
            std::fs::create_dir_all(resources.join("fonts")).unwrap();
            for entry in std::fs::read_dir(&fonts).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), resources.join("fonts").join(entry.file_name())).unwrap();
            }
            let missing = root.join("not-installed");
            // PATH keeps every folder the test binary may load libraries from, without the ones that hold a helper.
            let helper_free = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).filter(|folder| {
                ["qpdf", "pdftoppm", "pdftotext", "tesseract"].iter().all(|name| !folder.join(name).is_file() && !folder.join(format!("{name}.exe")).is_file())
            }).collect::<Vec<_>>()).unwrap_or_default();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["command_tests::convert_to_pdf_converts_every_family_with_every_helper_hidden", "--exact", "--nocapture", "--test-threads=1"])
                .env(NO_HELPERS_CHILD, &root)
                .env("TOOLBOX_RESOURCE_ROOT", &resources)
                .env("PATH", std::env::join_paths(helper_free).unwrap())
                .env("TOOLBOX_QPDF_PATH", &missing)
                .env("TOOLBOX_PDFTOPPM_PATH", &missing)
                .env("TOOLBOX_PDFTOTEXT_PATH", &missing)
                .env("TOOLBOX_TESSERACT_PATH", &missing)
                .output()
                .unwrap();
            let report = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
            let _ = std::fs::remove_dir_all(&root);
            assert!(child.status.success() && report.contains("1 passed"), "{report}");
            return;
        }
        use crate::kit::resources::{resolve_helper, PDF_RENDERER, PDF_TEXT_EXTRACTOR, QPDF};
        for helper in [&PDF_RENDERER, &PDF_TEXT_EXTRACTOR, &QPDF] { assert!(resolve_helper(helper).is_err(), "a Bundled helper is still reachable"); }
        let root = PathBuf::from(std::env::var_os(NO_HELPERS_CHILD).unwrap());
        let files = convert::fixtures::family_documents("Toolbox converts Café Привет κόσμε");
        let inputs: Vec<PathBuf> = files.iter().map(|(name, bytes)| {
            let family = name.trim_start_matches("note.");
            let path = root.join(format!("note-{family}.{family}"));
            std::fs::write(&path, bytes).unwrap();
            path
        }).collect();
        let request = serde_json::json!({ "paths": inputs, "outputLocation": { "customFolder": root.join("out") } });
        std::fs::create_dir(root.join("out")).unwrap();
        let outcomes = convert::run(&RunEvents::silent(), request, no_packs());
        for ((name, _), outcome) in files.iter().zip(&outcomes) {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{name}: {outcome:?}");
        }
    }

    #[test]
    fn removing_restrictions_from_a_signed_pdf_strips_the_signature_and_warns_on_that_file_only() {
        use crate::kit::contracts::{OutcomeState, OutcomeWarning, WarningKind};
        let qpdf = crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).expect("qpdf is required for the native suite");
        let root = sandbox("unrestrict-signed");
        let inputs_dir = root.join("inputs");
        std::fs::create_dir_all(&inputs_dir).unwrap();
        let restrict = |source: &std::path::Path, name: &str| {
            let restricted = inputs_dir.join(name);
            let status = std::process::Command::new(&qpdf)
                .arg(source).arg(&restricted)
                .args(["--encrypt", "--user-password=", "--owner-password=owner-secret", "--bits=256", "--print=none", "--extract=n", "--"])
                .status().unwrap();
            assert!(status.success(), "qpdf made the owner-only fixture {name}");
            restricted
        };
        let signed_plain = root.join("vendor-nda-plain.pdf");
        make_pdf(&signed_plain, 2);
        let mut document = lopdf::Document::load(&signed_plain).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed_plain).unwrap();
        let unsigned_plain = root.join("lease-plain.pdf");
        make_pdf(&unsigned_plain, 1);
        let signed = restrict(&signed_plain, "vendor-nda.pdf");
        let unsigned = restrict(&unsigned_plain, "lease.pdf");
        assert!(crate::kit::pdf::tests::holds_a_signature(&lopdf::Document::load(&signed).unwrap()), "the fixture is signed");
        let inputs = vec![signed.clone(), unsigned.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let output = location(&root, "unlocked");
        let OutputLocation::CustomFolder(output_dir) = &output else { unreachable!() };
        let outcomes = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: String::new(),
            password_overrides: Default::default(),
            output_location: output.clone(),
        }));

        let removed = vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }];
        assert_eq!(outcomes.iter().map(|outcome| outcome.warnings.clone()).collect::<Vec<_>>(), [removed, vec![]]);
        for (outcome, name, pages) in [(&outcomes[0], "vendor-nda-unlocked.pdf", 2), (&outcomes[1], "lease-unlocked.pdf", 1)] {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{}: {:?}", outcome.input_path.display(), outcome.state);
            assert_eq!(outcome.detail, "Unlocked. Restrictions removed.");
            let path = &outcome.output_paths()[0];
            assert_eq!(path, &output_dir.join(name));
            assert!(opens_without_password(path), "{} still has encryption", path.display());
            let unlocked = lopdf::Document::load(path).unwrap();
            assert!(unlocked.trailer.get(b"Encrypt").is_err(), "{} keeps an /Encrypt dictionary", path.display());
            assert!(!crate::kit::pdf::tests::holds_a_signature(&unlocked), "{} still holds a signature", path.display());
            assert_eq!(unlocked.get_pages().len(), pages);
        }
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        assert!(crate::kit::pdf::tests::holds_a_signature(&lopdf::Document::load(&signed).unwrap()), "the original keeps its signature");
        let _ = std::fs::remove_dir_all(root);
    }

    const MISSING_QPDF_CHILD: &str = "TOOLBOX_TEST_MISSING_QPDF_CHILD";

    // Other tests resolve qpdf without the env lock, so the missing override is set only in a child test process.
    #[test]
    fn without_qpdf_a_mixed_lock_fails_only_the_pdfs_as_unavailable() {
        if std::env::var_os(MISSING_QPDF_CHILD).is_none() {
            let _guard = crate::kit::lock_process_env();
            let missing = sandbox("missing-qpdf-helper").join("qpdf-not-installed");
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["command_tests::without_qpdf_a_mixed_lock_fails_only_the_pdfs_as_unavailable", "--exact", "--nocapture", "--test-threads=1"])
                .env(MISSING_QPDF_CHILD, "1")
                .env("TOOLBOX_QPDF_PATH", &missing)
                .output()
                .unwrap();
            let report = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
            assert!(child.status.success() && report.contains("1 passed"), "{report}");
            return;
        }
        assert!(crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).is_err(), "the Development override must hide qpdf");
        let root = sandbox("protect-files-missing-qpdf");
        let inputs = mixed_lock_batch(&root);
        let second_pdf = root.join("appendix.pdf");
        make_pdf(&second_pdf, 1);
        let inputs = [inputs, vec![second_pdf]].concat();
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = lock(&inputs, location(&root, "protected"));

        for outcome in &outcomes {
            if outcome.input_path.extension().is_some_and(|extension| extension == "pdf") {
                assert_eq!(outcome.error().map(|error| error.kind.clone()), Some(ErrorKind::Unavailable), "{}", outcome.input_path.display());
                assert!(outcome.output_paths().is_empty());
            } else {
                assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
                assert_eq!(outcome.output_paths().len(), 1);
            }
        }
        let mut written = std::fs::read_dir(root.join("protected")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["budget-protected.xlsx", "deck-protected.pptx", "lease-protected.docx"]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn without_qpdf_compress_merge_and_split_fail_each_pdf_as_unavailable() {
        if std::env::var_os(MISSING_QPDF_CHILD).is_none() {
            let _guard = crate::kit::lock_process_env();
            let missing = sandbox("missing-qpdf-pdf-commands").join("qpdf-not-installed");
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["command_tests::without_qpdf_compress_merge_and_split_fail_each_pdf_as_unavailable", "--exact", "--nocapture", "--test-threads=1"])
                .env(MISSING_QPDF_CHILD, "1")
                .env("TOOLBOX_QPDF_PATH", &missing)
                .output()
                .unwrap();
            let report = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
            assert!(child.status.success() && report.contains("1 passed"), "{report}");
            return;
        }
        assert!(crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).is_err(), "the Development override must hide qpdf");
        let root = sandbox("pdf-commands-missing-qpdf");
        let inputs = vec![root.join("report.pdf"), root.join("appendix.pdf")];
        make_pdf(&inputs[0], 2);
        make_pdf(&inputs[1], 3);
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let runs = [
            ("compress", tauri::async_runtime::block_on(compress_files(RunEvents::silent(), CompressFilesRequest { paths: inputs.clone(), level: CompressLevel::Medium, strip_exif: false, output_location: location(&root, "compress") }))),
            ("merge", tauri::async_runtime::block_on(run_merge_pdfs(&MergePdfRequest { paths: inputs.clone(), output_location: location(&root, "merge"), output_path: None }))),
            ("split", tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), SplitPdfRequest { paths: inputs[..1].to_vec(), mode: SplitMode::EveryN { pages: 1 }.into(), output_location: location(&root, "split") }))),
        ];

        for (name, outcomes) in &runs {
            let expected = if *name == "split" { &inputs[..1] } else { &inputs[..] };
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), expected, "{name} reports each PDF");
            for outcome in outcomes {
                assert_eq!(outcome.error().map(|error| error.kind.clone()), Some(ErrorKind::Unavailable), "{name}: {}", outcome.input_path.display());
                assert!(outcome.output_paths().is_empty(), "{name}");
            }
            assert_eq!(std::fs::read_dir(root.join(name)).unwrap().count(), 0, "{name} left outputs");
        }
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn locking_beside_existing_protected_copies_numbers_the_new_ones() {
        let root = sandbox("protect-files-collisions");
        let pdf = root.join("report.pdf");
        make_pdf(&pdf, 1);
        let output = location(&root, "locked");
        let OutputLocation::CustomFolder(folder) = &output else { unreachable!() };
        std::fs::write(folder.join("report-protected.pdf"), b"an earlier copy").unwrap();

        let lock = || tauri::async_runtime::block_on(protect_files(RunEvents::silent(), PasswordRequest {
            paths: vec![pdf.clone()],
            password: crate::kit::TEST_PASSWORD.into(),
            password_overrides: Default::default(),
            output_location: output.clone(),
        })).remove(0);
        let first = lock();
        let second = lock();

        assert_eq!(first.output_paths(), [folder.join("report-protected-1.pdf")]);
        assert_eq!(second.output_paths(), [folder.join("report-protected-2.pdf")]);
        assert_eq!(std::fs::read(folder.join("report-protected.pdf")).unwrap(), b"an earlier copy");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn locking_a_mixed_batch_into_a_per_run_folder_numbers_collisions_and_leaves_nothing_beside_the_inputs() {
        let root = sandbox("protect-files-per-run-folder");
        let inputs_dir = root.join("inputs");
        std::fs::create_dir_all(&inputs_dir).unwrap();
        let inputs = mixed_lock_batch(&inputs_dir);
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let beside_inputs = file_names(&inputs_dir);
        let output = location(&root, "this-run");
        let OutputLocation::CustomFolder(folder) = &output else { unreachable!() };
        std::fs::write(folder.join("report-protected.pdf"), b"an earlier copy").unwrap();

        let outputs = |outcomes: Vec<JobOutcome>| outcomes.iter().map(|outcome| {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            outcome.output_paths()[0].clone()
        }).collect::<Vec<_>>();
        let first = outputs(lock(&inputs, output.clone()));
        let second = outputs(lock(&inputs, output.clone()));

        assert_eq!(first, ["report-protected-1.pdf", "lease-protected.docx", "budget-protected.xlsx", "deck-protected.pptx"].map(|name| folder.join(name)));
        assert_eq!(second, ["report-protected-2.pdf", "lease-protected-1.docx", "budget-protected-1.xlsx", "deck-protected-1.pptx"].map(|name| folder.join(name)));
        assert_eq!(std::fs::read(folder.join("report-protected.pdf")).unwrap(), b"an earlier copy");
        assert_eq!(file_names(&inputs_dir), beside_inputs, "nothing is written beside the inputs");
        for (input, original) in inputs.iter().zip(&originals) {
            assert_eq!(&std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn locked_docx(root: &PathBuf, name: &str, password: &str) -> PathBuf {
        locked_office(root, name, "docx", password)
    }

    fn locked_office(root: &PathBuf, name: &str, extension: &str, password: &str) -> PathBuf {
        let source = root.join(format!("{name}.{extension}"));
        std::fs::write(&source, test_minimal_ooxml_package(extension)).unwrap();
        let locked = OfficeProcessor::protect(source, password, &location(root, "locked"));
        assert!(locked.error().is_none(), "{}", locked.error().cloned().unwrap_or_default());
        locked.output_paths()[0].clone()
    }

    fn overrides(entries: &[(&PathBuf, &str)]) -> std::collections::HashMap<PathBuf, String> {
        entries.iter().map(|(path, password)| ((*path).clone(), password.to_string())).collect()
    }

    #[test]
    fn unlock_uses_each_override_first_and_the_batch_password_for_every_other_file() {
        use crate::kit::{TEST_OVERRIDE_PASSWORD, TEST_PASSWORD};
        let root = sandbox("unlock-overrides");
        let first = locked_docx(&root, "first", TEST_PASSWORD);
        let own = locked_docx(&root, "own", TEST_OVERRIDE_PASSWORD);
        let own_pdf = locked_pdf(&root, "own-pdf", TEST_OVERRIDE_PASSWORD);
        let last = locked_pdf(&root, "last", TEST_PASSWORD);
        let inputs = vec![first.clone(), own.clone(), own_pdf.clone(), last.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: overrides(&[(&own, TEST_OVERRIDE_PASSWORD), (&own_pdf, TEST_OVERRIDE_PASSWORD)]),
            output_location: location(&root, "with-override"),
        }));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);
        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert!(opens_without_password(&outcome.output_paths()[0]));
        }

        let without = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: Default::default(),
            output_location: location(&root, "batch-only"),
        }));
        assert!(without[0].error().is_none() && without[3].error().is_none(), "one wrong password must not stop the other files");
        for failed in [&without[1], &without[2]] {
            let wrong = failed.error().expect("the batch password must not open a file with its own password");
            assert_eq!(wrong.kind, crate::kit::contracts::ErrorKind::WrongPassword);
            assert!(!wrong.message.contains(TEST_PASSWORD) && !wrong.message.contains(TEST_OVERRIDE_PASSWORD));
            assert!(failed.output_paths().is_empty());
        }
        let finished = [&without[0], &without[3]].map(|outcome| {
            let path = outcome.output_paths()[0].clone();
            let bytes = std::fs::read(&path).unwrap();
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            (path, bytes, modified)
        });
        assert_eq!(std::fs::read_dir(root.join("batch-only")).unwrap().count(), 2);

        let retried = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: vec![own_pdf.clone()],
            password: String::new(),
            password_overrides: overrides(&[(&own_pdf, TEST_OVERRIDE_PASSWORD)]),
            output_location: location(&root, "batch-only"),
        }));
        assert_eq!(retried.len(), 1, "a retry runs only the one file");
        assert!(retried[0].error().is_none(), "{}", retried[0].error().cloned().unwrap_or_default());
        assert!(opens_without_password(&retried[0].output_paths()[0]));
        assert_eq!(std::fs::read_dir(root.join("batch-only")).unwrap().count(), 3, "the retry adds its output beside the earlier ones");
        for (path, bytes, modified) in finished {
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "a retry rewrote an earlier output: {}", path.display());
            assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), modified, "a retry touched an earlier output: {}", path.display());
        }

        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "locked original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn locked_pdf(root: &PathBuf, name: &str, password: &str) -> PathBuf {
        let source = root.join(format!("{name}.pdf"));
        make_pdf(&source, 2);
        let locked = PDFProcessor::protect(source, password, &location(root, "locked"));
        assert!(locked.error().is_none(), "{}", locked.error().cloned().unwrap_or_default());
        locked.output_paths()[0].clone()
    }

    fn file_names(folder: &PathBuf) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    fn opens_without_password(path: &PathBuf) -> bool {
        let format = crate::kit::password::ProtectedFormat::from_path(path).unwrap();
        crate::kit::password::probe(&std::fs::read(path).unwrap(), format).unwrap() == crate::kit::password::ProtectionState::NotProtected
    }

    #[test]
    fn unlock_runs_a_mixed_pdf_and_xlsx_batch_per_file_without_touching_the_originals() {
        let root = sandbox("unlock-mixed-batch");
        let pdfs = [locked_pdf(&root, "lease", "batch-secret"), locked_pdf(&root, "vendor-nda", "batch-secret")];
        let sheets = ["budget", "payroll", "inventory", "forecast"].map(|name| locked_office(&root, name, "xlsx", "batch-secret"));
        let other = locked_office(&root, "other-password", "xlsx", "other-secret");
        let inputs_dir = root.join("locked");
        let photo = inputs_dir.join("site-photo.png");
        let notes = inputs_dir.join("notes.txt");
        write_png(&photo, 8, 40);
        std::fs::write(&notes, b"meeting notes").unwrap();
        let inputs = vec![
            pdfs[0].clone(), sheets[0].clone(), photo.clone(), sheets[1].clone(), other.clone(),
            pdfs[1].clone(), notes.clone(), sheets[2].clone(), sheets[3].clone(),
        ];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let beside_inputs = file_names(&inputs_dir);
        let unlock = |output_location: OutputLocation, paths: Vec<PathBuf>| tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths,
            password: "batch-secret".into(),
            password_overrides: Default::default(),
            output_location,
        }));

        let custom = location(&root, "unlocked");
        let outcomes = unlock(custom.clone(), inputs.clone());
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per input, in input order");
        for (input, outcome) in inputs.iter().zip(&outcomes) {
            if [&photo, &notes, &other].contains(&input) {
                assert!(outcome.output_paths().is_empty(), "{} must not produce an output", input.display());
                continue;
            }
            assert!(outcome.error().is_none(), "{}: {}", input.display(), outcome.error().cloned().unwrap_or_default());
            let output = &outcome.output_paths()[0];
            assert_eq!(output.parent().unwrap(), root.join("unlocked"));
            let stem = input.file_stem().unwrap().to_string_lossy();
            let extension = input.extension().unwrap().to_string_lossy();
            assert_eq!(output.file_name().unwrap().to_string_lossy(), format!("{stem}-unlocked.{extension}"));
            assert!(opens_without_password(output), "{} still needs a password", output.display());
            if extension == "xlsx" {
                assert_eq!(std::fs::read(output).unwrap(), test_minimal_ooxml_package("xlsx"));
            }
        }
        let wrong = outcomes[4].error().expect("a file locked with another password fails on its own");
        assert_eq!(wrong.kind, ErrorKind::WrongPassword);
        assert!(!wrong.message.contains("batch-secret") && !wrong.message.contains("other-secret"));
        for unsupported in [&outcomes[2], &outcomes[6]] {
            assert_eq!(unsupported.error().expect("an image or text file fails on its own").kind, ErrorKind::InvalidInput);
        }
        assert_eq!(std::fs::read_dir(root.join("unlocked")).unwrap().count(), 6, "every output lands in the custom folder");
        assert_eq!(file_names(&inputs_dir), beside_inputs, "nothing is written beside the inputs");

        let again = vec![pdfs[0].clone(), sheets[0].clone()];
        for _ in 0..2 {
            assert!(unlock(custom.clone(), again.clone()).iter().all(|outcome| outcome.error().is_none()));
        }
        let unlocked_names = file_names(&root.join("unlocked"));
        for name in ["lease-protected-unlocked.pdf", "lease-protected-unlocked-1.pdf", "lease-protected-unlocked-2.pdf", "budget-protected-unlocked.xlsx", "budget-protected-unlocked-1.xlsx", "budget-protected-unlocked-2.xlsx"] {
            assert!(unlocked_names.iter().any(|existing| existing == name), "{name} missing from {unlocked_names:?}");
        }

        let alongside = unlock(OutputLocation::AlongsideInput, again.clone());
        assert!(alongside.iter().all(|outcome| outcome.error().is_none() && outcome.output_paths()[0].parent() == Some(inputs_dir.as_path())));

        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unlock_skips_files_that_need_no_work_without_writing_or_reserving_a_name() {
        use crate::kit::contracts::{OutcomeState, SkipCode};
        use crate::kit::office::tests::ppt_plain_fixture;
        use crate::kit::password::tests::{pdf, word_document, workbook};
        use crate::kit::password::NOT_PASSWORD_PROTECTED;

        let root = sandbox("unlock-skips");
        let plain_dir = root.join("plain");
        std::fs::create_dir_all(&plain_dir).unwrap();
        let plain = |name: &str, bytes: Vec<u8>| {
            let path = plain_dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let skipped_plain = vec![
            plain("lease.pdf", pdf(None)),
            plain("budget.xlsx", test_minimal_ooxml_package("xlsx")),
            plain("offer.docx", test_minimal_ooxml_package("docx")),
            plain("deck.pptx", test_minimal_ooxml_package("pptx")),
            plain("minutes.doc", word_document(0)),
            plain("ledger.xls", workbook(false)),
            plain("kickoff.ppt", ppt_plain_fixture()),
        ];
        let locked_lease = locked_pdf(&root, "lease", "batch-secret");
        let locked_lease = {
            let renamed = locked_lease.with_file_name("lease.pdf");
            std::fs::rename(&locked_lease, &renamed).unwrap();
            renamed
        };
        let locked_budget = locked_office(&root, "budget", "xlsx", "batch-secret");
        let locked_budget = {
            let renamed = locked_budget.with_file_name("budget.xlsx");
            std::fs::rename(&locked_budget, &renamed).unwrap();
            renamed
        };

        let mut inputs = skipped_plain.clone();
        inputs.push(locked_lease.clone());
        inputs.push(locked_budget.clone());
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let beside_plain = file_names(&plain_dir);

        let outcomes = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: "batch-secret".into(),
            password_overrides: Default::default(),
            output_location: location(&root, "unlocked"),
        }));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per input, in input order");

        for (input, outcome) in skipped_plain.iter().zip(&outcomes) {
            let OutcomeState::Skipped { reason } = &outcome.state else { panic!("{} should be skipped, got {:?}", input.display(), outcome.state) };
            assert_eq!(reason.code, SkipCode::NotProtected, "{}", input.display());
            assert_eq!(reason.message, NOT_PASSWORD_PROTECTED);
            assert!(reason.pointer.is_none());
        }
        for outcome in &outcomes[skipped_plain.len()..] {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{}: {:?}", outcome.input_path.display(), outcome.state);
        }
        assert_eq!(
            file_names(&root.join("unlocked")),
            vec!["budget-unlocked.xlsx".to_string(), "lease-unlocked.pdf".to_string()],
            "skipped files with the same names wrote nothing and reserved no name ahead of the locked ones",
        );
        assert_eq!(file_names(&plain_dir), beside_plain, "nothing is written beside the skipped inputs");
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unlock_clears_print_and_copy_restrictions_without_a_password_while_open_passwords_still_need_theirs() {
        use crate::kit::contracts::OutcomeState;
        use crate::kit::password::tests::pdf;
        use crate::kit::password::WRONG_PASSWORD;

        let qpdf = crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).expect("qpdf is required for the native suite");
        let root = sandbox("unlock-restrictions");
        let inputs_dir = root.join("inputs");
        std::fs::create_dir_all(&inputs_dir).unwrap();
        let brochure = inputs_dir.join("brochure.pdf");
        std::fs::write(&brochure, pdf(Some(("owner-secret", "")))).unwrap();
        let catalog_plain = root.join("catalog-plain.pdf");
        make_pdf(&catalog_plain, 3);
        let catalog = inputs_dir.join("catalog.pdf");
        let encrypted = std::process::Command::new(&qpdf)
            .arg(&catalog_plain).arg(&catalog)
            .args(["--encrypt", "--user-password=", "--owner-password=owner-secret", "--bits=256", "--print=none", "--extract=n", "--"])
            .status().unwrap();
        assert!(encrypted.success(), "qpdf made the AES-256 owner-only fixture");
        let lease = locked_pdf(&root, "lease", "open-secret");
        let vendor = locked_pdf(&root, "vendor", "open-secret");
        for restricted in [&brochure, &catalog] {
            assert_eq!(crate::kit::password::probe(&std::fs::read(restricted).unwrap(), crate::kit::password::ProtectedFormat::Pdf).unwrap(), crate::kit::password::ProtectionState::PermissionsOnly, "{}", restricted.display());
        }

        let output = location(&root, "unlocked");
        let OutputLocation::CustomFolder(output_dir) = &output else { unreachable!() };
        std::fs::write(output_dir.join("brochure-unlocked.pdf"), b"keep me").unwrap();
        let inputs = vec![brochure.clone(), lease.clone(), catalog.clone(), vendor.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: String::new(),
            password_overrides: [(vendor.clone(), "not-it".to_string())].into_iter().collect(),
            output_location: output.clone(),
        }));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per input, in input order");

        for (outcome, name, pages) in [(&outcomes[0], "brochure-unlocked-1.pdf", 1), (&outcomes[2], "catalog-unlocked.pdf", 3)] {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{}: {:?}", outcome.input_path.display(), outcome.state);
            assert_eq!(outcome.detail, "Unlocked. Restrictions removed.");
            assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
            let path = &outcome.output_paths()[0];
            assert_eq!(path, &output_dir.join(name));
            assert!(opens_without_password(path), "{} still has encryption", path.display());
            let unlocked = lopdf::Document::load(path).unwrap();
            assert!(unlocked.trailer.get(b"Encrypt").is_err(), "{} keeps an /Encrypt dictionary", path.display());
            assert_eq!(unlocked.get_pages().len(), pages);
            let check = std::process::Command::new(&qpdf).arg("--show-encryption").arg(path).output().unwrap();
            assert!(String::from_utf8_lossy(&check.stdout).contains("File is not encrypted"), "{}", String::from_utf8_lossy(&check.stdout));
        }
        assert_eq!(std::fs::read(output_dir.join("brochure-unlocked.pdf")).unwrap(), b"keep me", "an existing output is never replaced");

        let missing = outcomes[1].error().expect("an open-password PDF with no password fails on its own");
        assert_eq!(missing.kind, ErrorKind::InvalidInput);
        assert_eq!(missing.message, "Enter the PDF password.");
        let wrong = outcomes[3].error().expect("an open-password PDF with the wrong password fails on its own");
        assert_eq!(wrong.kind, ErrorKind::WrongPassword);
        assert_eq!(wrong.message, WRONG_PASSWORD);
        assert!(outcomes[1].output_paths().is_empty() && outcomes[3].output_paths().is_empty());
        assert_eq!(
            file_names(output_dir),
            vec!["brochure-unlocked-1.pdf".to_string(), "brochure-unlocked.pdf".to_string(), "catalog-unlocked.pdf".to_string()],
            "failed files leave nothing behind",
        );
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unlock_verifies_legacy_outputs_and_reports_each_failure_on_its_own_file() {
        use crate::kit::office::tests::{locked_doc, locked_xls, ppt_failing_verification_fixture, ppt_fixture, LegacyEncryption, TEST_PASSWORD};
        use crate::kit::password::{unreadable, ProtectedFormat, LEGACY_PASSWORD_TOO_LONG, LEGACY_PPT_PICTURES, UNLOCK_NOT_VERIFIED, WRONG_PASSWORD};

        let root = sandbox("unlock-legacy-verification");
        let legacy_dir = root.join("legacy");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let write = |name: &str, bytes: Vec<u8>| {
            let path = legacy_dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let pdf = locked_pdf(&root, "lease", TEST_PASSWORD);
        let succeeding = vec![
            write("memo-xor.doc", locked_doc(LegacyEncryption::Xor)),
            write("memo-rc4.doc", locked_doc(LegacyEncryption::Rc4)),
            write("memo-cryptoapi.doc", locked_doc(LegacyEncryption::CryptoApi)),
            write("ledger-xor.xls", locked_xls(LegacyEncryption::Xor)),
            write("ledger-rc4.xls", locked_xls(LegacyEncryption::Rc4)),
            write("ledger-cryptoapi.xls", locked_xls(LegacyEncryption::CryptoApi)),
            write("kickoff.ppt", ppt_fixture(true, false)),
            locked_office(&root, "offer", "docx", TEST_PASSWORD),
            pdf.clone(),
        ];
        let locked_sheet = locked_xls(LegacyEncryption::Rc4);
        let locked_lease = std::fs::read(&pdf).unwrap();
        let wrong = write("wrong.doc", locked_doc(LegacyEncryption::CryptoApi));
        let long = write("long.xls", locked_xls(LegacyEncryption::Xor));
        let failing = vec![
            (write("photos.ppt", ppt_fixture(true, true)), ErrorKind::Unavailable, LEGACY_PPT_PICTURES.to_string()),
            (long.clone(), ErrorKind::Unavailable, LEGACY_PASSWORD_TOO_LONG.to_string()),
            (wrong.clone(), ErrorKind::WrongPassword, WRONG_PASSWORD.to_string()),
            (write("truncated.xls", locked_sheet[..locked_sheet.len() / 2].to_vec()), ErrorKind::Processing, unreadable(ProtectedFormat::Xls).message),
            (write("truncated.pdf", locked_lease[..locked_lease.len() / 2].to_vec()), ErrorKind::Processing, unreadable(ProtectedFormat::Pdf).message),
            (write("unverified.ppt", ppt_failing_verification_fixture()), ErrorKind::Processing, UNLOCK_NOT_VERIFIED.to_string()),
        ];
        let mut inputs = Vec::new();
        for (index, input) in succeeding.iter().enumerate() {
            inputs.push(input.clone());
            if let Some((failure, _, _)) = failing.get(index) {
                inputs.push(failure.clone());
            }
        }
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let beside_inputs = file_names(&legacy_dir);

        let outcomes = tauri::async_runtime::block_on(remove_password(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: overrides(&[(&long, TEST_PASSWORD.repeat(2).as_str()), (&wrong, "not-the-password")]),
            output_location: location(&root, "unlocked"),
        }));
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per input, in input order");

        for outcome in &outcomes {
            if let Some((_, kind, message)) = failing.iter().find(|(input, _, _)| *input == outcome.input_path) {
                let error = outcome.error().unwrap_or_else(|| panic!("{} must fail", outcome.input_path.display()));
                assert_eq!((&error.kind, error.message.as_str()), (kind, message.as_str()), "{}", outcome.input_path.display());
                assert!(outcome.output_paths().is_empty(), "{} has no output", outcome.input_path.display());
                continue;
            }
            assert!(outcome.error().is_none(), "{}: {}", outcome.input_path.display(), outcome.error().cloned().unwrap_or_default());
            assert!(opens_without_password(&outcome.output_paths()[0]), "{} still needs a password", outcome.input_path.display());
        }
        assert_eq!(std::fs::read_dir(root.join("unlocked")).unwrap().count(), succeeding.len(), "a failed file leaves no output or temporary file");
        assert_eq!(file_names(&legacy_dir), beside_inputs, "nothing is written beside the inputs");
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lock_gives_an_overridden_file_its_own_password() {
        let root = sandbox("lock-overrides");
        let shared = root.join("shared.docx");
        let own = root.join("own.docx");
        let own_pdf = root.join("own.pdf");
        for input in [&shared, &own] { std::fs::write(input, test_minimal_ooxml_package("docx")).unwrap(); }
        make_pdf(&own_pdf, 1);

        let locked = tauri::async_runtime::block_on(protect_files(RunEvents::silent(), PasswordRequest {
            paths: vec![shared.clone(), own.clone(), own_pdf.clone()],
            password: crate::kit::TEST_PASSWORD.into(),
            password_overrides: overrides(&[(&own, crate::kit::TEST_OVERRIDE_PASSWORD), (&own_pdf, crate::kit::TEST_OVERRIDE_PASSWORD)]),
            output_location: location(&root, "locked"),
        }));
        assert!(locked.iter().all(|outcome| outcome.error().is_none()));
        let opens = |path: &PathBuf, password: &str| {
            crate::kit::password::PasswordProcessor::remove_password(path.clone(), password, &location(&root, "check")).error().is_none()
        };
        assert!(opens(&locked[0].output_paths()[0], crate::kit::TEST_PASSWORD));
        for overridden in [&locked[1], &locked[2]] {
            assert!(opens(&overridden.output_paths()[0], crate::kit::TEST_OVERRIDE_PASSWORD));
            assert!(!opens(&overridden.output_paths()[0], crate::kit::TEST_PASSWORD));
        }

        let _ = std::fs::remove_dir_all(root);
    }

    // The fake helper is a /bin/sh script, so this check runs on Unix-like targets only.
    #[cfg(unix)]
    #[test]
    fn locking_keeps_every_password_out_of_qpdf_arguments_and_environment() {
        use crate::kit::common::fake_helper::{secret_exposure, Exposure, FakeHelper};
        use crate::kit::{TEST_OVERRIDE_PASSWORD, TEST_PASSWORD};
        let env = EnvOverride::new();
        let real = crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).expect("qpdf is required for the native suite");
        let root = sandbox("protect-files-fake-qpdf");
        let inputs = ["first", "own", "last"].map(|stem| root.join(format!("{stem}.pdf"))).to_vec();
        for input in &inputs { make_pdf(input, 1); }
        let helper = FakeHelper::install(&root, "qpdf", Some(&real));

        let env = env.set("TOOLBOX_RESOURCE_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/resources")).set("TOOLBOX_QPDF_PATH", &helper.script);
        // One worker, as in the cancel test: on hosted macOS runners, parallel first runs of the
        // freshly written fake script hung before it started. This test checks where passwords go,
        // and the parallel batch is covered with the real helper elsewhere.
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let outcomes = pool.install(|| tauri::async_runtime::block_on(protect_files(RunEvents::silent(), PasswordRequest {
            paths: inputs.clone(),
            password: TEST_PASSWORD.into(),
            password_overrides: overrides(&[(&inputs[1], TEST_OVERRIDE_PASSWORD)]),
            output_location: location(&root, "locked"),
        })));
        drop(env);
        // Tests that do not take the env lock may reach the fake while it is installed, so keep only this run's calls.
        let calls = helper
            .invocations()
            .into_iter()
            .filter(|call| inputs.iter().any(|input| call.arguments.contains(&input.display().to_string())))
            .collect::<Vec<_>>();

        assert_eq!(
            calls.len(),
            3,
            "the helper runs once per file; calls: {:?}; errors: {:?}",
            helper.invocations().iter().map(|call| &call.arguments).collect::<Vec<_>>(),
            outcomes.iter().map(|outcome| outcome.error()).collect::<Vec<_>>()
        );
        for call in &calls {
            assert_eq!(call.arguments.len(), 6, "{:?}", call.arguments);
            assert_eq!(call.arguments[2..], ["--encrypt", "@-", "--bits=256", "--"], "only non-secret options reach the command line");
        }
        for secret in [TEST_PASSWORD, TEST_OVERRIDE_PASSWORD] {
            assert_eq!(secret_exposure(&calls, secret), Exposure::default(), "a password reached the helper's arguments or environment");
        }
        for (outcome, (password, other)) in outcomes.iter().zip([(TEST_PASSWORD, TEST_OVERRIDE_PASSWORD), (TEST_OVERRIDE_PASSWORD, TEST_PASSWORD), (TEST_PASSWORD, TEST_OVERRIDE_PASSWORD)]) {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            let output = &outcome.output_paths()[0];
            assert!(output.to_string_lossy().ends_with("-protected.pdf"));
            let opens = |password: &str| lopdf::Document::load_with_options(output, lopdf::LoadOptions::with_password(password)).is_ok_and(|document| !document.is_encrypted());
            assert!(opens(password) && !opens(other), "{} must open with its own password only", output.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    // One worker makes the order deterministic: two files finish, the third stalls in its helper, the rest wait.
    #[cfg(unix)]
    #[test]
    fn cancelling_mid_batch_keeps_finished_files_ends_the_helper_and_skips_the_rest() {
        use crate::kit::common::batch_runner::{cancel_run, CANCELLED_BEFORE_START};
        use crate::kit::common::fake_helper::FakeHelper;
        use crate::kit::contracts::{ErrorKind, SkipCode};
        let env = EnvOverride::new();
        let real = crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).expect("qpdf is required for the native suite");
        let root = sandbox("cancel-mid-batch");
        let inputs = ["first", "second", "stalls", "fourth", "fifth"].map(|stem| root.join(format!("{stem}.pdf"))).to_vec();
        for input in &inputs { make_pdf(input, 1); }
        let originals = inputs.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let helper = std::sync::Arc::new(FakeHelper::install_stalling_on(&root, "qpdf", Some(&real), "stalls.pdf"));
        let output = location(&root, "locked");

        let env = env.set("TOOLBOX_RESOURCE_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/resources")).set("TOOLBOX_QPDF_PATH", &helper.script);
        let run_id = format!("cancel-test-{}", std::process::id());
        let canceller = {
            let (helper, run_id) = (helper.clone(), run_id.clone());
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                while helper.stalled_pids().is_empty() {
                    assert!(started.elapsed() < std::time::Duration::from_secs(30), "the slow helper never started");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(cancel_run(&run_id), "the running batch is found by its run id");
                std::time::Instant::now()
            })
        };
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let outcomes = pool.install(|| tauri::async_runtime::block_on(protect_files(
            RunEvents::for_run(run_id.clone(), move |event| sink.lock().unwrap().push(event)),
            PasswordRequest { paths: inputs.clone(), password: crate::kit::TEST_PASSWORD.into(), password_overrides: Default::default(), output_location: output.clone() },
        )));
        drop(env);
        let cancelled_at = canceller.join().unwrap();

        assert!(cancelled_at.elapsed() < std::time::Duration::from_millis(1500), "the stalled helper is ended, not waited out");
        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "the response keeps input order");
        for finished in &outcomes[..2] {
            assert!(finished.error().is_none(), "{}", finished.error().cloned().unwrap_or_default());
            assert!(finished.output_paths()[0].is_file(), "a finished file keeps its output");
        }
        match &outcomes[2].state {
            OutcomeState::Failed { output_paths, error } => {
                assert_eq!(error.kind, ErrorKind::Cancelled);
                assert_eq!(error.message, "Cancelled while it was running. Nothing was saved.");
                assert!(output_paths.is_empty());
            }
            state => panic!("the file in progress fails as cancelled, got {state:?}"),
        }
        for waiting in &outcomes[3..] {
            match &waiting.state {
                OutcomeState::Skipped { reason } => {
                    assert_eq!(reason.code, SkipCode::Cancelled);
                    assert_eq!(reason.message, CANCELLED_BEFORE_START);
                }
                state => panic!("a file that had not started is skipped as cancelled, got {state:?}"),
            }
        }
        let events = seen.lock().unwrap().clone();
        for (index, outcome) in outcomes.iter().enumerate() {
            assert!(events.contains(&FileEvent::Finished { index, outcome: outcome.clone() }), "file {index} streams its final outcome");
        }

        for pid in helper.stalled_pids() {
            let alive = std::process::Command::new("kill").arg("-0").arg(pid.to_string()).stderr(std::process::Stdio::null()).status().unwrap().success();
            assert!(!alive, "the stalled helper {pid} was terminated");
        }
        assert!(!cancel_run(&run_id), "a finished run is no longer registered");
        let mut left = std::fs::read_dir(root.join("locked")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, vec!["first-protected.pdf", "second-protected.pdf"], "no temporary or claim file is left behind");
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_command_rejects_bogus_and_unsupported_formats_without_writing() {
        for format in ["gif", "bogus"] {
            let root = sandbox(&format!("convert-invalid-{format}"));
            let src = root.join("source.png");
            write_png(&src, 32, 4);
            let original = std::fs::read(&src).unwrap();
            let outcomes = tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
                paths: vec![src.clone()], format: format.to_string(), tiff_compression: None, output_location: location(&root, "output"),
            }));
            assert_eq!(outcomes.len(), 1);
            assert!(outcomes[0].error().is_some_and(|error| matches!(error.kind, crate::kit::contracts::ErrorKind::InvalidInput)));
            assert!(outcomes[0].error().is_some_and(|error| error.message.contains("Unsupported image format")));
            assert!(outcomes[0].output_paths().is_empty());
            assert_eq!(std::fs::read(&src).unwrap(), original);
            assert_eq!(std::fs::read_dir(root.join("output")).unwrap().count(), 0);
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn compress_commands_report_sizes_matching_the_files_on_disk() {
        let root = sandbox("compress-sizes");
        let pdf = root.join("document.pdf");
        let jpeg = root.join("photo.jpg");
        let png = root.join("photo.png");
        make_pdf(&pdf, 3);
        write_jpeg(&jpeg, &photo_rgb(320, 240, 7), 100, None, false);
        write_compress_png(&png, &photo_rgba(160, 120, 7), false);

        let outcomes = tauri::async_runtime::block_on(compress_files(RunEvents::silent(), CompressFilesRequest {
            paths: vec![pdf.clone(), jpeg.clone(), png.clone()], level: CompressLevel::High, strip_exif: false, output_location: location(&root, "out"),
        }));

        assert_eq!(outcomes.len(), 3);
        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            let [output] = outcome.output_paths() else { panic!("one output expected") };
            assert_eq!(outcome.original_bytes, Some(std::fs::metadata(&outcome.input_path).unwrap().len()));
            assert_eq!(outcome.output_bytes, Some(std::fs::metadata(output).unwrap().len()));
            let value = serde_json::to_value(outcome).unwrap();
            assert_eq!(value["originalBytes"], outcome.original_bytes.unwrap());
            assert_eq!(value["outputBytes"], outcome.output_bytes.unwrap());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// Three pages with inherited, page-level and every optional page box plus a rotation, and
    /// uncompressed content so a lossless repack has something to save.
    fn make_compressible_pdf(path: &PathBuf) {
        use lopdf::{dictionary, Document, Object, Stream};
        let numbers = |values: [f32; 4]| values.into_iter().map(Object::Real).collect::<Vec<_>>();
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let font_id = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let pages = [
            dictionary! { "CropBox" => numbers([10.0, 12.5, 600.0, 780.0]), "Rotate" => 90 },
            dictionary! { "MediaBox" => numbers([0.0, 0.0, 842.0, 595.0]), "BleedBox" => numbers([5.0, 5.0, 837.0, 590.0]), "TrimBox" => numbers([9.0, 9.0, 833.0, 586.0]), "ArtBox" => numbers([20.0, 20.0, 822.0, 575.0]) },
            dictionary! {},
        ];
        let mut kids = Vec::new();
        for (number, mut page) in pages.into_iter().enumerate() {
            let text = (0..80).map(|line| format!("BT /F1 9 Tf 36 {} Td (Toolbox page {} line {line} repeats to be repacked) Tj ET\n", 760 - line * 9, number + 1)).collect::<String>();
            let content_id = document.add_object(Stream::new(dictionary! {}, text.into_bytes()));
            page.set("Type", "Page");
            page.set("Parent", pages_id);
            page.set("Resources", dictionary! { "Font" => dictionary! { "F1" => font_id } });
            page.set("Contents", content_id);
            kids.push(Object::Reference(document.add_object(page)));
        }
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 3, "MediaBox" => numbers([0.0, 0.0, 612.0, 792.0]) }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
    }

    /// Every page's boxes (inherited ones resolved) and rotation, in page order.
    fn page_geometry(path: &PathBuf) -> Vec<(Vec<Option<Vec<f32>>>, i64)> {
        let document = lopdf::Document::load(path).unwrap();
        document.get_pages().into_values().map(|page| {
            let boxes = [b"MediaBox".as_slice(), b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"].iter().map(|key| {
                crate::kit::pdf::inherited(&document, page, key).unwrap().map(|value| value.as_array().unwrap().iter().map(|number| metadata::number(number).unwrap()).collect())
            }).collect();
            (boxes, metadata::page_rotation(&document, page))
        }).collect()
    }

    fn compress(paths: &[PathBuf], level: CompressLevel, output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(compress_files(RunEvents::silent(), CompressFilesRequest { paths: paths.to_vec(), level, strip_exif: false, output_location }))
    }

    #[test]
    fn compress_files_repacks_pdfs_at_every_level_and_keeps_pages_boxes_and_rotation() {
        let root = sandbox("compress-files-levels");
        let pdf = root.join("report.pdf");
        make_compressible_pdf(&pdf);
        let original = std::fs::read(&pdf).unwrap();
        let geometry = page_geometry(&pdf);
        assert_eq!(geometry.len(), 3);
        assert_eq!(geometry[0].1, 90, "the fixture rotates its first page");

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let name = format!("{level:?}");
            let outcomes = compress(&[pdf.clone()], level, location(&root, &name));
            let [outcome] = outcomes.as_slice() else { panic!("{name}: one outcome per input") };
            assert!(outcome.error().is_none(), "{name}: {outcome:?}");
            let [output] = outcome.output_paths() else { panic!("{name}: one output") };
            assert_eq!(output, &root.join(&name).join("report-compressed.pdf"));
            assert_eq!(page_geometry(output), geometry, "{name} changed the page geometry");
            assert_eq!(outcome.original_bytes, Some(original.len() as u64));
            assert_eq!(outcome.output_bytes, Some(std::fs::metadata(output).unwrap().len()));
            assert!(outcome.output_bytes < outcome.original_bytes, "{name} must save space");
        }
        assert_eq!(std::fs::read(&pdf).unwrap(), original, "the original was modified");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_skips_an_already_repacked_pdf_with_both_sizes_and_writes_nothing() {
        let root = sandbox("compress-files-no-savings");
        let pdf = root.join("report.pdf");
        make_compressible_pdf(&pdf);
        let first = compress(&[pdf.clone()], CompressLevel::Medium, location(&root, "first"));
        let repacked = first[0].output_paths()[0].clone();
        let before = std::fs::read(&repacked).unwrap();

        let outcomes = compress(&[repacked.clone()], CompressLevel::High, location(&root, "again"));

        let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
        let OutcomeState::Skipped { reason } = &outcome.state else { panic!("expected a skip, got {:?}", outcome.state) };
        assert_eq!(reason.code, crate::kit::contracts::SkipCode::NoSavings);
        assert_eq!(reason.message, "No savings: already well compressed");
        assert_eq!(outcome.original_bytes, Some(before.len() as u64));
        assert!(outcome.output_bytes.is_some_and(|bytes| bytes >= before.len() as u64));
        assert!(outcome.output_paths().is_empty());
        assert_eq!(std::fs::read_dir(root.join("again")).unwrap().count(), 0, "a skip leaves no file, temp or claim");
        assert_eq!(std::fs::read(&repacked).unwrap(), before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_locked_pdf_and_a_docx_alone_and_reports_in_input_order() {
        let root = sandbox("compress-files-mixed");
        let inputs = vec![root.join("locked.pdf"), root.join("report.pdf"), root.join("lease.docx"), root.join("appendix.pdf")];
        std::fs::write(&inputs[0], crate::kit::password::tests::pdf(Some(("owner", "user")))).unwrap();
        make_compressible_pdf(&inputs[1]);
        std::fs::write(&inputs[2], test_minimal_ooxml_package("docx")).unwrap();
        make_compressible_pdf(&inputs[3]);
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress(&inputs, CompressLevel::Medium, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);
        let locked = outcomes[0].error().expect("a locked PDF fails");
        assert_eq!(locked.kind, ErrorKind::InvalidInput);
        assert_eq!(locked.message, "This PDF is password-protected. Unlock it first, then compress the unlocked copy.");
        assert_eq!(locked.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "lock-unlock".into() }));
        let docx = outcomes[2].error().expect("a DOCX fails");
        assert_eq!(docx.kind, ErrorKind::InvalidInput);
        for outcome in [&outcomes[1], &outcomes[3]] {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert_eq!(outcome.output_paths().len(), 1);
        }
        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["appendix-compressed.pdf", "report-compressed.pdf"]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_compresses_a_signed_pdf_with_a_signature_removed_warning_on_that_file_only() {
        use crate::kit::contracts::{OutcomeWarning, WarningKind};
        let root = sandbox("compress-files-signed");
        let signed = root.join("vendor-nda.pdf");
        let plain = root.join("report.pdf");
        make_compressible_pdf(&signed);
        let mut document = lopdf::Document::load(&signed).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed).unwrap();
        make_compressible_pdf(&plain);
        let inputs = vec![signed.clone(), plain.clone()];
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress(&inputs, CompressLevel::Medium, location(&root, "out"));

        assert_eq!(outcomes.len(), 2);
        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{:?}", outcome.state);
            assert_eq!(outcome.output_paths().len(), 1);
            assert!(outcome.output_bytes < outcome.original_bytes);
        }
        assert_eq!(outcomes[0].output_paths(), [root.join("out").join("vendor-nda-compressed.pdf")]);
        assert_eq!(
            outcomes.iter().map(|outcome| outcome.warnings.clone()).collect::<Vec<_>>(),
            [vec![OutcomeWarning { kind: WarningKind::SignatureRemoved, message: crate::kit::pdf::SIGNATURE_REMOVED.into() }], vec![]],
        );
        let value = serde_json::to_value(&outcomes[0]).unwrap();
        assert_eq!(value["warnings"][0]["code"], "signatureRemoved");
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_numbers_copies_beside_an_existing_compressed_file() {
        let root = sandbox("compress-files-collisions");
        let pdf = root.join("report.pdf");
        make_compressible_pdf(&pdf);
        let output = location(&root, "out");
        let OutputLocation::CustomFolder(folder) = &output else { unreachable!() };
        std::fs::write(folder.join("report-compressed.pdf"), b"an earlier copy").unwrap();

        let first = compress(&[pdf.clone()], CompressLevel::Medium, output.clone());
        let second = compress(&[pdf.clone()], CompressLevel::Medium, output.clone());

        assert_eq!(first[0].output_paths(), [folder.join("report-compressed-1.pdf")]);
        assert_eq!(second[0].output_paths(), [folder.join("report-compressed-2.pdf")]);
        assert_eq!(std::fs::read(folder.join("report-compressed.pdf")).unwrap(), b"an earlier copy");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Deterministic noise so fixture photographs have thousands of colours and deflate poorly.
    fn noise(seed: &mut u32) -> i32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((*seed >> 24) as i32 % 61) - 30
    }

    fn photo_rgb(width: u32, height: u32, seed: u32) -> image::RgbImage {
        let mut seed = seed;
        image::RgbImage::from_fn(width, height, |x, y| {
            let mut channel = |base: u32| (base as i32 + noise(&mut seed)).clamp(0, 255) as u8;
            image::Rgb([channel(x * 255 / width), channel(y * 255 / height), channel((x + y) * 127 / (width + height) + 64)])
        })
    }

    fn deflate(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn jpeg(image: &image::DynamicImage, quality: u8) -> Vec<u8> {
        crate::kit::images::encode_jpeg(image, quality).unwrap()
    }

    /// One page with three photographs (a deflated RGB photo with a soft mask, a JPEG photo and a
    /// deflated greyscale photo), plus a stencil mask, a CMYK image, flat line art and a JPEG with
    /// DecodeParms, each tagged with /ToolboxFixture so the test can find it in the output.
    fn make_photo_pdf(path: &PathBuf) {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let image = |document: &mut Document, name: &str, dict: lopdf::Dictionary, content: Vec<u8>| {
            let mut dict = dict;
            dict.set("Type", "XObject");
            dict.set("Subtype", "Image");
            dict.set("ToolboxFixture", Object::string_literal(name));
            document.add_object(Stream::new(dict, content).with_compression(false))
        };
        let mask_pixels = image::GrayImage::from_fn(90, 60, |x, y| image::Luma([((x * 2 + y) % 256) as u8]));
        let soft_mask = image(&mut document, "soft-mask", dictionary! { "Width" => 90, "Height" => 60, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, deflate(mask_pixels.as_raw()));
        let photo = photo_rgb(900, 675, 7);
        let photo = image(&mut document, "photo", dictionary! { "Width" => 900, "Height" => 675, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "FlateDecode", "SMask" => soft_mask }, deflate(photo.as_raw()));
        let camera = image::DynamicImage::ImageRgb8(photo_rgb(800, 600, 11));
        let camera = image(&mut document, "camera", dictionary! { "Width" => 800, "Height" => 600, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode" }, jpeg(&camera, 95));
        let mut seed = 3;
        let grey = image::GrayImage::from_fn(600, 600, |x, y| image::Luma([(((x + y) * 255 / 1200) as i32 + noise(&mut seed)).clamp(0, 255) as u8]));
        let grey = image(&mut document, "grey", dictionary! { "Width" => 600, "Height" => 600, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, deflate(grey.as_raw()));
        let stencil = image(&mut document, "stencil", dictionary! { "Width" => 64, "Height" => 64, "ImageMask" => true, "BitsPerComponent" => 1, "Filter" => "FlateDecode" }, deflate(&(0..512).map(|index| if index % 3 == 0 { 0xF0 } else { 0x0F }).collect::<Vec<u8>>()));
        let mut seed = 5;
        let cmyk = (0..200 * 200 * 4).map(|index| ((index % 251) as i32 + noise(&mut seed)).clamp(0, 255) as u8).collect::<Vec<_>>();
        let cmyk = image(&mut document, "cmyk", dictionary! { "Width" => 200, "Height" => 200, "ColorSpace" => "DeviceCMYK", "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, deflate(&cmyk));
        let flat = image::RgbImage::from_fn(400, 400, |x, y| [image::Rgb([255, 255, 255]), image::Rgb([20, 40, 200]), image::Rgb([200, 30, 30]), image::Rgb([0, 0, 0])][((x / 50 + y / 50) % 4) as usize]);
        let line_art = image(&mut document, "line-art", dictionary! { "Width" => 400, "Height" => 400, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, deflate(flat.as_raw()));
        let parms = image::DynamicImage::ImageRgb8(photo_rgb(300, 200, 13));
        let parms = image(&mut document, "decode-parms", dictionary! { "Width" => 300, "Height" => 200, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode", "DecodeParms" => dictionary! { "ColorTransform" => 1 } }, jpeg(&parms, 95));
        let font_id = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let text = (0..60).map(|line| format!("BT /F1 9 Tf 36 {} Td (Toolbox photo page line {line} stays as text) Tj ET\n", 780 - line * 12)).collect::<String>();
        let drawing = "q 300 0 0 225 50 450 cm /Photo Do Q\nq 0 400 -300 0 500 100 cm /Camera Do Q\nq 144 0 0 144 400 600 cm /Grey Do Q\nq 64 0 0 64 20 20 cm /Stencil Do Q\nq 100 0 0 100 100 20 cm /Cmyk Do Q\nq 200 0 0 200 220 20 cm /LineArt Do Q\nq 150 0 0 100 420 20 cm /Parms Do Q\n";
        let content_id = document.add_object(Stream::new(dictionary! {}, format!("{text}{drawing}").into_bytes()));
        let page = document.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id, "Rotate" => 90,
            "CropBox" => vec![Object::Real(10.0), Object::Real(12.0), Object::Real(600.0), Object::Real(780.0)],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
                "XObject" => dictionary! { "Photo" => photo, "Camera" => camera, "Grey" => grey, "Stencil" => stencil, "Cmyk" => cmyk, "LineArt" => line_art, "Parms" => parms },
            },
        });
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
    }

    /// Each tagged fixture image in `path`, keyed by its tag.
    fn fixture_images(path: &PathBuf) -> std::collections::BTreeMap<String, lopdf::Stream> {
        let document = lopdf::Document::load(path).unwrap();
        document.objects.values().filter_map(|object| object.as_stream().ok()).filter_map(|stream| {
            let tag = stream.dict.get(b"ToolboxFixture").ok()?.as_str().ok()?;
            Some((String::from_utf8(tag.to_vec()).unwrap(), stream.clone()))
        }).collect()
    }

    /// The decoded samples of an image stream: JPEG data as stored, everything else inflated.
    fn image_samples(stream: &lopdf::Stream) -> Vec<u8> {
        if stream.filters().is_ok_and(|filters| filters == [b"DCTDecode".as_slice()]) { stream.content.clone() } else { stream.get_plain_content().unwrap() }
    }

    fn integer(stream: &lopdf::Stream, key: &[u8]) -> i64 { stream.dict.get(key).unwrap().as_i64().unwrap() }

    /// Each quantisation table in a JPEG, keyed by its table id.
    fn quantisation_tables(jpeg: &[u8]) -> std::collections::BTreeMap<u8, Vec<u8>> {
        let mut tables = std::collections::BTreeMap::new();
        let mut at = 2;
        while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
            let marker = jpeg[at + 1];
            let length = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
            if marker == 0xDB {
                let mut table = at + 4;
                while table < at + 2 + length {
                    tables.insert(jpeg[table] & 0x0F, jpeg[table + 1..table + 65].to_vec());
                    table += 65;
                }
            }
            if marker == 0xDA { break; }
            at += 2 + length;
        }
        tables
    }

    /// Asserts `stream` is a JPEG of `size` pixels written at `quality`, with `channels` components.
    fn assert_recompressed(name: &str, stream: &lopdf::Stream, size: (u32, u32), quality: u8, channels: u8) {
        assert_eq!(stream.dict.get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode", "{name} is not a JPEG");
        assert!(!stream.dict.has(b"DecodeParms"), "{name} kept DecodeParms");
        assert_eq!((integer(stream, b"Width"), integer(stream, b"Height")), (size.0 as i64, size.1 as i64), "{name} size");
        let decoded = image::load_from_memory_with_format(&stream.content, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), size, "{name} JPEG pixel size");
        assert_eq!(decoded.color().channel_count(), channels, "{name} channels");
        let reference = quantisation_tables(&jpeg(&image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8)), quality));
        let tables = quantisation_tables(&stream.content);
        assert!(!tables.is_empty(), "{name} has no quantisation tables");
        for (id, table) in tables {
            assert_eq!(Some(&table), reference.get(&id), "{name} table {id} is not quality {quality}");
        }
    }

    const UNTOUCHED: [&str; 5] = ["soft-mask", "stencil", "cmyk", "line-art", "decode-parms"];

    fn assert_untouched(level: &str, source: &std::collections::BTreeMap<String, lopdf::Stream>, output: &std::collections::BTreeMap<String, lopdf::Stream>, names: &[&str]) {
        for name in names {
            let (before, after) = (&source[*name], &output[*name]);
            assert_eq!(image_samples(after), image_samples(before), "{level}: {name} samples changed");
            for key in [b"Width".as_slice(), b"Height", b"ColorSpace", b"BitsPerComponent", b"ImageMask", b"Filter", b"DecodeParms"] {
                assert_eq!(after.dict.get(key).ok(), before.dict.get(key).ok(), "{level}: {name} {} changed", String::from_utf8_lossy(key));
            }
        }
    }

    #[test]
    fn compress_files_records_the_pdf_image_quality_and_resolution_for_each_level() {
        use crate::kit::pdf::recompress::ImageSettings;
        assert_eq!(CompressLevel::Low.pdf_images(), None);
        assert_eq!(CompressLevel::Medium.pdf_images(), Some(ImageSettings { quality: 75, max_ppi: 150 }));
        assert_eq!(CompressLevel::High.pdf_images(), Some(ImageSettings { quality: 50, max_ppi: 96 }));
    }

    #[test]
    fn compress_files_recompresses_and_downsamples_pdf_photos_at_medium_and_high_only() {
        let root = sandbox("compress-files-photos");
        let pdf = root.join("survey.pdf");
        make_photo_pdf(&pdf);
        let original = std::fs::read(&pdf).unwrap();
        let geometry = page_geometry(&pdf);
        let source = fixture_images(&pdf);
        assert_eq!(source.len(), 8);

        let mut sizes = Vec::new();
        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let name = format!("{level:?}");
            let outcomes = compress(&[pdf.clone()], level, location(&root, &name));
            let [outcome] = outcomes.as_slice() else { panic!("{name}: one outcome per input") };
            assert!(outcome.error().is_none(), "{name}: {outcome:?}");
            let [output] = outcome.output_paths() else { panic!("{name}: one output") };
            assert_eq!(page_geometry(output), geometry, "{name} changed the page count, boxes or rotation");
            assert_eq!(outcome.output_bytes, Some(std::fs::metadata(output).unwrap().len()));
            let images = fixture_images(output);
            assert_eq!(images.keys().collect::<Vec<_>>(), source.keys().collect::<Vec<_>>(), "{name} lost an image");
            assert_untouched(&name, &source, &images, &UNTOUCHED);
            let text = lopdf::Document::load(output).unwrap().extract_text(&[1]).unwrap();
            assert!(text.contains("Toolbox photo page line 59 stays as text"), "{name} lost the page text");
            match level {
                CompressLevel::Low => {
                    assert_eq!(outcome.detail, "PDF repacked without loss");
                    assert_untouched(&name, &source, &images, &["photo", "camera", "grey"]);
                }
                CompressLevel::Medium => {
                    assert_eq!(outcome.detail, "3 images recompressed and PDF repacked");
                    // 900 × 675 drawn 300 × 225 pt (216 ppi) drops to 150 ppi; the camera photo is drawn at 144 ppi and keeps its pixels.
                    assert_recompressed(&name, &images["photo"], (625, 469), 75, 3);
                    assert_recompressed(&name, &images["camera"], (800, 600), 75, 3);
                    assert_recompressed(&name, &images["grey"], (300, 300), 75, 1);
                }
                CompressLevel::High => {
                    assert_eq!(outcome.detail, "3 images recompressed and PDF repacked");
                    assert_recompressed(&name, &images["photo"], (400, 300), 50, 3);
                    // The camera photo is rotated on the page: its 800 px side is drawn 400 pt long.
                    assert_recompressed(&name, &images["camera"], (534, 400), 50, 3);
                    assert_recompressed(&name, &images["grey"], (192, 192), 50, 1);
                }
            }
            assert!(images["photo"].dict.get(b"SMask").is_ok(), "{name} dropped the photo's soft mask");
            sizes.push(outcome.output_bytes.unwrap());
        }
        assert!(sizes[0] < original.len() as u64, "Low must save space");
        assert!(sizes[1] < sizes[0], "Medium {} must be smaller than Low {}", sizes[1], sizes[0]);
        assert!(sizes[2] <= sizes[1], "High {} must not be larger than Medium {}", sizes[2], sizes[1]);
        assert_eq!(std::fs::read(&pdf).unwrap(), original, "the original was modified");
        let _ = std::fs::remove_dir_all(root);
    }

    // The fake helper is a /bin/sh script, so this check runs on Unix-like targets only.
    #[cfg(unix)]
    #[test]
    fn compress_files_writes_the_recompressed_pdf_in_a_private_workspace_not_the_destination() {
        use crate::kit::common::fake_helper::FakeHelper;
        let env = EnvOverride::new();
        let real = crate::kit::resources::resolve_helper(&crate::kit::resources::QPDF).expect("qpdf is required for the native suite");
        let root = sandbox("compress-files-private-side-file");
        let pdf = root.join("private-side.pdf");
        make_photo_pdf(&pdf);
        let helper = FakeHelper::install(&root, "qpdf", Some(&real));
        let output_location = location(&root, "out");
        let OutputLocation::CustomFolder(destination) = output_location.clone() else { unreachable!() };

        let env = env.set("TOOLBOX_RESOURCE_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/resources")).set("TOOLBOX_QPDF_PATH", &helper.script);
        let outcomes = compress(&[pdf.clone()], CompressLevel::Medium, output_location);
        drop(env);
        // Tests that do not take the env lock may reach the fake while it is installed, so keep only this run's calls.
        let calls = helper.invocations().into_iter()
            .filter(|call| call.arguments.iter().any(|argument| argument.contains("private-side-compressed")))
            .collect::<Vec<_>>();

        let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
        assert!(outcome.error().is_none(), "{outcome:?}");
        assert_eq!(outcome.detail, "3 images recompressed and PDF repacked");
        let [call] = calls.as_slice() else { panic!("qpdf repacks once: {calls:?}") };
        let repacked_from = std::path::Path::new(&call.arguments[call.arguments.len() - 2]);
        assert_ne!(repacked_from, pdf.as_path(), "the recompressed copy is repacked, not the original");
        assert!(!repacked_from.starts_with(&root), "the recompressed copy was written beside the user's files: {}", repacked_from.display());
        assert!(!repacked_from.exists(), "the private workspace is removed after the run");
        assert_eq!(std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>(), outcome.output_paths().to_vec());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_writes_byte_identical_pdfs_on_a_repeat_run_and_leaves_no_staged_files() {
        let root = sandbox("compress-files-repeat");
        let pdf = root.join("survey.pdf");
        make_photo_pdf(&pdf);
        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let runs = ["first", "second"].map(|run| {
                let folder = format!("{level:?}-{run}");
                let outcomes = compress(&[pdf.clone()], level, location(&root, &folder));
                let written = std::fs::read_dir(root.join(&folder)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
                assert_eq!(written, ["survey-compressed.pdf"], "{folder} left extra files");
                std::fs::read(&outcomes[0].output_paths()[0]).unwrap()
            });
            assert!(runs[0] == runs[1], "{level:?} output differs between runs");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn compress_jpegs(paths: &[PathBuf], level: CompressLevel, strip_exif: bool, output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(compress_files(RunEvents::silent(), CompressFilesRequest { paths: paths.to_vec(), level, strip_exif, output_location }))
    }

    /// A little-endian EXIF block: camera make, the orientation tag and a GPS IFD with a latitude.
    fn exif_block(orientation: u16) -> Vec<u8> {
        let entry = |tag: u16, kind: u16, count: u32, value: [u8; 4]| [tag.to_le_bytes().as_slice(), &kind.to_le_bytes(), &count.to_le_bytes(), &value].concat();
        let turn = orientation.to_le_bytes();
        let ifd0 = [3u16.to_le_bytes().to_vec(), entry(0x010F, 2, 4, *b"Cam\0"), entry(0x0112, 3, 1, [turn[0], turn[1], 0, 0]), entry(0x8825, 4, 1, 50u32.to_le_bytes()), 0u32.to_le_bytes().to_vec()].concat();
        let gps = [2u16.to_le_bytes().to_vec(), entry(0x0000, 1, 4, [2, 3, 0, 0]), entry(0x0001, 2, 2, *b"N\0\0\0"), 0u32.to_le_bytes().to_vec()].concat();
        let tiff = [b"II*\0\x08\0\0\0".as_slice(), &ifd0, &gps].concat();
        assert_eq!(tiff.len(), 50 + gps.len(), "the GPS IFD sits right after IFD0");
        tiff
    }

    fn icc_profile() -> Vec<u8> { (0..=255u8).cycle().take(600).collect() }

    /// Writes `image` as a JPEG at `quality`, with the EXIF block and ICC profile when given.
    fn write_jpeg(path: &PathBuf, image: &image::RgbImage, quality: u8, exif: Option<Vec<u8>>, icc: bool) -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
        if let Some(exif) = exif { encoder.set_exif_metadata(exif).unwrap(); }
        if icc { encoder.set_icc_profile(icc_profile()).unwrap(); }
        encoder.write_image(image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgb8).unwrap();
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    struct JpegFacts { exif: Option<Vec<u8>>, icc: Option<Vec<u8>>, orientation: image::metadata::Orientation, stored: (u32, u32), upright: image::RgbImage }

    fn jpeg_facts(path: &PathBuf) -> JpegFacts {
        use image::ImageDecoder;
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Jpeg, "{} is not a JPEG", path.display());
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        let (exif, icc, orientation) = (decoder.exif_metadata().unwrap(), decoder.icc_profile().unwrap(), decoder.orientation().unwrap());
        let mut image = image::DynamicImage::from_decoder(decoder).unwrap();
        let stored = (image.width(), image.height());
        image.apply_orientation(orientation);
        JpegFacts { exif, icc, orientation, stored, upright: image.to_rgb8() }
    }

    fn mean_difference(left: &image::RgbImage, right: &image::RgbImage) -> f64 {
        assert_eq!(left.dimensions(), right.dimensions());
        let total: u64 = left.as_raw().iter().zip(right.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        total as f64 / left.as_raw().len() as f64
    }

    #[test]
    fn compress_files_records_the_jpeg_quality_for_each_level_and_never_grows_with_strength() {
        assert_eq!([CompressLevel::Low, CompressLevel::Medium, CompressLevel::High].map(CompressLevel::jpeg_quality), [85, 75, 50]);
        let root = sandbox("compress-files-jpeg-levels");
        let photo = root.join("IMG_4012.jpeg");
        let source = write_jpeg(&photo, &photo_rgb(320, 240, 7), 100, Some(exif_block(1)), true);

        let mut sizes = Vec::new();
        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let name = format!("{level:?}");
            let outcomes = compress_jpegs(&[photo.clone()], level, false, location(&root, &name));
            let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
            assert!(outcome.error().is_none(), "{name}: {:?}", outcome.error());
            let output = &outcome.output_paths()[0];
            assert_eq!(output, &root.join(&name).join("IMG_4012-compressed.jpeg"), "{name} keeps the JPEG extension");
            let written = std::fs::read(output).unwrap();
            assert_eq!(outcome.original_bytes, Some(source.len() as u64));
            assert_eq!(outcome.output_bytes, Some(written.len() as u64), "{name} reports the size on disk");
            let reference = quantisation_tables(&jpeg(&image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8)), level.jpeg_quality()));
            assert_eq!(quantisation_tables(&written), reference, "{name} is re-saved at quality {}", level.jpeg_quality());
            assert_eq!(jpeg_facts(output).stored, (320, 240));
            sizes.push(written.len());
        }
        assert!(sizes[2] <= sizes[1] && sizes[1] <= sizes[0], "High <= Medium <= Low, got {sizes:?}");
        assert_eq!(std::fs::read(&photo).unwrap(), source, "the original is untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_keeps_jpeg_exif_gps_and_icc_by_default_and_strip_exif_keeps_only_the_colour_profile() {
        let root = sandbox("compress-files-jpeg-metadata");
        let photo = root.join("IMG_4013.jpg");
        let exif = exif_block(1);
        let source = write_jpeg(&photo, &photo_rgb(320, 240, 11), 100, Some(exif.clone()), true);

        let kept = compress_jpegs(&[photo.clone()], CompressLevel::Medium, false, location(&root, "kept"));
        let facts = jpeg_facts(&kept[0].output_paths()[0]);
        assert_eq!(facts.exif.as_deref(), Some(exif.as_slice()), "EXIF, GPS included, is kept by default");
        assert_eq!(facts.icc, Some(icc_profile()));
        assert!(kept[0].detail.contains("EXIF and colour profile kept"), "{}", kept[0].detail);

        let stripped = compress_jpegs(&[photo.clone()], CompressLevel::Medium, true, location(&root, "stripped"));
        let output = stripped[0].output_paths()[0].clone();
        let facts = jpeg_facts(&output);
        assert_eq!(facts.exif, None, "Strip EXIF removes EXIF");
        assert_eq!(facts.icc, Some(icc_profile()), "the colour profile always stays");
        let bytes = std::fs::read(&output).unwrap();
        assert!(!bytes.windows(6).any(|window| window == b"Exif\0\0"), "no EXIF segment remains");
        assert!(!bytes.windows(4).any(|window| window == b"Cam\0"), "no camera make remains");
        assert!(stripped[0].detail.contains("EXIF removed, colour profile kept"), "{}", stripped[0].detail);
        assert_eq!(std::fs::read(&photo).unwrap(), source);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_keeps_a_rotated_jpeg_upright_with_strip_exif_on_and_off() {
        let root = sandbox("compress-files-jpeg-rotated");
        let photo = root.join("portrait.jpg");
        // Stored landscape with a red block top-left; orientation 6 shows it rotated a quarter turn clockwise.
        let stored = image::RgbImage::from_fn(192, 96, |x, y| if x < 96 && y < 48 { image::Rgb([230, 20, 20]) } else { image::Rgb([(x + y) as u8, 120, (x * 2 % 256) as u8]) });
        write_jpeg(&photo, &stored, 100, Some(exif_block(6)), true);
        let expected = image::imageops::rotate90(&stored);
        assert!(mean_difference(&jpeg_facts(&photo).upright, &expected) < 6.0, "the fixture itself displays as expected");

        for (strip_exif, orientation, stored_size) in [(false, image::metadata::Orientation::Rotate90, (192, 96)), (true, image::metadata::Orientation::NoTransforms, (96, 192))] {
            let name = format!("strip-{strip_exif}");
            let outcomes = compress_jpegs(&[photo.clone()], CompressLevel::Medium, strip_exif, location(&root, &name));
            assert!(outcomes[0].error().is_none(), "{name}: {:?}", outcomes[0].error());
            let facts = jpeg_facts(&outcomes[0].output_paths()[0]);
            assert_eq!(facts.orientation, orientation, "{name} orientation");
            assert_eq!(facts.stored, stored_size, "{name} stored size");
            assert_eq!(facts.upright.dimensions(), (96, 192), "{name} displays as a portrait");
            let difference = mean_difference(&facts.upright, &expected);
            assert!(difference < 8.0, "{name} displays upright, mean difference {difference}");
            assert!(mean_difference(&facts.upright, &image::imageops::rotate270(&stored)) > 20.0, "{name} is not turned the wrong way");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_skips_a_jpeg_that_would_not_shrink_with_both_sizes_and_no_output() {
        let root = sandbox("compress-files-jpeg-no-savings");
        let photo = root.join("small.jpg");
        let source = write_jpeg(&photo, &photo_rgb(160, 120, 3), 40, None, false);

        let outcomes = compress_jpegs(&[photo.clone()], CompressLevel::Low, false, location(&root, "out"));

        let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
        let OutcomeState::Skipped { reason } = &outcome.state else { panic!("expected a skip, got {:?}", outcome.state) };
        assert_eq!(reason.code, crate::kit::contracts::SkipCode::NoSavings);
        assert_eq!(reason.message, "No savings: already well compressed");
        assert_eq!(outcome.original_bytes, Some(source.len() as u64));
        assert!(outcome.output_bytes.is_some_and(|bytes| bytes >= source.len() as u64));
        assert_eq!(std::fs::read_dir(root.join("out")).unwrap().count(), 0, "a skip leaves no file, temp or claim");
        assert_eq!(std::fs::read(&photo).unwrap(), source);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_truncated_or_cmyk_jpeg_alone_with_no_partial_output() {
        let root = sandbox("compress-files-jpeg-damaged");
        let good = root.join("good.jpg");
        write_jpeg(&good, &photo_rgb(320, 240, 5), 100, None, true);
        let whole = std::fs::read(&good).unwrap();
        let truncated = root.join("truncated.jpg");
        std::fs::write(&truncated, &whole[..whole.len() / 2]).unwrap();
        // The frame header's component count says four (CMYK); Compress refuses it before decoding.
        let cmyk = root.join("cmyk.jpg");
        let mut cmyk_bytes = whole.clone();
        let sof = cmyk_bytes.windows(2).position(|pair| pair == [0xFF, 0xC0]).unwrap();
        cmyk_bytes[sof + 9] = 4;
        std::fs::write(&cmyk, &cmyk_bytes).unwrap();
        let other = root.join("other.jpg");
        write_jpeg(&other, &photo_rgb(320, 240, 9), 100, None, true);
        let inputs = vec![good.clone(), truncated.clone(), cmyk.clone(), other.clone()];
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress_jpegs(&inputs, CompressLevel::Medium, false, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        let damaged = outcomes[1].error().expect("the truncated JPEG fails");
        assert_eq!((damaged.kind.clone(), damaged.message.as_str()), (ErrorKind::Processing, crate::kit::images::compress::ENDS_EARLY));
        let refused = outcomes[2].error().expect("the CMYK JPEG fails");
        assert_eq!((refused.kind.clone(), refused.message.as_str()), (ErrorKind::InvalidInput, crate::kit::images::compress::CMYK_UNSUPPORTED));
        assert!(outcomes[0].error().is_none() && outcomes[3].error().is_none());
        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["good-compressed.jpg", "other-compressed.jpg"], "no partial output for the failed files");
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_runs_pdfs_and_jpegs_in_one_batch_and_repeats_byte_for_byte() {
        let root = sandbox("compress-files-mixed-jpeg");
        let inputs = vec![root.join("report.pdf"), root.join("IMG_4012.JPG"), root.join("appendix.pdf"), root.join("IMG_4031.jpeg")];
        make_compressible_pdf(&inputs[0]);
        write_jpeg(&inputs[1], &photo_rgb(320, 240, 21), 100, Some(exif_block(1)), true);
        make_compressible_pdf(&inputs[2]);
        write_jpeg(&inputs[3], &photo_rgb(240, 320, 22), 100, None, false);
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let runs = ["first", "second"].map(|run| compress_jpegs(&inputs, CompressLevel::Medium, true, location(&root, run)));

        for outcomes in &runs {
            assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
            for outcome in outcomes {
                assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error());
                assert_eq!(outcome.output_bytes, Some(std::fs::metadata(&outcome.output_paths()[0]).unwrap().len()));
            }
        }
        let names = runs[0].iter().map(|outcome| outcome.output_paths()[0].file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names, ["report-compressed.pdf", "IMG_4012-compressed.JPG", "appendix-compressed.pdf", "IMG_4031-compressed.jpeg"]);
        for (first, second) in runs[0].iter().zip(&runs[1]) {
            assert!(std::fs::read(&first.output_paths()[0]).unwrap() == std::fs::read(&second.output_paths()[0]).unwrap(), "{} differs between runs", first.input_path.display());
        }
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before, "originals are byte-identical");
        let _ = std::fs::remove_dir_all(root);
    }

    fn png_crc(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 { crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }; }
        }
        !crc
    }

    fn png_chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let crc = png_crc(&[name.as_slice(), data].concat());
        [(data.len() as u32).to_be_bytes().as_slice(), name, data, &crc.to_be_bytes()].concat()
    }

    /// Inserts chunks right after the header chunk, which is always the first 33 bytes.
    fn with_chunks(png: &[u8], chunks: &[Vec<u8>]) -> Vec<u8> {
        [&png[..33], &chunks.concat(), &png[33..]].concat()
    }

    /// Writes `image` as a quickly deflated PNG, with the ICC profile, an EXIF chunk and a text
    /// comment when `metadata` is on.
    fn write_compress_png(path: &PathBuf, image: &image::DynamicImage, metadata: bool) -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new_with_quality(&mut bytes, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::NoFilter);
        if metadata { encoder.set_icc_profile(icc_profile()).unwrap(); }
        encoder.write_image(image.as_bytes(), image.width(), image.height(), image.color().into()).unwrap();
        if metadata { bytes = with_chunks(&bytes, &[png_chunk(b"eXIf", &exif_block(1)), png_chunk(b"tEXt", b"Comment\0Holiday at the lake")]); }
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    /// A noisy photo with a soft alpha ramp on the right and a fully transparent block top-left.
    fn photo_rgba(width: u32, height: u32, seed: u32) -> image::DynamicImage {
        let photo = photo_rgb(width, height, seed);
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
            let [r, g, b] = photo.get_pixel(x, y).0;
            let alpha = if x < width / 4 && y < height / 4 { 0 } else if x > width * 3 / 4 { (255 - (x - width * 3 / 4) * 255 / width * 2).max(64) as u8 } else { 255 };
            image::Rgba([r, g, b, alpha])
        }))
    }

    struct PngFacts { icc: Option<Vec<u8>>, exif: Option<Vec<u8>>, text: bool, pixels: image::ImageBuffer<image::Rgba<u16>, Vec<u16>>, colours: usize }

    fn png_facts(path: &PathBuf) -> PngFacts {
        use image::ImageDecoder;
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png, "{} is not a PNG", path.display());
        let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        let (icc, exif) = (decoder.icc_profile().unwrap(), decoder.exif_metadata().unwrap());
        let pixels = image::DynamicImage::from_decoder(decoder).unwrap().to_rgba16();
        let colours = pixels.pixels().map(|pixel| pixel.0).collect::<std::collections::HashSet<_>>().len();
        let text = bytes.windows(4).any(|window| window == b"tEXt" || window == b"iTXt" || window == b"zTXt");
        PngFacts { icc, exif, text, pixels, colours }
    }

    #[test]
    fn compress_files_keeps_png_pixels_at_low_and_medium_and_cuts_to_256_colours_with_alpha_at_high() {
        use crate::kit::images::compress::png::PngMethod;
        assert_eq!([CompressLevel::Low, CompressLevel::Medium, CompressLevel::High].map(CompressLevel::png_method),
            [PngMethod::Lossless { effort: 2 }, PngMethod::Lossless { effort: 4 }, PngMethod::Palette { effort: 4 }]);
        let root = sandbox("compress-files-png-levels");
        let picture = root.join("Screenshot.png");
        let image = photo_rgba(256, 192, 13);
        let source = write_compress_png(&picture, &image, false);
        let original = png_facts(&picture);
        assert!(original.colours > 256, "the fixture needs a palette cut, it has {} colours", original.colours);

        let mut sizes = Vec::new();
        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let name = format!("{level:?}");
            let outcomes = compress_jpegs(&[picture.clone()], level, false, location(&root, &name));
            let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
            assert!(outcome.error().is_none(), "{name}: {:?}", outcome.error());
            let output = &outcome.output_paths()[0];
            assert_eq!(output, &root.join(&name).join("Screenshot-compressed.png"), "{name} keeps the PNG extension");
            let written = std::fs::metadata(output).unwrap().len();
            assert_eq!((outcome.original_bytes, outcome.output_bytes), (Some(source.len() as u64), Some(written)));
            assert!(written < source.len() as u64, "{name} is smaller");
            let facts = png_facts(output);
            if level == CompressLevel::High {
                assert!(facts.colours <= 256, "High keeps at most 256 colours, got {}", facts.colours);
                assert!(outcome.detail.starts_with("Cut to 256 colours, dithered."), "{}", outcome.detail);
                for (source, copy) in original.pixels.pixels().zip(facts.pixels.pixels()) {
                    assert_eq!(source[3] == 0, copy[3] == 0, "invisible pixels stay invisible and visible ones stay visible");
                }
                let translucent = facts.pixels.pixels().filter(|pixel| pixel[3] > 0 && pixel[3] < u16::MAX).count();
                assert!(translucent > 1_000, "the soft alpha ramp stays translucent, {translucent} pixels");
                let difference = original.pixels.as_raw().iter().zip(facts.pixels.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b) >> 8)).sum::<u64>() as f64 / original.pixels.as_raw().len() as f64;
                assert!(difference < 12.0, "the dithered copy stays close to the source, mean difference {difference}");
            } else {
                assert!(facts.pixels == original.pixels, "{name} keeps every pixel");
                assert!(outcome.detail.starts_with("Lossless, pixels unchanged."), "{}", outcome.detail);
            }
            sizes.push(written);
        }
        assert!(sizes[2] < sizes[0], "High saves more than Low, got {sizes:?}");
        assert_eq!(std::fs::read(&picture).unwrap(), source, "the original is untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_keeps_png_icc_and_strip_exif_removes_exif_and_text_at_every_level() {
        let root = sandbox("compress-files-png-metadata");
        let picture = root.join("scan.png");
        let source = write_compress_png(&picture, &photo_rgba(200, 150, 17), true);
        let original = png_facts(&picture);
        assert_eq!((original.icc.clone(), original.exif.clone(), original.text), (Some(icc_profile()), Some(exif_block(1)), true));

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            for strip_exif in [false, true] {
                let name = format!("{level:?}-strip-{strip_exif}");
                let outcomes = compress_jpegs(&[picture.clone()], level, strip_exif, location(&root, &name));
                assert!(outcomes[0].error().is_none(), "{name}: {:?}", outcomes[0].error());
                let facts = png_facts(&outcomes[0].output_paths()[0]);
                assert_eq!(facts.icc, Some(icc_profile()), "{name} keeps the colour profile");
                if strip_exif {
                    assert_eq!((facts.exif, facts.text), (None, false), "{name} removes EXIF and text");
                    assert!(outcomes[0].detail.ends_with("EXIF removed, colour profile kept."), "{}", outcomes[0].detail);
                } else {
                    assert_eq!((facts.exif, facts.text), (Some(exif_block(1)), true), "{name} keeps EXIF and text");
                    assert!(outcomes[0].detail.ends_with("EXIF and colour profile kept."), "{}", outcomes[0].detail);
                }
            }
        }
        assert_eq!(std::fs::read(&picture).unwrap(), source);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_an_animated_or_damaged_png_alone_and_skips_one_that_would_not_shrink() {
        use crate::kit::images::compress::png::{ANIMATED, DAMAGED};
        let root = sandbox("compress-files-png-refused");
        let good = root.join("good.png");
        let whole = write_compress_png(&good, &photo_rgba(160, 120, 5), false);
        let animated = root.join("animated.png");
        std::fs::write(&animated, with_chunks(&whole, &[png_chunk(b"acTL", &[0, 0, 0, 1, 0, 0, 0, 0])])).unwrap();
        let truncated = root.join("truncated.png");
        std::fs::write(&truncated, &whole[..whole.len() / 2]).unwrap();
        let tight = root.join("tight.png");
        let first = compress_jpegs(&[good.clone()], CompressLevel::Medium, false, location(&root, "tight"));
        std::fs::copy(&first[0].output_paths()[0], &tight).unwrap();
        let inputs = vec![good.clone(), animated.clone(), truncated.clone(), tight.clone()];
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress_jpegs(&inputs, CompressLevel::Low, false, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        let refused = outcomes[1].error().expect("the animated PNG fails");
        assert_eq!((refused.kind.clone(), refused.message.as_str()), (ErrorKind::InvalidInput, ANIMATED));
        let damaged = outcomes[2].error().expect("the truncated PNG fails");
        assert_eq!((damaged.kind.clone(), damaged.message.as_str()), (ErrorKind::Processing, DAMAGED));
        let OutcomeState::Skipped { reason } = &outcomes[3].state else { panic!("expected a skip, got {:?}", outcomes[3].state) };
        assert_eq!(reason.code, crate::kit::contracts::SkipCode::NoSavings);
        assert_eq!(outcomes[3].original_bytes, Some(before[3].len() as u64));
        let written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(written, ["good-compressed.png"], "no output for the refused, damaged or skipped files");
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_writes_byte_identical_pngs_on_a_repeat_run_and_keeps_a_few_colour_png_lossless_at_high() {
        let root = sandbox("compress-files-png-repeat");
        let photo = root.join("photo.png");
        write_compress_png(&photo, &photo_rgba(240, 180, 29), true);
        let diagram = root.join("diagram.png");
        let flat = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(240, 180, |x, y| image::Rgba([(x / 30 * 30) as u8, (y / 30 * 40) as u8, 90, if x < 20 { 0 } else { 255 }])));
        write_compress_png(&diagram, &flat, false);
        let inputs = vec![photo.clone(), diagram.clone()];

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let runs = ["first", "second"].map(|run| compress_jpegs(&inputs, level, true, location(&root, &format!("{level:?}-{run}"))));
            for (first, second) in runs[0].iter().zip(&runs[1]) {
                assert!(first.error().is_none(), "{level:?} {}: {:?}", first.input_path.display(), first.error());
                assert!(std::fs::read(&first.output_paths()[0]).unwrap() == std::fs::read(&second.output_paths()[0]).unwrap(), "{level:?} {} differs between runs", first.input_path.display());
            }
            let diagram_copy = &runs[0][1];
            assert!(diagram_copy.detail.starts_with("Lossless, pixels unchanged."), "{level:?}: {}", diagram_copy.detail);
            assert!(png_facts(&diagram_copy.output_paths()[0]).pixels == png_facts(&diagram).pixels, "{level:?} keeps a few-colour PNG exact");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn webp_chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let padding: &[u8] = if data.len() % 2 == 1 { &[0] } else { &[] };
        [name.as_slice(), &(data.len() as u32).to_le_bytes(), data, padding].concat()
    }

    fn riff_webp(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = [b"WEBP".to_vec(), chunks.concat()].concat();
        [b"RIFF".as_slice(), &(body.len() as u32).to_le_bytes(), &body].concat()
    }

    /// The chunks of a WebP after the RIFF header, as (name, data) pairs.
    fn webp_chunks(bytes: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
        assert_eq!((&bytes[..4], &bytes[8..12]), (b"RIFF".as_slice(), b"WEBP".as_slice()), "not a WebP");
        let mut chunks = Vec::new();
        let mut position = 12;
        while position + 8 <= bytes.len() {
            let size = u32::from_le_bytes(bytes[position + 4..position + 8].try_into().unwrap()) as usize;
            chunks.push((bytes[position..position + 4].try_into().unwrap(), bytes[position + 8..position + 8 + size].to_vec()));
            position += 8 + size + (size & 1);
        }
        chunks
    }

    fn xmp_packet() -> Vec<u8> { b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF/></x:xmpmeta>".to_vec() }

    /// Writes `image` as a WebP, lossless at libwebp's fastest level or lossy at `quality`, with the
    /// ICC profile, an EXIF block and an XMP packet when `metadata` is on.
    fn write_webp(path: &PathBuf, image: &image::RgbaImage, lossless: bool, quality: u8, metadata: bool) -> Vec<u8> {
        let config = if lossless { webpx::EncoderConfig::new_lossless_level(0).exact(true) } else { webpx::EncoderConfig::new().quality(f32::from(quality)) };
        let mut bytes = config.encode_rgba(image.as_raw(), image.width(), image.height(), webpx::Unstoppable).unwrap();
        if metadata {
            let image_chunks = webp_chunks(&bytes).into_iter().filter(|(name, _)| name != b"VP8X").map(|(name, data)| webp_chunk(&name, &data)).collect::<Vec<_>>();
            let (width, height) = ((image.width() - 1).to_le_bytes(), (image.height() - 1).to_le_bytes());
            let header = [0x20 | 0x10 | 0x08 | 0x04, 0, 0, 0, width[0], width[1], width[2], height[0], height[1], height[2]];
            bytes = riff_webp(&[vec![webp_chunk(b"VP8X", &header), webp_chunk(b"ICCP", &icc_profile())], image_chunks, vec![webp_chunk(b"EXIF", &exif_block(1)), webp_chunk(b"XMP ", &xmp_packet())]].concat());
        }
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    struct WebpFacts { lossless: bool, icc: Option<Vec<u8>>, exif: Option<Vec<u8>>, xmp: Option<Vec<u8>>, pixels: Vec<u8> }

    impl WebpFacts {
        fn alpha(&self) -> Vec<u8> { self.pixels.chunks_exact(4).map(|pixel| pixel[3]).collect() }
    }

    fn webp_facts(path: &PathBuf) -> WebpFacts {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::WebP, "{} is not a WebP", path.display());
        let chunks = webp_chunks(&bytes);
        let find = |wanted: &[u8; 4]| chunks.iter().find(|(name, _)| name == wanted).map(|(_, data)| data.clone());
        assert!(find(b"ANIM").is_none() && find(b"ANMF").is_none(), "{} is animated", path.display());
        let lossless = match (find(b"VP8L"), find(b"VP8 ")) {
            (Some(_), None) => true,
            (None, Some(_)) => false,
            other => panic!("{} has no single image chunk: {:?}", path.display(), (other.0.is_some(), other.1.is_some())),
        };
        let (pixels, _, _) = webpx::decode_rgba(&bytes).unwrap();
        WebpFacts { lossless, icc: find(b"ICCP"), exif: find(b"EXIF"), xmp: find(b"XMP "), pixels }
    }

    #[test]
    fn compress_files_keeps_a_lossless_webp_lossless_at_low_and_medium_and_makes_it_lossy_with_alpha_at_high() {
        use crate::kit::images::compress::webp::WebpMethod;
        assert_eq!([CompressLevel::Low, CompressLevel::Medium, CompressLevel::High].map(CompressLevel::webp_method), [
            WebpMethod { lossless_levels: &[6], quality: 85 },
            WebpMethod { lossless_levels: &[6, 9], quality: 75 },
            WebpMethod { lossless_levels: &[], quality: 50 },
        ]);
        let root = sandbox("compress-files-webp-lossless");
        let picture = root.join("hero-banner.webp");
        let source = write_webp(&picture, &photo_rgba(256, 192, 41).to_rgba8(), true, 0, false);
        let original = webp_facts(&picture);
        assert!(original.lossless && original.alpha().iter().any(|alpha| *alpha == 0) && original.alpha().iter().any(|alpha| *alpha > 0 && *alpha < 255));

        let mut sizes = Vec::new();
        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            let name = format!("{level:?}");
            let outcomes = compress_jpegs(&[picture.clone()], level, false, location(&root, &name));
            let [outcome] = outcomes.as_slice() else { panic!("one outcome per input") };
            assert!(outcome.error().is_none(), "{name}: {:?}", outcome.error());
            let output = &outcome.output_paths()[0];
            assert_eq!(output, &root.join(&name).join("hero-banner-compressed.webp"), "{name} keeps the WebP extension");
            let written = std::fs::metadata(output).unwrap().len();
            assert_eq!((outcome.original_bytes, outcome.output_bytes), (Some(source.len() as u64), Some(written)));
            assert!(written < source.len() as u64, "{name} is smaller");
            let facts = webp_facts(output);
            if level == CompressLevel::High {
                assert!(!facts.lossless, "High makes a lossless WebP lossy");
                assert_eq!(outcome.detail, "Lossy at quality 50. EXIF and colour profile kept.");
                assert_eq!(facts.alpha(), original.alpha(), "High keeps the alpha channel");
                let difference = original.pixels.iter().zip(&facts.pixels).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>() as f64 / original.pixels.len() as f64;
                assert!(difference < 20.0, "the lossy copy stays close to the source, mean difference {difference}");
            } else {
                assert!(facts.lossless, "{name} stays lossless");
                assert!(facts.pixels == original.pixels, "{name} keeps every pixel, alpha included");
                assert_eq!(outcome.detail, "Lossless, pixels unchanged. EXIF and colour profile kept.");
            }
            sizes.push(written);
        }
        assert!(sizes[1] <= sizes[0] && sizes[2] < sizes[1], "each stronger level is no larger, got {sizes:?}");
        assert_eq!(std::fs::read(&picture).unwrap(), source, "the original is untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_reencodes_a_lossy_webp_at_each_level_quality_keeping_alpha_and_never_growing_with_strength() {
        let root = sandbox("compress-files-webp-lossy");
        let photo = root.join("photo.webp");
        let photo_source = write_webp(&photo, &image::DynamicImage::ImageRgb8(photo_rgb(320, 240, 43)).to_rgba8(), false, 95, false);
        let sticker = root.join("sticker.webp");
        let sticker_source = write_webp(&sticker, &photo_rgba(256, 192, 47).to_rgba8(), false, 95, false);
        let sticker_original = webp_facts(&sticker);
        assert!(!webp_facts(&photo).lossless && !sticker_original.lossless, "the fixtures are lossy");

        let mut sizes = Vec::new();
        for (level, quality) in [(CompressLevel::Low, 85), (CompressLevel::Medium, 75), (CompressLevel::High, 50)] {
            let outcomes = compress_jpegs(&[photo.clone(), sticker.clone()], level, false, location(&root, &format!("{level:?}")));
            let mut written = Vec::new();
            for (outcome, source) in outcomes.iter().zip([&photo_source, &sticker_source]) {
                assert!(outcome.error().is_none(), "{level:?} {}: {:?}", outcome.input_path.display(), outcome.error());
                assert_eq!(outcome.detail, format!("Lossy at quality {quality}. EXIF and colour profile kept."));
                let output = &outcome.output_paths()[0];
                assert!(!webp_facts(output).lossless, "{level:?} keeps a lossy WebP lossy");
                let size = std::fs::metadata(output).unwrap().len();
                assert!(size < source.len() as u64, "{level:?} {} is smaller", outcome.input_path.display());
                written.push(size);
            }
            let sticker_copy = webp_facts(&outcomes[1].output_paths()[0]);
            assert_eq!(sticker_copy.alpha(), sticker_original.alpha(), "{level:?} keeps the alpha channel");
            sizes.push(written);
        }
        for file in 0..2 {
            assert!(sizes[2][file] <= sizes[1][file] && sizes[1][file] <= sizes[0][file], "High ≤ Medium ≤ Low, got {sizes:?}");
        }
        assert_eq!((std::fs::read(&photo).unwrap(), std::fs::read(&sticker).unwrap()), (photo_source, sticker_source), "the originals are untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_keeps_webp_icc_and_strip_exif_removes_exif_and_xmp_at_every_level() {
        let root = sandbox("compress-files-webp-metadata");
        let lossless = root.join("logo.webp");
        let lossless_source = write_webp(&lossless, &photo_rgba(200, 150, 53).to_rgba8(), true, 0, true);
        let lossy = root.join("banner.webp");
        let lossy_source = write_webp(&lossy, &photo_rgba(200, 150, 59).to_rgba8(), false, 95, true);
        for path in [&lossless, &lossy] {
            let original = webp_facts(path);
            assert_eq!((original.icc, original.exif, original.xmp), (Some(icc_profile()), Some(exif_block(1)), Some(xmp_packet())));
        }

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            for strip_exif in [false, true] {
                let name = format!("{level:?}-strip-{strip_exif}");
                let outcomes = compress_jpegs(&[lossless.clone(), lossy.clone()], level, strip_exif, location(&root, &name));
                for outcome in &outcomes {
                    assert!(outcome.error().is_none(), "{name} {}: {:?}", outcome.input_path.display(), outcome.error());
                    let facts = webp_facts(&outcome.output_paths()[0]);
                    assert_eq!(facts.icc, Some(icc_profile()), "{name} keeps the colour profile");
                    if strip_exif {
                        assert_eq!((facts.exif, facts.xmp), (None, None), "{name} removes EXIF and XMP");
                        assert!(outcome.detail.ends_with("EXIF removed, colour profile kept."), "{}", outcome.detail);
                    } else {
                        assert_eq!((facts.exif, facts.xmp), (Some(exif_block(1)), Some(xmp_packet())), "{name} keeps EXIF and XMP");
                        assert!(outcome.detail.ends_with("EXIF and colour profile kept."), "{}", outcome.detail);
                    }
                }
            }
        }
        assert_eq!((std::fs::read(&lossless).unwrap(), std::fs::read(&lossy).unwrap()), (lossless_source, lossy_source));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_an_animated_or_damaged_webp_alone_and_skips_one_that_would_not_shrink() {
        use crate::kit::images::compress::webp::{ANIMATED, DAMAGED};
        let root = sandbox("compress-files-webp-refused");
        let good = root.join("good.webp");
        let whole = write_webp(&good, &photo_rgba(160, 120, 61).to_rgba8(), true, 0, false);
        let frame = webp_chunks(&whole).into_iter().map(|(name, data)| webp_chunk(&name, &data)).collect::<Vec<_>>().concat();
        let frame_header = [0, 0, 0, 0, 0, 0, 159, 0, 0, 119, 0, 0, 100, 0, 0, 0];
        let animation_frame = webp_chunk(b"ANMF", &[frame_header.as_slice(), &frame].concat());
        let animated = root.join("loading-spinner.webp");
        std::fs::write(&animated, riff_webp(&[webp_chunk(b"VP8X", &[0x02 | 0x10, 0, 0, 0, 159, 0, 0, 119, 0, 0]), webp_chunk(b"ANIM", &[0, 0, 0, 0, 0, 0]), animation_frame.clone(), animation_frame])).unwrap();
        let truncated = root.join("truncated.webp");
        std::fs::write(&truncated, &whole[..whole.len() / 2]).unwrap();
        let tight = root.join("tight.webp");
        let first = compress_jpegs(&[good.clone()], CompressLevel::Medium, false, location(&root, "tight"));
        std::fs::copy(&first[0].output_paths()[0], &tight).unwrap();
        let inputs = vec![good.clone(), animated.clone(), truncated.clone(), tight.clone()];
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress_jpegs(&inputs, CompressLevel::Low, false, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        assert!(outcomes[0].error().is_none(), "{:?}", outcomes[0].error());
        let refused = outcomes[1].error().expect("the animated WebP fails");
        assert_eq!((refused.kind.clone(), refused.message.as_str()), (ErrorKind::InvalidInput, ANIMATED));
        let damaged = outcomes[2].error().expect("the truncated WebP fails");
        assert_eq!((damaged.kind.clone(), damaged.message.as_str()), (ErrorKind::Processing, DAMAGED));
        let OutcomeState::Skipped { reason } = &outcomes[3].state else { panic!("expected a skip, got {:?}", outcomes[3].state) };
        assert_eq!(reason.code, crate::kit::contracts::SkipCode::NoSavings);
        assert_eq!(outcomes[3].original_bytes, Some(before[3].len() as u64));
        assert!(outcomes[3].output_bytes.is_some_and(|size| size >= before[3].len() as u64), "a skip reports the size the copy would have had");
        let written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(written, ["good-compressed.webp"], "no output for the animated, damaged or skipped files");
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before, "the originals are untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_writes_byte_identical_webps_on_a_repeat_run() {
        let root = sandbox("compress-files-webp-repeat");
        let lossless = root.join("diagram.webp");
        write_webp(&lossless, &photo_rgba(240, 180, 67).to_rgba8(), true, 0, true);
        let lossy = root.join("photo.webp");
        write_webp(&lossy, &photo_rgba(240, 180, 71).to_rgba8(), false, 95, true);
        let inputs = vec![lossless, lossy];

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            for strip_exif in [false, true] {
                let runs = ["first", "second"].map(|run| compress_jpegs(&inputs, level, strip_exif, location(&root, &format!("{level:?}-{strip_exif}-{run}"))));
                for (first, second) in runs[0].iter().zip(&runs[1]) {
                    assert!(first.error().is_none(), "{level:?} {}: {:?}", first.input_path.display(), first.error());
                    assert!(std::fs::read(&first.output_paths()[0]).unwrap() == std::fs::read(&second.output_paths()[0]).unwrap(), "{level:?} {} differs between runs", first.input_path.display());
                }
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// Compresses `offender` beside a good PDF into a custom folder and checks both originals.
    fn compress_pair(root: &PathBuf, offender: &PathBuf) -> Vec<JobOutcome> {
        let good = root.join("good.pdf");
        make_compressible_pdf(&good);
        let originals = [std::fs::read(offender).unwrap(), std::fs::read(&good).unwrap()];
        let outcomes = compress(&[offender.clone(), good.clone()], CompressLevel::Medium, location(root, "out"));
        assert_eq!([std::fs::read(offender).unwrap(), std::fs::read(&good).unwrap()], originals, "originals are untouched");
        outcomes
    }

    /// Writes a one-page PDF whose objects follow `gap` bytes of NUL padding (PDF whitespace) after the header, left as a
    /// hole so a file over a gigabyte costs little disk.
    fn write_pdf_after_gap(path: &PathBuf, gap: u64) {
        use std::io::{Seek, Write};
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(b"%PDF-1.7\n").unwrap();
        let mut position = 9 + gap;
        file.set_len(position).unwrap();
        file.seek(std::io::SeekFrom::Start(position)).unwrap();
        let content = "BT /F1 24 Tf 72 720 Td (Toolbox large page) Tj ET ".repeat(40);
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(position);
            let bytes = format!("{} 0 obj\n{object}\nendobj\n", index + 1);
            file.write_all(bytes.as_bytes()).unwrap();
            position += bytes.len() as u64;
        }
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets { xref.push_str(&format!("{offset:010} 00000 n \n")); }
        xref.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{position}\n%%EOF\n", objects.len() + 1));
        file.write_all(xref.as_bytes()).unwrap();
    }

    #[test]
    fn compress_files_compresses_a_pdf_over_a_gigabyte_instead_of_refusing_its_size() {
        let root = sandbox("compress-large");
        let large = root.join("large.pdf");
        write_pdf_after_gap(&large, 1_000_000_001);
        let good = root.join("good.pdf");
        make_compressible_pdf(&good);
        let originals = [Original::of(&large), Original::of(&good)];
        let outcomes = compress(&[large.clone(), good.clone()], CompressLevel::Medium, location(&root, "out"));
        for original in &originals { original.assert_untouched(); }
        for outcome in &outcomes { assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error()); }
        let copy = &outcomes[0].output_paths()[0];
        assert_eq!(outcomes[0].original_bytes, Some(std::fs::metadata(&large).unwrap().len()));
        assert!(outcomes[0].output_bytes.unwrap() < 1_000_000, "the padding is repacked away");
        assert_eq!(lopdf::Document::load(copy).unwrap().get_pages().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_pdf_over_the_page_limit_alone_and_points_to_split_pdf() {
        let root = sandbox("compress-limit-pages");
        let offender = root.join("long.pdf");
        make_pdf(&offender, 5_001);
        let outcomes = compress_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::PageCount, "5,000");
        let error = outcomes[0].error().unwrap();
        assert_eq!(error.message, "Over the size limit: 5,001 pages, and the limit is 5,000. Split it, then compress the parts.");
        assert_eq!(error.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "pdf-split".into() }));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_pdf_stream_expanding_past_the_recorded_size_alone() {
        let root = sandbox("compress-limit-pdf-expansion");
        let offender = root.join("bomb.pdf");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::pdf_with_stream(&crate::kit::common::limits::fixtures::zlib_of_zeros(500_000_001))).unwrap();
        let outcomes = compress_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Decompression, "500 MB");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_an_image_decoding_past_the_recorded_size_alone() {
        let root = sandbox("compress-limit-image-expansion");
        let offender = root.join("huge.png");
        std::fs::write(&offender, crate::kit::common::limits::fixtures::png_header(11_200, 11_200)).unwrap();
        let outcomes = compress_pair(&root, &offender);
        assert_only_offender_limited(&outcomes, &offender, LimitKind::Decompression, "500 MB");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_file_past_its_time_limit_alone_and_others_finish() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = sandbox("compress-limit-time");
        let slow = root.join("slow.pdf");
        let good = root.join("good.jpg");
        make_compressible_pdf(&slow);
        write_jpeg(&good, &photo_rgb(64, 48, 51), 100, None, false);
        let originals = [std::fs::read(&slow).unwrap(), std::fs::read(&good).unwrap()];
        let request = Arc::new(CompressFilesRequest { paths: vec![slow.clone(), good.clone()], level: CompressLevel::Medium, strip_exif: false, output_location: location(&root, "out") });
        let released = Arc::new(AtomicBool::new(false));
        let recorded = crate::kit::common::limits::recorded("compress_files").unwrap();
        assert_eq!(recorded.max_duration, std::time::Duration::from_secs(5 * 60), "Compress records five minutes per file");
        let limits = crate::kit::common::limits::ToolLimits { max_duration: std::time::Duration::from_secs(3), time_per_gb: std::time::Duration::ZERO, ..recorded };
        let job_released = Arc::clone(&released);
        let job_slow = slow.clone();
        let outcomes = BatchRunner::run_with_limits(&RunEvents::silent(), "compress_files", request.paths.clone(), &request.output_location, Some(limits), &request, move |request, path| {
            while path == job_slow && !job_released.load(Ordering::SeqCst) { std::thread::sleep(std::time::Duration::from_millis(10)); }
            compress_file(request, path)
        });
        released.store(true, Ordering::SeqCst);
        assert_eq!([std::fs::read(&slow).unwrap(), std::fs::read(&good).unwrap()], originals);
        assert_only_offender_limited(&outcomes, &slow, LimitKind::Time, "3 seconds");
        let error = outcomes[0].error().unwrap();
        assert_eq!(error.message, "Took longer than 3 seconds and was stopped. Nothing was saved. Split it, then compress the parts.");
        assert_eq!(error.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "pdf-split".into() }));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_fails_a_truncated_pdf_and_damaged_images_alone_with_no_partial_output() {
        let root = sandbox("compress-truncated");
        let good = root.join("good.pdf");
        make_compressible_pdf(&good);
        let whole = std::fs::read(&good).unwrap();
        let truncated_pdf = root.join("truncated.pdf");
        std::fs::write(&truncated_pdf, &whole[..whole.len() / 3]).unwrap();
        let png = write_compress_png(&root.join("whole.png"), &photo_rgba(96, 64, 3), false);
        let truncated_png = root.join("truncated.png");
        std::fs::write(&truncated_png, &png[..png.len() / 2]).unwrap();
        let webp = write_webp(&root.join("whole.webp"), &photo_rgba(96, 64, 4).to_rgba8(), false, 95, false);
        let truncated_webp = root.join("truncated.webp");
        std::fs::write(&truncated_webp, &webp[..webp.len() / 2]).unwrap();
        std::fs::remove_file(root.join("whole.png")).unwrap();
        std::fs::remove_file(root.join("whole.webp")).unwrap();
        let inputs = vec![truncated_pdf.clone(), good.clone(), truncated_png.clone(), truncated_webp.clone()];
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress(&inputs, CompressLevel::Medium, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        for index in [0, 2, 3] {
            let error = outcomes[index].error().unwrap_or_else(|| panic!("{} must fail", inputs[index].display()));
            assert!(!error.message.is_empty());
            assert!(outcomes[index].output_paths().is_empty());
        }
        assert_eq!(outcomes[2].error().unwrap().message, crate::kit::images::compress::png::DAMAGED);
        assert_eq!(outcomes[3].error().unwrap().message, crate::kit::images::compress::webp::DAMAGED);
        assert!(outcomes[1].error().is_none(), "the good PDF still compresses: {:?}", outcomes[1].error());
        let written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(written, ["good-compressed.pdf"], "no partial or staged output for the failed files");
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before, "originals are byte-identical");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_repeats_pdf_jpeg_png_and_webp_byte_for_byte_at_every_level() {
        let _env = crate::kit::lock_process_env();
        let root = sandbox("compress-determinism-all");
        let inputs = vec![root.join("survey.pdf"), root.join("photo.jpg"), root.join("poster.png"), root.join("banner.webp")];
        make_photo_pdf(&inputs[0]);
        write_jpeg(&inputs[1], &photo_rgb(320, 240, 31), 100, Some(exif_block(1)), true);
        write_compress_png(&inputs[2], &photo_rgba(200, 150, 32), true);
        write_webp(&inputs[3], &photo_rgba(200, 150, 33).to_rgba8(), false, 95, true);
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        for level in [CompressLevel::Low, CompressLevel::Medium, CompressLevel::High] {
            for strip_exif in [false, true] {
                let runs = ["first", "second"].map(|run| compress_jpegs(&inputs, level, strip_exif, location(&root, &format!("{level:?}-{strip_exif}-{run}"))));
                for (first, second) in runs[0].iter().zip(&runs[1]) {
                    assert_eq!(first.input_path, second.input_path);
                    assert!(first.error().is_none() && second.error().is_none(), "{level:?} {}: {:?}", first.input_path.display(), first.error());
                    match (first.output_paths(), second.output_paths()) {
                        ([a], [b]) => assert!(std::fs::read(a).unwrap() == std::fs::read(b).unwrap(), "{level:?} strip={strip_exif} {} differs between runs", first.input_path.display()),
                        ([], []) => assert_eq!((first.original_bytes, first.output_bytes), (second.original_bytes, second.output_bytes), "a skip repeats with the same sizes"),
                        other => panic!("{level:?} {} wrote different outputs: {other:?}", first.input_path.display()),
                    }
                }
            }
        }
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before, "originals are byte-identical");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_writes_every_output_to_a_per_run_folder_and_nothing_beside_the_originals() {
        let root = sandbox("compress-custom-folder");
        let originals = root.join("originals");
        std::fs::create_dir_all(&originals).unwrap();
        let inputs = vec![originals.join("report.pdf"), originals.join("photo.jpg"), originals.join("poster.png"), originals.join("banner.webp")];
        make_compressible_pdf(&inputs[0]);
        write_jpeg(&inputs[1], &photo_rgb(320, 240, 41), 100, None, false);
        write_compress_png(&inputs[2], &photo_rgba(200, 150, 42), true);
        write_webp(&inputs[3], &photo_rgba(200, 150, 43).to_rgba8(), false, 95, true);
        let before = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();
        let OutputLocation::CustomFolder(folder) = location(&root, "this run") else { unreachable!() };

        let outcomes = compress_jpegs(&inputs, CompressLevel::High, false, OutputLocation::CustomFolder(folder.clone()));

        for outcome in &outcomes {
            assert!(outcome.error().is_none(), "{}: {:?}", outcome.input_path.display(), outcome.error());
            for output in outcome.output_paths() { assert_eq!(output.parent(), Some(folder.as_path()), "{} is outside the run folder", output.display()); }
        }
        let mut written = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        let mut expected = outcomes.iter().flat_map(|outcome| outcome.output_paths().iter().map(|output| output.file_name().unwrap().to_string_lossy().into_owned())).collect::<Vec<_>>();
        expected.sort();
        assert!(!expected.is_empty());
        assert_eq!(written, expected, "the run folder holds exactly the reported outputs");
        let mut beside = std::fs::read_dir(&originals).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        beside.sort();
        assert_eq!(beside, ["banner.webp", "photo.jpg", "poster.png", "report.pdf"], "nothing was written beside the originals");
        assert_eq!(inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>(), before, "originals are byte-identical");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn compress_files_skips_a_heic_with_a_pointer_to_convert_and_compresses_the_rest_in_input_order() {
        use crate::kit::contracts::{OutcomePointer, SkipCode};
        let root = sandbox("compress-files-heic-skip");
        let inputs = vec![
            root.join("report.pdf"),
            root.join("IMG_4012.jpg"),
            root.join("IMG_4020.HEIC"),
            root.join("diagram.png"),
            root.join("appendix.pdf"),
            root.join("hero-banner.webp"),
        ];
        make_compressible_pdf(&inputs[0]);
        write_jpeg(&inputs[1], &photo_rgb(320, 240, 81), 100, Some(exif_block(1)), true);
        // An ISO base media header is enough: a HEIC is skipped by its type, never decoded.
        std::fs::write(&inputs[2], [&[0, 0, 0, 24][..], b"ftypheic", &[0, 0, 0, 0], b"mif1heic"].concat()).unwrap();
        write_compress_png(&inputs[3], &photo_rgba(200, 150, 83), true);
        make_compressible_pdf(&inputs[4]);
        write_webp(&inputs[5], &photo_rgba(240, 180, 85).to_rgba8(), true, 0, false);
        let originals = inputs.iter().map(|input| std::fs::read(input).unwrap()).collect::<Vec<_>>();

        let outcomes = compress(&inputs, CompressLevel::Medium, location(&root, "out"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "one outcome per file, in input order");
        let OutcomeState::Skipped { reason } = &outcomes[2].state else { panic!("the HEIC is skipped, got {:?}", outcomes[2].state) };
        assert_eq!(reason.code, SkipCode::UnsupportedFormat);
        assert_eq!(reason.message, "HEIC isn't compressed. Convert it to JPEG, then compress the copy. No file was written.");
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "heic-convert".into() }));
        assert!(outcomes[2].output_paths().is_empty() && outcomes[2].error().is_none());
        for (index, outcome) in outcomes.iter().enumerate().filter(|(index, _)| *index != 2) {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{index}: {:?}", outcome.state);
            assert_eq!(outcome.output_paths().len(), 1);
        }
        let mut written = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        written.sort();
        assert_eq!(written, ["IMG_4012-compressed.jpg", "appendix-compressed.pdf", "diagram-compressed.png", "hero-banner-compressed.webp", "report-compressed.pdf"]);
        for (input, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(input).unwrap(), original, "original was modified: {}", input.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn edit_stack_command_keeps_batch_failures_isolated() {
        let valid = temp_path("cmd_mixed_valid.png");
        let missing = temp_path("cmd_mixed_missing.png");
        write_png(&valid, 64, 9);

        let out = rotate_stack(vec![valid.clone(), missing.clone()], OutputLocation::AlongsideInput);
        assert_eq!(out.len(), 2);
        assert_eq!(out.iter().map(|job| job.input_path.clone()).collect::<Vec<_>>(), vec![valid.clone(), missing.clone()]);
        assert!(out.iter().any(|job| job.error().is_none()));
        assert!(out.iter().any(|job| job.error().is_some()));

        cleanup(&out.iter().flat_map(|job| job.output_paths().to_vec()).collect::<Vec<_>>());
        let _ = std::fs::remove_file(valid);
    }

    #[test]
    fn page_commands_reject_empty_explicit_selections() {
        let root = sandbox("empty-pages");
        let pdf = root.join("document.pdf");
        make_pdf(&pdf, 2);

        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), PdfToImagesRequest {
            paths: vec![pdf.clone()],
            dpi: 72,
            format: "png".into(),
            page_range: None,
            pages: Some(Vec::new()),
            picks: Vec::new(),
            output_location: location(&root, "images"),
        }));

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].input_path, pdf);
        assert!(outcomes[0].output_paths().is_empty());
        assert!(outcomes[0].error().is_some_and(|error| error.message.contains("at least one page")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn conversion_commands_validate_formats_cardinality_and_page_scope_at_the_boundary() {
        let root = sandbox("conversion-boundary");
        let pdf = root.join("document.pdf");
        let second_pdf = root.join("second.pdf");
        let image = root.join("wrong-input.png");
        make_pdf(&pdf, 2);
        make_pdf(&second_pdf, 2);
        write_png(&image, 8, 4);

        let wrong_format = tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), extract_request(vec![image.clone()], ExtractMode::Text, Some("1"), location(&root, "wrong-format"))));
        assert_eq!(wrong_format.len(), 1);
        assert!(wrong_format[0].output_paths().is_empty());
        assert!(wrong_format[0].error().is_some_and(|error| error.message.contains("Accepted extensions")));

        let wrong_cardinality = tauri::async_runtime::block_on(extract_pdf_pages(RunEvents::silent(), PageSelectionRequest {
            paths: vec![pdf.clone(), second_pdf.clone()],
            pages: vec![],
            page_ranges: Some("1".into()),
            output_location: location(&root, "wrong-cardinality"),
        }));
        assert_eq!(wrong_cardinality.len(), 2);
        assert!(wrong_cardinality.iter().all(|outcome| outcome.output_paths().is_empty() && outcome.error().is_some()));

        if pdftotext_available() {
            let selected = tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), extract_request(vec![pdf.clone()], ExtractMode::Text, Some("2"), location(&root, "selected-text"))));
            let output = selected[0].output_paths().first().expect("selected text should produce an output");
            let text = std::fs::read_to_string(output).unwrap();
            assert!(text.contains("Toolbox page 2"), "selected text: {text}");
            assert!(!text.contains("Toolbox page 1"), "unselected text: {text}");
            cleanup(&selected.iter().flat_map(|outcome| outcome.output_paths().to_vec()).collect::<Vec<_>>());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// Builds a PDF whose pages each may carry a line of selectable text and a 4x3 embedded JPEG.
    fn make_extract_pdf(path: &PathBuf, pages: &[(bool, bool)]) {
        use lopdf::{dictionary, Dictionary, Document, Object, Stream};
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 3, image::Rgb([200, 30, 30])))).unwrap();
        let jpeg = jpeg.into_inner();
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let font_id = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let mut kids = Vec::new();
        for (number, (text, picture)) in pages.iter().enumerate() {
            let mut content = String::new();
            let mut xobjects = Dictionary::new();
            if *text { content.push_str(&format!("BT /F1 24 Tf 72 720 Td (Toolbox page {}) Tj ET\n", number + 1)); }
            if *picture {
                let image_id = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 4, "Height" => 3, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode" }, jpeg.clone()));
                xobjects.set("Im0", image_id);
                content.push_str("q 40 0 0 30 72 600 cm /Im0 Do Q\n");
            }
            let content_id = document.add_object(Stream::new(dictionary! {}, content.into_bytes()));
            let page_id = document.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => xobjects }, "Contents" => content_id,
            });
            kids.push(Object::Reference(page_id));
        }
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages.len() as i64 }.into());
        let catalog_id = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document.save(path).unwrap();
    }

    fn files_in(folder: &std::path::Path) -> Vec<String> {
        let mut names = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn extract_from_pdf_runs_each_mode_with_one_outcome_per_pdf() {
        if !pdftotext_available() { return; }
        use crate::kit::contracts::{OutcomePointer, OutcomeState, SkipCode};
        use crate::kit::pdf::remaining::{BOTH_WITHOUT_IMAGES, BOTH_WITHOUT_TEXT, NEEDS_OCR_MESSAGE, NOTHING_TO_EXTRACT, NO_EMBEDDED_IMAGES};
        let root = sandbox("extract-from-pdf");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mixed = root.join("mixed.pdf");
        let scanned = root.join("scanned.pdf");
        let plain = root.join("plain.pdf");
        let blank = root.join("blank.pdf");
        make_extract_pdf(&mixed, &[(true, true), (true, false)]);
        make_extract_pdf(&scanned, &[(false, true)]);
        make_extract_pdf(&plain, &[(true, false), (true, false)]);
        make_extract_pdf(&blank, &[(false, false)]);
        let originals = [&mixed, &scanned, &plain, &blank].map(Original::of);
        let run = |paths: Vec<PathBuf>, mode, range: Option<&str>, folder: &str| {
            let request = extract_request(paths, mode, range, location(&root, folder));
            tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), request))
        };
        let read = |path: &PathBuf| std::fs::read_to_string(path).unwrap();

        let text = run(vec![mixed.clone(), plain.clone(), scanned.clone()], ExtractMode::Text, None, "text");
        assert_eq!(text.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), vec![mixed.clone(), plain.clone(), scanned.clone()]);
        for outcome in &text[..2] {
            assert_eq!(outcome.output_paths().len(), 1, "{outcome:?}");
            let body = read(&outcome.output_paths()[0]);
            assert!(body.contains("Toolbox page 1") && body.contains("Toolbox page 2"), "{body}");
        }
        let OutcomeState::Skipped { reason } = &text[2].state else { panic!("a PDF without a text layer is handed to OCR: {:?}", text[2]) };
        assert_eq!(reason.code, SkipCode::NeedsOcr);
        assert_eq!(reason.message, NEEDS_OCR_MESSAGE);
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-ocr".into() }));
        assert!(text[2].output_paths().is_empty());
        assert_eq!(files_in(&root.join("text")), vec!["mixed-text.txt", "plain-text.txt"]);

        let images = run(vec![mixed.clone(), scanned.clone(), plain.clone()], ExtractMode::Images, None, "images");
        assert_eq!(images.len(), 3);
        assert_eq!(images[0].output_paths(), [root.join("images").join("mixed-images")]);
        assert_eq!(images[0].detail, "Saved 1 image.");
        assert_eq!(images[1].output_paths(), [root.join("images").join("scanned-images")]);
        assert_eq!(std::fs::read(images[0].output_paths()[0].join("page-1-image-1.jpg")).unwrap()[..2], [0xFF, 0xD8]);
        assert!(matches!(&images[2].state, OutcomeState::Skipped { reason } if reason.code == SkipCode::NoEffectiveChange && reason.message == NO_EMBEDDED_IMAGES), "{:?}", images[2]);
        assert_eq!(files_in(&root.join("images")), vec!["mixed-images", "scanned-images"]);
        assert_eq!(files_in(&root.join("images").join("mixed-images")), vec!["page-1-image-1.jpg"]);

        let both = run(vec![mixed.clone(), scanned.clone(), plain.clone(), blank.clone()], ExtractMode::Both, None, "both");
        assert_eq!(both.len(), 4);
        let folder = root.join("both");
        assert!(matches!(both[0].state, OutcomeState::Succeeded { .. }));
        assert_eq!(both[0].output_paths(), [folder.join("mixed-text.txt"), folder.join("mixed-images")]);
        assert_eq!(both[0].detail, "Saved the text and 1 image.");
        assert!(matches!(both[1].state, OutcomeState::Succeeded { .. }), "an image-only PDF succeeds in Both: {:?}", both[1]);
        assert_eq!(both[1].output_paths(), [folder.join("scanned-images")]);
        assert_eq!(both[1].detail, format!("{BOTH_WITHOUT_TEXT} Saved 1 image."));
        assert!(matches!(both[2].state, OutcomeState::Succeeded { .. }));
        assert_eq!(both[2].output_paths(), [folder.join("plain-text.txt")]);
        assert_eq!(both[2].detail, BOTH_WITHOUT_IMAGES);
        match &both[3].state {
            OutcomeState::Skipped { reason } => assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NoEffectiveChange, NOTHING_TO_EXTRACT)),
            state => panic!("a PDF with neither part is skipped, got {state:?}"),
        }
        assert_eq!(files_in(&folder), vec!["mixed-images", "mixed-text.txt", "plain-text.txt", "scanned-images"]);

        let again = run(vec![mixed.clone()], ExtractMode::Both, None, "both");
        assert_eq!(again[0].output_paths(), [folder.join("mixed-text-1.txt"), folder.join("mixed-images-1")]);
        assert_eq!(files_in(&folder.join("mixed-images")), vec!["page-1-image-1.jpg"]);
        assert_eq!(files_in(&folder.join("mixed-images-1")), vec!["page-1-image-1.jpg"]);
        assert_eq!(read(&folder.join("mixed-text.txt")), read(&folder.join("mixed-text-1.txt")));

        // One range applies to every PDF; "2-" runs to the end of the document.
        let ranged = run(vec![mixed.clone(), plain.clone()], ExtractMode::Both, Some("2-"), "ranged");
        assert_eq!(ranged[0].output_paths(), [root.join("ranged").join("mixed-text.txt")]);
        assert_eq!(ranged[0].detail, BOTH_WITHOUT_IMAGES);
        let body = read(&ranged[0].output_paths()[0]);
        assert!(body.contains("Toolbox page 2") && !body.contains("Toolbox page 1"), "{body}");
        assert_eq!(ranged[1].output_paths().len(), 1);
        let backwards = run(vec![mixed.clone()], ExtractMode::Text, Some("2-1"), "backwards");
        assert_eq!(backwards[0].error().map(|error| error.message.as_str()), Some("\"2-1\" runs backwards. Put the lower page first, for example 1-2."));
        assert!(files_in(&root.join("backwards")).is_empty());

        let mut small = extract_request(vec![mixed.clone()], ExtractMode::Both, None, location(&root, "small"));
        small.min_image_size = Some(5);
        let small = tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), small));
        assert_eq!(small[0].output_paths(), [root.join("small").join("mixed-text.txt")]);
        assert_eq!(small[0].detail, "The 1 image is smaller than the minimum size, so only the text file was saved.");

        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn extract_from_pdf_saves_where_the_location_says_and_reads_signed_pdfs_without_a_warning() {
        if !pdftotext_available() { return; }
        use crate::kit::contracts::OutcomeState;
        let root = sandbox("extract-from-pdf-location");
        let _ = std::fs::remove_dir_all(&root);
        let originals_folder = root.join("originals");
        let chosen = root.join("chosen");
        std::fs::create_dir_all(&originals_folder).unwrap();
        std::fs::create_dir_all(&chosen).unwrap();
        let signed = originals_folder.join("signed.pdf");
        let certified = originals_folder.join("certified.pdf");
        for path in [&signed, &certified] { make_extract_pdf(path, &[(true, true)]); }
        let mut document = lopdf::Document::load(&signed).unwrap();
        crate::kit::pdf::tests::sign(&mut document);
        document.save(&signed).unwrap();
        assert!(crate::kit::pdf::has_signed_signature_field(&lopdf::Document::load(&signed).unwrap()));
        let mut document = lopdf::Document::load(&certified).unwrap();
        let signature = document.add_object(lopdf::dictionary! { "Type" => "Sig" });
        document.catalog_mut().unwrap().set("Perms", lopdf::dictionary! { "DocMDP" => signature });
        document.save(&certified).unwrap();
        let paths = vec![signed.clone(), certified.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let run = |mode, output_location| tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), extract_request(paths.clone(), mode, None, output_location)));
        // Extraction only reads the PDF, so a signed one succeeds like any other with no "signature removed" warning.
        let outputs = |outcomes: Vec<JobOutcome>| outcomes.into_iter().map(|outcome| {
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{outcome:?}");
            assert!(outcome.warnings.is_empty(), "reading a signed PDF gives no warning: {outcome:?}");
            outcome.output_paths().to_vec()
        }).collect::<Vec<_>>();
        let in_folder = |folder: &PathBuf, per_pdf: [&[&str]; 2]| per_pdf.map(|names| names.iter().map(|name| folder.join(name)).collect::<Vec<_>>()).to_vec();

        assert_eq!(outputs(run(ExtractMode::Both, OutputLocation::AlongsideInput)), in_folder(&originals_folder, [&["signed-text.txt", "signed-images"], &["certified-text.txt", "certified-images"]]));
        assert_eq!(files_in(&originals_folder), ["certified-images", "certified-text.txt", "certified.pdf", "signed-images", "signed-text.txt", "signed.pdf"]);

        let chosen_location = || OutputLocation::CustomFolder(chosen.clone());
        assert_eq!(outputs(run(ExtractMode::Text, chosen_location())), in_folder(&chosen, [&["signed-text.txt"], &["certified-text.txt"]]));
        assert_eq!(outputs(run(ExtractMode::Images, chosen_location())), in_folder(&chosen, [&["signed-images"], &["certified-images"]]));
        assert_eq!(files_in(&chosen.join("signed-images")), ["page-1-image-1.jpg"]);

        assert_eq!(outputs(run(ExtractMode::Both, chosen_location())), in_folder(&chosen, [&["signed-text-1.txt", "signed-images-1"], &["certified-text-1.txt", "certified-images-1"]]));
        std::fs::write(chosen.join("signed-text-2.txt"), "keep").unwrap();
        std::fs::write(chosen.join("signed-images-2"), "keep").unwrap();
        assert_eq!(outputs(run(ExtractMode::Both, chosen_location())), in_folder(&chosen, [&["signed-text-3.txt", "signed-images-3"], &["certified-text-2.txt", "certified-images-2"]]));
        for name in ["signed-text-2.txt", "signed-images-2"] { assert_eq!(std::fs::read_to_string(chosen.join(name)).unwrap(), "keep"); }
        for folder in ["signed-images", "signed-images-1", "signed-images-3"] { assert_eq!(files_in(&chosen.join(folder)), ["page-1-image-1.jpg"], "{folder}"); }
        assert_eq!(std::fs::read_to_string(chosen.join("signed-text.txt")).unwrap(), std::fs::read_to_string(chosen.join("signed-text-3.txt")).unwrap());
        assert_eq!(files_in(&originals_folder).len(), 6, "a chosen folder leaves the originals' folder alone");

        for (path, original) in paths.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), original, "{} was modified", path.display()); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn extract_from_pdf_clamps_one_range_to_each_pdf_and_skips_what_has_nothing_to_extract() {
        if !pdftotext_available() { return; }
        use crate::kit::contracts::{OutcomePointer, OutcomeState, SkipCode, WarningKind};
        use crate::kit::pdf::remaining::{NEEDS_OCR_MESSAGE, NOTHING_TO_EXTRACT, NO_EMBEDDED_IMAGES};
        let root = sandbox("extract-from-pdf-skips");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let short = root.join("short.pdf");
        let middle = root.join("middle.pdf");
        let long = root.join("long.pdf");
        let partial = root.join("partial.pdf");
        let scanned = root.join("scanned.pdf");
        let blank = root.join("blank.pdf");
        make_extract_pdf(&short, &[(true, false)]);
        make_extract_pdf(&middle, &[(true, false); 3]);
        make_extract_pdf(&long, &[(true, false); 6]);
        make_extract_pdf(&partial, &[(true, false), (false, true), (false, false), (true, false)]);
        make_extract_pdf(&scanned, &[(false, true), (false, true)]);
        make_extract_pdf(&blank, &[(false, false)]);
        let originals = [&short, &middle, &long, &partial, &scanned, &blank].map(Original::of);
        let run = |paths: Vec<PathBuf>, mode, range: Option<&str>, folder: &str| {
            let request = extract_request(paths, mode, range, location(&root, folder));
            tauri::async_runtime::block_on(extract_from_pdf(RunEvents::silent(), request))
        };
        let pages_in = |outcome: &JobOutcome| {
            let body = std::fs::read_to_string(&outcome.output_paths()[0]).unwrap();
            (1..=6).filter(|page| body.contains(&format!("Toolbox page {page}"))).collect::<Vec<_>>()
        };
        let skip_of = |outcome: &JobOutcome| match &outcome.state {
            OutcomeState::Skipped { reason } => reason.clone(),
            state => panic!("{} should be skipped, got {state:?}", outcome.input_path.display()),
        };

        let ranged = run(vec![short.clone(), middle.clone(), long.clone()], ExtractMode::Text, Some("2-4, 6-"), "ranged");
        let reason = skip_of(&ranged[0]);
        assert_eq!((reason.code, reason.message.as_str(), &reason.pointer), (SkipCode::RangeEmptyAfterClamping, "No pages in 2-4, 6- are in this PDF, which has 1 page.", &None));
        assert!(ranged[0].output_paths().is_empty());
        assert_eq!(pages_in(&ranged[1]), [2, 3]);
        assert_eq!(pages_in(&ranged[2]), [2, 3, 4, 6]);
        assert!(ranged[1].warnings.is_empty() && ranged[2].warnings.is_empty());
        assert_eq!(files_in(&root.join("ranged")), vec!["long-text.txt", "middle-text.txt"]);
        let past_the_end = run(vec![middle.clone()], ExtractMode::Both, Some("7-9"), "past-the-end");
        assert_eq!(skip_of(&past_the_end[0]).message, "No pages in 7-9 are in this PDF, which has 3 pages.");
        assert!(files_in(&root.join("past-the-end")).is_empty());

        let images = run(vec![middle.clone()], ExtractMode::Images, None, "no-images");
        assert_eq!(skip_of(&images[0]).message, NO_EMBEDDED_IMAGES);
        let text = run(vec![scanned.clone()], ExtractMode::Text, None, "scanned");
        let reason = skip_of(&text[0]);
        assert_eq!((reason.code, reason.message.as_str()), (SkipCode::NeedsOcr, NEEDS_OCR_MESSAGE));
        assert_eq!(reason.pointer, Some(OutcomePointer::Tool { tool_id: "pdf-ocr".into() }));
        let neither = run(vec![blank.clone()], ExtractMode::Both, None, "neither");
        assert_eq!(skip_of(&neither[0]).message, NOTHING_TO_EXTRACT);
        for folder in ["no-images", "scanned", "neither"] { assert!(files_in(&root.join(folder)).is_empty(), "{folder} should stay empty"); }

        for mode in [ExtractMode::Text, ExtractMode::Both] {
            let folder = if mode == ExtractMode::Text { "partial-text" } else { "partial-both" };
            let outcome = &run(vec![partial.clone()], mode, None, folder)[0];
            assert!(matches!(outcome.state, OutcomeState::Succeeded { .. }), "{outcome:?}");
            assert_eq!(pages_in(outcome), [1, 4]);
            assert_eq!(outcome.warnings.iter().map(|warning| (&warning.kind, warning.message.as_str())).collect::<Vec<_>>(), [(&WarningKind::PagesWithoutText { pages: vec![2, 3] }, "Pages 2-3 have no selectable text. OCR can read them.")]);
        }
        let selected = &run(vec![partial.clone()], ExtractMode::Text, Some("1-2"), "partial-selected")[0];
        assert_eq!(selected.warnings.iter().map(|warning| warning.message.as_str()).collect::<Vec<_>>(), ["Page 2 has no selectable text. OCR can read it."]);
        assert_eq!(files_in(&root.join("partial-selected")), vec!["partial-text.txt"]);

        for original in &originals { original.assert_untouched(); }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn split_pdf_every_n_requests_from_the_view_write_page_named_parts_or_reject_invalid_n() {
        let root = sandbox("split-every-n");
        let pdf = root.join("statement.pdf");
        make_pdf(&pdf, 5);
        let original = std::fs::read(&pdf).unwrap();
        let request = |pages: serde_json::Value, folder: &PathBuf| serde_json::from_value::<SplitPdfRequest>(serde_json::json!({
            "paths": [pdf],
            "mode": { "kind": "everyN", "pages": pages },
            "outputLocation": { "customFolder": folder },
        })).unwrap();
        let page_texts = |path: &PathBuf| {
            let document = lopdf::Document::load(path).unwrap();
            document.get_pages().values().map(|page| String::from_utf8_lossy(&document.get_page_content(*page)).into_owned()).collect::<Vec<_>>()
        };
        let names = |outcomes: &[JobOutcome]| outcomes[0].output_paths().iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();

        for (pages, folder) in [(serde_json::json!(0), "zero"), (serde_json::json!(null), "missing"), (serde_json::json!(-1), "negative")] {
            let folder = root.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let rejected = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), request(pages.clone(), &folder)));
            assert_eq!(rejected.len(), 1);
            assert!(matches!(rejected[0].error().map(|error| &error.kind), Some(crate::kit::contracts::ErrorKind::InvalidInput)), "{pages}: {:?}", rejected[0].error());
            assert!(rejected[0].output_paths().is_empty(), "{pages}");
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "{pages} wrote an output");
        }

        let folder = root.join("every-two");
        std::fs::create_dir_all(&folder).unwrap();
        let split = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), request(serde_json::json!(2), &folder)));
        assert!(split[0].error().is_none(), "split failed: {:?}", split[0].error());
        assert_eq!(names(&split), ["statement-pages-1-2.pdf", "statement-pages-3-4.pdf", "statement-page-5.pdf"]);
        let contents = split[0].output_paths().iter().map(page_texts).collect::<Vec<_>>();
        for (part, pages) in contents.iter().zip([vec![1, 2], vec![3, 4], vec![5]]) {
            assert_eq!(part.len(), pages.len());
            for (text, page) in part.iter().zip(pages) {
                assert!(text.contains(&format!("(Toolbox page {page})")), "expected page {page}: {text}");
            }
        }

        let again = tauri::async_runtime::block_on(split_pdf(RunEvents::silent(), request(serde_json::json!(1), &folder)));
        assert!(again[0].error().is_none(), "split failed: {:?}", again[0].error());
        assert_eq!(names(&again), ["statement-page-1.pdf", "statement-page-2.pdf", "statement-page-3.pdf", "statement-page-4.pdf", "statement-page-5-1.pdf"]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 8);
        assert_eq!(std::fs::read(&pdf).unwrap(), original, "split modified the original PDF");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn collision_safe_outputs_preserve_existing_files() {
        let root = sandbox("collision");
        let image = root.join("image.png");
        write_png(&image, 32, 12);
        let original = std::fs::read(&image).unwrap();
        let existing = root.join("image-converted.jpg");
        std::fs::write(&existing, b"existing output").unwrap();

        let outcomes = tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: vec![image.clone()],
            format: "jpg".to_string(),
            tiff_compression: None,
            output_location: OutputLocation::AlongsideInput,
        }));

        assert!(outcomes[0].error().is_none(), "{}", outcomes[0].error().cloned().unwrap_or_default());
        assert_ne!(outcomes[0].output_paths()[0], existing);
        assert_eq!(std::fs::read(&existing).unwrap(), b"existing output");
        assert_eq!(std::fs::read(&image).unwrap(), original);
        cleanup(&outcomes[0].output_paths());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scene_export_alongside_input_writes_reordered_output_and_keeps_the_original() {
        let root = sandbox("scene-alongside");
        let input = root.join("sample.pdf");
        make_pdf(&input, 3);
        let original = std::fs::read(&input).unwrap();
        let pages = [2, 0, 1].map(|index| serde_json::json!({ "sourceIndex": index, "width": 612, "height": 792, "rotation": 0, "crop": null, "objects": [] }));
        let scene = serde_json::from_value::<scene::PdfScene>(serde_json::json!({ "pages": pages })).unwrap();
        let outputs = assert_success("scene alongside", run_export_pdf_scene(RunEvents::silent(), scene::ExportRequest { paths: vec![input.clone()], scene, output_location: OutputLocation::AlongsideInput, output_path: None, sections: Default::default() }, no_packs()));
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].parent(), Some(root.as_path()));
        assert!(outputs[0].exists(), "scene output must exist on disk");
        let document = lopdf::Document::load(&outputs[0]).unwrap();
        let labels = document.get_pages().values().map(|page| String::from_utf8_lossy(&document.get_page_content(*page)).into_owned()).collect::<Vec<_>>();
        for (content, number) in labels.iter().zip([3, 1, 2]) { assert!(content.contains(&format!("(Toolbox page {number})")), "{content}"); }
        assert_eq!(labels.len(), 3);
        assert_eq!(std::fs::read(&input).unwrap(), original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn custom_folder_numbers_same_stem_inputs_from_different_folders() {
        let root = sandbox("custom-folder-numbering");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let first = root.join("a/photo.png");
        let second = root.join("b/photo.png");
        write_png(&first, 32, 1);
        write_png(&second, 32, 2);
        let output_location = location(&root, "results");

        let outcomes = rotate_stack(vec![first.clone(), second.clone()], output_location);

        let mut outputs = outcomes.iter().flat_map(|outcome| {
            assert!(outcome.error().is_none(), "{}", outcome.error().cloned().unwrap_or_default());
            outcome.output_paths().to_vec()
        }).collect::<Vec<_>>();
        outputs.sort();
        assert_eq!(outputs, vec![root.join("results/photo-rotated-1.png"), root.join("results/photo-rotated.png")]);
        assert!(outputs.iter().all(|output| output.is_file()));
        assert!(!root.join("a/photo-rotated.png").exists() && !root.join("b/photo-rotated.png").exists());
    }

    #[cfg(unix)]
    #[test]
    fn read_only_alongside_folder_fails_only_that_file() {
        if !crate::kit::common::read_only::is_enforced() {
            return;
        }
        use crate::kit::common::batch_runner::READ_ONLY_OUTPUT_MESSAGE;
        use crate::kit::contracts::{ErrorKind, OutcomePointer};
        use std::os::unix::fs::PermissionsExt;
        let root = sandbox("read-only-alongside");
        let locked = root.join("locked");
        let open = root.join("open");
        for folder in [&locked, &open] {
            if folder.exists() { std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap(); }
            let _ = std::fs::remove_dir_all(folder);
            std::fs::create_dir_all(folder).unwrap();
        }
        let blocked = locked.join("scan.png");
        let writable = open.join("scan.png");
        write_png(&blocked, 32, 3);
        write_png(&writable, 32, 4);
        let original = std::fs::read(&blocked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();

        let outcomes = rotate_stack(vec![blocked.clone(), writable.clone()], OutputLocation::AlongsideInput);
        let listing = std::fs::read_dir(&locked).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let error = outcomes[0].error().expect("the read-only folder must fail");
        assert_eq!(error.kind, ErrorKind::Processing);
        assert_eq!(error.message, READ_ONLY_OUTPUT_MESSAGE);
        assert_eq!(error.pointer, Some(OutcomePointer::OutputFolder));
        assert!(outcomes[0].output_paths().is_empty());
        assert!(outcomes[1].error().is_none(), "{}", outcomes[1].error().cloned().unwrap_or_default());
        assert_eq!(outcomes[1].output_paths(), [open.join("scan-rotated.png")]);
        assert_eq!(std::fs::read(&blocked).unwrap(), original, "originals stay untouched");
        assert_eq!(listing, vec![std::ffi::OsString::from("scan.png")], "nothing is left in the read-only folder");
    }

    fn write_tiff(path: &PathBuf, pages: &[image::DynamicImage]) {
        use tiff::encoder::colortype::{Gray8, RGB16, RGB8, RGBA8};
        let mut encoder = tiff::encoder::TiffEncoder::new(std::fs::File::create(path).unwrap()).unwrap();
        for page in pages {
            let (width, height) = (page.width(), page.height());
            match page {
                image::DynamicImage::ImageLuma8(page) => encoder.write_image::<Gray8>(width, height, page.as_raw()),
                image::DynamicImage::ImageRgb8(page) => encoder.write_image::<RGB8>(width, height, page.as_raw()),
                image::DynamicImage::ImageRgba8(page) => encoder.write_image::<RGBA8>(width, height, page.as_raw()),
                image::DynamicImage::ImageRgb16(page) => encoder.write_image::<RGB16>(width, height, page.as_raw()),
                page => panic!("no TIFF fixture writer for {:?}", page.color()),
            }
            .unwrap();
        }
    }

    fn tiff_pages(path: &PathBuf) -> Vec<(tiff::ColorType, (u32, u32), Vec<u8>)> {
        let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut pages = Vec::new();
        loop {
            let tiff::decoder::DecodingResult::U8(data) = decoder.read_image().unwrap() else { panic!("expected 8-bit TIFF page") };
            pages.push((decoder.colortype().unwrap(), decoder.dimensions().unwrap(), data));
            if !decoder.more_images() { return pages; }
            decoder.next_image().unwrap();
        }
    }

    fn warning_codes(outcome: &JobOutcome) -> Vec<WarningKind> {
        outcome.warnings.iter().map(|warning| warning.kind.clone()).collect()
    }

    fn webp_is_lossless(bytes: &[u8]) -> bool {
        assert_eq!((&bytes[..4], &bytes[8..12]), (&b"RIFF"[..], &b"WEBP"[..]), "output is a WebP container");
        let lossless = bytes.windows(4).any(|chunk| chunk == b"VP8L");
        let lossy = bytes.windows(4).any(|chunk| chunk == b"VP8 ");
        assert_ne!(lossless, lossy, "a WebP holds exactly one kind of bitstream");
        lossless
    }

    fn translucent_badge() -> image::RgbaImage {
        image::RgbaImage::from_fn(40, 30, |x, y| {
            let alpha = if x < 10 { 0 } else if x < 20 { 128 } else { 255 };
            Rgba([x as u8 * 6, y as u8 * 8, 200, alpha])
        })
    }

    #[test]
    fn convert_keeps_alpha_for_png_webp_and_heic_and_flattens_it_onto_white_for_jpeg() {
        let root = sandbox("convert-alpha");
        let badge = translucent_badge();
        let png = root.join("logo.png");
        badge.save(&png).unwrap();
        let webp = root.join("sticker.webp");
        std::fs::write(&webp, webpx::Encoder::new_rgba(badge.as_raw(), 40, 30).lossless(true).exact(true).encode(webpx::Unstoppable).unwrap()).unwrap();
        let originals = [std::fs::read(&png).unwrap(), std::fs::read(&webp).unwrap()];

        let to_png = convert_batch(&[webp.clone()], "png", location(&root, "png"));
        assert!(warning_codes(&to_png[0]).is_empty());
        assert_eq!(image::open(&to_png[0].output_paths()[0]).unwrap().to_rgba8(), badge, "PNG keeps every alpha value");

        let to_webp = convert_batch(&[png.clone()], "webp", location(&root, "webp"));
        assert!(warning_codes(&to_webp[0]).is_empty());
        let webp_bytes = std::fs::read(&to_webp[0].output_paths()[0]).unwrap();
        assert_eq!(image::load_from_memory(&webp_bytes).unwrap().to_rgba8(), badge, "WebP keeps every alpha value");

        let to_heic = convert_batch(&[png.clone()], "heic", location(&root, "heic"));
        assert!(to_heic[0].error().is_none(), "{}", to_heic[0].error().cloned().unwrap_or_default());
        assert!(warning_codes(&to_heic[0]).is_empty());
        let heic = heif::decode(&std::fs::read(&to_heic[0].output_paths()[0]).unwrap()).unwrap();
        assert!(heic.color().has_alpha(), "HEIC keeps an alpha plane");
        let heic = heic.to_rgba8();
        assert!(heic.get_pixel(2, 15).0[3] < 16 && heic.get_pixel(35, 15).0[3] > 240, "HEIC keeps transparent and opaque areas apart");

        for source in [&png, &webp] {
            let to_jpeg = convert_batch(&[source.clone()], "jpg", location(&root, &format!("jpg-{}", source.extension().unwrap().to_string_lossy())));
            assert!(to_jpeg[0].error().is_none(), "{}", to_jpeg[0].error().cloned().unwrap_or_default());
            assert_eq!(to_jpeg[0].warnings, [crate::kit::contracts::OutcomeWarning { kind: WarningKind::TransparencyFlattened, message: "Transparent areas were flattened onto white, because JPEG has none.".into() }]);
            let flattened = image::DynamicImage::ImageRgb8(crate::kit::images::flatten_onto_white(&image::DynamicImage::ImageRgba8(badge.clone())));
            assert_eq!(std::fs::read(&to_jpeg[0].output_paths()[0]).unwrap(), crate::kit::images::encode(&flattened, crate::kit::images::OutputFormat::Jpeg, 90).unwrap(), "JPEG is the source over white at quality 90");
            let jpeg = image::open(&to_jpeg[0].output_paths()[0]).unwrap().to_rgb8();
            assert!(jpeg.get_pixel(2, 15).0.iter().all(|channel| *channel > 240), "fully transparent pixels become white");
        }

        let opaque = root.join("opaque.png");
        write_png(&opaque, 32, 9);
        let plain = convert_batch(&[opaque], "jpg", location(&root, "opaque"));
        assert!(plain[0].error().is_none() && plain[0].warnings.is_empty(), "an opaque source has nothing to flatten");
        assert_eq!([std::fs::read(&png).unwrap(), std::fs::read(&webp).unwrap()], originals, "originals stay untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_writes_lossless_webp_from_png_and_quality_90_webp_from_jpeg_and_heic() {
        let root = sandbox("convert-webp-rules");
        let sources = convert_sources(&root);
        let from_png = convert_batch(&[sources[0].clone()], "webp", location(&root, "png"));
        let bytes = std::fs::read(&from_png[0].output_paths()[0]).unwrap();
        assert!(webp_is_lossless(&bytes), "PNG becomes lossless WebP");
        assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgba8(), image::open(&sources[0]).unwrap().to_rgba8(), "lossless WebP has identical pixels");

        for (source, picture) in [(&sources[1], image::open(&sources[1]).unwrap()), (&sources[3], heif::decode(&std::fs::read(&sources[3]).unwrap()).unwrap())] {
            let outcome = convert_batch(&[source.clone()], "webp", location(&root, &source.extension().unwrap().to_string_lossy()));
            let bytes = std::fs::read(&outcome[0].output_paths()[0]).unwrap();
            assert!(!webp_is_lossless(&bytes), "{} becomes lossy WebP", source.display());
            assert_eq!(bytes, crate::kit::images::encode(&picture, crate::kit::images::OutputFormat::WebP, 90).unwrap(), "{} is encoded at quality 90", source.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    // EXIF orientation 6 (rotate 90 degrees clockwise), as a little-endian TIFF block.
    fn exif_rotated_90() -> Vec<u8> {
        let mut exif = b"II*\0".to_vec();
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        exif.extend_from_slice(&0u32.to_le_bytes());
        exif
    }

    #[test]
    fn convert_bakes_orientation_into_the_pixels_once() {
        use image::ImageDecoder;
        let root = sandbox("convert-orientation");
        let sideways = image::RgbImage::from_fn(48, 24, |x, y| if x < 24 { image::Rgb([220, 30, 30]) } else if y < 12 { image::Rgb([30, 200, 30]) } else { image::Rgb([30, 30, 220]) });
        let source = root.join("portrait.jpg");
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
        image::ImageEncoder::set_exif_metadata(&mut encoder, exif_rotated_90()).unwrap();
        image::ImageEncoder::write_image(encoder, sideways.as_raw(), 48, 24, image::ExtendedColorType::Rgb8).unwrap();
        std::fs::write(&source, &bytes).unwrap();
        let mut upright = image::open(&source).unwrap();
        assert_eq!((upright.width(), upright.height()), (48, 24), "the fixture stores its pixels sideways");
        upright.apply_orientation(image::metadata::Orientation::Rotate90);

        let png = convert_batch(&[source.clone()], "png", location(&root, "png"));
        let converted = image::open(&png[0].output_paths()[0]).unwrap();
        assert_eq!((converted.width(), converted.height()), (24, 48), "the output is upright");
        assert_eq!(converted.to_rgb8(), upright.to_rgb8(), "the pixels are rotated exactly once");

        for format in ["webp", "heic"] {
            let outcome = convert_batch(&[source.clone()], format, location(&root, format));
            let bytes = std::fs::read(&outcome[0].output_paths()[0]).unwrap();
            assert_eq!(decoded_as(&bytes, format), (24, 48), "{format} is upright");
        }
        let again = convert_batch(&[png[0].output_paths()[0].clone()], "jpg", location(&root, "jpg"));
        let reader = image::ImageReader::open(&again[0].output_paths()[0]).unwrap().with_guessed_format().unwrap();
        let mut decoder = reader.into_decoder().unwrap();
        assert_eq!(decoder.orientation().unwrap(), image::metadata::Orientation::NoTransforms, "no orientation tag is left to rotate it again");
        assert_eq!(decoder.dimensions(), (24, 48));
        assert_eq!(std::fs::read(&source).unwrap(), bytes, "the original keeps its tag and pixels");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_warns_when_a_deep_source_is_reduced_to_8_bits() {
        let root = sandbox("convert-deep");
        let deep = root.join("scan.png");
        image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(24, 16, |x, y| image::Rgb([(x * 2731) as u16, (y * 4093) as u16, 1000u16]))).save(&deep).unwrap();
        let shallow = root.join("shot.png");
        write_png(&shallow, 24, 3);
        let outcomes = convert_batch(&[deep.clone(), shallow], "jpg", location(&root, "out"));
        assert_eq!(outcomes[0].warnings, [crate::kit::contracts::OutcomeWarning { kind: WarningKind::PrecisionReduced, message: "Reduced from 16-bit to 8-bit sRGB.".into() }]);
        assert!(outcomes[1].error().is_none() && outcomes[1].warnings.is_empty(), "an 8-bit source has no precision to lose");
        let _ = std::fs::remove_dir_all(root);
    }

    fn convert_to_tiff(paths: &[PathBuf], compression: Option<crate::kit::contracts::TiffCompression>, output_location: OutputLocation) -> Vec<JobOutcome> {
        tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: paths.to_vec(), format: "tiff".into(), tiff_compression: compression, output_location,
        }))
    }

    fn tiff_tag(path: &PathBuf, tag: tiff::tags::Tag) -> Option<u32> {
        let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
        decoder.find_tag(tag).unwrap().map(|value| value.into_u32().unwrap())
    }

    fn tiff_color(path: &PathBuf) -> tiff::ColorType {
        tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap().colortype().unwrap()
    }

    #[test]
    fn convert_to_tiff_writes_the_requested_lossless_compression() {
        use crate::kit::contracts::TiffCompression;
        let root = sandbox("convert-tiff-compression");
        let source = convert_sources(&root).remove(0);
        let original = std::fs::read(&source).unwrap();
        // TIFF Compression tag values: 1 none, 5 LZW, 8 Deflate.
        for (name, compression, tag) in [("default", None, 5), ("lzw", Some(TiffCompression::Lzw), 5), ("none", Some(TiffCompression::None), 1), ("deflate", Some(TiffCompression::Deflate), 8)] {
            let outcomes = convert_to_tiff(&[source.clone()], compression, location(&root, name));
            assert!(outcomes[0].error().is_none(), "{name}: {}", outcomes[0].error().cloned().unwrap_or_default());
            assert!(outcomes[0].warnings.is_empty(), "{name} loses nothing");
            let output = &outcomes[0].output_paths()[0];
            assert_eq!(*output, root.join(name).join("a-converted.tiff"));
            assert_eq!(tiff_tag(output, tiff::tags::Tag::Compression), Some(tag), "{name} uses compression {tag}");
            assert_eq!(tiff_color(output), tiff::ColorType::RGB(8), "an 8-bit source gives 8-bit TIFF");
            assert_eq!(decoded_as(&std::fs::read(output).unwrap(), "tiff"), (64, 48));
            assert_eq!(image::open(output).unwrap(), image::open(&source).unwrap(), "{name} keeps every pixel");
        }
        let again = convert_to_tiff(&[source.clone()], None, location(&root, "lzw"));
        assert_eq!(again[0].output_paths(), [root.join("lzw").join("a-converted-1.tiff")], "an existing output is never overwritten");
        assert_eq!(std::fs::read(&source).unwrap(), original, "the original stays untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_to_tiff_keeps_16_bit_sources_at_16_bits_and_keeps_alpha() {
        let root = sandbox("convert-tiff-depth");
        let rgb16 = image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(24, 16, |x, y| image::Rgb([(x * 2731) as u16, (y * 4093) as u16, 1001u16])));
        let rgba16 = image::DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(24, 16, |x, y| image::Rgba([(x * 2731) as u16, 513u16, (y * 4093) as u16, (x * 2849) as u16])));
        let badge = image::DynamicImage::ImageRgba8(translucent_badge());
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(20, 10, |x, y| image::Luma([(x * 12 + y) as u8])));
        let cases = [
            ("scan.png", &rgb16, tiff::ColorType::RGB(16), false),
            ("matte.png", &rgba16, tiff::ColorType::RGBA(16), true),
            ("logo.png", &badge, tiff::ColorType::RGBA(8), true),
            ("sketch.png", &gray, tiff::ColorType::Gray(8), false),
        ];
        let paths: Vec<PathBuf> = cases.iter().map(|(name, picture, _, _)| { let path = root.join(name); picture.save(&path).unwrap(); path }).collect();
        let originals: Vec<Vec<u8>> = paths.iter().map(|path| std::fs::read(path).unwrap()).collect();
        let outcomes = convert_to_tiff(&paths, Some(crate::kit::contracts::TiffCompression::Deflate), location(&root, "out"));
        for ((name, picture, color, alpha), outcome) in cases.iter().zip(&outcomes) {
            assert!(outcome.error().is_none(), "{name}: {}", outcome.error().cloned().unwrap_or_default());
            assert!(outcome.warnings.is_empty(), "{name} keeps its depth and alpha, so nothing is reported");
            let output = &outcome.output_paths()[0];
            assert_eq!(tiff_color(output), *color, "{name} is written as {color:?}");
            assert_eq!(tiff_tag(output, tiff::tags::Tag::ExtraSamples), alpha.then_some(2), "{name} marks alpha as unassociated only when it has alpha");
            assert_eq!(image::open(output).unwrap(), **picture, "{name} decodes to the exact source pixels");
        }
        let rgba = image::open(&outcomes[2].output_paths()[0]).unwrap().to_rgba8();
        assert_eq!((rgba.get_pixel(2, 15).0[3], rgba.get_pixel(15, 15).0[3], rgba.get_pixel(35, 15).0[3]), (0, 128, 255), "transparent, translucent and opaque areas are kept");
        for (path, original) in paths.iter().zip(&originals) {
            assert_eq!(&std::fs::read(path).unwrap(), original, "{} stays untouched", path.display());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_rejects_tiff_compression_for_a_non_tiff_target() {
        let root = sandbox("convert-tiff-compression-misuse");
        let source = convert_sources(&root).remove(0);
        let outcomes = tauri::async_runtime::block_on(convert_images(RunEvents::silent(), ConvertImagesRequest {
            paths: vec![source.clone()], format: "png".into(), tiff_compression: Some(crate::kit::contracts::TiffCompression::Lzw), output_location: location(&root, "out"),
        }));
        let error = outcomes[0].error().expect("compression with a PNG target is refused");
        assert!(matches!(error.kind, ErrorKind::InvalidInput));
        assert_eq!(error.message, "TIFF compression applies only to a TIFF target.");
        assert!(!root.join("out").exists() || std::fs::read_dir(root.join("out")).unwrap().count() == 0, "nothing is written");
        let request: ConvertImagesRequest = serde_json::from_value(serde_json::json!({ "paths": [], "format": "tiff", "tiffCompression": "deflate", "outputLocation": "alongsideInput" })).unwrap();
        assert_eq!(request.tiff_compression, Some(crate::kit::contracts::TiffCompression::Deflate), "the UI sends lowercase compression names");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_fails_an_animated_gif_alone_with_a_pointer_to_extract_gif_frames() {
        let root = sandbox("convert-gif");
        let gif = root.join("party-invite.gif");
        let frames = (0..2).map(|value| image::Frame::from_parts(image::RgbaImage::from_pixel(8, 8, Rgba([value * 100, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(100, 1))).collect::<Vec<_>>();
        image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap()).encode_frames(frames).unwrap();
        let original = std::fs::read(&gif).unwrap();
        let png = root.join("logo.png");
        write_png(&png, 16, 5);
        let outcomes = convert_batch(&[png.clone(), gif.clone()], "jpg", location(&root, "out"));
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes[0].error().is_none(), "the PNG still converts");
        let error = outcomes[1].error().expect("the GIF fails");
        assert_eq!(outcomes[1].input_path, gif);
        assert!(matches!(error.kind, ErrorKind::InvalidInput));
        assert_eq!(error.message, "Converting a GIF would drop its animation. Extract GIF Frames saves every frame.");
        assert_eq!(error.pointer, Some(crate::kit::contracts::OutcomePointer::Tool { tool_id: "gif-extract".into() }));
        assert!(outcomes[1].output_paths().is_empty());
        let written: Vec<_> = std::fs::read_dir(root.join("out")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(written, ["logo-converted.jpg"]);
        assert_eq!(std::fs::read(&gif).unwrap(), original, "the GIF stays untouched");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_writes_byte_identical_output_across_two_runs() {
        let root = sandbox("convert-deterministic");
        let mut sources = convert_sources(&root);
        let badge = root.join("badge.png");
        translucent_badge().save(&badge).unwrap();
        sources.push(badge);
        for format in ["jpg", "png", "webp", "heic", "tiff"] {
            let first = convert_batch(&sources, format, location(&root, &format!("{format}-first")));
            let second = convert_batch(&sources, format, location(&root, &format!("{format}-second")));
            for (one, two) in first.iter().zip(&second) {
                assert_eq!(one.output_paths().len(), two.output_paths().len());
                for (left, right) in one.output_paths().iter().zip(two.output_paths()) {
                    assert_eq!(left.file_name(), right.file_name());
                    assert_eq!(std::fs::read(left).unwrap(), std::fs::read(right).unwrap(), "{} is identical across runs", left.display());
                }
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn convert_keeps_png_pixels_exact_and_lossy_dimensions_for_every_source_family() {
        let root = sandbox("convert-source-families");
        let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(30, 20, |x, y| Rgba([x as u8 * 8, y as u8 * 12, (x ^ y) as u8, (x + y) as u8 * 4])));
        let rgb16 = image::DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(24, 16, |x, y| image::Rgb([(x * 2731) as u16, (y * 4093) as u16, ((x * y) * 97) as u16])));
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(17, 9, |x, y| image::Luma([(x * 15 ^ y * 7) as u8])));
        let photo = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(32, 24, |x, y| image::Rgb([x as u8 * 8, y as u8 * 10, 90])));
        let heic_bytes = crate::kit::images::encode(&photo, crate::kit::images::OutputFormat::Heic, 80).unwrap();
        let mut sources: Vec<(PathBuf, image::DynamicImage)> = Vec::new();
        for (name, image) in [("rgba.png", &rgba), ("deep.png", &rgb16), ("gray.png", &gray), ("photo.jpg", &photo), ("photo.webp", &rgba)] {
            let path = root.join(name);
            image.save(&path).unwrap();
            sources.push((path.clone(), image::open(&path).unwrap()));
        }
        for name in ["photo.heic", "photo.heif"] {
            let path = root.join(name);
            std::fs::write(&path, &heic_bytes).unwrap();
            sources.push((path, heif::decode(&heic_bytes).unwrap()));
        }
        let originals: Vec<Vec<u8>> = sources.iter().map(|(path, _)| std::fs::read(path).unwrap()).collect();

        for (index, (source, expected)) in sources.iter().enumerate() {
            let name = source.file_name().unwrap().to_string_lossy().to_string();
            let family = match source.extension().unwrap().to_str().unwrap() { "jpeg" => "jpg", "heif" => "heic", other => other };
            if family != "png" {
                let png = assert_success(&name, convert_images(RunEvents::silent(), ConvertImagesRequest {
                    paths: vec![source.clone()], format: "png".into(), tiff_compression: None, output_location: location(&root, &format!("png-{index}")),
                }));
                let converted = image::open(&png[0]).unwrap();
                assert_eq!(converted.color(), expected.color(), "{name} keeps its color type in PNG");
                assert_eq!(converted.as_bytes(), expected.as_bytes(), "{name} keeps its pixels in PNG");
            }
            for format in ["jpg", "webp", "heic"].into_iter().filter(|format| *format != family) {
                let output = assert_success(&name, convert_images(RunEvents::silent(), ConvertImagesRequest {
                    paths: vec![source.clone()], format: format.into(), tiff_compression: None, output_location: location(&root, &format!("{format}-{index}")),
                }));
                let bytes = std::fs::read(&output[0]).unwrap();
                let decoded = if format == "heic" { heif::decode(&bytes).unwrap() } else { image::load_from_memory(&bytes).unwrap() };
                assert_eq!((decoded.width(), decoded.height()), (expected.width(), expected.height()), "{name} as {format} keeps its size");
            }
        }
        for ((source, _), original) in sources.iter().zip(&originals) {
            assert_eq!(&std::fs::read(source).unwrap(), original, "{} stays untouched", source.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tiff_split_combine_and_selection_keep_every_page_byte_for_byte() {
        use crate::kit::images::tools::{TiffPageRef, TiffPreviewRequest};
        let root = sandbox("tiff-page-bytes");
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(3, 2, vec![1, 2, 3, 4, 5, 6]).unwrap());
        let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 2, (10..22).collect()).unwrap());
        let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(2, 1, vec![30, 31, 32, 0, 33, 34, 35, 128]).unwrap());
        let single = image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(1, 2, vec![40, 41, 42, 43, 44, 45]).unwrap());
        let multi = root.join("multi.tiff");
        write_tiff(&multi, &[gray.clone(), rgb.clone(), rgba.clone()]);
        let other = root.join("single.tif");
        write_tiff(&other, &[single.clone()]);
        let originals = [std::fs::read(&multi).unwrap(), std::fs::read(&other).unwrap()];
        let page = |image: &image::DynamicImage| {
            let color = match image.color() { image::ColorType::L8 => tiff::ColorType::Gray(8), image::ColorType::Rgb8 => tiff::ColorType::RGB(8), _ => tiff::ColorType::RGBA(8) };
            (color, (image.width(), image.height()), image.as_bytes().to_vec())
        };

        let split = assert_success("split", std::future::ready(run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: vec![multi.clone()], pages: None, output_location: location(&root, "split"), output_path: None, compression: Default::default() })));
        assert_eq!(split.iter().map(tiff_pages).collect::<Vec<_>>(), vec![vec![page(&gray)], vec![page(&rgb)], vec![page(&rgba)]]);

        let combined = assert_aggregate_success("combine", &[multi.clone(), other.clone()], run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![multi.clone(), other.clone()], pages: None, output_location: location(&root, "combine"), output_path: None, compression: Default::default(),
        }));
        assert_eq!(tiff_pages(&combined[0]), vec![page(&gray), page(&rgb), page(&rgba), page(&single)]);

        let selected = assert_aggregate_success("select", &[multi.clone(), other.clone()], run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![multi.clone(), other.clone()],
            pages: Some(vec![TiffPageRef { path: other.clone(), page: 0 }, TiffPageRef { path: multi.clone(), page: 2 }, TiffPageRef { path: multi.clone(), page: 0 }]),
            output_location: location(&root, "select"), output_path: None, compression: Default::default(),
        }));
        assert_eq!(tiff_pages(&selected[0]), vec![page(&single), page(&rgba), page(&gray)]);

        let outside = tauri::async_runtime::block_on(run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![multi.clone()], pages: Some(vec![TiffPageRef { path: multi.clone(), page: 3 }]), output_location: location(&root, "outside"), output_path: None, compression: Default::default(),
        }));
        assert_eq!(outside[0].error().map(|error| error.message.clone()), Some(format!("Could not process {}: TIFF page 4 isn't in this file, which has 3 pages.", multi.display())));

        let previews = inspect_tiff_pages(TiffPreviewRequest { path: multi.clone() }).unwrap();
        assert_eq!(previews.iter().map(|preview| (preview.width, preview.height)).collect::<Vec<_>>(), vec![(3, 2), (2, 2), (2, 1)]);

        assert_eq!([std::fs::read(&multi).unwrap(), std::fs::read(&other).unwrap()], originals, "originals stay untouched");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The source pixel formats TIFF Pages accepts.
    #[derive(Clone, Copy, Debug)]
    enum TiffVariant { Gray1, Gray8, Gray16, Rgb8, Rgb16, Rgba8, Rgba16 }

    impl TiffVariant {
        const ALL: [TiffVariant; 7] = [TiffVariant::Gray1, TiffVariant::Gray8, TiffVariant::Gray16, TiffVariant::Rgb8, TiffVariant::Rgb16, TiffVariant::Rgba8, TiffVariant::Rgba16];
    }

    /// Lets the tiff encoder write 1-bit bilevel rows, which it has no colour type for.
    struct Bilevel;
    impl tiff::encoder::colortype::ColorType for Bilevel {
        type Inner = u8;
        const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::BlackIsZero;
        const BITS_PER_SAMPLE: &'static [u16] = &[1];
        const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint];
        fn horizontal_predict(_: &[u8], _: &mut Vec<u8>) { unreachable!("fixtures are written without a predictor") }
    }

    /// Writes a 3×2 TIFF page per entry in `pages`, in one pixel format and source compression,
    /// and returns each page as the expected output: its colour type and samples.
    fn write_tiff_variant(path: &PathBuf, variant: TiffVariant, compression: tiff::encoder::Compression, pages: usize) -> Vec<(tiff::ColorType, Vec<u16>)> {
        use tiff::encoder::colortype::{Gray16, Gray8, RGB16, RGB8, RGBA16, RGBA8};
        let mut encoder = tiff::encoder::TiffEncoder::new(std::fs::File::create(path).unwrap()).unwrap().with_compression(compression);
        let (width, height) = (3u32, 2u32);
        let samples = |channels: usize, page: usize, max: u32| (0..6 * channels).map(|index| ((index as u32 * 7919 + page as u32 * 3571 + 13) % max) as u16).collect::<Vec<u16>>();
        (0..pages).map(|page| match variant {
            TiffVariant::Gray1 => {
                // One packed byte per row; the high bit is the first pixel.
                let rows = [0b1010_0000u8, if page % 2 == 0 { 0b0110_0000 } else { 0b1100_0000 }];
                let mut image = encoder.new_image::<Bilevel>(1, height).unwrap();
                image.encoder().write_tag(tiff::tags::Tag::ImageWidth, width).unwrap();
                image.write_data(&rows).unwrap();
                let pixels = rows.iter().flat_map(|row| (0..width).map(move |x| if row & (0x80 >> x) != 0 { 255 } else { 0 })).collect();
                (tiff::ColorType::Gray(8), pixels)
            }
            TiffVariant::Gray8 => { let data = samples(1, page, 256); encoder.write_image::<Gray8>(width, height, &data.iter().map(|&v| v as u8).collect::<Vec<_>>()).unwrap(); (tiff::ColorType::Gray(8), data) }
            TiffVariant::Rgb8 => { let data = samples(3, page, 256); encoder.write_image::<RGB8>(width, height, &data.iter().map(|&v| v as u8).collect::<Vec<_>>()).unwrap(); (tiff::ColorType::RGB(8), data) }
            TiffVariant::Rgba8 => { let data = samples(4, page, 256); encoder.write_image::<RGBA8>(width, height, &data.iter().map(|&v| v as u8).collect::<Vec<_>>()).unwrap(); (tiff::ColorType::RGBA(8), data) }
            TiffVariant::Gray16 => { let data = samples(1, page, 65536); encoder.write_image::<Gray16>(width, height, &data).unwrap(); (tiff::ColorType::Gray(16), data) }
            TiffVariant::Rgb16 => { let data = samples(3, page, 65536); encoder.write_image::<RGB16>(width, height, &data).unwrap(); (tiff::ColorType::RGB(16), data) }
            TiffVariant::Rgba16 => { let data = samples(4, page, 65536); encoder.write_image::<RGBA16>(width, height, &data).unwrap(); (tiff::ColorType::RGBA(16), data) }
        }).collect()
    }

    /// Every page of a written TIFF: its colour type, samples, and Compression tag.
    fn tiff_variant_pages(path: &PathBuf) -> Vec<(tiff::ColorType, Vec<u16>, u16)> {
        let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut pages = Vec::new();
        loop {
            let compression = decoder.find_tag_unsigned::<u16>(tiff::tags::Tag::Compression).unwrap().unwrap();
            let samples = match decoder.read_image().unwrap() {
                tiff::decoder::DecodingResult::U8(data) => data.into_iter().map(u16::from).collect(),
                tiff::decoder::DecodingResult::U16(data) => data,
                _ => panic!("expected 8- or 16-bit samples in {}", path.display()),
            };
            pages.push((decoder.colortype().unwrap(), samples, compression));
            if !decoder.more_images() { return pages; }
            decoder.next_image().unwrap();
        }
    }

    #[test]
    fn tiff_pages_read_every_pixel_format_and_source_compression_and_write_lzw_by_default() {
        use crate::kit::images::tools::TiffPreviewRequest;
        use tiff::encoder::{Compression, DeflateLevel};
        let root = sandbox("tiff-variants");
        let compressions = [("none", Compression::Uncompressed, 1u32), ("lzw", Compression::Lzw, 5), ("deflate", Compression::Deflate(DeflateLevel::Balanced), 8), ("packbits", Compression::Packbits, 32773)];
        for variant in TiffVariant::ALL {
            for (name, compression, tag) in compressions {
                let case = format!("{variant:?}-{name}");
                let source = root.join(format!("{case}.tiff"));
                let expected = write_tiff_variant(&source, variant, compression, 2);
                assert_eq!(tiff_tag(&source, tiff::tags::Tag::Compression), Some(tag), "{case}: the fixture uses its source compression");
                let original = std::fs::read(&source).unwrap();
                let lzw = |pages: &[(tiff::ColorType, Vec<u16>)]| pages.iter().map(|(color, samples)| (*color, samples.clone(), 5u16)).collect::<Vec<_>>();

                let split = assert_success(&case, std::future::ready(run_split_tiff_pages(&RunEvents::silent(), TiffRequest {
                    mode: TiffMode::Split, paths: vec![source.clone()], pages: None, output_location: location(&root, &format!("{case}-split")), output_path: None, compression: Default::default(),
                })));
                assert_eq!(split.iter().map(tiff_variant_pages).collect::<Vec<_>>(), expected.chunks(1).map(lzw).collect::<Vec<_>>(), "{case}: Split keeps 16-bit pages at 16 bits, writes others at 8, and uses LZW");

                let combined = assert_aggregate_success(&case, &[source.clone()], run_combine_tiff_pages(&TiffRequest {
                    mode: TiffMode::Combine, paths: vec![source.clone()], pages: None, output_location: location(&root, &format!("{case}-combine")), output_path: None, compression: Default::default(),
                }));
                assert_eq!(tiff_variant_pages(&combined[0]), lzw(&expected), "{case}: Combine keeps each page's depth and uses LZW");

                let previews = inspect_tiff_pages(TiffPreviewRequest { path: source.clone() }).unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_eq!(previews.iter().map(|preview| (preview.width, preview.height)).collect::<Vec<_>>(), vec![(3, 2), (3, 2)], "{case}: every page previews");
                assert_eq!(std::fs::read(&source).unwrap(), original, "{case}: the original stays untouched");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tiff_pages_write_the_requested_compression_and_keep_each_page_depth_across_files() {
        use crate::kit::contracts::TiffCompression;
        use crate::kit::images::tools::TiffPageRef;
        let root = sandbox("tiff-output-compression");
        let bilevel = root.join("fax.tiff");
        let deep = root.join("deep.tiff");
        let alpha = root.join("alpha.tiff");
        let pages = [
            write_tiff_variant(&bilevel, TiffVariant::Gray1, tiff::encoder::Compression::Packbits, 2),
            write_tiff_variant(&deep, TiffVariant::Rgb16, tiff::encoder::Compression::Deflate(Default::default()), 2),
            write_tiff_variant(&alpha, TiffVariant::Rgba8, tiff::encoder::Compression::Uncompressed, 2),
        ];
        let paths = vec![bilevel.clone(), deep.clone(), alpha.clone()];
        for (compression, tag) in [(TiffCompression::Lzw, 5u16), (TiffCompression::None, 1), (TiffCompression::Deflate, 8)] {
            let case = format!("{compression:?}");
            let with = |pages: &[(tiff::ColorType, Vec<u16>)]| pages.iter().map(|(color, samples)| (*color, samples.clone(), tag)).collect::<Vec<_>>();

            let split = run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: paths.clone(), pages: None, output_location: location(&root, &format!("{case}-split")), output_path: None, compression });
            for (outcome, expected) in split.iter().zip(&pages) {
                assert!(outcome.error().is_none(), "{case}: {:?}", outcome.error());
                assert_eq!(outcome.output_paths().iter().map(tiff_variant_pages).collect::<Vec<_>>(), expected.chunks(1).map(with).collect::<Vec<_>>(), "{case}: Split writes the requested compression");
            }

            let order = vec![TiffPageRef { path: deep.clone(), page: 1 }, TiffPageRef { path: bilevel.clone(), page: 0 }, TiffPageRef { path: alpha.clone(), page: 1 }, TiffPageRef { path: deep.clone(), page: 0 }];
            let combined = assert_aggregate_success(&case, &paths, run_combine_tiff_pages(&TiffRequest {
                mode: TiffMode::Combine, paths: paths.clone(), pages: Some(order), output_location: location(&root, &format!("{case}-combine")), output_path: None, compression,
            }));
            let expected = [pages[1][1].clone(), pages[0][0].clone(), pages[2][1].clone(), pages[1][0].clone()];
            assert_eq!(tiff_variant_pages(&combined[0]), with(&expected), "{case}: Combine writes every page with the requested compression at its own depth");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tiff_pages_fail_an_unsupported_variant_on_its_own_file_and_name_it() {
        use crate::kit::images::tools::TiffPreviewRequest;
        let root = sandbox("tiff-unsupported-variants");
        let good = root.join("scan.tiff");
        write_tiff_variant(&good, TiffVariant::Rgb16, tiff::encoder::Compression::Lzw, 2);
        let cmyk = root.join("print.tiff");
        let cmyk_page = (2, 1, vec![(258, vec![8, 8, 8, 8]), (259, vec![1]), (262, vec![5]), (277, vec![4])], vec![0; 8]);
        std::fs::write(&cmyk, raw_tiff(&[cmyk_page.clone(), cmyk_page])).unwrap();
        let float = root.join("hdr.tiff");
        let mut encoder = tiff::encoder::TiffEncoder::new(std::fs::File::create(&float).unwrap()).unwrap();
        for _ in 0..2 { encoder.write_image::<tiff::encoder::colortype::RGB32Float>(1, 1, &[0.5, 0.25, 1.0]).unwrap(); }
        drop(encoder);
        let old_jpeg = root.join("maps-1998.tif");
        std::fs::write(&old_jpeg, raw_tiff(&[gray_tiff_page(2, 1, 6, vec![1, 2]), gray_tiff_page(2, 1, 6, vec![3, 4])])).unwrap();
        let other = root.join("letter.tiff");
        write_tiff_variant(&other, TiffVariant::Gray1, tiff::encoder::Compression::Uncompressed, 3);
        let paths = vec![good.clone(), cmyk.clone(), float.clone(), old_jpeg.clone(), other.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();
        let reasons = [
            (&cmyk, "TIFF page 1 of 2 can't be read. 8-bit CMYK TIFF pages aren't supported."),
            (&float, "TIFF page 1 of 2 can't be read. 32-bit floating-point RGB TIFF pages aren't supported."),
            (&old_jpeg, "TIFF page 1 of 2 can't be read. Old-style JPEG compression isn't supported in TIFF pages."),
        ];

        let split = run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: paths.clone(), pages: None, output_location: location(&root, "split"), output_path: None, compression: Default::default() });
        assert_eq!(split.len(), paths.len());
        assert_eq!(split[0].output_paths().len(), 2, "the file before the unsupported ones still splits: {:?}", split[0]);
        assert_eq!(split[4].output_paths().len(), 3, "the file after the unsupported ones still splits: {:?}", split[4]);
        for ((path, reason), outcome) in reasons.iter().zip(&split[1..4]) {
            assert_eq!(outcome.error().map(|error| error.message.clone()), Some(format!("Could not process {}: {reason}", path.display())));
            assert!(outcome.output_paths().is_empty());
            assert_eq!(inspect_tiff_pages(TiffPreviewRequest { path: (*path).clone() }).err().as_deref(), Some(*reason), "the preview names the same variant");
        }

        let message = |path: &PathBuf| tauri::async_runtime::block_on(run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: vec![good.clone(), path.clone()], pages: None, output_location: location(&root, "combine"), output_path: None, compression: Default::default(),
        })).iter().find(|outcome| &outcome.input_path == path).and_then(|outcome| outcome.error()).map(|error| error.message.clone());
        for (path, reason) in reasons {
            assert_eq!(message(path), Some(format!("Could not process {}: {reason}", path.display())), "Combine names the file and its variant");
        }
        assert_eq!(std::fs::read_dir(root.join("combine")).unwrap().count(), 0, "a failed combine publishes nothing");
        for (path, original) in paths.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), original); }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The fax fixture rows: 10 × 6, `#` is black. Rows 1 and 2 match, so two-dimensional coding can refer to the row above.
    const FAX_PAGE: [&str; 6] = ["##....####", "##....####", "..#####...", "#........#", "..........", "##########"];

    /// A CCITT TIFF page of `FAX_PAGE`: bilevel, one sample, with the given Compression, Photometric and FillOrder,
    /// any extra tags, and the coded strips laid out back to back.
    fn fax_tiff_page(compression: u32, photometric: u32, fill_order: u32, extra: Vec<(u16, Vec<u32>)>, strips: &[Vec<u8>]) -> RawTiffPage {
        let reversed = |strip: &Vec<u8>| strip.iter().map(|byte| if fill_order == 2 { byte.reverse_bits() } else { *byte }).collect::<Vec<_>>();
        let mut tags = vec![(258, vec![1]), (259, vec![compression]), (262, vec![photometric]), (266, vec![fill_order]), (277, vec![1])];
        tags.extend(extra);
        if strips.len() > 1 {
            tags.push((278, vec![(FAX_PAGE.len() / strips.len()) as u32]));
            tags.push((279, strips.iter().map(|strip| strip.len() as u32).collect()));
        }
        (10, FAX_PAGE.len() as u32, tags, strips.iter().flat_map(reversed).collect())
    }

    /// Group 3 rows of `FAX_PAGE`, each after an EOL, then RTC: one-dimensional, or alternating one- and
    /// two-dimensional rows with their tag bits. `aligned` ends every EOL on a byte boundary, as T4Options bit 2 allows.
    fn group_three(rows: std::ops::Range<usize>, two_dimensional: bool, aligned: bool) -> Vec<u8> {
        let mut bits = crate::kit::pdf::remaining::tests::FaxBits::default();
        for index in rows.clone() {
            if aligned { bits.aligned_eol() } else { bits.put("000000000001") }
            match (two_dimensional, index > rows.start && index % 2 == 1) {
                (false, _) => bits.row_1d(FAX_PAGE[index]),
                (true, false) => { bits.put("1"); bits.row_1d(FAX_PAGE[index]) }
                (true, true) => { bits.put("0"); bits.row_2d(FAX_PAGE[index], FAX_PAGE[index - 1]) }
            }
        }
        for _ in 0..6 { bits.put(if two_dimensional { "0000000000011" } else { "000000000001" }); }
        bits.bytes
    }

    /// Group 4 rows of `FAX_PAGE`, ended by EOFB.
    fn group_four(rows: std::ops::Range<usize>) -> Vec<u8> {
        let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
        for row in &FAX_PAGE[rows] {
            encoder.encode_line(row.bytes().map(|pixel| if pixel == b'#' { fax::Color::Black } else { fax::Color::White }), 10).unwrap();
        }
        encoder.finish().unwrap().finish()
    }

    /// Splits a JPEG into the tables-only stream a JPEGTables tag holds and the abbreviated stream that follows it in
    /// a strip, as libtiff writes JPEG-in-TIFF.
    fn abbreviated_jpeg(jpeg: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut tables, mut image, mut at) = (vec![0xFF, 0xD8], vec![0xFF, 0xD8], 2);
        loop {
            let marker = jpeg[at + 1];
            if marker == 0xDA { image.extend_from_slice(&jpeg[at..]); break; }
            let end = at + 2 + usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            if matches!(marker, 0xDB | 0xC4) { &mut tables } else { &mut image }.extend_from_slice(&jpeg[at..end]);
            at = end;
        }
        tables.extend_from_slice(&[0xFF, 0xD9]);
        (tables, image)
    }

    fn sha256(bytes: &[u8]) -> String {
        <sha2::Sha256 as sha2::Digest>::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn tiff_pages_decode_ccitt_group_three_and_four_and_jpeg_pages_in_process_for_previews_split_and_combine() {
        use crate::kit::images::tools::{TiffPageRef, TiffPreviewRequest};
        let root = sandbox("tiff-fax-jpeg");
        let ink = FAX_PAGE.iter().flat_map(|row| row.bytes().map(|pixel| if pixel == b'#' { 0u8 } else { 255 })).collect::<Vec<_>>();
        let inverted = ink.iter().map(|pixel| 255 - pixel).collect::<Vec<_>>();
        let fax = |name: &str, pages: &[RawTiffPage]| { let path = root.join(name); std::fs::write(&path, raw_tiff(pages)).unwrap(); path };
        let g3 = fax("fax-g3.tif", &[
            fax_tiff_page(3, 0, 1, vec![(292, vec![0])], &[group_three(0..6, false, false)]),
            // BlackIsZero, reversed bit order and two strips, each starting with its own EOL.
            fax_tiff_page(3, 1, 2, vec![(292, vec![4])], &[group_three(0..3, false, true), group_three(3..6, false, true)]),
        ]);
        let g3_2d = fax("fax-g3-2d.tiff", &[
            fax_tiff_page(3, 0, 1, vec![(292, vec![1])], &[group_three(0..6, true, false)]),
            fax_tiff_page(3, 0, 2, vec![(292, vec![5])], &[group_three(0..2, true, true), group_three(2..4, true, true), group_three(4..6, true, true)]),
        ]);
        let g4 = fax("fax-g4.tif", &[
            fax_tiff_page(4, 0, 1, vec![], &[group_four(0..6)]),
            fax_tiff_page(4, 1, 2, vec![(293, vec![0])], &[group_four(0..3), group_four(3..6)]),
        ]);

        // A colour page in a complete JPEG stream with 4:2:0 chroma, and a greyscale page whose tables sit in JPEGTables.
        let colour = image::RgbImage::from_fn(16, 8, |x, y| image::Rgb([(x * 15) as u8, (y * 30) as u8, (160 + x * 5) as u8]));
        let grey = image::GrayImage::from_fn(9, 7, |x, y| image::Luma([(x * 25 + y * 9) as u8]));
        let (mut colour_jpeg, mut grey_jpeg) = (Vec::new(), Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut colour_jpeg, 90).encode_image(&colour).unwrap();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut grey_jpeg, 90).encode_image(&grey).unwrap();
        let (tables, abbreviated) = abbreviated_jpeg(&grey_jpeg);
        let scan = fax("scan-jpeg.tif", &[
            (16, 8, vec![(258, vec![8, 8, 8]), (259, vec![7]), (262, vec![6]), (277, vec![3]), (530, vec![2, 2])], colour_jpeg.clone()),
            (9, 7, vec![(258, vec![8]), (259, vec![7]), (262, vec![1]), (277, vec![1]), (347, tables.iter().map(|byte| u32::from(*byte)).collect())], abbreviated),
        ]);
        let paths = vec![g3.clone(), g3_2d.clone(), g4.clone(), scan.clone()];
        let originals = paths.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let fax_pages = |second: &Vec<u8>| vec![(tiff::ColorType::Gray(8), (10, 6), ink.clone()), (tiff::ColorType::Gray(8), (10, 6), second.clone())];
        let expected_fax = [fax_pages(&inverted), fax_pages(&ink), fax_pages(&inverted)];
        for (path, expected) in paths.iter().zip(&expected_fax) {
            let split = assert_success(&path.display().to_string(), std::future::ready(run_split_tiff_pages(&RunEvents::silent(), TiffRequest {
                mode: TiffMode::Split, paths: vec![path.clone()], pages: None, output_location: location(&root, "split"), output_path: None, compression: Default::default(),
            })));
            assert_eq!(split.iter().flat_map(tiff_pages).collect::<Vec<_>>(), *expected, "{}: every fax page splits pixel for pixel", path.display());
        }

        let split = assert_success("jpeg split", std::future::ready(run_split_tiff_pages(&RunEvents::silent(), TiffRequest {
            mode: TiffMode::Split, paths: vec![scan.clone()], pages: None, output_location: location(&root, "split"), output_path: None, compression: Default::default(),
        })));
        let jpeg_pages = split.iter().flat_map(tiff_pages).collect::<Vec<_>>();
        assert_eq!(jpeg_pages.iter().map(|(color, size, _)| (*color, *size)).collect::<Vec<_>>(), vec![(tiff::ColorType::RGB(8), (16, 8)), (tiff::ColorType::Gray(8), (9, 7))]);
        let worst = |decoded: &[u8], jpeg: &[u8]| decoded.iter().zip(image::load_from_memory(jpeg).unwrap().as_bytes()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst(&jpeg_pages[0].2, &colour_jpeg) <= 3, "the colour JPEG page matches the decoded JPEG");
        assert_eq!(worst(&jpeg_pages[1].2, &grey_jpeg), 0, "the greyscale page decodes with its JPEGTables");
        // The JPEG decoder picks SIMD code at run time; pinning its exact output keeps every platform's pages identical.
        assert_eq!(
            [sha256(&colour_jpeg), sha256(&grey_jpeg), sha256(&jpeg_pages[0].2), sha256(&jpeg_pages[1].2)],
            ["ef66f3a31d3af7c5b3279e516743cb63b61082ee96dab75c3b407866462e89e0", "beb58c933dcc32b335b8ba6498b2669f3908ea4ee5f902faeaf4f6286a3e9243", "48ba0616c96c58b7863eec55d92cb71feb8c27843e04a5fe0d63d2420441114a", "8b7fffd577f7d6d01d3fbdd15b69f92cb4e2b3c8f25dc18f786b43a0aa3b8ef8"].map(String::from),
            "the code-generated JPEGs and their decoded pixels are the same on every platform",
        );

        let order = vec![
            TiffPageRef { path: scan.clone(), page: 1 }, TiffPageRef { path: g4.clone(), page: 1 }, TiffPageRef { path: g3_2d.clone(), page: 0 },
            TiffPageRef { path: g3.clone(), page: 1 }, TiffPageRef { path: scan.clone(), page: 0 },
        ];
        let combined = assert_aggregate_success("combine", &paths, run_combine_tiff_pages(&TiffRequest {
            mode: TiffMode::Combine, paths: paths.clone(), pages: Some(order), output_location: location(&root, "combine"), output_path: None, compression: Default::default(),
        }));
        assert_eq!(tiff_pages(&combined[0]), vec![
            jpeg_pages[1].clone(), expected_fax[2][1].clone(), expected_fax[1][0].clone(), expected_fax[0][1].clone(), jpeg_pages[0].clone(),
        ], "Combine takes fax and JPEG pages across files in the chosen order");

        for (path, sizes) in paths.iter().zip([vec![(10, 6); 2], vec![(10, 6); 2], vec![(10, 6); 2], vec![(16, 8), (9, 7)]]) {
            let previews = inspect_tiff_pages(TiffPreviewRequest { path: path.clone() }).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            assert_eq!(previews.iter().map(|preview| (preview.width, preview.height)).collect::<Vec<_>>(), sizes, "{}: every page previews", path.display());
        }
        for (path, original) in paths.iter().zip(originals) { assert_eq!(std::fs::read(path).unwrap(), original, "{} stays untouched", path.display()); }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tiff_pages_name_a_short_fax_page_and_keep_modified_huffman_unsupported() {
        use crate::kit::images::tools::TiffPreviewRequest;
        let root = sandbox("tiff-fax-unsupported");
        let fax = |name: &str, page: RawTiffPage| { let path = root.join(name); std::fs::write(&path, raw_tiff(&[page])).unwrap(); path };
        let mut short = group_three(0..6, false, false);
        short.truncate(4);
        let cases = [
            (fax("short-g3.tif", fax_tiff_page(3, 0, 1, vec![], &[short])), "TIFF page 1 of 1 can't be read. The Group 3 fax data ends before the page does."),
            (fax("short-g4.tif", fax_tiff_page(4, 0, 1, vec![], &[group_four(0..3)])), "TIFF page 1 of 1 can't be read. The Group 4 fax data ends before the page does."),
            (fax("huffman.tif", fax_tiff_page(2, 0, 1, vec![], &[vec![0; 8]])), "TIFF page 1 of 1 can't be read. CCITT modified Huffman compression isn't supported in TIFF pages."),
        ];
        for (path, reason) in &cases {
            let original = std::fs::read(path).unwrap();
            assert_eq!(inspect_tiff_pages(TiffPreviewRequest { path: path.clone() }).err().as_deref(), Some(*reason));
            let split = run_split_tiff_pages(&RunEvents::silent(), TiffRequest { mode: TiffMode::Split, paths: vec![path.clone()], pages: None, output_location: location(&root, "split"), output_path: None, compression: Default::default() });
            assert_eq!(split[0].error().map(|error| error.message.clone()), Some(format!("Could not process {}: {reason}", path.display())));
            assert_eq!(std::fs::read(path).unwrap(), original);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    mod image_metadata_inspection {
        use super::*;
        use crate::kit::images::metadata::fixtures::{self, Wanted};
        use crate::kit::images::metadata::{ImageMetadata, MetadataErrorCode, MetadataFormat, MetadataInspection};

        const FORMATS: [(MetadataFormat, &str); 5] = [(MetadataFormat::Jpeg, "jpg"), (MetadataFormat::Png, "png"), (MetadataFormat::Webp, "webp"), (MetadataFormat::Tiff, "tiff"), (MetadataFormat::Heic, "heic")];

        fn fixture(format: MetadataFormat, wanted: Wanted) -> Vec<u8> {
            match format {
                MetadataFormat::Jpeg => fixtures::jpeg(wanted),
                MetadataFormat::Png => fixtures::png(wanted),
                MetadataFormat::Webp => fixtures::webp(wanted),
                MetadataFormat::Tiff => fixtures::tiff(wanted),
                MetadataFormat::Heic => fixtures::heic(wanted),
            }
        }

        fn expected(format: MetadataFormat, wanted: Wanted) -> ImageMetadata {
            let textual = matches!(format, MetadataFormat::Jpeg | MetadataFormat::Png | MetadataFormat::Tiff);
            let exif = wanted.exif || wanted.gps || (wanted.orientation.is_some() && format != MetadataFormat::Tiff);
            ImageMetadata {
                format, exif, gps: wanted.gps, xmp: wanted.xmp, iptc: wanted.iptc && textual, comments: wanted.comments && textual, icc: wanted.icc,
                orientation: wanted.orientation.filter(|value| (1..=8).contains(value)).map(|value| value as u8),
                camera_details: exif,
            }
        }

        fn assert_decodes(format: MetadataFormat, bytes: &[u8]) {
            match format {
                MetadataFormat::Heic => { heif::decode(bytes).expect("HEIC fixture must decode"); }
                _ => { image::load_from_memory(bytes).expect("fixture must decode"); }
            }
        }

        fn inspect_files(root: &PathBuf, files: Vec<(String, Vec<u8>)>) -> Vec<MetadataInspection> {
            let paths = files.iter().map(|(name, bytes)| { let path = root.join(name); std::fs::write(&path, bytes).unwrap(); path }).collect::<Vec<_>>();
            let reports = inspect_image_metadata(MetadataRequest { paths: paths.clone() });
            for (path, (_, bytes)) in paths.iter().zip(&files) { assert_eq!(&std::fs::read(path).unwrap(), bytes, "inspection must not modify {}", path.display()); }
            assert_eq!(reports.len(), paths.len());
            for (report, path) in reports.iter().zip(&paths) {
                let reported = match report { MetadataInspection::Report(report) => &report.path, MetadataInspection::Error(error) => &error.path };
                assert_eq!(reported, path, "one result per file, in request order");
            }
            reports
        }

        fn report(inspection: &MetadataInspection) -> &ImageMetadata {
            match inspection { MetadataInspection::Report(report) => &report.metadata, MetadataInspection::Error(error) => panic!("{}: {}", error.path.display(), error.error.message) }
        }

        fn error_code(inspection: &MetadataInspection) -> MetadataErrorCode {
            match inspection { MetadataInspection::Error(error) => error.error.code, MetadataInspection::Report(report) => panic!("{} unexpectedly read as {:?}", report.path.display(), report.metadata) }
        }

        #[test]
        fn inspect_reports_each_category_for_every_format() {
            let root = sandbox("metadata-categories");
            let cases = [
                ("none", Wanted::default()),
                ("exif", Wanted { exif: true, ..Wanted::default() }),
                ("gps", Wanted { gps: true, ..Wanted::default() }),
                ("xmp", Wanted { xmp: true, ..Wanted::default() }),
                ("iptc", Wanted { iptc: true, ..Wanted::default() }),
                ("comments", Wanted { comments: true, ..Wanted::default() }),
                ("icc", Wanted { icc: true, ..Wanted::default() }),
                ("all", Wanted { exif: true, gps: true, orientation: Some(6), xmp: true, iptc: true, comments: true, icc: true }),
            ];
            for (format, extension) in FORMATS {
                let files = cases.iter().map(|(name, wanted)| {
                    let bytes = fixture(format, *wanted);
                    assert_decodes(format, &bytes);
                    (format!("{name}.{extension}"), bytes)
                }).collect::<Vec<_>>();
                let reports = inspect_files(&root, files);
                for (inspection, (name, wanted)) in reports.iter().zip(cases) {
                    assert_eq!(report(inspection), &expected(format, wanted), "{format:?} {name}");
                }
            }
            let wire = serde_json::to_value(&inspect_image_metadata(MetadataRequest { paths: vec![root.join("all.jpg")] })[0]).unwrap();
            assert_eq!(wire, serde_json::json!({
                "status": "report", "path": root.join("all.jpg"), "format": "jpeg",
                "exif": true, "gps": true, "xmp": true, "iptc": true, "comments": true, "icc": true, "orientation": 6,
            }));
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn inspect_reports_orientation_values_or_absent() {
            let root = sandbox("metadata-orientation");
            for (format, extension) in FORMATS {
                let values = [None, Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7), Some(8), Some(9)];
                let files = values.iter().map(|value| (format!("{}.{extension}", value.map_or("absent".to_string(), |value: u16| value.to_string())), fixture(format, Wanted { orientation: *value, ..Wanted::default() }))).collect();
                let reports = inspect_files(&root, files);
                for (inspection, value) in reports.iter().zip(values) {
                    assert_eq!(report(inspection).orientation, value.filter(|value| *value <= 8).map(|value| value as u8), "{format:?} {value:?}");
                }
            }
            let absent = serde_json::to_value(&inspect_image_metadata(MetadataRequest { paths: vec![root.join("absent.png")] })[0]).unwrap();
            assert_eq!(absent["orientation"], serde_json::Value::Null);
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn inspect_returns_typed_errors_per_file_for_damaged_input() {
            let root = sandbox("metadata-damaged");
            let all = Wanted { exif: true, gps: true, orientation: Some(3), xmp: true, iptc: true, comments: true, icc: true };
            let mut files = Vec::new();
            let mut codes = Vec::new();
            for (format, extension) in FORMATS {
                let bytes = fixture(format, all);
                files.push((format!("truncated.{extension}"), bytes[..bytes.len() * 2 / 3].to_vec()));
                codes.push(MetadataErrorCode::Truncated);
                files.push((format!("valid.{extension}"), bytes));
                codes.push(MetadataErrorCode::Truncated);
            }
            let mut bad_crc = fixtures::png(all);
            bad_crc[40] ^= 0xFF;
            files.push(("bad-crc.png".into(), bad_crc));
            codes.push(MetadataErrorCode::Corrupt);
            let mut bad_exif = fixtures::jpeg(Wanted { exif: true, ..Wanted::default() });
            bad_exif[12] = b'X';
            files.push(("bad-exif.jpg".into(), bad_exif));
            codes.push(MetadataErrorCode::Corrupt);
            let mut gif = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(4, 4).write_to(&mut gif, image::ImageFormat::Gif).unwrap();
            files.push(("animation.gif".into(), gif.into_inner()));
            codes.push(MetadataErrorCode::UnsupportedFormat);

            let reports = inspect_files(&root, files);
            for (index, (inspection, code)) in reports.iter().zip(&codes).enumerate() {
                if index < 10 && index % 2 == 1 { report(inspection); } else { assert_eq!(error_code(inspection), *code, "{inspection:?}"); }
            }
            let missing = inspect_image_metadata(MetadataRequest { paths: vec![root.join("missing.png")] });
            assert_eq!(error_code(&missing[0]), MetadataErrorCode::Unreadable);
            let wire = serde_json::to_value(&missing[0]).unwrap();
            assert_eq!((wire["status"].as_str(), wire["code"].as_str(), wire["message"].is_string()), (Some("error"), Some("unreadable"), true));
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn inspect_returns_one_report_per_readable_file_and_one_error_per_unreadable_file() {
            let root = sandbox("metadata-mixed-batch");
            let all = Wanted { exif: true, gps: true, orientation: Some(6), xmp: true, iptc: true, comments: true, icc: true };
            let folder = root.join("folder.jpg");
            std::fs::create_dir_all(&folder).unwrap();
            let truncated = fixtures::jpeg(all);
            struct Entry { path: PathBuf, bytes: Option<Vec<u8>>, readable: bool }
            let mut entries = vec![
                Entry { path: root.join("missing.png"), bytes: None, readable: false },
                Entry { path: folder.clone(), bytes: None, readable: false },
            ];
            for (format, extension) in FORMATS {
                entries.push(Entry { path: root.join(format!("camera.{extension}")), bytes: Some(fixture(format, all)), readable: true });
                entries.push(Entry { path: root.join(format!("plain.{extension}")), bytes: Some(fixture(format, Wanted::default())), readable: true });
            }
            entries.insert(3, Entry { path: root.join("notes.txt"), bytes: Some(b"not an image".to_vec()), readable: false });
            entries.insert(6, Entry { path: root.join("cut.jpg"), bytes: Some(truncated[..truncated.len() / 2].to_vec()), readable: false });
            for Entry { path, bytes, .. } in &entries { if let Some(bytes) = bytes { std::fs::write(path, bytes).unwrap(); } }

            let paths = entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>();
            let results = inspect_image_metadata(MetadataRequest { paths: paths.clone() });

            assert_eq!(results.len(), entries.len(), "exactly one result per requested file");
            let readable = entries.iter().filter(|entry| entry.readable).count();
            assert_eq!(results.iter().filter(|result| matches!(result, MetadataInspection::Report(_))).count(), readable, "one report per readable file");
            assert_eq!(results.iter().filter(|result| matches!(result, MetadataInspection::Error(_))).count(), entries.len() - readable, "one error per unreadable file");
            for (result, Entry { path, bytes, readable }) in results.iter().zip(&entries) {
                match result {
                    MetadataInspection::Report(report) => {
                        assert!(*readable, "{} should have failed", path.display());
                        assert_eq!(&report.path, path, "reports keep request order");
                        let carries = path.file_stem().unwrap() == "camera";
                        assert_eq!((report.metadata.exif, report.metadata.gps, report.metadata.xmp, report.metadata.icc), (carries, carries, carries, carries), "{}", path.display());
                        assert_eq!(report.metadata.orientation, carries.then_some(6), "{}", path.display());
                    }
                    MetadataInspection::Error(error) => {
                        assert!(!readable, "{} should have been read: {}", path.display(), error.error.message);
                        assert_eq!(&error.path, path, "errors keep request order");
                        assert!(!error.error.message.is_empty());
                    }
                }
                if let Some(bytes) = bytes { assert_eq!(&std::fs::read(path).unwrap(), bytes, "inspection never modifies {}", path.display()); }
            }
            let codes = results.iter().filter_map(|result| match result { MetadataInspection::Error(error) => Some(error.error.code), _ => None }).collect::<Vec<_>>();
            assert_eq!(codes, vec![MetadataErrorCode::Unreadable, MetadataErrorCode::Unreadable, MetadataErrorCode::UnsupportedFormat, MetadataErrorCode::Truncated]);

            let wire = serde_json::to_value(&results).unwrap();
            let statuses = wire.as_array().unwrap().iter().map(|item| item["status"].as_str().unwrap().to_string()).collect::<Vec<_>>();
            let expected = entries.iter().map(|entry| if entry.readable { "report" } else { "error" }.to_string()).collect::<Vec<_>>();
            assert_eq!(statuses, expected, "every wire item is tagged report or error for the UI");
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn every_truncation_of_every_format_is_an_error_and_never_panics() {
            let all = Wanted { exif: true, gps: true, orientation: Some(8), xmp: true, iptc: true, comments: true, icc: true };
            for (format, _) in FORMATS {
                for wanted in [Wanted::default(), all] {
                    let bytes = fixture(format, wanted);
                    for length in 0..bytes.len() {
                        assert!(crate::kit::images::metadata::read(&bytes[..length]).is_err(), "{format:?} cut at {length} of {} read as valid", bytes.len());
                    }
                }
            }
        }
    }

    /// A stand-in for pdftoppm: it writes one image where the real renderer would, and never
    /// finishes for an input named `slow.pdf`.
    #[cfg(unix)]
    fn fake_pdf_renderer(root: &std::path::Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = root.join("pdftoppm");
        std::fs::write(&script, "#!/bin/sh\nsingle=\nfor arg in \"$@\"; do prefix=\"$arg\"; case \"$arg\" in *slow.pdf) exec sleep 30;; -singlefile) single=1;; esac; done\nif [ -n \"$single\" ]; then printf page > \"$prefix.png\"; else printf page > \"$prefix-1.png\"; fi\n").unwrap();
        let mut permissions = std::fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).unwrap();
        script
    }

    fn run_pdf_to_images_with_renderer(renderer: &std::path::Path, paths: Vec<PathBuf>, output_location: OutputLocation) -> Vec<JobOutcome> {
        let env = EnvOverride::new().set("TOOLBOX_RESOURCE_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/resources")).set("TOOLBOX_PDFTOPPM_PATH", renderer);
        let outcomes = tauri::async_runtime::block_on(pdf_to_images(RunEvents::silent(), PdfToImagesRequest {
            paths, dpi: 72, format: "png".into(), page_range: None, pages: None, picks: Vec::new(), output_location,
        }));
        drop(env);
        outcomes
    }

    #[test]
    fn pdf_to_images_fails_each_file_as_unavailable_when_the_renderer_override_points_nowhere() {
        let root = sandbox("pdf-to-images-no-renderer");
        let inputs = ["first", "second"].map(|stem| root.join(format!("{stem}.pdf"))).to_vec();
        for input in &inputs { make_pdf(input, 2); }
        let output = location(&root, "images");

        let outcomes = run_pdf_to_images_with_renderer(&root.join("missing").join("pdftoppm"), inputs.clone(), output.clone());

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs);
        for outcome in &outcomes {
            match &outcome.state {
                OutcomeState::Failed { output_paths, error } => {
                    assert_eq!(error.kind, ErrorKind::Unavailable);
                    assert_eq!(error.message, crate::kit::pdf::remaining::PDF_RENDERER_UNAVAILABLE);
                    assert!(error.message.contains("bundled helper") && error.message.contains("not with your PDF"), "{}", error.message);
                    assert!(output_paths.is_empty());
                }
                other => panic!("a missing renderer must fail the file, got {other:?}"),
            }
        }
        let OutputLocation::CustomFolder(folder) = output else { unreachable!() };
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0, "nothing is saved without a renderer");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn pdf_to_images_fails_protected_and_damaged_pdfs_alone_while_the_rest_render() {
        use crate::kit::contracts::OutcomePointer;
        let _split = crate::kit::pdf::remaining::tests::SPLIT_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = sandbox("pdf-to-images-mixed-batch");
        let renderer = fake_pdf_renderer(&root);
        let inputs = ["first", "locked", "damaged", "last"].map(|stem| root.join(format!("{stem}.pdf"))).to_vec();
        make_pdf(&inputs[0], 1);
        std::fs::write(&inputs[1], crate::kit::password::tests::pdf(Some(("owner", "user")))).unwrap();
        std::fs::write(&inputs[2], b"%PDF-1.7 damaged").unwrap();
        make_pdf(&inputs[3], 1);
        let originals = inputs.iter().map(|path| std::fs::read(path).unwrap()).collect::<Vec<_>>();

        let outcomes = run_pdf_to_images_with_renderer(&renderer, inputs.clone(), location(&root, "images"));

        assert_eq!(outcomes.iter().map(|outcome| outcome.input_path.clone()).collect::<Vec<_>>(), inputs, "the response keeps input order");
        for rendered in [&outcomes[0], &outcomes[3]] {
            assert!(rendered.error().is_none(), "{}", rendered.error().cloned().unwrap_or_default());
            assert_eq!(rendered.output_paths().len(), 1);
            assert!(rendered.output_paths()[0].is_file());
        }
        let protected = outcomes[1].error().expect("a password-protected PDF fails");
        assert_eq!(protected.kind, ErrorKind::InvalidInput);
        assert_eq!(protected.message, crate::kit::pdf::remaining::PDF_TO_IMAGES_PASSWORD_PROTECTED);
        assert_eq!(protected.pointer, Some(OutcomePointer::Tool { tool_id: "lock-unlock".into() }), "the row points to Remove Password");
        assert!(outcomes[1].output_paths().is_empty());
        let damaged = outcomes[2].error().expect("a damaged PDF fails");
        assert_eq!(damaged, &crate::kit::password::unreadable(crate::kit::password::ProtectedFormat::Pdf));
        assert!(outcomes[2].output_paths().is_empty());
        for (path, original) in inputs.iter().zip(originals) {
            assert_eq!(std::fs::read(path).unwrap(), original, "originals stay untouched");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
