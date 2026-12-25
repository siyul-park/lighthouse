//! The `object` of a fix: the node its finding is about, found again from the
//! finding, with the same value and the same attributes as the check that made
//! the finding read. A finding that cannot be traced to its node is an error.

use lighthouse_model::{
    Diagnostic,
    ucm::{CodeModel, SymbolId},
};
use lighthouse_spec::SubjectKind;

use crate::{
    attribute::{self, Values},
    base,
    builder::{Builder, subject_value},
    eval::{Var, cel_var},
    modules,
    native::subject_of,
};

/// What the node of a finding is looked up with.
pub(super) struct Lookup<'a, 'b> {
    pub(crate) object: Object,
    pub(crate) finding: &'a Diagnostic,
    pub(crate) project: &'a dyn CodeModel,
    pub(crate) builder: &'a Builder<'b>,
    pub(crate) text: &'a str,
    /// The file of the finding as the check read it, with its attributes.
    pub(crate) file: Option<&'a Var>,
    pub(crate) attributes: &'a Values,
}

/// The kind of node a fix reads as `object`: the subjects of a check whose
/// node is found again from its finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Object {
    File,
    /// A symbol of the kind: `symbol`, `function` or `test`.
    Symbol(SubjectKind),
    Comment,
    Event,
    Module,
    Reference,
}

impl Object {
    /// The node a fix of a check that selects `select` (with its own identity
    /// when `identity`) reads as `object`, or why it cannot: a directive and a
    /// rule document are not found again from a finding, and a module or a
    /// reference whose check names its own identity is not found by it.
    pub(super) fn of(select: Option<SubjectKind>, identity: bool) -> Result<Self, String> {
        let select = select.ok_or("its check selects no subject to read as `object`")?;
        Ok(match select {
            SubjectKind::File => Self::File,
            SubjectKind::Symbol | SubjectKind::Function | SubjectKind::Test => Self::Symbol(select),
            SubjectKind::Comment => Self::Comment,
            SubjectKind::Event => Self::Event,
            SubjectKind::Module | SubjectKind::Reference if identity => {
                return Err(format!(
                    "reading `object` of a {} whose check sets an `identity` is not supported yet",
                    select.name()
                ));
            }
            SubjectKind::Module => Self::Module,
            SubjectKind::Reference => Self::Reference,
            SubjectKind::Directive | SubjectKind::Project | SubjectKind::Rule => {
                return Err(format!(
                    "reading `object` of a {} is not supported yet",
                    select.name()
                ));
            }
        })
    }
}

impl Lookup<'_, '_> {
    /// The value of the node, or why there is none.
    pub(super) fn object(&self) -> Result<Var, String> {
        match self.object {
            Object::File => self
                .file
                .map(|file| file.clone_as_boxed())
                .ok_or_else(|| "the file of the finding is not in the project".to_owned()),
            Object::Symbol(kind) => self.symbol(kind),
            Object::Comment => self.comment(),
            Object::Event => self.event(),
            Object::Module => self.module(),
            Object::Reference => self.reference(),
        }
    }

    fn symbol(&self, kind: SubjectKind) -> Result<Var, String> {
        let text = self
            .finding
            .symbol
            .as_deref()
            .ok_or("the finding names no symbol")?;
        let id = SymbolId::parse(text).ok_or_else(|| format!("`{text}` is no symbol id"))?;
        let symbol = self
            .project
            .symbol(&id)
            .ok_or_else(|| format!("`{text}` is no symbol of the project"))?;
        let value = subject_value(self.builder, kind, symbol)
            .ok_or_else(|| format!("`{text}` is not a {kind}"))?;
        Ok(attribute::node(value, self.attributes, symbol.id.as_str()))
    }

    fn comment(&self) -> Result<Var, String> {
        let comment = self
            .project
            .comments_in(&self.finding.file)
            .find(|c| c.span == self.finding.span)
            .ok_or("no comment is at the place of the finding")?;
        Ok(cel_var(&self.builder.comment(comment, self.text)))
    }

    fn event(&self) -> Result<Var, String> {
        let text = self
            .finding
            .symbol
            .as_deref()
            .ok_or("the finding names no function")?;
        let function = SymbolId::parse(text)
            .and_then(|id| self.project.symbol(&id))
            .ok_or_else(|| format!("`{text}` is no symbol of the project"))?;
        let mut at = self
            .builder
            .event_fields(function)
            .into_iter()
            .filter(|event| event.span == self.finding.span);
        match (at.next(), at.next()) {
            (Some(event), None) => Ok(event.native),
            (None, _) => Err("no event is at the place of the finding".to_owned()),
            _ => Err("several events are at the place of the finding".to_owned()),
        }
    }

    fn module(&self) -> Result<Var, String> {
        let declared = modules::index(self.project);
        let mut found = self.project.modules().filter(|module| {
            declared.get(module.path.as_str()).is_some_and(|d| {
                d.anchor.file == self.finding.file
                    && self.key().is_none_or(|key| key == module.path)
            })
        });
        match (found.next(), found.next()) {
            (Some(module), None) => {
                let declared = declared
                    .get(module.path.as_str())
                    .ok_or("the module is not declared")?;
                Ok(cel_var(&self.builder.module(module, declared)))
            }
            (None, _) => Err("no module is anchored at the file of the finding".to_owned()),
            _ => Err("several modules are anchored at the file of the finding".to_owned()),
        }
    }

    /// The key a check keeps in the subject of its findings: after the file,
    /// when the check did not set an identity of its own.
    fn key(&self) -> Option<&str> {
        let subject = self.finding.subject.as_deref()?;
        let (file, key) = subject_of(subject)?;
        (file == self.finding.file.to_string_lossy()).then_some(key)
    }

    fn reference(&self) -> Result<Var, String> {
        let key = self
            .key()
            .ok_or("a reference is found again only by the default identity of its check")?;
        let file = &self.finding.file;
        let references: Vec<_> = self.project.references_in(file).collect();
        let ids = base::reference_ids(file, references.iter().copied());
        match ids.iter().position(|id| id == key) {
            Some(at) => Ok(cel_var(&self.builder.reference(references[at], file, key))),
            None => Err(format!("no reference is `{key}`")),
        }
    }
}
