//! The lease from end to end, with the real hub and dispatcher processes and a fake `opencode`: a claim nobody
//! renews is sent once more and then failed, a heartbeating agent is never touched, a hop-capped context fails at once,
//! a question is never swept, and a session that is mid-turn keeps the task alive up to the cap. The lease is
//! shortened to 2 s (`DISPATCH_LEASE_SECS`) so each scenario takes a few seconds of real time.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_codetypera2a");
const LEASE_SECS: u64 = 2;

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Env {
    dir: PathBuf,
    proj: String,
    vars: Vec<(&'static str, String)>,
}

impl Env {
    fn new(name: &str, vars: &[(&'static str, &str)]) -> Env {
        let dir = std::env::temp_dir().join(format!("a2a-lease-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agents")).unwrap();
        let proj = dir.join("proj").display().to_string();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(dir.join("agents/mentor.md"), "---\ndescription: m\n---\n").unwrap();
        // a fake `opencode`: logs every call; the file `active` (when present) is the answer to "which sessions run a turn"
        let stub = dir.join("opencode");
        let session = |id: &str, agent: &str| {
            format!(
                "{{\\\"data\\\":{{\\\"id\\\":\\\"{id}\\\",\\\"agent\\\":\\\"{agent}\\\",\\\"location\\\":{{\\\"directory\\\":\\\"{proj}\\\"}},\\\"time\\\":{{\\\"created\\\":1,\\\"updated\\\":2}}}}}}"
            )
        };
        let script = format!(
            "#!/bin/sh\necho \"$@\" >> {log}\ncase \"$2 $3\" in\n  \"get /api/session/active\") if [ -f {dir}/active ]; then cat {dir}/active; else echo '{{\"data\":{{}}}}'; fi;;\n  \"get /api/session/orch1\") echo \"{orch}\";;\n  \"get /api/session/ses_m1\") echo \"{mentor}\";;\n  \"get /api/agent\"*) echo '{{\"data\":[{{\"id\":\"mentor\",\"description\":\"m\",\"mode\":\"primary\",\"hidden\":false}}]}}';;\n  \"get /api/session/ses_m1/message\") echo '{{\"data\":[]}}';;\n  \"post /api/session\") echo '{{\"data\":{{\"id\":\"ses_m1\"}}}}';;\nesac\n",
            log = dir.join("calls.log").display(),
            dir = dir.display(),
            orch = session("orch1", "orchestrator"),
            mentor = session("ses_m1", "mentor"),
        );
        std::fs::write(&stub, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        // the only programs the spawned processes can find by name
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::os::unix::fs::symlink(&stub, dir.join("bin/opencode")).unwrap();
        for tool in ["cat", "sed", "kill"] {
            let real = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| std::path::Path::new(d).join(tool))
                .find(|p| p.exists())
                .unwrap();
            std::os::unix::fs::symlink(real, dir.join("bin").join(tool)).unwrap();
        }
        let vars = vars.iter().map(|(k, v)| (*k, v.to_string())).collect();
        Env { dir, proj, vars }
    }

    fn cmd(&self, arg: &str, pidfile: &str) -> Command {
        let mut c = Command::new(BIN);
        common::isolate(&mut c, &self.dir, self.dir.join("bin"));
        c.arg(arg)
            .env("A2A_DB", self.dir.join("hub.db"))
            .env("A2A_AGENT_DIR", self.dir.join("agents"))
            .env("A2A_DISPATCHER_PID", self.dir.join(pidfile))
            .env("OPENCODE_BIN", self.dir.join("opencode"))
            .env("CODETYPERA2A_HOME", self.dir.join("home"))
            .env("A2A_NO_DISPATCHER", "1")
            .env("DISPATCH_POLL_MS", "100")
            .env("DISPATCH_REOPEN", "0")
            .env("DISPATCH_LEASE_SECS", LEASE_SECS.to_string())
            .envs(self.vars.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    fn dispatcher(&self) -> Proc {
        Proc(self.cmd("dispatcher", "d.pid").spawn().unwrap())
    }

    /// One MCP tool call against a short-lived hub process.
    fn hub(&self, tool: &str, args: Value) -> Value {
        let mut child = self
            .cmd("hub", "unused.pid")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
        writeln!(child.stdin.as_mut().unwrap(), "{req}").unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        drop(child.stdin.take());
        let _ = child.wait();
        let reply: Value = serde_json::from_str(&line).unwrap();
        match reply["result"]["structuredContent"].clone() {
            Value::Null => reply["result"]["content"][0]["text"].clone(),
            found => found,
        }
    }

    /// A task for the mentor; the dispatcher delivers it to the fake session `ses_m1`.
    fn send(&self) -> String {
        let task = self.hub("send_message", json!({"from":"orchestrator","to":"mentor","text":"go","directory":self.proj,"sessionId":"orch1"}));
        task["id"].as_str().unwrap().to_string()
    }

    fn claim(&self, id: &str) {
        let claimed = self.hub("claim_task", json!({"id": id, "agent": "mentor"}));
        assert_eq!(claimed["status"]["state"], "working", "{claimed}");
    }

    fn state(&self, id: &str) -> String {
        self.hub("get_task", json!({"id": id}))["status"]["state"]
            .as_str()
            .unwrap_or("?")
            .to_string()
    }

    fn message(&self, id: &str) -> String {
        self.hub("get_task", json!({"id": id}))["status"]["message"].to_string()
    }

    fn sql(&self, sql: &str) -> Vec<String> {
        let c = rusqlite::Connection::open(self.dir.join("hub.db")).unwrap();
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| {
            Ok(match r.get::<_, rusqlite::types::Value>(0)? {
                rusqlite::types::Value::Integer(n) => n.to_string(),
                rusqlite::types::Value::Text(t) => t,
                other => format!("{other:?}"),
            })
        })
        .unwrap()
        .flatten()
        .collect()
    }

    fn prompts_to_mentor(&self) -> usize {
        std::fs::read_to_string(self.dir.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains("post /api/session/ses_m1/prompt"))
            .count()
    }

    fn wait_prompts(&self, count: usize) {
        wait_for(&format!("{count} prompt(s) to the mentor"), || {
            self.prompts_to_mentor() >= count
        });
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn an_unrenewed_claim_is_sent_once_more_then_failed_and_the_requester_hears_of_it_once() {
    let env = Env::new("retry-then-fail", &[]);
    let _d = env.dispatcher();
    let id = env.send();
    env.wait_prompts(1);
    env.claim(&id);
    // no heartbeat: the lease runs out and the task goes back to its assignee, once
    wait_for("the re-dispatch", || {
        env.sql(&format!(
            "SELECT lease_retried FROM tasks WHERE id = '{id}' AND state = 'submitted'"
        )) == ["1"]
    });
    env.wait_prompts(2);
    // a unit is one claimed delivery: the re-dispatch spent none, the re-delivery spent the second
    assert_eq!(
        env.sql(&format!(
            "SELECT dispatch_attempts FROM tasks WHERE id = '{id}'"
        )),
        ["2"]
    );
    env.claim(&id);
    // no heartbeat again: now it fails
    wait_for("the second expiry", || env.state(&id) == "failed");
    assert!(
        env.message(&id).contains("lease expired"),
        "{}",
        env.message(&id)
    );
    std::thread::sleep(Duration::from_millis(800));
    let wakes = env.sql(&format!(
        "SELECT COUNT(*) FROM nudges WHERE task_id = '{id}' AND kind = 'requester'"
    ));
    assert_eq!(wakes, ["1"], "the requester is woken exactly once");
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind = 'lease_retry'"
        )),
        ["1"]
    );
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind = 'lease_failed'"
        )),
        ["1"]
    );
}

#[test]
fn an_agent_that_heartbeats_keeps_its_task_across_several_lease_lengths() {
    let env = Env::new("heartbeat", &[]);
    let _d = env.dispatcher();
    let id = env.send();
    env.wait_prompts(1);
    env.claim(&id);
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(500)); // three lease lengths in all, a heartbeat every quarter lease (slack for a loaded machine)
        let beat = env.hub("heartbeat_task", json!({"id": id, "agent": "mentor"}));
        assert_eq!(beat["status"]["state"], "working", "{beat}");
    }
    assert_eq!(
        env.sql(&format!(
            "SELECT lease_retried FROM tasks WHERE id = '{id}'"
        )),
        ["0"],
        "never re-dispatched"
    );
    let done = env.hub(
        "update_task",
        json!({"id": id, "agent": "mentor", "state": "completed", "text": "done"}),
    );
    assert_eq!(done["status"]["state"], "completed", "{done}");
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind LIKE 'lease_%'"
        )),
        ["0"]
    );
}

#[test]
fn a_context_at_its_hop_cap_fails_at_expiry_without_a_second_send() {
    let env = Env::new("hop-cap", &[("DISPATCH_MAX_HOPS", "1")]);
    let _d = env.dispatcher();
    let id = env.send();
    env.wait_prompts(1);
    env.claim(&id);
    wait_for("the failure", || env.state(&id) == "failed");
    assert!(env.message(&id).contains("hop cap"), "{}", env.message(&id));
    assert_eq!(
        env.prompts_to_mentor(),
        1,
        "no re-dispatch in a capped context"
    );
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind = 'lease_retry'"
        )),
        ["0"]
    );
}

#[test]
fn a_question_waiting_on_the_requester_is_never_swept() {
    let env = Env::new("question", &[]);
    let _d = env.dispatcher();
    let id = env.send();
    env.wait_prompts(1);
    env.claim(&id);
    let asked = env.hub(
        "update_task",
        json!({"id": id, "agent": "mentor", "state": "input-required", "text": "which one?"}),
    );
    assert_eq!(asked["status"]["state"], "input-required", "{asked}");
    std::thread::sleep(Duration::from_secs(5)); // two and a half lease lengths
    assert_eq!(env.state(&id), "input-required");
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind LIKE 'lease_%'"
        )),
        ["0"]
    );
}

#[test]
fn a_session_running_a_turn_keeps_the_task_alive_until_the_cap_and_then_it_is_stalled() {
    let env = Env::new("mid-turn", &[("DISPATCH_LEASE_MAX_AGE_SECS", "4")]);
    let _d = env.dispatcher();
    let id = env.send();
    env.wait_prompts(1);
    // only now does the session start its turn (a busy session would not be handed the task at all)
    std::fs::write(env.dir.join("active"), r#"{"data":{"ses_m1":{}}}"#).unwrap();
    env.claim(&id);
    std::thread::sleep(Duration::from_millis(3000)); // more than one lease length, still under the cap
    assert_eq!(
        env.state(&id),
        "working",
        "a mid-turn session keeps the lease alive"
    );
    wait_for("the stall", || env.state(&id) == "failed");
    assert!(
        env.message(&id).contains("session stalled"),
        "{}",
        env.message(&id)
    );
    assert_eq!(
        env.sql(&format!(
            "SELECT COUNT(*) FROM events WHERE task_id = '{id}' AND kind = 'lease_retry'"
        )),
        ["0"],
        "a stalled session is not retried"
    );
}
