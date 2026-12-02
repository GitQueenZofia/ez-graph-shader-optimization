// e-graphs and custom rule appliers
use egg::{ Applier, EGraph, Extractor, Id, Language, PatternAst, RecExpr, Subst, Symbol, Var };

use crate::{ GlslAnalysis, language::Math, log_error_and_skip_opt, log_lock };

/// a loop with at most this many iterations is unrolled completely
/// a longer one is unrolled into a loop doing this many iterations per step
fn max_unroll() -> i32 {
    crate::sets::unroll_factor()
}

pub enum InitPattern {
    Declaration {
        ty: Var,
        arr: Var,
    },
    Assignment,
}

pub struct LoopUnroller {
    pub init_pattern: InitPattern,
    pub var: Var,
    pub start: Var,
    pub cond: Var,
    pub inc: Var,
    pub body: Var,
    pub unrolled: std::sync::Mutex<std::collections::HashSet<Id>>,
}

/// Replaces every use of the variable `var_name` in `expr` with what `replacement` adds.
fn substitute_var(
    expr: &RecExpr<Math>,
    var_name: &str,
    replacement: impl Fn(&mut RecExpr<Math>) -> Id
) -> RecExpr<Math> {
    let mut new_expr = RecExpr::default();
    let mut id_map = vec![Id::from(0); expr.as_ref().len()];

    for (i, node) in expr.as_ref().iter().enumerate() {
        id_map[i] = match node {
            Math::Identifier(s) if s == var_name => replacement(&mut new_expr),
            // update modified children based on new ids from id_map,
            // the field and function names are copied unchanged
            _ => {
                let mut new_node = node.clone();
                new_node.update_children(|id| id_map[usize::from(id)]);
                match (&mut new_node, node) {
                    (Math::Field([_, field]), Math::Field([_, original])) => {
                        *field = new_expr.add(expr[*original].clone());
                    }
                    (Math::FunCall(ids), Math::FunCall(original)) if !ids.is_empty() => {
                        ids[0] = new_expr.add(expr[original[0]].clone());
                    }
                    _ => {}
                }
                new_expr.add(new_node)
            }
        };
    }
    new_expr
}

fn get_int_value(egraph: &EGraph<Math, GlslAnalysis>, id: Id) -> Option<i32> {
    egraph[id].nodes.iter().find_map(|node: &Math| {
        match node {
            Math::IntConstant(v) => Some(*v),
            Math::UIntConstant(v) => Some(*v as i32),
            _ => None,
        }
    })
}

impl Applier<Math, GlslAnalysis> for LoopUnroller {
    fn apply_one(
        &self,
        egraph: &mut EGraph<Math, GlslAnalysis>,
        eclass: Id,
        subst: &Subst,
        _searcher_ast: Option<&PatternAst<Math>>,
        _rule_name: Symbol
    ) -> Vec<Id> {
        if log_lock!("rules", self.unrolled).contains(&egraph.find(eclass)) {
            return vec![];
        }

        // get iteration variable start and end value
        let start_val: Option<i32> = get_int_value(egraph, subst[self.start]);
        let iteration_var_name = egraph[subst[self.var]].nodes.iter().find_map(|node| {
            if let Math::Identifier(name) = node { Some(name.clone()) } else { None }
        });

        // get end condition value and operator
        let mut end_val_initial = None;
        let mut cond = None;
        let var_eclass = egraph.find(subst[self.var]);

        for node in &egraph[subst[self.cond]].nodes {
            match node {
                | Math::LT([lhs, rhs])
                | Math::LTE([lhs, rhs])
                | Math::GT([lhs, rhs])
                | Math::GTE([lhs, rhs]) => {
                    if egraph.find(*lhs) == var_eclass {
                        // i < bound
                        end_val_initial = get_int_value(egraph, *rhs);
                        cond = Some(node.clone());
                    } else if egraph.find(*rhs) == var_eclass {
                        // bound > i
                        end_val_initial = get_int_value(egraph, *lhs);
                        let ids = [*lhs, *rhs];
                        cond = Some(match node {
                            Math::LT(_) => Math::GT(ids),
                            Math::LTE(_) => Math::GTE(ids),
                            Math::GT(_) => Math::LT(ids),
                            Math::GTE(_) => Math::LTE(ids),
                            _ => {
                                log_error_and_skip_opt!(
                                    "rules",
                                    "loop unrolling: expected a comparison node (<, <=, >, >=), found: {node:?}"
                                );
                                node.clone()
                            }
                        });
                    }
                }
                _ => {}
            }
        }

        // increment/decrement step
        let mut step_val_initial: Option<i32> = None;

        for node in &egraph[subst[self.inc]].nodes {
            let target = match node {
                | Math::PostInc([t])
                | Math::Inc([t])
                | Math::PostDec([t])
                | Math::Dec([t])
                | Math::AssignAdd([t, _])
                | Math::AssignSub([t, _]) => Some(*t),
                _ => None,
            };

            // only consider step that uses loop variable
            if target.is_none_or(|t| egraph.find(t) != var_eclass) {
                continue;
            }

            match node {
                Math::PostInc(_) | Math::Inc(_) => {
                    step_val_initial = Some(1);
                }
                Math::PostDec(_) | Math::Dec(_) => {
                    step_val_initial = Some(-1);
                }
                Math::AssignAdd([_, val_id]) => {
                    step_val_initial = get_int_value(egraph, *val_id);
                }
                Math::AssignSub([_, val_id]) => {
                    step_val_initial = get_int_value(egraph, *val_id).and_then(i32::checked_neg);
                }
                _ => {
                    log_error_and_skip_opt!(
                        "rules",
                        "loop unrolling: expected a loop increment (+=, -=, ++, --), found: {node:?}"
                    );
                }
            }
        }

        // unpack iteration parameters
        let (start, end_val_initial, step_val_initial, iteration_var_name, cond) = match
            (start_val, end_val_initial, step_val_initial, iteration_var_name, cond)
        {
            (Some(s), Some(e), Some(st), Some(v), Some(c)) => (s, e, st, v, c),
            _ => {
                return vec![];
            }
        };

        // <= to <, >= to >
        let end_norm = match cond {
            Math::LT(_) | Math::GT(_) => Some(end_val_initial),
            Math::LTE(_) => end_val_initial.checked_add(1),
            Math::GTE(_) => end_val_initial.checked_sub(1),
            _ => {
                return vec![];
            }
        };

        // every integer operation below is checked: if one overflows, the loop is left as it is
        let Some(end_norm) = end_norm else {
            return vec![];
        };

        let is_less_than = matches!(cond, Math::LT(_) | Math::LTE(_));

        // total new iterations to unroll
        let total_iters = if is_less_than && step_val_initial > 0 && start < end_norm {
            end_norm
                .checked_sub(start)
                .and_then(|distance| distance.checked_add(step_val_initial))
                .and_then(|distance| distance.checked_sub(1))
                .map(|distance| distance / step_val_initial)
        } else if !is_less_than && step_val_initial < 0 && start > end_norm {
            start
                .checked_sub(end_norm)
                .and_then(|distance| distance.checked_sub(step_val_initial))
                .and_then(|distance| distance.checked_sub(1))
                .and_then(|distance| step_val_initial.checked_neg().map(|step| distance / step))
        } else {
            return vec![];
        };

        let Some(total_iters) = total_iters else {
            return vec![];
        };

        // when the loop variable is global -> don't unroll: a function called in the body could
        // read or write it, and the unrolled body doesn't update it between iterations
        if crate::cse::is_global_variable(&iteration_var_name) {
            return vec![];
        }

        // get best expression for the body
        let best_body_expr = {
            let extractor = Extractor::new(&*egraph, crate::CostFn { egraph: &*egraph });
            let (_, best) = extractor.find_best(subst[self.body]);
            best
        };

        // when `break`/`continue` is inside the body -> don't unroll.
        if
            best_body_expr
                .as_ref()
                .iter()
                .any(|n| matches!(n, Math::Break | Math::Continue))
        {
            return vec![];
        }

        // when the loop variable is written inside the body (also by passing it to an
        // `out`/`inout` parameter, e.g. `modify(i)`) or a variable declared there hides it
        // -> don't unroll
        let body_root = Id::from(best_body_expr.as_ref().len() - 1);
        let body_info = crate::cse::collect_cse_info(&best_body_expr, body_root, "");
        if
            body_info.writes_per_function
                .values()
                .any(|writes| writes.contains(&iteration_var_name)) ||
            body_info.declaration_counts_per_function
                .values()
                .any(|declared| declared.contains_key(&iteration_var_name))
        {
            return vec![];
        }

        let mut final_statements = Vec::new();

        // unrolling, create body for each iteration
        if total_iters <= max_unroll() {
            // unroll all iterations
            for iter in 0..total_iters {
                let Some(actual_i) = iter
                    .checked_mul(step_val_initial)
                    .and_then(|distance| start.checked_add(distance)) else {
                    return vec![];
                };
                let iteration_body = substitute_var(&best_body_expr, &iteration_var_name, |e| {
                    e.add(Math::IntConstant(actual_i))
                });
                let iteration_id = egraph.add_expr(&iteration_body);
                final_statements.push(iteration_id);
            }
        } else {
            // break iterations into chunks
            let remainder = total_iters % max_unroll();
            let chunked_iters = total_iters - remainder;

            // max_unroll() iters into one iters
            let mut chunked_stmts = Vec::new();
            for offset in 0..max_unroll() {
                if offset == 0 {
                    chunked_stmts.push(subst[self.body]);
                } else {
                    let Some(offset_value) = offset.checked_mul(step_val_initial) else {
                        return vec![];
                    };
                    let offset_body = substitute_var(&best_body_expr, &iteration_var_name, |e| {
                        let var_id = e.add(Math::Identifier(iteration_var_name.clone()));
                        let offset_id = e.add(Math::IntConstant(offset_value));
                        e.add(Math::Add([var_id, offset_id]))
                    });
                    let offset_id = egraph.add_expr(&offset_body);
                    chunked_stmts.push(offset_id);
                }
            }

            // create statement and compound statement
            let chunked_compound_statement = egraph.add(Math::CompoundStatement(chunked_stmts));
            let chunked_statement = egraph.add(Math::Statement([chunked_compound_statement]));

            let init_stmt_id = match &self.init_pattern {
                // for(int i = 0; ...)
                InitPattern::Declaration { ty, arr } => {
                    let init_simple = egraph.add(Math::InitializerSimple([subst[self.start]]));
                    let initializer = egraph.add(Math::Initializer([init_simple]));
                    let single_decl = egraph.add(
                        Math::SingleDeclaration([
                            subst[*ty],
                            subst[self.var],
                            subst[*arr],
                            initializer,
                        ])
                    );
                    let init_decl_list = egraph.add(
                        Math::InitDeclaratorList([single_decl].to_vec())
                    );
                    let declaration = egraph.add(Math::Declaration([init_decl_list]));
                    egraph.add(Math::ForInitStatement([declaration]))
                }
                // for(i = 0; ...)
                InitPattern::Assignment => {
                    let assign_id = egraph.add(
                        Math::AssignEqual([subst[self.var], subst[self.start]])
                    );
                    egraph.add(Math::ForInitStatement([assign_id]))
                }
            };

            let var_id = subst[self.var];

            // new condition
            let Some(chunked_end_norm) = chunked_iters
                .checked_mul(step_val_initial)
                .and_then(|distance| start.checked_add(distance)) else {
                return vec![];
            };
            let chunked_end_final = match cond {
                Math::LT(_) | Math::GT(_) => Some(chunked_end_norm),
                Math::LTE(_) => chunked_end_norm.checked_sub(1),
                Math::GTE(_) => chunked_end_norm.checked_add(1),
                _ => Some(chunked_end_norm),
            };
            let Some(chunked_end_final) = chunked_end_final else {
                return vec![];
            };

            let chunked_end_id = egraph.add(Math::IntConstant(chunked_end_final));
            let cond_id = match cond {
                Math::LT(_) => egraph.add(Math::LT([var_id, chunked_end_id])),
                Math::LTE(_) => egraph.add(Math::LTE([var_id, chunked_end_id])),
                Math::GT(_) => egraph.add(Math::GT([var_id, chunked_end_id])),
                Math::GTE(_) => egraph.add(Math::GTE([var_id, chunked_end_id])),
                _ => {
                    log_error_and_skip_opt!(
                        "rules",
                        "loop unrolling: expected a comparison node (<, <=, >, >=), found: {cond:?}"
                    );
                    chunked_end_id
                }
            };
            let condition = egraph.add(Math::Condition([cond_id]));

            // new step
            let Some(step_val) = max_unroll().checked_mul(step_val_initial) else {
                return vec![];
            };

            let step_id = egraph.add(Math::IntConstant(step_val.abs()));
            let inc_id = if step_val > 0 {
                egraph.add(Math::AssignAdd([var_id, step_id]))
            } else {
                egraph.add(Math::AssignSub([var_id, step_id]))
            };

            let for_rest = egraph.add(Math::ForRestStatement([condition, inc_id]));

            // use new node to prevent double unrolling
            let iteration_for = egraph.add(
                Math::UnrolledIterationStatementFor([init_stmt_id, for_rest, chunked_statement])
            );

            let iteration_stmt = egraph.add(Math::IterationStatement([iteration_for]));
            let simple_stmt = egraph.add(Math::SimpleStatement([iteration_stmt]));
            let for_loop_final = egraph.add(Math::Statement([simple_stmt]));

            final_statements.push(for_loop_final);

            // remaining iterations
            for iter in chunked_iters..total_iters {
                let Some(actual_i) = iter
                    .checked_mul(step_val_initial)
                    .and_then(|distance| start.checked_add(distance)) else {
                    return vec![];
                };
                let iteration_body = substitute_var(&best_body_expr, &iteration_var_name, |e| {
                    e.add(Math::IntConstant(actual_i))
                });
                let iteration_id = egraph.add_expr(&iteration_body);
                final_statements.push(iteration_id);
            }
        }

        // loop variable is declared outside => update end value
        if matches!(self.init_pattern, InitPattern::Assignment) {
            let final_i = start + total_iters * step_val_initial;
            let final_i_id = egraph.add(Math::IntConstant(final_i));
            let assign_id = egraph.add(Math::AssignEqual([subst[self.var], final_i_id]));
            let simple_stmt_id = egraph.add(Math::SimpleStatement([assign_id]));
            let final_assign_stmt = egraph.add(Math::Statement([simple_stmt_id]));
            final_statements.push(final_assign_stmt);
        }

        let compound_id = egraph.add(Math::CompoundStatement(final_statements));
        let final_statement_id = egraph.add(Math::Statement([compound_id]));

        let changed = egraph.union(eclass, final_statement_id);
        log_lock!("rules", self.unrolled).insert(egraph.find(eclass));

        if changed {
            vec![eclass]
        } else {
            vec![]
        }
    }
}
