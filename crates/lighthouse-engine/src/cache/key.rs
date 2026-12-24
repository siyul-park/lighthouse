use std::cell::RefCell;

use lighthouse_protocol::hash::Hasher;
use serde::Serialize;

use super::Error;

pub use lighthouse_graph::Digest;

/// The hash of the JSON of `value`.
pub(crate) fn digest_of<T: Serialize + ?Sized>(value: &T) -> Result<Digest, Error> {
    let mut hasher = Hasher::new();
    feed(&mut hasher, value)?;
    Ok(hasher.finish())
}

/// Feeds the JSON of `value` to `hasher`.
fn feed<T: Serialize + ?Sized>(hasher: &mut Hasher, value: &T) -> Result<(), Error> {
    thread_local! {
        static JSON: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    JSON.with_borrow_mut(|json| {
        json.clear();
        serde_json::to_writer(&mut *json, value)?;
        hasher.update(&*json);
        hasher.update([0]);
        Ok(())
    })
}
