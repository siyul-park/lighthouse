# Guide

```rust
fn main() {
    demo::greet();
}
```

```rust
let x = 1;
demo::greet();
fn inner() { demo::greet(); }
```

```rust
use demo::Missing;

Missing::new();
```

```rust
# fn setup() { demo::greet(); }
pub fn run() { demo::greet(); }
```

```rust
# // hidden
pub fn a() {}
// shown
pub fn b() { demo::greet(); }
```

```rust
# #[derive(Debug)]
pub struct A;
```

```rust
pub fn a() {
    demo::greet();
# }
```

```rust
#![allow(unused)]
let y = 2;
demo::greet();
```

```rust
##[derive(Debug)]
pub struct B { a: u8 }
```

```rust
#
# struct H { f: u8 }
# impl H { fn m(&self) { demo::greet(); } }
let h = H { f: 1 };
h.m();
```

```rust
# fn main() {
let v = || demo::greet();
# }
```

```rust
# use demo::greet;

pub fn run() { greet(); }
```

```rust
# use demo::greet;

pub fn run() { greet(); }
```

- item

  ```rust
  let x = 1;
  demo::greet();
  fn inner() { demo::greet(); }
  ```

```rust
pub struct Shared;
```

```rust
let s = Shared;
```

- comments

  ```rust
  // one
  // two
  /// doc
  fn li() {} // t
  ```

```rust
# // hidden
// shown
# #[inline]
fn hid() {}
```

```rust
// led
# #[inline]
fn led() {}
```
