//! CEL functions contributed by the bundled plugin, one library per module.

mod glob;

mod bind;
mod graph;
mod lists;
mod order;
mod regex;

use cel::{
    ExecutionError,
    common::{types::CelInt, value::Val},
};
use lighthouse_plugin::CelLibrary;

pub(crate) fn all() -> Vec<Box<dyn CelLibrary>> {
    [
        regex::library(),
        lists::library(),
        glob::library(),
        bind::library(),
        order::library(),
        graph::library(),
    ]
    .into_iter()
    .map(|library| Box::new(library) as Box<dyn CelLibrary>)
    .collect()
}

/// The ints of a list value; anything else in it is an error of `function`.
fn ints(list: &dyn Val, function: &str) -> Result<Vec<i64>, ExecutionError> {
    let list = list
        .as_iterable()
        .ok_or_else(|| ExecutionError::UnexpectedType {
            got: list.get_type().name().to_owned(),
            want: "list".to_owned(),
        })?;
    let mut items = list.iter();
    let mut keys = Vec::new();
    while let Some(item) = items.next() {
        let Some(int) = item.downcast_ref::<CelInt>() else {
            return Err(ExecutionError::function_error(
                function,
                format!("the list holds ints, not {}", item.get_type().name()),
            ));
        };
        keys.push(*int.inner());
    }
    Ok(keys)
}
