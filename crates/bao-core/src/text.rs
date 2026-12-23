//! Splits text into words and compares words without their accents.

/// A word without accents, so that "mañana" and "manana" look the same.
pub fn fold(word: &str) -> String {
    word.chars().map(fold_char).collect()
}

pub fn fold_char(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        '\u{2019}' => '\'',
        c => c,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Lower,
    /// Only the first letter is a capital.
    Capitalised,
    /// ALL CAPS, camelCase or a lone capital: never touched.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// Letters and apostrophes. `start` and `end` are character positions.
    Word {
        start: usize,
        end: usize,
        lower: String,
        case: Case,
    },
    Number,
    Comma,
    Question,
    /// Full stop, exclamation mark, semicolon, colon or line break.
    Stop,
    /// A link, address, file name, code, emoji: anything that is not plain prose. Ends at `end`.
    /// Apps may turn some of these into something else, such as a mention or a picture.
    Opaque {
        end: usize,
        may_change: bool,
    },
}

// Braces and angle brackets are missing on purpose: words inside them are usually code.
const OPENING: &[char] = &['(', '[', '"', '\'', '\u{201C}', '\u{2018}', '«', '¿', '¡'];
const CLOSING: &[char] = &[')', ']', '"', '\'', '\u{201D}', '\u{2019}', '»', '.', ',', '!', '?', ';', ':', '…'];

pub fn items(text: &[char]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i].is_whitespace() {
            if text[i] == '\n' {
                items.push(Item::Stop);
            }
            i += 1;
            continue;
        }
        let end = (i..text.len()).find(|&j| text[j].is_whitespace()).unwrap_or(text.len());
        push_token(text, i, end, &mut items);
        i = end;
    }
    items
}

fn push_token(text: &[char], start: usize, end: usize, items: &mut Vec<Item>) {
    let core_start = (start..end).find(|&i| !OPENING.contains(&text[i])).unwrap_or(end);
    let core_end = (core_start..end).rev().find(|&i| !CLOSING.contains(&text[i])).map_or(core_start, |i| i + 1);
    let core = &text[core_start..core_end];

    // An apostrophe on one side only may stand for dropped letters, as in goin' or 'ello.
    let opens = core_start > start && matches!(text[core_start - 1], '\'' | '\u{2018}');
    let closes = core_end < end && matches!(text[core_end], '\'' | '\u{2019}');

    if core.is_empty() {
        if core_start == end || !text[core_start..end].iter().any(|c| ".,!?;:…".contains(*c)) {
            items.push(Item::Opaque { end, may_change: is_changeable(&text[start..end]) });
            return;
        }
    } else if core.iter().all(|c| c.is_alphabetic() || matches!(c, '\'' | '\u{2019}')) {
        let case = if opens != closes { Case::Other } else { case_of(core) };
        let lower =
            core.iter().flat_map(|c| c.to_lowercase()).map(|c| if c == '\u{2019}' { '\'' } else { c }).collect();
        items.push(Item::Word { start: core_start, end: core_end, lower, case });
    } else if core.iter().all(|c| c.is_ascii_digit() || ".,:%€$£-".contains(*c)) {
        items.push(Item::Number);
    } else {
        items.push(Item::Opaque { end, may_change: is_changeable(&text[start..end]) });
    }

    let trail = &text[core_end..end];
    if trail.contains(&'?') {
        items.push(Item::Question);
    } else if trail.iter().any(|c| ".!;:…".contains(*c)) {
        items.push(Item::Stop);
    } else if trail.contains(&',') {
        items.push(Item::Comma);
    }
}

/// Links, mentions, tags, and emoji or the codes for them.
pub(crate) fn is_changeable(token: &[char]) -> bool {
    let text: String = token.iter().collect();
    let is_symbol = |c: &char| !c.is_alphanumeric() && *c as u32 >= 0x2190;
    ["://", "www.", "@"].iter().any(|part| text.contains(part))
        || text.starts_with(['#', '/', ':'])
        || token.iter().any(is_symbol)
}

fn case_of(core: &[char]) -> Case {
    if core[1..].iter().any(|c| c.is_uppercase()) {
        Case::Other
    } else if !core[0].is_uppercase() {
        Case::Lower
    } else if core.len() == 1 && !matches!(core[0], 'A' | 'Y' | 'O' | 'E' | 'I') {
        Case::Other
    } else {
        Case::Capitalised
    }
}
