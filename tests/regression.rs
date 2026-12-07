//! Unified integration regression test harness for AM-Light.
//!
//! Grouping domain suites as submodules under a single `tests/regression.rs` entry crate
//! avoids multiplying Fat-LTO linker invocations under `cargo test --release` while keeping
//! each domain cleanly isolated in its own file under `tests/regression/`.

#[path = "regression/repo_hygiene_gates.rs"]
mod repo_hygiene_gates;
#[path = "regression/settings_compat.rs"]
mod settings_compat;
