// reading/writing files
use std::fs;
// unwinding panics
use std::panic::AssertUnwindSafe;
// the exit status returned from `main`
use std::process::ExitCode;
// for measuring run time
use std::time::Instant;

// for pretty-printing the errors with colors
use ariadne::{ Config, IndexType, Label, Report, ReportKind, Source };
// parser combinators, and the parts of a `Rich` error used to build custom error messages
use chumsky::{ error::{ Rich, RichPattern, RichReason }, span::SimpleSpan, Parser };
// format the generated GLSL
use clang_format::{ clang_format_with_style, ClangFormatStyle };
// for parsing args
use clap::Parser as _;

use ez_graph::lexer::lexer;
use ez_graph::parser::{ to_token_stream, translation_unit };
use ez_graph::token::Token;
use ez_graph::{
    log_done,
    log_error,
    log_info,
    log_start,
    should_skip_optimization,
    Optimize,
    ToGlsl,
};

#[derive(clap::Parser, Debug)]
#[command(
    about = "Optimizer of GLSL shaders based on e-graphs and equality saturation",
    after_help = "Example:\n  ez_graph shader.frag -o out.frag --unroll 4 --report run.json"
)]
struct Args {
    /// the GLSL shader to optimize
    input: String,

    /// where to write the optimized shader (default: `<input>_optimized.<ext>` next to the input)
    #[arg(short, long, value_name = "PATH", help_heading = "Output")]
    output: Option<String>,

    /// write a JSON summary of the run
    #[arg(long, value_name = "PATH", help_heading = "Output")]
    report: Option<String>,

    /// save the tokens, the AST and the optimized AST next to the input
    /// (`<input>_tokens.<ext>`, `<input>_ast.<ext>`, `<input>_ast_optimized.<ext>`)
    #[arg(short, long, help_heading = "Output")]
    debug: bool,

    /// don't print info messages about the steps (errors and warnings are still shown)
    #[arg(short, long, help_heading = "Output")]
    quiet: bool,

    /// unroll `for` loops: a loop with at most FACTOR iterations is unrolled completely,
    /// a longer one does FACTOR iterations per step (0 = no unrolling)
    #[arg(
        long,
        value_name = "FACTOR",
        default_value_t = 0,
        value_parser = clap::value_parser!(i32).range(0..),
        help_heading = "Optimization"
    )]
    unroll: i32,

    /// don't replace common subexpressions with temporary variables (CSE)
    #[arg(long, help_heading = "Optimization")]
    no_cse: bool,

    /// time limit of equality saturation in seconds
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = ez_graph::DEFAULT_TIME_LIMIT_SECS,
        help_heading = "Saturation limits"
    )]
    time_limit: u64,

    /// node limit of equality saturation
    #[arg(
        long,
        value_name = "NODES",
        default_value_t = ez_graph::DEFAULT_NODE_LIMIT,
        help_heading = "Saturation limits"
    )]
    node_limit: usize,

    /// iteration limit of equality saturation
    #[arg(
        long,
        value_name = "ITERATIONS",
        default_value_t = ez_graph::DEFAULT_ITER_LIMIT,
        help_heading = "Saturation limits"
    )]
    iter_limit: usize,
}

/// Logs the error, records it in the report and returns from `main` with a failure.
/// A macro, so the log shows the line of the failure
macro_rules! fail {
    ($($arg:tt)*) => {
        {
        let message = format!($($arg)*);
        log_error!("main", "{message}");
        ez_graph::report::record_error(message);
        return ExitCode::FAILURE;
        }
    };
}

macro_rules! fail_if_skipped {
    () => {
        if should_skip_optimization() {
            fail!("optimization was skipped, no optimized file was created");
        }
    };
}

/// `<input>_<suffix>.<ext>`, e.g. `a.glsl` -> `a_optimized.glsl`
fn path_with_suffix(input_path: &str, suffix: &str) -> String {
    // a dot before the last path separator is part of a directory name, not an extension
    let dot_pos = input_path.rfind('.').filter(|&dot| !input_path[dot..].contains(['/', '\\']));
    if let Some(dot_pos) = dot_pos {
        let (base, ext) = input_path.split_at(dot_pos);
        format!("{}_{}{}", base, suffix, ext)
    } else {
        format!("{}_{}", input_path, suffix)
    }
}

fn main() -> ExitCode {
    let mut args = Args::parse();
    let report_path = args.report.take();
    let total_start = Instant::now();

    let exit_code = std::panic
        ::catch_unwind(AssertUnwindSafe(|| run(args, total_start)))
        .unwrap_or(ExitCode::FAILURE);

    // written here so that it also covers every failure and panic in `run`
    if let Some(path) = report_path {
        let mut report = ez_graph::report::snapshot();
        report.total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
        if !report.success && report.error.is_empty() {
            report.error = "the optimized shader was not written (see the log)".to_string();
        }
        if let Err(error) = fs::write(&path, report.to_json()) {
            log_error!("main", "failed to write the report {path:?}: {error}");
        }
    }
    exit_code
}

fn run(args: Args, total_start: Instant) -> ExitCode {
    // set the global settings for the optimization
    let input_path = &args.input;
    ez_graph::logger::set_quiet(args.quiet);
    ez_graph::sets::set_unroll_factor(args.unroll);
    ez_graph::sets::set_cse_enabled(!args.no_cse);
    let output_path = args.output.unwrap_or_else(|| path_with_suffix(input_path, "optimized"));
    let cse = if args.no_cse { "off" } else { "on" };
    ez_graph::report::with(|r| {
        r.input = input_path.clone();
        r.output = output_path.clone();
        r.settings = vec![
            ("unroll".to_string(), args.unroll.to_string()),
            ("cse".to_string(), cse.to_string()),
            ("time_limit_s".to_string(), args.time_limit.to_string()),
            ("node_limit".to_string(), args.node_limit.to_string()),
            ("iter_limit".to_string(), args.iter_limit.to_string())
        ];
    });
    log_info!(
        "main",
        "loop unrolling: {}, cse: {}",
        if args.unroll > 0 {
            format!("factor {}", args.unroll)
        } else {
            "off".to_string()
        },
        cse
    );

    // read the input file
    let src = match fs::read_to_string(input_path) {
        Ok(src) => src,
        Err(error) => fail!("failed to read input file {input_path:?}: {error}"),
    };

    // run lexer
    let start = log_start!("lexing");
    let tokens: Vec<(Token, SimpleSpan)> = match lexer().parse(&src).into_result() {
        Ok(tokens) => tokens,
        Err(errs) => {
            report_errors("Lexer", input_path, errs, &src);
            ez_graph::report::record_error("lexer error");
            return ExitCode::FAILURE;
        }
    };
    log_done!("lexing", start, "{} tokens", tokens.len());

    if args.debug {
        let tokens_string = tokens
            .iter()
            .map(|t| format!("{:?}", t))
            .collect::<Vec<_>>()
            .join("\n");
        save_debug_dump(input_path, tokens_string, "tokens");
    }

    let token_stream = to_token_stream(&src, tokens);

    // run parser
    let start = log_start!("parsing");
    let glsl = match translation_unit().parse(token_stream).into_result() {
        Ok(glsl) => glsl,
        Err(errs) => {
            report_errors("Parser", input_path, errs, &src);
            ez_graph::report::record_error("parser error");
            return ExitCode::FAILURE;
        }
    };
    log_done!("parsing", start);
    if args.debug {
        save_debug_dump(input_path, format!("{:#?}", glsl), "ast");
    }
    fail_if_skipped!();

    // run optimization
    let optimized_glsl = glsl.optimize_expr(args.time_limit, args.node_limit, args.iter_limit);
    fail_if_skipped!();
    if args.debug {
        save_debug_dump(input_path, format!("{:#?}", optimized_glsl), "ast_optimized");
    }

    // convert to GLSL and write the output file
    let start = log_start!("generating GLSL");
    let generated_code: String = optimized_glsl.to_glsl();
    log_done!("generating GLSL", start);
    fail_if_skipped!();

    if let Some(parent) = std::path::Path::new(&output_path).parent() {
        let _ = fs::create_dir_all(parent);
    }

    // format code
    let start = log_start!("formatting");
    let formatted: String = match
        clang_format_with_style(&generated_code, &ClangFormatStyle::WebKit)
    {
        Ok(formatted) => formatted,
        Err(error) => fail!("clang-format failed on the generated GLSL: {error:?}"),
    };
    log_done!("formatting", start);

    if let Err(error) = fs::write(&output_path, formatted) {
        fail!("failed to write {output_path:?}: {error}");
    }
    log_info!("main", "wrote {output_path}");
    ez_graph::report::with(|r| {
        r.success = true;
    });
    log_info!("main", "finished in {}", ez_graph::logger::format_duration(total_start.elapsed()));

    ExitCode::SUCCESS
}

fn save_debug_dump(input_path: &str, code: String, suffix: &str) {
    let output_path = path_with_suffix(input_path, suffix);

    if let Err(error) = fs::write(&output_path, code) {
        log_error!("main", "failed to write {output_path:?}: {error}");
    }
}

const MAX_EXPECTED: usize = 20;
const REPORT_COLOR: ariadne::Color = ariadne::Color::Rgb(160, 65, 0);

/// Shows newline/tab/other control characters as escapes.
fn escape_control(text: &str) -> String {
    text.chars()
        .map(|c| {
            match c {
                '\n' => "\\n".to_string(),
                '\t' => "\\t".to_string(),
                '\r' => "\\r".to_string(),
                c if c.is_control() => format!("\\x{:02X}", c as u32),
                c => c.to_string(),
            }
        })
        .collect()
}

/// One entry of an "expected ..." list.
fn describe_expected<T: std::fmt::Display>(pattern: &RichPattern<'_, T>) -> Option<String> {
    match pattern {
        RichPattern::Token(token) => {
            let text = token.to_string();

            if text.chars().all(char::is_whitespace) {
                None
            } else {
                Some(format!("'{}'", escape_control(&text)))
            }
        }
        RichPattern::Label(label) => Some(label.to_string()),
        RichPattern::Identifier(name) => Some(format!("'{}'", name.trim_matches('"'))),
        RichPattern::Any => Some("anything".to_string()),
        RichPattern::EndOfInput => Some("end of input".to_string()),
        _ => Some("something else".to_string()),
    }
}

/// Readable one-line message.
fn describe_error<T: std::fmt::Display>(err: &Rich<T>) -> String {
    match err.reason() {
        RichReason::Custom(message) => escape_control(message),
        RichReason::ExpectedFound { expected, found } => {
            let found = match found {
                Some(token) => format!("'{}'", escape_control(&token.to_string())),
                None => "end of input".to_string(),
            };

            let mut items: Vec<String> = Vec::new();
            for item in expected.iter().filter_map(describe_expected) {
                if !items.contains(&item) {
                    items.push(item);
                }
            }

            if items.is_empty() {
                return format!("unexpected {found}");
            }

            let hidden = items.len().saturating_sub(MAX_EXPECTED);
            items.truncate(MAX_EXPECTED);

            let mut list = match items.split_last() {
                Some((last, rest)) if hidden == 0 && !rest.is_empty() => {
                    format!("{}, or {last}", rest.join(", "))
                }
                _ => items.join(", "),
            };
            if hidden > 0 {
                list.push_str(&format!(", and {hidden} more"));
            }

            format!("found {found}, expected {list}")
        }
    }
}

fn report_errors<T: std::fmt::Display>(
    stage: &str,
    input_path: &str,
    errs: Vec<Rich<T>>,
    src: &str
) {
    let source = Source::from(src);

    for err in errs {
        let span = err.span().into_range();

        let report = Report::build(ReportKind::Error, (input_path, span.clone()))
            .with_config(Config::new().with_index_type(IndexType::Byte))
            .with_message(format!("{stage} error"))
            .with_label(
                Label::new((input_path, span))
                    .with_message(
                        format!(
                            "Error: {}",
                            ariadne::StdoutFmt::fg(describe_error(&err), REPORT_COLOR)
                        )
                    )
                    .with_color(REPORT_COLOR)
            )
            .with_labels(
                err.contexts().map(|(context, ctx_span)| {
                    Label::new((input_path, ctx_span.into_range()))
                        .with_message(
                            format!(
                                "While parsing: {}",
                                ariadne::StdoutFmt::fg(context.to_string(), REPORT_COLOR)
                            )
                        )
                        .with_color(REPORT_COLOR)
                })
            )
            .finish();

        if let Err(error) = report.eprint((input_path, &source)) {
            log_error!("main", "failed to print the error report: {error}");
        }
    }
}
