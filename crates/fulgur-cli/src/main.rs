use clap::{Parser, Subcommand, ValueEnum};
use fulgur::asset::AssetBundle;
use fulgur::config::{Margin, PageSize};
use fulgur::engine::Engine;
use fulgur::{Backend, EngineExt};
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

fn read_cmyk_profile(path: &Path) -> fulgur::Result<Vec<u8>> {
    use std::io::Read;
    let (mut file, meta) = regular_pdf_resource(path, "--cmyk-profile")?;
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
    let mut bytes = header.to_vec();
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
    (backend, stream): (EngineChoice, bool),
    program: &Path,
    archive: Option<PdfA>,
    paths: &[PathBuf],
    out: &mut dyn std::io::Write,
) -> fulgur::Result<()> {
    use fulgur::{
        Validation,
        validation::{Mode, VeraPdf},
    };

    let mut files = Vec::new();
    let mut names = std::collections::HashSet::new();
    for path in paths {
        let (file, reader) = attachment::open(path)?;
        if !names.insert(file.name) {
            return Err(fulgur::Error::Other(format!(
                "duplicate attachment filename {}",
                file.name
            )));
        }
        files.push((file, reader));
    }
    let check = Validation {
        archive,
        mode: Mode::Strict,
        verifier: VeraPdf::new(program)?,
        attachments: files
            .iter_mut()
            .map(|(file, input)| (*file, input as &mut dyn std::io::Read))
            .collect(),
    };
    match backend {
        EngineChoice::Blitz => {
            let expanded;
            let html = match source {
                RenderInput::Html(html) => html,
                RenderInput::Template => {
                    expanded = engine.expand_template()?;
                    &expanded
                }
                RenderInput::File(_) => unreachable!("Blitz uses full layout"),
            };
            engine.render_html_checked_to(html, out, check)?;
        }
        #[cfg(feature = "raikiri")]
        EngineChoice::Raikiri => {
            let renderer = fulgur::raikiri_renderer(engine)?;
            match source {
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
    #[cfg(not(feature = "raikiri"))]
    let _ = stream;
    Ok(())
}

enum RenderInput<'a> {
    Html(String),
    Template,
    File(&'a Path),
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

#[cfg(unix)]
mod stdout;
#[cfg(unix)]
use stdout::StdoutIsolator;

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
        #[arg()]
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

        /// Layout engine (raikiri requires a build with the raikiri feature)
        #[arg(long, value_enum, default_value = "blitz")]
        engine: EngineChoice,

        /// Stream HTML or MiniJinja output and paint finalized pages (Raikiri only).
        /// Use -o - to receive page content as layout finalizes each page.
        #[arg(long, requires = "input", conflicts_with = "stdin")]
        stream: bool,

        /// PDF header version (1.4, 1.5, 1.6, 1.7 or 2.0). Defaults to 1.7
        /// for ordinary output. Must match the selected validation profiles.
        #[arg(long)]
        pdf_version: Option<fulgur::PdfVersion>,

        /// Default ICC profile for preserved CMYK samples in native PDF output.
        #[arg(long, value_name = "FILE")]
        cmyk_profile: Option<PathBuf>,

        /// Trusted veraPDF executable for strict PDF/A and PDF/UA-1 validation.
        #[arg(long)]
        verapdf: Option<PathBuf>,

        /// PDF/A profile (1a, 1b, 2a, 2b, 2u, 3a, 3b, 3u, 4, 4e, 4f). Level A implies tagging.
        #[arg(long, requires = "verapdf")]
        pdf_a: Option<PdfA>,

        /// Embed a data file in PDF/A-3 or PDF/A-4f. Repeat for multiple files.
        #[arg(long, requires = "pdf_a", value_name = "FILE")]
        attach: Vec<PathBuf>,

        /// Generate PDF bookmarks (outline) from h1-h6 headings.
        #[arg(long)]
        bookmarks: bool,

        /// Enable Tagged PDF output (structure tree).
        #[arg(long)]
        tagged: bool,

        /// Enable PDF/UA-1 conformance (implies --tagged and --bookmarks).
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

/// Buffer small PDF writes but honor explicit page flushes. On failure do
/// not let BufWriter retry a failed write in Drop.
fn buffered_output(
    dst: &mut dyn std::io::Write,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur::Result<()>,
) -> fulgur::Result<()> {
    use std::io::{BufWriter, Write};
    let mut out = BufWriter::with_capacity(64 * 1024, dst);
    let result = render(&mut out).and_then(|()| out.flush().map_err(Into::into));
    let _ = out.into_parts();
    result
}

/// Ordinary overwrites historically follow links and preserve the inode.
/// Stage those bytes privately until rendering succeeds. New files can use
/// the same rename as incremental output, without a second copy.
fn layout_file_output(
    path: &Path,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur::Result<()>,
) -> fulgur::Result<()> {
    use std::io::{Seek, Write};
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return stream_file_output(path, render);
        }
        Err(error) => return Err(error.into()),
        Ok(meta) if !meta.is_file() && !meta.is_symlink() => {
            let mut out = std::fs::OpenOptions::new().write(true).open(path)?;
            return buffered_output(&mut out, render);
        }
        Ok(_) => {}
    }
    let mut staged = tempfile::tempfile()?;
    buffered_output(&mut staged, render)?;
    staged.rewind()?;
    let mut dst = std::fs::File::create(path)?;
    std::io::copy(&mut staged, &mut dst)?;
    Ok(dst.flush()?)
}

/// A failed render must neither truncate an existing destination nor publish
/// a prefix. Never put an intermediate PDF through a second rendering pass.
fn stream_file_output(
    path: &Path,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur::Result<()>,
) -> fulgur::Result<()> {
    use std::io::Write;
    if let Ok(meta) = path.symlink_metadata() {
        if meta.is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "stream output must not replace a symbolic link",
            )
            .into());
        }
        if !meta.is_file() {
            let mut out = std::fs::OpenOptions::new().write(true).open(path)?;
            render(&mut out)?;
            return Ok(out.flush()?);
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    buffered_output(temp.as_file_mut(), render)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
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
            engine: engine_choice,
            stream,
            pdf_version,
            cmyk_profile,
            verapdf,
            pdf_a,
            attach,
            bookmarks,
            tagged,
            pdf_ua,
        } => {
            if stream && pdf_ua && verapdf.is_none() {
                eprintln!("Error: --stream with --pdf-ua requires --verapdf <EXECUTABLE>");
                std::process::exit(1);
            }
            // Validate the engine choice before reading input or rendering.
            if engine_choice == EngineChoice::Raikiri && cfg!(not(feature = "raikiri")) {
                eprintln!(
                    "Error: --engine raikiri is not available in this build; install with `cargo install fulgur-cli --features raikiri`"
                );
                std::process::exit(1);
            }
            let backend = match engine_choice {
                EngineChoice::Blitz => Backend::Blitz,
                #[cfg(feature = "raikiri")]
                EngineChoice::Raikiri => Backend::Raikiri,
                #[cfg(not(feature = "raikiri"))]
                EngineChoice::Raikiri => unreachable!("rejected above"),
            };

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
                    if pdf_a == Some(PdfA::A4f) && attach.is_empty() {
                        eprintln!("Error: --pdf-a 4f requires --attach FILE");
                        std::process::exit(1);
                    }
                    if !attach.is_empty()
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

            let source = match (direct_file, stdin, input.as_deref()) {
                (true, _, Some(path)) => RenderInput::File(path),
                (false, true, _) => {
                    let mut buf = String::new();
                    std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
                        .expect("Failed to read stdin");
                    RenderInput::Html(buf)
                }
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
                if let Some(path) = cmyk_profile {
                    let bytes = read_cmyk_profile(&path).unwrap_or_else(|e| {
                        eprintln!("Error reading CMYK ICC profile {}: {e}", path.display());
                        std::process::exit(1);
                    });
                    bundle.cmyk_profile = Some(std::sync::Arc::new(bytes));
                }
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
            if let Some(version) = pdf_version {
                builder = builder.pdf_settings(fulgur::PdfSettings {
                    version,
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
            if let Some(ref base_path) = base_path {
                builder = builder.base_path(base_path);
            }
            if let Some(assets) = assets {
                builder = builder.assets(assets);
            }

            let source = match (data, source) {
                (Some(data_path), RenderInput::Html(html)) => {
                    let json_str = if data_path.as_os_str() == "-" {
                        let mut buf = String::new();
                        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
                            .expect("Failed to read JSON from stdin");
                        buf
                    } else {
                        std::fs::read_to_string(&data_path).unwrap_or_else(|e| {
                            eprintln!("Error reading data file {}: {e}", data_path.display());
                            std::process::exit(1);
                        })
                    };
                    let json_data: serde_json::Value = serde_json::from_str(&json_str)
                        .unwrap_or_else(|e| {
                            eprintln!("Error parsing JSON: {e}");
                            std::process::exit(1);
                        });
                    let template_name = input
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or("template.html");
                    builder = builder.template(template_name, html).data(json_data);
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
            // file-output mode. The isolator redirects fd 1 -> fd 2 for the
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
            #[cfg(unix)]
            let stdout_isolator = {
                let iso = StdoutIsolator::install();
                if to_stdout && iso.is_none() {
                    eprintln!(
                        "Error: failed to isolate stdout for `-o -` output. \
                         Refusing to write PDF bytes without protection — \
                         dependency output could corrupt the stream. \
                         Retry with `-o <file>` or investigate the environment \
                         (fd 1 closed? per-process fd limit reached?)."
                    );
                    std::process::exit(1);
                }
                iso
            };

            let native_layout = !stream && verapdf.is_none() && !pdf_ua;
            if stream || verapdf.is_some() || native_layout {
                let render = |out: &mut dyn std::io::Write| {
                    if let Some(program) = verapdf.as_ref() {
                        return checked_render(
                            &engine,
                            &source,
                            (engine_choice, stream),
                            program,
                            pdf_a,
                            &attach,
                            out,
                        );
                    }
                    if native_layout {
                        return match &source {
                            RenderInput::Html(html) => {
                                engine.render_html_to_with(backend, html, out)
                            }
                            RenderInput::Template => engine.render_template_to_with(backend, out),
                            #[cfg(feature = "raikiri")]
                            RenderInput::File(path) => fulgur::raikiri_renderer(&engine)?
                                .render_to(path, engine.config(), out),
                            #[cfg(not(feature = "raikiri"))]
                            RenderInput::File(_) => unreachable!("Raikiri disabled"),
                        };
                    }
                    match source {
                        RenderInput::File(path) => {
                            engine.render_streaming_to_with(backend, path, out)
                        }
                        RenderInput::Template => {
                            engine.render_template_streaming_to_with(backend, out)
                        }
                        RenderInput::Html(_) => unreachable!("stream input is a file or template"),
                    }
                };
                let result = if to_stdout {
                    #[cfg(unix)]
                    let mut out = stdout_isolator.as_ref().expect("stdout isolated above");
                    #[cfg(not(unix))]
                    let mut out = std::io::stdout().lock();
                    buffered_output(&mut out, render)
                } else if native_layout {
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
                return;
            }
            let pdf = match source {
                #[cfg(feature = "raikiri")]
                RenderInput::File(path) => fulgur::raikiri_renderer(&engine)
                    .and_then(|renderer| renderer.render(path, engine.config())),
                #[cfg(not(feature = "raikiri"))]
                RenderInput::File(_) => unreachable!("Raikiri disabled"),
                RenderInput::Template => engine.render_template_with(backend),
                RenderInput::Html(html) => engine.render_html_with(backend, &html),
            }
            .unwrap_or_else(|e| {
                eprintln!("Error: {e}");
                std::process::exit(1);
            });

            if to_stdout {
                #[cfg(unix)]
                {
                    // Install is verified above for `-o -` mode, so the
                    // isolator is guaranteed to be Some here.
                    let iso = stdout_isolator
                        .as_ref()
                        .expect("isolator install verified non-None for -o -");
                    iso.write_all(&pdf).unwrap_or_else(|e| {
                        eprintln!("Error writing to stdout: {e}");
                        std::process::exit(1);
                    });
                }
                #[cfg(not(unix))]
                {
                    // Non-unix build: no StdoutIsolator available. Dependency
                    // output may interleave with the PDF bytes; the Unix path
                    // is the supported configuration for `-o -`.
                    use std::io::Write;
                    std::io::stdout().write_all(&pdf).unwrap_or_else(|e| {
                        eprintln!("Error writing to stdout: {e}");
                        std::process::exit(1);
                    });
                }
            } else {
                std::fs::write(&output, &pdf).unwrap_or_else(|e| {
                    eprintln!("Error writing to {}: {e}", output.display());
                    std::process::exit(1);
                });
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
                        let mut buf = String::new();
                        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
                            .expect("Failed to read JSON from stdin");
                        buf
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
}
