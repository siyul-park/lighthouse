//! The evaluator of the query a rule translates to, over the JSON attribute
//! value of a subject: a nested-loop join over the containers the atoms name.
//! No run reads a rule as a query; tests hold the translation to the CEL.

use std::{borrow::Cow, cmp::Ordering};

use serde_json::Value;

use lighthouse_logic::{Cmp, Const, Cq, Op, Operand, Path, Root, Ucq};

/// The values a query reads.
struct Natives<'v> {
    subject: &'v Value,
    file: &'v Value,
    /// The module of the subject; null when it has none.
    module: &'v Value,
    options: &'v Value,
}

/// The members the atoms have bound, by binder: borrowed from the attributes, or a
/// key of a map.
type Members<'a> = Vec<Option<Cow<'a, Value>>>;

/// Whether the subject, of `file` and `module` (null when it has none),
/// violates the rule `ucq` reads. The query is false where the CEL gives no
/// verdict (a path the attributes lack, a comparison of values that do not
/// compare); a run of the check reports those as incomplete. The one exception
/// is a bound value that is read but fails in the CEL: the query is then true
/// where the CEL errors. That is on the error side only, which a run reports as
/// incomplete.
pub fn holds(
    ucq: &Ucq,
    subject: &Value,
    (file, module): (&Value, &Value),
    options: &Value,
) -> bool {
    let natives = Natives {
        subject,
        file,
        module,
        options,
    };
    let mut members: Members = vec![None; ucq.binders];
    ucq.cqs.iter().any(|cq| join(cq, 0, &natives, &mut members))
}

fn join<'a>(cq: &Cq, at: usize, natives: &Natives<'a>, members: &mut Members<'a>) -> bool {
    let Some(atom) = cq.atoms.get(at) else {
        let sized = |p: &Path| size(p, natives, members);
        return cq.empties.iter().all(|p| sized(p) == Some(0))
            && cq.filled.iter().all(|p| sized(p).is_some_and(|n| n > 0))
            && cq
                .present
                .iter()
                .all(|p| there(p, natives, members) == Some(true))
            && cq
                .absent
                .iter()
                .all(|p| there(p, natives, members) == Some(false))
            && cq
                .cmps
                .iter()
                .all(|c| compares(c, natives, members) == Some(true));
    };
    let Some(items) = reach(&atom.list, natives, members).and_then(|c| elements(&c)) else {
        return false;
    };
    items.into_iter().any(|item| {
        members[atom.binder] = Some(item);
        join(cq, at + 1, natives, members)
    })
}

/// Whether the value of `path` is there: `None` when what it is a field of is
/// not, which is no verdict.
fn there(path: &Path, natives: &Natives, members: &Members) -> Option<bool> {
    let Some((last, parent)) = path.fields.split_last() else {
        return Some(reach(path, natives, members).is_some());
    };
    let parent = Path {
        root: path.root,
        fields: parent.to_vec(),
        offset: 0,
    };
    match reach(&parent, natives, members)?.as_ref() {
        Value::Object(map) => Some(map.contains_key(last)),
        _ => None,
    }
}

/// The size of a list, a map or a text; `None` when there is none to measure.
fn size(path: &Path, natives: &Natives, members: &Members) -> Option<usize> {
    match reach(path, natives, members)?.as_ref() {
        Value::Array(items) => Some(items.len()),
        Value::Object(map) => Some(map.len()),
        Value::String(text) => Some(text.chars().count()),
        _ => None,
    }
}

fn compares(cmp: &Cmp, natives: &Natives, members: &Members) -> Option<bool> {
    let left = operand(&cmp.left, natives, members)?;
    let right = operand(&cmp.right, natives, members)?;
    // The operator without its negation, and whether it was without one.
    let (op, expected) = match cmp.op {
        Op::Ne => (Op::Eq, false),
        Op::NotIn => (Op::In, false),
        Op::NotStarts => (Op::Starts, false),
        Op::NotEnds => (Op::Ends, false),
        Op::NotContains => (Op::Contains, false),
        op => (op, true),
    };
    let found = match op {
        Op::Eq => Some(same(&left, &right)),
        Op::Lt | Op::Le | Op::Gt | Op::Ge => order(&left, &right).map(|o| match op {
            Op::Lt => o.is_lt(),
            Op::Le => o.is_le(),
            Op::Gt => o.is_gt(),
            _ => o.is_ge(),
        }),
        Op::In => match &right {
            Value::Array(items) => Some(items.iter().any(|i| same(&left, i))),
            Value::Object(map) => Some(left.as_str().is_some_and(|key| map.contains_key(key))),
            _ => None,
        },
        _ => left
            .as_str()
            .zip(right.as_str())
            .map(|(text, part)| match op {
                Op::Starts => text.starts_with(part),
                Op::Ends => text.ends_with(part),
                _ => text.contains(part),
            }),
    };
    found.map(|found| found == expected)
}

fn operand(side: &Operand, natives: &Natives, members: &Members) -> Option<Value> {
    match side {
        Operand::Const(value) => Some(json(value)),
        Operand::Option(fields) => fields
            .iter()
            .try_fold(natives.options, |value, field| value.get(field))
            .cloned(),
        Operand::Path(path) => {
            let value = reach(path, natives, members)?.into_owned();
            match path.offset {
                0 => Some(value),
                k => value.as_i64()?.checked_add(k).map(Value::from),
            }
        }
    }
}

fn json(value: &Const) -> Value {
    match value {
        Const::Null => Value::Null,
        Const::Bool(b) => Value::Bool(*b),
        Const::Int(i) => Value::from(*i),
        Const::Str(s) => Value::String(s.clone()),
        Const::List(items) => Value::Array(items.iter().map(json).collect()),
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => order(a, b) == Some(Ordering::Equal),
        _ => a == b,
    }
}

/// The order of two numbers, as CEL compares them: integers as integers, an
/// integer and a double as doubles; two texts in order. Nothing else is
/// ordered.
fn order(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => Some(x.cmp(&y)),
            _ => x.as_f64()?.partial_cmp(&y.as_f64()?),
        },
        _ => None,
    }
}

fn reach<'a>(path: &Path, natives: &Natives<'a>, members: &Members<'a>) -> Option<Cow<'a, Value>> {
    let root = match path.root {
        Root::Subject => Cow::Borrowed(natives.subject),
        Root::File => Cow::Borrowed(natives.file),
        Root::Module if natives.module.is_null() => return None,
        Root::Module => Cow::Borrowed(natives.module),
        Root::Binder(id) => members.get(id)?.as_ref()?.clone(),
    };
    path.fields
        .iter()
        .try_fold(root, |value, field| match value {
            Cow::Borrowed(value) => value.get(field).map(Cow::Borrowed),
            Cow::Owned(value) => value.get(field).cloned().map(Cow::Owned),
        })
}

/// What `exists` and `filter` range over: the items of a list, the keys of a
/// map.
fn elements<'a>(container: &Cow<'a, Value>) -> Option<Vec<Cow<'a, Value>>> {
    match container {
        Cow::Borrowed(Value::Array(items)) => Some(items.iter().map(Cow::Borrowed).collect()),
        Cow::Borrowed(Value::Object(map)) => Some(
            map.keys()
                .map(|key| Cow::Owned(Value::String(key.clone())))
                .collect(),
        ),
        _ => None,
    }
}
