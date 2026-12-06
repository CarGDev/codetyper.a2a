//! Which companion MCP servers (codegraph, engram, context7) each agent gets. Every companion's tool schemas are loaded
//! into EVERY turn of an agent that has it, so an agent only gets the ones its job calls for. The same plan drives
//! both targets: the Claude Code converter lists the planned servers in an agent's `tools`, and the opencode templates
//! switch the others off in their `tools` map (`"<server>_*": false`, like `playwright_*`); a test keeps the two in step.
//!
//! An agent the plan does not know (one the user added) keeps all three, as it always had: trimming only applies to
//! agents whose role is known. Names are matched EXACTLY (case included), so a differently-cased name is an unknown
//! agent and keeps all three. A companion a template names itself (codegraph and engram's `mem_*` in `mentor`, `mem_*`
//! in `brain`, context7 in `doc-lookup`) is never taken away.

pub const SERVERS: [&str; 3] = ["codegraph", "engram", "context7"];

const CODEGRAPH: &str = "codegraph";
const ENGRAM: &str = "engram";
const CONTEXT7: &str = "context7";

/// Agent -> companions. `plan` also keeps engram: its template saves each phase artifact there first. Reasons: the orchestrator, brain and mentor keep memory (their templates use it) and a code
/// map to route and explain; implementers and designers get a code map plus library docs (context7); reviewers and
/// scanners read code but do not need docs or memory; agents that only run commands, read git, drive a browser or
/// summarize supplied text need neither a code index nor memory; doc-lookup exists for context7.
const PLAN: [(&str, &[&str]); 21] = [
    ("orchestrator", &[CODEGRAPH, ENGRAM]),
    ("brain", &[CODEGRAPH, ENGRAM]),
    ("mentor", &[CODEGRAPH, ENGRAM]),
    ("plan", &[CODEGRAPH, ENGRAM, CONTEXT7]),
    ("architect", &[CODEGRAPH, CONTEXT7]),
    ("build", &[CODEGRAPH, CONTEXT7]),
    ("code-debugger", &[CODEGRAPH, CONTEXT7]),
    ("api-design-architect", &[CODEGRAPH, CONTEXT7]),
    ("react-frontend-expert", &[CODEGRAPH, CONTEXT7]),
    ("typescript-mcp-expert", &[CODEGRAPH, CONTEXT7]),
    ("software-architecture-expert", &[CODEGRAPH, CONTEXT7]),
    ("test-case-generator", &[CODEGRAPH, CONTEXT7]),
    ("owasp-guardian", &[CODEGRAPH]),
    ("security-scanner", &[CODEGRAPH]),
    ("code-reviewer", &[CODEGRAPH]),
    ("playwright-tester", &[CONTEXT7]),
    ("doc-lookup", &[CONTEXT7]),
    ("pr-reviewer", &[]),
    ("pr-commenter", &[]),
    ("test-runner", &[]),
    ("git-historian", &[]),
];

/// The companions `name` gets: the plan's row, or all three for an agent the plan does not know. `summarizer` is in the
/// plan implicitly as "none" (see `SUPPLIED_TEXT_ONLY`).
pub fn for_agent(name: &str) -> Vec<&'static str> {
    if name == SUPPLIED_TEXT_ONLY {
        return Vec::new();
    }
    PLAN.iter()
        .find(|(agent, _)| *agent == name)
        .map_or_else(|| SERVERS.to_vec(), |(_, servers)| servers.to_vec())
}

/// Condenses only text it is handed: no code index, no memory, no docs.
const SUPPLIED_TEXT_ONLY: &str = "summarizer";
