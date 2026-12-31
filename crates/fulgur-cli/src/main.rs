use clap::{Parser, Subcommand, ValueEnum};
use fulgur::asset::AssetBundle;
use fulgur::config::{Margin, PageSize};
use fulgur::engine::Engine;
use fulgur::output::{buffered_output, layout_file_output, stream_file_output};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

mod attachment;
mod plugin;
use fulgur::validation::{PdfA, Targets};

/// Layout engine selectable with `fulgur render --engine`.
///
/// Both values exist in every build so the flag always parses; selecting
/// `raikiri` in a build without the feature is rejected at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum EngineChoice {
    Blitz,
    Raikiri,
}

#[derive(clap::Args, Clone, Copy, Default, PartialEq, Eq)]
struct LayoutLimits {
    /// Maximum DOM nodes for Raikiri layout, including expanded template content.
    #[arg(long, value_name = "N")]
    max_dom_nodes: Option<u64>,

    /// Maximum bytes of CSS cascade output per Raikiri cascade run.
    #[arg(long, value_name = "N")]
    max_cascade_output_bytes: Option<u64>,
}

#[cfg(feature = "raikiri")]
impl LayoutLimits {
    fn renderer<'a>(
        self,
        engine: &'a Engine,
        source: &RenderInput<'_>,
    ) -> fulgur::Result<fulgur::raikiri::Renderer<'a>> {
        let renderer = match source {
            RenderInput::Template => fulgur::raikiri_template_renderer(engine)?,
            _ => fulgur::raikiri_renderer(engine)?,
        };
        if self == Self::default() {
            return Ok(renderer);
        }
        let mut limits = fulgur::raikiri::RenderLimits::builder();
        if let Some(n) = self.max_dom_nodes {
            limits = limits.max_dom_nodes(Some(n));
        }
        if let Some(n) = self.max_cascade_output_bytes {
            limits = limits.max_cascade_output_bytes(Some(n));
        }
        Ok(renderer.with_render_limits(limits.build()))
    }
}

// MiniJinja needs the complete template and JSON. Plain streaming HTML
// bypasses this helper and feeds the layout engine directly.
fn read_stdin_text() -> String {
    std::io::read_to_string(std::io::stdin().lock()).unwrap_or_else(|error| {
        eprintln!("Error reading stdin: {error}");
        std::process::exit(1);
    })
}

fn regular_pdf_resource(
    path: &Path,
    flag: &str,
) -> fulgur::Result<(std::fs::File, std::fs::Metadata)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let reader = options.open(path)?;
    let meta = reader.metadata()?;
    if !meta.is_file() || meta.len() > i32::MAX as u64 {
        return Err(fulgur::Error::Other(format!(
            "{flag} expects a regular file of at most {} bytes: {}",
            i32::MAX,
            path.display()
        )));
    }
    Ok((reader, meta))
}

fn read_cmyk_profile(path: &Path, limit: Option<u64>) -> fulgur::Result<Vec<u8>> {
    use std::io::Read;
    let (mut file, meta) = regular_pdf_resource(path, "--cmyk-profile")?;
    if limit.is_some_and(|max| meta.len() > max) {
        return Err(fulgur::Error::Other(
            "CMYK ICC profile exceeds --max-cmyk-profile-bytes".into(),
        ));
    }
    let mut header = [0; 128];
    if meta.len() < 132 {
        return Err(fulgur::Error::Other("truncated CMYK ICC profile".into()));
    }
    file.read_exact(&mut header)?;
    if u64::from(u32::from_be_bytes(header[..4].try_into().unwrap())) != meta.len()
        || &header[16..20] != b"CMYK"
        || &header[36..40] != b"acsp"
    {
        return Err(fulgur::Error::Other("invalid CMYK ICC header".into()));
    }
    // Reserve once after validating the header. The extra byte detects a
    // growing file without doubling the buffer at the expected length.
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(meta.len() as usize + 1)
        .map_err(std::io::Error::other)?;
    bytes.extend_from_slice(&header);
    let remaining = meta.len() - header.len() as u64;
    file.take(remaining + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(fulgur::Error::Other(
            "CMYK ICC profile changed during reading".into(),
        ));
    }
    Ok(bytes)
}

fn checked_render(
    engine: &Engine,
    source: &RenderInput<'_>,
    (backend, stream, limits): (EngineChoice, bool, LayoutLimits),
    program: &Path,
    archive: Option<PdfA>,
    attachments: &attachment::Attachments,
    out: &mut dyn std::io::Write,
) -> fulgur::Result<()> {
    use fulgur::{
        Validation,
        validation::{Mode, VeraPdf},
    };

    let mut files = attachments.open_all()?;
    let check = Validation {
        archive,
        mode: Mode::Strict,
        verifier: VeraPdf::new(program)?,
        attachments: files
            .iter_mut()
            .map(|(file, input)| (*file, input as &mut dyn std::io::Read))
            .collect(),
    };
    #[cfg(not(feature = "raikiri"))]
    let _ = (stream, limits);
    match backend {
        EngineChoice::Blitz => {
            engine.render_html_checked_to(&source.blitz_html(engine)?, out, check)?;
        }
        #[cfg(feature = "raikiri")]
        EngineChoice::Raikiri => {
            let renderer = limits.renderer(engine, source)?;
            match source {
                RenderInput::StreamingStdin => renderer.render_reader_checked_streaming_to(
                    std::io::stdin().lock(),
                    engine.base_path(),
                    engine.config(),
                    out,
                    check,
                )?,
                RenderInput::File(path) if stream => {
                    renderer.render_checked_streaming_to(path, engine.config(), out, check)?
                }
                RenderInput::File(path) => {
                    renderer.render_checked_to(path, engine.config(), out, check)?
                }
                RenderInput::Template if stream => renderer.render_generated_checked_streaming_to(
                    engine.base_path(),
                    engine.config(),
                    out,
                    check,
                    |input| engine.expand_template_to(input),
                )?,
                RenderInput::Template => renderer.render_html_checked_to(
                    &engine.expand_template()?,
                    engine.base_path(),
                    engine.config(),
                    out,
                    check,
                )?,
                RenderInput::Html(html) => renderer.render_html_checked_to(
                    html,
                    engine.base_path(),
                    engine.config(),
                    out,
                    check,
                )?,
            };
        }
        #[cfg(not(feature = "raikiri"))]
        EngineChoice::Raikiri => unreachable!("feature checked before rendering"),
    }
    Ok(())
}

enum RenderInput<'a> {
    Html(String),
    StreamingStdin,
    Template,
    File(&'a Path),
}

impl RenderInput<'_> {
    fn blitz_html(&self, engine: &Engine) -> fulgur::Result<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self {
            Self::Html(html) => Ok(Cow::Borrowed(html)),
            Self::Template => engine.expand_template().map(Cow::Owned),
            Self::File(path) => Err(fulgur::Error::Other(format!(
                "direct file input {path:?} requires Raikiri"
            ))),
            Self::StreamingStdin => Err(fulgur::Error::Other(
                "stdin streaming requires Raikiri".into(),
            )),
        }
    }
}

/// Forwards `log::warn!` / `log::error!` from `fulgur` (e.g. the unknown
/// CSS page-size keyword diagnostic in `gcpm::page_settings`) to stderr.
///
/// Without a logger installed, `log`'s facade discards every record: the
/// CLI would otherwise silently drop diagnostics the library goes out of
/// its way to emit. This mirrors the existing `eprintln!("Warning: ...")` /
/// `eprintln!("Error: ...")` style used elsewhere in this file rather than
/// pulling in a formatting-heavy crate like `env_logger` for two levels.
struct CliLogger;

impl log::Log for CliLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let label = match record.level() {
                log::Level::Error => "Error",
                _ => "Warning",
            };
            eprintln!("{label}: {}", record.args());
        }
    }

    fn flush(&self) {}
}

static CLI_LOGGER: CliLogger = CliLogger;

/// Installs [`CliLogger`] as the global logger, at `Warn` level. Safe to
/// call even if a logger is somehow already installed (e.g. under a test
/// harness that ran `main` more than once in-process) — `set_logger`
/// failing just means diagnostics keep going wherever they already were.
fn init_logging() {
    if log::set_logger(&CLI_LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

#[cfg(any(unix, windows))]
#[cfg_attr(windows, path = "stdout_windows.rs")]
mod stdout;
#[cfg(any(unix, windows))]
use stdout::StdoutIsolator;

/// A missing redirect can corrupt a PDF pipe. With file output it only
/// affects where parser diagnostics appear.
#[cfg(any(unix, windows))]
fn check_stdout_isolation(to_stdout: bool, isolated: bool) -> bool {
    if to_stdout && !isolated {
        eprintln!(
            "Error: failed to isolate stdout for `-o -` output. \
             Refusing to write PDF bytes without protection — \
             dependency output could corrupt the stream. \
             Retry with `-o <file>` or investigate the environment \
             (check standard handles and open file limits)."
        );
        return false;
    }
    true
}

#[derive(Parser)]
#[command(name = "fulgur", version, about = "HTML to PDF converter")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Commands {
    /// Render HTML to PDF
    #[command(after_long_help = "\
\x1b[1;4mTemplate filters:\x1b[0m

  When using --data, the input HTML is processed as a MiniJinja template.
  The following filters are available:

  \x1b[1mBuilt-in filters (MiniJinja):\x1b[0m
    String:  upper, lower, title, capitalize, trim, replace, split, lines
    List:    first, last, length, reverse, sort, unique, join, slice, batch
    Select:  select, reject, selectattr, rejectattr, map, groupby, chain, zip
    Dict:    items, dictsort, attr
    Type:    int, float, bool, string, list, abs, round, sum, min, max
    Format:  format (printf-style), tojson, pprint, urlencode, indent
    Other:   default (d), safe, escape (e)

  \x1b[1mCustom filters:\x1b[0m
    numformat(spec)  Python-style numeric formatting
      {{ price | numformat(\",\") }}      → 1,234,567       (comma separator)
      {{ price | numformat(\",.2f\") }}   → 1,234,567.89    (comma + 2 decimals)
      {{ rate  | numformat(\".2f\") }}    → 10.50            (2 decimal places)
      {{ seq   | numformat(\"04d\") }}    → 0005             (zero-padded)
")]
    Render {
        /// Input HTML file (omit for --stdin)
        #[arg(required_unless_present = "stdin", conflicts_with = "stdin")]
        input: Option<PathBuf>,

        /// Read HTML from stdin
        #[arg(long)]
        stdin: bool,

        /// Output PDF file path (use "-" for stdout)
        #[arg(short, long)]
        output: PathBuf,

        /// Page size: keyword (A3, A4, A5, B4, B5, JIS-B4, JIS-B5, Letter,
        /// Legal, Ledger) or custom WxH with units
        /// (units mm/cm/in/pt/px; 'x' or space separator),
        /// e.g. 210x297mm or 2352.6ptx3481.39pt.
        /// Takes priority over CSS @page { size }, including orientation:
        /// with --size, CSS @page landscape/portrait is ignored and the page
        /// keeps the orientation implied by the size itself (its own W×H, or a
        /// keyword's portrait default) unless --landscape swaps it. Omit --size
        /// to let CSS @page { size } take effect (falls back to A4 if neither set).
        #[arg(short, long)]
        size: Option<String>,

        /// Landscape orientation (also forces landscape over CSS @page)
        #[arg(short, long)]
        landscape: bool,

        /// PDF title
        #[arg(long)]
        title: Option<String>,

        /// Page margins in mm (CSS shorthand: "20", "20 30", "10 20 30", "10 20 30 40")
        #[arg(long)]
        margin: Option<String>,

        /// Author name (can be specified multiple times)
        #[arg(long = "author")]
        authors: Vec<String>,

        /// Document description
        #[arg(long)]
        description: Option<String>,

        /// Keywords (can be specified multiple times)
        #[arg(long = "keyword")]
        keywords: Vec<String>,

        /// Language code (e.g. ja, en)
        #[arg(long)]
        language: Option<String>,

        /// Creator application name
        #[arg(long)]
        creator: Option<String>,

        /// PDF producer (default: fulgur)
        #[arg(long)]
        producer: Option<String>,

        /// Creation date in ISO 8601 format (e.g. 2026-03-22)
        #[arg(long)]
        creation_date: Option<String>,

        /// Font files to bundle (can be specified multiple times)
        #[arg(long = "font", short = 'f')]
        fonts: Vec<PathBuf>,

        /// CSS files to include (can be specified multiple times)
        #[arg(long = "css")]
        css_files: Vec<PathBuf>,

        /// Image files to bundle (name=path, can be specified multiple times)
        /// Example: --image logo.png=assets/logo.png
        #[arg(long = "image", short = 'i')]
        images: Vec<String>,

        /// MiniJinja JSON data file for template rendering ("-" for stdin, see `fulgur template`)
        #[arg(long = "data", short = 'd')]
        data: Option<PathBuf>,

        /// MiniJinja fuel budget per template expansion (default: unlimited)
        #[arg(long, requires = "data")]
        template_fuel: Option<u64>,

        /// Layout engine (raikiri requires a build with the raikiri feature)
        #[arg(long, value_enum, default_value = "blitz")]
        engine: EngineChoice,

        /// Stream HTML or MiniJinja output and paint finalized pages (Raikiri only).
        /// Use -o - to receive page content as layout finalizes each page.
        #[arg(long)]
        stream: bool,

        #[command(flatten)]
        limits: LayoutLimits,

        /// PDF header version (1.4, 1.5, 1.6, 1.7 or 2.0). Defaults to 1.7
        /// for ordinary output. Must match the selected validation profiles.
        #[arg(long)]
        pdf_version: Option<fulgur::PdfVersion>,

        /// Compress embedded outline fonts and Unicode maps at finalization.
        #[arg(long)]
        pdf_compress_fonts: bool,

        /// Limit PDF image deduplication entries (0 disables, default unlimited).
        #[arg(long, value_name = "N")]
        pdf_image_cache_limit: Option<usize>,

        /// Limit entries per PDF gradient, pattern and graphics state index (0 disables, default unlimited).
        #[arg(long, value_name = "N")]
        pdf_paint_cache_limit: Option<usize>,

        /// Default ICC profile for preserved CMYK samples in native PDF output.
        #[arg(long, value_name = "FILE")]
        cmyk_profile: Option<PathBuf>,

        /// Maximum bytes in the file supplied with --cmyk-profile.
        #[arg(long, value_name = "N")]
        max_cmyk_profile_bytes: Option<u64>,

        /// Development option. Run a trusted veraPDF executable for strict PDF/A and PDF/UA-1 validation.
        #[arg(long)]
        verapdf: Option<PathBuf>,

        /// PDF/A profile (1a, 1b, 2a, 2b, 2u, 3a, 3b, 3u, 4, 4e, 4f). Level A implies tagging.
        #[arg(long, requires = "verapdf")]
        pdf_a: Option<PdfA>,

        #[command(flatten)]
        attachments: attachment::Attachments,

        /// Generate PDF bookmarks (outline) from h1-h6 headings.
        #[arg(long)]
        bookmarks: bool,

        /// Enable Tagged PDF output (structure tree).
        #[arg(long)]
        tagged: bool,

        /// Validate PDF/UA-1 with --verapdf (implies --tagged and --bookmarks).
        #[arg(long = "pdf-ua")]
        pdf_ua: bool,
    },
    /// Inspect a PDF and extract text positions, images, and metadata as JSON
    Inspect {
        /// Input PDF file
        #[arg()]
        input: PathBuf,

        /// Output JSON file (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Template utilities (powered by MiniJinja)
    Template {
        #[command(subcommand)]
        command: TemplateCommands,
    },
    /// List discovered plugins on `$PATH`.
    Plugins,
    /// External plugin: dispatches to `fulgur-<name>` on `$PATH`.
    #[command(external_subcommand)]
    External(Vec<OsString>),
}

#[derive(Subcommand)]
enum TemplateCommands {
    /// Extract JSON Schema from a MiniJinja HTML template.
    /// Analyzes template syntax to infer variable names and types.
    /// With --data, uses actual JSON values for precise type inference.
    Schema {
        /// Input HTML template file
        #[arg()]
        input: PathBuf,

        /// Sample JSON data file for precise type inference (use "-" for stdin)
        #[arg(long = "data", short = 'd')]
        data: Option<PathBuf>,

        /// Output file (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

fn parse_page_size(s: &str) -> PageSize {
    let s = s.trim();
    // The keyword table is `PageSize::from_css_keyword` (CSS Paged Media
    // Level 3 §4.1.1) so `--size` and CSS `@page { size }` always accept the
    // same spellings. Before fulgur-5oav the two lists were maintained
    // separately and both stopped at A4/A3/Letter.
    if let Some(size) = PageSize::from_css_keyword(s) {
        return size;
    }
    parse_custom_size(s).unwrap_or_else(|| {
        eprintln!(
            "Unknown page size '{}', defaulting to A4. \
             Use a keyword ({}) or custom WxH with units \
             (e.g. 210x297mm, 2352.6ptx3481.39pt; units mm/cm/in/pt/px, \
             'x' or space separator), or set the size via CSS \
             @page {{ size }} and omit --size.",
            s,
            PageSize::CSS_KEYWORDS.join(", ")
        );
        PageSize::A4
    })
}

/// Known absolute CSS length units accepted for `--size`. All are two ASCII
/// bytes and none is a prefix of another, so match order does not matter.
/// The disambiguation that matters is *positional*: the scanner matches a
/// unit before it tests for a separator, so the `x` in `px` is consumed as
/// part of the unit rather than mistaken for the `x` separator.
const PAGE_UNITS: [&str; 5] = ["mm", "cm", "in", "pt", "px"];

/// Convert an absolute length value + unit to PDF points.
/// Mirrors `fulgur::gcpm::parser::css_unit_to_pt` (private there; the
/// five-line table is duplicated locally rather than widening fulgur's
/// public API).
fn unit_to_pt(value: f32, unit: &str) -> Option<f32> {
    let factor = match () {
        _ if unit.eq_ignore_ascii_case("mm") => 72.0 / 25.4,
        _ if unit.eq_ignore_ascii_case("cm") => 72.0 / 2.54,
        _ if unit.eq_ignore_ascii_case("in") => 72.0,
        _ if unit.eq_ignore_ascii_case("pt") => 1.0,
        _ if unit.eq_ignore_ascii_case("px") => 72.0 / 96.0,
        _ => return None,
    };
    Some(value * factor)
}

/// Consume a leading `[0-9.]+` run and parse it as a non-negative f32.
/// (A leading `-` is not consumed, so the value is never negative; the
/// positive-value guard lives at the `parse_custom_size` call site.)
fn take_number(rest: &str) -> Option<(f32, &str)> {
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let (num, tail) = rest.split_at(end);
    let v: f32 = num.parse().ok()?;
    Some((v, tail))
}

/// Greedily consume a known page unit at the start of `rest`.
/// Returns `(Some(unit), tail)` or `(None, rest)` when none matches.
fn take_unit(rest: &str) -> (Option<&str>, &str) {
    for u in PAGE_UNITS {
        if let Some(head) = rest.get(..u.len())
            && head.eq_ignore_ascii_case(u)
        {
            return (Some(head), &rest[u.len()..]);
        }
    }
    (None, rest)
}

/// Parse `WxH` custom page dimensions, e.g. `210x297mm` or `2352.6ptx3481.39pt`.
/// Separator is an `x`/`X` (optionally surrounded by whitespace) or a bare run
/// of whitespace. A unit on one side applies to both; both sides unitless is
/// rejected (unit required).
fn parse_custom_size(s: &str) -> Option<PageSize> {
    let s = s.trim();

    let (wv, rest) = take_number(s)?;
    let (wunit, rest) = take_unit(rest);

    // Separator: optional whitespace, then 'x'/'X', then optional whitespace;
    // or a bare run of whitespace with no 'x' (e.g. "100mm 200mm").
    let after_lead_ws = rest.trim_start();
    let rest = if let Some(after) = after_lead_ws.strip_prefix(['x', 'X']) {
        after.trim_start()
    } else if after_lead_ws.len() != rest.len() {
        after_lead_ws // whitespace-only separator
    } else {
        return None; // no separator
    };

    let (hv, rest) = take_number(rest)?;
    let (hunit, rest) = take_unit(rest);
    if !rest.trim().is_empty() {
        return None; // trailing garbage
    }

    // A unit on one side applies to both; both missing is invalid.
    let (wu, hu) = match (wunit, hunit) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, a),
        (None, Some(b)) => (b, b),
        (None, None) => return None,
    };

    let width = unit_to_pt(wv, wu)?;
    let height = unit_to_pt(hv, hu)?;
    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        Some(PageSize { width, height })
    } else {
        None
    }
}

fn parse_margin(s: &str) -> Margin {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let values: Vec<f32> = tokens.iter().filter_map(|v| v.parse().ok()).collect();
    if values.len() != tokens.len() {
        eprintln!(
            "Invalid margin '{}': all values must be numbers (mm). Using default 20mm",
            s
        );
        return Margin::default();
    }
    // `f32::from_str` accepts "nan"/"inf"/"-inf" as valid numbers, and a
    // bare negative value parses fine syntactically — neither is a usable
    // margin, so reject explicitly rather than let `Engine::render` reject
    // it later with a less specific error.
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        eprintln!(
            "Invalid margin '{}': all values must be finite and non-negative (mm). Using default 20mm",
            s
        );
        return Margin::default();
    }
    let to_pt = |mm: f32| mm * 72.0 / 25.4;
    match values.as_slice() {
        [all] => Margin::uniform(to_pt(*all)),
        [vert, horiz] => Margin::symmetric(to_pt(*vert), to_pt(*horiz)),
        [top, horiz, bottom] => Margin {
            top: to_pt(*top),
            right: to_pt(*horiz),
            bottom: to_pt(*bottom),
            left: to_pt(*horiz),
        },
        [top, right, bottom, left] => Margin {
            top: to_pt(*top),
            right: to_pt(*right),
            bottom: to_pt(*bottom),
            left: to_pt(*left),
        },
        _ => {
            eprintln!("Invalid margin '{}', using default 20mm", s);
            Margin::default()
        }
    }
}

fn main() {
    init_logging();
    let cli = Cli::parse();

    match cli.command {
        Commands::Render {
            input,
            stdin,
            output,
            size,
            landscape,
            title,
            margin,
            authors,
            description,
            keywords,
            language,
            creator,
            producer,
            creation_date,
            fonts,
            css_files,
            images,
            data,
            template_fuel,
            engine: engine_choice,
            stream,
            limits,
            pdf_version,
            pdf_compress_fonts,
            pdf_image_cache_limit,
            pdf_paint_cache_limit,
            cmyk_profile,
            max_cmyk_profile_bytes,
            verapdf,
            pdf_a,
            attachments,
            bookmarks,
            tagged,
            pdf_ua,
        } => {
            if pdf_ua && verapdf.is_none() {
                let context = if stream { "--stream with " } else { "" };
                eprintln!("Error: {context}--pdf-ua requires --verapdf <EXECUTABLE>");
                std::process::exit(1);
            }
            // Validate the engine choice before reading input or rendering.
            if engine_choice == EngineChoice::Raikiri && cfg!(not(feature = "raikiri")) {
                eprintln!(
                    "Error: --engine raikiri is not available in this build; install with `cargo install fulgur-cli --features raikiri`"
                );
                std::process::exit(1);
            }
            if limits != LayoutLimits::default() && engine_choice != EngineChoice::Raikiri {
                eprintln!("Error: layout limits require --engine raikiri");
                std::process::exit(1);
            }

            if stream && engine_choice != EngineChoice::Raikiri {
                eprintln!("Error: --stream requires --engine raikiri");
                std::process::exit(1);
            }

            let tagged = {
                let targets = Targets {
                    archive: pdf_a,
                    ua1: pdf_ua,
                };
                if verapdf.is_some() {
                    if pdf_a.is_none() && !pdf_ua {
                        eprintln!("Error: --verapdf requires --pdf-a or --pdf-ua");
                        std::process::exit(1);
                    }
                    let required = targets.pdf_version().unwrap_or_else(|error| {
                        eprintln!("Error: {error}");
                        std::process::exit(1);
                    });
                    if pdf_version.is_some_and(|version| version != required) {
                        eprintln!("Error: the selected validation profile requires PDF {required}");
                        std::process::exit(1);
                    }
                    if pdf_a == Some(PdfA::A4f) && attachments.attach.is_empty() {
                        eprintln!("Error: --pdf-a 4f requires --attach FILE");
                        std::process::exit(1);
                    }
                    if !attachments.attach.is_empty()
                        && !matches!(pdf_a, Some(PdfA::A3a | PdfA::A3b | PdfA::A3u | PdfA::A4f))
                    {
                        eprintln!("Error: --attach requires PDF/A-3 or PDF/A-4f");
                        std::process::exit(1);
                    }
                }
                tagged || targets.requires_tagging()
            };

            if stdin && data.as_ref().is_some_and(|p| p.as_os_str() == "-") {
                eprintln!("Error: cannot use --stdin and --data - together (both read stdin)");
                std::process::exit(1);
            }

            // Keep the document URL for same-file links and relative assets.
            let direct_file = engine_choice == EngineChoice::Raikiri && !stdin && data.is_none();
            let base_path = if direct_file {
                None
            } else if stdin {
                std::env::current_dir().ok()
            } else {
                input.as_ref().and_then(|p| {
                    p.canonicalize()
                        .ok()
                        .and_then(|abs| abs.parent().map(|d| d.to_path_buf()))
                        .or_else(|| {
                            p.parent()
                                .map(|d| d.to_path_buf())
                                .filter(|d| !d.as_os_str().is_empty())
                        })
                        .or_else(|| std::env::current_dir().ok())
                })
            };

            let cmyk_profile = cmyk_profile.map(|path| {
                read_cmyk_profile(&path, max_cmyk_profile_bytes).unwrap_or_else(|e| {
                    eprintln!("Error reading CMYK ICC profile {}: {e}", path.display());
                    std::process::exit(1);
                })
            });
            let source = match (direct_file, stdin, input.as_deref()) {
                (true, _, Some(path)) => RenderInput::File(path),
                (false, true, _) if stream && data.is_none() => RenderInput::StreamingStdin,
                (false, true, _) => RenderInput::Html(read_stdin_text()),
                (false, false, Some(path)) => {
                    RenderInput::Html(std::fs::read_to_string(path).unwrap_or_else(|e| {
                        eprintln!("Error reading {}: {e}", path.display());
                        std::process::exit(1);
                    }))
                }
                _ => {
                    eprintln!("Error: provide an input HTML file or use --stdin");
                    std::process::exit(1);
                }
            };

            let assets = if !fonts.is_empty()
                || !css_files.is_empty()
                || !images.is_empty()
                || cmyk_profile.is_some()
            {
                let mut bundle = AssetBundle::new();
                bundle.cmyk_profile = cmyk_profile.map(std::sync::Arc::new);
                for font_path in &fonts {
                    bundle.add_font_file(font_path).unwrap_or_else(|e| {
                        eprintln!("Warning: failed to load font {}: {e}", font_path.display());
                    });
                }
                for css_path in &css_files {
                    bundle.add_css_file(css_path).unwrap_or_else(|e| {
                        eprintln!("Warning: failed to load CSS {}: {e}", css_path.display());
                    });
                }
                for image_spec in &images {
                    if let Some((name, path)) = image_spec.split_once('=') {
                        bundle.add_image_file(name, path).unwrap_or_else(|e| {
                            eprintln!("Warning: failed to load image {}: {e}", path);
                        });
                    } else {
                        // Use filename as the image name
                        let path = std::path::Path::new(image_spec);
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(image_spec);
                        bundle.add_image_file(name, path).unwrap_or_else(|e| {
                            eprintln!("Warning: failed to load image {}: {e}", image_spec);
                        });
                    }
                }
                Some(bundle)
            } else {
                None
            };

            let mut builder = Engine::builder();
            if pdf_version.is_some()
                || pdf_compress_fonts
                || pdf_image_cache_limit.is_some()
                || pdf_paint_cache_limit.is_some()
            {
                builder = builder.pdf_settings(fulgur::PdfSettings {
                    version: pdf_version.unwrap_or_default(),
                    compress_fonts: pdf_compress_fonts,
                    image_cache_limit: pdf_image_cache_limit,
                    paint_cache_limit: pdf_paint_cache_limit,
                    ..Default::default()
                });
            }
            if let Some(ref s) = size {
                builder = builder.page_size(parse_page_size(s));
            }
            if landscape {
                builder = builder.landscape(landscape);
            }

            if let Some(ref m) = margin {
                builder = builder.margin(parse_margin(m));
            }
            if let Some(title) = title {
                builder = builder.title(title);
            }
            if !authors.is_empty() {
                builder = builder.authors(authors);
            }
            if let Some(description) = description {
                builder = builder.description(description);
            }
            if !keywords.is_empty() {
                builder = builder.keywords(keywords);
            }
            if let Some(language) = language {
                builder = builder.lang(language);
            }
            if let Some(creator) = creator {
                builder = builder.creator(creator);
            }
            if let Some(producer) = producer {
                builder = builder.producer(producer);
            }
            if let Some(creation_date) = creation_date {
                builder = builder.creation_date(creation_date);
            }
            builder = builder.bookmarks(bookmarks);
            builder = builder.tagged(tagged);
            builder = builder.pdf_ua(pdf_ua);
            if let Some(fuel) = template_fuel {
                builder = builder.template_fuel(fuel);
            }
            if let Some(ref base_path) = base_path {
                builder = builder.base_path(base_path);
            }
            if let Some(assets) = assets {
                builder = builder.assets(assets);
            }

            let source = match (data, source) {
                (Some(data_path), RenderInput::Html(html)) => {
                    let json_str = if data_path.as_os_str() == "-" {
                        read_stdin_text()
                    } else {
                        std::fs::read_to_string(&data_path).unwrap_or_else(|e| {
                            eprintln!("Error reading data file {}: {e}", data_path.display());
                            std::process::exit(1);
                        })
                    };
                    builder = builder.data_json(&json_str).unwrap_or_else(|e| {
                        eprintln!("Error parsing JSON: {e}");
                        std::process::exit(1);
                    });
                    let template_name = input
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or("template.html");
                    builder = builder.template(template_name, html);
                    RenderInput::Template
                }
                (_, source) => source,
            };

            let engine = builder.build();

            // Isolate stdout BEFORE rendering for both output modes: blitz-html
            // prints `println!("ERROR: {e}")` for every non-fatal html5ever
            // parse-error recovery, and we want those on stderr where they
            // belong (a) so they don't corrupt the PDF stream in `-o -` mode,
            // and (b) so they don't pollute the user's terminal stdout in
            // file-output mode. The isolator redirects stdout to stderr for the
            // duration of the render.
            //
            // Install failure handling depends on the output mode:
            // * `-o -` (writing PDF to stdout) MUST have the isolator — a
            //   failure would leave dependency noise free to corrupt the PDF
            //   bytes. Abort with a clear error so the user can investigate.
            // * File output can tolerate an install failure: the worst case
            //   is blitz parse-error lines leaking to the user's terminal,
            //   which is UX noise but not a correctness bug.
            let to_stdout = output.as_os_str() == "-";
            #[cfg(any(unix, windows))]
            let stdout_isolator = {
                let iso = StdoutIsolator::install();
                if !check_stdout_isolation(to_stdout, iso.is_some()) {
                    std::process::exit(1);
                }
                iso
            };

            let render = |out: &mut dyn std::io::Write| {
                if let Some(program) = verapdf.as_ref() {
                    return checked_render(
                        &engine,
                        &source,
                        (engine_choice, stream, limits),
                        program,
                        pdf_a,
                        &attachments,
                        out,
                    );
                }
                #[cfg(feature = "raikiri")]
                if engine_choice == EngineChoice::Raikiri {
                    let renderer = limits.renderer(&engine, &source)?;
                    let config = engine.config();
                    return match &source {
                        RenderInput::StreamingStdin => renderer.render_reader_streaming_to(
                            std::io::stdin().lock(),
                            engine.base_path(),
                            config,
                            out,
                        ),
                        RenderInput::File(path) if stream => {
                            renderer.render_streaming_to(path, config, out)
                        }
                        RenderInput::File(path) => renderer.render_to(path, config, out),
                        RenderInput::Template if stream => renderer.render_generated_streaming_to(
                            engine.base_path(),
                            config,
                            out,
                            |input| engine.expand_template_to(input),
                        ),
                        RenderInput::Template => renderer.render_html_to(
                            &engine.expand_template()?,
                            engine.base_path(),
                            config,
                            out,
                        ),
                        RenderInput::Html(html) => {
                            renderer.render_html_to(html, engine.base_path(), config, out)
                        }
                    };
                }
                engine.render_to(&source.blitz_html(&engine)?, out)
            };
            let result = if to_stdout {
                #[cfg(any(unix, windows))]
                let mut out = stdout_isolator.as_ref().expect("stdout isolated above");
                #[cfg(not(any(unix, windows)))]
                let mut out = std::io::stdout().lock();
                buffered_output(&mut out, render)
            } else if !stream && verapdf.is_none() {
                layout_file_output(&output, render)
            } else {
                stream_file_output(&output, render)
            };
            if let Err(e) = result {
                if let fulgur::Error::Io(io) = &e
                    && let Some(rejected) = io
                        .get_ref()
                        .and_then(|err| err.downcast_ref::<fulgur::validation::Rejected>())
                {
                    for diagnostic in &rejected.0 {
                        eprintln!(
                            "{} rule {}: {}",
                            diagnostic.profile, diagnostic.rule, diagnostic.message
                        );
                    }
                }
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
            if !to_stdout {
                eprintln!("PDF written to {}", output.display());
            }
        }
        Commands::Inspect { input, output } => {
            let result = fulgur::inspect::inspect(&input).unwrap_or_else(|e| {
                eprintln!("Error: {e}");
                std::process::exit(1);
            });
            let json = serde_json::to_string_pretty(&result).unwrap_or_else(|e| {
                eprintln!("Error serializing JSON: {e}");
                std::process::exit(1);
            });
            if let Some(ref output_path) = output {
                std::fs::write(output_path, &json).unwrap_or_else(|e| {
                    eprintln!("Error writing to {}: {e}", output_path.display());
                    std::process::exit(1);
                });
                eprintln!("Inspection JSON written to {}", output_path.display());
            } else {
                println!("{json}");
            }
        }
        Commands::Template { command } => match command {
            TemplateCommands::Schema {
                input,
                data,
                output,
            } => {
                let template_str = std::fs::read_to_string(&input).unwrap_or_else(|e| {
                    eprintln!("Error reading {}: {e}", input.display());
                    std::process::exit(1);
                });
                let template_name = input
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("template.html");

                let schema = if let Some(ref data_path) = data {
                    let json_str = if data_path.as_os_str() == "-" {
                        read_stdin_text()
                    } else {
                        std::fs::read_to_string(data_path).unwrap_or_else(|e| {
                            eprintln!("Error reading {}: {e}", data_path.display());
                            std::process::exit(1);
                        })
                    };
                    let json_data: serde_json::Value = serde_json::from_str(&json_str)
                        .unwrap_or_else(|e| {
                            eprintln!("Error parsing JSON: {e}");
                            std::process::exit(1);
                        });
                    fulgur::schema::extract_schema_with_data(
                        &template_str,
                        template_name,
                        &json_data,
                    )
                } else {
                    fulgur::schema::extract_schema(&template_str, template_name)
                }
                .unwrap_or_else(|e| {
                    eprintln!("Error extracting schema: {e}");
                    std::process::exit(1);
                });

                let json_output = serde_json::to_string_pretty(&schema).unwrap();

                if let Some(ref output_path) = output {
                    std::fs::write(output_path, &json_output).unwrap_or_else(|e| {
                        eprintln!("Error writing to {}: {e}", output_path.display());
                        std::process::exit(1);
                    });
                    eprintln!("Schema written to {}", output_path.display());
                } else {
                    println!("{json_output}");
                }
            }
        },
        Commands::Plugins => {
            const BUILTINS: &[&str] = &["render", "inspect", "template", "plugins"];
            let entries = plugin::list();
            if entries.is_empty() {
                eprintln!("No fulgur plugins found on $PATH.");
                return;
            }
            println!("Available plugins (from $PATH):");
            for entry in entries {
                let suffix = if BUILTINS.contains(&entry.name.as_str()) {
                    "  (shadowed by built-in)"
                } else if entry.shadowed {
                    "  (shadowed)"
                } else {
                    ""
                };
                println!(
                    "  fulgur-{:<12} {}{}",
                    entry.name,
                    entry.path.display(),
                    suffix
                );
            }
        }
        Commands::External(args) => {
            plugin::dispatch(args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(unix, windows))]
    #[test]
    fn only_pdf_pipes_require_stdout_isolation() {
        assert!(!check_stdout_isolation(true, false));
        assert!(check_stdout_isolation(true, true));
        assert!(check_stdout_isolation(false, false));
        assert!(check_stdout_isolation(false, true));
    }

    #[test]
    fn blitz_rejects_direct_sources_before_opening_them() {
        let engine = Engine::builder().build();
        for input in [
            RenderInput::StreamingStdin,
            RenderInput::File(Path::new("missing.html")),
        ] {
            assert!(matches!(
                input.blitz_html(&engine),
                Err(fulgur::Error::Other(message)) if message.contains("Raikiri")
            ));
        }
    }

    #[test]
    fn ordinary_output_preserves_existing_file_on_late_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("before.pdf");
        std::fs::write(&path, b"old").unwrap();
        let error = layout_file_output(&path, |out| {
            out.write_all(b"partial")?;
            out.flush()?;
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into())
        })
        .unwrap_err();
        assert!(
            matches!(error, fulgur::Error::Io(ref e) if e.kind() == std::io::ErrorKind::BrokenPipe)
        );
        assert_eq!(std::fs::read(path).unwrap(), b"old");
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn keyword_still_works() {
        assert!(approx(parse_page_size("A4").width, PageSize::A4.width));
        assert!(approx(
            parse_page_size("letter").height,
            PageSize::LETTER.height
        ));
        assert!(approx(parse_page_size("A3").width, PageSize::A3.width));
    }

    /// fulgur-5oav: `--size` shares its keyword table with CSS
    /// `@page { size }`, so the sheets that CSS accepts work here too.
    /// Before the fix `--size A5` fell through to the "unknown size"
    /// branch and rendered A4.
    #[test]
    fn keyword_covers_the_full_css_set() {
        assert!(approx(parse_page_size("A5").width, PageSize::A5.width));
        assert!(approx(
            parse_page_size("legal").height,
            PageSize::LEGAL.height
        ));
        assert!(approx(
            parse_page_size("JIS-B5").width,
            PageSize::JIS_B5.width
        ));
        assert!(approx(
            parse_page_size("ledger").height,
            PageSize::LEDGER.height
        ));
        // A5 must not be A4 under another name.
        assert!(!approx(parse_page_size("A5").width, PageSize::A4.width));
    }

    #[test]
    fn custom_pt_both_units() {
        let s = parse_page_size("2352.6ptx3481.39pt");
        assert!(approx(s.width, 2352.6));
        assert!(approx(s.height, 3481.39));
    }

    #[test]
    fn custom_mm_trailing_unit_applies_to_both() {
        // 100mm = 283.46pt, 200mm = 566.93pt (distinct from the A4 fallback)
        let s = parse_page_size("100x200mm");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        assert!(approx(s.height, 200.0 * 72.0 / 25.4));
    }

    #[test]
    fn custom_leading_unit_applies_to_both() {
        let s = parse_page_size("100mmx200");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        assert!(approx(s.height, 200.0 * 72.0 / 25.4));
    }

    #[test]
    fn custom_px_separator_ambiguity() {
        // px は x を含む。素朴な split では壊れるケース。800px=600pt, 1200px=900pt
        let s = parse_page_size("800pxx1200px");
        assert!(approx(s.width, 600.0));
        assert!(approx(s.height, 900.0));
    }

    #[test]
    fn custom_whitespace_separator() {
        let s = parse_page_size("100mm 200mm");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        assert!(approx(s.height, 200.0 * 72.0 / 25.4));
    }

    #[test]
    fn custom_whitespace_around_x_separator() {
        // 'x' may be surrounded by whitespace: "100mm x 200mm".
        let s = parse_page_size("100mm x 200mm");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        assert!(approx(s.height, 200.0 * 72.0 / 25.4));
        // Asymmetric spacing is accepted too.
        let s = parse_page_size("100mmx 200mm");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        let s = parse_page_size("100mm x200mm");
        assert!(approx(s.height, 200.0 * 72.0 / 25.4));
    }

    #[test]
    fn custom_mixed_units() {
        // 100mm x 2in = 283.46pt x 144pt
        let s = parse_page_size("100mmx2in");
        assert!(approx(s.width, 100.0 * 72.0 / 25.4));
        assert!(approx(s.height, 144.0));
    }

    #[test]
    fn unitless_falls_back_to_a4() {
        // 単位必須: 両側単位なしは不正 → A4
        assert!(approx(
            parse_page_size("800x1200").width,
            PageSize::A4.width
        ));
    }

    #[test]
    fn garbage_falls_back_to_a4() {
        assert!(approx(parse_page_size("banana").width, PageSize::A4.width));
        assert!(approx(parse_page_size("100mm").width, PageSize::A4.width)); // 単一値
        assert!(approx(
            parse_page_size("100foox200bar").width,
            PageSize::A4.width
        )); // 未知単位
        assert!(approx(
            parse_page_size("0ptx100pt").width,
            PageSize::A4.width
        )); // 非正値
    }

    #[test]
    fn margin_valid_uniform() {
        let m = parse_margin("20");
        assert!(approx(m.top, 20.0 * 72.0 / 25.4));
        assert_eq!(m.top, m.right);
        assert_eq!(m.top, m.bottom);
        assert_eq!(m.top, m.left);
    }

    #[test]
    fn margin_rejects_negative_falls_back_to_default() {
        let m = parse_margin("-5");
        assert_eq!(m, Margin::default());
    }

    #[test]
    fn margin_rejects_nan_falls_back_to_default() {
        // Rust's f32::from_str accepts "nan"/"inf"/"-inf" as valid numbers,
        // so these parse successfully as tokens and must be caught by the
        // finite check rather than the "not a number" branch.
        let m = parse_margin("nan");
        assert_eq!(m, Margin::default());
    }

    #[test]
    fn margin_rejects_infinite_falls_back_to_default() {
        let m = parse_margin("inf");
        assert_eq!(m, Margin::default());
        let m = parse_margin("-inf");
        assert_eq!(m, Margin::default());
    }

    #[test]
    fn margin_rejects_one_bad_value_among_four() {
        let m = parse_margin("10 10 10 -10");
        assert_eq!(m, Margin::default());
    }

    // unit_to_pt: "cm" arm and unknown-unit arm are distinct branches from the
    // already-tested mm/in/pt/px cases.
    #[test]
    fn unit_to_pt_cm_arm() {
        // 2.54 cm = 1 in = 72 pt; exact integer result makes the approx check trivial.
        assert!(approx(unit_to_pt(2.54, "cm").unwrap(), 72.0));
        // Case-insensitive
        assert!(approx(unit_to_pt(1.0, "CM").unwrap(), 72.0 / 2.54));
    }

    #[test]
    fn unit_to_pt_unknown_unit_returns_none() {
        assert!(unit_to_pt(1.0, "em").is_none());
        assert!(unit_to_pt(1.0, "").is_none());
        assert!(unit_to_pt(1.0, "pct").is_none());
    }

    // take_number: the `num.parse::<f32>().ok()?` failure path (line 382) is never
    // triggered by existing parse_page_size tests because those inputs always
    // contain well-formed decimal floats.
    #[test]
    fn take_number_invalid_float_returns_none() {
        // "1.2.3" contains only digits and dots but is not a valid f32.
        assert_eq!(take_number("1.2.3rest"), None);
    }

    // parse_custom_size / parse_page_size: the second `take_number?` failure path
    // (no digit after the separator) and the trailing-garbage early return.
    #[test]
    fn custom_size_no_second_number_falls_back_to_a4() {
        // "100mmxabc": valid first dimension, separator 'x', then no number.
        let s = parse_page_size("100mmxabc");
        assert!(approx(s.width, PageSize::A4.width));
    }

    #[test]
    fn custom_size_trailing_garbage_falls_back_to_a4() {
        // "100mmx200mm#": valid both dimensions but trailing '#' after units.
        let s = parse_page_size("100mmx200mm#");
        assert!(approx(s.width, PageSize::A4.width));
    }

    // parse_margin: the first validation branch (non-numeric tokens) is distinct
    // from the second (non-finite / negative values) and has no existing test.
    #[test]
    fn margin_non_numeric_falls_back_to_default() {
        // "abc" produces zero valid f32 values → values.len() != tokens.len()
        let m = parse_margin("abc");
        assert_eq!(m, Margin::default());
        // Mixed valid/invalid: same branch, ensures no partial parse is accepted.
        let m = parse_margin("10 abc 30");
        assert_eq!(m, Margin::default());
    }

    // parse_margin: 2-, 3-, 4-value and 5+-value arms in the match are all uncovered.
    #[test]
    fn margin_two_values_symmetric() {
        // CSS shorthand: vertical / horizontal
        let m = parse_margin("10 20");
        let to_pt = |mm: f32| mm * 72.0 / 25.4;
        assert!(approx(m.top, to_pt(10.0)));
        assert!(approx(m.right, to_pt(20.0)));
        assert!(approx(m.bottom, to_pt(10.0)));
        assert!(approx(m.left, to_pt(20.0)));
    }

    #[test]
    fn margin_three_values() {
        // CSS shorthand: top / horizontal / bottom
        let m = parse_margin("10 20 30");
        let to_pt = |mm: f32| mm * 72.0 / 25.4;
        assert!(approx(m.top, to_pt(10.0)));
        assert!(approx(m.right, to_pt(20.0)));
        assert!(approx(m.bottom, to_pt(30.0)));
        assert!(approx(m.left, to_pt(20.0)));
    }

    #[test]
    fn margin_four_values() {
        // CSS shorthand: top / right / bottom / left
        let m = parse_margin("10 20 30 40");
        let to_pt = |mm: f32| mm * 72.0 / 25.4;
        assert!(approx(m.top, to_pt(10.0)));
        assert!(approx(m.right, to_pt(20.0)));
        assert!(approx(m.bottom, to_pt(30.0)));
        assert!(approx(m.left, to_pt(40.0)));
    }

    #[test]
    fn margin_too_many_values_falls_back_to_default() {
        // 5 values: no matching arm → `_` arm → default with error message.
        let m = parse_margin("10 20 30 40 50");
        assert_eq!(m, Margin::default());
    }

    // CliLogger::enabled: verifies the warn-level cutoff explicitly.
    #[test]
    fn logger_enabled_respects_warn_level_cutoff() {
        use log::Log as _;
        let logger = CliLogger;
        // Error and Warn are <= Level::Warn in log's ordering → enabled.
        assert!(
            logger.enabled(
                &log::Metadata::builder()
                    .level(log::Level::Error)
                    .target("t")
                    .build()
            )
        );
        assert!(
            logger.enabled(
                &log::Metadata::builder()
                    .level(log::Level::Warn)
                    .target("t")
                    .build()
            )
        );
        // Info, Debug, Trace are > Level::Warn → disabled.
        assert!(
            !logger.enabled(
                &log::Metadata::builder()
                    .level(log::Level::Info)
                    .target("t")
                    .build()
            )
        );
        assert!(
            !logger.enabled(
                &log::Metadata::builder()
                    .level(log::Level::Debug)
                    .target("t")
                    .build()
            )
        );
    }
}
