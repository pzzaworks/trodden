//! Tells a small errand, such as "fix the typo in the README", from a request about something.

/// What people do to anything, and what goes wrong with it, as `stems` has it. Two texts that share such a word may be about two things.
const CHORES: &[&str] = &[
    "fix", "fixe", "fixed", "fixin", "chang", "updat", "renam", "bump", "run", "rerun", "runni", "execu", "commi", "push", "pull", "merge", "relea", "publi", "deplo", "ship", "test", "teste", "testi", "check", "verif", "inspe", "revie", "refac", "clean", "tidy", "impro", "corre", "repai", "adjus", "tweak", "move", "creat", "=delet", "inser", "repla", "upgra", "downg", "insta", "forma", "lint", "show", "see", "look", "open", "tell", "expla", "list", "find", "give", "put", "set", "start", "stop", "work", "worki", "fail", "faili", "faile", "broke", "break", "wrong", "bad", "bette", "small", "littl", "large", "big", "typo", "mista", "=error", "bug", "issue", "probl", "depen", "packa", "versi", "code", "funct", "metho", "varia", "=file", "folde", "line", "proje", "repo", "repos", "=branc", "word", "sente", "helpe", "main",
    "duzel", "degis", "gunce", "calis", "kontr", "incel", "sil", "sile", "tasi", "tasiy", "eklen", "eklem", "surum", "yayin", "kucuk", "buyuk", "yazim", "yanli", "bozuk", "bozul", "sorun", "kod", "kodu", "satir", "fonks", "paket", "bagim", "goste", "acikl", "bul", "bulun", "temiz", "duzen", "derle", "testl", "olust", "birle", "kelim",
    "beheb", "behob", "repar", "korri", "ander", "aende", "aktua", "umben", "pruf", "prufe", "pruef", "schau", "zeig", "zeige", "verbe", "klein", "gross", "falsc", "kaput", "ausfu", "fuhre", "entfe", "erset", "versc", "erste", "zeile", "funkt", "abhan", "tippf", "verof", "aufra", "wort",
    "arreg", "corri", "cambi", "actua", "renom", "ejecu", "prueb", "proba", "revis", "limpi", "mejor", "mueve", "mover", "crea", "crear", "muest", "mostr", "peque", "grand", "mal", "roto", "rota", "falla", "fallo", "paque", "codig", "funci", "linea", "proye", "sube", "despl", "quita", "reemp", "errat", "ortog", "palab",
    "modif", "jour", "lance", "netto", "ameli", "depla", "cree", "creer", "montr", "petit", "faute", "casse", "fonct", "ligne", "enlev", "rempl", "ortho", "coqui", "mot",
];
/// Things that every project has. Only a talk that was asked about one is about it.
const PLACES: &[&str] = &[
    "readm", "doc", "docum", "=page", "site", "websi", "link", "front", "=butto", "banne", "=pictu", "icon", "logo", "title", "heade", "foote", "menu", "navba", "text", "=colou", "font", "size", "setti", "app", "scree", "layou", "style", "theme", "compo", "modul", "scrip", "confi", "=comme", "log", "build", "src", "lib", "index", "json", "mjs", "tsx", "html", "css",
    "bagla", "linki", "linkl", "basli", "ikon", "ayar", "ayarl", "ekran", "sitem", "sitey", "sited", "uygul", "bolum", "yazi", "yazis", "yazil", "boyut", "tasar", "gorun", "metin", "metni",
    "titel", "symbo", "einst", "schri", "ubers", "anwen", "seite",
    "enlac", "titul", "icono", "ajust", "panta", "sitio", "inici", "taman", "aplic", "texto",
    "lien", "titre", "icone", "regla", "ecran", "accue", "taill", "appli", "texte",
];

pub fn is_chore(word: &str) -> bool {
    CHORES.contains(&word)
}

pub fn is_place(word: &str) -> bool {
    PLACES.contains(&word)
}
