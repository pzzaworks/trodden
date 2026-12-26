//! A script as zsh reads it before it looks for files: which wildcards are
//! live, what a `$(...)` runs, and what a loop runs more than once.

use std::sync::LazyLock;

use agent_sessions::shell;
use regex::Regex;

/// What makes a word a pattern. In quotes these stand for themselves.
const WILD: [char; 6] = ['*', '?', '[', '^', '#', '('];
/// Characters no script has: a quoted one of `WILD` each, a quoted `<`, a
/// substitution, and the start of a loop's body.
const QUOTED: u32 = 0xE000;
const QUOTED_LESS: char = '\u{E010}';
pub const SUBSTITUTION: char = '\u{E011}';
const LOOP: char = '\u{E012}';
/// Nobody types more parentheses in each other.
const DEEPEST: usize = 40;

/// One command. In its words a wildcard is there only when it is live.
#[derive(Debug)]
pub struct Typed {
    pub words: Vec<String>,
    pub cd: Option<String>,
    pub looped: bool,
}

/// The commands of a script, and every word of it: the shell parser leaves
/// some out, such as that of a `cd`.
pub fn read(script: &str) -> (Vec<Typed>, Vec<String>) {
    let mut reader = Reader { rest: script, inner: Vec::new(), cd: None, loops: 0, depth: 0 };
    let own = Inner { code: reader.part(None), cd: None, looped: false };
    let (mut commands, mut words) = (Vec::new(), Vec::new());
    for Inner { code, cd, looped } in std::iter::once(own).chain(reader.inner) {
        let mut loops = 0usize;
        for mut command in shell::parse(&code).0 {
            // The parser knows `while`, but not its opposite.
            if command.words[0] == "until" && command.words.len() > 1 {
                command.words.remove(0);
            }
            match command.words[0].as_str() {
                word if word.starts_with(LOOP) => loops += 1,
                "done" => loops = loops.saturating_sub(1),
                _ => commands.push(Typed { words: command.words, cd: moved(cd.as_deref(), command.cd), looped: looped || loops > 0 }),
            }
        }
        words.extend(code.split_whitespace().map(|word| word.trim_matches(['"', '\'', '(', ')', ';']).to_owned()));
    }
    (commands, words)
}

pub fn is_live(word: &str) -> bool {
    word.contains(WILD)
}

/// The word as it was typed, but without its quotes.
pub fn plain(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars() {
        match c {
            SUBSTITUTION => out.push_str("$(...)"),
            QUOTED_LESS => out.push('<'),
            c => out.push((c as u32).checked_sub(QUOTED).and_then(|at| WILD.get(at as usize)).copied().unwrap_or(c)),
        }
    }
    out
}

fn quoted(c: char) -> char {
    let at = WILD.iter().position(|wild| *wild == c).and_then(|at| char::from_u32(QUOTED + at as u32));
    if c == '<' { QUOTED_LESS } else { at.unwrap_or(c) }
}

/// Whether the next word would be a command's first.
fn begins(out: &str) -> bool {
    let out = out.trim_end_matches([' ', '\t']);
    out.is_empty() || out.ends_with([';', '&', '|', '\n', '{'])
}

/// The folder of a command, as someone sees it who started in `base`.
fn moved(base: Option<&str>, cd: Option<String>) -> Option<String> {
    cd.map_or_else(|| base.map(str::to_owned), |cd| Some(shell::join(base, &plain(&cd))))
}

/// What a substitution runs.
struct Inner {
    code: String,
    /// Where the script around it had moved to.
    cd: Option<String>,
    looped: bool,
}

struct Reader<'a> {
    rest: &'a str,
    inner: Vec<Inner>,
    /// Where the part around this one had moved to.
    cd: Option<String>,
    loops: usize,
    depth: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// The code up to `end`, without comments and the bodies of heredocs.
    fn part(&mut self, end: Option<char>) -> String {
        self.depth += 1;
        let nests = self.depth < DEEPEST;
        let mut out = String::new();
        let mut bodies = Vec::new();
        while let Some(c) = self.next().filter(|c| Some(*c) != end) {
            match c {
                '\'' => self.single(&mut out),
                '"' => self.double(&mut out, nests),
                '\\' => {
                    out.push(c);
                    out.extend(self.next().map(quoted));
                }
                '#' if out.is_empty() || out.ends_with(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|')) => {
                    self.rest = &self.rest[self.rest.find('\n').unwrap_or(self.rest.len())..];
                }
                '<' if self.rest.starts_with("<<") => {
                    out.push_str("<<<");
                    self.rest = &self.rest[2..];
                }
                '<' if self.rest.starts_with('<') => match self.heredoc() {
                    Some(end) => bodies.push(end),
                    None => out.push(QUOTED_LESS),
                },
                '\n' => {
                    out.push(c);
                    bodies.drain(..).for_each(|end| self.skip(&end));
                }
                '`' if nests => self.substitute(&mut out, '`'),
                '$' if nests && self.rest.starts_with('(') => {
                    self.next();
                    self.substitute(&mut out, ')');
                }
                '(' if nests => {
                    let group = begins(&out);
                    let inner = self.within(&out, ')').0;
                    out.push_str(&if group { format!("\n{inner}\n") } else { format!("({inner})") });
                }
                'd' if begins(&out) && self.word() == "o" => {
                    self.rest = &self.rest[1..];
                    self.loops += 1;
                    out.extend([LOOP, ';']);
                }
                'd' if begins(&out) && self.word() == "one" => {
                    self.loops = self.loops.saturating_sub(1);
                    out.push(c);
                }
                _ => out.push(c),
            }
        }
        self.depth -= 1;
        out
    }

    /// The rest of the word that has just begun.
    fn word(&self) -> &str {
        &self.rest[..self.rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(self.rest.len())]
    }

    fn single(&mut self, out: &mut String) {
        out.push('\'');
        while let Some(c) = self.next() {
            out.push(quoted(c));
            if c == '\'' {
                break;
            }
        }
    }

    fn double(&mut self, out: &mut String, nests: bool) {
        out.push('"');
        while let Some(c) = self.next() {
            match c {
                '`' if nests => self.substitute(out, '`'),
                '$' if nests && self.rest.starts_with('(') => {
                    self.next();
                    self.substitute(out, ')');
                }
                _ => out.push(quoted(c)),
            }
            if c == '\\' {
                out.extend(self.next().map(quoted));
            }
            if c == '"' {
                break;
            }
        }
    }

    /// Sets the inside of a substitution apart, as a script of its own.
    fn substitute(&mut self, out: &mut String, end: char) {
        // `$((a * b))` runs nothing.
        let sum = end == ')' && self.rest.starts_with('(');
        let looped = self.loops > 0;
        let (code, cd) = self.within(out, end);
        if !sum {
            self.inner.push(Inner { code, cd, looped });
        }
        out.push(SUBSTITUTION);
    }

    /// The part up to `end`, which starts behind `out`, and the folder it starts in.
    fn within(&mut self, out: &str, end: char) -> (String, Option<String>) {
        let around = self.cd.clone();
        // The command that has begun may be unfinished, so another takes its place.
        let before = out.rfind([';', '&', '|', '\n']).map_or("", |at| &out[..=at]);
        let last = if before.contains("cd") { shell::parse(&format!("{before}:")).0.pop() } else { None };
        self.cd = moved(around.as_deref(), last.and_then(|command| command.cd));
        let code = self.part(Some(end));
        (code, std::mem::replace(&mut self.cd, around))
    }

    /// The line that ends the heredoc which starts here, when there is one.
    fn heredoc(&mut self) -> Option<String> {
        static START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^<-?[ \t]*(?:'([^'\n]+)'|"([^"\n]+)"|\\?([A-Za-z_]\w*))"#).expect("a valid pattern"));
        let start = START.captures(self.rest)?;
        let end = start.iter().skip(1).flatten().next()?.as_str().to_owned();
        let rest = &self.rest[start[0].len()..];
        rest.lines().skip(1).any(|line| line.trim() == end).then(|| {
            self.rest = rest;
            end
        })
    }

    /// Steps over the body of a heredoc.
    fn skip(&mut self, end: &str) {
        while !self.rest.is_empty() {
            let (line, rest) = self.rest.split_once('\n').unwrap_or((self.rest, ""));
            self.rest = rest;
            if line.trim() == end {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words with a live wildcard, each with the program it stands on.
    fn live(script: &str) -> Vec<String> {
        let (commands, _) = read(script);
        let word = |command: &Typed, word: &String| format!("{}{}: {}", if command.looped { "loop " } else { "" }, plain(&command.words[0]), plain(word));
        commands.iter().flat_map(|command| command.words.iter().filter(|word| is_live(word)).map(move |own| word(command, own))).collect()
    }

    #[test]
    fn only_a_wildcard_outside_of_quotes_is_live() {
        for (script, words) in [
            ("ls *.a '*.b' \"*.c\" \\*.d # *.e\nwc *.f", &["ls: *.a", "wc: *.f"][..]),
            ("ls \"my *dir\"/*.a", &["ls: my *dir/*.a"]),
            ("cat <<'EOF' > a.sh\nls *.a\nEOF\nls *.b", &["ls: *.b"]),
            ("cat <<-A <<B\n*.a\nA\n*.b\nB\nls *.c", &["ls: *.c"]),
            ("cat <<< '*.a'; ls *.b", &["ls: *.b"]),
            ("git commit -m 'a << b\n*.a'; ls *.b", &["ls: *.b"]),
            ("echo $((2 * 3)) $((1 << two)); ls *.b", &["ls: *.b"]),
            ("(cd x && ls *.a); if ls *.b; then ls a#b; fi; until ls *.c; do :; done", &["ls: *.a", "ls: *.b", "ls: a#b", "ls: *.c"]),
            ("ls app/(shop)/x.ts it\\'s*", &["ls: app/(shop)/x.ts", "ls: it's*"]),
        ] {
            assert_eq!(live(script), words, "{script}");
        }
    }

    #[test]
    fn a_substitution_is_a_script_of_its_own() {
        for (script, words) in [
            ("x=$(ls *.a | wc -l); echo \"$(cat '*.b' *.c)\" \"*.d\"", &["ls: *.a", "cat: *.c"][..]),
            ("ls $(git rev-parse --show-toplevel)/*.a `dirname *.b`/x", &["ls: $(...)/*.a", "dirname: *.b"]),
            ("echo \"$(cat <<'EOF'\nls *.a \"\nEOF\n)\"; ls *.b", &["ls: *.b"]),
        ] {
            assert_eq!(live(script), words, "{script}");
        }
    }

    #[test]
    fn a_substitution_stands_where_its_script_had_moved_to() {
        let stood = |script: &str| read(script).0.into_iter().filter(|command| command.words[0] == "ls").map(|command| command.cd).collect::<Vec<_>>();
        for script in ["cd web; x=$(ls)", "cd web && echo \"a $(ls)\"", "cd web\nx=\"$(ls)\"", "(cd web && x=`ls`)", "cd web && (x=$(ls))", "x=$(cd web && y=$(ls))"] {
            assert_eq!(stood(script), [Some("web".to_owned())], "{script}");
        }
        assert_eq!(stood("x=$(cd web && pwd); ls; cd a; x=$(cd b; ls); y=$(ls)"), [None, Some("a/b".into()), Some("a".into())]);
        assert_eq!(stood("cd $(dirname x) && y=$(ls)"), [Some("$(...)".to_owned())], "only the shell knows");
    }

    #[test]
    fn a_loop_runs_what_is_between_do_and_done() {
        assert_eq!(live("ls *.a; for d in *.b; do ls $d/*.c; x=$(wc *.d); done; ls *.e"), ["ls: *.a", "for: *.b", "loop ls: $d/*.c", "ls: *.e", "loop wc: *.d"]);
        assert_eq!(live("while read d\ndo\n  ls $d/*.a\ndone < list\necho do *.b"), ["loop ls: $d/*.a", "echo: *.b"]);
    }

    #[test]
    fn a_broken_script_is_read_to_its_end() {
        for script in ["ls 'a", "ls \"a", "x=$(ls", "ls `a", "ls (", "a) ls;;", "cat <<EOF", "ls \\", &"(".repeat(100_000), &"$(".repeat(100_000), &"\"$(".repeat(100_000)] {
            read(script);
        }
    }
}
