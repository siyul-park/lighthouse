//! The `style_mix` of a test: whether its file holds tests of both case
//! styles at its level.

use lighthouse_model::ucm::Symbol;

use super::Builder;

impl Builder<'_> {
    /// Whether a test of the other case style (table or scenario) sits at the
    /// same level in the file of `symbol`, that is, has the same owner (the
    /// test class of Python, none for a test a file declares); false for a
    /// symbol that is no test. The `nesting` of a case is not a level: a
    /// provider that declares the tests of a file only gives the depth of the
    /// sub-tests inside it, which a table with sub-tests does not share with a
    /// plain test.
    pub(super) fn style_mix(&self, symbol: &Symbol) -> bool {
        let Some(case) = self.project.test(&symbol.id) else {
            return false;
        };
        self.project
            .symbols_in(&symbol.file)
            .filter(|other| other.owner == symbol.owner)
            .filter_map(|other| self.project.test(&other.id))
            .any(|other| other.style != case.style)
    }
}
