//! Finds the sentences in which somebody chose something, and those that say
//! what was tried and given up, in five languages. It rather misses one than
//! shows a sentence that settles nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use agent_sessions::seek::plain;
use agent_sessions::words::{hide, line};
use regex::Regex;
use serde::Serialize;

use crate::errand::{is_chore, is_place};
use crate::trail::{Turn, moment, telling};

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
    "karar", "sectim", "sectik", "tercih", "yerine", "cunku", "diye", "icin", "dene", "ilk ",
    "habe mich", "haben uns", "entsch", "wir ", "statt", "anstelle", "weil", "denn", "damit", "versuch", "probier",
    "eleg", "opte por", "optamos", "escog", "acordamos", "quedamos", "en lugar", "en vez", "porque", "ya que", "para que", "probe", "probamos", "probado", "intent",
    "choisi", "retenu", "on part", "on reste", "nous rest", "au lieu", "plutot", "parce", "car ", "puisqu", "essaye", "tente", "teste", "doubled", "broke", "worse", "slower", "too slow",
    "back", "revert", "undid", "undone", "gave ", "given up", "abandon", "discard", "removed it", "threw", "dropped", "geri ", "vazgec", "iptal", "zuruck", "ruckgang", "verworfen", "aufgegeben", "deshi", "descart", "lo quite", "volvi", "annule", "retire", "arriere", "enleve", "ecarte",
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

// All of them see a text in small letters and without marks: `cunku` is `çünkü`.
any_of!(
    CHOSE,
    r"(?:i|we)(?: have|'ve)? (?:\w+ly |also |then )?(?:chose|chosen|picked|opted|settled on|went with|decided (?:to|on|against|that|for)|agreed (?:to|on|that)|stuck with|standardi[sz]ed on)\b",
    r"we(?:'re| are)? (?:go|going|stay|staying|stick|sticking) with\b",
    r"^(?:decision|decided|agreed|settled|chosen|karar|entscheidung)\s*:",
    r"it was (?:decided|agreed)\b",
    r"karar (?:verdim|verdik|aldik|kildik|verildi|alindi)\b",
    r"(?:kararlastir(?:dik|ildi)|sectim|sectik|tercih (?:ettim|ettik|edildi))\b",
    r"(?:ich habe mich|wir haben uns) (?:fur|gegen|entschieden)\b",
    r"wir (?:nehmen|bleiben bei|setzen auf|haben beschlossen)\b",
    r"(?:elegi|elegimos|decidi|decidimos|opte por|optamos por|escogi|escogimos|acordamos|nos quedamos con|se decidio)\b",
    r"(?:j'ai|nous avons|on a) (?:choisi|decide|opte|retenu)\b",
    r"(?:on (?:part|reste) (?:sur|avec)|nous restons (?:sur|avec))\b",
);
any_of!(
    /// How somebody says what they did, or do from now on. With a reason it is a choice.
    DID,
    r"(?:we|i) (?:\w+ )?(?:don't|do not|didn't (?:add|use|make|put|include|store)|did not (?:add|use|make|put|include|store)|never|use|used|keep|kept|store|stored|put|set|added|made|left out|limit|limited|skip|split|moved|built)\b",
    r"\w*(?:kullandim|kullanmadim|kullaniyoruz|kullandik|ekledim|eklemedim|eklemedik|koydum|koymadim|koyduk|kapattim|kapattik|cikardim|cikardik|ayirdim|ayirdik|tuttum|tutuyoruz|sakliyoruz)\b",
    r"(?:ich|wir) (?:nehme|nehmen|nutze|nutzen|verwende|verwenden|speichern|behalten|lassen|habe\b.*(?:genommen|verwendet|weggelassen))\b",
    r"(?:usamos|uso|guardamos|puse|pusimos|deje|dejamos|anadi|quite)\b", r"(?:j'ai (?:mis|garde|laisse|utilise|ajoute|retire)|on (?:utilise|garde|laisse))\b",
);
any_of!(PURPOSE, r"on purpose\b", r"deliberately\b", r"bilerek\b", r"bilincli olarak\b", r"bewusst\b", r"absichtlich\b", r"a proposito\b", r"expres\b", r"volontairement\b");
any_of!(REASON, r"because\b", r"since\b", r"so that\b", r"cunku\b", r"diye\b", r"\w+(?:digi|dugu|tigi|tugu)\w* icin\b", r"weil\b", r"denn\b", r"damit\b", r"porque\b", r"ya que\b", r"para que\b", r"parce que?\b", r"car\b", r"puisque?\b");
any_of!(SWAP, r"instead of\b", r"rather than\b", r"yerine\b", r"statt\b", r"anstatt\b", r"anstelle\b", r"en lugar de\b", r"en vez de\b", r"au lieu d", r"plutot qu");
any_of!(
    /// What a sentence with `instead of` has when it says how things are from now on.
    HOLDS,
    r"(?:we|i|it|they|now) (?:\w+ )?(?:use|uses|used|keep|keeps|kept|store|stores|stored|run|runs|take|takes|took|send|sends|write|writes|read|reads|build|builds|built|moved|switched|show|shows|count|counts|put)\b",
    r"(?:is|are) now\b", r"now \w+",
    r"(?:artik|kullan(?:iyoruz|dim|dik|ildi|iliyor|acagiz|alim)|gec(?:tik|tim|iyoruz)|tut(?:uyoruz|uluyor))\b",
    r"(?:jetzt|nun|ab sofort|(?:wir|ich) \w+)\b",
    r"(?:ahora|usamos|usaremos|guardamos|uso)\b",
    r"(?:maintenant|desormais|(?:on|nous) (?:utilise|utilisons|garde|gardons))\b",
);
any_of!(
    /// What a user writes who settles something.
    ORDERS,
    r"(?:let'?s|we|please|just|and|but|then) (?:use|take|keep|go with|store|make it)\b", r"^(?:use|take|keep|go with|store)\b",
    r"\w*(?:kullan|kullanalim|olsun|kalsin|koy|gecelim|yapalim)\b",
    r"(?:nimm|nehmen wir|lass uns|verwende|nutze)\b", r"(?:usa|usemos|vamos con)\b", r"(?:utilise|prends|prenons|gardons)\b",
);
any_of!(
    /// And in a few words, after the agent has asked: "let's do Hetzner".
    PICKS,
    r"^(?:(?:ok|okay|yes|no|then|yeah|sure|fine|alright),? )*(?:let'?s (?:do|go with|take|use)|(?:we )?(?:go with|take|use)) \S+(?: \S+){0,3}$",
    r"^(?:(?:ok|tamam|yok|evet|hayir|o zaman),? )*\S+(?: \S+){0,2} (?:olsun|kalsin|kullanalim)\b",
    r"^(?:(?:ok|gut|ja|nein|dann),? )*(?:wir nehmen|nehmen wir|nimm) \S+(?: \S+){0,3}$",
    r"^(?:(?:ok|vale|si|no|entonces),? )*(?:usa|usemos|vamos con|mejor) \S+(?: \S+){0,3}$", r"^(?:(?:ok|oui|non|alors),? )*(?:prends|prenons|on prend|utilise) \S+(?: \S+){0,3}$",
);
any_of!(
    /// Nothing is settled yet, or it is up to somebody.
    OPEN,
    r"(?:could|would|should|might|may|if|unless|whether|either|recommend\w*|suggest\w*|propos\w+|options?|undecided|perhaps|maybe|probably|until you|once you|when you|up to you|you (?:can|decide|choose|want|need)|to decide|your (?:call|decision|choice)|(?:not|never|haven't|hasn't|didn't) (?:yet )?(?:decided?|chosen?|settled?|picked?)|want me|let me know|i'd|i can|i could)\b",
    r"(?:ister\w*|onerir\w*|oneri\w*|bence|belki|senin karar\w*|kararin\w*|kararlari\w*|olabilir\w*|gerekir\w*|gerekiyor|gereken\w*|lazim|soyle|dersen|verirsen|mi|mu|miyim|muyum|misin|musun|miyiz|muyuz|eger)\b",
    r"(?:wenn|falls|ob|konnte\w*|wurde\w*|sollte\w*|vielleicht|empfehl\w*|vorschlag\w*)\b",
    r"(?:si|podria\w*|deberia\w*|quiza\w*|recomiend\w*|sugier\w*|propon\w*)\b",
    r"(?:pourrai\w*|devrai\w*|peut-etre|recommand\w*|suggere\w*)\b",
);
any_of!(
    /// It is about this hour, or about something the sentence before it named.
    PASSING,
    r"(?:i'm (?:\w+ )?\w+ing|not yet|yet|still|for the moment|committed?|pushed?|touch|minutes? (?:left|ago)|today|tonight|done like this|did it this way|chose (?:it|that|this|them)|picked (?:it|that|this|them))\b",
    r"(?:henuz|simdi|simdilik|su an|hala|bugun|commit\w*|push\w*|yayinla\w*|gonder\w*|boyle yap\w*|oyle yap\w*|oyle birak\w*|(?:onu|onlari|bunu|bunlari|sunu)(?: da)?|(?:onun|bunun|senin|benim) (?:icin|yerine)|dakika icinde)\b",
    r"(?:gerade|noch nicht|noch immer|vorerst|heute)\b", r"(?:todavia|por ahora|hoy)\b", r"(?:pas encore|pour l'instant|aujourd'hui)\b",
    r"^bu\b", r"(?:oraya|buraya|(?:o|bu|su) (?:satir|dosya|kisim|kismi|cumle|kural)\w*)\b", r"(?:that (?:line|file|part|sentence|rule|one))\b", r"(?:ikinci|birinci|ucuncu|ilki|hepsi|oyle|boyle|(?:tek|bir) sey)\w*\b", r"(?:the (?:first|second|third|last|other)|both of|all of|(?:do|use|take|with) (?:it|that|this|them|both|all))\b",
    r"^(?:(?:then|so|and|but|also) )?(?:it|that|this|they|these|those|both)\b", r"(?:as a trial|(?:a|the) (?:comment|test|note)s?)\b",
);
any_of!(
    /// The sentence says what was wrong, and not what was chosen.
    FAULT,
    r"(?:bugs?|fix|root cause|the (?:problem|issue|cause|reason)|wrong\w*|by mistake|mistakenly|accidentally|was|were|used to|had|failed|fails|broken)\b",
    r"(?:yanlis\w*|hata\w*|sorun\w*|sebep|sebebi|vardi|\w+(?:iyordu|uyordu))\b",
    r"(?:fehler\w*|falsch\w*|versehentlich|war|waren)\b", r"(?:errores|era|eran|estaba|fallaba)\b", r"(?:erreur\w*|etait|etaient)\b",
);
any_of!(
    TRIED,
    r"(?:i|we)(?: have|'ve)? (?:\w+ )?(?:tried|attempted|tested|experimented)\b", r"^(?:tried|first try|first attempt)\b", r"(?:my|the|our) (?:first|second|earlier) (?:try|attempt|version|approach|idea)\b", r"trying\b",
    r"(?:dene(?:dim|dik|yince|digim|digimiz|ndi)|ilk (?:deneme|surum|fikir|yol)\w*)\b",
    r"(?:versucht|probiert|ausprobiert|(?:erster|mein) versuch)\b", r"(?:probe|probamos|intente|intentamos|he probado)\b", r"(?:essaye|tente|teste)\b",
);
any_of!(
    FAILED,
    r"(?:(?:did not|didn't|does not|doesn't) (?:work|help|hold|scale|pay off|fit)|made (?:it|things|everything|\w+ \w+) (?:slower|worse|harder|larger)|(?:was|were|is|ran|came out|got)\b.{0,25}\b(?:slower|worse)|no (?:gain|better|faster|effect)|doubled|tripled|broke|too slow|gained nothing)\b",
    r"(?:ise yaramadi|calismadi|olmadi|tutmadi|yavasla(?:tti|di)|kotulesti\w*|bozdu|bozuldu|fark etmedi|fayda (?:etmedi|saglamadi)|faydasi olmadi|daha (?:yavas|kotu)|hiz kazandirmadi|ise yaramiyor)\b",
    r"(?:nicht (?:funktioniert|geklappt|geholfen)|brachte nichts|half nicht|(?:war|wurde|lief)\b.{0,25}\b(?:langsamer|schlechter)|verdoppelt\w*|zu langsam)\b",
    r"(?:no (?:funciono|sirvio|ayudo)|empeoro|mas lent\w+|peor|duplico|rompio)\b",
    r"(?:pas (?:marche|fonctionne|aide)|plus lent\w*|pire|double|casse)\b",
);
any_of!(
    BACK,
    r"(?:took|taken|backed|rolled|put|pulled) (?:it|that|this|them|the \w+|both|all of it)?\s?(?:back|out)\b", r"(?:reverted|undid|undone|dropped (?:it|that|this|the (?:idea|plan|change|approach))|gave (?:it |that |this )?up|given up|abandoned|discarded|went back to|removed it again|threw (?:it|that) away)\b",
    r"(?:geri (?:aldim|aldik|alindi|cektim|dondum|donduk)|vazgectim|vazgectik|vazgecildi|iptal ettim|iptal ettik)\b",
    r"(?:zuruckgenommen|ruckgangig gemacht|verworfen|aufgegeben|zuruckgebaut|nahm ich zuruck)\b",
    r"(?:reverti|revertimos|deshice|deshicimos|descarte|descartamos|abandone|lo quite|volvi a)\b",
    r"(?:annule|retire|abandonne|ecarte|revenu en arriere|enleve)\b",
);
any_of!(
    /// Somebody broke something to see a check fail, asked for the step back, or says how one could go back.
    STAGED,
    r"(?:as (?:it should|expected|intended|you (?:asked|wanted|said))|on purpose|deliberately|to (?:see|check|prove|make sure|confirm)|proves?|can be|to (?:revert|undo)|nothing (?:was|is)|not (?:reverted|dropped|undone)|at your)\b",
    r"(?:bilerek|beklendigi gibi|istedigin\w*|dedigin\w*|kanit\w*|gormek icin|emin olmak icin|alinabil\w*|alinamaz|alinamiyor)\b",
    r"(?:absichtlich|wie (?:erwartet|gewunscht)|um zu (?:sehen|prufen))\b", r"(?:a proposito|como (?:se esperaba|pediste)|para (?:ver|comprobar))\b", r"(?:expres|comme (?:prevu|demande)|pour (?:voir|verifier))\b",
);

/// A text in small letters without marks, as the patterns above have it. What it quotes, somebody else said or a page does.
fn flat(text: &str) -> String {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""[^"]*"|“[^”]*”|„[^“”]*[“”]|«[^»]*»"#).expect("a valid pattern"));
    let text = QUOTED.replace_all(text, " ");
    text.chars().flat_map(char::to_lowercase).filter_map(plain).map(|sign| if matches!(sign, '’' | '‘') { '\'' } else { sign }).filter(|sign| *sign != '*').collect()
}

/// The sentences of a text without its code, tables, headings and quotes, each also as `flat` has it. A reason that is a sentence of its own stays with the one before it.
fn sentences(text: &str) -> Vec<(String, String)> {
    const GROUNDS: &[&str] = &["because ", "that is because ", "that's because ", "the reason ", "otherwise", "cunku ", "sebebi", "yoksa ", "weil ", "sonst ", "porque ", "parce que ", "sinon"];
    let mut out: Vec<(String, String)> = Vec::new();
    let mut code = false;
    for row in text.lines().map(str::trim) {
        if row.starts_with("```") {
            code = !code;
            continue;
        }
        if code || row.starts_with(['|', '>', '#']) {
            continue;
        }
        let row = row.trim_start_matches(|sign: char| sign.is_ascii_digit()).trim_start_matches(['-', '*', '+', '•', '.', ')', ' ']);
        let row = row.replace("**", "").replace("__", "");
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
    pick(text, |flat| (CHOSE.is_match(flat) || SWAP.is_match(flat) && ORDERS.is_match(flat)) && !OPEN.is_match(flat))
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
    fn a_choice_is_known_in_five_languages() {
        for text in [
            "We go with Postgres instead of a file per tenant, because two workers write at once.",
            "I chose cents for every price, because the bank sends cents.",
            "Decision: receipts are printed on the server.",
            "Fiyatlar için kuruş yerine sent kullanıyoruz, çünkü banka sent ile çalışıyor.",
            "Makbuzları sunucuda basmaya karar verdim, çünkü telefonun yazıcısı yok.",
            "Wir haben uns für Postgres entschieden, weil zwei Prozesse zugleich schreiben.",
            "Decidimos guardar los precios en centavos, porque el banco los manda así.",
            "Nous avons choisi Postgres pour les factures, car deux processus écrivent en même temps.",
        ] {
            assert_eq!(chosen(text), [text.to_owned()], "{text}");
        }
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
        assert_eq!(ordered("Postgres olsun", true), ["Postgres olsun"]);
        assert!(ordered("Postgres olsun", false).is_empty(), "nothing had been asked");
        assert!(ordered("ok do it", true).is_empty());
        assert_eq!(ordered("Please use Postgres instead of a file for the invoices.", false), ["Please use Postgres instead of a file for the invoices."]);
    }

    #[test]
    fn what_was_tried_and_given_up_is_known() {
        for text in [
            "I tried a cache for the price list, but it doubled the memory, so I took it back.",
            "I reverted the worker pool for the invoices, because it made the import slower.",
            "Fiyat listesi için önbellek denedim, belleği iki katına çıkardı, geri aldım.",
            "Ich habe einen Cache für die Preisliste versucht, das hat nicht geholfen.",
            "Probé una caché para la lista de precios y no funcionó.",
            "J'ai essayé un cache pour la liste des prix, mais c'était plus lent.",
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
