// maps and sets
use std::collections::{ HashMap, HashSet };

// e-graph expressions
use egg::{ Id, Language, RecExpr };
// GLSL types
use glsl::syntax::TypeSpecifierNonArray;

use crate::glsl_helpers::{
    assignment_operands,
    function_scope_key,
    function_from_unique_name,
    builtin_out_parameters,
    is_state_changing_builtin,
    var_from_unique_name,
    GlslKeyword,
    SCOPE_VARIABLE_SEPARATOR,
};
use crate::Math;

/// Scope key of `id` if it is a `FunctionDefinition`.
pub(crate) fn function_definition_scope_key(expr: &RecExpr<Math>, id: Id) -> Option<String> {
    let Math::FunctionDefinition([proto_id, _]) = &expr[id] else {
        return None;
    };
    let name = get_function_name_from_prototype(expr, *proto_id)?;
    Some(function_scope_key(name, id))
}

/// Name of the function called by a `FunCall` with children `ids`.
fn called_function_name<'a>(expr: &'a RecExpr<Math>, ids: &[Id]) -> Option<&'a str> {
    match &expr[*ids.first()?] {
        Math::Identifier(name) => Some(name),
        _ => None,
    }
}

/// What CSE needs to know about the extracted program, collected by `collect_cse_info`.
#[derive(Default)]
pub(crate) struct CseInfo {
    /// variables it assigns to, increments, decrements or passes to an
    /// `out`/`inout` parameter, and those declared by a statement that
    /// reads one of statement variables (`float a = x, b = sin(a);`)
    pub(crate) writes_per_function: HashMap<String, HashSet<String>>,
    /// how many times each variable is declared (parameters and locals)
    pub(crate) declaration_counts_per_function: HashMap<String, HashMap<String, usize>>,
    /// its own `out`/`inout` parameters
    out_params_per_function: HashMap<String, HashSet<String>>,
    /// names of the functions it calls (user-defined and built-in)
    calls_per_function: HashMap<String, HashSet<String>>,
    /// global variables it uses
    global_reads_per_function: HashMap<String, HashSet<String>>,
    /// names of the functions containing `discard`
    discarding_functions: HashSet<String>,
}

/// Info where `visit_for_cse_info` is in the program.
#[derive(Clone, Copy)]
struct WalkScope<'a> {
    /// scope key of the function containing the node
    function: &'a str,
    /// inside a `FunctionDefinition`
    in_function: bool,
    /// inside a `FunctionPrototype`, where parameter declarations are not writes
    in_prototype: bool,
}

/// Walks the program from `root` once and collects everything in `CseInfo`.
pub(crate) fn collect_cse_info(expr: &RecExpr<Math>, root: Id, scope: &str) -> CseInfo {
    let mut info = CseInfo::default();
    let scope = WalkScope {
        function: scope,
        in_function: false,
        in_prototype: false,
    };
    visit_for_cse_info(expr, root, scope, &mut info);
    info
}

/// One node of `collect_cse_info`; a node shared by several parents is visited once per use.
fn visit_for_cse_info(expr: &RecExpr<Math>, id: Id, scope: WalkScope<'_>, info: &mut CseInfo) {
    let node = &expr[id];
    let definition_key = function_definition_scope_key(expr, id);
    let scope = WalkScope {
        function: definition_key.as_deref().unwrap_or(scope.function),
        in_function: scope.in_function || definition_key.is_some(),
        in_prototype: scope.in_prototype || matches!(node, Math::FunctionPrototype(_)),
    };
    let function = scope.function;

    // writes
    if !scope.in_prototype && definition_key.is_none() {
        let writes: &mut HashSet<String> = info.writes_per_function
            .entry(function.to_string())
            .or_default();
        if let Some((lhs, _)) = assignment_operands(node) {
            collect_lvalue_writes(expr, lhs, writes);
        }
        match node {
            | Math::Inc([child])
            | Math::Dec([child])
            | Math::PostInc([child])
            | Math::PostDec([child]) => {
                collect_lvalue_writes(expr, *child, writes);
            }

            // parameter is `out`/`inout`
            Math::FunCall(ids) => {
                collect_out_argument_writes(expr, ids, writes);
            }

            _ => {}
        }
    }

    // declarations
    let declared = match node {
        | Math::SingleDeclaration([_, name_id, _, _])
        | Math::SingleDeclarationNoType([name_id, _])
        | Math::FunctionParameterDeclarator([_, name_id]) => {
            declared_identifier_name(expr, *name_id)
        }
        _ => None,
    };
    if let Some(name) = declared {
        *info.declaration_counts_per_function
            .entry(function.to_string())
            .or_default()
            .entry(name)
            .or_insert(0) += 1;
    }
    if let (Math::InitDeclaratorList(declarators), true) = (node, scope.in_function) {
        let mut names = HashSet::new();
        let mut initializers = Vec::new();
        for declarator in declarators {
            if
                let
                | Math::SingleDeclaration([_, name, _, init])
                | Math::SingleDeclarationNoType([name, init]) = &expr[*declarator]
            {
                names.extend(declared_identifier_name(expr, *name));
                initializers.push(*init);
            }
        }
        let reads_own = |init: &Id|
            reads_any(expr, *init, &names, &HashMap::new(), &mut HashSet::new());
        if names.len() > 1 && initializers.iter().any(reads_own) {
            info.writes_per_function.entry(function.to_string()).or_default().extend(names);
        }
    }

    // `out`/`inout` parameters and calls
    match node {
        Math::FunctionDefinition([proto_id, _]) => {
            let out_params = get_function_prototype_out_inout_parameters(expr, *proto_id);
            info.out_params_per_function.insert(function.to_string(), out_params);
        }
        // calls at the global scope (in initializers) belong to no function
        Math::FunCall(ids) if scope.in_function => {
            if let Some(name) = called_function_name(expr, ids) {
                info.calls_per_function
                    .entry(function.to_string())
                    .or_default()
                    .insert(name.to_string());
            }
        }
        Math::Discard => {
            info.discarding_functions.insert(function_from_unique_name(function).to_string());
        }
        _ => {}
    }

    // global variables
    if let Math::Identifier(name) = node {
        if scope.in_function && is_global_variable(name) {
            info.global_reads_per_function
                .entry(function.to_string())
                .or_default()
                .insert(name.clone());
        }
    }

    for child in node.children() {
        visit_for_cse_info(expr, *child, scope, info);
    }
}

/// True if `node` is an `if`/`switch`/loop statement.
fn is_control_flow_node(node: &Math) -> bool {
    matches!(
        node,
        Math::SelectionStatement(_) |
            Math::SelectionRestStatement(_) |
            Math::SelectionRestStatementElse(_) |
            Math::SwitchStatement(_) |
            Math::SwitchBody(_) |
            Math::IterationStatement(_) |
            Math::IterationStatementWhile(_) |
            Math::IterationStatementDoWhile(_) |
            Math::IterationStatementFor(_) |
            Math::UnrolledIterationStatementFor(_)
    )
}

/// Collects the base variable names written to by an lvalue, unwrapping any field/index access (`v.x`, `arr[i]`) down to the underlying variable.
fn collect_lvalue_writes(expr: &RecExpr<Math>, id: Id, written: &mut HashSet<String>) {
    match &expr[id] {
        Math::Identifier(name) => {
            written.insert(name.clone());
        }

        Math::Field([base, _]) | Math::Index([base, _]) => {
            collect_lvalue_writes(expr, *base, written);
        }

        _ => {
            for child in expr[id].children() {
                collect_lvalue_writes(expr, *child, written);
            }
        }
    }
}

/// Collects the variables changed by one function call (`out`/`inout` parameters)
fn collect_out_argument_writes(expr: &RecExpr<Math>, ids: &[Id], written: &mut HashSet<String>) {
    let Some(name) = called_function_name(expr, ids) else {
        return;
    };

    let builtin_parameters = builtin_out_parameters(name);
    let out_parameters = crate::log_lock!("cse", crate::FUNCTION_OUT_PARAMETERS);
    let user_parameters = out_parameters.get(name);

    for (index, arg) in ids[1..].iter().enumerate() {
        let is_out =
            builtin_parameters.contains(&index) ||
            user_parameters.is_some_and(|parameters| parameters.contains(&index));
        if is_out {
            collect_lvalue_writes(expr, *arg, written);
        }
    }
}

/// Name of the variable declared by an `ArrayedIdentifier` or `Identifier` node.
fn declared_identifier_name(expr: &RecExpr<Math>, id: Id) -> Option<String> {
    match &expr[id] {
        Math::Identifier(name) => Some(name.clone()),
        Math::ArrayedIdentifier([ident_id, _]) => declared_identifier_name(expr, *ident_id),
        _ => None,
    }
}

/// For every node of `expr`, collects whether its subtree calls a function in `unsafe_functions`.
fn collect_unsafe_calls(expr: &RecExpr<Math>, unsafe_functions: &HashSet<String>) -> Vec<bool> {
    let mut calls_unsafe: Vec<bool> = Vec::with_capacity(expr.as_ref().len());

    for node in expr.as_ref() {
        let is_unsafe_call = match node {
            Math::FunCall(ids) =>
                called_function_name(expr, ids).is_some_and(|name| unsafe_functions.contains(name)),
            _ => false,
        };
        let node_calls_unsafe =
            is_unsafe_call ||
            node
                .children()
                .iter()
                .any(|child| calls_unsafe[usize::from(*child)]);
        calls_unsafe.push(node_calls_unsafe);
    }

    calls_unsafe
}

/// True if the subtree of `id` reads any variable from `writes`
fn reads_any(
    expr: &RecExpr<Math>,
    id: Id,
    writes: &HashSet<String>,
    global_reads_per_function: &HashMap<String, HashSet<String>>,
    visited: &mut HashSet<Id>
) -> bool {
    if !visited.insert(id) {
        return false;
    }
    let node = &expr[id];
    if let Math::Identifier(name) = node {
        return writes.contains(name);
    }
    if let Math::FunCall(ids) = node {
        let callee_reads = called_function_name(expr, ids).and_then(|name| {
            global_reads_per_function.get(name)
        });
        if callee_reads.is_some_and(|reads| !reads.is_disjoint(writes)) {
            return true;
        }
    }
    // an assignment reads only its right-hand side
    if let Some((_, rhs)) = assignment_operands(node) {
        return reads_any(expr, rhs, writes, global_reads_per_function, visited);
    }
    node.children()
        .iter()
        .any(|child| reads_any(expr, *child, writes, global_reads_per_function, visited))
}

pub(crate) fn is_global_variable(name: &str) -> bool {
    !name.contains(SCOPE_VARIABLE_SEPARATOR)
}

/// collects global variables among `variables_per_function` used by the
/// function (recursively), overloads share one set
fn globals_with_callees(
    variables_per_function: &HashMap<String, HashSet<String>>,
    calls_per_function: &HashMap<String, HashSet<String>>
) -> HashMap<String, HashSet<String>> {
    let mut globals_per_function: HashMap<String, HashSet<String>> = HashMap::new();
    for (key, names) in variables_per_function {
        globals_per_function
            .entry(function_from_unique_name(key).to_string())
            .or_default()
            .extend(
                names
                    .iter()
                    .filter(|name| is_global_variable(name))
                    .cloned()
            );
    }

    loop {
        let mut changed = false;

        for (key, callees) in calls_per_function {
            let globals: HashSet<String> = callees
                .iter()
                .filter_map(|callee| globals_per_function.get(callee))
                .flatten()
                .cloned()
                .collect();
            let own = globals_per_function
                .entry(function_from_unique_name(key).to_string())
                .or_default();
            let known = own.len();
            own.extend(globals);
            changed |= own.len() != known;
        }

        if !changed {
            return globals_per_function;
        }
    }
}

/// Looks up a function's name from its `FunctionPrototype` node.
fn get_function_name_from_prototype(expr: &RecExpr<Math>, proto_id: Id) -> Option<&str> {
    let Math::FunctionPrototype(ids) = &expr[proto_id] else {
        return None;
    };
    let &ident_id = ids.get(1)?;

    match &expr[ident_id] {
        Math::Identifier(name) => Some(name),
        _ => None,
    }
}

/// Mangled name of the parameter `param_id`, if it is named and `out`/`inout`.
fn out_inout_parameter_name(expr: &RecExpr<Math>, param_id: Id) -> Option<String> {
    let Math::FunctionParameterDeclaration([inner_id]) = &expr[param_id] else {
        return None;
    };
    let Math::FunctionParameterDeclarationNamed([qual_id, declarator_id]) = &expr[*inner_id] else {
        return None;
    };
    let Math::TypeQualifier(spec_ids) = &expr[*qual_id] else {
        return None;
    };

    let is_out_or_inout = spec_ids.iter().any(|&spec_id| {
        let Math::TypeQualifierSpec([storage_id]) = &expr[spec_id] else {
            return false;
        };
        matches!(
            &expr[*storage_id],
            Math::StorageQualifier(kw) if kw == "out" || kw == "inout"
        )
    });
    if !is_out_or_inout {
        return None;
    }

    let Math::FunctionParameterDeclarator([_, name_id]) = &expr[*declarator_id] else {
        return None;
    };
    declared_identifier_name(expr, *name_id)
}

/// Returns mangled names of function `proto_id` `out`/`inout` parameters.
fn get_function_prototype_out_inout_parameters(
    expr: &RecExpr<Math>,
    proto_id: Id
) -> HashSet<String> {
    let Math::FunctionPrototype(ids) = &expr[proto_id] else {
        return HashSet::new();
    };
    ids.iter()
        .skip(2)
        .filter_map(|&param_id| out_inout_parameter_name(expr, param_id))
        .collect()
}

pub(crate) fn functions_with_side_effects(info: &CseInfo) -> HashSet<String> {
    // functions that have `discard`
    let mut unsafe_functions = info.discarding_functions.clone();

    // functions that call an unsafe built-in function
    unsafe_functions.extend(
        info.calls_per_function
            .values()
            .flatten()
            .filter(|name| is_state_changing_builtin(name))
            .cloned()
    );

    // functions that write to a non-local variable (global or out/inout parameter)
    for (key, writes) in &info.writes_per_function {
        let name = function_from_unique_name(key);
        let params = info.out_params_per_function.get(key);

        // local variables have names `name#id$variable`
        let is_local = |var: &str| {
            var.split_once(SCOPE_VARIABLE_SEPARATOR).is_some_and(
                |(scope, _)| function_from_unique_name(scope) == name
            )
        };

        let is_unsafe = writes
            .iter()
            .any(|w| !is_local(w) || params.is_some_and(|p| p.contains(w)));

        if is_unsafe {
            unsafe_functions.insert(name.to_string());
        }
    }

    // functions that call an unsafe function
    loop {
        let mut changed = false;

        for (key, callees) in &info.calls_per_function {
            let name = function_from_unique_name(key);
            if unsafe_functions.contains(name) {
                continue;
            }

            if callees.iter().any(|callee| unsafe_functions.contains(callee)) {
                unsafe_functions.insert(name.to_string());
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    unsafe_functions
}

fn why_not_cse_safe(
    expr: &RecExpr<Math>,
    id: Id,
    function_name: &str,
    in_control_flow: bool,
    info: &CseInfo,
    calls_unsafe: &[bool],
    global_reads_per_function: &HashMap<String, HashSet<String>>
) -> Option<&'static str> {
    if calls_unsafe[usize::from(id)] {
        return Some("calls a function with side effects");
    }
    if in_control_flow {
        return Some("used inside an if/switch/loop");
    }

    let reads_written = info.writes_per_function
        .get(function_name)
        .is_some_and(|writes| {
            reads_any(expr, id, writes, global_reads_per_function, &mut HashSet::new())
        });
    reads_written.then_some("reads a variable the function writes")
}

/// true if the expression at `id` may be an array
fn may_be_array(expr: &RecExpr<Math>, id: Id) -> bool {
    match crate::type_inference::get_array_dimensions_recexpr(expr, id) {
        Some(dimensions) => dimensions > 0,
        None =>
            matches!(
                expr[id],
                Math::Identifier(_) |
                    Math::Field(_) |
                    Math::Index(_) |
                    Math::FunCall(_) |
                    Math::Ternary(_)
            ),
    }
}

/// cost of temp variable (one assignment)
const TEMP_COST: f64 = 1.0;

/// cost of a call of a user function, the same as in the cost function of the extraction
const USER_CALL_COST: f64 = 1.0;

/// Cost of computing the expression at each id of `expr` once
fn expression_costs(expr: &RecExpr<Math>, types: &[Option<TypeSpecifierNonArray>]) -> Vec<f64> {
    let mut costs: Vec<f64> = Vec::with_capacity(expr.as_ref().len());
    let mut constant: Vec<bool> = Vec::with_capacity(expr.as_ref().len());
    let type_of = |id: Id| types[usize::from(id)].as_ref();

    for node in expr.as_ref() {
        let children = node.children();
        let is_constant = match node {
            | Math::FloatConstant(_)
            | Math::IntConstant(_)
            | Math::UIntConstant(_)
            | Math::BoolConstant(_) => true,
            | Math::Vec2(_)
            | Math::Vec3(_)
            | Math::Vec4(_)
            | Math::Add(_)
            | Math::Sub(_)
            | Math::Mult(_)
            | Math::Div(_)
            | Math::Plus(_)
            | Math::Minus(_) => children.iter().all(|child| constant[usize::from(*child)]),
            _ => false,
        };

        let own_cost = match node {
            _ if is_constant => 0.0,
            Math::Identifier(_) | Math::Field(_) | Math::Index(_) => 0.0,
            Math::FunCall(ids) => {
                match called_function_name(expr, ids) {
                    Some(name) if TypeSpecifierNonArray::from_keyword(name).is_some() => 1.0,
                    Some(name) => {
                        crate::cost::call_cost(name, ids, type_of).unwrap_or(USER_CALL_COST)
                    }
                    None => USER_CALL_COST,
                }
            }
            _ => crate::cost::typed_operation_cost(node, type_of),
        };

        let children_cost: f64 = children
            .iter()
            .map(|child| costs[usize::from(*child)])
            .sum();
        costs.push(own_cost + children_cost);
        constant.push(is_constant);
    }

    costs
}

/// Struct for a temp variable chosen for CSE
pub struct CseTemp {
    pub name: String,
    pub ty: TypeSpecifierNonArray,
    pub order: usize,
    pub uses: usize,
}

/// `{(node, function key) -> temp}`.
pub type CseTemps = HashMap<(Id, String), CseTemp>;

/// The next `_tmp_N` that is not a name already in the shader.
fn next_temp_name(counter: &mut usize, used_names: &HashSet<&str>) -> String {
    loop {
        let name = format!("_tmp_{counter}");
        *counter += 1;
        if !used_names.contains(name.as_str()) {
            return name;
        }
    }
}

/// Finds the expressions for CSE
pub(crate) fn find_cse_vars(expr: &RecExpr<Math>) -> CseTemps {
    let root_id = expr.root();
    let mut info = collect_cse_info(expr, root_id, crate::sets::GLOBAL_SCOPE);

    // collect variables declared more than once in a function
    for (function, variable_counts) in &info.declaration_counts_per_function {
        let writes = info.writes_per_function.entry(function.clone()).or_default();
        writes.extend(
            variable_counts
                .iter()
                .filter(|(_, count)| **count > 1)
                .map(|(name, _)| name.clone())
        );
    }

    let unsafe_functions = functions_with_side_effects(&info);
    let calls_unsafe = collect_unsafe_calls(expr, &unsafe_functions);

    // collect global variables used by each function
    let global_writes_per_function = globals_with_callees(
        &info.writes_per_function,
        &info.calls_per_function
    );
    let global_reads_per_function = globals_with_callees(
        &info.global_reads_per_function,
        &info.calls_per_function
    );
    for (function, writes) in &mut info.writes_per_function {
        let inherited = global_writes_per_function.get(function_from_unique_name(function));
        if let Some(inherited) = inherited {
            writes.extend(inherited.iter().cloned());
        }
    }

    let types = crate::type_inference::infer_all_glsl_types_recexpr(expr);
    let costs = expression_costs(expr, &types);

    let node_count = expr.as_ref().len();
    let mut uses_per_function: Vec<HashMap<String, usize>> = vec![HashMap::new(); node_count];

    // for each node (id): the functions in which it is used inside a control flow statement
    let mut in_control_flow: Vec<HashSet<String>> = vec![HashSet::new(); node_count];
    // the root is used once; the loop below passes the counts down to the children
    uses_per_function[usize::from(root_id)].insert(crate::sets::GLOBAL_SCOPE.to_string(), 1);

    let mut cse_vars = CseTemps::new();
    let mut tmp_counter: usize = 0;
    // every name already in the shader
    let used_names: HashSet<&str> = expr
        .as_ref()
        .iter()
        .filter_map(|node| {
            match node {
                Math::Identifier(name) => Some(var_from_unique_name(name)),
                Math::TypeName(name) => Some(name.as_str()),
                _ => None,
            }
        })
        .collect();

    for index in (0..node_count).rev() {
        let id = Id::from(index);
        let node = &expr[id];

        let definition_key = function_definition_scope_key(expr, id);
        let is_control_flow = is_control_flow_node(node);

        let mut node_uses: Vec<(String, usize)> = uses_per_function[index].drain().collect();
        node_uses.sort();

        for (func_name, count) in node_uses {
            let used_in_control_flow = in_control_flow[index].contains(&func_name);

            let evaluate_temp = || -> Result<(TypeSpecifierNonArray, f64), String> {
                let Some(var_type) = types[index].clone() else {
                    return Err("its type is unknown".to_string());
                };
                if may_be_array(expr, id) {
                    return Err("it may be an array".to_string());
                }
                let unsafe_reason = why_not_cse_safe(
                    expr,
                    id,
                    &func_name,
                    used_in_control_flow,
                    &info,
                    &calls_unsafe,
                    &global_reads_per_function
                );
                if let Some(reason) = unsafe_reason {
                    return Err(reason.to_string());
                }
                let saving = ((count - 1) as f64) * costs[index];
                if saving <= TEMP_COST {
                    return Err(format!("too cheap (saves {saving:.2})"));
                }
                Ok((var_type, saving))
            };

            let is_candidate =
                count > 1 &&
                func_name != crate::sets::GLOBAL_SCOPE &&
                node.is_expr() &&
                node.is_worth_cse();

            let mut became_temp = false;
            if is_candidate {
                // the expression and function as text, for the log
                let description = node.build_recexpr(|child| expr[child].clone()).to_string();
                let function = function_from_unique_name(&func_name);
                match evaluate_temp() {
                    Err(reason) => {
                        crate::log_info!(
                            "cse",
                            "{function}: {count} uses of {description}: skipped, {reason}"
                        );
                    }
                    Ok((var_type, saving)) => {
                        let var_name = next_temp_name(&mut tmp_counter, &used_names);
                        crate::log_info!(
                            "cse",
                            "{function}: {count} uses of {description}: {var_name} (saves {saving:.2})"
                        );
                        let temp = CseTemp {
                            name: var_name,
                            ty: var_type,
                            order: cse_vars.len(),
                            uses: count,
                        };
                        cse_vars.insert((id, func_name.clone()), temp);
                        became_temp = true;
                    }
                }
            }

            let passed_uses = if became_temp { 1 } else { count };
            let child_function = definition_key.as_ref().unwrap_or(&func_name);
            for child in node.children() {
                let child_index = usize::from(*child);
                *uses_per_function[child_index].entry(child_function.clone()).or_insert(0) +=
                    passed_uses;
                if used_in_control_flow || is_control_flow {
                    in_control_flow[child_index].insert(child_function.clone());
                }
            }
        }
    }

    cse_vars
}

// collects all CSE temp vars in the expression rooted at `id`,
// excluding any nested inside a compound statement
pub(crate) fn collect_statement_cse(
    expr: &RecExpr<Math>,
    id: Id,
    cse_vars: &CseTemps,
    current_function: &str
) -> Vec<Id> {
    let mut collected = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![id];

    while let Some(current_id) = stack.pop() {
        if !visited.insert(current_id) {
            continue;
        }

        let node = &expr[current_id];

        if cse_vars.contains_key(&(current_id, current_function.to_string())) {
            collected.push(current_id);
            continue;
        }

        if matches!(node, Math::CompoundStatement(_)) {
            continue;
        }

        for child in node.children() {
            stack.push(*child);
        }
    }

    collected
}

#[cfg(test)]
mod tests {
    use crate::test_support::optimize_src;

    /// number of temps declared in `optimized`
    fn temp_count(optimized: &str) -> usize {
        optimized
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| word.starts_with("_tmp_"))
            .collect::<std::collections::HashSet<_>>()
            .len()
    }

    #[test]
    fn temp_names_skip_names_already_in_the_shader() {
        // `sin(a)` gets a temp, which must not be called `_tmp_0` like the uniform
        let optimized = optimize_src(
            "uniform float _tmp_0;
float f(float a) { return sin(a) * _tmp_0 + cos(sin(a)); }"
        );
        assert!(optimized.contains("_tmp_1 = sin(a)"), "{optimized}");
        assert!(!optimized.contains("_tmp_0 = "), "{optimized}");
    }

    #[test]
    fn uses_inside_a_temp_are_counted_once() {
        // `a + b` is used twice, but both uses are inside `(a + b) * c`, which becomes a temp
        let optimized = optimize_src(
            "float f(float a, float b, float c) { return sin((a + b) * c) + cos((a + b) * c); }"
        );
        assert_eq!(temp_count(&optimized), 1, "{optimized}");
    }

    #[test]
    fn cheap_expressions_get_no_temp() {
        // a component read and a single add save nothing compared to a temp's assignment
        let component = optimize_src("float f(vec3 v) { return sin(v.x) + cos(v.x); }");
        assert_eq!(temp_count(&component), 0, "{component}");
        let add = optimize_src("float f(float a, float b) { return sin(a + b) + cos(a + b); }");
        assert_eq!(temp_count(&add), 0, "{add}");
        // an expensive call is worth it
        let call = optimize_src("vec3 f(vec3 v) { return normalize(v) * length(normalize(v)); }");
        assert_eq!(temp_count(&call), 1, "{call}");
    }

    /// Every `_tmp_N` used in a function body must be declared in that same body.
    fn assert_tmps_declared_per_function(optimized: &str) {
        for body in optimized.split("\n}").filter(|body| body.contains('{')) {
            for word in body.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                if word.starts_with("_tmp_") {
                    let declared =
                        body.contains(&format!(" {word},")) ||
                        body.contains(&format!(" {word};")) ||
                        body.contains(&format!(", {word}"));
                    assert!(declared, "{word} used but not declared in its function: {optimized}");
                }
            }
        }
    }

    #[test]
    fn overloaded_functions_get_separate_cse_scopes() {
        let src =
            "float smin(float a, float b, float k) {\n\
                 float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);\n\
                 return mix(b, a, h) - k * h * (1.0 - h);\n\
             }\n\
             vec2 smin(vec2 a, vec2 b, float k) {\n\
                 float h = clamp(0.5 + 0.5 * (b.x - a.x) / k, 0.0, 1.0);\n\
                 return vec2(mix(b.x, a.x, h) - k * h * (1.0 - h), mix(b.y, a.y, h));\n\
             }";

        let optimized = optimize_src(src);

        assert_tmps_declared_per_function(&optimized);
    }

    #[test]
    fn same_named_variables_in_sibling_blocks_are_not_shared() {
        let src =
            "vec2 get(vec3 p, float s) { return vec2(p.x * s, p.y + s); }\n\
             float f(vec3 p) {\n\
                 float d = 0.0;\n\
                 { vec2 b = get(p, 1.0); float tr = 0.3 - 0.25 * b.y; d += b.x - tr; }\n\
                 { vec2 b = get(p, 2.0); float tr = 0.35 - 0.23 * b.y; d += b.x - tr; }\n\
                 return d;\n\
             }";

        let optimized = optimize_src(src);

        assert!(
            optimized.contains("0.23") && optimized.contains("0.25"),
            "one block's `tr` was replaced by the other's: {optimized}"
        );
        assert!(
            optimized.matches("b.x").count() == 2,
            "`b.x` of the two blocks was merged into one temp: {optimized}"
        );
    }

    #[test]
    fn global_initializers_are_not_shared() {
        // `oz.yyy` is used 3 times outside functions, where a temp has nowhere to be declared
        let src =
            "const vec2 oz = vec2(1.0, 0.0);\n\
             vec3 a = oz.yyy;\n\
             vec3 b = oz.yyy;\n\
             vec3 c = oz.yyy;\n\
             vec3 f() { return a + b + c; }";

        let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

        assert!(!skipped, "optimization was skipped: {optimized}");
        assert!(!optimized.contains("_tmp_"), "a global initializer was shared: {optimized}");
        assert_eq!(optimized.matches("oz.yyy").count(), 3, "{optimized}");
    }

    #[test]
    fn temp_names_are_unique_across_functions() {
        // `_tmp_N` of a vec3 in one function must not make `vec3(t, h, t)` in another print as
        // `vec3(t)`. Repeated because it depended on hash map order.
        let src =
            "vec3 n(vec3 p, vec2 e) { return vec3(dot(p, e.xyy), dot(p, e.xyy), dot(p, e.yxy)); }
             vec3 box(float h, float w) { return vec3(w * 0.8, h, w * 0.8); }";

        for _ in 0..10 {
            let optimized = optimize_src(src);

            assert!(
                optimized.contains(", h, "),
                "`h` was dropped from vec3(w * 0.8, h, w * 0.8): {optimized}"
            );

            let mut names: Vec<&str> = optimized
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|w| w.starts_with("_tmp_"))
                .collect();
            names.sort();
            names.dedup();
            let declared_in_n = optimized.split("vec3 box").next().unwrap_or_default();
            let declared_in_box = optimized.split("vec3 box").nth(1).unwrap_or_default();
            assert!(
                names.iter().all(|n| !(declared_in_n.contains(n) && declared_in_box.contains(n))),
                "a temp name is used in both functions: {optimized}"
            );
        }
    }

    #[test]
    fn overloads_keep_their_own_parameter_types() {
        // `a * 1.0 => a` needs `a` to be a float; the vec2 overload's `a` must not hide that
        let src =
            "float f(float a) { return a * 1.0; }
             vec2 f(vec2 a) { return a + 1.0; }";

        let optimized = optimize_src(src);

        assert!(optimized.contains("return a;"), "float overload not simplified: {optimized}");
    }

    #[test]
    fn unknown_call_types_are_not_guessed() {
        // `Rot` is a macro returning mat2; its type is unknown, so no temp may be declared as the
        // type of its argument (float)
        let src =
            "#define Rot(a) mat2(cos(a), -sin(a), sin(a), cos(a))
             vec2 f(vec2 p, float a) { p *= Rot(radians(a)); p *= Rot(radians(a)); return p; }";

        let optimized = optimize_src(src);

        for line in optimized.lines() {
            let line = line.trim();
            if line.starts_with("_tmp_") && line.contains("Rot(") {
                let name = line.split(' ').next().unwrap_or_default();
                assert!(
                    !optimized.contains(&format!("float {name}")) &&
                        !optimized
                            .lines()
                            .any(|l| l.trim().starts_with("float ") && l.contains(name)),
                    "{name} holds a mat2 but was declared float: {optimized}"
                );
            }
        }
    }

    #[test]
    fn texture_call_temps_are_vec4_only_for_float_sampler_lookups() {
        // a `vec4` temp wouldn't compile for these (ivec2, ivec4), so they get no temp
        for src in [
            "uniform sampler2D t;
             ivec2 f() { ivec2 a = textureSize(t, 0); ivec2 b = textureSize(t, 0); return a + b; }",
            "uniform isampler2D t;
             ivec4 f(ivec2 p) { ivec4 a = texelFetch(t, p, 0); ivec4 b = texelFetch(t, p, 0); return a + b; }",
        ] {
            let optimized = optimize_src(src);
            assert!(!optimized.contains("_tmp_"), "wrongly typed temp: {optimized}");
        }

        let optimized = optimize_src(
            "uniform sampler2D t;
             vec4 f(vec2 p) { vec4 a = texture(t, p); vec4 b = texture(t, p); return a * b; }"
        );
        assert!(optimized.contains("vec4 _tmp_"), "float sampler lookup not shared: {optimized}");
    }

    #[test]
    fn no_temps_for_array_values() {
        // a temp for `t.values` would be declared `float _tmp = t.values;`, which doesn't compile
        let optimized = optimize_src(
            "struct T { float values[4]; };
             float f(T t) { float a[4] = t.values; float b[4] = t.values; return a[0] + b[1]; }"
        );

        assert!(
            !optimized.lines().any(|line| line.contains("_tmp_") && line.contains("t.values")),
            "an array value got a temp: {optimized}"
        );
    }

    #[test]
    fn expression_is_not_shared_across_an_inout_call_that_modifies_it() {
        let optimized = optimize_src(
            "void modify(inout float k) { k += 1.0; }
             float f(float x, float y) { float a = x * y; modify(x); float b = x * y; return a + b; }"
        );

        assert!(
            !optimized.contains("_tmp_"),
            "`x` changes in `modify(x)`, so `x * y` must not be shared: {optimized}"
        );
    }

    #[test]
    fn temp_does_not_read_a_variable_declared_in_its_own_statement() {
        let own = optimize_src(
            "float f(float x) { float a = x * x, b = sin(a) * cos(sin(a)); return a + b; }"
        );
        assert!(!own.contains("_tmp_"), "`a` doesn't exist before the statement: {own}");

        // no declarator is read in its own statement, so this still gets a temp
        let later = optimize_src(
            "float f(float x) { float a = x * x, b = x + 1.0; float c = sin(a) * cos(sin(a)); return b + c; }"
        );
        assert!(later.contains("_tmp_"), "{later}");
    }

    #[test]
    fn expression_is_not_shared_across_a_call_that_writes_a_global_it_reads() {
        let optimized = optimize_src(
            "float g = 0.0;
             void w() { g += 1.0; }
             float f(float x) { float a = sin(g) * x; w(); float b = sin(g) * x; return a + b; }"
        );

        assert!(!optimized.contains("_tmp_"), "`w` changes `g`: {optimized}");
    }

    #[test]
    fn expression_is_not_shared_across_an_indirect_write_to_a_global() {
        let optimized = optimize_src(
            "float g = 0.0;
             void w() { g += 1.0; }
             void outer() { w(); }
             float f(float x) { float a = sin(g) * x; outer(); float b = sin(g) * x; return a + b; }"
        );

        assert!(!optimized.contains("_tmp_"), "`outer` changes `g` through `w`: {optimized}");
    }

    #[test]
    fn call_is_not_shared_when_the_caller_writes_a_global_it_reads() {
        let optimized = optimize_src(
            "float g = 0.0;
             float get() { return g; }
             float f(float x) { float a = get() * x; g = x; float b = get() * x; return a + b; }"
        );

        assert!(!optimized.contains("_tmp_"), "`get` reads `g`, which `f` changes: {optimized}");
    }

    #[test]
    fn call_is_not_shared_when_a_global_it_reads_indirectly_is_written() {
        let optimized = optimize_src(
            "float g = 0.0;
             float get() { return g; }
             float outer() { return get(); }
             float f(float x) { float a = outer() * x; g = x; float b = outer() * x; return a + b; }"
        );

        assert!(!optimized.contains("_tmp_"), "`outer` reads `g` through `get`: {optimized}");
    }

    #[test]
    fn call_reading_a_global_is_still_shared_when_nothing_writes_it() {
        let optimized = optimize_src(
            "float g = 0.0;
             float get() { return g; }
             float f(float x) { float a = get() * x; float b = get() * x; return a + b; }"
        );

        assert!(optimized.contains("_tmp_"), "nothing changes `g`: {optimized}");
    }

    #[test]
    fn expression_is_still_shared_across_a_call_that_writes_another_global() {
        let optimized = optimize_src(
            "float g = 0.0;
             float h = 0.0;
             void w() { g += 1.0; }
             float f(float x) { float a = sin(h) * x; w(); float b = sin(h) * x; return a + b; }"
        );

        assert!(optimized.contains("_tmp_"), "`w` doesn't change `h`: {optimized}");
    }

    #[test]
    fn expression_is_not_shared_across_a_builtin_out_call() {
        let optimized = optimize_src(
            "float f(float x, float y) { float i; float a = i * y; float r = modf(x, i); float b = i * y; return a + b + r; }"
        );

        assert!(
            !optimized.lines().any(|line| line.contains("_tmp_") && line.contains("i * y")),
            "`modf` writes `i`, so `i * y` must not be shared: {optimized}"
        );
    }
}
