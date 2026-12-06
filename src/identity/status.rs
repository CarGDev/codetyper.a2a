//! `codetypera2a identity status`: read-only report, exit 0 healthy / 1 problem / 2 usage.
use super::CREDENTIAL_MINTER_AVAILABLE;
use super::enable::{Hooks, Reply, disable, enable, reissue};
use super::inspect;
use super::keys::os_entropy;
use std::path::{Path, PathBuf};

pub(crate) const REFUSAL: &str = "identity cannot be enabled yet: this release cannot mint credentials for the orchestrator, so it would be unable to create tasks. Per-agent credentials arrive with unit U6; nothing was written.";
pub(crate) const WARNING: &str = "WARNING: identity is enabled but this release cannot mint credentials: the orchestrator cannot create tasks; run codetypera2a identity disable --yes";

const USAGE: &str =
    "usage: codetypera2a identity status | reissue <agent> [--yes] | disable [--yes]";
pub(crate) const OFF: &str =
    "identity: off (legacy trust); enable with `codetypera2a init --identity`";

fn hooks() -> Hooks {
    Hooks::new(os_entropy)
}

/// What a command prints and its exit code; `run` and `init_identity` print it. Keeping the
/// output in a value lets tests read it without capturing the process's streams.
pub(crate) struct Outcome {
    pub(crate) code: i32,
    pub(crate) out: Vec<String>,
    pub(crate) err: Vec<String>,
}

impl Outcome {
    fn ok(lines: Vec<String>) -> Outcome {
        Outcome {
            code: 0,
            out: lines,
            err: Vec::new(),
        }
    }

    fn refused(why: &str) -> Outcome {
        Outcome {
            code: 1,
            out: Vec::new(),
            err: vec![format!("identity: {why}")],
        }
    }

    fn usage(why: &str) -> Outcome {
        Outcome {
            code: 2,
            out: Vec::new(),
            err: vec![format!("identity: {why}"), USAGE.to_string()],
        }
    }

    fn from_reply(reply: Reply) -> Outcome {
        match reply {
            Ok(lines) => Outcome::ok(lines),
            Err(why) => Outcome::refused(&why),
        }
    }

    /// Dry-run output carries the reason enabling is not available (when it is not).
    fn warned(mut self, minter_available: bool) -> Outcome {
        if self.code == 0 && !minter_available {
            self.out.push(REFUSAL.to_string());
        }
        self
    }

    fn print(self) -> i32 {
        for line in self.out {
            println!("{line}");
        }
        for line in self.err {
            eprintln!("{line}");
        }
        self.code
    }
}

pub fn run(args: &[String]) -> i32 {
    dispatch(
        args,
        &crate::paths::runtime_home(),
        CREDENTIAL_MINTER_AVAILABLE,
    )
    .print()
}

/// `identity status | reissue <agent> [--yes] | disable [--yes]` over `home`; `minter_available`
/// is the release's constant, a parameter only so tests can show both worlds.
pub(crate) fn dispatch(args: &[String], home: &Path, minter_available: bool) -> Outcome {
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match (args.first().map(String::as_str), rest.as_slice()) {
        (Some("status"), []) => status(home, minter_available),
        (Some("disable"), []) => Outcome::from_reply(disable(home, false)),
        (Some("disable"), ["--yes"]) => Outcome::from_reply(disable(home, true)),
        (Some("reissue"), [agent]) if !agent.starts_with("--") => {
            Outcome::from_reply(reissue(home, agent, false, &hooks())).warned(minter_available)
        }
        (Some("reissue"), [agent, "--yes"]) if !agent.starts_with("--") => {
            if !minter_available {
                return Outcome::refused(REFUSAL);
            }
            Outcome::from_reply(reissue(home, agent, true, &hooks()))
        }
        (Some(other), _) => Outcome::usage(&format!("unknown command or argument {other:?}")),
        (None, _) => Outcome::usage("a command is required"),
    }
}

/// `init --identity [--yes] [--dir <runtime home>]`: stands alone (any other option exits 2).
pub fn init_identity(args: &[String]) -> i32 {
    dispatch_init(
        args,
        &crate::paths::runtime_home(),
        CREDENTIAL_MINTER_AVAILABLE,
    )
    .print()
}

pub(crate) fn dispatch_init(
    args: &[String],
    default_home: &Path,
    minter_available: bool,
) -> Outcome {
    let mut yes = false;
    let mut home: Option<PathBuf> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--identity" => {}
            "--yes" => yes = true,
            "--dir" => match rest.next() {
                Some(dir) if !dir.is_empty() && !dir.starts_with("--") && home.is_none() => {
                    home = Some(PathBuf::from(dir));
                }
                _ => return Outcome::usage("--dir needs one non-empty folder, given once"),
            },
            other => {
                return Outcome::usage(&format!(
                    "init --identity stands alone; {other:?} cannot be combined with it"
                ));
            }
        }
    }
    if yes && !minter_available {
        return Outcome::refused(REFUSAL);
    }
    let home = home.unwrap_or_else(|| default_home.to_path_buf());
    Outcome::from_reply(enable(&home, yes, &hooks())).warned(minter_available)
}

fn status(home: &Path, minter_available: bool) -> Outcome {
    let report = inspect(home);
    if !report.enabled {
        return Outcome::ok(vec![OFF.to_string()]);
    }
    let mut out = Vec::new();
    if let Some(problem) = report.problem {
        out.push(format!("identity: on, but UNSAFE: {problem}"));
        out.push(
            "  the hub treats every connection as having no credential until this is fixed"
                .to_string(),
        );
    } else {
        out.push("identity: on (enforced for the primary agent; assignees keep legacy trust until per-agent credentials)".to_string());
    }
    if report.problem.is_none() && !minter_available {
        out.insert(0, WARNING.to_string());
    }
    out.push(format!("  keys: {}", report.kids.join(", ")));
    let mut unsafe_file = false;
    for file in &report.key_files {
        match file.problem {
            None => out.push(format!(
                "  signing key {} mode {:04o} ok",
                file.name, file.mode
            )),
            Some(why) => {
                unsafe_file = true;
                out.push(format!(
                    "  signing key {} mode {:04o} UNSAFE: {why}",
                    file.name, file.mode
                ));
            }
        }
    }
    Outcome {
        code: i32::from(report.problem.is_some() || unsafe_file),
        out,
        err: Vec::new(),
    }
}
