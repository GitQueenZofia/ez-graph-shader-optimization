// maps
use std::collections::HashMap;

// equality saturation and extraction
use egg::{ Extractor, RecExpr, Runner };
// the GLSL AST
use glsl::syntax::TranslationUnit;

use crate::{ rules, AddToRec, CostFn, GlslAnalysis, Math };

/// Why rewriting stopped
fn describe_stop_reason(reason: Option<&egg::StopReason>) -> String {
    match reason {
        Some(egg::StopReason::Saturated) => "saturated".to_string(),
        Some(egg::StopReason::IterationLimit(iterations)) =>
            format!("iteration limit ({iterations})"),
        Some(egg::StopReason::NodeLimit(nodes)) => format!("node limit ({nodes} nodes)"),
        Some(egg::StopReason::TimeLimit(seconds)) => format!("time limit ({seconds:.1} s)"),
        Some(egg::StopReason::Other(reason)) => reason.clone(),
        None => "unknown".to_string(),
    }
}

// default limits of equality saturation
pub const DEFAULT_TIME_LIMIT_SECS: u64 = 600;
pub const DEFAULT_NODE_LIMIT: usize = 1_000_000;
pub const DEFAULT_ITER_LIMIT: usize = 100;

/// Runs equality saturation
pub fn run_rules(
    rec: &RecExpr<Math>,
    time_secs: u64,
    nodes: usize,
    iterations: usize
) -> Runner<Math, GlslAnalysis, ()> {
    let start = crate::log_start!("rewriting");
    let runner = Runner::default()
        .with_time_limit(std::time::Duration::from_secs(time_secs))
        .with_iter_limit(iterations)
        .with_node_limit(nodes)
        .with_expr(rec)
        .run(&rules::rules());
    // where the time went: matching patterns, applying rules (incl. their conditions), rebuilding
    let (search, apply, rebuild) = runner.iterations
        .iter()
        .fold((0.0, 0.0, 0.0), |(s, a, r), it| {
            (s + it.search_time, a + it.apply_time, r + it.rebuild_time)
        });
    let stop_reason = describe_stop_reason(runner.stop_reason.as_ref());
    crate::report::with(|r| {
        r.iterations = runner.iterations.len();
        r.egraph_nodes = runner.egraph.total_number_of_nodes();
        r.egraph_classes = runner.egraph.number_of_classes();
        r.search_s = search;
        r.apply_s = apply;
        r.rebuild_s = rebuild;
    });
    crate::log_done!(
        "rewriting",
        start,
        "{} iterations, {} nodes, stopped: {stop_reason} (search {search:.2} s, apply {apply:.2} s, rebuild {rebuild:.2} s)",
        runner.iterations.len(),
        runner.egraph.total_number_of_nodes()
    );
    crate::sets::set_stop_reason(stop_reason);

    if let Some(egg::StopReason::TimeLimit(seconds)) = &runner.stop_reason {
        crate::log_warning!(
            "optimizing",
            "rewriting stopped by the {time_secs}s time limit after {seconds:.1}s; the result depends on the machine's speed and is not reproducible"
        );
    }

    runner
}

pub trait Optimize {
    fn optimize_expr(self, time_secs: u64, nodes: usize, iterations: usize) -> Self;
}

impl Optimize for TranslationUnit {
    fn optimize_expr(self, time_secs: u64, nodes: usize, iterations: usize) -> Self {
        let start = crate::log_start!("adding to e-graph");
        let mut rec = RecExpr::default();
        self.add_to_recexpr(&mut rec);
        crate::log_done!("adding to e-graph", start, "{} nodes", rec.as_ref().len());

        // CSE
        let info = crate::cse::collect_cse_info(&rec, rec.root(), crate::sets::GLOBAL_SCOPE);
        *crate::log_lock!("optimizing", crate::IMPURE_FUNCTIONS) =
            crate::cse::functions_with_side_effects(&info);

        let cost_before = {
            let mut egraph: egg::EGraph<Math, GlslAnalysis> = egg::EGraph::new(GlslAnalysis);
            let root = egraph.add_expr(&rec);
            egraph.rebuild();
            let extractor = Extractor::new(&egraph, CostFn { egraph: &egraph });
            extractor.find_best_cost(root)
        };
        crate::report::with(|r| {
            r.cost_before = Some(cost_before);
        });

        let runner = run_rules(&rec, time_secs, nodes, iterations);

        let root = runner.roots[0];

        let extractor = Extractor::new(&runner.egraph, CostFn { egraph: &runner.egraph });

        let start = crate::log_start!("extracting");
        let (best_cost, best_rec_expr) = extractor.find_best(root);
        crate::log_done!(
            "extracting",
            start,
            "cost {best_cost:.3e}, {} nodes",
            best_rec_expr.as_ref().len()
        );

        crate::report::with(|r| {
            r.cost_after = Some(best_cost);
        });

        let start = crate::log_start!("cse");
        let cse_vars = if crate::sets::cse_enabled() {
            crate::cse::find_cse_vars(&best_rec_expr)
        } else {
            HashMap::new()
        };
        let eliminated: usize = cse_vars
            .values()
            .map(|temp| temp.uses - 1)
            .sum();
        crate::log_done!("cse", start, "{} temps, {eliminated} eliminated", cse_vars.len());
        if crate::sets::cse_enabled() {
            crate::report::with(|r| {
                r.cse_temps = Some(cse_vars.len());
                r.cse_eliminated = Some(eliminated);
            });
        }

        let start = crate::log_start!("converting from e-graph");
        let optimized = crate::from_egraph::convert(&best_rec_expr, &cse_vars);
        crate::log_done!("converting from e-graph", start);
        optimized
    }
}
