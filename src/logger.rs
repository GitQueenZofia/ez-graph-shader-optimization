// checking if the output is a terminal
use std::io::IsTerminal;
// working with file paths
use std::path::Path;
// global flags
use std::sync::atomic::{ AtomicBool, Ordering };
// locks
use std::sync::{ Mutex, MutexGuard };
// measuring run time
use std::time::{ Duration, Instant };

const FILE_COLORS: &[(&str, u8)] = &[
    ("lexer.rs", 39),
    ("parser.rs", 141),
    ("add_to_rec.rs", 208),
    ("analysis.rs", 220),
    ("rules.rs", 201),
    ("from_egraph.rs", 209),
    ("to_glsl.rs", 75),
    ("glsl_helpers.rs", 180),
    ("optimize.rs", 147),
    ("main.rs", 252),
];

const DEFAULT_COLOR: u8 = 250;
const ERROR_COLOR: u8 = 196;
const WARNING_COLOR: u8 = 214;
const INFO_COLOR: u8 = 111;

/// Set by `--quiet`: info messages are not printed.
static QUIET: AtomicBool = AtomicBool::new(false);

/// `--quiet`: hide info messages; errors and warnings are still shown.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

fn file_name(file: &str) -> &str {
    Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(file)
}

fn file_color(file: &str) -> u8 {
    let name = file_name(file);

    FILE_COLORS.iter()
        .find(|(f, _)| *f == name)
        .map(|&(_, color)| color)
        .unwrap_or(DEFAULT_COLOR)
}

fn colors_enabled() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn paint(text: &str, color: u8, enabled: bool) -> String {
    if enabled { format!("\x1b[1;38;5;{color}m{text}\x1b[0m") } else { text.to_string() }
}

/// `level [stage] file:line:col: message`
fn format_message(
    level: &str,
    stage: &str,
    file: &str,
    line: u32,
    column: u32,
    message: &str,
    colored: bool
) -> String {
    let level_color = if level == "warning" { WARNING_COLOR } else { ERROR_COLOR };
    let location = format!("[{stage}] {}:{line}:{column}", file_name(file));

    format!(
        "{} {}: {message}",
        paint(level, level_color, colored),
        paint(&location, file_color(file), colored)
    )
}

/// `info [stage] message`, with `[stage]` in the file's colour
fn format_info(stage: &str, file: &str, message: &str, colored: bool) -> String {
    format!(
        "{} {}: {message}",
        paint("info", INFO_COLOR, colored),
        paint(&format!("[{stage}]"), file_color(file), colored)
    )
}

pub fn format_duration(duration: Duration) -> String {
    if duration.as_secs() == 0 {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.2} s", duration.as_secs_f64())
    }
}

/// `log_info!`
pub fn log_info(stage: &str, file: &str, message: &str) {
    if QUIET.load(Ordering::Relaxed) {
        return;
    }
    eprintln!("{}", format_info(stage, file, message, colors_enabled()));
}

/// `log_start!`
pub fn log_start(stage: &str, file: &str) -> Instant {
    log_info(stage, file, "started");
    Instant::now()
}

/// `log_done!`
pub fn log_done(stage: &str, file: &str, start: Instant, details: &str) {
    crate::report::add_step_time(stage, start.elapsed().as_secs_f64() * 1000.0);
    let time = format_duration(start.elapsed());
    if details.is_empty() {
        log_info(stage, file, &format!("done in {time}"));
    } else {
        log_info(stage, file, &format!("done in {time}: {details}"));
    }
}

/// `log_error!`
pub fn log_error(stage: &str, file: &str, line: u32, column: u32, message: &str) {
    eprintln!("{}", format_message("error", stage, file, line, column, message, colors_enabled()));
}

/// `log_warning!`
pub fn log_warning(stage: &str, file: &str, line: u32, column: u32, message: &str) {
    eprintln!(
        "{}",
        format_message("warning", stage, file, line, column, message, colors_enabled())
    );
}

#[macro_export]
macro_rules! log_error {
    (
        $stage:expr,
        $($arg:tt)*
    ) => {
        $crate::logger::log_error($stage, file!(), line!(), column!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_warning {
    (
        $stage:expr,
        $($arg:tt)*
    ) => {
        $crate::logger::log_warning($stage, file!(), line!(), column!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_info {
    (
        $stage:expr,
        $($arg:tt)*
    ) => {
        $crate::logger::log_info($stage, file!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_start {
    ($stage:expr) => {
        $crate::logger::log_start($stage, file!())
    };
}

/// `log_done!("parsing", start)` prints `info [parsing]: done in 5 ms`;
/// `log_done!("lexing", start, "{} tokens", n)` adds `: 1843 tokens`.
#[macro_export]
macro_rules! log_done {
    ($stage:expr, $start:expr) => {
        $crate::logger::log_done($stage, file!(), $start, "")
    };
    (
        $stage:expr,
        $start:expr,
        $($arg:tt)*
    ) => {
        $crate::logger::log_done($stage, file!(), $start, &format!($($arg)*))
    };
}

/// `log_lock!`
pub fn log_lock<'a, T>(
    stage: &str,
    file: &str,
    line: u32,
    column: u32,
    name: &str,
    mutex: &'a Mutex<T>
) -> MutexGuard<'a, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        let message = format!("{name} lock is poisoned");
        log_error(stage, file, line, column, &message);
        crate::report::record_error(message);
        crate::sets::set_skip_optimization(true);
        poisoned.into_inner()
    })
}

#[macro_export]
macro_rules! log_lock {
    ($stage:expr, $mutex:expr) => {
        $crate::logger::log_lock($stage, file!(), line!(), column!(), stringify!($mutex), &$mutex)
    };
}

#[macro_export]
macro_rules! log_error_and_skip_opt {
    (
        $stage:expr,
        $($arg:tt)*
    ) => {
        {
        let message = format!($($arg)*);
        $crate::log_error!($stage, "{message}");
        $crate::report::record_error(message);
        $crate::skip_optimization!();
        }
    };
}

#[macro_export]
macro_rules! skip_optimization {
    () => {
        $crate::sets::set_skip_optimization(true)
    };
}

#[macro_export]
macro_rules! unsupported {
    ($repo:expr, $what:expr, $value:expr) => {
        {
        $crate::log_error_and_skip_opt!("adding to e-graph", "unsupported {}: {:?}", $what, $value);
        $repo.add($crate::Math::IntConstant(0))
        }
    };
}

#[macro_export]
macro_rules! invalid_value {
    ($what:expr, $value:expr) => {
        {
        $crate::log_error_and_skip_opt!("adding to e-graph", "invalid {}: {:?}", $what, $value);
        ::ordered_float::NotNan::default()
        }
    };
}

#[macro_export]
macro_rules! check_args {
    ($repo:expr, $name:expr, $args:expr, $n:expr) => {
        if $args.len() != $n {
            $crate::log_error_and_skip_opt!(
                "adding to e-graph",
                "`{}` expects {} argument(s), got {}: {:?}",
                $name,
                $n,
                $args.len(),
                $args
            );
            return $repo.add($crate::Math::IntConstant(0));
        }
    };
    ($repo:expr, $name:expr, $args:expr, $min:expr, $max:expr) => {
        if !($min..=$max).contains(&$args.len()) {
            $crate::log_error_and_skip_opt!(
                "adding to e-graph",
                "`{}` expects {}..={} argument(s), got {}: {:?}",
                $name,
                $min,
                $max,
                $args.len(),
                $args
            );
            return $repo.add($crate::Math::IntConstant(0));
        }
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn error_names_stage_file_position_and_message() {
        assert_eq!(
            super::format_message("error", "lexing", "src/lexer.rs", 3, 4, "boom", false),
            "error [lexing] lexer.rs:3:4: boom"
        );
    }

    #[test]
    fn warning_is_printed_as_a_warning() {
        assert_eq!(
            super::format_message("warning", "parsing", "src/parser.rs", 1, 2, "hmm", false),
            "warning [parsing] parser.rs:1:2: hmm"
        );
    }

    #[test]
    fn info_names_stage_and_message() {
        assert_eq!(
            super::format_info("parsing", "src/main.rs", "started", false),
            "info [parsing]: started"
        );
    }

    #[test]
    fn durations_are_ms_or_seconds() {
        use std::time::Duration;
        assert_eq!(super::format_duration(Duration::from_millis(12)), "12 ms");
        assert_eq!(super::format_duration(Duration::from_millis(1530)), "1.53 s");
    }

    #[test]
    fn log_warning_macro_expands_and_runs() {
        log_warning!("parsing", "value was {}", 42);
    }

    #[test]
    fn files_have_distinct_colors() {
        assert_ne!(super::file_color("src/lexer.rs"), super::file_color(r"src\parser.rs"));
        assert_eq!(super::file_color("src/unknown.rs"), super::DEFAULT_COLOR);
    }

    #[test]
    fn no_file_colour_is_green() {
        // colours 16..=231 are a 6x6x6 RGB cube: green when the green level clearly dominates
        let is_green = |c: u8| {
            if !(16..=231).contains(&c) {
                return false;
            }
            let (r, g, b) = ((c - 16) / 36, ((c - 16) / 6) % 6, (c - 16) % 6);
            g >= 2 && g > r && g > b
        };

        for (file, color) in super::FILE_COLORS {
            assert!(!is_green(*color), "{file} has a green colour ({color})");
        }
        assert!(!is_green(super::DEFAULT_COLOR));
        assert!(!is_green(super::ERROR_COLOR) && !is_green(super::WARNING_COLOR));
        assert!(!is_green(super::INFO_COLOR));
    }

    #[test]
    fn log_error_macro_expands_and_runs() {
        log_error!("parsing", "value was {}", 42);
    }

    // Only type-checked, never run: running them would flip the global flag other tests read.
    #[allow(dead_code)]
    fn skip_optimization_macros_compile() {
        skip_optimization!();
        log_error_and_skip_opt!("parsing", "value was {}", 42);
    }
}
