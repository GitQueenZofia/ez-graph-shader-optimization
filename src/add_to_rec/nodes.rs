//! `AddToRec` for every GLSL AST node

// e-graph expressions
use egg::{ Id, RecExpr };
// the GLSL AST
use glsl::syntax::{ self, * };
// floats that can be compared and hashed
use ordered_float::NotNan;

use crate::glsl_helpers::{ function_scope_key, is_out_or_inout_parameter, var_to_unique_name, GlslKeyword };
use crate::{ invalid_value, log_lock, unsupported, Math };

use super::variables::{
    declare_variable,
    get_specifier_dimensions,
    in_block_scope,
    leave_function_scope,
    register_variable,
};
use super::vectors::add_vec_constructor;
use super::{ add_arrayed_identifier_node, add_or, AddToRec };

impl AddToRec for Expr {
    fn add_to_recexpr(&self, enode_repo: &mut RecExpr<Math>) -> Id {
        match self {
            Expr::Variable(ident) => {
                // a local or parameter in scope is stored under its unique name,
                // anything else (a global, a built-in variable, a function name) under its own
                let unique_name = var_to_unique_name(&ident.0);
                let is_local = log_lock!("adding to e-graph", crate::VISIBLE_LOCALS).contains(
                    &unique_name
                );
                let name = if is_local { unique_name } else { ident.0.clone() };
                enode_repo.add(Math::Identifier(name))
            }
            Expr::IntConst(v) => { enode_repo.add(Math::IntConstant(*v)) }
            Expr::UIntConst(v) => { enode_repo.add(Math::UIntConstant(*v)) }
            Expr::FloatConst(v) => {
                let val = NotNan::new(*v).unwrap_or_else(|_| invalid_value!("float literal", v));
                enode_repo.add(Math::FloatConstant(val))
            }
            Expr::BoolConst(b) => enode_repo.add(Math::BoolConstant(*b)),

            Expr::Unary(op, expr) => {
                let id = expr.add_to_recexpr(enode_repo);
                let node = match op {
                    UnaryOp::Inc => Math::Inc([id]),
                    UnaryOp::Dec => Math::Dec([id]),
                    UnaryOp::Add => Math::Plus([id]),
                    UnaryOp::Minus => Math::Minus([id]),
                    UnaryOp::Not => Math::Not([id]),
                    UnaryOp::Complement => Math::Complement([id]),
                };
                enode_repo.add(node)
            }

            Expr::Binary(op, left, right) => {
                let l_id = left.add_to_recexpr(enode_repo);
                let r_id = right.add_to_recexpr(enode_repo);

                let node = match op {
                    BinaryOp::Or => Math::Or([l_id, r_id]),
                    BinaryOp::Xor => Math::Xor([l_id, r_id]),
                    BinaryOp::And => Math::And([l_id, r_id]),
                    BinaryOp::BitOr => Math::BitOr([l_id, r_id]),
                    BinaryOp::BitXor => Math::BitXor([l_id, r_id]),
                    BinaryOp::BitAnd => Math::BitAnd([l_id, r_id]),
                    BinaryOp::Equal => Math::Equal([l_id, r_id]),
                    BinaryOp::NonEqual => Math::NonEqual([l_id, r_id]),
                    BinaryOp::LT => Math::LT([l_id, r_id]),
                    BinaryOp::GT => Math::GT([l_id, r_id]),
                    BinaryOp::LTE => Math::LTE([l_id, r_id]),
                    BinaryOp::GTE => Math::GTE([l_id, r_id]),
                    BinaryOp::LShift => Math::LShift([l_id, r_id]),
                    BinaryOp::RShift => Math::RShift([l_id, r_id]),
                    BinaryOp::Add => Math::Add([l_id, r_id]),
                    BinaryOp::Sub => Math::Sub([l_id, r_id]),
                    BinaryOp::Mult => Math::Mult([l_id, r_id]),
                    BinaryOp::Div => Math::Div([l_id, r_id]),
                    BinaryOp::Mod => Math::Mod([l_id, r_id]),
                };
                enode_repo.add(node)
            }

            Expr::Ternary(cond, true_expr, false_expr) => {
                let condition = cond.add_to_recexpr(enode_repo);
                let true_expression = true_expr.add_to_recexpr(enode_repo);
                let false_expression = false_expr.add_to_recexpr(enode_repo);
                let node = Math::Ternary([condition, true_expression, false_expression]);
                enode_repo.add(node)
            }

            Expr::Assignment(left, ass, right) => {
                let left_node = left.add_to_recexpr(enode_repo);
                let right_node = right.add_to_recexpr(enode_repo);
                let node = match ass {
                    AssignmentOp::Equal => Math::AssignEqual([left_node, right_node]),
                    AssignmentOp::Mult => Math::AssignMult([left_node, right_node]),
                    AssignmentOp::Div => Math::AssignDiv([left_node, right_node]),
                    AssignmentOp::Mod => Math::AssignMod([left_node, right_node]),
                    AssignmentOp::Add => Math::AssignAdd([left_node, right_node]),
                    AssignmentOp::Sub => Math::AssignSub([left_node, right_node]),
                    AssignmentOp::LShift => Math::AssignLShift([left_node, right_node]),
                    AssignmentOp::RShift => Math::AssignRShift([left_node, right_node]),
                    AssignmentOp::And => Math::AssignAnd([left_node, right_node]),
                    AssignmentOp::Xor => Math::AssignXor([left_node, right_node]),
                    AssignmentOp::Or => Math::AssignOr([left_node, right_node]),
                };
                enode_repo.add(node)
            }

            Expr::Bracket(expr, specifier) => {
                let mut current_id = expr.add_to_recexpr(enode_repo);
                for dim in &specifier.dimensions {
                    match dim {
                        ArraySpecifierDimension::ExplicitlySized(e) => {
                            let dim_id = e.add_to_recexpr(enode_repo);
                            current_id = enode_repo.add(Math::Index([current_id, dim_id]));
                        }
                        ArraySpecifierDimension::Unsized => {
                            current_id = enode_repo.add(Math::Unsized([current_id]));
                        }
                    }
                }
                current_id
            }

            Expr::FunCall(id, args) => {
                match id {
                    FunIdentifier::Identifier(ident) => {
                        let name = ident.0.as_str();

                        // function without arguments
                        if args.is_empty() {
                            let name_id = enode_repo.add(Math::Identifier(name.to_string()));
                            return enode_repo.add(Math::FunCall(vec![name_id]));
                        }

                        let arg_id = args[0].add_to_recexpr(enode_repo);

                        match name {
                            "vec2" =>
                                add_vec_constructor(name, 2, Math::Vec2, arg_id, args, enode_repo),
                            "vec3" =>
                                add_vec_constructor(name, 3, Math::Vec3, arg_id, args, enode_repo),
                            "vec4" =>
                                add_vec_constructor(name, 4, Math::Vec4, arg_id, args, enode_repo),

                            _ => {
                                let name_id = enode_repo.add(Math::Identifier(name.to_string()));
                                let mut children = vec![name_id, arg_id];
                                children.extend(
                                    args
                                        .iter()
                                        .skip(1)
                                        .map(|arg| arg.add_to_recexpr(enode_repo))
                                );

                                enode_repo.add(Math::FunCall(children))
                            }
                        }
                    }

                    FunIdentifier::Expr(expr) => {
                        let mut children = vec![expr.add_to_recexpr(enode_repo)];
                        children.extend(args.iter().map(|arg| arg.add_to_recexpr(enode_repo)));
                        enode_repo.add(Math::FunCall(children))
                    }
                }
            }

            Expr::Dot(expr, identifier) => {
                let expr_id = expr.add_to_recexpr(enode_repo);
                let field_id = enode_repo.add(Math::Identifier(identifier.0.to_string()));
                enode_repo.add(Math::Field([expr_id, field_id]))
            }

            Expr::PostInc(expr) => {
                let expr_id = expr.add_to_recexpr(enode_repo);
                let post_inc = Math::PostInc([expr_id]);
                enode_repo.add(post_inc)
            }

            Expr::PostDec(expr) => {
                let expr_id = expr.add_to_recexpr(enode_repo);
                let post_dec = Math::PostDec([expr_id]);
                enode_repo.add(post_dec)
            }

            Expr::Comma(expr1, expr2) => {
                let expr1_id = expr1.add_to_recexpr(enode_repo);
                let expr2_id = expr2.add_to_recexpr(enode_repo);
                enode_repo.add(Math::Comma([expr1_id, expr2_id]))
            }

            _ => unsupported!(enode_repo, "Expr", self),
        }
    }
}

impl AddToRec for Identifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        expr.add(Math::Identifier(self.0.clone()))
    }
}

impl AddToRec for TypeName {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        expr.add(Math::TypeName(self.0.clone()))
    }
}

impl AddToRec for TypeSpecifierNonArray {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            TypeSpecifierNonArray::Struct(s) => s.add_to_recexpr(expr),
            TypeSpecifierNonArray::TypeName(t) => t.add_to_recexpr(expr),
            other => {
                let type_name = other.keyword().to_string();
                return expr.add(Math::TypeSpecifierNonArrayOther(type_name));
            }
        };
        expr.add(Math::TypeSpecifierNonArray([id]))
    }
}

impl AddToRec for TypeSpecifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ty_id = self.ty.add_to_recexpr(expr);
        let array_specifier_id = add_or(
            self.array_specifier.as_ref(),
            Math::NoArraySpecifier,
            expr
        );

        expr.add(Math::TypeSpecifier([ty_id, array_specifier_id]))
    }
}

impl AddToRec for ArraySpecifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let dims: Vec<Id> = self.dimensions.0
            .iter()
            .map(|dim| {
                match dim {
                    ArraySpecifierDimension::Unsized => { expr.add(Math::ArraySpecifierUnsized) }
                    ArraySpecifierDimension::ExplicitlySized(e) => {
                        let expr_id = e.add_to_recexpr(expr);
                        expr.add(Math::ArraySpecifierExplicitlySized([expr_id]))
                    }
                }
            })
            .collect();

        expr.add(Math::ArraySpecifier(dims))
    }
}

impl AddToRec for ArrayedIdentifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        add_arrayed_identifier_node(self.ident.0.clone(), self.array_spec.as_ref(), expr)
    }
}

impl AddToRec for StructSpecifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let mut ids = vec![add_or(self.name.as_ref(), Math::NoTypeName, expr)];
        ids.extend(self.fields.0.iter().map(|field| field.add_to_recexpr(expr)));

        expr.add(Math::StructSpecifier(ids))
    }
}

impl AddToRec for StructFieldSpecifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let qual_id = add_or(self.qualifier.as_ref(), Math::NoTypeQualifier, expr);
        let ty_id = self.ty.add_to_recexpr(expr);

        let mut ids = vec![qual_id, ty_id];
        ids.extend(self.identifiers.0.iter().map(|ident| ident.add_to_recexpr(expr)));

        expr.add(Math::StructFieldSpecifier(ids))
    }
}

impl AddToRec for TypeQualifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let qualifiers_ids = self.qualifiers.0
            .iter()
            .map(|asd| { asd.add_to_recexpr(expr) })
            .collect();

        expr.add(Math::TypeQualifier(qualifiers_ids))
    }
}

impl AddToRec for TypeQualifierSpec {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let child = match self {
            TypeQualifierSpec::Storage(s) => s.add_to_recexpr(expr),
            TypeQualifierSpec::Layout(l) => l.add_to_recexpr(expr),
            TypeQualifierSpec::Precision(p) => p.add_to_recexpr(expr),
            TypeQualifierSpec::Interpolation(i) => i.add_to_recexpr(expr),
            TypeQualifierSpec::Invariant => expr.add(Math::InvariantQualifier("invariant".into())),
            TypeQualifierSpec::Precise => expr.add(Math::PreciseQualifier("precise".into())),
        };

        expr.add(Math::TypeQualifierSpec([child]))
    }
}

impl AddToRec for StorageQualifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        expr.add(Math::StorageQualifier(self.keyword().to_string()))
    }
}

impl AddToRec for LayoutQualifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ids = self.ids.0
            .iter()
            .map(|id| { id.add_to_recexpr(expr) })
            .collect();
        expr.add(Math::Layout(ids))
    }
}

impl AddToRec for LayoutQualifierSpec {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let child = match self {
            LayoutQualifierSpec::Identifier(id, expression) => {
                let id = id.add_to_recexpr(expr);
                let expr_id = add_or(expression.as_deref(), Math::NoExpr, expr);
                expr.add(Math::LayoutQualifierSpecIdentifier([id, expr_id]))
            }
            LayoutQualifierSpec::Shared => expr.add(Math::SharedQualifier("shared".to_string())),
        };
        expr.add(Math::LayoutQualifierSpec([child]))
    }
}

impl AddToRec for PrecisionQualifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        expr.add(Math::PrecisionQualifier(self.keyword().to_string()))
    }
}

impl AddToRec for InterpolationQualifier {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        expr.add(Math::InterpolationQualifier(self.keyword().to_string()))
    }
}

impl AddToRec for FullySpecifiedType {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let qualifier_id = add_or(self.qualifier.as_ref(), Math::NoTypeQualifier, expr);
        let ty_id = self.ty.add_to_recexpr(expr);
        expr.add(Math::FullySpecifiedType([qualifier_id, ty_id]))
    }
}

impl AddToRec for Declaration {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let inner_id = match self {
            Declaration::FunctionPrototype(fp) => {
                let id = fp.add_to_recexpr(expr);
                leave_function_scope();
                id
            }

            Declaration::InitDeclaratorList(idl) => { idl.add_to_recexpr(expr) }

            Declaration::Precision(pq, ty) => {
                let pq_id = pq.add_to_recexpr(expr);
                let ty_id = ty.add_to_recexpr(expr);
                expr.add(Math::Precision([pq_id, ty_id]))
            }

            Declaration::Block(block) => { block.add_to_recexpr(expr) }

            Declaration::Global(qual, idents) => {
                let qual_id = qual.add_to_recexpr(expr);

                let mut ids = vec![qual_id];
                ids.extend(idents.iter().map(|i| i.add_to_recexpr(expr)));

                expr.add(Math::Global(ids))
            }
        };

        expr.add(Math::Declaration([inner_id]))
    }
}

impl AddToRec for Block {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let qualifier_id = self.qualifier.add_to_recexpr(expr);
        let name_id = self.name.add_to_recexpr(expr);
        let identifier_id = add_or(self.identifier.as_ref(), Math::NoArrayedIdentifier, expr);
        let mut ids = vec![qualifier_id, name_id, identifier_id];
        ids.extend(self.fields.iter().map(|field| field.add_to_recexpr(expr)));
        expr.add(Math::Block(ids))
    }
}

impl AddToRec for FunctionPrototype {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let func_name = &self.name.0;
        // array dimensions of the return type, e.g. 1 for `float[3] f()`
        let return_dimensions = get_specifier_dimensions(&[self.ty.ty.array_specifier.as_ref()]);

        // type and array dimensions of each parameter, `f(void)` has none
        let parameters = self.parameters
            .iter()
            .filter_map(|parameter| {
                let (ty, name_array) = match parameter {
                    syntax::FunctionParameterDeclaration::Named(_, declarator) =>
                        (&declarator.ty, declarator.ident.array_spec.as_ref()),
                    syntax::FunctionParameterDeclaration::Unnamed(_, ty) => (ty, None),
                };
                if ty.ty == syntax::TypeSpecifierNonArray::Void {
                    return None;
                }
                let dimensions = get_specifier_dimensions(
                    &[ty.array_specifier.as_ref(), name_array]
                );
                Some((ty.ty.clone(), dimensions))
            })
            .collect();

        // remember this signature (a forward declaration and the definition are the same)
        let signature = crate::FunctionSignature {
            parameters,
            return_type: (self.ty.ty.ty.clone(), return_dimensions),
        };
        {
            let mut signatures = log_lock!("adding to e-graph", crate::FUNCTION_SIGNATURES);
            let overloads = signatures.entry(func_name.clone()).or_default();
            if !overloads.contains(&signature) {
                overloads.push(signature);
            }
        }
        {
            let mut out_parameters = log_lock!("adding to e-graph", crate::FUNCTION_OUT_PARAMETERS);
            let indices = out_parameters.entry(func_name.clone()).or_default();
            for (index, parameter) in self.parameters.iter().enumerate() {
                if is_out_or_inout_parameter(parameter) {
                    indices.insert(index);
                }
            }
        }
        register_variable(func_name, &self.ty.ty.ty, return_dimensions);
        *log_lock!("adding to e-graph", crate::CURRENT_FUNCTION_SCOPE) = function_scope_key(
            func_name,
            Id::from(expr.as_ref().len())
        );

        let return_type = self.ty.add_to_recexpr(expr);
        let name = self.name.add_to_recexpr(expr);

        let mut ids = vec![return_type, name];
        ids.extend(self.parameters.iter().map(|p| p.add_to_recexpr(expr)));

        expr.add(Math::FunctionPrototype(ids))
    }
}

impl AddToRec for FunctionParameterDeclaration {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            FunctionParameterDeclaration::Named(qual, declarator) => {
                let qual_id = add_or(qual.as_ref(), Math::NoTypeQualifier, expr);
                let declarator_id = declarator.add_to_recexpr(expr);
                expr.add(Math::FunctionParameterDeclarationNamed([qual_id, declarator_id]))
            }

            FunctionParameterDeclaration::Unnamed(qual, ty) => {
                let qual_id = add_or(qual.as_ref(), Math::NoTypeQualifier, expr);
                let ty_id = ty.add_to_recexpr(expr);
                expr.add(Math::FunctionParameterDeclarationUnnamed([qual_id, ty_id]))
            }
        };
        expr.add(Math::FunctionParameterDeclaration([id]))
    }
}

impl AddToRec for FunctionParameterDeclarator {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ty_id = self.ty.add_to_recexpr(expr);
        // `const in` parameter is not the same for every pixel
        let mangled = declare_variable(
            &self.ident.ident.0,
            &self.ty.ty,
            self.ty.array_specifier.as_ref(),
            self.ident.array_spec.as_ref(),
            None
        );
        let name_id = add_arrayed_identifier_node(mangled, self.ident.array_spec.as_ref(), expr);
        expr.add(Math::FunctionParameterDeclarator([ty_id, name_id]))
    }
}

impl AddToRec for InitDeclaratorList {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let head_ty = &self.head.ty;

        let mut ids = vec![self.head.add_to_recexpr(expr)];
        for decl in &self.tail {
            let mangled = declare_variable(
                &decl.ident.ident.0,
                &head_ty.ty.ty,
                head_ty.ty.array_specifier.as_ref(),
                decl.ident.array_spec.as_ref(),
                head_ty.qualifier.as_ref()
            );
            let name_id = add_arrayed_identifier_node(
                mangled,
                decl.ident.array_spec.as_ref(),
                expr
            );
            let initializer_id = add_or(decl.initializer.as_ref(), Math::NoInitializer, expr);
            ids.push(expr.add(Math::SingleDeclarationNoType([name_id, initializer_id])));
        }
        expr.add(Math::InitDeclaratorList(ids))
    }
}

impl AddToRec for SingleDeclaration {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ty_id = self.ty.add_to_recexpr(expr);
        let name_id = match &self.name {
            Some(id) => {
                let mangled = declare_variable(
                    &id.0,
                    &self.ty.ty.ty,
                    self.ty.ty.array_specifier.as_ref(),
                    self.array_specifier.as_ref(),
                    self.ty.qualifier.as_ref()
                );
                expr.add(Math::Identifier(mangled))
            }
            None => expr.add(Math::NoIdentifier),
        };
        let array_specifier_id = add_or(
            self.array_specifier.as_ref(),
            Math::NoArraySpecifier,
            expr
        );
        let initializer_id = add_or(self.initializer.as_ref(), Math::NoInitializer, expr);
        expr.add(Math::SingleDeclaration([ty_id, name_id, array_specifier_id, initializer_id]))
    }
}

impl AddToRec for Initializer {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            Initializer::Simple(expression) => {
                let id = expression.add_to_recexpr(expr);
                expr.add(Math::InitializerSimple([id]))
            }
            Initializer::List(list) => {
                let ids = list.0
                    .iter()
                    .map(|l| { l.add_to_recexpr(expr) })
                    .collect();
                expr.add(Math::InitializerList(ids))
            }
        };
        expr.add(Math::Initializer([id]))
    }
}

impl AddToRec for TranslationUnit {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ids = self.0.0
            .iter()
            .map(|e| { e.add_to_recexpr(expr) })
            .collect();
        expr.add(Math::TranslationUnit(ids))
    }
}

impl AddToRec for ExternalDeclaration {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            ExternalDeclaration::Preprocessor(p) => p.add_to_recexpr(expr),
            ExternalDeclaration::FunctionDefinition(f) => f.add_to_recexpr(expr),
            ExternalDeclaration::Declaration(d) => d.add_to_recexpr(expr),
        };
        expr.add(Math::ExternalDeclaration([id]))
    }
}

impl AddToRec for FunctionDefinition {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let prototype_id = self.prototype.add_to_recexpr(expr);
        let statement_id = self.statement.add_to_recexpr(expr);

        leave_function_scope();

        expr.add(Math::FunctionDefinition([prototype_id, statement_id]))
    }
}

impl AddToRec for CompoundStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let ids = in_block_scope(|| {
            self.statement_list
                .iter()
                .map(|s| { s.add_to_recexpr(expr) })
                .collect()
        });
        expr.add(Math::CompoundStatement(ids))
    }
}

impl AddToRec for Statement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            Statement::Compound(c) => c.add_to_recexpr(expr),
            Statement::Simple(s) => s.add_to_recexpr(expr),
        };
        expr.add(Math::Statement([id]))
    }
}

impl AddToRec for SimpleStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            SimpleStatement::Declaration(d) => d.add_to_recexpr(expr),
            SimpleStatement::Expression(e) => add_or(e.as_ref(), Math::NoExpr, expr),

            SimpleStatement::Selection(s) => s.add_to_recexpr(expr),
            SimpleStatement::Switch(s) => s.add_to_recexpr(expr),
            SimpleStatement::CaseLabel(c) => c.add_to_recexpr(expr),
            SimpleStatement::Iteration(i) => i.add_to_recexpr(expr),
            SimpleStatement::Jump(j) => j.add_to_recexpr(expr),
        };
        expr.add(Math::SimpleStatement([id]))
    }
}

impl AddToRec for SelectionStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let cond_id = self.cond.add_to_recexpr(expr);
        let rest_id = self.rest.add_to_recexpr(expr);

        expr.add(Math::SelectionStatement([cond_id, rest_id]))
    }
}

impl AddToRec for syntax::Condition {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            syntax::Condition::Expr(e) => e.add_to_recexpr(expr),

            syntax::Condition::Assignment(ty, id, init) => {
                let ty_id = ty.add_to_recexpr(expr);
                let id_id = id.add_to_recexpr(expr);
                let init_id = init.add_to_recexpr(expr);

                expr.add(Math::ConditionAssignment([ty_id, id_id, init_id]))
            }
        };

        expr.add(Math::Condition([id]))
    }
}

impl AddToRec for SelectionRestStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        match self {
            SelectionRestStatement::Statement(stmt) => {
                let stmt_id = stmt.add_to_recexpr(expr);
                expr.add(Math::SelectionRestStatement([stmt_id]))
            }

            SelectionRestStatement::Else(if_block, else_block) => {
                let if_id = if_block.add_to_recexpr(expr);
                let else_id = else_block.add_to_recexpr(expr);

                expr.add(Math::SelectionRestStatementElse([if_id, else_id]))
            }
        }
    }
}

impl AddToRec for SwitchStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let head_id = self.head.add_to_recexpr(expr);

        let body_ids: Vec<Id> = in_block_scope(|| {
            self.body
                .iter()
                .map(|s| s.add_to_recexpr(expr))
                .collect()
        });

        let body_id = expr.add(Math::SwitchBody(body_ids));

        expr.add(Math::SwitchStatement([head_id, body_id]))
    }
}

impl AddToRec for CaseLabel {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        match self {
            CaseLabel::Case(e) => {
                let id = e.add_to_recexpr(expr);
                expr.add(Math::CaseLabel([id]))
            }

            CaseLabel::Def => { expr.add(Math::CaseLabelDefault) }
        }
    }
}

impl AddToRec for IterationStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            IterationStatement::While(cond, stmt) => {
                let cond = cond.add_to_recexpr(expr);
                let stmt = stmt.add_to_recexpr(expr);

                expr.add(Math::IterationStatementWhile([cond, stmt]))
            }

            IterationStatement::DoWhile(stmt, cond) => {
                let stmt = stmt.add_to_recexpr(expr);
                let cond = cond.add_to_recexpr(expr);

                expr.add(Math::IterationStatementDoWhile([stmt, cond]))
            }

            IterationStatement::For(init, rest, stmt) => {
                let [init, rest, stmt] = in_block_scope(|| {
                    [
                        init.add_to_recexpr(expr),
                        rest.add_to_recexpr(expr),
                        stmt.add_to_recexpr(expr),
                    ]
                });

                expr.add(Math::IterationStatementFor([init, rest, stmt]))
            }
        };

        expr.add(Math::IterationStatement([id]))
    }
}

impl AddToRec for ForInitStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            ForInitStatement::Expression(e) => add_or(e.as_ref(), Math::NoExpr, expr),
            ForInitStatement::Declaration(d) => { d.add_to_recexpr(expr) }
        };
        expr.add(Math::ForInitStatement([id]))
    }
}

impl AddToRec for ForRestStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let cond_id = add_or(self.condition.as_ref(), Math::NoCondition, expr);
        let post_id = add_or(self.post_expr.as_deref(), Math::NoExpr, expr);

        expr.add(Math::ForRestStatement([cond_id, post_id]))
    }
}

impl AddToRec for JumpStatement {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            JumpStatement::Continue => expr.add(Math::Continue),
            JumpStatement::Break => expr.add(Math::Break),
            JumpStatement::Return(e) => {
                let expr_id = add_or(e.as_deref(), Math::NoExpr, expr);
                expr.add(Math::Return([expr_id]))
            }
            JumpStatement::Discard => expr.add(Math::Discard),
        };
        expr.add(Math::JumpStatement([id]))
    }
}

impl AddToRec for Preprocessor {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let id = match self {
            Preprocessor::Version(version) => version.add_to_recexpr(expr),
            Preprocessor::Define(define) => define.add_to_recexpr(expr),
            other => {
                return unsupported!(expr, "Preprocessor variant", other);
            }
        };
        expr.add(Math::Preprocessor([id]))
    }
}

impl AddToRec for PreprocessorVersion {
    fn add_to_recexpr(&self, expr: &mut RecExpr<Math>) -> Id {
        let version_id = expr.add(Math::IntConstant(self.version as i32));

        let profile_id = match self.profile {
            Some(PreprocessorVersionProfile::Core) => expr.add(Math::ProfileCore),
            Some(PreprocessorVersionProfile::Compatibility) => expr.add(Math::ProfileCompatibility),
            Some(PreprocessorVersionProfile::ES) => expr.add(Math::ProfileEs),
            None => expr.add(Math::ProfileNone),
        };

        expr.add(Math::Version([version_id, profile_id]))
    }
}

impl AddToRec for PreprocessorDefine {
    fn add_to_recexpr(&self, expr: &mut egg::RecExpr<Math>) -> egg::Id {
        match self {
            PreprocessorDefine::ObjectLike { ident, value } => {
                let ident_id = ident.add_to_recexpr(expr);
                let value_id = expr.add(Math::DefineValue(value.clone()));

                expr.add(Math::DefineObjectLike([ident_id, value_id]))
            }

            PreprocessorDefine::FunctionLike { ident, args, value } => {
                let ident_id = ident.add_to_recexpr(expr);

                let arg_ids: Vec<egg::Id> = args
                    .iter()
                    .map(|a| a.add_to_recexpr(expr))
                    .collect();
                let args_list_id = expr.add(Math::DefineArgs(arg_ids));

                let value_id = expr.add(Math::DefineValue(value.clone()));

                expr.add(Math::DefineFunctionLike([ident_id, args_list_id, value_id]))
            }
        }
    }
}
