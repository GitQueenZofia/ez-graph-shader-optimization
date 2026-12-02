#![recursion_limit = "512"]

pub mod lexer;
pub mod token;
pub mod parser;
pub mod to_glsl;
pub mod language;
pub mod rules;
pub mod loop_unroll;
pub mod optimize;
pub mod cse;
pub mod sets;
pub mod analysis;
pub mod cost;
pub mod add_to_rec;
pub mod from_egraph;
pub mod glsl_helpers;
pub mod type_inference;
pub mod logger;
pub mod report;
#[cfg(test)]
pub(crate) mod test_support;

pub use lexer::*;
pub use token::*;
pub use parser::*;
pub use to_glsl::*;
pub use language::*;
pub use rules::*;
pub use loop_unroll::*;
pub use optimize::*;
pub use sets::*;
pub use analysis::*;
pub use cost::*;
pub use add_to_rec::*;
pub use from_egraph::*;
pub use glsl_helpers::*;
// `language` and `analysis` both define a `Constant`; `crate::Constant` is the one from `analysis`
pub use analysis::Constant;
