//! End-to-end test of the hub: two separate hub processes ("tabs") sharing one database.
//! Run: `codetypera2a e2e-test` (also driven by `cargo test` through tests/e2e.rs).
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Client {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    n: u64,
}

impl Client {
    fn spawn(db: &str, agents: &str) -> Client {
        let exe = std::env::current_exe().expect("current_exe");
        let mut child = Command::new(exe)
            .arg("hub")
            .env("A2A_DB", db)
            .env("A2A_AGENT_DIR", agents)
            .env("A2A_NO_DISPATCHER", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn hub");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            stdin,
            out,
            n: 0,
        }
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        let req = json!({ "jsonrpc": "2.0", "id": self.n, "method": method, "params": params });
        writeln!(self.stdin, "{req}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("hub reply is JSON")
    }

    /// (is_error, structured result or error text)
    fn call(&mut self, name: &str, args: Value) -> (bool, Value) {
        let r =
            self.rpc("tools/call", json!({ "name": name, "arguments": args }))["result"].clone();
        let v = if r["structuredContent"].is_null() {
            r["content"][0]["text"].clone()
        } else {
            r["structuredContent"].clone()
        };
        (r["isError"].as_bool().unwrap_or(false), v)
    }

    fn close(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run() -> i32 {
    let dir = std::env::temp_dir().join(format!("a2a-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let agents = dir.join("agent");
    std::fs::create_dir_all(&agents).unwrap();
    for n in ["debugger", "mentor", "qa-tester"] {
        std::fs::write(
            agents.join(format!("{n}.md")),
            format!("---\ndescription: {n} agent\nmode: primary\n---\nbody\n"),
        )
        .unwrap();
    }
    let db = dir.join("hub.db").display().to_string();
    let agents = agents.display().to_string();

    let mut fails = 0;
    let mut ok = |c: bool, m: &str| {
        println!("{} {m}", if c { "PASS" } else { "FAIL" });
        if !c {
            fails += 1;
        }
    };

    let mut a = Client::spawn(&db, &agents);
    let mut b = Client::spawn(&db, &agents); // two separate processes = two tabs

    let init = a.rpc("initialize", json!({ "protocolVersion": "2025-06-18" }));
    ok(
        init["result"]["serverInfo"]["name"] == "a2a-hub",
        "initialize",
    );
    let tl = a.rpc("tools/list", json!({}));
    ok(
        tl["result"]["tools"].as_array().map(Vec::len)
            == Some(crate::targets::allow::A2A_TOOLS.len()),
        "tools/list = every tool of the allow list",
    );
    let agents_v = a.call("list_agents", json!({ "query": "debugger" })).1;
    ok(
        agents_v["agents"]
            .as_array()
            .is_some_and(|l| l.iter().any(|c| c["name"] == "debugger")),
        "agent cards auto-seeded",
    );

    let t = a.call("send_message", json!({ "from": "brain", "to": "debugger", "text": "find the bug in X", "contextId": "ctx1" })).1;
    ok(
        t["state"] == "submitted" && t["contextId"] == "ctx1",
        "A creates task (submitted)",
    );
    let id = t["id"].as_str().unwrap_or("").to_string();

    let inbox = b.call("inbox", json!({ "agent": "debugger" })).1;
    ok(
        inbox["count"] == 1 && inbox["tasks"][0]["id"] == id,
        "B (other process) sees it in inbox",
    );
    ok(
        b.call(
            "update_task",
            json!({ "id": id, "agent": "mentor", "state": "working" }),
        )
        .0,
        "non-assignee update rejected",
    );
    let w = b
        .call(
            "update_task",
            json!({ "id": id, "agent": "debugger", "state": "working", "text": "on it" }),
        )
        .1;
    ok(w["state"] == "working", "assignee claims -> working");
    let q = b.call("update_task", json!({ "id": id, "agent": "debugger", "state": "input-required", "text": "which env?" })).1;
    ok(q["state"] == "input-required", "assignee asks question");

    let rq = a
        .call("inbox", json!({ "agent": "brain", "as": "requester" }))
        .1;
    ok(
        rq["count"] == 1 && rq["tasks"][0]["state"] == "input-required",
        "requester inbox shows question",
    );
    ok(
        a.call("inbox", json!({ "agent": "brain", "as": "requester" }))
            .1["count"]
            == 0,
        "requester inbox marks seen",
    );

    let re = a
        .call(
            "send_message",
            json!({ "from": "brain", "taskId": id, "text": "prod" }),
        )
        .1;
    ok(re["state"] == "submitted", "requester reply re-opens task");

    let fin = b
        .call(
            "update_task",
            json!({
                "id": id, "agent": "debugger", "state": "completed", "text": "done",
                "artifact": { "name": "report", "text": "root cause: null deref at a.js:10" },
            }),
        )
        .1;
    ok(
        fin["state"] == "completed",
        "assignee completes with artifact",
    );
    let rf = a
        .call("inbox", json!({ "agent": "brain", "as": "requester" }))
        .1;
    let read = a.call("get_task", json!({ "id": id })).1;
    ok(
        rf["count"] == 1
            && read["artifacts"][0]["parts"][0]["text"]
                .as_str()
                .is_some_and(|t| t.contains("null deref")),
        "requester receives artifact",
    );
    ok(
        b.call(
            "update_task",
            json!({ "id": id, "agent": "debugger", "state": "working" }),
        )
        .0,
        "terminal task is immutable",
    );
    ok(
        a.call(
            "send_message",
            json!({ "from": "brain", "taskId": id, "text": "more" }),
        )
        .0,
        "reply to terminal task rejected",
    );

    let t2 = a
        .call(
            "send_message",
            json!({ "from": "brain", "to": "any", "text": "anyone", "referenceTaskIds": [id] }),
        )
        .1;
    ok(
        b.call("inbox", json!({ "agent": "qa-tester" })).1["count"] == 1,
        "'any' task visible to any agent",
    );
    let t2id = t2["id"].as_str().unwrap_or("").to_string();
    ok(
        !a.call("claim_task", json!({ "id": t2id, "agent": "qa-tester" }))
            .0,
        "first claim of an 'any' task wins",
    );
    ok(
        b.call("claim_task", json!({ "id": t2id, "agent": "mentor" }))
            .0,
        "second claim of the same task is refused",
    );
    ok(
        b.call("inbox", json!({ "agent": "mentor" })).1["count"] == 0,
        "claimed task leaves the loser's inbox",
    );
    ok(
        a.call(
            "cancel_task",
            json!({ "id": t2id, "agent": "brain", "reason": "nvm" }),
        )
        .1["state"]
            == "canceled",
        "cancel works",
    );
    ok(
        a.call("list_tasks", json!({ "contextId": "ctx1" })).1["count"] == 1,
        "list_tasks by contextId",
    );
    ok(
        a.call("send_message", json!({ "from": "x" })).0,
        "validation error returned as isError",
    );

    // Across two processes: a worker that only knows its own name finds its task, asks, is answered, and its typed
    // result reaches the requester without the worker ever naming one.
    let sent = a.call("send_message", json!({ "from": "brain", "to": "qa-tester", "text": "check the login page", "contextId": "ctx2" })).1;
    let mine = b
        .call("get_current_task", json!({ "agent": "qa-tester" }))
        .1;
    ok(
        mine["current"]["task"]["id"] == sent["id"] && mine["current"]["requester"] == "brain",
        "a worker recovers its task and requester from the hub",
    );
    let asked = b.call("ask_question", json!({ "agent": "qa-tester", "question": "Staging or production?", "options": [{ "id": "staging", "label": "Staging" }] })).1;
    ok(
        asked["state"] == "input-required",
        "a structured question parks the task",
    );
    let open = a.call("get_questions", json!({ "agent": "brain" })).1;
    ok(
        open["count"] == 1,
        "the requester's process sees the pending question",
    );
    let answered = a.call("answer_question", json!({ "from": "brain", "questionId": open["questions"][0]["id"], "optionId": "staging" })).1;
    ok(
        answered["state"] == "submitted",
        "the answer reopens the task for the asker",
    );
    let done = b
        .call(
            "report_task_result",
            json!({ "agent": "qa-tester", "outcome": "completed", "summary": "login works" }),
        )
        .1;
    ok(
        done["state"] == "completed" && done["routedTo"] == "brain",
        "a typed result is routed to the requester by the hub",
    );
    let notices = a
        .call("inbox", json!({ "agent": "brain", "as": "requester" }))
        .1;
    ok(
        notices["tasks"]
            .as_array()
            .is_some_and(|l| l.iter().any(|n| n["id"] == sent["id"])),
        "the result is in the requester's inbox",
    );

    a.close();
    b.close();
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "{}",
        if fails > 0 {
            format!("{fails} FAILED")
        } else {
            "ALL PASSED".to_string()
        }
    );
    i32::from(fails > 0)
}
