// e-graphs and `define_language!`
use egg::*;
// floats that can be compared and hashed
use ordered_float::NotNan;

pub type EGraph = egg::EGraph<Math, ()>;
pub type Rewrite = egg::Rewrite<Math, ()>;

pub type FloatConstant = NotNan<f32>;
pub type Constant = NotNan<f64>;

define_language! {
    pub enum Math {
        // Expr
        IntConstant(i32),
        UIntConstant(u32),
        FloatConstant(FloatConstant),
        BoolConstant(bool),
        Identifier(String),
        "identifier_none" = NoIdentifier,

        "vec2" = Vec2(Vec<Id>),
        "vec3" = Vec3(Vec<Id>),
        "vec4" = Vec4(Vec<Id>),

        // binary 
        "+" = Add([Id; 2]),
        "-" = Sub([Id; 2]),
        "*" = Mult([Id; 2]),
        "/" = Div([Id; 2]),
        "%" = Mod([Id; 2]),
        "<<" = LShift([Id; 2]),
        ">>" = RShift([Id; 2]),
        "<" = LT([Id; 2]),
        ">" = GT([Id; 2]),
        "<=" = LTE([Id; 2]),
        ">=" = GTE([Id; 2]),
        "==" = Equal([Id; 2]),
        "!=" = NonEqual([Id; 2]),
        "||" = Or([Id; 2]),
        "^^" = Xor([Id; 2]),
        "&&" = And([Id; 2]),
        "|" = BitOr([Id; 2]),
        "^" = BitXor([Id; 2]),
        "&" = BitAnd([Id; 2]),

        // unary
        "inc" = Inc([Id; 1]),
        "dec" = Dec([Id; 1]),
        "+" = Plus([Id; 1]),
        "-" = Minus([Id; 1]), 
        "!" = Not([Id; 1]),
        "~" = Complement([Id; 1]),
        
        // postfix
        "postinc" = PostInc([Id; 1]),
        "postdec" = PostDec([Id; 1]),

        // ternary
        "ternary" = Ternary([Id; 3]),

        // assignments
        "=" = AssignEqual([Id; 2]),
        "*=" = AssignMult([Id; 2]),
        "/=" = AssignDiv([Id; 2]),
        "%=" = AssignMod([Id; 2]),
        "+=" = AssignAdd([Id; 2]),
        "-=" = AssignSub([Id; 2]),
        "<<=" = AssignLShift([Id; 2]),
        ">>=" = AssignRShift([Id; 2]),
        "&=" = AssignAnd([Id; 2]),
        "^=" = AssignXor([Id; 2]),
        "|=" = AssignOr([Id; 2]),

        // indexing and field access
        "index" = Index([Id; 2]),
        "unsized" = Unsized([Id; 1]),
        "." = Field([Id; 2]),

        // function call
        "call" = FunCall(Vec<Id>), 

        // comma
        "," = Comma([Id; 2]),

        "expr_none" = NoExpr,

        TypeName(String),
        "typename_none" = NoTypeName,

        "type_specifier_non_array" = TypeSpecifierNonArray([Id; 1]),
        TypeSpecifierNonArrayOther(String),

        "type_specifier" = TypeSpecifier([Id; 2]),

        // 1 -> Option<TypeName>,
        // 2+ -> NonEmpty<StructFieldSpecifier>,
        "struct_specifier" = StructSpecifier(Vec<Id>),

        // 1 -> Option<TypeQualifier>,
        // 2 -> TypeSpecifier
        // 3+ -> NonEmpty<ArrayedIdentifier>,
        "struct_field_specifier" = StructFieldSpecifier(Vec<Id>),

        // 1 -> Identifier
        // 2 -> Option<ArraySpecifier>
        "arrayed_identifier" = ArrayedIdentifier([Id; 2]),
        "arrayed_identifier_none" = NoArrayedIdentifier,

        // NonEmpty<TypeQualifierSpec>
        "type_qualifier" = TypeQualifier(Vec<Id>),
        "type_qualifier_spec" = TypeQualifierSpec([Id; 1]),
        "type_qualifier_none" = NoTypeQualifier,
    
        // qualifiers
        StorageQualifier(String),
        PrecisionQualifier(String),
        InterpolationQualifier(String),
        InvariantQualifier(String),
        PreciseQualifier(String),
        "layout_qualifier" = Layout(Vec<Id>),
        "layout_qualifier_spec" = LayoutQualifierSpec([Id; 1]),
        SharedQualifier(String),
        // 1 -> Identifier
        // 2 -> Option<Expr>
        "layout_qualifier_spec_identifier" = LayoutQualifierSpecIdentifier([Id; 2]),

        // 1 -> Option<TypeQualifier>
        // 2 -> TypeSpecifier
        "fully_specified_type" = FullySpecifiedType([Id; 2]),

        "array_specifier" = ArraySpecifier(Vec<Id>),
        "array_specifier_none" = NoArraySpecifier,
        "array_specifier_unsized" = ArraySpecifierUnsized,
        "array_specifier_explicitly_sized" = ArraySpecifierExplicitlySized([Id; 1]),


        "declaration" = Declaration([Id; 1]),

        // 1 -> FullySpecifiedType
        // 2 -> Identifier
        // 3+ -> Vec<FunctionParameterDeclaration>,
        "function_prototype" = FunctionPrototype(Vec<Id>),
        "function_parameter_declaration" = FunctionParameterDeclaration([Id; 1]),
        "function_parameter_declaration_named" = FunctionParameterDeclarationNamed([Id; 2]),
        "function_parameter_declaration_unnamed" = FunctionParameterDeclarationUnnamed([Id; 2]),
        "function_parameter_declarator" = FunctionParameterDeclarator([Id; 2]),

        // 1 -> SingleDeclaration
        // 2+ -> Vec<SingleDeclarationNoType>
        "init_declarator_list" = InitDeclaratorList(Vec<Id>),
        "single_declaration" = SingleDeclaration([Id; 4]),
        "single_declaration_no_type" = SingleDeclarationNoType([Id; 2]),
        "initializer" = Initializer([Id; 1]),
        "initializer_none" = NoInitializer,
        "initializer_simple" = InitializerSimple([Id; 1]),
        "initializer_list" = InitializerList(Vec<Id>),

        "precision" = Precision([Id; 2]),

        // 1 -> TypeQualifier
        // 2 -> Identifier
        // 3 -> Option<ArrayedIdentifier>
        // 4+ -> Vec<StructFieldSpecifier>
        "block" = Block(Vec<Id>),

        // 1 -> TypeQualifier
        // 2 -> Vec<Identifier>
        "global" = Global(Vec<Id>),

        "translation_unit" = TranslationUnit(Vec<Id>),
        "external_declaration" = ExternalDeclaration([Id; 1]),
        "preprocessor" = Preprocessor([Id; 1]),
        "version" = Version([Id; 2]),
        "define" = Define([Id; 1]),

        "function_definition" = FunctionDefinition([Id; 2]),

        "statement" = Statement([Id; 1]),
        "no_statement" = NoStatement,
        "compound_statement" = CompoundStatement(Vec<Id>),
        "simple_statement" = SimpleStatement([Id; 1]),
        "statement_list" = StatementList(Vec<Id>),

        "selection_statement" = SelectionStatement([Id; 2]),
        "selection_rest_statement" = SelectionRestStatement([Id; 1]),
        "selection_rest_statement_else" = SelectionRestStatementElse([Id; 2]),

        "switch_statement" = SwitchStatement([Id; 2]),
        "switch_body" = SwitchBody(Vec<Id>),
        "switch_head" = SwitchHead([Id; 1]),
        "case_label" = CaseLabel([Id; 1]),
        "case_label_default" = CaseLabelDefault,

        "iteration_statement" = IterationStatement([Id; 1]),
        "iteration_statement_while" = IterationStatementWhile([Id; 2]),
        "iteration_statement_do_while" = IterationStatementDoWhile([Id; 2]),
        "iteration_statement_for" = IterationStatementFor([Id; 3]),
        "unrolled_iteration_statement_for" = UnrolledIterationStatementFor([Id; 3]),

        "for_init_statement" = ForInitStatement([Id; 1]),
        "for_rest_statement" = ForRestStatement([Id; 2]),

        "condition" = Condition([Id; 1]),
        "condition_none" = NoCondition,
        "condition_assignment" = ConditionAssignment([Id; 3]),

        "jump_statement" = JumpStatement([Id; 1]),
        "continue" = Continue,
        "break" = Break,
        "return" = Return([Id; 1]),
        "discard" = Discard,

        "profile_core" = ProfileCore,
        "profile_compatibility" = ProfileCompatibility,
        "profile_es" = ProfileEs,
        "profile_none" = ProfileNone,

                "define_object_like" = DefineObjectLike([Id; 2]),
        "define_function_like" = DefineFunctionLike([Id; 3]),
        DefineValue(String),
        "define_args" = DefineArgs(Vec<Id>),
        }
}

impl Math {
    pub fn is_expr(&self) -> bool {
        matches!(
            self,
            Math::FloatConstant(_) |
                Math::IntConstant(_) |
                Math::UIntConstant(_) |
                Math::BoolConstant(_) |
                Math::Identifier(_) |
                Math::Vec2(_) |
                Math::Vec3(_) |
                Math::Vec4(_) |
                Math::Add(_) |
                Math::Sub(_) |
                Math::Mult(_) |
                Math::Div(_) |
                Math::Mod(_) |
                Math::LT(_) |
                Math::GT(_) |
                Math::LTE(_) |
                Math::GTE(_) |
                Math::Equal(_) |
                Math::NonEqual(_) |
                Math::Or(_) |
                Math::Xor(_) |
                Math::And(_) |
                Math::BitOr(_) |
                Math::BitXor(_) |
                Math::BitAnd(_) |
                Math::LShift(_) |
                Math::RShift(_) |
                Math::Inc(_) |
                Math::Dec(_) |
                Math::Plus(_) |
                Math::Minus(_) |
                Math::Not(_) |
                Math::Complement(_) |
                Math::PostInc(_) |
                Math::PostDec(_) |
                Math::Ternary(_) |
                Math::FunCall(_) |
                Math::Field(_) |
                Math::Index(_)
        )
    }

    pub fn is_worth_cse(&self) -> bool {
        match self {
            | Math::FloatConstant(_)
            | Math::IntConstant(_)
            | Math::UIntConstant(_)
            | Math::BoolConstant(_)
            | Math::Identifier(_)
            | Math::NoIdentifier => false,

            _ => true,
        }
    }
}
