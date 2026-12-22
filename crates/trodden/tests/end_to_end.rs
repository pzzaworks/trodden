//! Runs the built program on recorded sessions, from the survey to a sign that went stale.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

fn trodden(home: &Path, repo: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trodden")).env_clear().env("HOME", home).env("PATH", std::env::var_os("PATH").unwrap()).arg("--repo").arg(repo).args(args).output().unwrap()
}

/// A Claude Code transcript in which each call is followed by its answer.
fn record(home: &Path, repo: &Path, id: &str, calls: &[(&str, Value, &str, bool)]) {
    let slug: String = repo.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let folder = home.join(".claude/projects").join(slug);
    std::fs::create_dir_all(&folder).unwrap();
    let mut lines = vec![json!({ "type": "user", "cwd": repo, "message": { "role": "user", "content": "Look at src/auth.js" } })];
    for (at, (name, input, answer, error)) in calls.iter().enumerate() {
        let id = format!("call{at}");
        lines.push(json!({ "type": "assistant", "cwd": repo, "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }));
        lines.push(json!({ "type": "user", "cwd": repo, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": answer, "is_error": error }] } }));
    }
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(folder.join(format!("{id}.jsonl")), text.join("\n")).unwrap();
}

#[test]
fn a_shared_guess_becomes_a_sign_that_is_checked() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    for file in ["gatekeeper.mjs", "start.mjs"] {
        std::fs::write(repo.join(file), "x\n").unwrap();
    }
    let open = |file: &str| json!({ "file_path": repo.join(file) });
    record(home.path(), &repo, "one", &[("Read", open("src/auth.js"), "File does not exist.", true), ("Read", open("gatekeeper.mjs"), "x", false)]);
    record(home.path(), &repo, "two", &[("Glob", json!({ "pattern": "src/auth.js" }), "No files found", false), ("Read", open("gatekeeper.mjs"), "x", false)]);
    record(home.path(), &repo, "three", &[("Read", open("start.mjs"), "x", false)]);

    let survey = trodden(home.path(), &repo, &["survey", "--json"]);
    let survey: Value = serde_json::from_slice(&survey.stdout).unwrap();
    assert_eq!(survey["sessions"], 3);
    assert_eq!(survey["lines"].as_array().unwrap().len(), 1);
    assert_eq!((&survey["lines"][0]["wanted"], &survey["lines"][0]["landing"]), (&json!("src/auth.js"), &json!("gatekeeper.mjs")));

    let nudge = |payload: Value| -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_trodden"))
            .env_clear().env("HOME", home.path()).args(["nudge", "--agent", "claude"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.to_string().as_bytes()).unwrap();
        let said = child.wait_with_output().unwrap().stdout;
        let said: Value = serde_json::from_slice(&said).unwrap_or_default();
        said["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()
    };
    let start = nudge(json!({ "hook_event_name": "SessionStart", "cwd": repo }));
    assert!(start.contains("- `gatekeeper.mjs` (not `src/auth.js`)"), "{start}");
    // Another spelling of the same question gets the same answer.
    let failed = |path: &str| nudge(json!({ "hook_event_name": "PostToolUseFailure", "cwd": repo, "tool_name": "Read", "tool_input": open(path), "error": "File does not exist." }));
    assert_eq!(failed("lib/Auth.ts"), "- For `lib/Auth.ts`, earlier sessions ended up in `gatekeeper.mjs`.");
    assert_eq!(failed("src/start.ts"), "- `src/start.ts` is not there; this project has `start.mjs`.");
    assert_eq!(failed("src/nowhere.ts"), "");

    let notes = repo.join("NOTES.md");
    let file = notes.to_str().unwrap();
    std::fs::write(&notes, "# Notes\n\nKeep me.\n").unwrap();
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    let first = std::fs::read_to_string(&notes).unwrap();
    assert!(first.starts_with("# Notes\n\nKeep me.\n") && first.contains("`gatekeeper.mjs` (not `src/auth.js`)"), "{first}");
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), first, "writing twice changes nothing");

    assert!(trodden(home.path(), &repo, &["check", file]).status.success());
    std::fs::rename(repo.join("gatekeeper.mjs"), repo.join("moved.mjs")).unwrap();
    let stale = trodden(home.path(), &repo, &["check", file]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stdout).contains("gatekeeper.mjs is gone"));
}
