//! Reads the language files that `bao-train` writes: a word list and a trigram language model.
//!
//! Layout, little-endian, every table back to back:
//! `u32` word count W, ngram word count V, bigram count B, trigram count T;
//! `u32[W+1]` text offsets; text; `u8[W]` flags; `u8[W]` unigram cost; `u8[V]` unigram backoff;
//! `u32[V+1]` first bigram of each word; `u16[B]` second word; `u8[B]` cost; `u8[B]` backoff;
//! `u32[B+1]` first trigram of each bigram; `u16[T]` third word; `u8[T]` cost;
//! `u32[W]` words sorted by their folded spelling.
//! Words are in order of falling frequency. Only the first V take part in bigrams and trigrams.

use crate::text::fold;

/// Costs are -ln(probability) times this, rounded into a byte.
pub const COST_STEPS: f32 = 12.0;

/// The word may be offered as a fix. Without it the word is only recognised, as with names.
pub const FLAG_CANDIDATE: u8 = 1;

pub const UNKNOWN: u32 = 0;
pub const START: u32 = 1;
pub const STOP: u32 = 2;
pub const NUMBER: u32 = 3;
pub const COMMA: u32 = 4;
pub const QUESTION: u32 = 5;
pub const SPECIAL: [&str; 6] = ["<unk>", "<s>", "</s>", "<num>", ",", "?"];

pub struct Model {
    data: &'static [u8],
    words: usize,
    ngram_words: usize,
    text_offsets: usize,
    text: usize,
    flags: usize,
    unigram: usize,
    unigram_backoff: usize,
    bigram_start: usize,
    bigram_word: usize,
    bigram: usize,
    bigram_backoff: usize,
    trigram_start: usize,
    trigram_word: usize,
    trigram: usize,
    by_fold: usize,
}

impl Model {
    pub fn new(data: &'static [u8]) -> Self {
        let count = |i: usize| u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
        let (words, ngram_words, bigrams, trigrams) = (count(0), count(1), count(2), count(3));
        let mut at = 16;
        let mut table = |size: usize| {
            let start = at;
            at += size;
            start
        };
        let text_offsets = table((words + 1) * 4);
        let text = table(count(text_offsets / 4 + words));
        let model = Self {
            data,
            words,
            ngram_words,
            text_offsets,
            text,
            flags: table(words),
            unigram: table(words),
            unigram_backoff: table(ngram_words),
            bigram_start: table((ngram_words + 1) * 4),
            bigram_word: table(bigrams * 2),
            bigram: table(bigrams),
            bigram_backoff: table(bigrams),
            trigram_start: table((bigrams + 1) * 4),
            trigram_word: table(trigrams * 2),
            trigram: table(trigrams),
            by_fold: table(words * 4),
        };
        assert_eq!(at, data.len(), "language file does not match this version");
        model
    }

    pub fn word_count(&self) -> usize {
        self.words
    }

    fn u32_at(&self, table: usize, i: usize) -> usize {
        let at = table + i * 4;
        u32::from_le_bytes(self.data[at..at + 4].try_into().unwrap()) as usize
    }

    fn u16_at(&self, table: usize, i: usize) -> u32 {
        let at = table + i * 2;
        u32::from(u16::from_le_bytes([self.data[at], self.data[at + 1]]))
    }

    fn cost(&self, table: usize, i: usize) -> f32 {
        f32::from(self.data[table + i]) / -COST_STEPS
    }

    pub fn word(&self, id: u32) -> &'static str {
        let (start, end) =
            (self.u32_at(self.text_offsets, id as usize), self.u32_at(self.text_offsets, id as usize + 1));
        std::str::from_utf8(&self.data[self.text + start..self.text + end]).expect("language file is UTF-8")
    }

    pub fn is_candidate(&self, id: u32) -> bool {
        self.data[self.flags + id as usize] & FLAG_CANDIDATE != 0
    }

    /// All words whose spelling without accents is `folded`.
    pub fn with_fold(&self, folded: &str) -> impl Iterator<Item = u32> {
        let id = |i: usize| self.u32_at(self.by_fold, i) as u32;
        let (mut low, mut high) = (0, self.words);
        while low < high {
            let middle = (low + high) / 2;
            if fold(self.word(id(middle))).as_str() < folded { low = middle + 1 } else { high = middle }
        }
        let folded = folded.to_owned();
        (low..self.words).map(id).take_while(move |&w| fold(self.word(w)) == folded)
    }

    pub fn find(&self, word: &str) -> Option<u32> {
        self.with_fold(&fold(word)).find(|&id| self.word(id) == word)
    }

    /// Position of `word` in a sorted run of a `u16` table.
    fn search(&self, table: usize, mut low: usize, end: usize, word: u32) -> Option<usize> {
        let mut high = end;
        while low < high {
            let middle = (low + high) / 2;
            if self.u16_at(table, middle) < word { low = middle + 1 } else { high = middle }
        }
        (low < end && self.u16_at(table, low) == word).then_some(low)
    }

    fn find_bigram(&self, first: u32, second: u32) -> Option<usize> {
        if first as usize >= self.ngram_words || second as usize >= self.ngram_words {
            return None;
        }
        let run = |i| self.u32_at(self.bigram_start, i);
        self.search(self.bigram_word, run(first as usize), run(first as usize + 1), second)
    }

    pub fn unigram(&self, word: u32) -> f32 {
        self.cost(self.unigram, word as usize)
    }

    /// ln P(word | the two words before it).
    pub fn score(&self, before: [u32; 2], word: u32) -> f32 {
        let mut backoff = 0.0;
        if let Some(pair) = self.find_bigram(before[0], before[1]) {
            let run = |i| self.u32_at(self.trigram_start, i);
            if let Some(i) = self.search(self.trigram_word, run(pair), run(pair + 1), word) {
                return self.cost(self.trigram, i);
            }
            backoff += self.cost(self.bigram_backoff, pair);
        }
        if let Some(i) = self.find_bigram(before[1], word) {
            return backoff + self.cost(self.bigram, i);
        }
        if (before[1] as usize) < self.ngram_words {
            backoff += self.cost(self.unigram_backoff, before[1] as usize);
        }
        backoff + self.unigram(word)
    }
}
