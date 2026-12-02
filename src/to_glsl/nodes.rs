//! `ToGlsl` for every GLSL AST node

// the GLSL AST
use glsl::syntax::*;

use crate::glsl_helpers::GlslKeyword;

use super::{ annotated_type_to_glsl, join_glsl, optional_glsl, with_decimal_point, ToGlsl };

impl ToGlsl for Identifier {
    fn to_glsl(&self) -> String {
        self.0.clone()
    }
}

impl ToGlsl for TypeName {
    fn to_glsl(&self) -> String {
        self.0.clone()
    }
}

impl ToGlsl for TypeSpecifierNonArray {
    fn to_glsl(&self) -> String {
        match self {
            TypeSpecifierNonArray::Struct(s) => s.to_glsl(),

            TypeSpecifierNonArray::TypeName(tn) => annotated_type_to_glsl(tn.as_str()).to_string(),

            other => other.keyword().to_string(),
        }
    }
}

impl ToGlsl for TypeSpecifier {
    fn to_glsl(&self) -> String {
        let array_specifier = optional_glsl(self.array_specifier.as_ref(), "", "");
        format!("{}{}", self.ty.to_glsl(), array_specifier)
    }
}

impl ToGlsl for ArraySpecifier {
    fn to_glsl(&self) -> String {
        join_glsl(&self.dimensions.0, "")
    }
}

impl ToGlsl for ArraySpecifierDimension {
    fn to_glsl(&self) -> String {
        match self {
            ArraySpecifierDimension::Unsized => "[]".to_string(),
            ArraySpecifierDimension::ExplicitlySized(expr) => { format!("[{}]", expr.to_glsl()) }
        }
    }
}

impl ToGlsl for ArrayedIdentifier {
    fn to_glsl(&self) -> String {
        let array_spec = optional_glsl(self.array_spec.as_ref(), "", "");
        format!("{}{}", self.ident.to_glsl(), array_spec)
    }
}

impl ToGlsl for StructSpecifier {
    fn to_glsl(&self) -> String {
        let name_part = match &self.name {
            Some(x) => format!(" {} ", x.as_str()),
            None => " ".to_string(),
        };

        let fields_str = join_glsl(&self.fields.0, "\n    ");

        format!("struct{}{{\n{}\n}}", name_part, fields_str)
    }
}

impl ToGlsl for StructFieldSpecifier {
    fn to_glsl(&self) -> String {
        let qualifier = optional_glsl(self.qualifier.as_ref(), "", " ");
        let type_specifier = self.ty.to_glsl();
        let identifiers = join_glsl(&self.identifiers.0, ", ");

        format!("{}{}{};", qualifier, type_specifier, if identifiers.is_empty() {
            "".to_string()
        } else {
            format!(" {}", identifiers)
        })
    }
}

impl ToGlsl for TypeQualifier {
    fn to_glsl(&self) -> String {
        join_glsl(&self.qualifiers.0, " ")
    }
}

impl ToGlsl for TypeQualifierSpec {
    fn to_glsl(&self) -> String {
        match self {
            TypeQualifierSpec::Storage(s) => s.to_glsl(),
            TypeQualifierSpec::Layout(l) => l.to_glsl(),
            TypeQualifierSpec::Precision(p) => p.to_glsl(),
            TypeQualifierSpec::Interpolation(i) => i.to_glsl(),
            TypeQualifierSpec::Invariant => "invariant".to_string(),
            TypeQualifierSpec::Precise => "precise".to_string(),
        }
    }
}

impl ToGlsl for StorageQualifier {
    fn to_glsl(&self) -> String {
        self.keyword().to_string()
    }
}

impl ToGlsl for LayoutQualifier {
    fn to_glsl(&self) -> String {
        format!("layout({})", join_glsl(&self.ids.0, ", "))
    }
}

impl ToGlsl for LayoutQualifierSpec {
    fn to_glsl(&self) -> String {
        match self {
            LayoutQualifierSpec::Identifier(id, expr) => {
                let id_str = id.to_glsl();
                if let Some(e) = expr {
                    format!("{} = {}", id_str, e.to_glsl())
                } else {
                    id_str
                }
            }
            LayoutQualifierSpec::Shared => "shared".to_string(),
        }
    }
}

impl ToGlsl for PrecisionQualifier {
    fn to_glsl(&self) -> String {
        self.keyword().to_string()
    }
}

impl ToGlsl for InterpolationQualifier {
    fn to_glsl(&self) -> String {
        self.keyword().to_string()
    }
}

impl ToGlsl for FullySpecifiedType {
    fn to_glsl(&self) -> String {
        match &self.qualifier {
            Some(q) => { format!("{} {}", q.to_glsl(), self.ty.to_glsl()) }
            None => self.ty.to_glsl(),
        }
    }
}

impl ToGlsl for Declaration {
    fn to_glsl(&self) -> String {
        match self {
            Declaration::FunctionPrototype(p) => { format!("{};", p.to_glsl()) }

            Declaration::InitDeclaratorList(l) => { format!("{};", l.to_glsl()) }

            Declaration::Precision(qual, ty) => {
                format!("precision {} {};", qual.to_glsl(), ty.to_glsl())
            }

            Declaration::Block(b) => { b.to_glsl() }

            Declaration::Global(qual, identifiers) => {
                let id_list = join_glsl(&identifiers, ", ");

                if id_list.is_empty() {
                    format!("{};", qual.to_glsl())
                } else {
                    format!("{} {};", qual.to_glsl(), id_list)
                }
            }
        }
    }
}

impl ToGlsl for Block {
    fn to_glsl(&self) -> String {
        let qualifier = self.qualifier.to_glsl();

        let name = self.name.to_glsl();

        let fields_str = join_glsl(&self.fields, "\n");

        let identifier_part = optional_glsl(self.identifier.as_ref(), " ", " ");

        format!("{} {} {{\n{}\n}}{};", qualifier, name, fields_str, identifier_part)
    }
}

impl ToGlsl for FunIdentifier {
    fn to_glsl(&self) -> String {
        match self {
            FunIdentifier::Identifier(id) => id.to_glsl(),
            FunIdentifier::Expr(expr) => expr.to_glsl(),
        }
    }
}

impl ToGlsl for FunctionPrototype {
    fn to_glsl(&self) -> String {
        let return_type = self.ty.to_glsl();
        let name = self.name.to_glsl();
        let params = join_glsl(&self.parameters, ", ");
        format!("{} {}({})", return_type, name, params)
    }
}

impl ToGlsl for FunctionParameterDeclaration {
    fn to_glsl(&self) -> String {
        match self {
            FunctionParameterDeclaration::Named(qual, declarator) => {
                let qual_str = optional_glsl(qual.as_ref(), "", " ");
                format!("{}{}", qual_str, declarator.to_glsl())
            }

            FunctionParameterDeclaration::Unnamed(qual, ty) => {
                let qual_str = optional_glsl(qual.as_ref(), "", " ");
                format!("{}{}", qual_str, ty.to_glsl())
            }
        }
    }
}

impl ToGlsl for FunctionParameterDeclarator {
    fn to_glsl(&self) -> String {
        let ty = self.ty.to_glsl();
        let name = self.ident.to_glsl();

        format!("{} {}", ty, name)
    }
}

impl ToGlsl for InitDeclaratorList {
    fn to_glsl(&self) -> String {
        let head = self.head.to_glsl();

        if self.tail.is_empty() {
            return head;
        }
        format!("{}, {}", head, join_glsl(&self.tail, ", "))
    }
}

impl ToGlsl for SingleDeclaration {
    fn to_glsl(&self) -> String {
        let ty = self.ty.to_glsl();
        let name = optional_glsl(self.name.as_ref(), " ", "");
        let array_specifier = optional_glsl(self.array_specifier.as_ref(), "", "");
        let initializer = optional_glsl(self.initializer.as_ref(), " = ", "");
        format!("{}{}{}{}", ty, name, array_specifier, initializer)
    }
}

impl ToGlsl for SingleDeclarationNoType {
    fn to_glsl(&self) -> String {
        let ident = self.ident.to_glsl();
        let initializer = optional_glsl(self.initializer.as_ref(), " = ", "");
        format!("{}{}", ident, initializer)
    }
}

impl ToGlsl for Initializer {
    fn to_glsl(&self) -> String {
        match self {
            Initializer::Simple(expr) => expr.to_glsl(),
            Initializer::List(list) => { format!("{{ {} }}", join_glsl(&list.0, ", ")) }
        }
    }
}

impl ToGlsl for Expr {
    fn to_glsl(&self) -> String {
        match self {
            Expr::Variable(id) => id.to_glsl(),
            Expr::IntConst(v) => v.to_string(),
            Expr::UIntConst(v) => format!("{}u", v),
            Expr::BoolConst(v) => v.to_string(),
            Expr::FloatConst(v) => with_decimal_point(v.to_string()),
            Expr::DoubleConst(v) => format!("{}lf", with_decimal_point(v.to_string())),
            Expr::Unary(op, expr) => { format!("({}{})", op.to_glsl(), expr.to_glsl()) }
            Expr::Binary(op, left, right) => {
                format!("({} {} {})", left.to_glsl(), op.to_glsl(), right.to_glsl())
            }
            Expr::Ternary(cond, true_expr, false_expr) => {
                format!("({} ? {} : {})", cond.to_glsl(), true_expr.to_glsl(), false_expr.to_glsl())
            }
            Expr::Assignment(left, op, right) => {
                format!("({} {} {})", left.to_glsl(), op.to_glsl(), right.to_glsl())
            }
            Expr::Bracket(expr, spec) => { format!("{}{}", expr.to_glsl(), spec.to_glsl()) }
            Expr::FunCall(id, args) => {
                let args_str = join_glsl(&args, ", ");
                format!("{}({})", id.to_glsl(), args_str)
            }
            Expr::Dot(expr, field) => { format!("{}.{}", expr.to_glsl(), field.to_glsl()) }
            Expr::PostInc(expr) => format!("{}++", expr.to_glsl()),
            Expr::PostDec(expr) => format!("{}--", expr.to_glsl()),
            Expr::Comma(left, right) => { format!("({}, {})", left.to_glsl(), right.to_glsl()) }
        }
    }
}

impl ToGlsl for UnaryOp {
    fn to_glsl(&self) -> String {
        let symbol = match self {
            UnaryOp::Inc => "++",
            UnaryOp::Dec => "--",
            UnaryOp::Add => "+",
            UnaryOp::Minus => "-",
            UnaryOp::Not => "!",
            UnaryOp::Complement => "~",
        };
        symbol.to_string()
    }
}

impl ToGlsl for BinaryOp {
    fn to_glsl(&self) -> String {
        let symbol = match self {
            BinaryOp::Or => "||",
            BinaryOp::Xor => "^^",
            BinaryOp::And => "&&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::BitAnd => "&",
            BinaryOp::Equal => "==",
            BinaryOp::NonEqual => "!=",
            BinaryOp::LT => "<",
            BinaryOp::GT => ">",
            BinaryOp::LTE => "<=",
            BinaryOp::GTE => ">=",
            BinaryOp::LShift => "<<",
            BinaryOp::RShift => ">>",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mult => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
        };
        symbol.to_string()
    }
}

impl ToGlsl for AssignmentOp {
    fn to_glsl(&self) -> String {
        let symbol = match self {
            AssignmentOp::Equal => "=",
            AssignmentOp::Mult => "*=",
            AssignmentOp::Div => "/=",
            AssignmentOp::Mod => "%=",
            AssignmentOp::Add => "+=",
            AssignmentOp::Sub => "-=",
            AssignmentOp::LShift => "<<=",
            AssignmentOp::RShift => ">>=",
            AssignmentOp::And => "&=",
            AssignmentOp::Xor => "^=",
            AssignmentOp::Or => "|=",
        };
        symbol.to_string()
    }
}

impl ToGlsl for TranslationUnit {
    fn to_glsl(&self) -> String {
        join_glsl(&self.0.0, "\n")
    }
}

impl ToGlsl for ExternalDeclaration {
    fn to_glsl(&self) -> String {
        match self {
            ExternalDeclaration::Preprocessor(p) => p.to_glsl(),
            ExternalDeclaration::FunctionDefinition(f) => f.to_glsl(),
            ExternalDeclaration::Declaration(d) => d.to_glsl(),
        }
    }
}

impl ToGlsl for FunctionDefinition {
    fn to_glsl(&self) -> String {
        format!("{}\n{}", self.prototype.to_glsl(), self.statement.to_glsl())
    }
}

impl ToGlsl for CompoundStatement {
    fn to_glsl(&self) -> String {
        let statements = join_glsl(&self.statement_list, "\n    ");

        if statements.is_empty() {
            "{ }".to_string()
        } else {
            format!("{{\n{}\n}}", statements)
        }
    }
}

impl ToGlsl for Statement {
    fn to_glsl(&self) -> String {
        match self {
            Statement::Compound(c) => c.to_glsl(),
            Statement::Simple(s) => s.to_glsl(),
        }
    }
}

impl ToGlsl for SimpleStatement {
    fn to_glsl(&self) -> String {
        match self {
            SimpleStatement::Declaration(d) => d.to_glsl(),
            SimpleStatement::Expression(e) => e.to_glsl(),
            SimpleStatement::Selection(s) => s.to_glsl(),
            SimpleStatement::Switch(s) => s.to_glsl(),
            SimpleStatement::CaseLabel(c) => c.to_glsl(),
            SimpleStatement::Iteration(i) => i.to_glsl(),
            SimpleStatement::Jump(j) => j.to_glsl(),
        }
    }
}

impl ToGlsl for ExprStatement {
    fn to_glsl(&self) -> String {
        match self {
            // A whole-statement assignment needs no parentheses, unlike a nested one.
            Some(Expr::Assignment(left, op, right)) => {
                format!("{} {} {};", left.to_glsl(), op.to_glsl(), right.to_glsl())
            }
            Some(expr) => format!("{};", expr.to_glsl()),
            None => ";".to_string(),
        }
    }
}

impl ToGlsl for SelectionStatement {
    fn to_glsl(&self) -> String {
        format!("if ({}) {}", self.cond.to_glsl(), self.rest.to_glsl())
    }
}

impl ToGlsl for Condition {
    fn to_glsl(&self) -> String {
        match self {
            Condition::Expr(expr) => expr.to_glsl(),
            Condition::Assignment(ty, id, init) => {
                format!("{} {} = {}", ty.to_glsl(), id.to_glsl(), init.to_glsl())
            }
        }
    }
}

impl ToGlsl for SelectionRestStatement {
    fn to_glsl(&self) -> String {
        match self {
            SelectionRestStatement::Statement(if_block) => { if_block.to_glsl() }
            SelectionRestStatement::Else(if_block, else_block) => {
                format!("{} else {}", if_block.to_glsl(), else_block.to_glsl())
            }
        }
    }
}

impl ToGlsl for SwitchStatement {
    fn to_glsl(&self) -> String {
        let body_str = join_glsl(&self.body, "\n    ");

        format!("switch ({}) {{\n{}\n}}", self.head.to_glsl(), body_str)
    }
}

impl ToGlsl for CaseLabel {
    fn to_glsl(&self) -> String {
        match self {
            CaseLabel::Case(expr) => { format!("case {}:", expr.to_glsl()) }
            CaseLabel::Def => "default:".to_string(),
        }
    }
}

impl ToGlsl for IterationStatement {
    fn to_glsl(&self) -> String {
        match self {
            IterationStatement::While(cond, stmt) => {
                format!("while ({}) {}", cond.to_glsl(), stmt.to_glsl())
            }
            IterationStatement::DoWhile(stmt, expr) => {
                format!("do {} while ({});", stmt.to_glsl(), expr.to_glsl())
            }
            IterationStatement::For(init, rest, stmt) => {
                format!("for ({} {}) {}", init.to_glsl(), rest.to_glsl(), stmt.to_glsl())
            }
        }
    }
}

impl ToGlsl for ForInitStatement {
    fn to_glsl(&self) -> String {
        match self {
            ForInitStatement::Expression(expr) => expr.to_glsl(),
            ForInitStatement::Declaration(decl) => decl.to_glsl(),
        }
    }
}

impl ToGlsl for ForRestStatement {
    fn to_glsl(&self) -> String {
        let cond_str = match &self.condition {
            Some(c) => format!(" {};", c.to_glsl()),
            None => " ;".to_string(),
        };

        let post_str = optional_glsl(self.post_expr.as_deref(), " ", "");

        format!("{}{}", cond_str, post_str)
    }
}

impl ToGlsl for JumpStatement {
    fn to_glsl(&self) -> String {
        match self {
            JumpStatement::Continue => "continue;".to_string(),
            JumpStatement::Break => "break;".to_string(),
            JumpStatement::Return(expr) => {
                match expr {
                    Some(e) => format!("return {};", e.to_glsl()),
                    None => "return;".to_string(),
                }
            }
            JumpStatement::Discard => "discard;".to_string(),
        }
    }
}

impl ToGlsl for Preprocessor {
    fn to_glsl(&self) -> String {
        match self {
            Preprocessor::Define(d) => d.to_glsl(),
            Preprocessor::Else => "#else".to_string(),
            Preprocessor::ElIf(e) => e.to_glsl(),
            Preprocessor::EndIf => "#endif".to_string(),
            Preprocessor::Error(e) => e.to_glsl(),
            Preprocessor::If(i) => i.to_glsl(),
            Preprocessor::IfDef(i) => i.to_glsl(),
            Preprocessor::IfNDef(i) => i.to_glsl(),
            Preprocessor::Include(i) => i.to_glsl(),
            Preprocessor::Line(l) => l.to_glsl(),
            Preprocessor::Pragma(p) => p.to_glsl(),
            Preprocessor::Undef(u) => u.to_glsl(),
            Preprocessor::Version(v) => v.to_glsl(),
            Preprocessor::Extension(e) => e.to_glsl(),
        }
    }
}

impl ToGlsl for PreprocessorDefine {
    fn to_glsl(&self) -> String {
        match self {
            PreprocessorDefine::ObjectLike { ident, value } => {
                format!("#define {} {}", ident.to_glsl(), value)
            }
            PreprocessorDefine::FunctionLike { ident, args, value } => {
                let args_str = join_glsl(&args, ", ");
                format!("#define {}({}) {}", ident.to_glsl(), args_str, value)
            }
        }
    }
}

impl ToGlsl for PreprocessorIf {
    fn to_glsl(&self) -> String {
        format!("#if {}", self.condition)
    }
}

impl ToGlsl for PreprocessorElIf {
    fn to_glsl(&self) -> String {
        format!("#elif {}", self.condition)
    }
}

impl ToGlsl for PreprocessorIfDef {
    fn to_glsl(&self) -> String {
        format!("#ifdef {}", self.ident.to_glsl())
    }
}

impl ToGlsl for PreprocessorIfNDef {
    fn to_glsl(&self) -> String {
        format!("#ifndef {}", self.ident.to_glsl())
    }
}

impl ToGlsl for PreprocessorUndef {
    fn to_glsl(&self) -> String {
        format!("#undef {}", self.name.to_glsl())
    }
}

impl ToGlsl for PreprocessorVersion {
    fn to_glsl(&self) -> String {
        let profile_str = match &self.profile {
            Some(PreprocessorVersionProfile::Core) => " core",
            Some(PreprocessorVersionProfile::Compatibility) => " compatibility",
            Some(PreprocessorVersionProfile::ES) => " es",
            None => "",
        };
        format!("#version {}{}", self.version, profile_str)
    }
}

impl ToGlsl for PreprocessorExtension {
    fn to_glsl(&self) -> String {
        let name_str = match &self.name {
            PreprocessorExtensionName::All => "all",
            PreprocessorExtensionName::Specific(s) => s,
        };
        let behavior_str = match &self.behavior {
            Some(PreprocessorExtensionBehavior::Require) => " : require",
            Some(PreprocessorExtensionBehavior::Enable) => " : enable",
            Some(PreprocessorExtensionBehavior::Warn) => " : warn",
            Some(PreprocessorExtensionBehavior::Disable) => " : disable",
            None => "",
        };
        format!("#extension {}{}", name_str, behavior_str)
    }
}

impl ToGlsl for PreprocessorInclude {
    fn to_glsl(&self) -> String {
        // includes are not printed
        "".to_string()
    }
}

impl ToGlsl for PreprocessorError {
    fn to_glsl(&self) -> String {
        format!("#error {}", self.message)
    }
}

impl ToGlsl for PreprocessorPragma {
    fn to_glsl(&self) -> String {
        format!("#pragma {}", self.command)
    }
}

impl ToGlsl for PreprocessorLine {
    fn to_glsl(&self) -> String {
        match self.source_string_number {
            Some(src) => format!("#line {} {}", self.line, src),
            None => format!("#line {}", self.line),
        }
    }
}
