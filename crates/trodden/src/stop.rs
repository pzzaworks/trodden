//! Commands that zsh never started, because a pattern on their line matched no
//! file. What else is on the line often still runs, so the output looks like
//! that of a search that found nothing.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use agent_sessions::{Action, EventKind, Session, actions, discover, helpers, hook, load};
use regex::Regex;
use serde_json::{Value, json};

use crate::miss::{folder, normalize};
use crate::order::behind;
use crate::repo::Repo;
use crate::script::{self, SUBSTITUTION, Typed, is_live, plain};

/// The shell's own line. A program may print the same words elsewhere.
static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(?:zsh:(?:[\w.-]+:)*|\(eval\):\d+:) no matches found: ([^\n]*\S)").expect("a valid pattern"));
/// Nearly every output lacks these words, and that is quickly seen.
const WORDS: &str = "no matches found: ";
/// The parts of a word that the shell replaces before it looks for files.
static REPLACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^~[\w.-]*|\$\{{[^}}]*\}}|\$\w+|\{{[^{{}}]*\}}|{SUBSTITUTION}")).expect("a valid pattern"));

/// A word that ends every answer about a stopped command. The log of a session
/// that has it was told.
const TOLD: &str = "so its silence is not an empty result.";
/// What an agent reads as it starts, where this happened before. The first
/// stopped command is then not lost either.
pub const AHEAD: &str = "Commands here run in zsh, which has stopped agents before you: when a pattern matches no file, the command never starts, and its silence looks like an empty result. Quote a pattern that is meant for the program, as in `--include='*.ts'`. When the files themselves may be missing, begin with `setopt nonomatch;`.";
/// More commands of one call are not named one by one.
const MOST: usize = 3;
/// What zsh runs itself. When a pattern stops one of these, zsh gives up the
/// rest of the script too.
const OWN: &[&str] = &[
    ".", "[", "alias", "bg", "builtin", "cd", "declare", "disown", "echo", "eval", "exec", "exit", "export", "false", "fc", "fg", "for", "hash", "jobs", "kill", "let", "local", "popd",
    "print", "printf", "pushd", "pwd", "read", "readonly", "return", "select", "set", "shift", "source", "test", "trap", "true", "type", "typeset", "ulimit", "umask", "unalias", "unset",
    "wait", "whence", "where", "which",
];

/// One command that did not run.
#[derive(Debug)]
pub struct Stop {
    /// The pattern as the shell read it.
    pub pattern: String,
    /// The same word as it was typed. The shell's own may hold a variable's value.
    word: String,
    /// The program that was to run, when the line shows it.
    program: Option<String>,
    /// The word was for the program, not a place to look for files.
    meant: bool,
    /// A loop runs it, and other runs may have had their files.
    looped: bool,
    /// The rest of the script may be lost with it.
    ends: bool,
    /// Where the line had moved to by then.
    pub cd: Option<String>,
}

/// A typed word that the shell takes for a pattern.
struct Pattern<'a> {
    word: &'a str,
    /// The command it stands on, and its place there.
    on: Option<(&'a Typed, usize)>,
    /// What the shell may make of it. Without one it stays as it is.
    made: Option<Regex>,
}

impl<'a> Pattern<'a> {
    fn new(word: &'a str, on: Option<(&'a Typed, usize)>) -> Option<Self> {
        if !is_live(word) {
            return None;
        }
        let mut fixed = String::from("^");
        let mut end = 0;
        for part in REPLACED.find_iter(word) {
            fixed += &regex::escape(&plain(&word[end..part.start()]));
            fixed += ".*";
            end = part.end();
        }
        fixed += &regex::escape(&plain(&word[end..]));
        Some(Self { word, on, made: if end > 0 { Some(Regex::new(&(fixed + "$")).ok()?) } else { None } })
    }

    fn becomes(&self, pattern: &str) -> bool {
        self.made.as_ref().map_or_else(|| plain(self.word) == pattern, |made| made.is_match(pattern))
    }

    fn stop(&self, pattern: &str) -> Stop {
        let words = self.on.map(|(command, _)| behind(&command.words)).unwrap_or_default();
        Stop {
            pattern: pattern.to_owned(),
            word: plain(self.word),
            program: words.first().map(|program| plain(program)),
            meant: is_meant(self.word, self.on),
            looped: self.on.is_some_and(|(command, _)| command.looped),
            // The parser leaves out a `cd` and an `echo` into a file.
            ends: self.on.is_none_or(|(command, _)| OWN.contains(&command.words[0].as_str())),
            cd: self.on.and_then(|(command, _)| command.cd.clone()),
        }
    }
}

/// The commands of a script that the shell says it stopped.
pub fn stops(script: &str, text: &str) -> Vec<Stop> {
    if !text.contains(WORDS) || !LINE.is_match(text) {
        return Vec::new();
    }
    let (commands, words) = script::read(script);
    let typed = commands.iter().flat_map(|command| command.words.iter().enumerate().filter_map(move |(at, word)| Pattern::new(word, Some((command, at)))));
    let patterns: Vec<Pattern> = typed.chain(words.iter().filter_map(|word| Pattern::new(word, None))).collect();
    let mut taken: HashSet<*const Typed> = HashSet::new();
    let mut out = Vec::new();
    for hit in LINE.captures_iter(text) {
        let fits = || patterns.iter().filter(|pattern| pattern.becomes(&hit[1]));
        // The same pattern may stand on two commands.
        let free = fits().find(|pattern| pattern.on.is_some_and(|(command, _)| !taken.contains(&std::ptr::from_ref(command))));
        if let Some(pattern) = free.or_else(|| fits().next()) {
            taken.extend(pattern.on.map(|(command, _)| std::ptr::from_ref(command)));
            out.push(pattern.stop(&hit[1]));
        }
    }
    out
}

/// The stopped commands of the call at `at`.
pub fn stopped(session: &Session, at: usize) -> Vec<Stop> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let Some((text, _)) = session.result_of(at).filter(|(text, _)| text.contains(WORDS)) else { return Vec::new() };
    actions(name, input).iter().flat_map(|action| if let Action::Shell { command } = action { stops(command, text) } else { Vec::new() }).collect()
}

/// How many commands of the call at `at` were stopped inside `repo`.
pub fn count(session: &Session, at: usize, repo: &Repo) -> usize {
    let stopped = stopped(session, at);
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    stopped.iter().filter(|stop| folder(&cwd, stop.cd.as_deref()).is_some_and(|dir| repo.relative(&normalize(&dir)).is_some())).count()
}

/// Whether the owner's zsh already passes such a pattern on, or drops it.
pub fn settled() -> bool {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    std::fs::read(home.join(".zshrc")).is_ok_and(|text| settles(&String::from_utf8_lossy(&text)))
}

/// What the options are after the last line. A function sets them when it is
/// called, or only for itself, so it says nothing.
fn settles(zshrc: &str) -> bool {
    let (mut fails, mut drops) = (true, false);
    let (mut declared, mut depth) = (false, 0usize);
    for line in zshrc.replace("\\\r\n", " ").replace("\\\n", " ").lines() {
        let code: Vec<&str> = line.split_whitespace().take_while(|word| !word.starts_with('#')).collect();
        for command in code.join(" ").split([';', '&', '|']) {
            let words: Vec<&str> = command.split_whitespace().map(|word| word.trim_matches(['"', '\''])).collect();
            declared |= words.first() == Some(&"function") || words.iter().any(|word| word.ends_with("()"));
            if words.contains(&"{") && (declared || depth > 0) {
                (declared, depth) = (false, depth + 1);
            }
            if depth > 0 {
                depth -= usize::from(words.contains(&"}"));
                continue;
            }
            for (option, on) in options(&words) {
                match option.as_str() {
                    "nomatch" => fails = on,
                    "nonomatch" => fails = !on,
                    "nullglob" | "cshnullglob" => drops = on,
                    "nonullglob" | "nocshnullglob" => drops = !on,
                    _ => {}
                }
            }
        }
    }
    !fails || drops
}

/// The options a command sets or takes back.
fn options(words: &[&str]) -> Vec<(String, bool)> {
    let start = words.iter().take_while(|word| matches!(**word, "{" | "then" | "else" | "do" | "builtin")).count();
    let (on, names) = match &words[start..] {
        ["setopt", names @ ..] | ["set", "-o", names @ ..] => (true, names),
        ["unsetopt", names @ ..] | ["set", "+o", names @ ..] => (false, names),
        _ => return Vec::new(),
    };
    // zsh ignores the case of an option's name, and every `_` in it.
    names.iter().map(|name| (name.replace('_', "").to_lowercase(), on)).collect()
}

/// Whether a word is for the program: the value of a flag, the text to look
/// for, an address, or a name with brackets of its own such as
/// `app/[id]/page.tsx`. Every other pattern is a place to look for files.
fn is_meant(word: &str, on: Option<(&Typed, usize)>) -> bool {
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]").expect("a valid pattern"));
    static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z]-[a-z]|[A-Z]-[A-Z]|[0-9]-[0-9]").expect("a valid pattern"));
    // `HEAD^` is a pattern to some, but never one for files.
    let Some(start) = word.find(['*', '?', '[']) else { return true };
    let address = REPLACED.replace_all(&word[..start], "").contains(':') || word.split_once('?').is_some_and(|(_, query)| query.contains('='));
    let chooses = |inside: &str| inside.starts_with(['!', '^']) || (RANGE.is_match(inside) && !RANGE.replace_all(inside, "").contains(char::is_alphanumeric));
    let named = !word.contains(['*', '?']) && BRACKETS.captures_iter(word).all(|part| !chooses(&part[1]));
    word.starts_with('-') || address || named || on.is_some_and(|(command, at)| (at > 0 && takes_pattern(&command.words[at - 1])) || asks_for(&behind(&command.words), word))
}

/// Whether the value of this flag is a pattern for the program.
fn takes_pattern(flag: &str) -> bool {
    const FLAGS: &[&str] = &["-name", "-iname", "-path", "-ipath", "-wholename", "-regex", "-iregex", "-g", "--exclude-dir", "--type-add"];
    const ENDS: &[&str] = &["pattern", "patterns", "glob", "globs", "include", "exclude", "ignore", "filter", "match"];
    let named = || ENDS.iter().any(|end| flag.to_lowercase().ends_with(end));
    FLAGS.contains(&flag) || (flag.starts_with("--") && !flag.starts_with("--no-") && named())
}

/// Whether `word` is the text or the program that such a tool takes first.
fn asks_for(words: &[&str], word: &str) -> bool {
    let Some((program, rest)) = words.split_first() else { return false };
    let given = rest.iter().any(|word| matches!(*word, "-e" | "-f" | "--regexp" | "--file" | "--files"));
    matches!(*program, "grep" | "egrep" | "rg" | "ag" | "sed" | "awk" | "jq") && !given && rest.iter().find(|word| !word.starts_with('-')) == Some(&word)
}

/// The word with quotes that keep the shell from reading it, when they are easy.
fn quoted(word: &str) -> Option<String> {
    let (flag, value) = match word.split_once('=').filter(|_| word.starts_with('-')) {
        Some((flag, value)) => (format!("{flag}="), value),
        None => (String::new(), word),
    };
    if value.contains(['\'', '$', '`', '~']) {
        return None;
    }
    // `--include=*.{ts,tsx}` has to stay two flags.
    let braces = value.find('{').filter(|_| !flag.is_empty()).unwrap_or(value.len());
    let (value, rest) = value.split_at(braces);
    (!rest.contains(['*', '?', '['])).then(|| format!("{flag}'{value}'{rest}"))
}

fn tell(stop: &Stop) -> String {
    let program = stop.program.as_ref().map_or_else(|| "a command".to_owned(), |program| format!("`{program}`"));
    let mut out = format!("- zsh stopped {program} at `{}`", stop.word);
    out += &if stop.looped {
        format!(" each time this matched no file. Those runs of the loop never started, {TOLD} What other runs printed still holds.")
    } else {
        format!(", which matches no file. Nothing of this command ran, {TOLD}")
    };
    if stop.ends {
        out += " What follows it may not have run either.";
    }
    if stop.meant {
        out += &quoted(&stop.word).map_or_else(|| " Quote the pattern.".to_owned(), |word| format!(" Quote the pattern: `{word}`."));
    }
    out
}

/// What to say about the call of a hook's payload, once in a session.
pub fn note(agent: &str, payload: &Value, session: &Session, kept: Option<&Path>) -> anyhow::Result<Vec<String>> {
    let mut lines: Vec<String> = Vec::new();
    for line in stopped(session, 0).iter().map(tell) {
        if lines.len() < MOST && !lines.contains(&line) {
            lines.push(line);
        }
    }
    if lines.is_empty() || was_told(agent, payload, session, kept) {
        return Ok(Vec::new());
    }
    if let Some(log) = kept {
        remember(agent, payload, log)?;
    }
    Ok(lines)
}

/// Whether this session has had its answer. Its log shows that, wherever the
/// agent or we keep it; a session without a log would hear it every time, so
/// it counts as told.
fn was_told(agent: &str, payload: &Value, session: &Session, kept: Option<&Path>) -> bool {
    if let Some(log) = kept {
        return holds(log, TOLD);
    }
    if let Some(log) = payload["transcript_path"].as_str().map(Path::new) {
        return holds(&own_log(log, payload), TOLD);
    }
    let (Some(id), Some(cwd)) = (payload["session_id"].as_str(), &session.cwd) else { return true };
    let source = discover(&[cwd]).into_iter().find(|source| source.agent == agent && source.id.as_deref() == Some(id));
    let Some(log) = source.and_then(|source| load(&source).ok()) else { return true };
    log.events.iter().any(|event| matches!(&event.kind, EventKind::Result { text, .. } if text.contains(TOLD)))
}

/// Notes in a log of ours that the session was told. Whoever reads the log
/// takes a record that differs from the one before it only in its time for the
/// same call, so this one more changes nothing for them.
fn remember(agent: &str, payload: &Value, log: &Path) -> anyhow::Result<()> {
    let Some(mut record) = hook::record(agent, payload) else { return Ok(()) };
    record["at"] = json!(format!("Told by now, {TOLD}"));
    let mut log = OpenOptions::new().append(true).open(log)?;
    Ok(std::io::Write::write_all(&mut log, format!("{record}\n").as_bytes())?)
}

/// A subagent does not see what the conversation was told. It has its own log,
/// while the payload names that of the conversation.
fn own_log(log: &Path, payload: &Value) -> PathBuf {
    let helper = payload["agent_id"].as_str().map(|id| format!("agent-{id}"));
    let own = helper.and_then(|helper| helpers(log).into_iter().find(|file| file.file_stem().is_some_and(|name| name == helper.as_str())));
    own.unwrap_or_else(|| log.to_path_buf())
}

/// Whether a file holds these words. A log may have hundreds of megabytes and
/// an agent waits, so several threads read it.
fn holds(file: &Path, words: &str) -> bool {
    const PART: u64 = 1 << 22;
    let words = regex::bytes::Regex::new(&regex::escape(words)).expect("a valid pattern");
    let (next, found) = (AtomicU64::new(0), AtomicBool::new(false));
    let read = || -> std::io::Result<()> {
        let mut file = File::open(file)?;
        let mut part = Vec::new();
        while !found.load(Ordering::Relaxed) {
            let start = next.fetch_add(1, Ordering::Relaxed) * PART;
            file.seek(SeekFrom::Start(start))?;
            part.clear();
            // The words may lie across the end of a part.
            if file.by_ref().take(PART + 256).read_to_end(&mut part)? == 0 {
                break;
            }
            if words.is_match(&part) {
                found.store(true, Ordering::Relaxed);
            }
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |count| count.get().min(8)) {
            scope.spawn(read);
        }
    });
    found.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(script: &str, text: &str) -> Vec<String> {
        stops(script, text).iter().map(tell).collect()
    }

    fn lone(script: &str, pattern: &str) -> String {
        told(script, &format!("(eval):1: no matches found: {pattern}\nother")).concat()
    }

    #[test]
    fn a_stopped_command_is_named_with_the_word_that_stopped_it() {
        const RAN: &str = "which matches no file. Nothing of this command ran, so its silence is not an empty result.";
        for (script, pattern, program, word, quoted) in [
            ("cd web && grep -rn run --include=*.ts . | head; ls", "--include=*.ts", "`grep`", "--include=*.ts", " Quote the pattern: `--include='*.ts'`."),
            ("grep -rn run --include=*.{ts,tsx} .", "--include=*.ts", "`grep`", "--include=*.{ts,tsx}", " Quote the pattern: `--include='*.'{ts,tsx}`."),
            ("find . -name *.ts", "*.ts", "`find`", "*.ts", " Quote the pattern: `'*.ts'`."),
            ("rg run -g *.{ts,tsx}", "*.ts", "`rg`", "*.{ts,tsx}", " Quote the pattern: `'*.{ts,tsx}'`."),
            ("timeout 9 curl https://example.com/a?b=1", "https://example.com/a?b=1", "`curl`", "https://example.com/a?b=1", " Quote the pattern: `'https://example.com/a?b=1'`."),
            ("cat app/[id]/page.tsx", "app/[id]/page.tsx", "`cat`", "app/[id]/page.tsx", " Quote the pattern: `'app/[id]/page.tsx'`."),
            ("ls -la docs/*.toml", "docs/*.toml", "`ls`", "docs/*.toml", ""),
            ("rm -f $OUT/*.log", "/w/out/*.log", "`rm`", "$OUT/*.log", ""),
            ("x=$(ls *.nope); echo $x", "*.nope", "`ls`", "*.nope", ""),
            ("cat \"$(dirname a)\"/*.toml", "/w/docs/*.toml", "`cat`", "$(...)/*.toml", ""),
        ] {
            assert_eq!(lone(script, pattern), format!("- zsh stopped {program} at `{word}`, {RAN}{quoted}"), "{script}");
        }
        // The value of a variable stays where it is.
        let hidden = lone("curl https://example.com/a?key=$KEY", "https://example.com/a?key=hunter2");
        assert!(hidden.ends_with(" Quote the pattern.") && hidden.contains("?key=$KEY") && !hidden.contains("hunter2"), "{hidden}");
    }

    #[test]
    fn a_word_for_the_program_is_to_be_quoted() {
        for (script, pattern) in [
            ("pip install my-pkg[extra]", "my-pkg[extra]"),
            ("pytest tests/test_a.py::test_x[case-1]", "tests/test_a.py::test_x[case-1]"),
            ("jq .a-b[] a.json", ".a-b[]"),
            ("eslint src --ignore-pattern *.d.ts", "*.d.ts"),
            ("rg run --type-add web:*.{ts,css}", "web:*.ts"),
            ("curl -s localhost:3000/api/items?limit", "localhost:3000/api/items?limit"),
            ("scp host:/var/*.log .", "host:/var/*.log"),
            ("grep -rn read.*Ledger src", "read.*Ledger"),
            ("git show HEAD^", "HEAD^"),
        ] {
            assert!(lone(script, pattern).contains(" Quote the pattern: `'"), "{script}");
        }
        for (script, pattern) in [
            ("ls [a-z]*.ts", "[a-z]*.ts"),
            ("cat part[0-9_].txt", "part[0-9_].txt"),
            ("grep -rn read src/*.vue", "src/*.vue"),
            ("grep -e read *.vue", "*.vue"),
            ("prettier --check src/**/*.vue", "src/**/*.vue"),
            ("rg run --no-ignore src/*.vue", "src/*.vue"),
            ("ls ${A:-x}/*.vue", "x/*.vue"),
        ] {
            let said = lone(script, pattern);
            assert!(!said.is_empty() && !said.contains("Quote"), "{script}: {said}");
        }
    }

    #[test]
    fn a_loop_may_have_run_for_other_values() {
        let script = "for d in a b; do ls $d/*.ts; done; wc *.md";
        let said = told(script, "a/x.ts\n(eval):1: no matches found: b/*.ts\n(eval):1: no matches found: *.md");
        assert_eq!(said, [
            "- zsh stopped `ls` at `$d/*.ts` each time this matched no file. Those runs of the loop never started, so its silence is not an empty result. What other runs printed still holds.",
            "- zsh stopped `wc` at `*.md`, which matches no file. Nothing of this command ran, so its silence is not an empty result.",
        ]);
    }

    #[test]
    fn what_zsh_runs_itself_takes_the_rest_along() {
        const REST: &str = " What follows it may not have run either.";
        for script in ["echo *.x; ls", "cd *.x && ls", "for f in *.x; do cat $f; done; ls", "echo *.x > a.txt; ls"] {
            assert!(lone(script, "*.x").contains(REST), "{script}");
        }
        assert!(!lone("ls *.x; ls", "*.x").contains(REST));
    }

    #[test]
    fn only_the_shell_can_say_so() {
        for (script, text) in [
            ("cat notes.txt", "no matches found: *.ts"),
            ("cat notes.txt", "zsh:1: no matches found: *.ts"),
            ("grep 'no matches' ci.log; ls *.ts", "ci.log:4: zsh:1: no matches found: *.ts"),
            ("echo $X", "zsh:1: no matches found: *.ts"),
            // The words are typed here too, but where zsh takes them as they are.
            ("grep -hF 'zsh:1: no matches found: --include=*.ts' ci.log", "zsh:1: no matches found: --include=*.ts"),
            ("cat '*.ts' ci.log", "zsh:1: no matches found: *.ts"),
            ("cat ci.log # *.ts", "zsh:1: no matches found: *.ts"),
            ("cat <<'EOF' > a.sh\nls *.ts\nEOF\ncat ci.log", "zsh:1: no matches found: *.ts"),
        ] {
            assert!(told(script, text).is_empty(), "{script}");
        }
        let two = stops("ls *.a; wc *.b; cat *.a", "zsh:1: no matches found: *.a\nzsh:1: no matches found: *.b\nzsh:1: no matches found: *.a\n");
        assert_eq!(two.iter().map(|stop| stop.program.as_deref().unwrap()).collect::<Vec<_>>(), ["ls", "wc", "cat"]);
    }

    #[test]
    fn a_zshrc_that_sets_the_option_is_recognised() {
        for set in ["setopt nonomatch", "  setopt autocd NO_NOMATCH # bash", "unsetopt nomatch", "autoload x; setopt null_glob", "[[ -o login ]] && setopt NoNoMatch", "setopt autocd \\\n  nonomatch", "set -o nonomatch", "set +o nomatch",
            "if [[ -o login ]]; then setopt nonomatch; fi", "{ setopt nonomatch }", "builtin setopt nonomatch", "setopt \"nonomatch\"", "setopt nomatch\nsetopt nonomatch", "f() {\n  { ls }\n}\nsetopt nonomatch"] {
            assert!(settles(&format!("export A=1\n{set}\n")), "{set}");
        }
        for unset in ["", "# setopt nonomatch", "setopt nomatch", "unsetopt nonomatch", "echo setopt nonomatch", "setopt nonomatch\nsetopt nomatch", "f() { setopt localoptions nonomatch }",
            "f() {\n  { ls }\n  setopt nonomatch\n}", "function f\n{\n  setopt nonomatch\n}"] {
            assert!(!settles(unset), "{unset}");
        }
    }

    #[test]
    fn words_are_found_anywhere_in_a_long_log() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("log");
        let mut text = vec![b'x'; (9 << 20) + 5];
        std::fs::write(&file, &text).unwrap();
        assert!(!holds(&file, TOLD) && !holds(&dir.path().join("none"), TOLD));
        // Once across the end of a part, once at the very end.
        for at in [(4 << 20) - 7, text.len() - TOLD.len()] {
            text.fill(b'x');
            text[at..at + TOLD.len()].copy_from_slice(TOLD.as_bytes());
            std::fs::write(&file, &text).unwrap();
            assert!(holds(&file, TOLD), "{at}");
        }
    }
}
