//! Whole sessions as they really go: short answers of the user, reports that
//! come in between, decisions that change, work that is cut off. All made up.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

/// What happens in a session, in order.
enum Step<'a> {
    User(&'a str),
    Agent(&'a str),
    Change(&'a str),
    /// A program that finished in the background.
    Report(&'a str),
    Limit,
}
use Step::{Agent, Change, Limit, Report, User};

struct Shop {
    home: TempDir,
    _dir: TempDir,
    repo: PathBuf,
    logs: PathBuf,
}

impl Shop {
    fn new() -> Self {
        let (home, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let repo = dir.path().canonicalize().unwrap();
        let logs = home.path().join(".claude/projects").join(repo.to_string_lossy().replace(|c: char| !c.is_ascii_alphanumeric(), "-"));
        std::fs::create_dir_all(&logs).unwrap();
        let shop = Self { home, _dir: dir, repo, logs };
        shop.git(&["init", "-q"], 1);
        shop
    }

    fn git(&self, args: &[&str], day: usize) {
        let at = format!("2026-11-{day:02}T18:00:00Z");
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_AUTHOR_DATE", &at).env("GIT_COMMITTER_DATE", &at);
        let run = git.arg("-C").arg(&self.repo).args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]).args(args).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    }

    fn commit(&self, file: &str, text: &str, day: usize) {
        let path = self.repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        self.git(&["add", "."], day);
        self.git(&["commit", "-qm", "Change"], day);
    }

    fn session(&self, day: usize, steps: &[Step]) {
        let line = |at: usize, kind: &str, content: Value, more: Value| {
            let mut line = json!({ "type": kind, "sessionId": format!("day{day}"), "cwd": self.repo, "timestamp": format!("2026-11-{day:02}T10:{at:02}:00Z"), "message": { "role": kind, "content": content } });
            line.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
            line.to_string()
        };
        let text = |text: &str| json!([{ "type": "text", "text": text }]);
        let lines: Vec<String> = steps.iter().enumerate().map(|(at, step)| match step {
            User(said) => line(at, "user", json!(said), json!({})),
            Agent(said) => line(at, "assistant", text(said), json!({})),
            Change(file) => line(at, "assistant", json!([{ "type": "tool_use", "id": format!("c{at}"), "name": "Edit", "input": { "file_path": self.repo.join(file), "old_string": "a", "new_string": "b" } }]), json!({})),
            Report(said) => line(at, "user", json!(format!("<task-notification>{said}</task-notification>")), json!({ "origin": { "kind": "task-notification" } })),
            Limit => line(at, "assistant", text("You've hit your session limit"), json!({ "isApiErrorMessage": true })),
        }).collect();
        std::fs::write(self.logs.join(format!("day{day}.jsonl")), lines.join("\n")).unwrap();
    }

    /// What a new session is told with this request.
    fn ask(&self, prompt: &str) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_trodden")).env_clear().env("HOME", self.home.path()).env("PATH", std::env::var_os("PATH").unwrap())
            .args(["nudge", "--agent", "claude"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let payload = json!({ "hook_event_name": "UserPromptSubmit", "session_id": "new", "cwd": self.repo, "prompt": prompt });
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap().stdout;
        serde_json::from_slice::<Value>(&out).map_or_else(|_| String::new(), |out| out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned())
    }
}

/// Errands of a month, so that there is something to choose from.
fn errands(shop: &Shop) {
    for (day, (asked, said)) in [
        ("Die Schrift im Kopf ist zu klein, mach sie grösser", "Die Schrift im Kopf hat jetzt 18 Pixel, und auf dem Telefon 16. Der Rest der Seite ist gleich geblieben."),
        ("the footer has two contact links, remove one", "The second contact link in the footer is gone. It was a copy from the old layout, and nothing else used it."),
        ("favicon bulanık çıkıyor, düzelt", "Favicon artık 32 ve 180 piksel olarak iki boyda üretiliyor. Bulanıklık tek boydan geliyordu, tarayıcı onu büyütüyordu."),
        ("el pie de la web tapa el botón en el móvil", "El pie ya no tapa el botón en el móvil. Era un margen negativo de una versión anterior, lo he quitado."),
    ].into_iter().enumerate() {
        shop.session(20 + day, &[User(asked), Change("web/layout.css"), Agent(said)]);
    }
}

#[test]
fn the_answer_survives_a_report_and_the_later_decision_comes_last() {
    let shop = Shop::new();
    errands(&shop);
    shop.commit("web/hold.ts", "export const HOLD = 15;\n", 1);
    shop.session(2, &[
        User("how long do we hold a seat while somebody is in the checkout"),
        Agent("I look at how long people need."),
        Change("web/hold.ts"),
        Agent("A seat is held for 15 minutes. Most people pay within 6, and the slowest tenth needs 13, so nobody loses a seat for no reason.\n\nWhen the time is over the seat is free again and the page says so. The number is in `web/hold.ts`."),
        Report("Deploy finished"),
        Agent("It is live."),
    ]);
    shop.commit("web/hold.ts", "export const HOLD = 25;\n", 9);
    shop.session(9, &[User("lots of people drop out while they pay, see why"), Agent("The bank asks them to confirm in its app, and that takes long. 118 of 162 had the bank page open when their time ended. More time would help them."), User("ok give them 25"), Change("web/hold.ts"), Agent("`HOLD = 25` for everybody. With last week's numbers 149 of the 162 would have finished in time.")]);
    let said = shop.ask("The kiosk at the door gets a checkout too. Hold the seat there like we do in the shop.");
    let at = |text: &str| said.find(text).unwrap_or_else(|| panic!("{text} is missing:\n{said}"));
    assert!(at("A seat is held for 15 minutes") < at("`HOLD = 25` for everybody"), "{said}");
    assert!(at("Changed again since then: web/hold.ts") < at("`HOLD = 25`"), "the first answer is no longer what the file says:\n{said}");
    assert!(!said.contains("favicon") && !said.contains("Schrift"), "{said}");
}

#[test]
fn work_that_was_cut_off_goes_on_where_it_stood() {
    let shop = Shop::new();
    errands(&shop);
    shop.session(3, &[
        User("arşivdeki menüleri yeni sisteme taşı, 2024 ve 2025 excel dosyaları"),
        Agent("Dosyaların biçimine bakıyorum."),
        Change("scripts/archive.ts"),
        Agent("2024'ün 44 dosyası yüklendi, 2025'e geçiyorum."),
        Change("scripts/archive.ts"),
        Agent("2025'in 19. haftasına kadar yüklendi."),
        Change("scripts/archive.ts"),
        Limit,
    ]);
    // Typed without the marks, and with other endings.
    let said = shop.ask("arsiv menuleri yarim kalmisti ya, kaldigi yerden devam et");
    assert!(said.contains("Not finished: The session ended before this was done.") && said.contains("- 2025'in 19. haftasına kadar yüklendi."), "{said}");
    assert_eq!(shop.ask("Schreib bitte einen Text für die Startseite"), "", "nobody spoke of that");
}
