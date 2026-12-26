//! Commands the user's own settings always refuse. The agent loses the whole
//! line with them, so it should know before it writes one.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions};
use regex::Regex;
use serde_json::Value;

use crate::miss::looks_secret;
use crate::order::bare;
use crate::script::{plain, read};

/// The agent whose settings are read here.
pub const AGENT: &str = "claude";

/// A rule that refuses one command: `Bash(git push *)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    words: Vec<String>,
    /// Whether more words may follow.
    open: bool,
}

impl Rule {
    /// Reads a rule, when it names a command and not a pattern for many.
    fn parse(rule: &str) -> Option<Self> {
        static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w./-][\w.:@/+-]*$").expect("a valid pattern"));
        let inner = rule.trim().strip_prefix("Bash(")?.strip_suffix(')')?.trim();
        let bare = inner.strip_suffix(":*").or_else(|| inner.strip_suffix('*')).unwrap_or(inner);
        let words: Vec<String> = bare.split_whitespace().map(str::to_owned).collect();
        let plain = !words.is_empty() && !words[0].starts_with('-') && words.iter().all(|word| WORD.is_match(word) && !looks_secret(word));
        plain.then_some(Self { words, open: bare.len() < inner.len() })
    }

    pub fn name(&self) -> String {
        self.words.join(" ")
    }

    fn covers(&self, words: &[String]) -> bool {
        words.len() >= self.words.len() && (self.open || words.len() == self.words.len()) && self.words.iter().zip(words).all(|(rule, word)| rule == word)
    }
}

/// Stands before a word that the shell parser would leave out.
const KEPT: char = '\u{E020}';
/// Programs that only start another one.
const STARTERS: &[&str] = &["sudo", "command", "time", "nohup", "env", "nice", "stdbuf", "timeout", "gtimeout", "xargs"];

/// Every command of a script as a rule may name it: with all that starts it,
/// and without. `sudo timeout 9 pkill x` is three of them.
fn named(script: &str) -> Vec<Vec<String>> {
    static LEFT_OUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s;&|(`])(sudo|command|time|cd)\b").expect("a valid pattern"));
    let mut out = Vec::new();
    for command in read(&LEFT_OUT.replace_all(script, format!("${{1}}{KEPT}${{2}}"))).0 {
        let words: Vec<String> = command.words.iter().map(|word| plain(word).replace(KEPT, "")).collect();
        let words = bare(&words);
        let mut own = words.as_slice();
        while !own.is_empty() {
            out.push(own.iter().map(|word| (*word).to_owned()).collect());
            own = if STARTERS.contains(&own[0]) { started(&own[1..]) } else { &[] };
        }
    }
    out
}

/// What a starter starts, behind its own flags and values.
fn started<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    const WITH_VALUE: &[&str] = &["-u", "-g", "-n", "-s", "-k", "-I", "-L", "-P", "-d"];
    while let Some((first, rest)) = words.split_first() {
        words = match *first {
            flag if WITH_VALUE.contains(&flag) => rest.get(1..).unwrap_or_default(),
            word if word.starts_with('-') || word.contains('=') || word.starts_with(|c: char| c.is_ascii_digit()) => rest,
            _ => break,
        };
    }
    words
}

/// The rules in force for this project today.
pub fn rules(project: &Path) -> Vec<Rule> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let own = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()).map_or_else(|| home.join(".claude"), PathBuf::from);
    let mut out: Vec<Rule> = Vec::new();
    for file in [own.join("settings.json"), project.join(".claude/settings.json"), project.join(".claude/settings.local.json")] {
        let settings: Value = std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        for rule in settings["permissions"]["deny"].as_array().into_iter().flatten().filter_map(|rule| Rule::parse(rule.as_str()?)) {
            if !out.contains(&rule) {
                out.push(rule);
            }
        }
    }
    out
}

/// The rules that refused the call at `at`. A "no" the user gave by hand reads
/// differently, and so does that of a hook.
pub fn refused(session: &Session, at: usize, rules: &[Rule]) -> Vec<String> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let Some((text, true)) = session.result_of(at) else { return Vec::new() };
    if rules.is_empty() || !text.starts_with("Permission to use ") || !text.trim_end().ends_with(" has been denied.") {
        return Vec::new();
    }
    let scripts = actions(name, input).into_iter().filter_map(|action| if let Action::Shell { command } = action { Some(command) } else { None });
    let commands: Vec<_> = scripts.flat_map(|script| named(&script)).collect();
    rules.iter().filter(|rule| commands.iter().any(|words| rule.covers(words))).map(Rule::name).collect()
}

/// What an agent reads as it starts. It names no other way in: the rule is the
/// user's word.
pub fn tell(command: &str) -> String {
    format!("- `{command}` is refused here, and everything else on the same line is lost with it. Leave it out.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_sessions::Event;
    use serde_json::json;

    #[test]
    fn only_a_rule_for_one_command_is_read() {
        let name = |rule: &str| Rule::parse(rule).map(|rule| (rule.name(), rule.open));
        let open = |name: &str| Some((name.to_owned(), true));
        assert_eq!((name("Bash(pkill:*)"), name("Bash(pkill *)"), name("Bash(git push *)")), (open("pkill"), open("pkill"), open("git push")));
        assert_eq!(name("Bash(npm publish)"), Some(("npm publish".to_owned(), false)));
        for other in ["Bash", "Bash(*)", "Bash(* --force *)", "Bash(curl * | sh)", "Bash(--force *)", "Read(./.env)", "WebFetch(domain:example.com)", "Bash(rm $HOME*)", "Bash(login sk-9f8e7d6c5b4a32109f8e7d6c *)"] {
            assert_eq!(name(other), None, "{other}");
        }
    }

    #[test]
    fn a_rule_may_name_what_only_starts_a_command() {
        let first = |script: &str| named(script).into_iter().map(|words| words[0].clone()).collect::<Vec<_>>();
        assert_eq!(first("A=1 sudo rm -rf /var/x; ls"), ["sudo", "rm", "ls"]);
        assert_eq!(first("cd web && time env CI=1 npm test | xargs -I {} echo {}"), ["cd", "time", "env", "npm", "xargs", "echo"]);
        assert_eq!(first("(sudo reboot); echo sudo cd; x=$(sudo id)"), ["sudo", "reboot", "echo", "sudo", "id"]);
        assert_eq!(named("echo 'then cd x'"), [["echo", "then cd x"]]);
    }

    #[test]
    fn a_refusal_is_put_down_to_the_command_the_rule_names() {
        let rules: Vec<Rule> = ["Bash(pkill *)", "Bash(git push *)", "Bash(npm publish)"].iter().filter_map(|rule| Rule::parse(rule)).collect();
        let refused = |command: &str, text: &str, error: bool| {
            let events = [EventKind::Call { id: "1".into(), name: "Bash".into(), input: json!({ "command": command }) }, EventKind::Result { call: "1".into(), text: text.into(), error }];
            let events = events.map(|kind| Event { cwd: None, at: None, kind }).into();
            refused(&Session { agent: AGENT.into(), id: "s".into(), cwd: None, sidechain: false, conversation: None, events }, 0, &rules)
        };
        let denied = |command: &str| refused(command, &format!("Permission to use Bash with command {command} has been denied."), true);
        assert_eq!(denied("cd web && ls; pkill -f 'node a.mjs' 2>/dev/null; sleep 1"), ["pkill"]);
        assert_eq!(denied("ls\nCI=1 timeout 5 git push origin main"), ["git push"]);
        assert_eq!(denied("npm publish"), ["npm publish"]);
        assert_eq!(denied("sudo -u root timeout -k 5 9 pkill x"), ["pkill"]);
        assert_eq!(denied("pgrep x | xargs -n 1 pkill"), ["pkill"]);
        assert!(denied("npm publish --dry-run").is_empty() && denied("echo pkill; git status").is_empty());
        assert!(refused("pkill x", "The user doesn't want to proceed with this tool use.", true).is_empty());
        assert!(refused("pkill x", "Permission to use Bash denied by plugin example: not now", true).is_empty());
        assert!(refused("cat pkill.log; pkill x", "Permission to use Bash with command pkill x has been denied.", false).is_empty(), "only printed");
    }
}
