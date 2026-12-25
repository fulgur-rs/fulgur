//! Development CLI for selecting independently implemented Fulgur backends.

use clap::{Parser, Subcommand, ValueEnum};
use fulgur_core::{Error, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod blitz;
mod options;
// The unpublished CLI uses the same descriptor guard as the packaged CLI.
#[cfg(unix)]
#[path = "../../fulgur-cli/src/stdout.rs"]
mod stdout;

#[derive(Parser)]
#[command(
    name = "fulgur-dev",
    about = "Development CLI for Fulgur layout backends"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Render an HTML file to PDF using the selected backend.
    Render {
        /// Input HTML file.
        #[arg(required_unless_present = "stdin", conflicts_with = "stdin")]
        input: Option<PathBuf>,
        /// Read HTML from standard input.
        #[arg(long)]
        stdin: bool,
        /// JSON template data from a file or - for standard input.
        #[arg(short, long)]
        data: Option<PathBuf>,
        /// MiniJinja fuel budget per expansion (default unlimited).
        #[arg(long, requires = "data")]
        template_fuel: Option<u64>,
        /// Output PDF file or - for standard output.
        #[arg(short, long)]
        output: PathBuf,
        /// Layout backend.
        #[arg(long, value_enum, default_value = "blitz")]
        engine: EngineChoice,
        /// Paint each page as soon as it is laid out, while the input is
        /// still being read (Raikiri only).
        #[arg(long)]
        stream: bool,
        /// Development option. Run a trusted veraPDF executable for strict PDF/UA-1 verification.
        #[arg(long, requires = "pdf_ua")]
        verapdf: Option<PathBuf>,
        /// How SVG pictures whose element declares no
        /// `--raikiri-svg-rendering` are drawn (Raikiri only).
        #[arg(long, value_enum)]
        svg_rendering: Option<SvgRenderingChoice>,
        /// Device pixels per CSS pixel of SVG drawn as pixels (Raikiri only).
        #[arg(long)]
        svg_raster_scale: Option<f32>,
        #[command(flatten)]
        args: options::RenderArgs,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum EngineChoice {
    Blitz,
    Raikiri,
}

#[derive(Clone, Copy, ValueEnum)]
enum SvgRenderingChoice {
    Vector,
    Raster,
}

impl From<SvgRenderingChoice> for fulgur_raikiri::SvgRendering {
    fn from(choice: SvgRenderingChoice) -> Self {
        match choice {
            SvgRenderingChoice::Vector => Self::Vector,
            SvgRenderingChoice::Raster => Self::Raster,
        }
    }
}

fn read_text(path: Option<&Path>) -> Result<String> {
    if let Some(path) = path {
        return Ok(std::fs::read_to_string(path)?);
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(text)
}

fn base_dir(input: Option<&Path>) -> Result<PathBuf> {
    // Keep relative assets next to the input path even when it is a symlink.
    let base = match input
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
    {
        Some(parent) => parent.canonicalize()?,
        None => std::env::current_dir()?,
    };
    Ok(base)
}

const DEFAULT_TEMPLATE_NAME: &str = "template.html";

fn load_template(
    input: Option<&Path>,
    data: &Path,
    fuel: Option<u64>,
) -> Result<fulgur_blitz::Engine> {
    let source = read_text(input)?;
    let json = read_text((data != Path::new("-")).then_some(data))?;
    let values =
        serde_json::from_str(&json).map_err(|e| Error::Template(format!("invalid JSON: {e}")))?;
    let name = input
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or(DEFAULT_TEMPLATE_NAME);
    let mut builder = fulgur_blitz::Engine::builder()
        .template(name, source)
        .data(values);
    if let Some(limit) = fuel {
        builder = builder.template_fuel(limit);
    }
    Ok(builder.build())
}

fn expand_input(
    input: Option<&Path>,
    data: Option<&Path>,
    fuel: Option<u64>,
) -> Result<(String, PathBuf)> {
    let base = base_dir(input)?;
    let html = match data {
        Some(path) => load_template(input, path, fuel)?.expand_template()?,
        None => read_text(input)?,
    };
    Ok((html, base))
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Render {
            input,
            stdin,
            data,
            template_fuel,
            output,
            engine,
            stream,
            verapdf,
            svg_rendering,
            svg_raster_scale,
            args,
        } => {
            if stdin && data.as_deref() == Some(Path::new("-")) {
                return Err(Error::Other("--stdin and --data - both read stdin".into()));
            }
            let config = args.config();
            config.validate()?;
            if stream && engine != EngineChoice::Raikiri {
                return Err(Error::Other("--stream requires --engine raikiri".into()));
            }
            if config.pdf_ua && verapdf.is_none() {
                return Err(Error::Other(
                    "--pdf-ua requires --verapdf <EXECUTABLE>".into(),
                ));
            }
            let assets = args.assets()?;
            let system_fonts = args.system_fonts();
            if engine == EngineChoice::Blitz
                && (svg_rendering.is_some() || svg_raster_scale.is_some())
            {
                return Err(Error::Other(
                    "--svg-rendering and --svg-raster-scale require --engine raikiri".into(),
                ));
            }
            if let Some(scale) = svg_raster_scale
                && !(scale.is_finite() && scale > 0.0)
            {
                return Err(Error::Other(
                    "--svg-raster-scale must be a number greater than zero".into(),
                ));
            }
            let render = |out: &mut dyn std::io::Write| {
                let input = input.as_deref();
                let data = data.as_deref();
                if engine == EngineChoice::Blitz {
                    return if let (Some(path), None) = (input, data) {
                        blitz::render(path, &config, assets, system_fonts, verapdf.as_deref(), out)
                    } else {
                        let (html, base) = expand_input(input, data, template_fuel)?;
                        blitz::render_html(
                            &html,
                            &base,
                            &config,
                            assets,
                            system_fonts,
                            verapdf.as_deref(),
                            out,
                        )
                    };
                }
                let defaults = fulgur_raikiri::RenderOptions::default();
                let options = fulgur_raikiri::RenderOptions {
                    assets: Some(&assets),
                    system_fonts,
                    svg_rendering: svg_rendering.map_or(defaults.svg_rendering, Into::into),
                    svg_raster_scale: svg_raster_scale.unwrap_or(defaults.svg_raster_scale),
                };
                let mut renderer = fulgur_raikiri::Renderer::new(options)?;
                if let Some(program) = &verapdf {
                    renderer = renderer.with_verapdf(program, None);
                }
                if let (Some(path), None) = (input, data) {
                    if stream {
                        return renderer.render_streaming_to(path, &config, out);
                    }
                    return renderer.render_to(path, &config, out);
                }
                if let Some(name) = input.and_then(Path::file_name) {
                    renderer = renderer.with_document_name(Path::new(name));
                } else if data.is_some() {
                    // Use the same virtual filename as MiniJinja for stdin templates.
                    renderer = renderer.with_document_name(Path::new(DEFAULT_TEMPLATE_NAME));
                }
                if stream && data.is_none() {
                    let base = base_dir(input)?;
                    return renderer.render_reader_streaming_to(
                        std::io::stdin().lock(),
                        Some(&base),
                        &config,
                        out,
                    );
                }
                if stream && let Some(path) = data {
                    let base = base_dir(input)?;
                    let template = load_template(input, path, template_fuel)?;
                    return renderer.render_generated_streaming_to(
                        Some(&base),
                        &config,
                        out,
                        |writer| template.expand_template_to(writer),
                    );
                }
                let (html, base) = expand_input(input, data, template_fuel)?;
                renderer.render_html_to(&html, Some(&base), &config, out)
            };
            use fulgur_pdf::output::{buffered_output, layout_file_output, stream_file_output};
            if output == Path::new("-") {
                #[cfg(unix)]
                let guard = stdout::StdoutIsolator::install()
                    .ok_or_else(|| Error::Other("cannot isolate PDF output".into()))?;
                #[cfg(unix)]
                return buffered_output(&mut &guard, render);
                #[cfg(not(unix))]
                return buffered_output(&mut std::io::stdout(), render);
            }
            if stream {
                stream_file_output(&output, render)
            } else {
                layout_file_output(&output, render)
            }
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}
