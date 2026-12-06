//! Task leases on the hub: `claim_task` starts one, `heartbeat_task` lets only the owner renew it,
//! and a heartbeat changes nothing else about the task.
use super::*;
use crate::hub::lease_ops::lease_secs;

const HEARTBEAT_DESCRIPTION: &str = "Claiming owner only: renew the lease on a task you are still working on. Call this about every 15 s while you work (or update the task): when the lease runs out the dispatcher re-dispatches the task once and then fails it with 'lease expired'. The lease is advisory until the dispatcher's sweep acts: a heartbeat on an already expired lease still renews it, as long as the task has not been re-dispatched or failed yet. Changes nothing else (not even version or updated_at); rejected for finished tasks, tasks waiting on the requester (input-required, auth-required) and tasks you did not claim.";

fn hub(name: &str) -> (Hub, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-lease-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    (hub, dir)
}

fn args(v: Value) -> Args {
    v.as_object().unwrap().clone()
}

fn call(hub: &Hub, tool: &str, v: Value) -> Result<Value, String> {
    hub.call(tool, &args(v))
        .unwrap_or_else(|| panic!("no such tool: {tool}"))
}

fn sent_to_any(hub: &Hub) -> String {
    let task = call(
        hub,
        "send_message",
        json!({"from": "orchestrator", "to": "any", "text": "do it", "directory": "/tmp/p"}),
    )
    .unwrap();
    task["id"].as_str().unwrap().to_string()
}

fn claimed(hub: &Hub, agent: &str) -> (String, Value) {
    let id = sent_to_any(hub);
    let task = call(hub, "claim_task", json!({"id": id, "agent": agent})).unwrap();
    (id, task)
}

fn lease(hub: &Hub, id: &str) -> Option<String> {
    hub.conn
        .query_row(
            "SELECT lease_expires_at FROM tasks WHERE id = ?",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

/// Everything a heartbeat must leave alone.
fn frozen(hub: &Hub, id: &str) -> (String, Option<String>, String, String, i64, String, String) {
    hub.conn
        .query_row(
            "SELECT state, claimed_by, artifacts, history, version, updated_at, to_agent FROM tasks WHERE id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .unwrap()
}

fn now_ms() -> i64 {
    db::parse_ms(&db::now())
}

/// A lease started after `since_ms` ends one lease period after its start: between `since_ms` + period and now +
/// period. Both bounds come from the same clock the hub uses, so there is no guessed tolerance.
fn is_fresh_lease(stamp: &str, since_ms: i64) -> bool {
    let period_ms = lease_secs() as i64 * 1000;
    let end = db::parse_ms(stamp);
    end >= since_ms + period_ms && end <= now_ms() + period_ms
}

fn expire(hub: &Hub, id: &str) {
    hub.conn
        .execute(
            "UPDATE tasks SET lease_expires_at = '2000-01-01T00:00:00.000Z' WHERE id = ?",
            [id],
        )
        .unwrap();
}

#[test]
fn claiming_a_task_starts_a_lease_of_one_period() {
    let since_ms = now_ms();
    let (hub, dir) = hub("claim");
    let (id, task) = claimed(&hub, "build");
    let stamp = lease(&hub, &id).expect("the claim sets a lease");
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    assert_eq!(task["leaseExpiresAt"], json!(stamp));
    let got = call(&hub, "get_task", json!({"id": id})).unwrap();
    assert_eq!(got["leaseExpiresAt"], json!(stamp));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_task_without_a_lease_reports_null() {
    let (hub, dir) = hub("nolease");
    let id = sent_to_any(&hub);
    let got = call(&hub, "get_task", json!({"id": id})).unwrap();
    assert!(
        got.get("leaseExpiresAt").is_some_and(Value::is_null),
        "{got}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_owner_renews_the_lease() {
    let since_ms = now_ms();
    let (hub, dir) = hub("renew");
    let (id, _) = claimed(&hub, "build");
    expire(&hub, &id);
    let task = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap();
    let stamp = lease(&hub, &id).unwrap();
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    assert_eq!(task["leaseExpiresAt"], json!(stamp));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_changes_nothing_but_the_lease() {
    let (hub, dir) = hub("frozen");
    let (id, _) = claimed(&hub, "build");
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "text": "progress",
               "artifact": {"name": "notes", "text": "partial"}}),
    )
    .unwrap();
    expire(&hub, &id);
    let before = frozen(&hub, &id);
    call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap();
    assert_eq!(frozen(&hub, &id), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_claiming_owner_may_renew() {
    let (hub, dir) = hub("owner");
    let (id, _) = claimed(&hub, "build");
    expire(&hub, &id);
    let before = (lease(&hub, &id), frozen(&hub, &id));
    for stranger in ["other", "orchestrator", "any"] {
        let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": stranger})).unwrap_err();
        assert_eq!(
            err,
            format!(
                "task {id} is claimed by 'build', not '{stranger}'; only the owner may renew its lease"
            )
        );
    }
    let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": ""})).unwrap_err();
    assert_eq!(err, "'agent' is required");
    assert_eq!((lease(&hub, &id), frozen(&hub, &id)), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unclaimed_unknown_or_malformed_heartbeat_is_rejected() {
    let (hub, dir) = hub("reject");
    let id = sent_to_any(&hub);
    let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap_err();
    assert_eq!(
        err,
        format!("task {id} is not claimed yet: call claim_task first")
    );
    assert!(lease(&hub, &id).is_none());
    let err = call(
        &hub,
        "heartbeat_task",
        json!({"id": "nope", "agent": "build"}),
    )
    .unwrap_err();
    assert_eq!(err, "task not found: nope");
    let missing = |v: Value| call(&hub, "heartbeat_task", v).unwrap_err();
    assert_eq!(missing(json!({"agent": "build"})), "'id' is required");
    assert_eq!(missing(json!({"id": id})), "'agent' is required");
    assert_eq!(
        missing(json!({"id": 7, "agent": "build"})),
        "'id' is required"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_after_the_task_ended_is_rejected_and_revives_nothing() {
    let (hub, dir) = hub("ended");
    for end in ["completed", "failed", "canceled", "rejected"] {
        let (id, _) = claimed(&hub, "build");
        hub.conn
            .execute(
                "UPDATE tasks SET state = ?, lease_expires_at = NULL WHERE id = ?",
                params![end, id],
            )
            .unwrap();
        let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap_err();
        assert_eq!(
            err,
            format!("task {id} is {end} (terminal); there is no lease to renew"),
            "{end}"
        );
        assert!(lease(&hub, &id).is_none(), "{end}");
        assert_eq!(frozen(&hub, &id).0, end);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_task_waiting_on_the_requester_holds_no_lease_to_renew() {
    let (hub, dir) = hub("waiting");
    for waiting in ["input-required", "auth-required"] {
        let (id, _) = claimed(&hub, "build");
        call(
            &hub,
            "update_task",
            json!({"id": id, "agent": "build", "state": waiting, "text": "which one?"}),
        )
        .unwrap();
        let before = (lease(&hub, &id), frozen(&hub, &id));
        let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap_err();
        assert_eq!(
            err,
            format!(
                "task {id} is {waiting} and waits on the requester; it holds no lease to renew"
            )
        );
        assert_eq!((lease(&hub, &id), frozen(&hub, &id)), before);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_catalog_lists_heartbeat_task_with_required_id_and_agent() {
    let list = tools();
    let entry = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "heartbeat_task")
        .expect("heartbeat_task is in the catalog");
    assert_eq!(entry["name"], "heartbeat_task");
    assert_eq!(entry["inputSchema"]["required"], json!(["id", "agent"]));
    assert_eq!(
        {
            let mut keys: Vec<_> = entry["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            keys.sort();
            keys
        },
        ["agent", "id"]
    );
    assert_eq!(entry["description"], HEARTBEAT_DESCRIPTION);
    let (hub, dir) = hub("catalog");
    assert!(hub.call("not_a_tool", &Args::new()).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

fn retried(hub: &Hub, id: &str) -> i64 {
    hub.conn
        .query_row("SELECT lease_retried FROM tasks WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

fn update(hub: &Hub, id: &str, agent: &str, extra: Value) -> Result<Value, String> {
    let mut a = json!({"id": id, "agent": agent, "text": "progress"});
    a.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    call(hub, "update_task", a)
}

#[test]
fn an_owner_update_while_working_renews_the_lease() {
    let since_ms = now_ms();
    let (hub, dir) = hub("update-renews");
    let (id, _) = claimed(&hub, "build");
    expire(&hub, &id);
    update(&hub, &id, "build", json!({})).unwrap();
    let stamp = lease(&hub, &id).expect("the lease is renewed");
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn moving_back_to_working_after_a_question_starts_a_fresh_lease() {
    let since_ms = now_ms();
    let (hub, dir) = hub("resume");
    let (id, _) = claimed(&hub, "build");
    update(&hub, &id, "build", json!({"state": "input-required"})).unwrap();
    assert_eq!(lease(&hub, &id), None);
    update(&hub, &id, "build", json!({"state": "working"})).unwrap();
    let stamp = lease(&hub, &id).expect("a resumed task is leased again");
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_first_update_of_a_task_sent_by_name_starts_a_lease() {
    let since_ms = now_ms();
    let (hub, dir) = hub("named");
    let task = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "go", "directory": "/tmp/p"}),
    )
    .unwrap();
    let id = task["id"].as_str().unwrap().to_string();
    assert_eq!(lease(&hub, &id), None);
    update(&hub, &id, "build", json!({})).unwrap();
    assert_eq!(frozen(&hub, &id).0, "working");
    let stamp = lease(&hub, &id).expect("submitted -> working is leased");
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn leaving_the_working_states_clears_the_lease_and_nothing_else() {
    let (hub, dir) = hub("clear");
    for next in [
        "input-required",
        "auth-required",
        "completed",
        "failed",
        "canceled",
        "rejected",
    ] {
        let (id, _) = claimed(&hub, "build");
        hub.conn
            .execute("UPDATE tasks SET lease_retried = 1 WHERE id = ?", [&id])
            .unwrap();
        update(&hub, &id, "build", json!({"state": next})).unwrap();
        assert_eq!(lease(&hub, &id), None, "{next}");
        assert_eq!(retried(&hub, &id), 1, "{next}: the retry count is kept");
        assert_eq!(frozen(&hub, &id).0, next);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_update_never_resets_the_retry_count() {
    let (hub, dir) = hub("retry-kept");
    let (id, _) = claimed(&hub, "build");
    hub.conn
        .execute("UPDATE tasks SET lease_retried = 1 WHERE id = ?", [&id])
        .unwrap();
    update(&hub, &id, "build", json!({})).unwrap();
    update(&hub, &id, "build", json!({"state": "input-required"})).unwrap();
    update(&hub, &id, "build", json!({"state": "working"})).unwrap();
    assert_eq!(retried(&hub, &id), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_update_leaves_the_lease_alone() {
    let (hub, dir) = hub("refused");
    let (id, _) = claimed(&hub, "build");
    expire(&hub, &id);
    let before = (lease(&hub, &id), retried(&hub, &id), frozen(&hub, &id));
    assert!(update(&hub, &id, "other", json!({})).is_err());
    assert!(update(&hub, &id, "orchestrator", json!({"state": "completed"})).is_err());
    let conflict = update(&hub, &id, "build", json!({"expectedVersion": 999}));
    assert!(conflict.unwrap_err().contains("version conflict"));
    assert_eq!(
        (lease(&hub, &id), retried(&hub, &id), frozen(&hub, &id)),
        before
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_on_an_expired_but_unswept_lease_still_renews() {
    let since_ms = now_ms();
    let (hub, dir) = hub("advisory");
    let (id, _) = claimed(&hub, "build");
    expire(&hub, &id);
    assert!(lease(&hub, &id).unwrap() < db::now(), "the lease ran out");
    call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap();
    let stamp = lease(&hub, &id).unwrap();
    assert!(is_fresh_lease(&stamp, since_ms), "{stamp}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_after_a_sweep_like_failure_is_an_error_and_changes_nothing() {
    let (hub, dir) = hub("swept");
    let (id, _) = claimed(&hub, "build");
    hub.conn
        .execute(
            "UPDATE tasks SET state = 'failed', lease_retried = 1, lease_expires_at = NULL, version = version + 1 WHERE id = ?",
            [&id],
        )
        .unwrap();
    let before = (lease(&hub, &id), retried(&hub, &id), frozen(&hub, &id));
    let err = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"})).unwrap_err();
    assert_eq!(
        err,
        format!("task {id} is failed (terminal); there is no lease to renew")
    );
    assert_eq!(
        (lease(&hub, &id), retried(&hub, &id), frozen(&hub, &id)),
        before
    );
    let _ = std::fs::remove_dir_all(&dir);
}
