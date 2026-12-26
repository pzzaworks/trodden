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

/// What the hook tells Claude Code about one event.
fn nudge(home: &Path, payload: Value) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_trodden"))
        .env_clear().env("HOME", home).env("PATH", std::env::var_os("PATH").unwrap()).args(["nudge", "--agent", "claude"])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.to_string().as_bytes()).unwrap();
    let said = child.wait_with_output().unwrap().stdout;
    let said: Value = serde_json::from_slice(&said).unwrap_or_default();
    said["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()
}

fn git(repo: &Path, args: &[&str]) {
    let run = Command::new("git").env("GIT_CONFIG_GLOBAL", "/dev/null").arg("-C").arg(repo).args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]).args(args).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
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

    let nudge = |payload: Value| nudge(home.path(), payload);
    let start = nudge(json!({ "hook_event_name": "SessionStart", "cwd": repo }));
    assert!(start.contains("- `gatekeeper.mjs` (not `src/auth.js`; 2 sessions)"), "{start}");
    // Another spelling of the same question gets the same answer.
    let failed = |path: &str| nudge(json!({ "hook_event_name": "PostToolUseFailure", "cwd": repo, "tool_name": "Read", "tool_input": open(path), "error": "File does not exist." }));
    assert_eq!(failed("lib/Auth.ts"), "- For `lib/Auth.ts`, earlier sessions ended up in `gatekeeper.mjs`.");
    assert_eq!(failed("src/start.ts"), "- `src/start.ts` is not there; this project has `start.mjs`.");
    assert_eq!(failed("src/nowhere.ts"), "");

    // The signs are kept for a day, without those that no longer hold.
    let logs = (home.path().join(".claude"), home.path().join("away"));
    std::fs::rename(&logs.0, &logs.1).unwrap();
    let again = || nudge(json!({ "hook_event_name": "SessionStart", "cwd": repo }));
    assert_eq!(again(), start);
    std::fs::create_dir(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/auth.js"), "").unwrap();
    assert_eq!(again(), "", "the guess is right now");
    std::fs::remove_dir_all(repo.join("src")).unwrap();
    std::fs::rename(&logs.1, &logs.0).unwrap();

    let notes = repo.join("NOTES.md");
    let file = notes.to_str().unwrap();
    std::fs::write(&notes, "# Notes\n\nKeep me.\n").unwrap();
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    let first = std::fs::read_to_string(&notes).unwrap();
    assert!(first.starts_with("# Notes\n\nKeep me.\n") && first.contains("`gatekeeper.mjs` (not `src/auth.js`; 2 sessions)"), "{first}");
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), first, "writing twice changes nothing");

    assert!(trodden(home.path(), &repo, &["check", file]).status.success());
    std::fs::rename(repo.join("gatekeeper.mjs"), repo.join("moved.mjs")).unwrap();
    let stale = trodden(home.path(), &repo, &["check", file]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stdout).contains("gatekeeper.mjs is gone"));
}

#[test]
fn a_repeated_command_mistake_is_learned_without_its_arguments() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    let scripts = |text: &str| std::fs::write(repo.join("package.json"), text).unwrap();
    scripts(r#"{"scripts":{"test:unit":"node --test","lint":"x"}}"#);
    let run = |command: &str| ("Bash", json!({ "command": command }));
    let missing = "Exit code 1\nnpm error Missing script: \"test\"";
    let session = |id: &str, calls: &[(&str, &str, bool)]| {
        let calls: Vec<_> = calls.iter().map(|(command, text, error)| (run(command).0, run(command).1, *text, *error)).collect();
        record(home.path(), &repo, id, &calls);
    };
    session("one", &[("API_TOKEN=hunter2 npm test -- --key=hunter2", missing, true), ("API_TOKEN=hunter2 pnpm test:unit --key hunter2", "5 passed", false)]);
    // A failing test is no wrong command, and one session is no habit.
    session("two", &[("npm run lint", "Exit code 1\n3 errors", true), ("pnpm test:unit", "ok", false), ("yarn lint", "command not found: yarn", true), ("npm run lint", "ok", false)]);
    let survey = || String::from_utf8(trodden(home.path(), &repo, &["survey"]).stdout).unwrap();
    assert!(survey().contains("No guess was made by 2 or more sessions. --min 1 shows the one that fewer than 2 made.\n"), "{}", survey());

    session("three", &[("npm test 2>&1 | tail -5", missing, false), ("cat package.json", "{}", false), ("pnpm run test:unit", "5 passed", false)]);
    assert!(survey().contains("  2x  npm test\n      -> pnpm test:unit  "), "{}", survey());

    let failed = |command: &str, error: &str| nudge(home.path(), json!({ "hook_event_name": "PostToolUseFailure", "cwd": repo, "tool_name": "Bash", "tool_input": { "command": command }, "error": error }));
    assert_eq!(failed("npm test", missing), "- `npm test` does not work here; earlier sessions ran `pnpm test:unit` instead.");
    assert_eq!(failed("npm test", "Exit code 1\n1 test failed"), "");

    let notes = repo.join("NOTES.md");
    let file = notes.to_str().unwrap();
    let text = || std::fs::read_to_string(&notes).unwrap();
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    assert!(text().contains("- Run `pnpm test:unit` (not `npm test`; 2 sessions)\n") && !text().contains("hunter2") && !text().contains("yarn"), "{}", text());
    let kept = home.path().join(".local/share/agent-sessions/trodden-signs");
    assert!(std::fs::read_dir(kept).unwrap().all(|file| !std::fs::read_to_string(file.unwrap().path()).unwrap().contains("hunter2")));
    assert!(trodden(home.path(), &repo, &["check", file]).status.success());

    // The script goes, and with it the sign: first reported, then dropped.
    scripts(r#"{"scripts":{"test:all":"node --test"}}"#);
    let stale = trodden(home.path(), &repo, &["check", file]);
    assert_eq!((stale.status.code(), String::from_utf8_lossy(&stale.stdout).as_ref()), (Some(1), "pnpm test:unit is gone\n"));
    assert_eq!(failed("npm test", missing), "", "a kept sign expires too");
    assert!(trodden(home.path(), &repo, &["pave", "--write", file]).status.success());
    assert!(!text().contains("test:unit"), "{}", text());
}

#[test]
fn a_renamed_function_is_known_before_any_session() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    git(&repo, &["init", "-q"]);
    let write = |text: &str, message: &str| {
        std::fs::write(repo.join("user.ts"), text).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", message]);
    };
    write("export function getUser(id: string) {\n  return id;\n}\nexport const oldLimit = 3;\n", "Start");
    write("export function fetchUser(id: string) {\n  return id;\n}\n", "Rename");
    let search = |tool: &str, input: Value| nudge(home.path(), json!({ "hook_event_name": "PostToolUse", "cwd": repo, "tool_name": tool, "tool_input": input, "tool_response": { "mode": "files_with_matches", "filenames": [], "numFiles": 0 } }));
    assert_eq!(search("Grep", json!({ "pattern": "getUser\\\\(" })), "- `getUser` is called `fetchUser` today, in `user.ts`.");
    let gone = search("Grep", json!({ "pattern": "oldLimit" }));
    assert!(gone.starts_with("- `oldLimit` is no longer in the code; commit `"), "{gone}");
    assert_eq!(search("Grep", json!({ "pattern": "neverHere" })), "");
    assert_eq!(search("Grep", json!({ "pattern": "fetchUser", "path": "docs" })), "", "it is there, only not where the search looked");
}

#[test]
fn a_moved_file_is_known_before_any_session() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    git(&repo, &["init", "-q"]);
    let commit = |message: &str| {
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", message]);
    };
    std::fs::create_dir_all(repo.join("src/lib")).unwrap();
    for name in ["auth", "session"] {
        std::fs::write(repo.join(format!("src/lib/{name}.js")), format!("export const {name} = 1;\nexport function open() {{ return {name}; }}\n")).unwrap();
    }
    commit("Start");
    std::fs::rename(repo.join("src/lib"), repo.join("src/gate")).unwrap();
    commit("Move the gate");
    std::fs::rename(repo.join("src/gate"), repo.join("server")).unwrap();
    std::fs::rename(repo.join("server/auth.js"), repo.join("server/keeper.js")).unwrap();
    commit("Move it again");

    let survey = String::from_utf8(trodden(home.path(), &repo, &["survey"]).stdout).unwrap();
    assert!(survey.contains("Git knows the new place of 4 moved paths"), "{survey}");
    assert!(trodden(home.path(), &repo, &["pave"]).stdout.is_empty(), "nobody got lost yet, so there is no sign");
    assert_eq!(nudge(home.path(), json!({ "hook_event_name": "SessionStart", "cwd": repo })), "");
    let failed = |path: &str| nudge(home.path(), json!({ "hook_event_name": "PostToolUseFailure", "cwd": repo, "tool_name": "Read", "tool_input": { "file_path": repo.join(path) }, "error": "File does not exist." }));
    assert_eq!(failed("src/lib/auth.js"), "- `src/lib/auth.js` moved to `server/keeper.js`.");
    std::fs::remove_file(repo.join("server/keeper.js")).unwrap();
    assert_eq!(failed("src/lib/auth.js"), "", "gone again since");

    // Two sessions that got lost there make it a sign.
    for id in ["one", "two"] {
        record(home.path(), &repo, id, &[("Read", json!({ "file_path": repo.join("src/lib/session.js") }), "File does not exist.", true)]);
    }
    let block = String::from_utf8(trodden(home.path(), &repo, &["pave"]).stdout).unwrap();
    assert!(block.contains("- `server/session.js` (not `src/lib/session.js`; 2 sessions)"), "{block}");
}
