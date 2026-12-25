//! The models of a project: the ones its rules are bound to, and what is
//! done with them: grading a check against labels, training a model on them,
//! making a missing model again and attaching one to a rule.

mod attach;
mod bound;
mod eval;
mod examples;
mod labelling;
mod rebuild;
mod train;

pub use attach::{Attachment, Detachment, attach, detach};
pub use bound::{Binding, BoundModel, bound_models, remote_bound};
pub(crate) use bound::{attached, bound_ids};
pub use eval::{EvalRequest, eval};
pub use labelling::{Labelling, Repo};
pub use lighthouse_ml::eval::{EvalReport, Side};
pub use lighthouse_ml::metrics::Rate;
pub use lighthouse_ml::train::Trained;
pub use rebuild::{RebuildRequest, Rebuilt, rebuild};
pub use train::{TrainRequest, train};
