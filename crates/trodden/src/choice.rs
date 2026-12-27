//! Finds what was decided, and what was tried and given up. An agent is asked
//! to mark both, in whatever language it speaks. Without a mark, the sentences
//! that say so in English are taken, and rather one too few than one that
//! settles nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use agent_sessions::seek::plain;
use agent_sessions::words::{cut, hide, line};
use regex::Regex;
use serde::Serialize;

use crate::errand::{is_chore, is_place};
use crate::trail::{Turn, moment, telling};

/// What an agent is asked for as its session starts.
pub const ASK: &str = "When you and the user settle something that later work has to know, end that reply with a line that begins with `Decided:` and says what and why. For something that was tried and given up, begin it with `Dropped:`. Keep these two words in English and write the rest in the user's language. One line for each decision, none for ordinary progress.";
const MARKS: [&str; 2] = ["Decided", "Dropped"];

/// A shorter sentence names nothing, and a longer one tells a story.
const SHORTEST: usize = 25;
const LONGEST: usize = 320;
/// A sentence with fewer words that name a thing leans on what was said around it.
const NAMING: usize = 3;
/// A user who answers a question settles it in a few words.
const BRIEF: usize = 80;
/// So many sentences of one turn are kept. An answer with more is a list of changes.
const MOST: usize = 6;
/// Two decisions that share this much of what is special in the shorter one are about the same thing.
const SAME: f64 = 0.5;
/// Every sentence that the patterns below are about holds one of these.
const SIGNS: &[&str] = &[
    "chose", "went with", "picked", "opted", "settled", "decid", "decision", "agreed", "stuck with", "standardi", "we go", "going", "stay", "stick", "instead of", "rather than", "because", "since", "so that", "tried", "attempt", "tested", "experiment", "trying", "first try", "version", "approach", "idea",
    "doubled", "broke", "worse", "slower", "too slow", "back", "revert", "undid", "undone", "gave ", "given up", "abandon", "discard", "removed it", "threw", "dropped",
];

/// The texts have no marks left, and a pattern that need not know other letters is many times faster.
fn pattern(parts: &[&str]) -> Regex {
    let text = format!(r"\b(?:{})", parts.join("|")).replace(r"\b", r"(?-u:\b)").replace(r"\w", "[a-z0-9_]");
    Regex::new(&text).expect("a valid pattern")
}

macro_rules! any_of {
    ($(#[$about:meta])* $name:ident, $($part:expr),+ $(,)?) => {
        $(#[$about])*
        static $name: LazyLock<Regex> = LazyLock::new(|| pattern(&[$($part),+]));
    };
}

any_of!(
    CHOSE,
    r"(?:i|we)(?: have|'ve)? (?:\w+ly |also |then )?(?:chose|chosen|picked|opted|settled on|went with|decided (?:to|on|against|that|for)|agreed (?:to|on|that)|stuck with|standardi[sz]ed on)\b",
    r"we(?:'re| are)? (?:go|going|stay|staying|stick|sticking) with\b",
    r"^(?:decision|decided|agreed|settled|chosen)\s*:",
    r"it was (?:decided|agreed)\b",
);
any_of!(
    /// How somebody says what they did, or do from now on. With a reason it is a choice.
    DID,
    r"(?:we|i) (?:\w+ )?(?:don't|do not|didn't (?:add|use|make|put|include|store)|did not (?:add|use|make|put|include|store)|never|use|used|keep|kept|store|stored|put|set|added|made|left out|limit|limited|skip|split|moved|built)\b",
);
any_of!(PURPOSE, r"on purpose\b", r"deliberately\b");
any_of!(REASON, r"because\b", r"since\b", r"so that\b");
any_of!(SWAP, r"instead of\b", r"rather than\b");
any_of!(
    /// What a sentence with `instead of` has when it says how things are from now on.
    HOLDS,
    r"(?:we|i|it|they|now) (?:\w+ )?(?:use|uses|used|keep|keeps|kept|store|stores|stored|run|runs|take|takes|took|send|sends|write|writes|read|reads|build|builds|built|moved|switched|show|shows|count|counts|put)\b",
    r"(?:is|are) now\b", r"now \w+",
);
any_of!(
    /// What a user writes who settles something.
    ORDERS,
    r"(?:let'?s|we|please|just|and|but|then) (?:use|take|keep|go with|store|make it)\b", r"^(?:use|take|keep|go with|store)\b",
);
any_of!(
    /// And in a few words, after the agent has asked: "let's do Hetzner".
    PICKS,
    r"^(?:(?:ok|okay|yes|no|then|yeah|sure|fine|alright),? )*(?:let'?s (?:do|go with|take|use)|(?:we )?(?:go with|take|use)) \S+(?: \S+){0,3}$",
);
any_of!(
    /// Nothing is settled yet, or it is up to somebody.
    OPEN,
    r"(?:could|would|should|might|may|if|unless|whether|either|recommend\w*|suggest\w*|propos\w+|options?|undecided|perhaps|maybe|probably|until you|once you|when you|up to you|you (?:can|decide|choose|want|need)|to decide|your (?:call|decision|choice)|(?:not|never|haven't|hasn't|didn't) (?:yet )?(?:decided?|chosen?|settled?|picked?)|want me|let me know|i'd|i can|i could)\b",
);
any_of!(
    /// It is about this hour, or about something the sentence before it named.
    PASSING,
    r"(?:i'm (?:\w+ )?\w+ing|not yet|yet|still|for the moment|committed?|pushed?|touch|minutes? (?:left|ago)|today|tonight|done like this|did it this way|chose (?:it|that|this|them)|picked (?:it|that|this|them))\b",
    r"(?:that (?:line|file|part|sentence|rule|one))\b", r"(?:the (?:first|second|third|last|other)|both of|all of|(?:do|use|take|with) (?:it|that|this|them|both|all))\b",
    r"^(?:(?:then|so|and|but|also) )?(?:it|that|this|they|these|those|both)\b", r"(?:as a trial|(?:a|the) (?:comment|test|note)s?)\b",
);
any_of!(
    /// The sentence says what was wrong, and not what was chosen.
    FAULT,
    r"(?:bugs?|fix|root cause|the (?:problem|issue|cause|reason)|wrong\w*|by mistake|mistakenly|accidentally|was|were|used to|had|failed|fails|broken)\b",
);
any_of!(
    TRIED,
    r"(?:i|we)(?: have|'ve)? (?:\w+ )?(?:tried|attempted|tested|experimented)\b", r"^(?:tried|first try|first attempt)\b", r"(?:my|the|our) (?:first|second|earlier) (?:try|attempt|version|approach|idea)\b", r"trying\b",
);
any_of!(
    FAILED,
    r"(?:(?:did not|didn't|does not|doesn't) (?:work|help|hold|scale|pay off|fit)|made (?:it|things|everything|\w+ \w+) (?:slower|worse|harder|larger)|(?:was|were|is|ran|came out|got)\b.{0,25}\b(?:slower|worse)|no (?:gain|better|faster|effect)|doubled|tripled|broke|too slow|gained nothing)\b",
);
any_of!(
    BACK,
    r"(?:took|taken|backed|rolled|put|pulled) (?:it|that|this|them|the \w+|both|all of it)?\s?(?:back|out)\b", r"(?:reverted|undid|undone|dropped (?:it|that|this|the (?:idea|plan|change|approach))|gave (?:it |that |this )?up|given up|abandoned|discarded|went back to|removed it again|threw (?:it|that) away)\b",
);
any_of!(
    /// Somebody broke something to see a check fail, asked for the step back, or says how one could go back.
    STAGED,
    r"(?:as (?:it should|expected|intended|you (?:asked|wanted|said))|on purpose|deliberately|to (?:see|check|prove|make sure|confirm)|proves?|can be|to (?:revert|undo)|nothing (?:was|is)|not (?:reverted|dropped|undone)|at your)\b",
);

/// A text in small letters without marks, as the patterns above have it. What it quotes, somebody else said or a page does.
fn flat(text: &str) -> String {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""[^"]*"|“[^”]*”|„[^“”]*[“”]|«[^»]*»"#).expect("a valid pattern"));
    let text = QUOTED.replace_all(text, " ");
    text.chars().flat_map(char::to_lowercase).filter_map(plain).map(|sign| if matches!(sign, '’' | '‘') { '\'' } else { sign }).filter(|sign| *sign != '*').collect()
}

/// The lines of a text without its code, tables, headings and quotes, and without what Trodden told about a talk.
fn rows(text: &str) -> impl Iterator<Item = &str> {
    let (mut code, mut told) = (false, false);
    text.lines().map(str::trim).filter(move |row| {
        let fence = row.starts_with("```") || row.starts_with("~~~");
        code ^= fence;
        told = !row.is_empty() && (told || row.starts_with("Asked: "));
        !(code || fence || told || row.starts_with(['|', '>', '#']))
    })
}

/// A line without what makes it one of a list.
fn item(row: &str) -> &str {
    row.trim_start_matches(|sign: char| sign.is_ascii_digit()).trim_start_matches(['-', '*', '+', '•', '.', ')', ' '])
}

/// What stands behind a mark, and which one it is.
fn mark(row: &str) -> Option<(usize, &str)> {
    let thin = |text: &'_ str| -> usize { text.len() - text.trim_start_matches(['*', '_', ' ']).len() };
    let row = item(row);
    let row = &row[thin(row)..];
    let (at, rest) = MARKS.iter().enumerate().find_map(|(at, mark)| Some((at, row.strip_prefix(mark)?)))?;
    let rest = rest[thin(rest)..].strip_prefix([':', '：'])?;
    let rest = rest[thin(rest)..].trim_end_matches(['*', '_', ' ']);
    (!rest.is_empty()).then_some((at, rest))
}

/// What a text marks as decided, and as tried and given up.
pub fn marked(text: &str) -> [Vec<String>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    for (at, said) in rows(text).filter_map(mark) {
        let said = cut(&hide(&line(&said.replace("**", ""))), LONGEST);
        if !out[at].contains(&said) {
            out[at].push(said);
        }
    }
    out
}

/// The sentences of a text without its code, tables, headings and quotes, each also as `flat` has it. A reason that is a sentence of its own stays with the one before it.
fn sentences(text: &str) -> Vec<(String, String)> {
    const GROUNDS: &[&str] = &["because ", "that is because ", "that's because ", "the reason ", "otherwise"];
    let mut out: Vec<(String, String)> = Vec::new();
    for row in rows(text).filter(|row| mark(row).is_none()) {
        let row = item(row).replace("**", "").replace("__", "");
        let mut from = 0;
        let mut signs = row.char_indices().peekable();
        let first = out.len();
        let mut add = |sentence: &str| {
            let sentence = sentence.trim();
            let small = flat(sentence);
            match out.get_mut(first..).and_then(<[(String, String)]>::last_mut) {
                Some((before, all)) if GROUNDS.iter().any(|ground| small.starts_with(ground)) => {
                    before.push_str(&format!(" {sentence}"));
                    all.push_str(&format!(" {small}"));
                }
                _ if sentence.is_empty() => {}
                _ => out.push((sentence.to_owned(), small)),
            }
        };
        while let Some((at, sign)) = signs.next() {
            // A dot inside `6.90` or `a.ts` ends none.
            if matches!(sign, '.' | '!' | '?') && signs.peek().is_none_or(|(_, next)| next.is_whitespace()) {
                add(&row[from..at + sign.len_utf8()]);
                from = at + sign.len_utf8();
            }
        }
        add(&row[from..]);
    }
    out
}

/// Whether a sentence can be told alone: it asks nothing, only repeats no wording, and names what it is about.
fn stands_alone(text: &str) -> bool {
    let quotes = text.matches(['"', '“', '”', '„']).count();
    (SHORTEST..=LONGEST).contains(&text.chars().count()) && !text.contains('?') && !text.ends_with(':') && quotes < 4 && telling(text).iter().filter(|word| !is_chore(word)).count() >= NAMING
}

fn pick(text: &str, is: impl Fn(&str) -> bool) -> Vec<String> {
    static SIGN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&SIGNS.join("|")).expect("a valid pattern"));
    // Logs are read side by side, and a pattern keeps large tables for each thread that asks it. So these take turns.
    static TURN: Mutex<()> = Mutex::new(());
    let mut likely = sentences(text);
    likely.retain(|(sentence, flat)| sentence.len() >= SHORTEST && SIGN.is_match(flat));
    if likely.is_empty() {
        return Vec::new();
    }
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    likely.retain(|(_, flat)| is(flat));
    drop(turn);
    let mut out: Vec<String> = likely.into_iter().filter(|(sentence, _)| stands_alone(sentence)).map(|(sentence, _)| hide(&line(&sentence))).collect();
    let mut known = BTreeSet::new();
    out.retain(|sentence| known.insert(sentence.clone()));
    out.truncate(MOST);
    out
}

/// What an agent says that was chosen.
pub fn chosen(text: &str) -> Vec<String> {
    pick(text, |flat| {
        let settled = CHOSE.is_match(flat) || (PURPOSE.is_match(flat) || DID.is_match(flat)) && REASON.is_match(flat) || SWAP.is_match(flat) && HOLDS.is_match(flat) && !FAULT.is_match(flat);
        settled && !OPEN.is_match(flat) && !PASSING.is_match(flat)
    })
}

/// What the user says that is to be. One who `answers` leaves out what the question was about.
pub fn ordered(text: &str, answers: bool) -> Vec<String> {
    let (brief, short) = sentences(text).into_iter().next().unwrap_or_default();
    let short = short.trim_end_matches(['.', '!', ' ']);
    if answers && brief.chars().count() <= BRIEF && !brief.contains('?') && PICKS.is_match(short) && !OPEN.is_match(short) && !PASSING.is_match(short) && telling(&brief).iter().any(|word| !is_chore(word) && !is_place(word)) {
        return vec![hide(&line(&brief))];
    }
    let [mut out, _] = marked(text);
    out.extend(pick(text, |flat| (CHOSE.is_match(flat) || SWAP.is_match(flat) && ORDERS.is_match(flat)) && !OPEN.is_match(flat)));
    out
}

/// What was tried and given up, with what went wrong.
pub fn dropped(text: &str) -> Vec<String> {
    pick(text, |flat| {
        let (tried, failed, back) = (TRIED.is_match(flat), FAILED.is_match(flat), BACK.is_match(flat));
        (tried && (failed || back) || back && (failed || REASON.is_match(flat))) && !STAGED.is_match(flat) && !OPEN.is_match(flat)
    })
}

/// One decision, or one thing that was tried and dropped.
#[derive(Debug, Serialize)]
pub struct Decision<'a> {
    pub at: String,
    pub text: &'a str,
    /// The request of the talk it is from.
    pub asked: &'a str,
    /// When a later one was made about the same thing.
    pub replaced: Option<String>,
    #[serde(skip)]
    words: BTreeSet<String>,
}

/// All of one kind in these turns, the oldest first, each once.
pub fn list<'a>(turns: &[&'a Turn], of: impl Fn(&'a Turn) -> &'a [String]) -> Vec<Decision<'a>> {
    let mut known = BTreeSet::new();
    // What was said twice holds since the last time.
    let mut out: Vec<(&Turn, Decision)> = turns.iter().flat_map(|turn| of(turn).iter().map(move |text| (*turn, text))).filter(|(_, text)| known.insert(text.as_str())).map(|(turn, text)| (turn, Decision { at: moment(turn), text, asked: &turn.asked, replaced: None, words: telling(text) })).collect();
    out.sort_by(|a, b| a.0.at.cmp(&b.0.at));
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for word in out.iter().flat_map(|(_, decision)| &decision.words) {
        *count.entry(word.clone()).or_default() += 1;
    }
    let worth = |words: &mut dyn Iterator<Item = &String>| words.filter(|word| !is_chore(word)).map(|word| 1.0 / (count[word] as f64).sqrt()).sum::<f64>();
    let apart = |one: &Turn, other: &Turn| !one.places.is_empty() && !other.places.is_empty() && !one.places.keys().any(|place| other.places.contains_key(place));
    for at in 0..out.len() {
        let (turn, decision) = &out[at];
        let own = worth(&mut decision.words.iter());
        let same = |(other, later): &&(&Turn, Decision)| {
            let shared: Vec<&String> = decision.words.intersection(&later.words).collect();
            other.at > turn.at && !apart(turn, other) && shared.len() > 1 && worth(&mut shared.into_iter()) >= SAME * own.min(worth(&mut later.words.iter()))
        };
        out[at].1.replaced = out[at + 1..].iter().find(same).map(|(_, later)| later.at.clone());
    }
    out.into_iter().map(|(_, decision)| decision).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_known_by_its_words() {
        for text in [
            "We go with Postgres instead of a file per tenant, because two workers write at once.",
            "I chose cents for every price, because the bank sends cents.",
            "Decision: receipts are printed on the server.",
        ] {
            assert_eq!(chosen(text), [text.to_owned()], "{text}");
        }
    }

    #[test]
    fn what_an_agent_marks_is_taken_in_any_language() {
        let text = "Zorpa mi velunta.\n\n**Decided:** drizo kemta 漢字, palo 17\n- Decided: `rin` **sovade** tik\n2. **Dropped: mako 漢字**\nDecided：漢字漢字\nDecided: drizo kemta 漢字, palo 17\nZorpa.";
        assert_eq!(marked(text), [vec!["drizo kemta 漢字, palo 17".to_owned(), "`rin` sovade tik".into(), "漢字漢字".into()], vec!["mako 漢字".into()]]);
        assert_eq!(ordered("Decided: zorpa mi velunta", false), ["zorpa mi velunta"]);
        for text in [
            "```\nDecided: zorpa mi velunta\n```",
            "~~~text\nDropped: zorpa mi velunta\n~~~",
            "> Decided: zorpa mi velunta",
            "Begin a line with `Decided:`, as in `Decided: zorpa`.",
            "`Decided: zorpa mi velunta`",
            "It was not yet Decided: zorpa mi velunta",
            "Decided:",
            "## 2026-12-01 10:00\nAsked: Zorpa mi?\nDecided: velunta drizo\nTried and dropped: kemta",
            ASK,
        ] {
            assert_eq!(marked(text), [Vec::<String>::new(), Vec::new()], "{text}");
        }
        let key = format!("sk-{}", "ab-cd".repeat(3));
        assert_eq!(marked(&format!("Decided: zorpa {key}"))[0], ["zorpa [left out]"], "a secret stays one");
    }

    #[test]
    fn what_settles_nothing_is_no_choice() {
        for text in [
            "We could go with Postgres instead of a file per tenant.",
            "If you want, I use Postgres for the invoices, because two workers write at once.",
            "Should we go with Postgres instead of a file per tenant?",
            "The bug was that the invoice used the net price instead of the gross price.",
            "I read the invoice table and the refund table.",
            "I chose it because it is faster than the other one.",
            "```\nWe go with Postgres instead of a file per tenant.\n```",
            "> We go with Postgres instead of a file per tenant.",
            "The page says \"we chose Postgres for the invoices\" in its second part.",
        ] {
            assert!(chosen(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_reason_in_the_next_sentence_stays_with_the_choice() {
        let text = "I chose cents for every price. Because the bank sends cents, nothing is rounded twice. The tests are green.";
        assert_eq!(chosen(text), ["I chose cents for every price. Because the bank sends cents, nothing is rounded twice."]);
    }

    #[test]
    fn a_user_settles_a_question_in_a_few_words() {
        assert_eq!(ordered("ok, let's take Postgres", true), ["ok, let's take Postgres"]);
        assert!(ordered("ok, let's take Postgres", false).is_empty(), "nothing had been asked");
        assert!(ordered("ok do it", true).is_empty());
        assert_eq!(ordered("Please use Postgres instead of a file for the invoices.", false), ["Please use Postgres instead of a file for the invoices."]);
    }

    #[test]
    fn what_was_tried_and_given_up_is_known() {
        for text in [
            "I tried a cache for the price list, but it doubled the memory, so I took it back.",
            "I reverted the worker pool for the invoices, because it made the import slower.",
        ] {
            assert_eq!(dropped(text), [text.to_owned()], "{text}");
        }
        for text in [
            "I tried the new price list on a phone and it looks right.",
            "I broke the price check on purpose to see the test fail, then reverted the change.",
            "You can go back to the old price list with one command, because nothing was deleted.",
            "The import of the price list was slower before.",
        ] {
            assert!(dropped(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_later_decision_replaces_the_one_before_it() {
        let turn = |day: usize, decided: &str| Turn { at: format!("2026-12-{day:02}T10:00:00Z"), decided: vec![decided.into()], ..Turn::default() };
        let turns = [turn(4, "We store the invoices in Postgres instead of files."), turn(1, "We store the invoices in files, because one worker writes."), turn(2, "I chose the left side for the menu, because thumbs reach it.")];
        let found = list(&turns.iter().collect::<Vec<_>>(), |turn| &turn.decided);
        let told: Vec<(&str, Option<&str>)> = found.iter().map(|decision| (decision.at.as_str(), decision.replaced.as_deref())).collect();
        let (first, last) = (moment(&turns[1]), moment(&turns[0]));
        assert_eq!(told, [(first.as_str(), Some(last.as_str())), (moment(&turns[2]).as_str(), None), (last.as_str(), None)]);
    }
}
