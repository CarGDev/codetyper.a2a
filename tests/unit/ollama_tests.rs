use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn tags() -> String {
    json!({ "models": [
        { "name": "qwen3:27b", "size": 17_000_000_000u64 },
        { "name": "embeddinggemma:latest", "size": 621_000_000u64 },
        { "name": "oldchat:7b", "size": 4_000_000_000u64 },
    ] })
    .to_string()
}

fn show(name: &str) -> String {
    match name {
        "qwen3:27b" => json!({ "capabilities": ["completion", "tools"], "model_info": { "qwen3.context_length": 40960 } }),
        "embeddinggemma:latest" => json!({ "capabilities": ["embedding"], "model_info": { "gemma3.context_length": 2048 } }),
        _ => json!({ "capabilities": ["completion"] }),
    }
    .to_string()
}

/// A fake Ollama on a free port that answers `/api/tags` and `/api/show` until the test ends.
fn fake_ollama() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = match req.lines().next().unwrap_or("") {
                l if l.contains("/api/tags") => tags(),
                l if l.contains("/api/show") => show(
                    req.split("\"model\":\"")
                        .nth(1)
                        .and_then(|r| r.split('"').next())
                        .unwrap_or(""),
                ),
                _ => "{}".to_string(),
            };
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("a2a-ollama-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn urls_are_normalized() {
    assert_eq!(
        normalize_url("100.99.194.92").as_deref(),
        Some("http://100.99.194.92")
    );
    assert_eq!(
        normalize_url("http://h:11434/v1/").as_deref(),
        Some("http://h:11434")
    );
    assert_eq!(normalize_url("0.0.0.0:11434").as_deref(), Some(LOCAL_URL));
    assert_eq!(normalize_url("ftp://h"), None);
    assert_eq!(normalize_url("http://h/some/path"), None);
    assert_eq!(normalize_url("  "), None);
}

#[test]
fn provider_ids_come_from_the_host() {
    assert_eq!(provider_id(LOCAL_URL), "ollama");
    assert_eq!(provider_id("http://100.99.194.92"), "ollama-100-99-194-92");
    assert_eq!(
        provider_id("http://100.99.194.92:11434"),
        "ollama-100-99-194-92"
    );
    assert_eq!(provider_id("http://Box.lan:8080"), "ollama-box-lan-8080");
}

#[test]
fn capabilities_decide_chat_or_embedding() {
    let m = parse_model(
        "qwen3:27b",
        1,
        Some(&serde_json::from_str(&show("qwen3:27b")).unwrap()),
    );
    assert!(m.tools && !m.embedding);
    assert_eq!(m.context, Some(40960));
    let e = parse_model(
        "embeddinggemma:latest",
        1,
        Some(&serde_json::from_str(&show("embeddinggemma:latest")).unwrap()),
    );
    assert!(e.embedding && !e.tools);
    // no /api/show answer: guess from the name
    assert!(parse_model("nomic-embed-text", 1, None).embedding);
    assert!(parse_model("llama3", 1, None).tools);
}

#[test]
fn provider_keeps_only_tool_models_with_limits() {
    let models = vec![
        parse_model(
            "qwen3:27b",
            1,
            Some(&serde_json::from_str(&show("qwen3:27b")).unwrap()),
        ),
        parse_model(
            "embeddinggemma:latest",
            1,
            Some(&serde_json::from_str(&show("embeddinggemma:latest")).unwrap()),
        ),
    ];
    let p = provider_entry("http://h:11434", &models);
    assert_eq!(p["options"]["baseURL"], "http://h:11434/v1");
    assert_eq!(p["npm"], "@ai-sdk/openai-compatible");
    assert!(p["models"]["embeddinggemma:latest"].is_null());
    assert_eq!(
        p["models"]["qwen3:27b"]["limit"],
        json!({ "context": 40960, "output": 8192 })
    );
    assert_eq!(
        p["models"]["qwen3:27b"]["cost"],
        json!({ "input": 0, "output": 0 })
    );
}

#[test]
fn merge_adds_missing_and_keeps_user_edits() {
    let ours = provider_entry(
        "http://h:11434",
        &[
            Model {
                name: "a".into(),
                size: 1,
                context: None,
                tools: true,
                embedding: false,
            },
            Model {
                name: "b".into(),
                size: 1,
                context: None,
                tools: true,
                embedding: false,
            },
        ],
    );
    let mut theirs = json!({ "name": "My box", "options": { "baseURL": "http://custom/v1" }, "models": { "a": { "name": "Mine" } } });
    assert!(merge_provider(&mut theirs, &ours));
    assert_eq!(theirs["name"], "My box");
    assert_eq!(theirs["options"]["baseURL"], "http://custom/v1");
    assert_eq!(theirs["models"]["a"]["name"], "Mine");
    assert_eq!(theirs["models"]["b"]["name"], "b");
    assert!(
        !merge_provider(&mut theirs, &ours),
        "second merge changes nothing"
    );
}

#[test]
fn discovery_reads_the_fake_server() {
    let url = fake_ollama();
    let (base, models) = discover(&url).unwrap();
    assert_eq!(base, url);
    assert_eq!(models.len(), 3);
    assert!(
        models
            .iter()
            .find(|m| m.name == "embeddinggemma:latest")
            .unwrap()
            .embedding
    );
    assert!(
        !models
            .iter()
            .find(|m| m.name == "oldchat:7b")
            .unwrap()
            .tools
    );
}

#[test]
fn an_unreachable_host_is_an_error_not_a_panic() {
    assert!(discover("http://127.0.0.1:1").is_err());
}

#[test]
fn saved_hosts_round_trip_and_dedupe() {
    let root = tmp("hosts");
    assert!(load_hosts(&root).is_empty());
    save_hosts(&root, &["http://a:1".to_string()]).unwrap();
    assert_eq!(load_hosts(&root), vec!["http://a:1".to_string()]);
    let all = hosts_to_check(
        &["http://a:1".into()],
        &["http://a:1".into(), "http://b".into()],
        Some("b:11434"),
    );
    assert_eq!(
        all,
        vec![
            LOCAL_URL.to_string(),
            "http://a:1".into(),
            "http://b".into(),
            "http://b:11434".into()
        ]
    );
}

#[test]
fn urls_from_args_collects_repeats_and_rejects_bad() {
    let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        urls_from_args(&a(&[
            "--ollama-url",
            "h1",
            "--yes",
            "--ollama-url",
            "http://h2:9"
        ]))
        .unwrap(),
        vec!["http://h1", "http://h2:9"]
    );
    assert!(urls_from_args(&a(&["--ollama-url"])).is_err());
    assert!(urls_from_args(&a(&["--ollama-url", "ftp://x"])).is_err());
}

#[test]
fn write_is_idempotent_and_backs_up() {
    let root = tmp("write");
    let p = vec![(
        "ollama-x".to_string(),
        provider_entry(
            "http://x:1",
            &[Model {
                name: "a".into(),
                size: 1,
                context: None,
                tools: true,
                embedding: false,
            }],
        ),
    )];
    std::fs::write(
        root.join("opencode.jsonc"),
        r#"{"default_agent":"orchestrator"}"#,
    )
    .unwrap();
    assert!(write_providers(&root, &p).unwrap().contains("written"));
    assert!(root.join("opencode.jsonc.bak-a2a-ollama").exists());
    let once = std::fs::read_to_string(root.join("opencode.jsonc")).unwrap();
    assert!(once.contains("default_agent") && once.contains("ollama-x"));
    assert_eq!(write_providers(&root, &p).unwrap(), "");
    assert_eq!(
        std::fs::read_to_string(root.join("opencode.jsonc")).unwrap(),
        once
    );
}

#[test]
fn a_file_with_comments_is_not_rewritten() {
    let root = tmp("comments");
    let text = "{\n // mine\n \"a\": 1,\n}\n";
    std::fs::write(root.join("opencode.jsonc"), text).unwrap();
    let p = vec![("ollama".to_string(), json!({}))];
    assert!(
        write_providers(&root, &p)
            .unwrap()
            .contains("left untouched")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("opencode.jsonc")).unwrap(),
        text
    );
}

#[test]
fn no_ollama_does_nothing_and_a_dead_host_is_one_line() {
    let root = tmp("setup");
    assert!(setup_with(&root, &["--no-ollama".to_string()], None).is_empty());
    assert!(!root.join("opencode.jsonc").exists());
    let lines = setup_with(
        &root,
        &["--ollama-url".to_string(), "http://127.0.0.1:1".to_string()],
        None,
    );
    assert!(
        lines.iter().any(|l| l.contains("127.0.0.1:1 unreachable")),
        "{lines:?}"
    );
}
