//! UBF field identifiers for the endurox-rs tests, examples and documentation tests.
//!
//! Generated from `tests/ubftab/test.fd` by the build script: a stock
//! `mkfldhdr` (default C mode) emits the C header and the script converts it
//! into Rust constants. This is test support only: the library itself builds
//! without `mkfldhdr`, and an application generates constants from its own
//! field tables the same way.
include!(concat!(env!("OUT_DIR"), "/test.rs"));
