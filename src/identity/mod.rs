//! Identity hardening, the runtime side: what is on disk under `<runtime home>/auth/`.
//! This part only looks (`inspect`, `identity status`); it never creates, changes or prints key
//! material, only key ids (the labels in `trusted-keys`), file modes and fixed problem texts.
/// Whether this release can mint the credentials an enabled identity needs. It cannot: with a key
/// list but no credential every hub connection is `Enforced(None)`, and the orchestrator's own hub
/// could not create tasks. While this is false the CLI refuses to write the list or any key
/// (`init --identity --yes`, `identity reissue --yes`), and status/doctor warn about a list that
/// already exists. Per-agent credentials (unit U6) flip it. It is a constant on purpose: no flag,
/// environment variable or file can turn the write path on.
pub(crate) const CREDENTIAL_MINTER_AVAILABLE: bool = false;

#[cfg(test)]
#[path = "../../tests/unit/identity/cli_tests.rs"]
mod cli_tests;
mod enable;
#[cfg(test)]
#[path = "../../tests/unit/identity/enable_tests.rs"]
mod enable_tests;
mod files;
#[cfg(test)]
#[path = "../../tests/unit/identity/hardening_tests.rs"]
mod hardening_tests;
mod inspect;
mod keys;
#[cfg(test)]
#[path = "../../tests/unit/identity/keys_tests.rs"]
mod keys_tests;
#[cfg(test)]
#[path = "../../tests/unit/identity/process_tests.rs"]
mod process_tests;
mod status;

pub(crate) use inspect::inspect;
#[cfg(test)]
pub(crate) use status::{dispatch, dispatch_init};
pub use status::{init_identity, run};
