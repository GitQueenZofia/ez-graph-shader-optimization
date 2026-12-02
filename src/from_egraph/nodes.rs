//! `FromEgraph` for every GLSL AST node

// e-graph expressions
use egg::Id;
// the GLSL AST
use glsl::syntax::{ self, * };

use crate::cse::collect_statement_cse;
use crate::glsl_helpers::{ get_vector_constructor_type, var_from_unique_name, GlslKeyword };
use crate::Math;

use super::cse_statements::{ cse_declarations, emit_cse_assignment_with_dependencies };
use super::{ AstConverter, FromEgraph };

impl FromEgraph for Expr {
    fn from_egraph(ctx: &AstConverter) -> Self {
        if ctx.generating_cse != Some(ctx.id) {
            let key = (ctx.id, ctx.current_function.borrow().clone());

            if let Some(temp) = ctx.cse_vars.get(&key) {
                return Expr::Variable(Identifier(temp.name.clone()));
            }
        }

        let node = ctx.node();
        let child = |id: &Id| ctx.child(*id).get::<Expr>();
        let binary = |op: BinaryOp, l: &Id, r: &Id| {
            Expr::Binary(op, Box::new(child(l)), Box::new(child(r)))
        };
        let assign = |op: AssignmentOp, l: &Id, r: &Id| {
            Expr::Assignment(Box::new(child(l)), op, Box::new(child(r)))
        };

        match node {
            Math::IntConstant(v) => Expr::IntConst(*v),
            Math::UIntConstant(v) => Expr::UIntConst(*v),
            Math::FloatConstant(v) => Expr::FloatConst(v.into_inner()),
            Math::BoolConstant(b) => Expr::BoolConst(*b),
            Math::Identifier(s) => Expr::Variable(Identifier(var_from_unique_name(s).to_string())),

            Math::Add([l, r]) => binary(BinaryOp::Add, l, r),
            Math::Sub([l, r]) => binary(BinaryOp::Sub, l, r),
            Math::Mult([l, r]) => binary(BinaryOp::Mult, l, r),
            Math::Div([l, r]) => binary(BinaryOp::Div, l, r),
            Math::Mod([l, r]) => binary(BinaryOp::Mod, l, r),

            Math::LShift([l, r]) => binary(BinaryOp::LShift, l, r),
            Math::RShift([l, r]) => binary(BinaryOp::RShift, l, r),
            Math::BitAnd([l, r]) => binary(BinaryOp::BitAnd, l, r),
            Math::BitOr([l, r]) => binary(BinaryOp::BitOr, l, r),
            Math::BitXor([l, r]) => binary(BinaryOp::BitXor, l, r),
            Math::And([l, r]) => binary(BinaryOp::And, l, r),
            Math::Or([l, r]) => binary(BinaryOp::Or, l, r),
            Math::Xor([l, r]) => binary(BinaryOp::Xor, l, r),

            Math::LT([l, r]) => binary(BinaryOp::LT, l, r),
            Math::GT([l, r]) => binary(BinaryOp::GT, l, r),
            Math::LTE([l, r]) => binary(BinaryOp::LTE, l, r),
            Math::GTE([l, r]) => binary(BinaryOp::GTE, l, r),
            Math::Equal([l, r]) => binary(BinaryOp::Equal, l, r),
            Math::NonEqual([l, r]) => binary(BinaryOp::NonEqual, l, r),

            Math::Inc([e]) => Expr::Unary(UnaryOp::Inc, Box::new(child(e))),
            Math::Dec([e]) => Expr::Unary(UnaryOp::Dec, Box::new(child(e))),
            Math::Plus([e]) => Expr::Unary(UnaryOp::Add, Box::new(child(e))),
            Math::Minus([e]) => Expr::Unary(UnaryOp::Minus, Box::new(child(e))),
            Math::Not([e]) => Expr::Unary(UnaryOp::Not, Box::new(child(e))),
            Math::Complement([e]) => Expr::Unary(UnaryOp::Complement, Box::new(child(e))),

            Math::PostInc([e]) => Expr::PostInc(Box::new(child(e))),
            Math::PostDec([e]) => Expr::PostDec(Box::new(child(e))),

            Math::Ternary([c, t, f]) =>
                Expr::Ternary(Box::new(child(c)), Box::new(child(t)), Box::new(child(f))),

            Math::AssignEqual([l, r]) => assign(AssignmentOp::Equal, l, r),
            Math::AssignAdd([l, r]) => assign(AssignmentOp::Add, l, r),
            Math::AssignSub([l, r]) => assign(AssignmentOp::Sub, l, r),
            Math::AssignMult([l, r]) => assign(AssignmentOp::Mult, l, r),
            Math::AssignDiv([l, r]) => assign(AssignmentOp::Div, l, r),
            Math::AssignMod([l, r]) => assign(AssignmentOp::Mod, l, r),
            Math::AssignLShift([l, r]) => assign(AssignmentOp::LShift, l, r),
            Math::AssignRShift([l, r]) => assign(AssignmentOp::RShift, l, r),
            Math::AssignAnd([l, r]) => assign(AssignmentOp::And, l, r),
            Math::AssignXor([l, r]) => assign(AssignmentOp::Xor, l, r),
            Math::AssignOr([l, r]) => assign(AssignmentOp::Or, l, r),

            Math::Index([base, dim]) =>
                Expr::Bracket(Box::new(child(base)), ArraySpecifier {
                    dimensions: NonEmpty(
                        vec![ArraySpecifierDimension::ExplicitlySized(Box::new(child(dim)))]
                    ),
                }),
            Math::Unsized([base]) =>
                Expr::Bracket(Box::new(child(base)), ArraySpecifier {
                    dimensions: NonEmpty(vec![ArraySpecifierDimension::Unsized]),
                }),
            Math::Field([base, field]) => {
                let base_expr = child(base);
                if let Expr::Variable(ident) = child(field) {
                    Expr::Dot(Box::new(base_expr), ident)
                } else {
                    unexpected!("Expected identifier for field access")
                }
            }

            Math::FunCall(ids) => {
                // `ivec3(...)`, `bvec2(...)`, ...;
                // `vec2/3/4` have their own nodes
                if let Math::Identifier(name) = &ctx.expr[ids[0]] {
                    if get_vector_constructor_type(name).is_some() {
                        return ctx.vector_constructor(name, &ids[1..]);
                    }
                }

                let fun_id = FunIdentifier::Expr(Box::new(child(&ids[0])));
                Expr::FunCall(fun_id, ctx.children::<Expr>(&ids[1..]))
            }

            Math::Vec2(ids) => ctx.vector_constructor("vec2", ids),
            Math::Vec3(ids) => ctx.vector_constructor("vec3", ids),
            Math::Vec4(ids) => ctx.vector_constructor("vec4", ids),

            Math::Comma([e1, e2]) => Expr::Comma(Box::new(child(e1)), Box::new(child(e2))),

            _ => unexpected!("Node {:?} is not an expression!", node),
        }
    }
}

impl FromEgraph for TypeName {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TypeName(s) => TypeName(s.clone()),
            _ => unexpected!("Expected TypeName node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for TypeSpecifierNonArray {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TypeSpecifierNonArrayOther(s) => {
                TypeSpecifierNonArray::from_keyword(s).unwrap_or_else(||
                    TypeSpecifierNonArray::TypeName(TypeName(s.clone()))
                )
            }
            Math::TypeSpecifierNonArray([child_id]) => {
                let child_ctx = ctx.child(*child_id);
                let child_node = child_ctx.node();
                match child_node {
                    Math::TypeName(_) => {
                        TypeSpecifierNonArray::TypeName(child_ctx.get::<TypeName>())
                    }
                    Math::StructSpecifier(_) => {
                        TypeSpecifierNonArray::Struct(child_ctx.get::<StructSpecifier>())
                    }
                    _ =>
                        unexpected!("Unsupported child in TypeSpecifierNonArray: {:?}", child_node),
                }
            }
            _ => unexpected!("Expected TypeSpecifierNonArray node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for TypeSpecifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TypeSpecifier([ty_id, array_spec_id]) => {
                let ty = ctx.child(*ty_id).get::<TypeSpecifierNonArray>();
                let array_specifier = ctx.optional::<ArraySpecifier>(
                    *array_spec_id,
                    &Math::NoArraySpecifier
                );

                TypeSpecifier {
                    ty,
                    array_specifier,
                }
            }
            _ => unexpected!("Expected TypeSpecifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for ArraySpecifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ArraySpecifier(ids) => {
                let dimensions = ctx.children::<ArraySpecifierDimension>(ids);

                ArraySpecifier {
                    dimensions: NonEmpty(dimensions),
                }
            }
            _ => unexpected!("Expected ArraySpecifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for ArrayedIdentifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ArrayedIdentifier([ident_id, array_spec_id]) => {
                let ident = match ctx.child(*ident_id).node() {
                    Math::Identifier(s) => Identifier(var_from_unique_name(s).to_string()),
                    _ =>
                        unexpected!(
                            "Expected Identifier node, found: {:?}",
                            ctx.child(*ident_id).node()
                        ),
                };
                let array_spec = ctx.optional::<ArraySpecifier>(
                    *array_spec_id,
                    &Math::NoArraySpecifier
                );

                ArrayedIdentifier {
                    ident,
                    array_spec,
                }
            }
            _ => unexpected!("Expected ArrayedIdentifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for StructSpecifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::StructSpecifier(ids) => {
                let name = ctx.optional::<TypeName>(ids[0], &Math::NoTypeName);
                let fields = ctx.children::<StructFieldSpecifier>(&ids[1..]);

                StructSpecifier {
                    name,
                    fields: NonEmpty(fields),
                }
            }
            _ => unexpected!("Expected StructSpecifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for StructFieldSpecifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::StructFieldSpecifier(ids) => {
                let qualifier = ctx.optional::<TypeQualifier>(ids[0], &Math::NoTypeQualifier);
                let ty = ctx.child(ids[1]).get::<TypeSpecifier>();
                let identifiers = ctx.children::<ArrayedIdentifier>(&ids[2..]);

                StructFieldSpecifier {
                    qualifier,
                    ty,
                    identifiers: NonEmpty(identifiers),
                }
            }
            _ => unexpected!("Expected StructFieldSpecifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for TypeQualifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TypeQualifier(ids) => {
                let qualifiers = ctx.children::<TypeQualifierSpec>(ids);

                TypeQualifier {
                    qualifiers: NonEmpty(qualifiers),
                }
            }
            _ => unexpected!("Expected TypeQualifier node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for TypeQualifierSpec {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TypeQualifierSpec([id]) =>
                match ctx.child(*id).node() {
                    Math::StorageQualifier(s) => {
                        let qualifier = StorageQualifier::from_keyword(s).unwrap_or_else(||
                            unexpected!("Unknown storage qualifier: {}", s)
                        );
                        TypeQualifierSpec::Storage(qualifier)
                    }
                    Math::PrecisionQualifier(s) => {
                        let qualifier = PrecisionQualifier::from_keyword(s).unwrap_or_else(||
                            unexpected!("Unknown precision qualifier: {}", s)
                        );
                        TypeQualifierSpec::Precision(qualifier)
                    }
                    Math::InterpolationQualifier(s) => {
                        let qualifier = InterpolationQualifier::from_keyword(s).unwrap_or_else(||
                            unexpected!("Unknown interpolation qualifier: {}", s)
                        );
                        TypeQualifierSpec::Interpolation(qualifier)
                    }

                    Math::InvariantQualifier(_) => TypeQualifierSpec::Invariant,
                    Math::PreciseQualifier(_) => TypeQualifierSpec::Precise,

                    Math::Layout(_) =>
                        TypeQualifierSpec::Layout(ctx.child(*id).get::<LayoutQualifier>()),

                    _ =>
                        unexpected!(
                            "Expected valid qualifier type, found: {:?}",
                            ctx.child(*id).node()
                        ),
                }
            _ => unexpected!("Expected TypeQualifierSpec node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for LayoutQualifier {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Layout(ids) => {
                let ids_mapped = ctx.children::<LayoutQualifierSpec>(ids);
                LayoutQualifier {
                    ids: NonEmpty(ids_mapped),
                }
            }
            _ => unexpected!("Expected Layout node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for LayoutQualifierSpec {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::LayoutQualifierSpec([id]) =>
                match ctx.child(*id).node() {
                    Math::LayoutQualifierSpecIdentifier([ident_id, expr_id]) => {
                        let ident = ctx.identifier(*ident_id);

                        let expr = ctx.optional::<Expr>(*expr_id, &Math::NoExpr).map(Box::new);

                        LayoutQualifierSpec::Identifier(ident, expr)
                    }
                    Math::SharedQualifier(_) => LayoutQualifierSpec::Shared,
                    _ =>
                        unexpected!(
                            "Expected LayoutQualifierSpec data, found: {:?}",
                            ctx.child(*id).node()
                        ),
                }
            _ => unexpected!("Expected LayoutQualifierSpec node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for FullySpecifiedType {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::FullySpecifiedType([qual_id, ty_id]) => {
                let qualifier = ctx.optional::<TypeQualifier>(*qual_id, &Math::NoTypeQualifier);
                let ty = ctx.child(*ty_id).get::<TypeSpecifier>();

                FullySpecifiedType {
                    qualifier,
                    ty,
                }
            }
            _ => unexpected!("Expected FullySpecifiedType node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for Declaration {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Declaration([id]) => {
                let child_ctx = ctx.child(*id);

                match child_ctx.node() {
                    Math::FunctionPrototype(_) => {
                        Declaration::FunctionPrototype(child_ctx.get::<FunctionPrototype>())
                    }

                    Math::InitDeclaratorList(_) => {
                        Declaration::InitDeclaratorList(child_ctx.get::<InitDeclaratorList>())
                    }

                    Math::Precision([qual_id, ty_id]) => {
                        let qual = match child_ctx.child(*qual_id).node() {
                            Math::PrecisionQualifier(s) =>
                                PrecisionQualifier::from_keyword(s).unwrap_or_else(||
                                    unexpected!("Unknown precision qualifier: {}", s)
                                ),
                            _ => unexpected!("Expected PrecisionQualifier node"),
                        };

                        let ty = child_ctx.child(*ty_id).get::<TypeSpecifier>();

                        Declaration::Precision(qual, ty)
                    }

                    Math::Block(_) => { Declaration::Block(child_ctx.get::<Block>()) }

                    Math::Global(ids) => {
                        let qual = child_ctx.child(ids[0]).get::<TypeQualifier>();

                        let idents = ids[1..]
                            .iter()
                            .map(|&i| child_ctx.identifier(i))
                            .collect();

                        Declaration::Global(qual, idents)
                    }

                    other => { unexpected!("Unexpected Declaration child: {:?}", other) }
                }
            }

            other => { unexpected!("Expected Declaration node, found: {:?}", other) }
        }
    }
}

impl FromEgraph for Block {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Block(ids) => {
                let qualifier = ctx.child(ids[0]).get::<TypeQualifier>();
                let name = ctx.identifier(ids[1]);
                let identifier = ctx.optional::<ArrayedIdentifier>(
                    ids[2],
                    &Math::NoArrayedIdentifier
                );
                let fields = ctx.children::<StructFieldSpecifier>(&ids[3..]);

                Block {
                    qualifier,
                    name,
                    identifier,
                    fields,
                }
            }
            _ => unexpected!("Expected Block node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for FunctionPrototype {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::FunctionPrototype(ids) => {
                let ty = ctx.child(ids[0]).get::<FullySpecifiedType>();
                let name = ctx.identifier(ids[1]);
                let parameters = ctx.children::<FunctionParameterDeclaration>(&ids[2..]);

                FunctionPrototype {
                    ty,
                    name,
                    parameters,
                }
            }
            _ => unexpected!("Expected FunctionPrototype node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for FunctionParameterDeclaration {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::FunctionParameterDeclaration([id]) =>
                match ctx.child(*id).node() {
                    Math::FunctionParameterDeclarationNamed([qual_id, decl_id]) => {
                        let qual = ctx.optional::<TypeQualifier>(*qual_id, &Math::NoTypeQualifier);

                        let declarator = ctx.child(*decl_id).get::<FunctionParameterDeclarator>();

                        FunctionParameterDeclaration::Named(qual, declarator)
                    }

                    Math::FunctionParameterDeclarationUnnamed([qual_id, ty_id]) => {
                        let qual = ctx.optional::<TypeQualifier>(*qual_id, &Math::NoTypeQualifier);
                        let ty = ctx.child(*ty_id).get::<TypeSpecifier>();

                        FunctionParameterDeclaration::Unnamed(qual, ty)
                    }

                    _ =>
                        unexpected!(
                            "Expected parameter declaration variant, found: {:?}",
                            ctx.child(*id).node()
                        ),
                }
            _ => unexpected!("Expected FunctionParameterDeclaration node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for FunctionParameterDeclarator {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::FunctionParameterDeclarator([ty_id, ident_id]) => {
                let ty = ctx.child(*ty_id).get::<TypeSpecifier>();
                let ident = ctx.child(*ident_id).get::<ArrayedIdentifier>();

                FunctionParameterDeclarator {
                    ty,
                    ident,
                }
            }
            _ => unexpected!("Expected FunctionParameterDeclarator node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for InitDeclaratorList {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::InitDeclaratorList(ids) => {
                let head = ctx.child(ids[0]).get::<SingleDeclaration>();
                let tail = ctx.children::<SingleDeclarationNoType>(&ids[1..]);

                InitDeclaratorList { head, tail }
            }
            _ => unexpected!("Expected InitDeclaratorList node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SingleDeclaration {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SingleDeclaration([ty_id, name_id, array_id, init_id]) => {
                let ty = ctx.child(*ty_id).get::<FullySpecifiedType>();

                let name = match ctx.child(*name_id).node() {
                    Math::Identifier(s) => Some(Identifier(var_from_unique_name(s).to_string())),
                    Math::NoIdentifier => None,
                    _ =>
                        unexpected!(
                            "Expected Identifier or NoIdentifier, found: {:?}",
                            ctx.child(*name_id).node()
                        ),
                };

                let array_specifier = ctx.optional::<ArraySpecifier>(
                    *array_id,
                    &Math::NoArraySpecifier
                );

                let initializer = ctx.optional::<Initializer>(*init_id, &Math::NoInitializer);

                SingleDeclaration {
                    ty,
                    name,
                    array_specifier,
                    initializer,
                }
            }
            _ => unexpected!("Expected SingleDeclaration node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SingleDeclarationNoType {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SingleDeclarationNoType([ident_id, init_id]) => {
                let ident = ctx.child(*ident_id).get::<ArrayedIdentifier>();
                let initializer = ctx.optional::<Initializer>(*init_id, &Math::NoInitializer);

                SingleDeclarationNoType {
                    ident,
                    initializer,
                }
            }
            _ => unexpected!("Expected SingleDeclarationNoType node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for Initializer {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Initializer([id]) =>
                match ctx.child(*id).node() {
                    Math::InitializerSimple([expr_id]) => {
                        Initializer::Simple(Box::new(ctx.child(*expr_id).get::<Expr>()))
                    }
                    Math::InitializerList(expr_ids) => {
                        let inits = ctx.children::<Initializer>(expr_ids);
                        Initializer::List(NonEmpty(inits))
                    }
                    _ =>
                        unexpected!(
                            "Expected Initializer variant, found: {:?}",
                            ctx.child(*id).node()
                        ),
                }
            _ => unexpected!("Expected Initializer node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for TranslationUnit {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::TranslationUnit(ids) => {
                TranslationUnit(NonEmpty(ctx.children::<ExternalDeclaration>(ids)))
            }

            _ => unexpected!("Expected TranslationUnit node"),
        }
    }
}

impl FromEgraph for ExternalDeclaration {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ExternalDeclaration([id]) => {
                let child_ctx = ctx.child(*id);

                match child_ctx.node() {
                    Math::Preprocessor(_) => {
                        ExternalDeclaration::Preprocessor(child_ctx.get::<Preprocessor>())
                    }

                    Math::FunctionDefinition(_) => {
                        ExternalDeclaration::FunctionDefinition(
                            child_ctx.get::<FunctionDefinition>()
                        )
                    }

                    Math::Declaration(_) => {
                        ExternalDeclaration::Declaration(child_ctx.get::<Declaration>())
                    }

                    other => unexpected!("Expected ExternalDeclaration child, found: {:?}", other),
                }
            }

            other => unexpected!("Expected ExternalDeclaration node, found: {:?}", other),
        }
    }
}

impl FromEgraph for FunctionDefinition {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::FunctionDefinition([proto_id, body_id]) => {
                let prototype = ctx.child(*proto_id).get::<FunctionPrototype>();
                let scope_key = crate::glsl_helpers::function_scope_key(&prototype.name.0, ctx.id);
                *ctx.current_function.borrow_mut() = scope_key.clone();
                let mut statement = ctx.child(*body_id).get::<CompoundStatement>();
                statement.statement_list.splice(0..0, cse_declarations(ctx, &scope_key));
                FunctionDefinition {
                    prototype,
                    statement,
                }
            }
            _ => unexpected!("Expected FunctionDefinition node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for CompoundStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::CompoundStatement(ids) => {
                let mut statement_list = Vec::new();

                let current_function = ctx.current_function.borrow().clone();

                for &id in ids {
                    let child_ctx = ctx.child(id);

                    let used_cse = collect_statement_cse(
                        ctx.expr,
                        id,
                        ctx.cse_vars,
                        &current_function
                    );

                    for cse_id in used_cse {
                        emit_cse_assignment_with_dependencies(
                            ctx,
                            cse_id,
                            &current_function,
                            &mut statement_list
                        );
                    }

                    statement_list.push(child_ctx.get::<Statement>());
                }

                CompoundStatement {
                    statement_list,
                }
            }

            _ => unexpected!("Expected CompoundStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for Statement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Statement([id]) => {
                let child_ctx = ctx.child(*id);
                match child_ctx.node() {
                    Math::CompoundStatement(_) =>
                        Statement::Compound(Box::new(child_ctx.get::<CompoundStatement>())),
                    Math::SimpleStatement(_) =>
                        Statement::Simple(Box::new(child_ctx.get::<SimpleStatement>())),
                    Math::NoStatement => {
                        Statement::Compound(
                            Box::new(CompoundStatement {
                                statement_list: Vec::new(),
                            })
                        )
                    }
                    _ =>
                        unexpected!(
                            "Expected CompoundStatement or SimpleStatement, found: {:?}",
                            child_ctx.node()
                        ),
                }
            }
            _ => unexpected!("Expected Statement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SimpleStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SimpleStatement([id]) => {
                let child_ctx = ctx.child(*id);
                match child_ctx.node() {
                    Math::Declaration(_) =>
                        SimpleStatement::Declaration(child_ctx.get::<Declaration>()),
                    Math::SelectionStatement(_) =>
                        SimpleStatement::Selection(child_ctx.get::<SelectionStatement>()),
                    Math::SwitchStatement(_) =>
                        SimpleStatement::Switch(child_ctx.get::<SwitchStatement>()),
                    Math::CaseLabel(_) | Math::CaseLabelDefault =>
                        SimpleStatement::CaseLabel(child_ctx.get::<CaseLabel>()),
                    Math::IterationStatement(_) =>
                        SimpleStatement::Iteration(child_ctx.get::<IterationStatement>()),
                    Math::JumpStatement(_) =>
                        SimpleStatement::Jump(child_ctx.get::<JumpStatement>()),
                    Math::NoExpr => SimpleStatement::Expression(None),
                    _ => SimpleStatement::Expression(Some(child_ctx.get::<Expr>())),
                }
            }
            _ => unexpected!("Expected SimpleStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SelectionStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SelectionStatement([cond_id, rest_id]) => {
                let cond = ctx.child(*cond_id).get::<Expr>();
                let rest = ctx.child(*rest_id).get::<SelectionRestStatement>();

                SelectionStatement {
                    cond: Box::new(cond),
                    rest,
                }
            }
            _ => unexpected!("Expected SelectionStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for syntax::Condition {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Condition([id]) =>
                match ctx.child(*id).node() {
                    Math::ConditionAssignment([ty_id, ident_id, init_id]) => {
                        let ty = ctx.child(*ty_id).get::<FullySpecifiedType>();

                        let ident = ctx.identifier(*ident_id);

                        let init = ctx.child(*init_id).get::<Initializer>();

                        syntax::Condition::Assignment(ty, ident, init)
                    }

                    _ => syntax::Condition::Expr(Box::new(ctx.child(*id).get::<Expr>())),
                }
            _ => unexpected!("Expected Condition node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SelectionRestStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SelectionRestStatement([stmt_id]) => {
                SelectionRestStatement::Statement(Box::new(ctx.child(*stmt_id).get::<Statement>()))
            }
            Math::SelectionRestStatementElse([if_id, else_id]) => {
                SelectionRestStatement::Else(
                    Box::new(ctx.child(*if_id).get::<Statement>()),
                    Box::new(ctx.child(*else_id).get::<Statement>())
                )
            }
            _ => unexpected!("Expected SelectionRestStatement variant, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for SwitchStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::SwitchStatement([head_id, body_id]) => {
                let head = ctx.child(*head_id).get::<Expr>();

                let body = match ctx.child(*body_id).node() {
                    Math::SwitchBody(ids) => ctx.children::<Statement>(ids),
                    _ => unexpected!("Expected SwitchBody node"),
                };

                SwitchStatement {
                    head: Box::new(head),
                    body,
                }
            }
            _ => unexpected!("Expected SwitchStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for CaseLabel {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::CaseLabel([expr_id]) => {
                CaseLabel::Case(Box::new(ctx.child(*expr_id).get::<Expr>()))
            }

            Math::CaseLabelDefault => CaseLabel::Def,

            _ =>
                unexpected!("Expected CaseLabel or CaseLabelDefault node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for IterationStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::IterationStatement([id]) => ctx.child(*id).get::<IterationStatement>(),

            Math::IterationStatementWhile([cond_id, stmt_id]) => {
                IterationStatement::While(
                    ctx.child(*cond_id).get::<syntax::Condition>(),
                    Box::new(ctx.child(*stmt_id).get::<Statement>())
                )
            }

            Math::IterationStatementDoWhile([stmt_id, cond_id]) => {
                IterationStatement::DoWhile(
                    Box::new(ctx.child(*stmt_id).get::<Statement>()),
                    Box::new(ctx.child(*cond_id).get::<Expr>())
                )
            }

            | Math::IterationStatementFor([init_id, rest_id, stmt_id])
            | Math::UnrolledIterationStatementFor([init_id, rest_id, stmt_id]) => {
                IterationStatement::For(
                    ctx.child(*init_id).get::<ForInitStatement>(),
                    ctx.child(*rest_id).get::<ForRestStatement>(),
                    Box::new(ctx.child(*stmt_id).get::<Statement>())
                )
            }

            _ =>
                unexpected!(
                    "Expected IterationStatement variant (While, DoWhile, For), found: {:?}",
                    ctx.node()
                ),
        }
    }
}

impl FromEgraph for ForInitStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ForInitStatement([id]) =>
                match ctx.child(*id).node() {
                    Math::Declaration(_) => {
                        ForInitStatement::Declaration(Box::new(ctx.child(*id).get::<Declaration>()))
                    }

                    Math::NoExpr => { ForInitStatement::Expression(None) }

                    _ => { ForInitStatement::Expression(Some(ctx.child(*id).get::<Expr>())) }
                }
            _ => unexpected!("Expected ForInitStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for ForRestStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ForRestStatement([cond_id, expr_id]) => {
                let condition = ctx.optional::<syntax::Condition>(*cond_id, &Math::NoCondition);

                let post_expr = ctx.optional::<Expr>(*expr_id, &Math::NoExpr).map(Box::new);

                ForRestStatement { condition, post_expr }
            }
            _ => unexpected!("Expected ForRestStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for JumpStatement {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::JumpStatement([id]) =>
                match ctx.child(*id).node() {
                    Math::Continue => JumpStatement::Continue,
                    Math::Break => JumpStatement::Break,
                    Math::Discard => JumpStatement::Discard,
                    Math::Return([expr_id]) => {
                        let expr =
                            ctx.optional::<Expr>(*expr_id, &Math::NoExpr).map(Box::new);
                        JumpStatement::Return(expr)
                    }
                    _ => unexpected!("Expected JumpStatement variant"),
                }
            _ => unexpected!("Expected JumpStatement node, found: {:?}", ctx.node()),
        }
    }
}

impl FromEgraph for Preprocessor {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Preprocessor([id]) => {
                let child_ctx = ctx.child(*id);

                match child_ctx.node() {
                    Math::Version(_) => {
                        let version = child_ctx.get::<PreprocessorVersion>();
                        Preprocessor::Version(version)
                    }
                    Math::DefineObjectLike(_) | Math::DefineFunctionLike(_) => {
                        let define = child_ctx.get::<PreprocessorDefine>();
                        Preprocessor::Define(define)
                    }
                    other => {
                        unexpected!(
                            "Expected Version or Define node inside Preprocessor, found: {:?}",
                            other
                        )
                    }
                }
            }

            other => { unexpected!("Expected Preprocessor node, found: {:?}", other) }
        }
    }
}

impl FromEgraph for PreprocessorVersion {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::Version([version_id, profile_id]) => {
                let version = match ctx.child(*version_id).node() {
                    Math::IntConstant(v) => *v as u16,
                    Math::UIntConstant(v) => *v as u16,
                    other => unexpected!("Expected integer constant, found: {:?}", other),
                };

                let profile = match ctx.child(*profile_id).node() {
                    Math::ProfileNone => None,
                    Math::ProfileCore => Some(PreprocessorVersionProfile::Core),
                    Math::ProfileCompatibility => Some(PreprocessorVersionProfile::Compatibility),
                    Math::ProfileEs => Some(PreprocessorVersionProfile::ES),

                    other => unexpected!("Unexpected profile node: {:?}", other),
                };

                PreprocessorVersion {
                    version,
                    profile,
                }
            }

            other => {
                unexpected!("Expected Version node for PreprocessorVersion, found: {:?}", other)
            }
        }
    }
}

impl FromEgraph for PreprocessorDefine {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::DefineObjectLike([ident_id, value_id]) => {
                let ident = ctx.identifier(*ident_id);

                let value = match ctx.child(*value_id).node() {
                    Math::DefineValue(val) => val.clone(),
                    other => unexpected!("Expected DefineValue, found: {:?}", other),
                };

                PreprocessorDefine::ObjectLike { ident, value }
            }

            Math::DefineFunctionLike([ident_id, args_id, value_id]) => {
                let ident = ctx.identifier(*ident_id);

                let args = match ctx.child(*args_id).node() {
                    Math::DefineArgs(arg_ids) =>
                        arg_ids
                            .iter()
                            .map(|&id| ctx.identifier(id))
                            .collect(),
                    other => unexpected!("Expected DefineArgs, found: {:?}", other),
                };

                let value = match ctx.child(*value_id).node() {
                    Math::DefineValue(val) => val.clone(),
                    other => unexpected!("Expected DefineValue, found: {:?}", other),
                };

                PreprocessorDefine::FunctionLike { ident, args, value }
            }

            other =>
                unexpected!("Expected DefineObjectLike or DefineFunctionLike, found: {:?}", other),
        }
    }
}

impl FromEgraph for ArraySpecifierDimension {
    fn from_egraph(ctx: &AstConverter) -> Self {
        match ctx.node() {
            Math::ArraySpecifierUnsized => ArraySpecifierDimension::Unsized,
            Math::ArraySpecifierExplicitlySized([id]) => {
                ArraySpecifierDimension::ExplicitlySized(Box::new(ctx.child(*id).get::<Expr>()))
            }
            _ => unexpected!("Expected ArraySpecifierDimension node, found: {:?}", ctx.node()),
        }
    }
}
