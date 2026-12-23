//! One language: which words exist, how likely they are in context, and which words a typo may stand for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use spellbook::Dictionary;

use crate::distance::{self, CHEAPEST_LETTER_MISMATCH, MAX_LEN};
use crate::model::{Model, SPECIAL, UNKNOWN};
use crate::text::{fold, fold_char};

/// How much less likely each unit of distance makes a typo, in ln units.
const TYPO_WEIGHT: f32 = 7.0;
/// Many people leave accents out, so typing none says little. Typing one that is wrong is rare.
const MISSING_ACCENT: f32 = 0.5;
const MISSING_TILDE: f32 = 0.5;
const EXTRA_ACCENT: f32 = 7.0;
/// Nobody types an apostrophe by accident.
const EXTRA_APOSTROPHE: f32 = 5.0;

/// ln share of the unknown-word probability that goes to one such word.
const RARE_WORD: f32 = -8.0;
const POSSESSIVE: f32 = -2.0;
const NOT_A_WORD: f32 = -14.0;

/// Correct with or without the accent since the RAE's 2010 rules, so adding it fixes nothing.
const OPTIONAL_ACCENTS: [&str; 13] = [
    "sólo",
    "éste",
    "ésta",
    "éstos",
    "éstas",
    "ése",
    "ésa",
    "ésos",
    "ésas",
    "aquél",
    "aquélla",
    "aquéllos",
    "aquéllas",
];

const MAX_CANDIDATES: usize = 10;

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub id: u32,
    /// Added to the model's score, for words that it does not know.
    pub penalty: f32,
    pub is_word: bool,
}

pub struct Language {
    model: Model,
    dictionaries: Vec<Dictionary>,
    by_length: Vec<Bucket>,
    entries: RefCell<HashMap<String, Entry>>,
    candidates: RefCell<HashMap<String, Arc<[&'static str]>>>,
}

/// Words of one length without accents, stored flat so that scanning them is fast.
#[derive(Default)]
struct Bucket {
    letters: Vec<u8>,
    sets: Vec<u32>,
    ids: Vec<u32>,
}

impl Language {
    pub fn new(model: &'static [u8], dictionaries: &[(&str, &str)]) -> Self {
        let model = Model::new(model);
        let mut by_length: Vec<Bucket> = (0..=MAX_LEN).map(|_| Bucket::default()).collect();
        for id in SPECIAL.len() as u32..model.word_count() as u32 {
            let word = model.word(id);
            if !model.is_candidate(id) {
                continue;
            }
            let length = word.chars().count();
            let Some(bucket) = by_length.get_mut(length) else { continue };
            let start = bucket.letters.len();
            bucket.letters.extend(word.chars().map(|c| ascii(fold_char(c))));
            bucket.sets.push(letter_set(&bucket.letters[start..]));
            bucket.ids.push(id);
        }
        let dictionaries = dictionaries
            .iter()
            .map(|(aff, dic)| Dictionary::new(aff, dic).expect("bundled dictionary is valid"))
            .collect();
        Self { model, dictionaries, by_length, entries: RefCell::default(), candidates: RefCell::default() }
    }

    pub fn entry(&self, word: &str) -> Entry {
        if let Some(entry) = self.entries.borrow().get(word) {
            return *entry;
        }
        let entry = if let Some(id) = self.model.find(word) {
            Entry { id, penalty: 0.0, is_word: true }
        } else if let Some(owner) = word.strip_suffix("'s").and_then(|w| self.model.find(w)) {
            Entry { id: owner, penalty: POSSESSIVE, is_word: self.is_in_dictionary(word) }
        } else if self.is_in_dictionary(word) {
            Entry { id: UNKNOWN, penalty: RARE_WORD, is_word: true }
        } else {
            Entry { id: UNKNOWN, penalty: NOT_A_WORD, is_word: false }
        };
        self.entries.borrow_mut().insert(word.to_owned(), entry);
        entry
    }

    fn is_in_dictionary(&self, word: &str) -> bool {
        // The dictionaries accept single letters as abbreviations.
        if word.chars().count() < 2 {
            return false;
        }
        let word = word.strip_suffix("'s").unwrap_or(word);
        let mut letters = word.chars();
        let capitalised: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        self.dictionaries.iter().any(|d| d.check(word) || d.check(&capitalised))
    }

    /// Known words with these letters, with or without accents.
    pub fn spellings(&self, letters: &str) -> Vec<&'static str> {
        self.model
            .with_fold(&fold(letters))
            .filter(|&id| self.model.is_candidate(id))
            .map(|id| self.model.word(id))
            .filter(|w| *w == letters || !OPTIONAL_ACCENTS.contains(w))
            .collect()
    }

    /// Roughly the 3,000 most used words.
    pub fn is_common(&self, word: &str) -> bool {
        let entry = self.entry(word);
        entry.id != UNKNOWN && self.model.unigram(entry.id) > -8.5
    }

    /// ln P(word | the two before it).
    pub fn score(&self, before: [u32; 2], entry: Entry) -> f32 {
        self.model.score(before, entry.id) + entry.penalty
    }

    /// The most plausible words that `typed` may stand for, not counting `typed` itself.
    pub fn candidates(&self, typed: &str, is_word: bool) -> Arc<[&'static str]> {
        if let Some(found) = self.candidates.borrow().get(typed) {
            return found.clone();
        }
        let found: Arc<[&'static str]> = self.find_candidates(typed, is_word).into();
        let mut cache = self.candidates.borrow_mut();
        if cache.len() > 20_000 {
            cache.clear();
        }
        cache.insert(typed.to_owned(), found.clone());
        found
    }

    fn find_candidates(&self, typed: &str, is_word: bool) -> Vec<&'static str> {
        let folded: Vec<u8> = typed.chars().map(|c| ascii(fold_char(c))).collect();
        let length = folded.len();
        let max = max_distance(length, is_word);
        let letters = letter_set(&folded);
        let mismatches = (max / CHEAPEST_LETTER_MISMATCH) as u32;

        let mut best: Vec<(f32, u32)> = Vec::new();
        if length <= MAX_LEN {
            for (size, bucket) in
                self.by_length.iter().enumerate().take(length + 3).skip(length.saturating_sub(2).max(1))
            {
                for (i, set) in bucket.sets.iter().enumerate() {
                    // Apostrophes are cheap to add or drop, so they do not count here.
                    if (letters & !set & LETTERS).count_ones() > mismatches
                        || (set & !letters & LETTERS).count_ones() > mismatches
                    {
                        continue;
                    }
                    let Some(distance) = distance::between(&folded, &bucket.letters[i * size..(i + 1) * size], max)
                    else {
                        continue;
                    };
                    let score = self.model.unigram(bucket.ids[i]) - distance * TYPO_WEIGHT;
                    if best.len() < MAX_CANDIDATES || score > best[best.len() - 1].0 {
                        let slot = best.partition_point(|b| b.0 >= score);
                        best.insert(slot, (score, bucket.ids[i]));
                        best.truncate(MAX_CANDIDATES);
                    }
                }
            }
        }
        // Names count when only the accent is missing, as in "maria".
        let accents =
            self.model.with_fold(&fold(typed)).filter(|id| !best.iter().any(|b| b.1 == *id)).collect::<Vec<_>>();
        accents
            .into_iter()
            .chain(best.iter().map(|b| b.1))
            .map(|id| self.model.word(id))
            .filter(|w| *w != typed && !OPTIONAL_ACCENTS.contains(w))
            .collect()
    }
}

/// ln P(typed | meant), ignoring what is common to all choices.
pub fn typo_score(typed: &str, meant: &str) -> f32 {
    if typed == meant {
        return 0.0;
    }
    let bytes = |word: &str| word.chars().map(|c| ascii(fold_char(c))).collect::<Vec<u8>>();
    let distance = distance::between(&bytes(typed), &bytes(meant), 9.0).unwrap_or(9.0);
    let accents = if typed.chars().count() == meant.chars().count() && distance < 0.1 {
        typed
            .chars()
            .zip(meant.chars())
            .filter(|(t, m)| t != m)
            .map(|(t, m)| match (fold_char(t) == t, m) {
                (true, 'ñ') => MISSING_TILDE,
                (true, _) => MISSING_ACCENT,
                (false, _) => EXTRA_ACCENT,
            })
            .sum()
    } else {
        let count = |word: &str| word.chars().filter(|&c| fold_char(c) != c).count() as f32;
        let (typed, meant) = (count(typed), count(meant));
        (meant - typed).max(0.0) * MISSING_ACCENT + (typed - meant).max(0.0) * EXTRA_ACCENT
    };
    let apostrophes = |word: &str| word.matches('\'').count();
    let extra_apostrophe = if apostrophes(typed) > apostrophes(meant) { EXTRA_APOSTROPHE } else { 0.0 };
    -(distance * TYPO_WEIGHT + accents + extra_apostrophe)
}

/// True if the words differ only in accents and apostrophes.
pub fn is_same_letters(a: &str, b: &str) -> bool {
    let plain = |w: &str| w.chars().map(fold_char).filter(|&c| c != '\'').collect::<String>();
    plain(a) == plain(b)
}

fn max_distance(length: usize, is_word: bool) -> f32 {
    match length {
        _ if is_word => 0.95,
        0..=2 => 0.9,
        3..=4 => 1.2,
        5..=7 => 1.9,
        _ => 2.5,
    }
}

const LETTERS: u32 = (1 << 26) - 1;

fn letter_set(word: &[u8]) -> u32 {
    word.iter().fold(0, |set, c| set | if c.is_ascii_lowercase() { 1 << (c - b'a') } else { 1 << 26 })
}

fn ascii(c: char) -> u8 {
    if c.is_ascii() { c as u8 } else { b'_' }
}
