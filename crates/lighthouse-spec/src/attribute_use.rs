//! What a rule reads of attributes: found from the fields its expressions
//! read of nodes, once its catalog is sealed.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::ucm::Capability;
use serde_json::Value;

use crate::{AttributeSubject, FieldRead};

/// The attributes one rule reads. Empty for a rule that reads none,
/// which then means and is revised exactly as before attributes existed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttributeUse {
    /// The fields the rule's expressions read of nodes.
    pub(crate) reads: Vec<FieldRead>,
    /// The part of `reads` that its check makes, and the part its fix makes: a
    /// field read by both is in both.
    pub(crate) check_reads: Vec<FieldRead>,
    pub(crate) fix_reads: Vec<FieldRead>,
    /// The attributes of the file its command lines name, in the form
    /// `{{ request.file.<name> }}`; each is among `reads` too.
    pub(crate) holes: Vec<String>,
    /// The kind of node the rule selects, when it is one an attribute can
    /// be a field of.
    pub(crate) select: Option<AttributeSubject>,
    /// The kind of node the rule selects, whichever it is.
    pub(crate) node: Option<AttributeSubject>,
    /// The attributes the expressions read, with what a reader needs to inject
    /// each.
    pub(crate) refs: Vec<AttributeRef>,
    /// Those and the ones they read in their turn, through any block.
    pub(crate) closure: Vec<String>,
    /// The same as each language's blocks read them, by language (`""`: the
    /// attributes' own blocks).
    pub(crate) closures: BTreeMap<String, Vec<String>>,
    pub(crate) meaning: Option<Value>,
    pub(crate) revision: Option<Value>,
    /// How the attributes compute in each language: the blocks that compute
    /// them there, by language (`""`: the attributes' own blocks).
    pub(crate) revisions: BTreeMap<String, Value>,
    /// The natives the reads name, directly or through the attributes they
    /// read, as `<subject>.<field>` with the version of each.
    pub(crate) natives: Vec<(String, u32)>,
    /// What a provider must be able to do for the natives its check reads to
    /// exist, and for those its fix reads.
    pub(crate) capabilities: Vec<Capability>,
    pub(crate) fix_capabilities: Vec<Capability>,
    /// The two of them for the provider of each language, `""` for those the
    /// attributes have no block of their own for; empty when none is read.
    pub(crate) needed_in: BTreeMap<String, (Vec<Capability>, Vec<Capability>)>,
    /// What each block that judges a language on its own reads (`""`: the
    /// rule's own), settled alike; empty when the rule has only its own.
    /// This value, the union, is what the rule means.
    pub(crate) blocks: BTreeMap<String, AttributeUse>,
}

/// One attribute a rule reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeRef {
    pub id: String,
    pub field: String,
    pub subject: AttributeSubject,
}

impl AttributeUse {
    /// What the block that judges the files of `language` reads: the one the
    /// language gives, else the rule's own.
    pub fn in_block(&self, language: &str) -> &Self {
        self.blocks
            .get(language)
            .or_else(|| self.blocks.get(""))
            .unwrap_or(self)
    }

    /// The attributes read directly, with their fields and subjects.
    pub fn refs(&self) -> &[AttributeRef] {
        &self.refs
    }

    /// The attributes of the file the command lines of the block name.
    pub fn holes(&self) -> &[String] {
        &self.holes
    }

    /// The attributes read directly or through others, by id.
    pub fn closure(&self) -> &[String] {
        &self.closure
    }

    /// The attributes read directly or through others by the blocks that
    /// compute them in `language`.
    pub fn closure_in(&self, language: &str) -> &[String] {
        self.closures
            .get(language)
            .or_else(|| self.closures.get(""))
            .map_or(&[], Vec::as_slice)
    }

    /// The fields of the attributes read directly: what the expressions of the
    /// rule read that is no field of the model.
    pub fn fields(&self) -> BTreeSet<String> {
        self.refs.iter().map(|r| r.field.clone()).collect()
    }

    /// What the attributes mean, none when there are none.
    pub fn meaning(&self) -> Option<&Value> {
        self.meaning.as_ref()
    }

    /// The natives read, with their versions.
    pub(crate) fn natives(&self) -> &[(String, u32)] {
        &self.natives
    }

    /// What a provider must be able to do for the natives read to exist.
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    /// [`Self::capabilities`] of the provider of `language`: only the blocks
    /// that compute the attributes there ask.
    pub fn capabilities_in(&self, language: &str) -> &[Capability] {
        self.needs(language)
            .map_or(&self.capabilities, |(check, _)| check)
    }

    /// [`Self::fix_capabilities`] of the provider of `language`.
    pub fn fix_capabilities_in(&self, language: &str) -> &[Capability] {
        self.needs(language)
            .map_or(&self.fix_capabilities, |(_, fix)| fix)
    }

    fn needs(&self, language: &str) -> Option<&(Vec<Capability>, Vec<Capability>)> {
        self.needed_in
            .get(language)
            .or_else(|| self.needed_in.get(""))
    }

    /// What a provider must be able to do for the natives the fix reads to
    /// exist.
    pub fn fix_capabilities(&self) -> &[Capability] {
        &self.fix_capabilities
    }

    /// How the attributes compute in every language, none when there are none.
    pub fn revision(&self) -> Option<&Value> {
        self.revision.as_ref()
    }

    /// How the attributes compute in `language`: only the blocks that compute
    /// them there; none when there are none.
    pub fn revision_in(&self, language: &str) -> Option<&Value> {
        self.revisions
            .get(language)
            .or_else(|| self.revisions.get(""))
    }
}
