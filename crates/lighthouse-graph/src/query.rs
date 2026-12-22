use std::{
    any::{Any, TypeId, type_name},
    fmt::Debug,
    marker::PhantomData,
    sync::Arc,
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    Error, Graph,
    node::{Digest, Locked, NodeId},
};

/// What a key is: encoded to identify a node, decoded to run its query.
pub trait Key: Serialize + DeserializeOwned + Debug + 'static {}
impl<T: Serialize + DeserializeOwned + Debug + 'static> Key for T {}

/// What a value is: encoded to be hashed and stored.
pub trait Value: Serialize + DeserializeOwned + Send + Sync + 'static {}
impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Value for T {}

/// A kind of node, with its types erased so the graph can run and decode it
/// from a name read off the disk.
pub(crate) trait Kind: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_input(&self) -> bool;
    fn persisted(&self) -> bool;
    /// A query whose value is never stored.
    fn transient(&self) -> bool {
        false
    }
    /// How many of the first dependencies of a query decide whether it is
    /// current: the rest are not looked at.
    fn deciding(&self) -> Option<usize> {
        None
    }
    /// Whether running the query for the key starts a program, which verify
    /// mode does not repeat.
    fn starts_program(&self, _graph: &Graph, _key: &[u8]) -> bool {
        false
    }
    fn execute(&self, graph: &Graph, key: &[u8]) -> Result<Output, Error>;
    fn decode(&self, blob: &[u8]) -> Option<Arc<dyn Any + Send + Sync>>;
    fn describe(&self, key: &[u8]) -> String;
    /// What the name stands for: input or query, and the key and value types.
    fn signature(&self) -> Signature;
}

/// What a kind name stands for. A name is global to a graph: it identifies
/// the nodes of the kind in the store, so two kinds of one name must agree.
pub(crate) struct Signature {
    input: bool,
    key: TypeId,
    value: TypeId,
    text: String,
}

impl Signature {
    fn of<K: Key, V: Value>(input: bool, name: &str) -> Self {
        Self {
            input,
            key: TypeId::of::<K>(),
            value: TypeId::of::<V>(),
            text: format!(
                "{} {name}<{}, {}>",
                if input { "input" } else { "query" },
                type_name::<K>(),
                type_name::<V>()
            ),
        }
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        (self.input, self.key, self.value) == (other.input, other.key, other.value)
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// A value as computed: itself, and the bytes it hashes and is stored as.
pub(crate) struct Output {
    pub value: Arc<dyn Any + Send + Sync>,
    pub blob: Arc<[u8]>,
}

impl Output {
    pub(crate) fn new<V: Value>(value: V) -> Result<Self, Error> {
        let blob = encode(&value)?.into();
        Ok(Self {
            value: Arc::new(value),
            blob,
        })
    }
}

/// A value set from outside, such as the content of a file. Declare it as a
/// `static`.
pub struct Input<K, V> {
    name: &'static str,
    persisted: bool,
    types: PhantomData<fn(K) -> V>,
}

impl<K, V> Input<K, V> {
    /// An input kind named `name`, which identifies its nodes in the store.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            persisted: false,
            types: PhantomData,
        }
    }

    /// Keeps the last value set in the store: it is readable after a reopen
    /// until it is set again. An input that is not persisted reads as unset
    /// in a process that did not set it.
    pub const fn persisted(self) -> Self {
        Self {
            persisted: true,
            ..self
        }
    }
}

impl<K: Key, V: Value> Input<K, V> {
    /// The name the kind goes by in the graph.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// The values a persisted input had before its current one, newest first:
    /// at most [`RETAINED`](crate::RETAINED) of them, the store's as well. A
    /// value stays until it is set again or older ones push it out.
    ///
    /// # Errors
    ///
    /// The store could not be read.
    pub fn retained(&'static self, graph: &Graph, key: &K) -> Result<Vec<Arc<V>>, Error> {
        graph.earlier(self, key)
    }
}

impl<K: Key, V: Value> Kind for Input<K, V> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn is_input(&self) -> bool {
        true
    }

    fn persisted(&self) -> bool {
        self.persisted
    }

    fn execute(&self, _: &Graph, key: &[u8]) -> Result<Output, Error> {
        Err(Error::Encode(format!(
            "{} is an input: it is set, not run",
            describe::<K>(self.name, key)
        )))
    }

    fn decode(&self, blob: &[u8]) -> Option<Arc<dyn Any + Send + Sync>> {
        decode_value::<V>(blob)
    }

    fn describe(&self, key: &[u8]) -> String {
        describe::<K>(self.name, key)
    }

    fn signature(&self) -> Signature {
        Signature::of::<K, V>(true, self.name)
    }
}

/// A value derived by a pure function of its key and of what it reads
/// through the [`Graph`]. Declare it as a `static`. A cycle among queries is
/// reported as [`Error::Cycle`], so a query passes the errors of what it
/// reads up with `?`.
pub struct Query<K, V> {
    name: &'static str,
    run: fn(&Graph, &K) -> Result<V, Error>,
    transient: bool,
    deciding: Option<usize>,
    starts_program: Option<fn(&Graph, &K) -> bool>,
}

impl<K, V> Query<K, V> {
    /// A query kind named `name` that computes a value with `run`.
    pub const fn new(name: &'static str, run: fn(&Graph, &K) -> Result<V, Error>) -> Self {
        Self {
            name,
            run,
            transient: false,
            deciding: None,
            starts_program: None,
        }
    }

    /// Makes the first `deps` dependencies of the query, in the order it reads
    /// them, the whole of what decides that its value is current: when they
    /// have not moved, the rest are not validated. A query declares this when
    /// what it reads first states what the rest are in (a digest of the state
    /// of the inputs), and the rest only say it again; they stay recorded, so
    /// that what reads them is known to be in use.
    pub const fn decided_by(self, deps: usize) -> Self {
        Self {
            deciding: Some(deps),
            ..self
        }
    }

    /// Declares which keys run a program when computed, which a check that
    /// starts the programs of a run starts once: verify mode does not run
    /// those again.
    pub const fn starting_program(self, when: fn(&Graph, &K) -> bool) -> Self {
        Self {
            starts_program: Some(when),
            ..self
        }
    }

    /// Keeps the value in memory only: it is never written to the store, so a
    /// process that needs it computes it again. Its digest and what it read are
    /// kept, and its digest is recorded for what reads it, as for any query.
    pub const fn transient(self) -> Self {
        Self {
            transient: true,
            ..self
        }
    }
}

impl<K: Key, V: Value> Query<K, V> {
    /// The name the kind goes by in the graph.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// The digest of the value for a key, validated like a pull but without
    /// loading the value: what a key built from the graph is made of.
    /// Recorded as read, so the reader runs again when the digest moves.
    pub fn digest(&'static self, graph: &Graph, key: &K) -> Result<Digest, Error> {
        graph.hash_of(self, key)
    }

    /// Whether the query has a value for the key that is not due to be written
    /// again: the store's mark of it is not older than half the commits the
    /// graph retains, the age at which a node found green is written again.
    /// A node that is only ever validated through the first dependencies that
    /// decide it (see [`Query::decided_by`]) keeps the rest from being used;
    /// asking first lets a caller have them validated now and then.
    ///
    /// # Errors
    ///
    /// The store could not be read.
    pub fn is_fresh(&'static self, graph: &Graph, key: &K) -> Result<bool, Error> {
        let registered = graph.shared.register(self)?;
        let id = NodeId {
            kind: registered.name,
            key: encode(key)?.into(),
        };
        let slot = graph.shared.slot(&id);
        let mut node = slot.node.locked();
        graph.shared.load(&mut node, &id)?;
        let fresh = node.stored_verified_at >= graph.shared.horizon(graph.shared.retain / 2);
        Ok(node.present && (node.value.is_some() || node.on_disk) && fresh)
    }

    /// Makes the query known to `graph` before anything pulls it, so that a
    /// node stored as having read it can be validated by name.
    pub fn register(&'static self, graph: &Graph) -> Result<(), Error> {
        graph.shared.register(self).map(|_| ())
    }
}

impl<K: Key, V: Value> Kind for Query<K, V> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn is_input(&self) -> bool {
        false
    }

    fn persisted(&self) -> bool {
        false
    }

    fn transient(&self) -> bool {
        self.transient
    }

    fn deciding(&self) -> Option<usize> {
        self.deciding
    }

    fn starts_program(&self, graph: &Graph, key: &[u8]) -> bool {
        let key: Option<K> = decode(key).ok();
        self.starts_program
            .zip(key)
            .is_some_and(|(when, key)| when(graph, &key))
    }

    fn execute(&self, graph: &Graph, key: &[u8]) -> Result<Output, Error> {
        let key: K = decode(key)?;
        Output::new((self.run)(graph, &key)?)
    }

    fn decode(&self, blob: &[u8]) -> Option<Arc<dyn Any + Send + Sync>> {
        decode_value::<V>(blob)
    }

    fn describe(&self, key: &[u8]) -> String {
        describe::<K>(self.name, key)
    }

    fn signature(&self) -> Signature {
        Signature::of::<K, V>(false, self.name)
    }
}

pub(crate) fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
    postcard::to_stdvec(value).map_err(|err| Error::Encode(err.to_string()))
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    postcard::from_bytes(bytes).map_err(|err| Error::Encode(err.to_string()))
}

/// The digest a node of this value has: what a stored value says of itself.
///
/// # Errors
///
/// The value cannot be encoded.
pub fn digest<V: Value>(value: &V) -> Result<Digest, Error> {
    Ok(digest_bytes(&encode(value)?))
}

pub(crate) fn digest_bytes(blob: &[u8]) -> Digest {
    blake3::hash(blob).into()
}

fn decode_value<V: Value>(blob: &[u8]) -> Option<Arc<dyn Any + Send + Sync>> {
    let value: V = postcard::from_bytes(blob).ok()?;
    Some(Arc::new(value))
}

fn describe<K: Key>(name: &str, key: &[u8]) -> String {
    match postcard::from_bytes::<K>(key) {
        Ok(key) => format!("{name}({key:?})"),
        Err(_) => format!("{name}(?)"),
    }
}
