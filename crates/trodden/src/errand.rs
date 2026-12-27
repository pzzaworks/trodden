//! Tells a small errand, such as "fix the typo in the README", from a request
//! about something, and English from every other language.

use agent_sessions::seek::{EMPTY, stems};

/// What people do to anything, and what goes wrong with it, as `stems` has it. Two texts that share such a word may be about two things.
const CHORES: &[&str] = &[
    "fix", "fixe", "fixed", "fixin", "chang", "updat", "renam", "bump", "run", "rerun", "runni", "execu", "commi", "push", "pull", "merge", "relea", "publi", "deplo", "ship", "test", "teste", "testi", "check", "verif", "inspe", "revie", "refac", "clean", "tidy", "impro", "corre", "repai", "adjus", "tweak", "move", "creat", "=delete", "inser", "repla", "upgra", "downg", "insta", "forma", "lint", "show", "see", "look", "open", "tell", "expla", "list", "find", "give", "put", "set", "start", "stop", "work", "worki", "fail", "faili", "faile", "broke", "break", "wrong", "bad", "bette", "small", "littl", "large", "big", "typo", "mista", "error", "bug", "issue", "probl", "depen", "packa", "versi", "code", "funct", "metho", "varia", "file", "folde", "line", "proje", "repo", "repos", "branc", "word", "sente", "helpe", "main",
];
/// Things that every project has. Only a talk that was asked about one is about it.
const PLACES: &[&str] = &[
    "readm", "doc", "docum", "page", "site", "websi", "link", "front", "butto", "banne", "=picture", "icon", "logo", "title", "heade", "foote", "menu", "navba", "text", "=colour", "font", "size", "setti", "app", "scree", "layou", "style", "theme", "compo", "modul", "scrip", "confi", "comme", "log", "build", "src", "lib", "index", "json", "mjs", "tsx", "html", "css",
];

pub fn is_chore(word: &str) -> bool {
    CHORES.contains(&word)
}

pub fn is_place(word: &str) -> bool {
    PLACES.contains(&word)
}

/// The shortest words of an English sentence that are rare in others. `stems` leaves them out.
const SHORT: &[&str] = &["is", "it", "to", "of", "we", "my", "be", "if", "at", "by"];
/// Every third word of an English request stands in `EMPTY` or `SHORT`, and hardly one of any other.
const ENGLISH: usize = 10;

/// Whether somebody wrote in English, so that the words Trodden knows say something about it.
pub fn is_english(text: &str) -> bool {
    let words: Vec<String> = text.split(|sign: char| !sign.is_alphanumeric()).filter(|word| word.chars().any(char::is_alphabetic)).map(str::to_lowercase).collect();
    let known = words.iter().filter(|word| SHORT.contains(&word.as_str()) || stems(word).iter().any(|word| EMPTY.contains(&word.as_str()))).count();
    let (latin, letters) = text.chars().filter(|sign| sign.is_alphabetic()).fold((0, 0), |(latin, all), sign| (latin + usize::from(sign.is_ascii()), all + 1));
    known * ENGLISH >= words.len() && 2 * latin >= letters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_known_by_its_small_words() {
        for text in ["The seat is sold twice when two people pay", "ok do the export thing as we said", "Do we store IP addresses on submissions?"] {
            assert!(is_english(text), "{text}");
        }
        for text in ["lorem ipsum dolor sit amet consectetur", "αβγδ εζηθ ικλμ", "漢字漢字 src/cart.ts 漢字", "Zorpa mi `the_cart` velunta drizo kemta palo rin sovade tik"] {
            assert!(!is_english(text), "{text}");
        }
    }
}
