//! Turns the network's answers into the corrected text.

use super::network::{Answer, Network};
use super::{CAPITAL, CLOSING, Input, LOWER, OPENING, marks};
use crate::proofread;
use crate::text::fold_char;

/// How sure the network must be, from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub struct Margins {
    /// To change a word at all.
    pub change: f32,
    /// To change only an accent, for someone who does write accents.
    pub accent: f32,
    /// To exchange a word that has an accent for one with other letters. The accent was put there on purpose.
    pub accented: f32,
    /// To choose this word over all others.
    pub word: f32,
    pub delete: f32,
    pub insert: f32,
    pub case: f32,
    pub add_mark: f32,
    /// To remove or exchange a mark that was typed.
    pub change_mark: f32,
}

pub const MARGINS: Margins = Margins {
    change: 0.5,
    accent: 0.9,
    accented: 0.75,
    word: 0.3,
    delete: 0.6,
    insert: 0.6,
    case: 0.6,
    add_mark: 0.55,
    change_mark: 0.7,
};

/// How many words to consider. The most likely one may look nothing like what was typed.
const CHOICES: usize = 6;
/// Enough for the second mark of a pair when the first one is certain.
const PAIR: f32 = 0.35;
/// Above this share of an opening mark the text is Spanish.
const SPANISH: f32 = 0.02;
/// To split a sentence where the user typed a comma. Both are often fine, and then the comma stays.
const SPLIT: f32 = 0.97;
/// No names, so their capital only makes sense after a full stop.
const CONNECTIVES: &str = "pero porque aunque cuando como mientras entonces también sino donde este esta esto \
                           because when then while also that this they there with from what";

const COMMA: usize = 1;
const FULL_STOP: usize = 2;
const QUESTION: usize = 3;
const EXCLAMATION: usize = 4;
const OTHER_MARK: usize = CLOSING.len() - 1;
const OTHER_OPENING: usize = OPENING.len() - 1;

/// What to write for one typed word.
struct Word {
    /// `None` if it goes away.
    text: Option<String>,
    insert: usize,
    /// The marks before and after it, as typed and as meant.
    opening: (usize, usize),
    closing: (usize, usize),
}

impl Network {
    /// The corrected text, or `None` as soon as it is no longer wanted.
    pub fn correct(&self, text: &str, margins: &Margins, is_wanted: &(dyn Fn() -> bool + Sync)) -> Option<String> {
        let text: Vec<char> = text.chars().collect();
        let input = Input::new(&text, &self.subwords);
        let answers = self.answers(&input, is_wanted)?;
        let typed: Vec<String> = input.words.iter().map(|range| text[range.clone()].iter().collect()).collect();
        let gaps: Vec<String> = {
            let starts = std::iter::once(0).chain(input.words.iter().map(|range| range.end));
            let ends = input.words.iter().map(|range| range.start).chain(std::iter::once(text.len()));
            starts.zip(ends).map(|(start, end)| text[start..end].iter().collect()).collect()
        };

        let uses_accents = typed.iter().any(|word| has_accent(word));
        let mut words: Vec<Word> = Vec::with_capacity(typed.len());
        for (i, answer) in answers.iter().enumerate() {
            // The other half was taken along.
            let is_taken = words.len() > i;
            if !is_taken {
                self.choose(&typed[i..], &answers[i..], uses_accents, margins, &mut words);
            }
            let word = &mut words[i];
            word.opening.0 = marks(&gaps[i]).1 as usize;
            word.closing.0 = marks(&gaps[i + 1]).0 as usize;
            word.opening.1 = mark(&answer.opening, word.opening.0, OTHER_OPENING, margins);
            word.closing.1 = mark(&answer.closing, word.closing.0, OTHER_MARK, margins);
        }
        agree_on_sentences(&mut words, &typed, &answers);
        complete_pairs(&mut words, &answers);
        drop_stray_capitals(&mut words, &typed);
        Some(write(&words, &gaps, &self.inserts))
    }

    /// Decides about the first word, and about the ones that belong to it.
    fn choose(
        &self,
        typed: &[String],
        answers: &[Answer],
        uses_accents: bool,
        margins: &Margins,
        words: &mut Vec<Word>,
    ) {
        let answer = &answers[0];
        let insert = best(&answer.insert);
        let is_sure = insert != 0 && answer.insert[insert] >= margins.insert;
        let word = |text: Option<String>| Word {
            text,
            insert: if is_sure { insert } else { 0 },
            opening: (0, 0),
            closing: (0, 0),
        };
        let case = |text: &str| with_case(text, &typed[0], &answer.case, margins);

        let [_, delete, replace] = answer.action;
        if delete >= margins.delete {
            words.push(word(None));
            return;
        }
        if replace + delete < margins.change || replace < delete {
            let article = self.other_article(&typed[0], answer).unwrap_or(&typed[0]);
            words.push(word(Some(case(article))));
            return;
        }
        let choices = self.choices(answer, CHOICES);
        let is_sure = |choice: &str| {
            let is_only_accent = choice.chars().map(fold_char).eq(typed[0].to_lowercase().chars().map(fold_char));
            if is_only_accent {
                !uses_accents || replace >= margins.accent
            } else {
                replace >= margins.accented || !has_accent(&typed[0])
            }
        };
        let is_second_half = answers.get(1).is_some_and(|next| next.action[1] >= margins.delete.min(0.5));
        for count in if is_second_half { [2, 1].as_slice() } else { [1].as_slice() } {
            let before = typed[..*count].join(" ");
            // What cannot be meant leaves its share to the others.
            let choice = choices
                .iter()
                .find(|(choice, _)| *choice == before.to_lowercase() || proofread::is_correction(&before, choice));
            let Some((choice, _)) = choice.filter(|(choice, share)| *share >= margins.word && is_sure(choice)) else {
                continue;
            };
            // It may be in capitals, which stay.
            let is_same = *count == 1 && *choice == typed[0].to_lowercase();
            words.push(word(Some(if is_same { case(&typed[0]) } else { case(choice) })));
            if *count == 2 {
                words.push(Word { text: None, insert: 0, opening: (0, 0), closing: (0, 0) });
            }
            return;
        }
        words.push(word(Some(case(&typed[0]))));
    }
}

impl Network {
    /// In "un casa" either word could be the wrong one, so the network doubts both a little. People get the article
    /// wrong. Out of 7,570 articles in correct sentences, 11 are above this limit, and most of those are mistakes.
    fn other_article(&self, typed: &str, answer: &Answer) -> Option<&'static str> {
        const ARTICLE: f32 = 0.03;
        const PAIRS: [(&str, &str); 4] = [("el", "la"), ("los", "las"), ("un", "una"), ("unos", "unas")];
        let typed = typed.to_lowercase();
        if answer.action[2] < ARTICLE {
            return None;
        }
        let (_, other) = PAIRS.iter().flat_map(|&(a, b)| [(a, b), (b, a)]).find(|(article, _)| *article == typed)?;
        let (choice, share) = self.choices(answer, 1)[0];
        (choice == other && share >= 0.95).then_some(choice)
    }
}

fn has_accent(word: &str) -> bool {
    word.contains(|c| "áéíóúÁÉÍÓÚ".contains(c))
}

fn best(shares: &[f32]) -> usize {
    (0..shares.len()).max_by(|a, b| shares[*a].total_cmp(&shares[*b])).unwrap_or(0)
}

fn mark(shares: &[f32], typed: usize, other: usize, margins: &Margins) -> usize {
    let meant = best(shares);
    let least = match (typed, meant) {
        (0, _) => margins.add_mark,
        (COMMA, FULL_STOP) => SPLIT,
        _ => margins.change_mark,
    };
    if typed == other || meant == other || shares[meant] < least { typed } else { meant }
}

fn with_case(word: &str, typed: &str, case: &[f32], margins: &Margins) -> String {
    let mut letters = word.chars();
    let Some(first) = letters.next() else { return String::new() };
    let was_capital = typed.chars().next().is_some_and(char::is_uppercase);
    let is_capital = if case[CAPITAL as usize] >= margins.case {
        true
    } else if case[LOWER as usize] >= margins.case.max(0.8) && !typed.chars().skip(1).any(char::is_uppercase) {
        false
    } else {
        was_capital
    };
    if is_capital {
        first.to_uppercase().chain(letters).collect()
    } else {
        first.to_lowercase().chain(letters).collect()
    }
}

/// A new sentence needs both a mark at the end of the last one and a capital.
fn agree_on_sentences(words: &mut [Word], typed: &[String], answers: &[Answer]) {
    for i in 1..words.len() {
        if !typed[i].chars().next().is_some_and(char::is_lowercase) {
            continue;
        }
        let (before, after) = words[i - 1].closing;
        let is_new_end = before <= COMMA && (FULL_STOP..=EXCLAMATION).contains(&after);
        if is_new_end && answers[i].case[CAPITAL as usize] < 0.5 {
            words[i - 1].closing.1 = before;
        }
        let kept_comma = after == COMMA && best(&answers[i - 1].closing) == FULL_STOP;
        if kept_comma && let Some(text) = &mut words[i].text {
            *text = text.to_lowercase();
        }
    }
}

/// Spanish questions and exclamations need a mark on both sides, or none.
fn complete_pairs(words: &mut [Word], answers: &[Answer]) {
    let is_end = |mark: usize| (FULL_STOP..=EXCLAMATION).contains(&mark) || mark == CLOSING.len() - 2;
    let mut start = 0;
    for i in 0..words.len() {
        if !is_end(words[i].closing.1) && i + 1 < words.len() && words[i + 1].opening.1 == 0 {
            continue;
        }
        let sentence = start..i + 1;
        start = i + 1;
        let opened = sentence.clone().find(|&w| words[w].opening.1 != 0);
        let closing = words[i].closing.1;
        match opened {
            Some(at) if words[at].opening.1 != OTHER_OPENING => {
                let wanted = if words[at].opening.1 == 1 { QUESTION } else { EXCLAMATION };
                if closing == wanted {
                    continue;
                }
                let is_last = i + 1 == words.len();
                if answers[i].closing[wanted] >= PAIR || is_last && words[at].opening.0 != 0 {
                    words[i].closing.1 = wanted;
                } else {
                    words[at].opening.1 = words[at].opening.0;
                }
            }
            None if closing == QUESTION || closing == EXCLAMATION => {
                let wanted = if closing == QUESTION { 1 } else { 2 };
                let share = |w: &usize| answers[*w].opening[wanted];
                let first = sentence.start;
                let has_comma = sentence.clone().any(|w| words[w].closing.1 == COMMA);
                let Some(at) = sentence.max_by(|a, b| share(a).total_cmp(&share(b))) else { continue };
                if share(&at) >= PAIR {
                    words[at].opening.1 = wanted;
                } else if share(&at) >= SPANISH && !has_comma && words[first].opening.1 == 0 {
                    words[first].opening.1 = wanted;
                }
            }
            _ => {}
        }
    }
}

/// As in 1,500 and 10.30.
fn is_in_number(before: &str, gap: &str, after: &str) -> bool {
    !gap.contains(' ')
        && before.ends_with(|c: char| c.is_ascii_digit())
        && after.starts_with(|c: char| c.is_ascii_digit())
}

/// A small word such as "and" is no name, so its capital only makes sense after a full stop.
fn drop_stray_capitals(words: &mut [Word], typed: &[String]) {
    for i in 1..words.len() {
        let continues = words[i - 1].closing.1 <= COMMA && words[i].opening.1 == 0;
        let was_lower = typed[i].chars().next().is_some_and(char::is_lowercase);
        if let Some(text) = &mut words[i].text
            && continues
            && was_lower
            && (typed[i].chars().count() <= 3 && text.chars().count() <= 3
                || CONNECTIVES.split(' ').any(|word| word == text.to_lowercase()))
            && text.to_lowercase() != "i"
        {
            *text = text.to_lowercase();
        }
    }
}

fn write(words: &[Word], gaps: &[String], inserts: &[&str]) -> String {
    let mut text = String::new();
    // The marks after the last word that was written.
    let mut before: Option<(usize, usize)> = None;
    let mut is_changed = false;
    let mut gap = gaps[0].as_str();
    for (i, word) in words.iter().enumerate() {
        let is_end = |mark: usize| (FULL_STOP..CLOSING.len() - 1).contains(&mark) && !matches!(mark, 5 | 6);
        if let Some(new) = &word.text {
            let closing = before.unwrap_or((0, 0));
            is_changed |= closing.0 != closing.1 || word.opening.0 != word.opening.1;
            if is_changed {
                text += CLOSING[closing.1];
                if before.is_some() {
                    text.push(' ');
                }
                text += OPENING[word.opening.1];
            } else if (closing.1 == COMMA || is_end(closing.1)) && !is_in_number(&text, gap, new) {
                // ",see" and " ,see"
                let has_only_marks = gap.chars().all(|c| c == ' ' || CLOSING[closing.1].contains(c));
                text += if has_only_marks { CLOSING[closing.1] } else { gap };
                text += if has_only_marks { " " } else { "" };
            } else {
                text += gap;
            }
            if word.insert != 0 {
                let insert = inserts[word.insert];
                let starts = before.is_none_or(|closing| is_end(closing.1));
                if starts && new.chars().next().is_some_and(char::is_uppercase) {
                    text.extend(insert.chars().take(1).flat_map(char::to_uppercase).chain(insert.chars().skip(1)));
                } else {
                    text += insert;
                }
                text.push(' ');
            }
            text += new;
            before = Some(word.closing);
            is_changed = false;
        } else if let Some(before) = &mut before {
            // What followed the word that went away now follows the one before it.
            *before = (0, if word.closing.1 == 0 { before.1 } else { word.closing.1 });
            is_changed = true;
        }
        gap = &gaps[i + 1];
    }
    match before {
        Some((typed, meant)) if is_changed || typed != meant => {
            text += CLOSING[meant];
            text.extend(gap.chars().rev().take_while(|c| c.is_whitespace()));
        }
        _ => text += gap,
    }
    text
}
