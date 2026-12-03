use crate::kit::contracts::{JobOutcome, LimitKind, OutcomePointer, ToolError};
use flate2::read::ZlibDecoder;
use std::cell::RefCell;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MB: u64 = 1_000_000;
const GB: u64 = 1_000_000_000;
const FIVE_MINUTES: Duration = Duration::from_secs(5 * 60);
const STOP_POLL: Duration = Duration::from_millis(20);
// Long enough for a stopped helper to exit and the job to drop its reservations, short enough that cancel feels immediate.
const CANCEL_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolLimits {
    pub max_bytes: u64,
    pub max_pages: Option<u32>,
    pub max_expanded_bytes: u64,
    pub max_duration: Duration,
    /// Time added to `max_duration` for each started gigabyte of input, for a tool whose work grows with the file's size.
    pub time_per_gb: Duration,
    pub page_remedy: PageRemedy,
    /// The longest side, in pixels, a decoded image may have. Only tools that hold the whole image in memory to edit it set one.
    pub max_side: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HelperDeadline { pub per_file: Duration, pub per_page: Duration }

impl HelperDeadline {
    pub(crate) fn limit(self, files: usize, pages: usize) -> Duration {
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        self.per_file * count(files) + self.per_page * count(pages)
    }
}

/// What an over-the-page-limit message asks for: fewer pages, or splitting the PDF and running the tool on the parts.
/// `SplitEach` words it the way the PDF to EPUB board does, naming the page count against the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageRemedy {
    UseFewer,
    SplitThen(&'static str),
    SplitEach(&'static str),
}

const SPLIT_PDF_TOOL_ID: &str = "pdf-split";

// Expansion stays under the image crate's 512 MiB allocation default so this check, not a decoder error, reports it.
const PDF: ToolLimits = ToolLimits { max_bytes: GB, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer };
/// Compress is the tool for files that are too big, so their size alone never refuses one. The scan maps the file rather than
/// reading it, and the real hazards keep their own guards: each stream's expansion, the page count, and a time limit that grows
/// with the file.
const COMPRESS: ToolLimits = ToolLimits { max_bytes: NO_SIZE_LIMIT, time_per_gb: COMPRESS_TIME_PER_GB, page_remedy: PageRemedy::SplitThen("compress"), ..PDF };
/// A `max_bytes` that no file reaches.
pub const NO_SIZE_LIMIT: u64 = u64::MAX;
const COMPRESS_TIME_PER_GB: Duration = Duration::from_secs(10 * 60);
/// Files larger than this many gigabytes get no more time; it keeps a deadline from overflowing.
const MAX_TIMED_GB: u64 = 1_000;
pub const IMAGE: ToolLimits = ToolLimits { max_bytes: 250 * MB, max_pages: None, max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer };
pub const MAX_IMAGE_PAGES: u32 = 1_000;
const PAGED_IMAGE: ToolLimits = ToolLimits { max_pages: Some(MAX_IMAGE_PAGES), ..IMAGE };
// The edit stack takes GIFs, so it counts their frames, and it caps each side at the largest size Resize can make.
const EDIT_IMAGE: ToolLimits = ToolLimits { max_side: Some(16_384), ..PAGED_IMAGE };
pub const SIGNATURE_IMAGE: ToolLimits = ToolLimits { max_bytes: 20 * MB, max_expanded_bytes: 80 * MB, ..IMAGE };
// Converted text is read whole and laid out in memory, so text formats stop well below the PDF size. Packaged formats are
// compressed archives whose parts are held to the expansion limit instead. For both, max_pages caps the pages a file makes.
const TEXT_DOCUMENT: ToolLimits = ToolLimits { max_bytes: 50 * MB, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer };
const PACKAGED_DOCUMENT: ToolLimits = ToolLimits { max_bytes: 250 * MB, ..TEXT_DOCUMENT };
/// A document typed in Toolbox, such as a Formatted PDF: its text is held to the text-format size, and its pages to the PDF page cap.
pub const CREATED_DOCUMENT: ToolLimits = TEXT_DOCUMENT;

/// Convert to PDF takes many formats, so its limits follow the input's family rather than the command.
pub fn convert_to_pdf(input: &Path) -> ToolLimits {
    let extension = input.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
    match extension.as_str() {
        "pdf" => PDF,
        "docx" | "odt" | "xlsx" | "ods" | "pptx" | "odp" | "epub" | "mobi" | "doc" | "xls" | "ppt" => PACKAGED_DOCUMENT,
        _ => TEXT_DOCUMENT,
    }
}

/// What one run of a creation tool may make, on top of the limits for each file it reads: how many
/// frames or pages go into one output, and how much image data the outputs hold before they are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MadeLimits {
    pub max_parts: u32,
    pub max_image_bytes: u64,
}

/// App Icon Set, Create GIF, Extract GIF Frames and TIFF Pages.
pub const MADE_IMAGES: MadeLimits = MadeLimits { max_parts: MAX_IMAGE_PAGES, max_image_bytes: 2 * GB };

/// What a creation tool makes, as its messages name it, such as one GIF of frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Made {
    pub noun: &'static str,
    pub parts: &'static str,
}

impl MadeLimits {
    /// Checked before any part is read, so an over-limit run reads and saves nothing.
    pub fn check_parts(&self, parts: usize, made: Made) -> Result<(), ToolError> {
        if parts as u64 <= u64::from(self.max_parts) { return Ok(()) }
        Err(ToolError::limit_exceeded(
            LimitKind::PageCount,
            format!(
                "More than {} {}, over the limit for one {}. Use fewer {} and try again.",
                count_label(u64::from(self.max_parts)), made.parts, made.noun, made.parts,
            ),
        ))
    }

    /// Every frame of a GIF decodes to a full canvas, so extracting them all makes canvas × frames of image data.
    pub fn check_gif_frames(&self, gif: &[u8]) -> Result<(), ToolError> {
        let shape = gif_shape(gif, self.max_parts);
        self.check_image_bytes(shape.pages.saturating_mul(shape.largest_part), Made { noun: "GIF", parts: "frames" })
    }

    /// `bytes` is the decoded image data the outputs hold, checked before anything is saved.
    pub fn check_image_bytes(&self, bytes: u64, made: Made) -> Result<(), ToolError> {
        if bytes <= self.max_image_bytes { return Ok(()) }
        Err(ToolError::limit_exceeded(
            LimitKind::OutputSize,
            format!(
                "Would make more than {} of image data, over the limit for one {}. Use fewer or smaller {} and try again.",
                bytes_label(self.max_image_bytes), made.noun, made.parts,
            ),
        ))
    }
}

pub fn recorded(command: &str) -> Option<ToolLimits> {
    Some(match command {
        "remove_password" | "protect_files" | "export_pdf_scene" | "crop_pdf" | "resize_pdf"
        | "extract_pdf_pages" | "merge_pdfs" | "split_pdf" | "pdf_to_images" | "extract_from_pdf"
        | "ocr_pdf" | "rotate_pdf" | "repair_pdf" | "redact_pdf" | "compare_pdfs" | "inspect_pdf_privacy" | "convert_to_pdf" | "edit_pdf_properties" | "bates_number_pdfs" => PDF,
        "compress_files" => COMPRESS,
        "pdf_to_epub" => ToolLimits { page_remedy: PageRemedy::SplitEach("convert"), ..PDF },
        "export_image_edit_plan" | "blur_faces"
        | "remove_image_background" | "generate_icon_set" | "create_gif" => IMAGE,
        "extract_gif_frames" | "process_tiff_pages" | "images_to_pdf" | "convert_images" => PAGED_IMAGE,
        "export_image_edit_stack" => EDIT_IMAGE,
        "create_formatted_pdf" => CREATED_DOCUMENT,
        _ => return None,
    })
}

impl ToolLimits {
    pub fn run_each<F>(self, input: PathBuf, cancel: &CancelFlag, job: F) -> JobOutcome
    where
        F: FnOnce(PathBuf) -> JobOutcome + Send + 'static,
    {
        let max_duration = self.duration_for(file_len(&input));
        run_timed(input.clone(), max_duration, self.page_remedy, cancel, move || match self.check(&input) {
            Ok(()) => job(input),
            Err(error) => JobOutcome::failure(input, error),
        })
    }

    pub fn run_in_memory<F>(self, job: F) -> JobOutcome
    where
        F: FnOnce() -> JobOutcome + Send + 'static,
    {
        self.run_all(&[], job)
    }

    pub fn run_all<F>(self, inputs: &[PathBuf], job: F) -> JobOutcome
    where
        F: FnOnce() -> JobOutcome + Send + 'static,
    {
        let inputs = inputs.to_vec();
        let first = inputs.first().cloned().unwrap_or_default();
        let max_duration = self.duration_for(inputs.iter().map(|input| file_len(input)).fold(0, u64::saturating_add));
        run_timed(first, max_duration, self.page_remedy, &CancelFlag::default(), move || {
            match inputs.iter().find_map(|input| self.check(input).err().map(|error| (input, error))) {
                Some((input, error)) => JobOutcome::failure(input.clone(), error),
                None => job(),
            }
        })
    }

    /// The time a job on `bytes` of input may take: `max_duration`, plus `time_per_gb` for each started gigabyte.
    pub fn duration_for(&self, bytes: u64) -> Duration {
        let gigabytes = u32::try_from(bytes.div_ceil(GB).min(MAX_TIMED_GB)).unwrap_or(u32::MAX);
        self.max_duration + self.time_per_gb * gigabytes
    }

    pub fn expansion_error(&self, path: &Path) -> ToolError {
        ToolError::limit_exceeded(
            LimitKind::Decompression,
            format!(
                "{} expands to more than {} when opened, which is over the limit. It may be damaged or unsafe to open.",
                Format::for_path(path).part(), bytes_label(self.max_expanded_bytes),
            ),
        )
    }

    /// For a job that makes a PDF, such as a conversion, checked before its pages are written.
    pub fn check_made_pages(&self, pages: usize) -> Result<(), ToolError> {
        match self.max_pages {
            Some(max_pages) if pages as u64 > u64::from(max_pages) => Err(ToolError::limit_exceeded(
                LimitKind::PageCount,
                format!("Would make more than {} pages, over the limit for one PDF. Split it into smaller files and try again.", count_label(u64::from(max_pages))),
            )),
            _ => Ok(()),
        }
    }

    pub fn check(&self, path: &Path) -> Result<(), ToolError> {
        let Ok(metadata) = std::fs::metadata(path) else { return Ok(()) };
        let format = Format::for_path(path);
        if metadata.len() > self.max_bytes {
            return Err(ToolError::limit_exceeded(
                LimitKind::FileSize,
                format!("Larger than the {} limit for one {}. Reduce its size and try again.", bytes_label(self.max_bytes), format.noun()),
            ));
        }
        let Ok(bytes) = map_file(path) else { return Ok(()) };
        let shape = Shape::read(&bytes, self.max_pages.unwrap_or(u32::MAX), self.max_expanded_bytes);
        if let Some(max_side) = self.max_side {
            let (width, height) = shape.largest_dimensions;
            if width.max(height) > u64::from(max_side) {
                return Err(ToolError::limit_exceeded(
                    LimitKind::Dimensions,
                    format!("Too large to edit: {width} × {height}. The limit is {max_side} px on a side."),
                ));
            }
        }
        if shape.largest_part > self.max_expanded_bytes {
            return Err(self.expansion_error(path));
        }
        match self.max_pages {
            Some(max_pages) if shape.pages > u64::from(max_pages) => Err(match self.page_remedy {
                PageRemedy::UseFewer => ToolError::limit_exceeded(
                    LimitKind::PageCount,
                    format!(
                        "More than {} {}, over the limit for one {}. Use fewer {} and try again.",
                        count_label(u64::from(max_pages)), format.pages(), format.noun(), format.pages(),
                    ),
                ),
                PageRemedy::SplitThen(verb) => ToolError::limit_exceeded(
                    LimitKind::PageCount,
                    format!(
                        "Over the size limit: {} {}, and the limit is {}. Split it, then {verb} the parts.",
                        count_label(shape.pages), format.pages(), count_label(u64::from(max_pages)),
                    ),
                )
                .with_pointer(OutcomePointer::Tool { tool_id: SPLIT_PDF_TOOL_ID.into() }),
                PageRemedy::SplitEach(verb) => ToolError::limit_exceeded(
                    LimitKind::PageCount,
                    format!(
                        "{} {} is over the limit of {} {} for one {}. Split it, then {verb} each part.",
                        count_label(shape.pages), format.pages(), count_label(u64::from(max_pages)), format.pages(), format.noun(),
                    ),
                )
                .with_pointer(OutcomePointer::Tool { tool_id: SPLIT_PDF_TOOL_ID.into() }),
            }),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy)]
enum Format { Pdf, Document, Gif, Tiff, Image }

impl Format {
    fn for_path(path: &Path) -> Self {
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
        match extension.as_str() {
            "pdf" => Self::Pdf,
            "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf" | "txt" | "md" | "markdown" | "html" | "htm"
            | "csv" | "tsv" | "epub" | "mobi" => Self::Document,
            "gif" => Self::Gif,
            "tif" | "tiff" => Self::Tiff,
            _ => Self::Image,
        }
    }

    fn noun(self) -> &'static str {
        match self { Self::Pdf => "PDF", Self::Document => "document", Self::Gif => "GIF", Self::Tiff => "TIFF", Self::Image => "image" }
    }

    fn pages(self) -> &'static str {
        if matches!(self, Self::Gif) { "frames" } else { "pages" }
    }

    fn part(self) -> &'static str {
        match self {
            Self::Pdf => "Part of this PDF",
            Self::Document => "Part of this document",
            Self::Gif => "Each frame of this GIF",
            Self::Tiff => "A page of this TIFF",
            Self::Image => "This image",
        }
    }
}

fn file_len(path: &Path) -> u64 { std::fs::metadata(path).map_or(0, |metadata| metadata.len()) }

/// A file's bytes, mapped into memory rather than read into it, so measuring or loading a file of several gigabytes does
/// not copy it first. The system pages it in as it is read and can drop those pages again under memory pressure.
pub struct MappedFile(Option<memmap2::Mmap>);

impl std::ops::Deref for MappedFile {
    type Target = [u8];
    fn deref(&self) -> &[u8] { self.0.as_deref().unwrap_or_default() }
}

pub fn map_file(path: &Path) -> io::Result<MappedFile> {
    let file = std::fs::File::open(path)?;
    // An empty file cannot be mapped on every platform, and has nothing to read.
    if file.metadata()?.len() == 0 { return Ok(MappedFile(None)) }
    // SAFETY: the map is read-only and Toolbox never writes its inputs. Like every memory-mapped reader, a read can still
    // fault if another program truncates the file while it is mapped.
    let map = unsafe { memmap2::Mmap::map(&file)? };
    Ok(MappedFile(Some(map)))
}

struct Shape {
    pages: u64,
    largest_part: u64,
    /// Width and height of the largest decoded picture, or zero when the file has none to measure.
    largest_dimensions: (u64, u64),
}

impl Shape {
    // The bytes decide the reader, not the extension, so a renamed file is still measured.
    fn read(bytes: &[u8], max_pages: u32, max_expanded: u64) -> Self {
        let head = &bytes[..bytes.len().min(1024)];
        if head.windows(5).any(|window| window == b"%PDF-") {
            let largest_part = pdf_largest_stream(bytes, max_expanded);
            let pages = if largest_part > max_expanded { 0 } else {
                lopdf::Document::load_metadata_mem(bytes).map(|metadata| u64::from(metadata.page_count)).unwrap_or(0)
            };
            Self { pages, largest_part, largest_dimensions: (0, 0) }
        } else if bytes.starts_with(b"PK\x03\x04") {
            Self { pages: 0, largest_part: zip_largest_entry(bytes, max_expanded), largest_dimensions: (0, 0) }
        } else if bytes.starts_with(b"GIF8") {
            gif_shape(bytes, max_pages)
        } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
            tiff_shape(bytes, max_pages)
        } else if bytes.get(4..8) == Some(b"ftyp") {
            match heif::probe(bytes) {
                Ok(info) => Self {
                    pages: 1,
                    largest_part: u64::from(info.width) * u64::from(info.height) * u64::from(info.color_type.bytes_per_pixel()),
                    largest_dimensions: (u64::from(info.width), u64::from(info.height)),
                },
                Err(_) => Self { pages: 1, largest_part: 0, largest_dimensions: (0, 0) },
            }
        } else {
            let (largest_part, largest_dimensions) = raster_size(bytes);
            Self { pages: 1, largest_part, largest_dimensions }
        }
    }
}

fn inflated_len(reader: impl Read, max_expanded: u64) -> u64 {
    let mut limited = reader.take(max_expanded + 1);
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0;
    while let Ok(read @ 1..) = limited.read(&mut buffer) {
        total += read as u64;
    }
    total
}

fn pdf_largest_stream(bytes: &[u8], max_expanded: u64) -> u64 {
    let mut largest = 0;
    for keyword in memchr::memmem::find_iter(bytes, b"stream") {
        let cursor = keyword + 6;
        if keyword >= 3 && &bytes[keyword - 3..keyword] == b"end" { continue; }
        let mut start = cursor;
        if bytes.get(start) == Some(&b'\r') { start += 1; }
        if bytes.get(start) == Some(&b'\n') { start += 1; }
        let Some(&[method, flags]) = bytes.get(start..start + 2) else { continue };
        if method & 0x0F != 8 || (u16::from(method) << 8 | u16::from(flags)) % 31 != 0 { continue; }
        largest = largest.max(inflated_len(ZlibDecoder::new(&bytes[start..]), max_expanded));
        if largest > max_expanded { break; }
    }
    largest
}

fn zip_largest_entry(bytes: &[u8], max_expanded: u64) -> u64 {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else { return 0 };
    let mut largest = 0;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else { continue };
        largest = largest.max(inflated_len(entry, max_expanded));
        if largest > max_expanded { break; }
    }
    largest
}

fn gif_shape(bytes: &[u8], max_pages: u32) -> Shape {
    let Some(screen) = bytes.get(6..13) else { return Shape { pages: 0, largest_part: 0, largest_dimensions: (0, 0) } };
    let width = u64::from(u16::from_le_bytes([screen[0], screen[1]]));
    let height = u64::from(u16::from_le_bytes([screen[2], screen[3]]));
    let largest_part = width * height * 4;
    let mut position = 13 + color_table_len(screen[4]);
    let mut pages = 0;
    while pages <= u64::from(max_pages) {
        match bytes.get(position) {
            Some(0x21) => position = skip_sub_blocks(bytes, position + 2),
            Some(0x2C) => {
                let Some(&packed) = bytes.get(position + 9) else { break };
                pages += 1;
                position = skip_sub_blocks(bytes, position + 10 + color_table_len(packed) + 1);
            }
            _ => break,
        }
    }
    Shape { pages, largest_part, largest_dimensions: (width, height) }
}

fn color_table_len(packed: u8) -> usize {
    if packed & 0x80 == 0 { 0 } else { 3 << ((packed & 0x07) + 1) }
}

fn skip_sub_blocks(bytes: &[u8], mut position: usize) -> usize {
    while let Some(&length) = bytes.get(position) {
        position += 1 + usize::from(length);
        if length == 0 { break; }
    }
    position
}

fn tiff_shape(bytes: &[u8], max_pages: u32) -> Shape {
    let mut shape = Shape { pages: 0, largest_part: 0, largest_dimensions: (0, 0) };
    let Ok(mut decoder) = tiff::decoder::Decoder::new(Cursor::new(bytes)) else { return shape };
    loop {
        shape.pages += 1;
        if let (Ok((width, height)), Ok(color)) = (decoder.dimensions(), decoder.colortype()) {
            let bits = u64::from(color.bit_depth()) * u64::from(color.num_samples());
            shape.largest_part = shape.largest_part.max((u64::from(width) * u64::from(height) * bits).div_ceil(8));
            let (largest_width, largest_height) = shape.largest_dimensions;
            if u64::from(width).max(u64::from(height)) > largest_width.max(largest_height) {
                shape.largest_dimensions = (u64::from(width), u64::from(height));
            }
        }
        if shape.pages > u64::from(max_pages) || !decoder.more_images() || decoder.next_image().is_err() { break; }
    }
    shape
}

fn raster_size(bytes: &[u8]) -> (u64, (u64, u64)) {
    use image::ImageDecoder;
    let Ok(mut reader) = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() else { return (0, (0, 0)) };
    reader.no_limits();
    reader.into_decoder()
        .map(|decoder| {
            let (width, height) = decoder.dimensions();
            (decoder.total_bytes(), (u64::from(width), u64::from(height)))
        })
        .unwrap_or((0, (0, 0)))
}

struct Clock {
    published: Mutex<Option<Vec<PathBuf>>>,
    pages: Mutex<Option<(usize, usize)>>,
}

thread_local! {
    static CLOCK: RefCell<Option<Arc<Clock>>> = const { RefCell::new(None) };
}

#[derive(Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn cancel(&self) { self.0.store(true, Ordering::Release) }
    pub fn is_cancelled(&self) -> bool { self.0.load(Ordering::Acquire) }
    pub fn same_as(&self, other: &CancelFlag) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

/// True once the job on this thread was cancelled or ran out of time, so helpers it starts should stop.
pub fn job_stopped() -> bool {
    CLOCK.with(|clock| clock.borrow().as_ref().is_some_and(|clock| clock.published.lock().unwrap_or_else(PoisonError::into_inner).is_none()))
}

/// Records how many pages of the file on this thread are done, so a stop can say where it stopped and the view can show it.
pub fn report_pages(done: usize, total: usize) {
    let Some(clock) = CLOCK.with(|clock| clock.borrow().clone()) else { return };
    *clock.pages.lock().unwrap_or_else(PoisonError::into_inner) = Some((done, total));
    if !job_stopped() { crate::kit::common::batch_runner::report_progress(done, total) }
}

/// "Stopped at page 3 of 9" once a file has reported its pages.
pub(crate) fn stopped_at(done: usize, total: usize) -> String {
    format!("Stopped at page {} of {}", count_label((done + 1).min(total) as u64), count_label(total as u64))
}

/// What a file stopped at its time limit says once it has reported its pages.
pub(crate) fn file_time_limit_message(input: &Path, done: usize, total: usize, saved: usize) -> String {
    let advice = match Format::for_path(input) {
        Format::Image => String::new(),
        format => format!(" Split it into smaller {}s, then try again.", format.noun()),
    };
    format!("{}: it reached the time limit for one file. {}{advice}", stopped_at(done, total), saved_label(saved))
}

fn stopped_error() -> io::Error { io::Error::new(io::ErrorKind::Interrupted, "Processing was stopped.") }

pub trait StoppableHelper {
    /// Runs a helper like `Command::output`, but terminates it as soon as the job that started it is stopped.
    fn output_until_stopped(&mut self) -> io::Result<Output>;
}

impl StoppableHelper for Command {
    fn output_until_stopped(&mut self) -> io::Result<Output> {
        if job_stopped() { return Err(stopped_error()); }
        let mut child = self.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe { let _ = pipe.read_to_end(&mut bytes); }
                bytes
            })
        }
        let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
        let status = loop {
            if let Some(status) = child.try_wait()? { break status; }
            if job_stopped() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(stopped_error());
            }
            std::thread::sleep(STOP_POLL);
        };
        Ok(Output { status, stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() })
    }
}

pub fn publish_within_time(publish: impl FnOnce() -> io::Result<PathBuf>) -> io::Result<PathBuf> {
    let Some(clock) = CLOCK.with(|clock| clock.borrow().clone()) else { return publish() };
    let mut published = clock.published.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(paths) = published.as_mut() else {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "The time limit was reached before this output was saved."));
    };
    let path = publish()?;
    paths.push(path.clone());
    Ok(path)
}

/// Removes outputs an unfinished output set published. Once the job on this thread was
/// stopped, the runner has reported its saved outputs, so they are kept. The lock makes
/// a stop either see these outputs gone or keep them all.
pub fn withdraw_published(paths: &[PathBuf]) {
    if paths.is_empty() { return; }
    let Some(clock) = CLOCK.with(|clock| clock.borrow().clone()) else {
        for path in paths { let _ = std::fs::remove_file(path); }
        return;
    };
    let mut published = clock.published.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(saved) = published.as_mut() else { return };
    saved.retain(|path| !paths.contains(path));
    for path in paths { let _ = std::fs::remove_file(path); }
}

// A thread cannot be killed, so a stopped job runs on detached while its helpers are terminated and every later publish is refused.
fn run_timed<F>(input: PathBuf, max_duration: Duration, remedy: PageRemedy, cancel: &CancelFlag, job: F) -> JobOutcome
where
    F: FnOnce() -> JobOutcome + Send + 'static,
{
    let clock = Arc::new(Clock { published: Mutex::new(Some(Vec::new())), pages: Mutex::new(None) });
    let worker_clock = Arc::clone(&clock);
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("toolbox-job".into()).spawn(move || {
        CLOCK.with(|clock| *clock.borrow_mut() = Some(worker_clock));
        let _ = sender.send(job());
    });
    if let Err(error) = spawned {
        return JobOutcome::failure(input, ToolError::processing(format!("Could not start processing: {error}")));
    }
    enum Stopped { Cancelled, TimedOut, Vanished }
    let deadline = Instant::now() + max_duration;
    let ended = loop {
        if cancel.is_cancelled() { break receiver.try_recv().map_err(|_| Stopped::Cancelled); }
        let left = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(left.min(STOP_POLL)) {
            Ok(outcome) => break Ok(outcome),
            Err(RecvTimeoutError::Timeout) if left.is_zero() => break Err(Stopped::TimedOut),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break Err(Stopped::Vanished),
        }
    };
    let saved = || clock.published.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_default();
    match ended {
        Ok(outcome) => outcome,
        Err(Stopped::Cancelled) => {
            let saved = saved();
            // Waiting lets the job see the stop, end its helper and drop its unpublished reservations with their temporary files.
            let _ = receiver.recv_timeout(CANCEL_GRACE);
            let message = format!("Cancelled while it was running. {}", saved_label(saved.len()));
            JobOutcome::failure_with_outputs(input, saved, ToolError::cancelled(message))
        }
        Err(Stopped::TimedOut) => {
            let saved = saved();
            let pages = *clock.pages.lock().unwrap_or_else(PoisonError::into_inner);
            let message = match pages {
                Some((done, total)) if total > 0 => file_time_limit_message(&input, done, total, saved.len()),
                _ => format!("Took longer than {} and was stopped. {}", duration_label(max_duration), saved_label(saved.len())),
            };
            let error = ToolError::limit_exceeded(LimitKind::Time, message);
            // A tool that sends long PDFs to Split PDF does so for a PDF that ran out of time too.
            let error = match remedy {
                PageRemedy::SplitThen(verb) if pages.is_none() && matches!(Format::for_path(&input), Format::Pdf) => {
                    let message = format!("{} Split it, then {verb} the parts.", error.message);
                    ToolError { message, ..error }.with_pointer(OutcomePointer::Tool { tool_id: SPLIT_PDF_TOOL_ID.into() })
                }
                _ => error,
            };
            JobOutcome::failure_with_outputs(input, saved, error)
        }
        Err(Stopped::Vanished) => {
            let saved = saved();
            let message = format!("Processing stopped unexpectedly. {}", saved_label(saved.len()));
            JobOutcome::failure_with_outputs(input, saved, ToolError::processing(message))
        }
    }
}

fn saved_label(count: usize) -> String {
    match count {
        0 => "Nothing was saved.".to_string(),
        1 => "1 part was saved before it stopped.".to_string(),
        count => format!("{count} parts were saved before it stopped."),
    }
}

pub(crate) fn bytes_label(bytes: u64) -> String {
    match bytes {
        bytes if bytes >= GB && bytes % GB == 0 => format!("{} GB", count_label(bytes / GB)),
        bytes if bytes >= MB && bytes % MB == 0 => format!("{} MB", count_label(bytes / MB)),
        bytes if bytes >= 1_000 && bytes % 1_000 == 0 => format!("{} KB", count_label(bytes / 1_000)),
        bytes => format!("{} bytes", count_label(bytes)),
    }
}

pub(crate) fn duration_label(duration: Duration) -> String {
    let plural = |count: u128, unit: &str| if count == 1 { format!("1 {unit}") } else { format!("{count} {unit}s") };
    match duration.as_millis() {
        millis if millis >= 60_000 && millis % 60_000 == 0 => plural(millis / 60_000, "minute"),
        millis if millis >= 1_000 && millis % 1_000 == 0 => plural(millis / 1_000, "second"),
        millis => plural(millis, "millisecond"),
    }
}

pub(crate) fn count_label(count: u64) -> String {
    let digits = count.to_string();
    let mut label = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 { label.push(','); }
        label.push(digit);
    }
    label
}

#[cfg(test)]
pub mod fixtures {
    use std::io::Write;

    // Fixed-Huffman deflate of a zero byte followed by length-258, distance-1 copies: about 13 bits per 258 bytes.
    pub fn zlib_of_zeros(len: u64) -> Vec<u8> {
        let mut bits = BitWriter::default();
        bits.push(0b1, 1);
        bits.push(0b01, 2);
        bits.push_code(0b0011_0000, 8);
        let copies = (len.saturating_sub(1)).div_ceil(258);
        for _ in 0..copies {
            bits.push_code(0b1100_0101, 8);
            bits.push_code(0, 5);
        }
        bits.push_code(0, 7);
        let mut stream = vec![0x78, 0x01];
        stream.extend(bits.finish());
        let zeros = 1 + 258 * copies;
        stream.extend_from_slice(&((((zeros % 65_521) as u32) << 16) | 1).to_be_bytes());
        stream
    }

    #[derive(Default)]
    struct BitWriter { bytes: Vec<u8>, current: u8, filled: u8 }

    impl BitWriter {
        fn push(&mut self, value: u32, count: u8) {
            for bit in 0..count {
                self.current |= (((value >> bit) & 1) as u8) << self.filled;
                self.filled += 1;
                if self.filled == 8 { self.bytes.push(self.current); self.current = 0; self.filled = 0; }
            }
        }

        fn push_code(&mut self, code: u32, count: u8) {
            for bit in (0..count).rev() { self.push((code >> bit) & 1, 1); }
        }

        fn finish(mut self) -> Vec<u8> {
            if self.filled > 0 { self.bytes.push(self.current); }
            self.bytes
        }
    }

    pub fn zip_with_deflated(name: &str, zlib: &[u8], expanded: u32) -> Vec<u8> {
        let deflated = &zlib[2..zlib.len() - 4];
        let header = |signature: u32, central: bool| {
            let mut bytes = signature.to_le_bytes().to_vec();
            if central { bytes.extend_from_slice(&20u16.to_le_bytes()); }
            for value in [20u16, 0, 8, 0, 0] { bytes.extend_from_slice(&value.to_le_bytes()); }
            for value in [0u32, deflated.len() as u32, expanded] { bytes.extend_from_slice(&value.to_le_bytes()); }
            bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            if central { bytes.extend_from_slice(&[0; 14]); }
            bytes.extend_from_slice(name.as_bytes());
            bytes
        };
        let mut zip = header(0x0403_4b50, false);
        zip.extend_from_slice(deflated);
        let central_at = zip.len() as u32;
        let central = header(0x0201_4b50, true);
        let central_len = central.len() as u32;
        zip.extend(central);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        for value in [0u16, 0, 1, 1] { zip.extend_from_slice(&value.to_le_bytes()); }
        for value in [central_len, central_at] { zip.extend_from_slice(&value.to_le_bytes()); }
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip
    }

    pub fn pdf_with_stream(stream: &[u8]) -> Vec<u8> {
        let mut pdf = Vec::new();
        write!(pdf, "%PDF-1.7\n1 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n", stream.len()).unwrap();
        pdf.extend_from_slice(stream);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
        pdf
    }

    pub fn png_header(width: u32, height: u32) -> Vec<u8> {
        let chunk = |kind: &[u8], data: &[u8]| {
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
            chunk.extend_from_slice(kind);
            chunk.extend_from_slice(data);
            chunk.extend_from_slice(&crc.sum().to_be_bytes());
            chunk
        };
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &header));
        png.extend(chunk(b"IDAT", &zlib_of_zeros(1)));
        png.extend(chunk(b"IEND", &[]));
        png
    }

    pub fn gif_with_frames(width: u16, height: u16, frames: usize) -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF]);
        for _ in 0..frames {
            gif.extend_from_slice(&[0x21, 0xF9, 4, 0, 10, 0, 0, 0]);
            gif.push(0x2C);
            gif.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0, 0]);
            gif.extend_from_slice(&[2, 2, 0x44, 0x01, 0]);
        }
        gif.push(0x3B);
        gif
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::kit::contracts::{native_capabilities, ErrorKind, OutcomeState};
    use crate::kit::common::batch_runner::{report_progress_to, FileEvent, Sink};
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::io::{Seek, Write};
    use std::time::Instant;

    fn sandbox(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("toolbox-limits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn small() -> ToolLimits {
        ToolLimits { max_bytes: 10 * MB, max_pages: Some(3), max_expanded_bytes: 1_000, max_duration: Duration::from_secs(5), time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer }
    }

    fn limit_of(result: Result<(), ToolError>) -> Option<LimitKind> {
        match result {
            Err(ToolError { kind: ErrorKind::LimitExceeded { limit }, .. }) => Some(limit),
            Err(error) => panic!("expected a limit, got {error:?}"),
            Ok(()) => None,
        }
    }

    #[test]
    fn every_registered_command_records_limits_and_pages_only_where_files_have_pages() {
        for capability in native_capabilities() {
            let limits = recorded(&capability.command).unwrap_or_else(|| panic!("{} has no recorded limits", capability.command));
            // A creation tool takes no file but makes pages, so it caps the pages it makes.
            let paged = capability.input_cardinality == crate::kit::contracts::InputCardinality::None
                || capability.accepted_extensions.iter().any(|extension| matches!(extension.as_str(), ".pdf" | ".gif" | ".tif" | ".tiff"));
            assert_eq!(limits.max_pages.is_some(), paged, "{}", capability.command);
            assert_eq!(limits.max_duration, FIVE_MINUTES, "{}", capability.command);
        }
        assert_eq!(recorded("compress_files"), Some(ToolLimits { max_bytes: NO_SIZE_LIMIT, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::from_secs(10 * 60), max_side: None, page_remedy: PageRemedy::SplitThen("compress") }));
        assert_eq!(recorded("pdf_to_epub"), Some(ToolLimits { max_bytes: GB, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::SplitEach("convert") }));
        assert_eq!(recorded("split_pdf").map(|limits| limits.page_remedy), Some(PageRemedy::UseFewer));
        assert_eq!(recorded("compress_images"), None, "Compress Images is retired into compress_files");
        assert_eq!(recorded("export_image_edit_stack"), Some(ToolLimits { max_bytes: 250 * MB, max_pages: Some(1_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: Some(16_384), page_remedy: PageRemedy::UseFewer }));
        for capability in native_capabilities() {
            let max_side = recorded(&capability.command).and_then(|limits| limits.max_side);
            assert_eq!(max_side.is_some(), capability.command == "export_image_edit_stack", "{} should not cap the side", capability.command);
        }
        assert_eq!(recorded("extract_gif_frames").and_then(|limits| limits.max_pages), Some(1_000));
        assert_eq!(recorded("images_to_pdf").and_then(|limits| limits.max_pages), Some(MAX_IMAGE_PAGES));
        assert_eq!(recorded("convert_images").and_then(|limits| limits.max_pages), Some(MAX_IMAGE_PAGES));
        assert_eq!(MAX_IMAGE_PAGES, 1_000);
        assert_eq!(recorded("create_formatted_pdf"), Some(ToolLimits { max_bytes: 50 * MB, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer }));
        assert_eq!(recorded("unknown"), None);
        for capability in native_capabilities() {
            let limits = recorded(&capability.command).unwrap();
            // Only Compress, the tool for files that are too big, takes a file of any size and gives large files more time.
            let compress = capability.command == "compress_files";
            assert_eq!(limits.max_bytes == NO_SIZE_LIMIT, compress, "{}", capability.command);
            assert_eq!(limits.time_per_gb > Duration::ZERO, compress, "{}", capability.command);
        }
    }

    #[test]
    fn compress_gives_each_started_gigabyte_more_time_and_other_tools_a_fixed_time() {
        let compress = recorded("compress_files").unwrap();
        assert_eq!(compress.duration_for(0), FIVE_MINUTES);
        assert_eq!(compress.duration_for(GB / 2), Duration::from_secs(15 * 60));
        assert_eq!(compress.duration_for(GB), Duration::from_secs(15 * 60));
        assert_eq!(compress.duration_for(1_570_000_000), Duration::from_secs(25 * 60));
        assert_eq!(duration_label(compress.duration_for(1_570_000_000)), "25 minutes");
        assert_eq!(compress.duration_for(u64::MAX), FIVE_MINUTES + Duration::from_secs(10 * 60) * 1_000, "the extra time is capped, not overflowed");
        assert_eq!(recorded("split_pdf").unwrap().duration_for(5 * GB), FIVE_MINUTES);
    }

    #[test]
    fn a_job_gets_the_time_its_input_size_earns() {
        let root = sandbox("timed-by-size");
        let input = root.join("photo.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let limits = ToolLimits { max_duration: Duration::from_millis(100), time_per_gb: Duration::from_millis(900), ..small() };
        let outcome = limits.run_each(input.clone(), &CancelFlag::default(), |input| {
            std::thread::sleep(Duration::from_millis(300));
            JobOutcome::succeeded(input, Vec::new(), "done")
        });
        assert!(outcome.error().is_none(), "one started gigabyte adds 900 ms: {:?}", outcome.error());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_past_its_time_limit_points_to_split_pdf_when_the_tool_sends_long_pdfs_there() {
        let root = sandbox("timed-split");
        let limits = ToolLimits { max_duration: Duration::from_millis(100), page_remedy: PageRemedy::SplitThen("compress"), ..small() };
        let slow = |input| { std::thread::sleep(Duration::from_millis(400)); JobOutcome::succeeded(input, Vec::new(), "done") };
        let pdf = root.join("scan.pdf");
        std::fs::write(&pdf, b"%PDF-1.7\n").unwrap();
        let error = limits.run_each(pdf, &CancelFlag::default(), slow).error().cloned().unwrap();
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::Time });
        assert_eq!(error.message, "Took longer than 100 milliseconds and was stopped. Nothing was saved. Split it, then compress the parts.");
        assert_eq!(error.pointer, Some(OutcomePointer::Tool { tool_id: SPLIT_PDF_TOOL_ID.into() }));
        let photo = root.join("photo.jpg");
        std::fs::write(&photo, b"\xFF\xD8").unwrap();
        let error = limits.run_each(photo, &CancelFlag::default(), slow).error().cloned().unwrap();
        assert_eq!(error.message, "Took longer than 100 milliseconds and was stopped. Nothing was saved.", "an image cannot be split");
        assert_eq!(error.pointer, None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pdf_past_one_gigabyte_is_measured_without_reading_it_into_memory() {
        let root = sandbox("mapped");
        // A sparse gigabyte, then a stream that expands past the limit: the scan has to reach it, and the size alone refuses nothing.
        let large = root.join("large.pdf");
        let mut file = std::fs::File::create(&large).unwrap();
        file.write_all(b"%PDF-1.7\n").unwrap();
        file.set_len(GB + 1).unwrap();
        file.seek(io::SeekFrom::End(0)).unwrap();
        file.write_all(&pdf_with_stream(&zlib_of_zeros(500 * MB + 1))[9..]).unwrap();
        drop(file);
        let compress = recorded("compress_files").unwrap();
        let before = allocated();
        let result = compress.check(&large);
        let allocated = allocated() - before;
        assert_eq!(limit_of(result), Some(LimitKind::Decompression), "the expansion guard still fires past the old size cap");
        assert!(allocated < 16 * MB, "the check allocated {allocated} bytes for a file of {} bytes", GB);
        assert_eq!(limit_of(recorded("split_pdf").unwrap().check(&large)), Some(LimitKind::FileSize), "other PDF tools keep their 1 GB cap");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_empty_file_maps_to_no_bytes() {
        let root = sandbox("mapped-empty");
        let empty = root.join("empty.pdf");
        std::fs::write(&empty, b"").unwrap();
        assert!(map_file(&empty).unwrap().is_empty());
        assert!(map_file(&root.join("missing.pdf")).is_err());
        assert_eq!(limit_of(recorded("compress_files").unwrap().check(&empty)), None);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Bytes this thread has asked the allocator for, so a test can show a check holds no copy of the file.
    fn allocated() -> u64 { ALLOCATED.with(Cell::get) }

    thread_local! { static ALLOCATED: Cell<u64> = const { Cell::new(0) }; }

    struct CountingAllocator;

    // SAFETY: every call is passed straight to the system allocator; the count is a plain thread-local with no destructor.
    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATED.try_with(|count| count.set(count.get() + layout.size() as u64));
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATED.try_with(|count| count.set(count.get() + layout.size() as u64));
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let _ = ALLOCATED.try_with(|count| count.set(count.get() + new_size as u64));
            unsafe { System.realloc(ptr, layout, new_size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) { unsafe { System.dealloc(ptr, layout) } }
    }

    #[global_allocator]
    static COUNTING: CountingAllocator = CountingAllocator;

    #[test]
    fn convert_to_pdf_records_limits_for_each_family() {
        let text = ToolLimits { max_bytes: 50 * MB, max_pages: Some(5_000), max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer };
        let packaged = ToolLimits { max_bytes: 250 * MB, ..text };
        for name in ["notes.txt", "notes.log", "README.MD", "notes.markdown", "page.html", "page.htm", "letter.rtf", "table.csv", "table.tsv"] {
            assert_eq!(convert_to_pdf(Path::new(name)), text, "{name}");
        }
        for name in ["report.docx", "report.odt", "sheet.xlsx", "sheet.ods", "deck.pptx", "deck.odp", "book.EPUB", "book.mobi", "old.doc", "old.XLS", "old.ppt"] {
            assert_eq!(convert_to_pdf(Path::new(name)), packaged, "{name}");
        }
        assert_eq!(convert_to_pdf(Path::new("already.pdf")), recorded("convert_to_pdf").unwrap());
    }

    #[test]
    fn made_pages_are_held_to_the_page_limit() {
        let limits = convert_to_pdf(Path::new("notes.txt"));
        assert!(limits.check_made_pages(5_000).is_ok());
        let error = limits.check_made_pages(5_001);
        assert_eq!(limit_of(error.clone()), Some(LimitKind::PageCount));
        assert_eq!(error.unwrap_err().message, "Would make more than 5,000 pages, over the limit for one PDF. Split it into smaller files and try again.");
        assert!(IMAGE.check_made_pages(1_000_000).is_ok());
    }

    #[test]
    fn creation_tools_record_their_input_and_made_limits() {
        assert_eq!(MADE_IMAGES, MadeLimits { max_parts: 1_000, max_image_bytes: 2 * GB });
        for command in ["generate_icon_set", "create_gif"] {
            assert_eq!(recorded(command), Some(IMAGE), "{command}");
        }
        for command in ["extract_gif_frames", "process_tiff_pages"] {
            assert_eq!(recorded(command), Some(PAGED_IMAGE), "{command}");
        }
        assert_eq!(IMAGE, ToolLimits { max_bytes: 250 * MB, max_pages: None, max_expanded_bytes: 500 * MB, max_duration: FIVE_MINUTES, time_per_gb: Duration::ZERO, max_side: None, page_remedy: PageRemedy::UseFewer });
        assert_eq!(PAGED_IMAGE, ToolLimits { max_pages: Some(1_000), ..IMAGE });

        let gif = Made { noun: "GIF", parts: "frames" };
        assert!(MADE_IMAGES.check_parts(1_000, gif).is_ok());
        let parts = MADE_IMAGES.check_parts(1_001, gif);
        assert_eq!(limit_of(parts.clone()), Some(LimitKind::PageCount));
        assert_eq!(parts.unwrap_err().message, "More than 1,000 frames, over the limit for one GIF. Use fewer frames and try again.");
        assert!(MADE_IMAGES.check_image_bytes(2 * GB, gif).is_ok());
        let bytes = MADE_IMAGES.check_image_bytes(2 * GB + 1, Made { noun: "TIFF", parts: "pages" });
        assert_eq!(limit_of(bytes.clone()), Some(LimitKind::OutputSize));
        assert_eq!(bytes.unwrap_err().message, "Would make more than 2 GB of image data, over the limit for one TIFF. Use fewer or smaller pages and try again.");
    }

    #[test]
    fn messages_state_the_recorded_values_in_plain_units() {
        assert_eq!(bytes_label(GB), "1 GB");
        assert_eq!(bytes_label(250 * MB), "250 MB");
        assert_eq!(bytes_label(1_234), "1,234 bytes");
        assert_eq!(duration_label(FIVE_MINUTES), "5 minutes");
        assert_eq!(duration_label(Duration::from_millis(40)), "40 milliseconds");
        assert_eq!(count_label(5_000), "5,000");
        assert_eq!(count_label(1_000_000), "1,000,000");
    }

    #[test]
    fn zlib_fixture_inflates_to_the_requested_length() {
        let mut inflated = Vec::new();
        ZlibDecoder::new(&zlib_of_zeros(10_000)[..]).read_to_end(&mut inflated).unwrap();
        assert!(inflated.len() >= 10_000 && inflated.len() < 10_000 + 258);
        assert!(inflated.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn each_format_is_measured_against_its_expansion_and_page_limits() {
        let root = sandbox("formats");
        let write = |name: &str, bytes: &[u8]| { let path = root.join(name); std::fs::write(&path, bytes).unwrap(); path };
        let limits = small();

        assert_eq!(limit_of(limits.check(&write("small.pdf", &pdf_with_stream(&zlib_of_zeros(700))))), None);
        assert_eq!(limit_of(limits.check(&write("bomb.pdf", &pdf_with_stream(&zlib_of_zeros(1_100))))), Some(LimitKind::Decompression));

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&[b'a'; 1_100]).unwrap();
        let zip = zip.finish().unwrap().into_inner();
        assert_eq!(limit_of(limits.check(&write("bomb.docx", &zip))), Some(LimitKind::Decompression));

        assert_eq!(limit_of(limits.check(&write("wide.png", &png_header(16, 15)))), None);
        assert_eq!(limit_of(limits.check(&write("wide-renamed.webp", &png_header(16, 16)))), Some(LimitKind::Decompression));

        assert_eq!(limit_of(limits.check(&write("three.gif", &gif_with_frames(4, 4, 3)))), None);
        assert_eq!(limit_of(limits.check(&write("four.gif", &gif_with_frames(4, 4, 4)))), Some(LimitKind::PageCount));
        assert_eq!(limit_of(limits.check(&write("large.gif", &gif_with_frames(16, 16, 1)))), Some(LimitKind::Decompression));

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor).unwrap();
            for _ in 0..4 { encoder.write_image::<tiff::encoder::colortype::Gray8>(2, 2, &[0; 4]).unwrap(); }
        }
        assert_eq!(limit_of(limits.check(&write("four.tiff", cursor.get_ref()))), Some(LimitKind::PageCount));

        let message = limits.check(&write("four-frames.gif", &gif_with_frames(4, 4, 4))).unwrap_err().message;
        assert_eq!(message, "More than 3 frames, over the limit for one GIF. Use fewer frames and try again.");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_job_past_its_time_limit_reports_saved_parts_and_cannot_publish_more() {
        let root = sandbox("timed");
        let input = root.join("slow.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let (first, late) = (root.join("slow-1.txt"), root.join("slow-2.txt"));
        let (late_sender, late_result) = mpsc::channel();
        let limits = ToolLimits { max_duration: Duration::from_millis(100), ..small() };
        let started = Instant::now();
        let outcome = limits.run_each(input.clone(), &CancelFlag::default(), {
            let (first, late) = (first.clone(), late.clone());
            move |input| {
                publish_within_time(|| std::fs::write(&first, b"1").map(|()| first.clone())).unwrap();
                std::thread::sleep(Duration::from_millis(400));
                let _ = late_sender.send(publish_within_time(|| std::fs::write(&late, b"2").map(|()| late.clone())));
                JobOutcome::succeeded(input, vec![first, late], "done")
            }
        });

        assert!(started.elapsed() < Duration::from_millis(350), "the runner answers at the limit, not when the job ends");
        match &outcome.state {
            OutcomeState::Failed { output_paths, error } => {
                assert_eq!(output_paths, &vec![first.clone()]);
                assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::Time });
                assert_eq!(error.message, "Took longer than 100 milliseconds and was stopped. 1 part was saved before it stopped.");
            }
            state => panic!("expected a time limit failure, got {state:?}"),
        }
        assert!(late_result.recv().unwrap().is_err(), "a publish after the limit is refused");
        assert!(!late.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_output_set_failing_after_the_time_limit_keeps_the_parts_reported_as_saved() {
        use crate::kit::common::{OutputLocation, OutputNaming, OutputSet};
        let root = sandbox("timed-set");
        let input = root.join("slow.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let (ended_sender, ended) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let limits = ToolLimits { max_duration: Duration::from_secs(2), ..small() };
        let outcome = limits.run_each(input.clone(), &CancelFlag::default(), move |input| {
            let mut set = OutputSet::new();
            let part = |suffix: &str| {
                let reservation = OutputNaming::reserve_destination(&input, &OutputLocation::AlongsideInput, suffix, "pdf").unwrap();
                std::fs::write(reservation.path(), b"part").unwrap();
                reservation
            };
            set.publish(part("-part-1")).unwrap();
            let _ = released.recv();
            let late = set.publish(part("-part-2"));
            drop(set);
            let _ = ended_sender.send(late.is_err());
            JobOutcome::failure(input, ToolError::processing("a later part failed"))
        });

        release.send(()).unwrap();
        assert_eq!(outcome.output_paths(), [root.join("slow-part-1.pdf")]);
        assert_eq!(outcome.error().unwrap().kind, ErrorKind::LimitExceeded { limit: LimitKind::Time });
        assert!(ended.recv().unwrap(), "the part after the limit is refused");
        assert_eq!(std::fs::read(root.join("slow-part-1.pdf")).unwrap(), b"part", "the saved part survives the failed set");
        assert!(!root.join("slow-part-2.pdf").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_output_set_failing_within_the_time_limit_is_removed_and_not_reported() {
        use crate::kit::common::{OutputLocation, OutputNaming, OutputSet};
        let root = sandbox("failed-set");
        let input = root.join("quick.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let outcome = small().run_each(input.clone(), &CancelFlag::default(), move |input| {
            let mut set = OutputSet::new();
            let reservation = OutputNaming::reserve_destination(&input, &OutputLocation::AlongsideInput, "-part-1", "pdf").unwrap();
            std::fs::write(reservation.path(), b"part").unwrap();
            set.publish(reservation).unwrap();
            drop(set);
            JobOutcome::failure(input, ToolError::processing("a later part failed"))
        });

        assert!(outcome.output_paths().is_empty());
        assert_eq!(outcome.error().unwrap().message, "a later part failed");
        assert!(!root.join("quick-part-1.pdf").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_job_ends_its_helper_reports_saved_parts_and_cannot_publish_more() {
        let root = sandbox("cancelled");
        let input = root.join("slow.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let (first, late) = (root.join("slow-1.txt"), root.join("slow-2.txt"));
        let (helper_sender, helper_result) = mpsc::channel();
        let (late_sender, late_result) = mpsc::channel();
        let cancel = CancelFlag::default();
        let canceller = {
            let cancel = cancel.clone();
            std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(150)); cancel.cancel(); Instant::now() })
        };
        let outcome = small().run_each(input.clone(), &cancel, {
            let (first, late) = (first.clone(), late.clone());
            move |input| {
                publish_within_time(|| std::fs::write(&first, b"1").map(|()| first.clone())).unwrap();
                let _ = helper_sender.send(Command::new("sleep").arg("30").output_until_stopped().map_err(|error| error.kind()));
                let _ = late_sender.send(publish_within_time(|| std::fs::write(&late, b"2").map(|()| late.clone())));
                JobOutcome::succeeded(input, vec![first, late], "done")
            }
        });

        let cancelled_at = canceller.join().unwrap();
        assert!(cancelled_at.elapsed() < Duration::from_secs(2), "the helper is ended, not waited for");
        match &outcome.state {
            OutcomeState::Failed { output_paths, error } => {
                assert_eq!(output_paths, &vec![first.clone()]);
                assert_eq!(error.kind, ErrorKind::Cancelled);
                assert_eq!(error.message, "Cancelled while it was running. 1 part was saved before it stopped.");
            }
            state => panic!("expected a cancelled failure, got {state:?}"),
        }
        assert_eq!(helper_result.recv().unwrap().unwrap_err(), io::ErrorKind::Interrupted);
        assert!(late_result.recv().unwrap().is_err(), "a publish after cancel is refused");
        assert!(!late.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_timed_out_job_says_which_page_it_stopped_at_and_stops_reporting_pages() {
        let root = sandbox("timed-pages");
        let input = root.join("long.pdf");
        std::fs::write(&input, b"%PDF-1.7\n").unwrap();
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink: Sink = {
            let reported = Arc::clone(&reported);
            Arc::new(move |event| if let FileEvent::Progress { completed, total, .. } = event { reported.lock().unwrap().push((completed, total)) })
        };
        let (late_sender, late_done) = mpsc::channel();
        let limits = ToolLimits { max_duration: Duration::from_millis(150), ..small() };
        let outcome = limits.run_each(input.clone(), &CancelFlag::default(), move |input| {
            report_progress_to(0, Some(sink));
            report_pages(0, 480);
            report_pages(211, 480);
            std::thread::sleep(Duration::from_millis(400));
            report_pages(212, 480);
            let _ = late_sender.send(());
            JobOutcome::succeeded(input, Vec::new(), "done")
        });

        let error = outcome.error().expect("the file is stopped at the limit");
        assert_eq!(error.kind, ErrorKind::LimitExceeded { limit: LimitKind::Time });
        assert_eq!(
            error.message,
            "Stopped at page 212 of 480: it reached the time limit for one file. Nothing was saved. Split it into smaller PDFs, then try again.",
        );
        late_done.recv().unwrap();
        assert_eq!(*reported.lock().unwrap(), vec![(0, 480), (211, 480)], "pages after the stop are not reported");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn page_reports_outside_a_timed_job_are_ignored() {
        report_pages(1, 2);
        assert!(!job_stopped());
    }

    #[test]
    fn a_panicking_job_fails_only_its_own_file() {
        let outcome = small().run_each(PathBuf::from("missing.png"), &CancelFlag::default(), |_| panic!("decoder bug"));
        assert!(matches!(outcome.error(), Some(ToolError { kind: ErrorKind::Processing, .. })));
        assert_eq!(outcome.error().unwrap().message, "Processing stopped unexpectedly. Nothing was saved.");
    }
}
