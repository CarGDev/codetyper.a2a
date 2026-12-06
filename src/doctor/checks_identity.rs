//! Identity files under the runtime home: reported, never created or changed, never key bytes.
//! Off is a PASS (it is the default); an unsafe file is a WARN, never a FAIL.
use super::{Check, Env, Status};
use crate::identity::inspect;

const ID: &str = "identity";
const NAME: &str = "Identity";

pub fn identity(env: &Env) -> Check {
    identity_with(env, crate::identity::CREDENTIAL_MINTER_AVAILABLE)
}

/// The check with the release's minter flag as a parameter, so tests can show both worlds.
pub fn identity_with(env: &Env, minter_available: bool) -> Check {
    let report = inspect(&env.host.runtime_home);
    if !report.enabled {
        return Check::new(
            ID,
            NAME,
            Status::Pass,
            "off (legacy trust); enable with `codetypera2a init --identity`",
        );
    }
    if let Some(problem) = report.problem {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            format!("on, but unsafe: {problem}; run `codetypera2a identity status`"),
        );
    }
    if let Some(file) = report.key_files.iter().find(|f| f.problem.is_some()) {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            format!(
                "on, but a signing key file is unsafe ({}: {}); run `codetypera2a identity status`",
                file.name,
                file.problem.unwrap_or("unsafe")
            ),
        );
    }
    if !minter_available {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            "on, but this release cannot mint credentials: the orchestrator cannot create tasks; run `codetypera2a identity disable --yes`",
        );
    }
    Check::new(
        ID,
        NAME,
        Status::Pass,
        format!("on; keys: {}", report.kids.join(", ")),
    )
}
