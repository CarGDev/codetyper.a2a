//! The opencode token meter: how many tokens opencode reported for one provider in the current cycle, against a budget
//! the user sets. Tokens as opencode counts them, never billing credits. Pure rules only here (cycle window, totals,
//! rendering, configuration); the ledger and the commands come in later units.
// Wired by the units that follow; until then only the tests use it.
#![allow(dead_code)]

pub mod cmd;
pub mod config;
pub mod ledger;
mod ledger_files;
mod ledger_types;
mod lock;
pub mod render;
pub mod store;
mod view;
pub mod window;

#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_first_seen_tests.rs"]
mod ledger_first_seen_tests;
#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_misc_tests.rs"]
mod ledger_misc_tests;
#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_recovery_tests.rs"]
mod ledger_recovery_tests;
#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_test_support.rs"]
mod ledger_test_support;
#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_tests.rs"]
mod ledger_tests;
#[cfg(test)]
#[path = "../../tests/unit/usage/ledger_u2c_tests.rs"]
mod ledger_u2c_tests;
#[cfg(test)]
#[path = "../../tests/unit/usage/tests.rs"]
mod tests;
