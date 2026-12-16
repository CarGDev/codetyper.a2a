pub mod backend;
mod claude_allowed;
pub mod claude_auth;
pub mod claude_backend;
mod claude_flags;
mod claude_mcp;
mod claude_meta;
pub mod claude_permissions;
mod claude_settle;
pub mod claude_stream;
mod claude_tab;
mod claude_task_session;
mod claude_usage_capture;
// The module shares its name with this one; renaming it would touch every `dispatcher::dispatcher` path for no gain.
#[allow(clippy::module_inception)]
pub mod dispatcher;
pub mod report;
pub mod resolver;
pub mod retry;
pub mod wake;
mod wake_busy;

/// The ids a headless Claude Code conversation of `agent` for `task` can have: the first one, and the ones that
/// replace it when a transcript was lost. Lets a hook that only knows its session id find the task it works on.
pub fn claude_conversation_ids(agent: &str, task: &str) -> Vec<String> {
    claude_task_session::conversation_ids(agent, task)
}
