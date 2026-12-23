//! inner
fn first() {}

// ---- banner ----
fn banner() {}

// plain
/// doc
// between
#[derive(
    Debug,
)]
// inside
pub struct S { x: u8 } // trails S

/* a */ /* b */ fn same() {} // t1

fn one() {} fn two() {} // trails two

enum E {
    /// doc
    A, // trails A
    B, // trails B
    // last
}

// lighthouse:disable-next-line design/x -- why
/// documented
#[inline]
fn directed() {}

//// four slashes
fn four() {}

impl S {
    //! inner of impl
    fn m(&self) {} // trails m
}

const M: u8 = 1; /* multi
 line */
