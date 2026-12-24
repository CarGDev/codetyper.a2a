//! Agent cards carry the skills of the agent's file, also when an older release stored the card without them.
use super::*;

fn setup(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-skills-card-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    std::fs::write(
        dir.join("agents/build.md"),
        "---\ndescription: b\nskills:\n  - build\n---\nbody\n",
    )
    .unwrap();
    dir
}

fn skills_of(hub: &Hub, agent: &str) -> Value {
    let card: String = hub
        .conn
        .query_row("SELECT card FROM agents WHERE name = ?", [agent], |r| {
            r.get(0)
        })
        .unwrap();
    serde_json::from_str::<Value>(&card).unwrap()["skills"].clone()
}

#[test]
fn a_seeded_card_lists_the_skills_of_its_file() {
    let dir = setup("fresh");
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    assert_eq!(skills_of(&hub, "build"), json!(["build"]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_card_an_older_release_seeded_picks_up_its_skills_and_a_registered_card_is_left_alone() {
    let dir = setup("upgrade");
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    hub.conn
        .execute_batch(
            r#"UPDATE agents SET card = '{"name":"build","skills":[],"source":"agent-file"}' WHERE name = 'build';
               INSERT INTO agents (name, card, status, created_at, updated_at)
               VALUES ('mine', '{"name":"mine","skills":["own"],"source":"registered"}', 'active', 't', 't');"#,
        )
        .unwrap();
    std::fs::write(
        dir.join("agents/mine.md"),
        "---\ndescription: m\nskills:\n  - from-file\n---\n",
    )
    .unwrap();
    drop(hub);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    assert_eq!(skills_of(&hub, "build"), json!(["build"]));
    assert_eq!(skills_of(&hub, "mine"), json!(["own"]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_registration_keeps_only_clean_skills() {
    let dir = setup("register");
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    let args =
        json!({"name": "helper", "description": "h", "skills": ["ok", "not ok", 3, "x\u{7}"]});
    hub.call("register_agent", args.as_object().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(skills_of(&hub, "helper"), json!(["ok"]));
    let _ = std::fs::remove_dir_all(&dir);
}
