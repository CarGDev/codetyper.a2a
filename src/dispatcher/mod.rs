pub mod backend;
mod claude_allowed;
pub mod claude_auth;
pub mod claude_backend;
mod claude_flags;
mod claude_mcp;
mod claude_meta;
pub mod claude_permissions;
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
