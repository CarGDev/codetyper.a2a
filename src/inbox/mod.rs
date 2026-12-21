//! `codetypera2a inbox`: the CLI twin of the hub's `a2a_inbox` tool, for people and for poll-only hosts (VS Code) that
//! can run a shell command. Strictly read-only: the hub database is opened read-only (never created, migrated, marked
//! seen or heartbeated), every query binds its parameters, and only ids, states, ages and a one-line title cut to 80
//! characters are printed: never artifacts, messages, session ids or options. The usual read-only SQLite open is used
//! (not `immutable`, which would hide what a running hub has just committed to the WAL).
use crate::hub::migrations::SCHEMA_VERSION;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

mod query;
mod render;
#[cfg(test)]
#[path = "../../tests/unit/inbox/tests.rs"]
mod tests;

const USAGE: &str = "usage: codetypera2a inbox [--agent <name>] [--dir <folder>] [--as assignee|requester] [--json] [--limit N]";
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 200;
const MAX_AGENT_LEN: usize = 64;

pub struct Outcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Outcome {
    fn ok(stdout: String) -> Outcome {
        Outcome {
            code: 0,
            stdout,
            stderr: String::new(),
        }
    }

    fn fail(code: i32, stderr: String) -> Outcome {
        Outcome {
            code,
            stdout: String::new(),
            stderr,
        }
    }
}

/// Where the hub is and which folder is "here". Tests give their own.
pub struct Env {
    pub db: PathBuf,
    pub cwd: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Assignee,
    Requester,
}

struct Opts {
    agent: Option<String>,
    dir: PathBuf,
    role: Role,
    json: bool,
    limit: usize,
}

fn parse(args: &[String], cwd: &Path) -> Result<Opts, String> {
    let mut opts = Opts {
        agent: None,
        dir: cwd.to_path_buf(),
        role: Role::Assignee,
        json: false,
        limit: DEFAULT_LIMIT,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--json" => opts.json = true,
            "--agent" => {
                let name = value("--agent")?;
                let plain = !name.is_empty()
                    && name.len() <= MAX_AGENT_LEN
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
                if !plain {
                    return Err("--agent takes a plain agent name".to_string());
                }
                opts.agent = Some(name.clone());
            }
            "--dir" => opts.dir = cwd.join(value("--dir")?),
            "--as" => {
                opts.role = match value("--as")?.as_str() {
                    "assignee" => Role::Assignee,
                    "requester" => Role::Requester,
                    _ => return Err("--as takes assignee or requester".to_string()),
                }
            }
            "--limit" => {
                let n: usize = value("--limit")?
                    .parse()
                    .map_err(|_| "--limit takes a number".to_string())?;
                opts.limit = n.clamp(1, MAX_LIMIT);
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(opts)
}

fn open_read_only(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "the hub database cannot be opened read-only".to_string())?;
    let version = conn
        .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
        .map_err(|_| "the hub database cannot be read".to_string())?;
    if version == SCHEMA_VERSION {
        Ok(conn)
    } else {
        Err(format!(
            "the hub database is schema v{version}, this build reads v{SCHEMA_VERSION}"
        ))
    }
}

pub fn execute(args: &[String], env: &Env) -> Outcome {
    let opts = match parse(args, &env.cwd) {
        Ok(o) => o,
        Err(e) => return Outcome::fail(2, format!("inbox: {e}\n{USAGE}\n")),
    };
    let folder = opts.dir.canonicalize().unwrap_or_else(|_| opts.dir.clone());
    if !env.db.is_file() {
        let text = if opts.json {
            "[]\n".to_string()
        } else {
            "inbox: no hub database yet, nothing is waiting\n".to_string()
        };
        return Outcome::ok(text);
    }
    let conn = match open_read_only(&env.db) {
        Ok(c) => c,
        Err(e) => return Outcome::fail(1, format!("inbox: {e}\n")),
    };
    let agent = match opts.agent.clone() {
        Some(a) => a,
        None => match query::infer_agent(&conn, &folder) {
            Ok(Some(a)) => a,
            Ok(None) => {
                return Outcome::fail(
                    2,
                    format!(
                        "inbox: --agent is needed: no single agent has a live session in this folder\n{USAGE}\n"
                    ),
                );
            }
            Err(e) => return Outcome::fail(1, format!("inbox: {e}\n")),
        },
    };
    match query::waiting(&conn, &agent, opts.role, &folder, opts.limit) {
        Ok(found) if opts.json => Outcome::ok(render::json(&found.rows)),
        Ok(found) => Outcome::ok(render::text(&agent, opts.role, &folder, &found, opts.limit)),
        Err(e) => Outcome::fail(1, format!("inbox: {e}\n")),
    }
}

pub fn run(args: &[String]) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let out = execute(
        args,
        &Env {
            db: crate::paths::db_path(),
            cwd,
        },
    );
    print!("{}", out.stdout);
    eprint!("{}", out.stderr);
    out.code
}
