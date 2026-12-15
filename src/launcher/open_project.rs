//! `oc open-project <dir> [--prompt <text>]`: one tmux tab per project, running `oc` there, and optionally a prompt
//! for that project's orchestrator. The prompt only ever goes to a session that is the orchestrator's: a tab that
//! runs another agent is never switched (see `opencode::pick_prompt_target`).
use super::oc::{die, ok};
use crate::hub::db;
use crate::hub::project::same_project;
use crate::opencode::{self, PromptTarget};
use crate::{paths, sys};
use std::collections::HashSet;

const USAGE: &str = "usage: oc open-project <dir> [--prompt <text>]";
const AGENT: &str = "orchestrator";

/// Session ids the hub knows as another agent's in `dir`'s project (whatever their status). Best effort: with no
/// readable database nothing is excluded here, and the agent a session reports still protects it.
fn owned_by_others(dir: &str) -> HashSet<String> {
    let Ok((conn, _)) = db::open_read_compat(&paths::db_path()) else {
        return HashSet::new();
    };
    db::sessions(&conn, "WHERE agent != ?", &[AGENT])
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.directory == dir || same_project(dir, &row.directory))
        .map(|row| row.session_id)
        .collect()
}

fn ids_in(dir: &str) -> HashSet<String> {
    opencode::list(dir).into_iter().map(|s| s.id).collect()
}

pub(super) fn run(args: &[String]) -> i32 {
    let mut dir = None;
    let mut prompt = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--prompt" => prompt = it.next().cloned(),
            _ if dir.is_none() => dir = Some(a.clone()),
            _ => die(USAGE),
        }
    }
    let Some(dir) = dir else { die(USAGE) };
    let dir = std::fs::canonicalize(&dir)
        .unwrap_or_else(|_| die(&format!("no such folder: {dir}")))
        .display()
        .to_string();
    // taken before the tab opens: only a session that appears afterwards may become the orchestrator's
    let before = ids_in(&dir);
    let cmd = format!("cd '{}' && oc", dir.replace('\'', "'\\''"));
    match ok(sys::tmux_ensure_window(&sys::dir_base(&dir), &cmd)) {
        sys::Tab::Created => println!("opened tmux window {} for {dir}", sys::dir_base(&dir)),
        sys::Tab::AlreadyOpen => {
            println!("tmux window {} already open for {dir}", sys::dir_base(&dir))
        }
        sys::Tab::NotInTmux => die("not inside tmux: cannot open a tab"),
    }
    let Some(text) = prompt else { return 0 };
    // the new opencode needs a moment to start and register its session
    let wait = paths::env_u64("OC_OPEN_PROJECT_WAIT_SECS", 60);
    for _ in 0..wait {
        let sessions = opencode::list(&dir);
        let id =
            match opencode::pick_prompt_target(&sessions, &before, &owned_by_others(&dir), AGENT) {
                PromptTarget::Running(id) => id,
                PromptTarget::Fresh(id) => {
                    ok(opencode::switch_agent(&id, AGENT));
                    id
                }
                PromptTarget::None => {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                }
            };
        ok(opencode::prompt(&id, &text));
        println!("prompt sent to the orchestrator of {dir} (session {id})");
        return 0;
    }
    die(&format!(
        "no orchestrator session appeared in {dir} within {wait}s (a tab that runs another agent is never switched); send the prompt from an orchestrator tab"
    ))
}
