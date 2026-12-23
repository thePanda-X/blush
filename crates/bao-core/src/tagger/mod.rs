//! What a small network reads and answers. For each word it chooses the word that was meant, its capital, the marks
//! around it, and a small word that is missing before it. It cannot write anything else.
//!
//! Training and the app share this module, so that both see the same input for the same text.

mod decode;
mod network;
mod subwords;

use std::ops::Range;

pub use decode::{MARGINS, Margins};
pub use network::{Answer, Network};
pub use subwords::Subwords;

use crate::proofread;

pub const BEGIN: u16 = 0;
pub const END: u16 = 1;
pub const UNKNOWN: u16 = 2;

/// The word stays as typed.
pub const KEEP: u32 = 0;
/// The word goes away: it was one too many, or the second half of the word before it.
pub const DELETE: u32 = 1;
/// The first real word of the output vocabulary.
pub const FIRST_WORD: u32 = 2;

pub const LOWER: u8 = 0;
pub const CAPITAL: u8 = 1;
/// As typed, for NASA and iPhone.
pub const OTHER_CASE: u8 = 2;
pub const CASES: usize = 3;

/// What follows a word. The last one means anything else, which stays as typed.
pub const CLOSING: [&str; 9] = ["", ",", ".", "?", "!", ":", ";", "...", "<other>"];
/// What precedes a word.
pub const OPENING: [&str; 4] = ["", "¿", "¡", "<other>"];

/// Longer words, such as links, are cut off for the network.
const MAX_WORD_SUBWORDS: usize = 12;

/// A text as the network sees it.
#[derive(Default, Debug)]
pub struct Input {
    pub subwords: Vec<u16>,
    /// Where each word is in the text.
    pub words: Vec<Range<usize>>,
    /// The first and last subword of each word.
    pub ends: Vec<(u16, u16)>,
}

impl Input {
    pub fn word_ranges(text: &[char]) -> Vec<Range<usize>> {
        proofread::word_ranges(text)
    }

    pub fn new(text: &[char], subwords: &Subwords) -> Self {
        let mut input = Self { subwords: vec![BEGIN], ..Self::default() };
        let mut at = 0;
        for range in proofread::word_ranges(text) {
            input.add_marks(&text[at..range.start], subwords);
            let mut word = String::from('\u{2581}');
            word.extend(text[range.clone()].iter().map(|&c| if c == '\u{2019}' { '\'' } else { c }));
            let mut pieces = subwords.split(&word);
            pieces.truncate(MAX_WORD_SUBWORDS);
            let first = input.subwords.len() as u16;
            input.subwords.extend(pieces);
            input.ends.push((first, input.subwords.len() as u16 - 1));
            at = range.end;
            input.words.push(range);
        }
        input.add_marks(&text[at..], subwords);
        input.subwords.push(END);
        input
    }

    fn add_marks(&mut self, gap: &[char], subwords: &Subwords) {
        for mark in gap.iter().filter(|c| !c.is_whitespace()) {
            self.subwords.push(subwords.find(&mark.to_string()).unwrap_or(UNKNOWN));
        }
    }
}

/// The marks in a gap between two words, as indices into `CLOSING` and `OPENING`.
pub fn marks(gap: &str) -> (u8, u8) {
    let marks: String = gap.chars().filter(|c| !c.is_whitespace()).collect::<String>().replace('…', "...");
    let start = marks.find(['¿', '¡']).unwrap_or(marks.len());
    let index = |all: &[&str], mark: &str| all.iter().position(|m| *m == mark).unwrap_or(all.len() - 1) as u8;
    (index(&CLOSING, &marks[..start]), index(&OPENING, &marks[start..]))
}
