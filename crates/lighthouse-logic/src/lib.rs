//! The rules of a project read as logic. A cel check is a violation
//! predicate over one selected subject; the fragment of CEL that is a union of
//! conjunctive queries with comparisons is translated into [`Ucq`].

mod decidability;
mod ir;
mod translate;

pub use decidability::{Classified, Decidability, decidability};
pub use ir::{Atom, Cmp, Const, Cq, Op, Operand, Path, Root, Ucq};
pub use translate::{Construct, Reject, translate};
