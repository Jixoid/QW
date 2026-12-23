# Programs adapted from the Rust compiler's tests

Each `.qw` file here is a rewrite in QW of a test in `tests/ui` of the [Rust compiler](https://github.com/rust-lang/rust); `//@ from:` names it. Those tests are © The Rust Project Contributors, under MIT or Apache-2.0. They are used here under the MIT license, whose text is in `LICENSE-MIT`. The same holds for `../borrowck_rustc.rs`.

`../rustc_ui.rs` runs them all:

```bash
cargo test -p qwc_cli --test rustc_ui
QW_RUSTC_TEST=drop/ cargo test -p qwc_cli --test rustc_ui   # only names that contain `drop/`
```

## Format

A file starts with its directives:

- `//@ from: tests/ui/...`: the original. Required.
- `//@ run`: must compile, and the program must exit with 0.
- `//@ check`: must have no errors.
- `//@ known-bug: ...`: fails today, for the reason given. The test run fails once the program passes, so that the line gets removed with the fix.
- `//@ known-bug(linux): ...`: the same, but only on Linux; elsewhere the program must pass.

Without `run` or `check`, the program must have exactly the errors its `//~` comments name, each on the line of its comment. After `//~` comes a part of the message's first line, usually the code: `//~ E0071`. A line with two errors has two comments.

A crash of the compiler is always a failure. Type errors stop the compiler before the borrow checker runs, so the two kinds need separate files.
