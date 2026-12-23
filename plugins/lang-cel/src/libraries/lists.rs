//! The list functions of the Kubernetes CEL library. `list.indexOf(value)` and
//! `list.lastIndexOf(value)` give the index of the first or the last element
//! equal to `value`, `-1` when there is none; equality is CEL's. `list.sum()`
//! adds up the ints, uints, doubles or durations of a list, `0` when it is
//! empty.

use cel::{
    DeclarationError, Env, ExecutionError,
    common::{
        types::{CelInt, DOUBLE_TYPE, DURATION_TYPE, DYN_TYPE, INT_TYPE, LIST_TYPE, UINT_TYPE},
        value::CowVal,
    },
};

use lighthouse_plugin::{Overload, Precedence};

use crate::{Library, function, take_args};

/// The library: the Kubernetes CEL list functions.
pub(crate) fn library() -> Library {
    let list = |name: &str, doc: &str, example: &str| {
        function(
            name,
            Some("list"),
            vec![Overload::new(&["dyn"], "int")],
            doc,
            example,
            Precedence::Official,
        )
    };
    Library::new(
        "lists",
        vec![
            function(
                "sum",
                Some("list"),
                vec![Overload::new(&[], "dyn")],
                "The sum of the elements: ints, uints, doubles or durations, all of one type; 0 when the list is empty.",
                "[1, 3].sum() == 4",
                Precedence::Official,
            ),
            list(
                "indexOf",
                "The index of the first element equal to the value, -1 when there is none.",
                "['a', 'b', 'a'].indexOf('a') == 0",
            ),
            list(
                "lastIndexOf",
                "The index of the last element equal to the value, -1 when there is none.",
                "['a', 'b', 'a'].lastIndexOf('a') == 2",
            ),
        ],
        install,
    )
}

/// Registers the overloads on `env`.
fn install(env: &mut Env) -> Result<(), DeclarationError> {
    env.add_member_overload(
        "indexOf",
        "list.indexOf(dyn)",
        LIST_TYPE,
        vec![DYN_TYPE],
        index_of,
    )?;
    env.add_member_overload(
        "lastIndexOf",
        "list.lastIndexOf(dyn)",
        LIST_TYPE,
        vec![DYN_TYPE],
        last_index_of,
    )?;
    env.add_member_overload("sum", "list.sum()", LIST_TYPE, vec![], sum)
}

/// The sum as cel-go adds: each element of the type of the first.
fn sum<'b, 'v>(args: Vec<CowVal<'b, 'v>>) -> Result<CowVal<'b, 'v>, ExecutionError> {
    let [list] = take_args(args)?;
    let unexpected = |got: &str| ExecutionError::UnexpectedType {
        got: got.to_owned(),
        want: "int, uint, double or duration".to_owned(),
    };
    let mut items = list
        .as_iterable()
        .ok_or_else(|| unexpected(list.get_type().name()))?
        .iter();
    let mut total: Option<CowVal<'_, '_>> = None;
    while let Some(item) = items.next() {
        let kind = item.get_type().name();
        if ![INT_TYPE, UINT_TYPE, DOUBLE_TYPE, DURATION_TYPE]
            .iter()
            .any(|t| t.name() == kind)
        {
            return Err(unexpected(kind));
        }
        total = Some(match total {
            None => CowVal::Borrowed(item).into_owned().into(),
            Some(sum) => sum
                .as_adder()
                .ok_or_else(|| unexpected(sum.get_type().name()))?
                .add(item)?
                .into_owned()
                .into(),
        });
    }
    Ok(total.unwrap_or_else(|| CowVal::owned(CelInt::from(0))))
}

fn index_of<'b, 'v>(args: Vec<CowVal<'b, 'v>>) -> Result<CowVal<'b, 'v>, ExecutionError> {
    find(args, false)
}

fn last_index_of<'b, 'v>(args: Vec<CowVal<'b, 'v>>) -> Result<CowVal<'b, 'v>, ExecutionError> {
    find(args, true)
}

fn find<'b, 'v>(args: Vec<CowVal<'b, 'v>>, last: bool) -> Result<CowVal<'b, 'v>, ExecutionError> {
    let [list, value] = take_args(args)?;
    let list = list
        .as_iterable()
        .ok_or_else(|| ExecutionError::UnexpectedType {
            got: list.get_type().name().to_owned(),
            want: "iterable".to_owned(),
        })?;
    let mut items = list.iter();
    let mut found: Option<i64> = None;
    let mut at = 0_i64;
    while let Some(item) = items.next() {
        if item.equals(value.as_ref()) {
            found = Some(at);
            if !last {
                break;
            }
        }
        at += 1;
    }
    Ok(CowVal::owned(CelInt::from(found.unwrap_or(-1))))
}
