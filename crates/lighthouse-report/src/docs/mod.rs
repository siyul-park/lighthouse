//! The generated documentation of the rules: a page per pack, the entry
//! of one rule, and the reference of the fix operations.

mod functions;
mod operations;
mod pack;
mod rule;

pub use functions::{FunctionDoc, cel_functions_markdown};
pub use operations::{OPERATIONS, Operation, Param, fix_operations_markdown};
pub use rule::{DOCS_DIR, Density, help_path, pages, rule_markdown};
