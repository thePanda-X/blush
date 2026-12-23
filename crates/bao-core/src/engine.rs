//! Finds clear fixes. Every word can only become a close spelling of itself: words are never added for
//! meaning, dropped or reordered.

use std::collections::HashSet;
use std::ops::Range;

use crate::language::{Entry, Language, is_same_letters, typo_score};
use crate::model::{COMMA, NUMBER, QUESTION, START, STOP, UNKNOWN};
use crate::text::{Case, Item, fold};

const BEAM: usize = 12;
/// ln cost of a slip of the space bar, on top of any typo in the words themselves.
const SPACE_SLIP: f32 = -9.0;
/// ln cost of pressing it one letter early or late, as in "ont he".
const SPACE_SHIFT: f32 = -6.0;

/// Shorter words turn into too many others.
const MIN_TYPO_BESIDE_SHIFT: usize = 4;

/// Extra margin for changing only the ending of a real word.
const INFLECTION: f32 = 5.0;
/// Extra margin for a real word of the other language, as in "el team".
const BORROWED: f32 = 5.0;
/// The most that earlier sentences can say about the language of this one.
const MAX_LEAD: f32 = 3.0;
/// The same slip, guessed before the next word is known.
const EARLY_SPACE: f32 = -6.0;

/// How much better a fix must be than every alternative, in ln units.
#[derive(Clone, Copy, Debug)]
pub struct Margins {
    /// What was typed is not a word.
    pub not_a_word: f32,
    /// What was typed is a word, and the fix only adds or removes accents or apostrophes.
    pub accent: f32,
    /// What was typed is a different word.
    pub other_word: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    pub at_word_end: Margins,
    pub at_pause: Margins,
}

pub const TUNING: Tuning = Tuning {
    at_word_end: Margins { not_a_word: 4.0, accent: 4.0, other_word: 9.0 },
    at_pause: Margins { not_a_word: 1.0, accent: 0.0, other_word: 5.0 },
};

#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    /// Character positions in the text.
    pub range: Range<usize>,
    pub text: String,
}

/// What may be changed.
pub struct Scope<'a> {
    /// Only words that start at or after this character.
    pub from: usize,
    /// The first word may be the tail of text we have not seen.
    pub starts_inside_text: bool,
    /// Decide on the last word before the next one is known.
    pub is_word_end: bool,
    /// The last word may still be being typed.
    pub last_is_unfinished: bool,
    pub margins: Margins,
    pub ignored: &'a HashSet<String>,
}

pub struct Engine {
    languages: [Language; 2],
}

const ENGLISH: usize = 0;

/// One way to read one or two typed words.
#[derive(Clone, Debug)]
struct Reading {
    typed: usize,
    words: Vec<String>,
    typo: f32,
}

impl Reading {
    fn as_typed(word: &str) -> Self {
        Self { typed: 1, words: vec![word.to_owned()], typo: 0.0 }
    }
}

/// How freely one word may change.
#[derive(Clone, Copy, PartialEq)]
enum Freedom {
    Locked,
    /// Possibly a name: only missing accents, and only if it is not a word without them.
    Name,
    /// A real word whose capital comes from starting the sentence, but which may be a name too: only accents.
    Accents,
    /// Possibly the tail of a longer word.
    Fragment,
    Unfinished,
    Free,
}

impl Engine {
    pub fn new() -> Self {
        let (english, spanish) = std::thread::scope(|scope| {
            let load = |model, dictionaries: &'static [(&str, &str)]| {
                std::thread::Builder::new()
                    .stack_size(8 << 20)
                    .spawn_scoped(scope, move || Language::new(model, dictionaries))
                    .unwrap()
            };
            let english = load(
                include_bytes!("../data/en.bin"),
                &[
                    (include_str!("../data/en_GB.aff"), include_str!("../data/en_GB.dic")),
                    (include_str!("../data/en_US.aff"), include_str!("../data/en_US.dic")),
                ],
            );
            let spanish = load(
                include_bytes!("../data/es.bin"),
                &[(include_str!("../data/es.aff"), include_str!("../data/es.dic"))],
            );
            (english.join().unwrap(), spanish.join().unwrap())
        });
        Self { languages: [english, spanish] }
    }

    /// Fixes for `items`, in order.
    pub fn fixes(&self, items: &[Item], scope: &Scope) -> Vec<Fix> {
        let mut fixes = Vec::new();
        let mut start = 0;
        let mut lead = 0.0;
        for i in 0..items.len() {
            let ends =
                matches!(items[i], Item::Question) || (matches!(items[i], Item::Stop) && !follows_title(&items[..i]));
            if ends || i + 1 == items.len() {
                let is_last = i + 1 == items.len();
                lead = self.fix_sentence(&items[start..=i], start == 0, is_last, lead, scope, &mut fixes);
                start = i + 1;
            }
        }
        fixes
    }

    /// `lead` is how much the text so far favours English over Spanish. Returns it with this sentence included.
    fn fix_sentence(
        &self,
        items: &[Item],
        is_first: bool,
        is_last: bool,
        lead: f32,
        scope: &Scope,
        fixes: &mut Vec<Fix>,
    ) -> f32 {
        let freedoms: Vec<Freedom> = items
            .iter()
            .enumerate()
            .map(|(i, item)| match item {
                Item::Word { start, lower, case, .. } => {
                    let may_continue = is_first && i == 0 && scope.starts_inside_text;
                    if *start < scope.from
                        || *case == Case::Other
                        || scope.ignored.contains(lower)
                        || is_stretched(lower)
                    {
                        Freedom::Locked
                    } else if *case == Case::Capitalised && (i > 0 || may_continue) {
                        Freedom::Name
                    } else if *case == Case::Capitalised && self.is_word(lower) {
                        Freedom::Accents
                    } else if may_continue {
                        Freedom::Fragment
                    } else if scope.last_is_unfinished && is_last && i + 1 == items.len() {
                        Freedom::Unfinished
                    } else {
                        Freedom::Free
                    }
                }
                _ => Freedom::Locked,
            })
            .collect();
        let readings: [Vec<Vec<Reading>>; 2] =
            [0, 1].map(|l| (0..items.len()).map(|i| self.readings(l, items, &freedoms, i)).collect());
        let paths = [0, 1].map(|l| self.best_path(&self.languages[l], items, &readings[l]));
        let new_lead = (lead / 2.0 + paths[0].0 - paths[1].0).clamp(-MAX_LEAD, MAX_LEAD);
        if freedoms.iter().all(|f| *f == Freedom::Locked) {
            return new_lead;
        }
        let language = if paths[0].0 + lead >= paths[1].0 { 0 } else { 1 };
        let path = &paths[language].1;

        let mut at = 0;
        for (step, reading) in path.iter().enumerate() {
            let position = at;
            at += reading.typed;
            let Some(range) = span(items, position, reading.typed) else { continue };
            let typed = typed_words(items, position, reading.typed);

            // Everything else stays at its best reading while this place tries each alternative.
            let total = |alternative: &Reading| {
                let mut scores =
                    [0, 1].map(|l| self.sequence_score(&self.languages[l], items, path, step, alternative));
                scores[ENGLISH] += lead;
                (log_sum(scores[0], scores[1]) + alternative.typo, scores)
            };
            let (best, by_language) = total(reading);
            let is_changed = reading.words != typed;
            let is_english = by_language[ENGLISH] - by_language[1 - ENGLISH] > 3.0;

            if is_changed {
                let as_typed = Reading { typed: reading.typed, words: typed.clone(), typo: 0.0 };
                let mut rivals = vec![as_typed];
                rivals.extend(
                    readings
                        .iter()
                        .flat_map(|r| &r[position])
                        .filter(|r| r.typed == reading.typed && r.words != typed)
                        .cloned(),
                );
                if reading.typed == 2 {
                    // The two words may also be separate typos with the space in the right place.
                    for r in &readings {
                        for first in r[position].iter().filter(|r| r.typed == 1) {
                            rivals.extend(r[position + 1].iter().filter(|r| r.typed == 1).map(|second| Reading {
                                typed: 2,
                                words: [&first.words[..], &second.words[..]].concat(),
                                typo: first.typo + second.typo,
                            }));
                        }
                    }
                } else if scope.is_word_end {
                    rivals.extend(early_space(&self.languages[language], &typed[0]));
                }
                let rival =
                    rivals.iter().filter(|r| r.words != reading.words).map(|r| total(r).0).fold(f32::MIN, f32::max);
                if best - rival < self.margin(language, &typed, &reading.words, freedoms[position], &scope.margins) {
                    continue;
                }
            }

            let mut text = reading
                .words
                .iter()
                .map(|w| if is_english { with_capital_i(w) } else { w.clone() })
                .collect::<Vec<_>>()
                .join(" ");
            if !is_changed && text == typed.join(" ") {
                continue;
            }
            if !is_changed && !matches!(&items[position], Item::Word { case: Case::Lower, .. }) {
                continue;
            }
            if matches!(&items[position], Item::Word { case: Case::Capitalised, .. }) {
                text = capitalise(&text);
            }
            fixes.push(Fix { range, text });
        }
        new_lead
    }

    fn margin(&self, language: usize, typed: &[String], meant: &[String], freedom: Freedom, margins: &Margins) -> f32 {
        let is_word = typed.iter().all(|w| self.is_word(w));
        let base = if !is_word {
            margins.not_a_word
        } else if typed.len() == 1 && meant.len() == 1 && is_same_letters(&typed[0], &meant[0]) {
            margins.accent
        } else if typed.len() == 1 && meant.len() == 1 && is_inflection(&typed[0], &meant[0]) {
            margins.other_word + INFLECTION
        } else if !typed.iter().all(|w| self.languages[language].entry(w).is_word) {
            margins.other_word + BORROWED
        } else {
            margins.other_word
        };
        let is_accent = typed.len() == 1 && meant.len() == 1 && is_same_letters(&typed[0], &meant[0]);
        base + match freedom {
            Freedom::Unfinished if is_accent => 0.5,
            Freedom::Unfinished => 2.0,
            _ => 0.0,
        }
    }

    fn is_word(&self, word: &str) -> bool {
        self.languages.iter().any(|l| l.entry(word).is_word)
    }

    fn readings(&self, language: usize, items: &[Item], freedoms: &[Freedom], i: usize) -> Vec<Reading> {
        let Item::Word { lower: typed, .. } = &items[i] else { return vec![] };
        let mut readings = vec![Reading::as_typed(typed)];
        let freedom = freedoms[i];
        if freedom == Freedom::Locked {
            return readings;
        }
        let is_word = self.is_word(typed);
        let is_word_here = self.languages[language].entry(typed).is_word;
        let candidates = self.languages[language].candidates(typed, is_word);
        readings.extend(
            candidates.iter().filter(|meant| is_allowed(typed, meant, freedom, is_word_here)).map(|meant| Reading {
                typed: 1,
                words: vec![(*meant).to_owned()],
                typo: typo_score(typed, meant),
            }),
        );

        if freedom != Freedom::Free {
            return readings;
        }
        let language = &self.languages[language];
        let is_common = |word: &str| {
            let entry = language.entry(word);
            entry.is_word
                && entry.id != UNKNOWN
                && (word.chars().count() > 1 || matches!(word, "a" | "i" | "y" | "o" | "e"))
        };
        let letters: Vec<char> = typed.chars().collect();
        if !is_word && letters.len() >= 4 {
            for at in 1..letters.len() {
                let (left, right): (String, String) = (letters[..at].iter().collect(), letters[at..].iter().collect());
                if is_common(&left) && is_common(&right) {
                    readings.push(Reading { typed: 1, words: vec![left, right], typo: SPACE_SLIP });
                }
            }
        }
        if let (Some(Item::Word { lower: next, .. }), Some(Freedom::Free | Freedom::Unfinished)) =
            (items.get(i + 1), freedoms.get(i + 1))
        {
            let are_words = is_word && self.is_word(next);
            let joined: Vec<char> = letters.iter().copied().chain(next.chars()).collect();
            let whole: String = joined.iter().collect();
            if !are_words && joined.len() >= 4 && is_common(&whole) {
                readings.push(Reading { typed: 2, words: vec![whole], typo: SPACE_SLIP });
            }
            for at in [letters.len() - 1, letters.len() + 1] {
                if at == 0 || at >= joined.len() {
                    continue;
                }
                let (left, right): (String, String) = (joined[..at].iter().collect(), joined[at..].iter().collect());
                let exact = |typed: &str| {
                    let words = language.spellings(typed).into_iter().filter(|w| is_common(w));
                    words.map(|w| (w, typo_score(typed, w))).collect::<Vec<_>>()
                };
                let near = |typed: &str| {
                    if are_words || typed.chars().count() < MIN_TYPO_BESIDE_SHIFT {
                        return vec![];
                    }
                    let words = language.candidates(typed, self.is_word(typed));
                    let words = words.iter().filter(|w| is_common(w) && !is_same_letters(typed, w));
                    words.map(|w| (*w, typo_score(typed, w))).collect()
                };
                let (exact_left, exact_right) = (exact(&left), exact(&right));
                // A typo in both words as well as the space would leave too little to go by.
                let near_left = if exact_right.is_empty() { vec![] } else { near(&left) };
                let near_right = if exact_left.is_empty() { vec![] } else { near(&right) };
                for (firsts, seconds) in
                    [(&exact_left, &exact_right), (&near_left, &exact_right), (&exact_left, &near_right)]
                {
                    for (first, first_typo) in firsts {
                        for (second, second_typo) in seconds {
                            readings.push(Reading {
                                typed: 2,
                                words: vec![(*first).to_owned(), (*second).to_owned()],
                                typo: SPACE_SHIFT + first_typo + second_typo,
                            });
                        }
                    }
                }
            }
        }
        readings
    }

    /// Best-scoring way to read the whole sentence, with its score.
    fn best_path(&self, language: &Language, items: &[Item], readings: &[Vec<Reading>]) -> (f32, Vec<Reading>) {
        struct State {
            before: [u32; 2],
            score: f32,
            from: Option<(usize, usize)>,
            reading: Reading,
        }
        let mut states: Vec<Vec<State>> = (0..=items.len()).map(|_| Vec::new()).collect();
        states[0].push(State {
            before: [UNKNOWN, START],
            score: 0.0,
            from: None,
            reading: Reading { typed: 0, words: vec![], typo: 0.0 },
        });

        for i in 0..items.len() {
            states[i].sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
            states[i].truncate(BEAM);
            let fixed = [Reading { typed: 1, words: vec![], typo: 0.0 }];
            let options: &[Reading] = if readings[i].is_empty() { &fixed } else { &readings[i] };
            for s in 0..states[i].len() {
                for reading in options {
                    let (mut before, mut score) = (states[i][s].before, states[i][s].score + reading.typo);
                    if reading.words.is_empty() {
                        step(language, &mut before, &mut score, marker(&items[i]));
                    }
                    for word in &reading.words {
                        step(language, &mut before, &mut score, language.entry(word));
                    }
                    let target = &mut states[i + reading.typed];
                    let next = State { before, score, from: Some((i, s)), reading: reading.clone() };
                    match target.iter_mut().find(|t| t.before == before) {
                        Some(same) if same.score >= score => {}
                        Some(same) => *same = next,
                        None => target.push(next),
                    }
                }
            }
        }

        let last = states[items.len()]
            .iter()
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .expect("every word can stay as typed");
        let (score, mut path, mut at) = (last.score, vec![last.reading.clone()], last.from);
        while let Some((i, s)) = at {
            if i == 0 {
                break;
            }
            path.push(states[i][s].reading.clone());
            at = states[i][s].from;
        }
        path.reverse();
        (score, path)
    }

    /// Score of the path with one step swapped, without that step's own typo cost.
    fn sequence_score(
        &self,
        language: &Language,
        items: &[Item],
        path: &[Reading],
        swapped: usize,
        with: &Reading,
    ) -> f32 {
        let (mut before, mut score, mut at) = ([UNKNOWN, START], 0.0, 0);
        for (i, reading) in path.iter().enumerate() {
            let words = if i == swapped { &with.words } else { &reading.words };
            if words.is_empty() {
                step(language, &mut before, &mut score, marker(&items[at]));
            }
            for word in words {
                step(language, &mut before, &mut score, language.entry(word));
            }
            at += reading.typed;
        }
        score
    }
}

fn step(language: &Language, before: &mut [u32; 2], score: &mut f32, entry: Entry) {
    *score += language.score(*before, entry);
    *before = [before[1], entry.id];
}

fn marker(item: &Item) -> Entry {
    let id = match item {
        Item::Number => NUMBER,
        Item::Comma => COMMA,
        Item::Question => QUESTION,
        Item::Stop => STOP,
        Item::Opaque { .. } | Item::Word { .. } => UNKNOWN,
    };
    Entry { id, penalty: 0.0, is_word: false }
}

fn is_allowed(typed: &str, meant: &str, freedom: Freedom, is_word: bool) -> bool {
    let length = |w: &str| w.chars().count();
    match freedom {
        Freedom::Locked => false,
        Freedom::Name => !is_word && is_same_letters(typed, meant),
        Freedom::Accents => is_same_letters(typed, meant),
        Freedom::Fragment => {
            is_same_letters(typed, meant)
                || !is_word && ((length(typed) >= 5 && typed.chars().next() == meant.chars().next()) || typed == "teh")
        }
        // "recei" is a good start, not a typo.
        Freedom::Unfinished => {
            length(meant) <= length(typed) + 1 && !fold(meant).starts_with(&fold(typed))
                || is_same_letters(typed, meant)
        }
        Freedom::Free => true,
    }
}

/// "ont" may be the start of "ont he", which only the next word can show.
fn early_space(language: &Language, typed: &str) -> Option<Reading> {
    let (last, _) = typed.char_indices().next_back()?;
    let left = &typed[..last];
    (left.chars().count() >= 2 && language.is_common(left)).then(|| Reading {
        typed: 1,
        words: vec![left.to_owned()],
        typo: EARLY_SPACE,
    })
}

/// Differs only in its ending, as in "threshold" and "thresholds". That is grammar, not spelling.
fn is_inflection(typed: &str, meant: &str) -> bool {
    let (short, long) = if typed.len() < meant.len() { (typed, meant) } else { (meant, typed) };
    long.starts_with(short)
}

fn span(items: &[Item], position: usize, count: usize) -> Option<Range<usize>> {
    match (&items[position], &items[position + count - 1]) {
        (Item::Word { start, .. }, Item::Word { end, .. }) => Some(*start..*end),
        _ => None,
    }
}

fn typed_words(items: &[Item], position: usize, count: usize) -> Vec<String> {
    items[position..position + count]
        .iter()
        .filter_map(|item| match item {
            Item::Word { lower, .. } => Some(lower.clone()),
            _ => None,
        })
        .collect()
}

fn follows_title(before: &[Item]) -> bool {
    matches!(before.last(), Some(Item::Word { lower, case: Case::Capitalised | Case::Other, .. })
        if lower.chars().count() == 1 || ["mr", "mrs", "ms", "dr", "dra", "prof", "sr", "sra", "srta", "st", "ud", "uds"].contains(&lower.as_str()))
}

/// Deliberate spellings such as "sooo" and "jajaja".
fn is_stretched(word: &str) -> bool {
    let letters: Vec<char> = word.chars().collect();
    letters.windows(3).any(|w| w[0] == w[1] && w[1] == w[2])
        || letters.len() >= 5 && letters.iter().all(|c| "jha".contains(*c) || "jhe".contains(*c) || "jhi".contains(*c))
}

fn with_capital_i(word: &str) -> String {
    if word == "i" || word.starts_with("i'") { capitalise(word) } else { word.to_owned() }
}

fn capitalise(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

fn log_sum(a: f32, b: f32) -> f32 {
    let (high, low) = if a > b { (a, b) } else { (b, a) };
    high + (low - high).exp().ln_1p()
}
