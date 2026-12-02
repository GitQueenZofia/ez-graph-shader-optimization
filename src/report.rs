// global state
use std::sync::{ LazyLock, Mutex };

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub input: String,
    pub output: String,
    pub success: bool,
    pub error: String,
    pub settings: Vec<(String, String)>,

    // equality saturation
    pub iterations: usize,
    pub egraph_nodes: usize,
    pub egraph_classes: usize,
    pub search_s: f64,
    pub apply_s: f64,
    pub rebuild_s: f64,

    pub cost_before: Option<f64>,
    pub cost_after: Option<f64>,
    pub cse_temps: Option<usize>,
    pub cse_eliminated: Option<usize>,

    /// (step, milliseconds) in the order the steps finished; a repeated step is summed
    pub steps_ms: Vec<(String, f64)>,
    pub total_ms: f64,
}

static REPORT: LazyLock<Mutex<Report>> = LazyLock::new(|| Mutex::new(Report::default()));

/// Runs `f` on the report of this run.
pub fn with<R>(f: impl FnOnce(&mut Report) -> R) -> R {
    let mut report = REPORT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut report)
}

/// Records the error of this run. Only the first one is kept.
pub fn record_error(message: impl Into<String>) {
    with(|r| {
        if r.error.is_empty() {
            r.error = message.into();
        }
    });
}

/// A copy of the report of this run.
pub fn snapshot() -> Report {
    with(|r| r.clone())
}

/// Adds `ms` to the time of `step` (called by `logger::log_done`).
pub fn add_step_time(step: &str, ms: f64) {
    with(|r| {
        if let Some(entry) = r.steps_ms.iter_mut().find(|(name, _)| name == step) {
            entry.1 += ms;
        } else {
            r.steps_ms.push((step.to_string(), ms));
        }
    });
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_number(value: f64) -> String {
    if value.is_finite() { format!("{value}") } else { "null".to_string() }
}

fn json_option(value: Option<f64>) -> String {
    value.map_or("null".to_string(), json_number)
}

fn json_count(value: Option<usize>) -> String {
    value.map_or("null".to_string(), |count| count.to_string())
}

impl Report {
    pub fn to_json(&self) -> String {
        let object = |pairs: &[(String, String)]| {
            let fields: Vec<String> = pairs
                .iter()
                .map(|(key, value)| format!("    {}: {}", json_string(key), value))
                .collect();
            format!("{{\n{}\n  }}", fields.join(",\n"))
        };
        let settings: Vec<(String, String)> = self.settings
            .iter()
            .map(|(k, v)| (k.clone(), json_string(v)))
            .collect();
        let steps: Vec<(String, String)> = self.steps_ms
            .iter()
            .map(|(k, v)| (k.clone(), json_number(*v)))
            .collect();

        let fields = [
            ("input", json_string(&self.input)),
            ("output", json_string(&self.output)),
            ("success", self.success.to_string()),
            ("error", json_string(&self.error)),
            ("settings", object(&settings)),
            ("stop_reason", json_string(&crate::sets::stop_reason().unwrap_or_default())),
            ("iterations", self.iterations.to_string()),
            ("egraph_nodes", self.egraph_nodes.to_string()),
            ("egraph_classes", self.egraph_classes.to_string()),
            ("search_s", json_number(self.search_s)),
            ("apply_s", json_number(self.apply_s)),
            ("rebuild_s", json_number(self.rebuild_s)),
            ("cost_before", json_option(self.cost_before)),
            ("cost_after", json_option(self.cost_after)),
            ("cse_temps", json_count(self.cse_temps)),
            ("cse_eliminated", json_count(self.cse_eliminated)),
            ("steps_ms", object(&steps)),
            ("total_ms", json_number(self.total_ms)),
        ];
        let body: Vec<String> = fields
            .iter()
            .map(|(key, value)| format!("  {}: {}", json_string(key), value))
            .collect();
        format!("{{\n{}\n}}\n", body.join(",\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escapes_and_handles_missing_values() {
        let report = Report {
            input: "C:\\shaders\\a \"b\".glsl".to_string(),
            cost_after: Some(12.5),
            settings: vec![("cse".to_string(), "on".to_string())],
            steps_ms: vec![("parsing".to_string(), 1.25)],
            ..Report::default()
        };
        let json = report.to_json();
        assert!(json.contains(r#""input": "C:\\shaders\\a \"b\".glsl""#), "{json}");
        assert!(json.contains(r#""cost_before": null"#), "{json}");
        assert!(json.contains(r#""cost_after": 12.5"#), "{json}");
        assert!(json.contains(r#""parsing": 1.25"#), "{json}");
        assert!(json.contains(r#""cse": "on""#), "{json}");
    }
}
