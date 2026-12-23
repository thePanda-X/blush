//! Takes over the corrections in a language model's answer and drops everything else it changed. Models like to
//! rephrase, translate and expand slang, so each change must look like a correction of what was typed.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use crate::distance::{self, MAX_LEN};
use crate::session::Piece;
use crate::text::{fold_char, is_changeable};

/// Letters that may differ, as a share of the word's length.
const MAX_DIFFERENCE: f32 = 0.4;
/// The distance of one slip, which is fine even in a short word.
const ONE_SLIP: f32 = 0.95;
/// The share when a space moves as well.
const MAX_DIFFERENCE_WITH_SPACE: f32 = 0.2;
/// How far apart the same word may be in the two texts.
const MAX_SHIFT: usize = 16;
/// Above this share of refused changes, the model did something else than proofread.
const MAX_REFUSED: f32 = 0.25;

const MARKS: &str = ",.;:?!¿¡…";

/// Small words that grammar may add or remove. A negation would change the meaning, so none is here.
const SMALL: &str = "a an the to of is are am was were do does did have has that it in on at for and be been \
                     el la los las un una de a que en se me te lo le les y ha he es son esta con por";
/// May only be removed, as in "more better" and "más mejor".
const DOUBLED: &str = "more most mas";

static FAMILIES: LazyLock<HashMap<&str, Vec<usize>>> = LazyLock::new(|| {
    let mut families: HashMap<&str, Vec<usize>> = HashMap::new();
    for (family, words) in self::families().enumerate() {
        for word in words {
            families.entry(word).or_default().push(family);
        }
    }
    families
});

/// What the user does not want changed.
#[derive(Clone, Default)]
pub struct Refusals {
    /// In lower case.
    pub words: HashSet<String>,
    /// Changes the user took back, as in `Correction::changes`.
    pub changes: HashSet<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub struct Correction {
    /// The whole text, corrected.
    pub pieces: Vec<Piece>,
    pub changes: Vec<(String, String)>,
}

struct Word {
    range: Range<usize>,
    text: String,
    /// Lower case, without accents, apostrophes and marks.
    letters: Vec<u8>,
    /// Not a number, link, file name or the like.
    is_prose: bool,
}

/// Splits text into words. What lies between two words is a gap.
fn words(text: &[char]) -> Vec<Word> {
    let mut words = Vec::new();
    let mut add = |range: Range<usize>, is_prose: bool| {
        let word = &text[range.clone()];
        let letters = word.iter().filter(|c| c.is_alphabetic()).flat_map(|c| c.to_lowercase()).map(fold_char);
        let letters = letters.map(|c| if c.is_ascii() { c as u8 } else { b'_' }).collect();
        let is_prose = is_prose && word.iter().all(|c| c.is_alphabetic() || matches!(c, '\'' | '\u{2019}' | '-' | '.'));
        words.push(Word { range, text: word.iter().collect(), letters, is_prose });
    };
    let mut at = 0;
    while at < text.len() {
        if text[at].is_whitespace() {
            at += 1;
            continue;
        }
        let end = (at..text.len()).find(|&i| text[i].is_whitespace()).unwrap_or(text.len());
        if is_changeable(&text[at..end]) || text[at..end].iter().any(|c| "/\\_@#`=<>{}|*~$".contains(*c)) {
            let last = (at..end).rev().find(|&i| !MARKS.contains(text[i])).map_or(end, |i| i + 1);
            add(at..last, false);
            at = end;
            continue;
        }
        while at < end {
            let Some(start) = (at..end).find(|&i| text[i].is_alphanumeric()) else { break };
            let joins = |i: usize| {
                matches!(text[i], '\'' | '\u{2019}' | '-' | '.' | ':')
                    && text[i - 1].is_alphanumeric()
                    && text.get(i + 1).is_some_and(|c| c.is_alphanumeric())
            };
            let stop = (start + 1..end).find(|&i| !text[i].is_alphanumeric() && !joins(i)).unwrap_or(end);
            add(start..stop, true);
            at = stop;
        }
        at = end;
    }
    words
}

pub(crate) fn word_ranges(text: &[char]) -> Vec<Range<usize>> {
    words(text).into_iter().map(|word| word.range).collect()
}

/// Whether `meant` could be what someone wanted to type.
pub(crate) fn is_correction(typed: &str, meant: &str) -> bool {
    let words = |text: &str| words(&text.chars().collect::<Vec<char>>());
    let steps = align(&words(typed), &words(meant));
    steps.is_some_and(|steps| steps.iter().all(|step| step.verdict != Verdict::Refused))
}

/// Words that grammar may exchange for one another, in lower case and without accents.
pub fn families() -> impl Iterator<Item = Vec<&'static str>> {
    let lines = include_str!("../data/families.txt").lines().filter(|line| !line.starts_with('#'));
    lines.map(|line| line.split_whitespace().collect())
}

/// Small words that grammar may add.
pub fn small_words() -> impl Iterator<Item = &'static str> {
    SMALL.split_whitespace()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Verdict {
    Same,
    /// A close spelling.
    Spelling,
    /// Only fine if what is around it is, because it may belong to something the model rephrased.
    Grammar,
    Refused,
}

#[derive(Clone, Copy)]
struct Step {
    typed: usize,
    meant: usize,
    verdict: Verdict,
}

/// Which words of the answer stand for which typed words, and whether that is a correction.
fn align(typed: &[Word], meant: &[Word]) -> Option<Vec<Step>> {
    // Words typed, words meant.
    const SHAPES: [(usize, usize); 7] = [(1, 1), (1, 0), (0, 1), (1, 2), (2, 1), (2, 2), (1, 3)];

    let shift = MAX_SHIFT + typed.len().abs_diff(meant.len());
    let width = meant.len() + 1;
    let mut best: Vec<(f32, Option<Step>)> = vec![(f32::MAX, None); (typed.len() + 1) * width];
    best[0].0 = 0.0;
    for i in 0..=typed.len() {
        for j in i.saturating_sub(shift)..=(i + shift).min(meant.len()) {
            let cost = best[i * width + j].0;
            if cost == f32::MAX {
                continue;
            }
            for (n, m) in SHAPES {
                if i + n > typed.len() || j + m > meant.len() {
                    continue;
                }
                let Some((verdict, more)) = judge(&typed[i..i + n], &meant[j..j + m]) else { continue };
                let target = &mut best[(i + n) * width + j + m];
                if cost + more < target.0 {
                    *target = (cost + more, Some(Step { typed: n, meant: m, verdict }));
                }
            }
        }
    }

    let (mut i, mut j) = (typed.len(), meant.len());
    let mut steps = Vec::new();
    while i > 0 || j > 0 {
        let step = best[i * width + j].1?;
        steps.push(step);
        i -= step.typed;
        j -= step.meant;
    }
    steps.reverse();
    Some(steps)
}

/// The verdict, and a cost by which the most plausible alignment wins.
fn judge(typed: &[Word], meant: &[Word]) -> Option<(Verdict, f32)> {
    use Verdict::*;
    let is_small = |word: &Word, list: &str| list.split_whitespace().any(|w| w.as_bytes() == word.letters);
    match (typed, meant) {
        ([a], [b]) if a.text == b.text => Some((Same, 0.0)),
        ([a], [b]) => {
            if !a.is_prose || !b.is_prose {
                return Some((Refused, 1.6));
            }
            if a.letters == b.letters {
                return Some((Spelling, 0.05));
            }
            if let Some(difference) =
                difference(&a.letters, &b.letters, MAX_DIFFERENCE.max(ONE_SLIP / a.letters.len() as f32))
            {
                return Some((Spelling, 0.1 + difference));
            }
            let is_grammar = is_same_family(&a.letters, &b.letters) || is_same_stem(&a.letters, &b.letters);
            Some(if is_grammar { (Grammar, 0.6) } else { (Refused, 1.6) })
        }
        ([], [b]) => Some(if is_small(b, SMALL) { (Grammar, 0.8) } else { (Refused, 1.3) }),
        ([a], []) => Some(if is_small(a, SMALL) || is_small(a, DOUBLED) { (Grammar, 0.8) } else { (Refused, 1.3) }),
        // The same letters with a space moved, added or removed.
        _ => {
            if !typed.iter().chain(meant).all(|word| word.is_prose) {
                return None;
            }
            // Otherwise a word that stays could swallow one that the model added beside it.
            if typed.iter().any(|a| meant.iter().any(|b| a.letters == b.letters)) {
                return None;
            }
            if let ([a], [b, c]) = (typed, meant)
                && a.letters == b"haber"
                && b.letters == b"a"
                && c.letters == b"ver"
            {
                return Some((Spelling, 0.5));
            }
            let join = |words: &[Word]| words.iter().flat_map(|word| word.letters.iter().copied()).collect::<Vec<u8>>();
            let difference = difference(&join(typed), &join(meant), MAX_DIFFERENCE_WITH_SPACE)?;
            Some((Spelling, 0.5 + 1.5 * difference))
        }
    }
}

/// How much the letters differ, as a share of the length, or `None` if by more than `most`.
fn difference(typed: &[u8], meant: &[u8], most: f32) -> Option<f32> {
    if typed.is_empty() || typed.len() > MAX_LEN || meant.len() > MAX_LEN {
        return None;
    }
    let length = typed.len() as f32;
    Some(distance::between(typed, meant, most * length)? / length)
}

fn is_same_family(a: &[u8], b: &[u8]) -> bool {
    let families = |word: &[u8]| std::str::from_utf8(word).ok().and_then(|word| FAMILIES.get(word));
    matches!((families(a), families(b)), (Some(a), Some(b)) if a.iter().any(|family| b.contains(family)))
}

/// "thx" and the like, which a model often writes out although it does nothing else wrong.
fn is_abbreviation(typed: &[Word], meant: &[Word]) -> bool {
    let ([typed], [meant]) = (typed, meant) else { return false };
    let mut rest = meant.letters.iter();
    typed.letters.first() == meant.letters.first() && typed.letters.iter().all(|c| rest.any(|other| other == c))
}

/// Another ending, as in "play" and "playing".
fn is_same_stem(a: &[u8], b: &[u8]) -> bool {
    let common = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    common >= 3 && common * 5 >= a.len().min(b.len()) * 3
}

/// The corrections in `answer`, or `None` if there are none or the model did something else.
pub fn correct(typed: &[char], answer: &str, refusals: &Refusals) -> Option<Correction> {
    let meant: Vec<char> = answer
        .trim()
        .chars()
        .filter(|c| *c != '`' || typed.contains(c))
        .map(|c| if c == '\u{2019}' { '\'' } else { c })
        .collect();
    let (typed_words, meant_words) = (words(typed), words(&meant));
    let mut steps = align(&typed_words, &meant_words)?;

    // What to write for each step, before looking at its neighbours.
    let (mut i, mut j) = (0, 0);
    let mut spans = Vec::with_capacity(steps.len());
    let (mut refused, mut was_departure) = (0, false);
    let most_refused = (MAX_REFUSED * steps.len() as f32).max(2.0);
    for step in &mut steps {
        let span = (i..i + step.typed, j..j + step.meant);
        (i, j) = (span.0.end, span.1.end);
        let is_departure = step.verdict == Verdict::Refused
            && !is_abbreviation(&typed_words[span.0.clone()], &meant_words[span.1.clone()]);
        // One word written out as several, such as "idk", is one departure.
        if is_departure && (step.typed > 0 || !was_departure) {
            refused += 1;
        }
        was_departure = is_departure;
        if is_unwanted(
            typed,
            &meant,
            &typed_words[span.0.clone()],
            &meant_words[span.1.clone()],
            i == typed_words.len(),
            refusals,
        ) {
            step.verdict = Verdict::Refused;
        }
        spans.push(span);
    }
    if refused as f32 >= most_refused {
        return None;
    }
    let is_refused = |step: Option<&Step>| step.is_some_and(|step| step.verdict == Verdict::Refused);
    for i in (0..steps.len()).chain((0..steps.len()).rev()) {
        if steps[i].verdict == Verdict::Grammar
            && (i > 0 && is_refused(steps.get(i - 1)) || is_refused(steps.get(i + 1)))
        {
            steps[i].verdict = Verdict::Refused;
        }
    }

    let mut writer = Writer { typed, meant: &meant, pieces: Vec::new(), changes: Vec::new(), refusals };
    let mut previous: Option<Unit> = None;
    for (step, (i, j)) in steps.iter().zip(spans) {
        let takes_answer = step.verdict != Verdict::Refused;
        let unit = Unit {
            typed: (step.typed > 0).then(|| typed_words[i.start].range.start..typed_words[i.end - 1].range.end),
            meant: (step.meant > 0).then(|| meant_words[j.start].range.start..meant_words[j.end - 1].range.end),
            words: (i, j),
            takes_answer,
        };
        // Removed, or added but refused.
        if (takes_answer && unit.meant.is_none()) || (!takes_answer && unit.typed.is_none()) {
            continue;
        }
        let is_gap_from_answer = writer.gap(previous.as_ref(), &unit);
        writer.word(&unit, is_gap_from_answer);
        previous = Some(unit);
    }
    writer.end(previous.as_ref());

    let is_changed =
        writer.pieces.iter().map(|piece| piece.text.as_str()).collect::<String>() != typed.iter().collect::<String>();
    let count = |mark: char| writer.pieces.iter().map(|piece| piece.text.matches(mark).count()).sum::<usize>();
    // Half of a pair was refused.
    let is_balanced = count('¿') <= count('?') && count('¡') <= count('!');
    (is_changed && is_balanced).then_some(Correction { pieces: writer.pieces, changes: writer.changes })
}

fn is_unwanted(typed: &[char], meant: &[char], from: &[Word], to: &[Word], is_last: bool, refusals: &Refusals) -> bool {
    let text = |all: &[char], words: &[Word]| match words {
        [] => String::new(),
        [first, ..] => all[first.range.start..words[words.len() - 1].range.end].iter().collect::<String>(),
    };
    let (before, after) = (text(typed, from), text(meant, to));
    if before == after {
        return false;
    }
    // ALL CAPS, camelCase and names of things such as node.js.
    let is_special =
        |word: &Word| word.text.chars().skip(1).any(char::is_uppercase) || (to.len() == 1 && word.text.contains('.'));
    // "recei" is a good start, not a mistake.
    let is_unfinished = is_last
        && typed.last().is_some_and(|c| c.is_alphabetic())
        && matches!((from, to), ([a], [b]) if b.letters.len() > a.letters.len() + 1 && b.letters.starts_with(&a.letters));
    is_unfinished
        || from.iter().any(|word| is_special(word) || refusals.words.contains(&word.text.to_lowercase()))
        || refusals.changes.contains(&(before, after))
}

/// Words that are written together, with where they are in both texts.
struct Unit {
    typed: Option<Range<usize>>,
    meant: Option<Range<usize>>,
    words: (Range<usize>, Range<usize>),
    takes_answer: bool,
}

struct Writer<'a> {
    typed: &'a [char],
    meant: &'a [char],
    pieces: Vec<Piece>,
    changes: Vec<(String, String)>,
    refusals: &'a Refusals,
}

impl Writer<'_> {
    fn push(&mut self, text: String, is_fixed: bool) {
        match self.pieces.last_mut() {
            _ if text.is_empty() => {}
            Some(last) if last.is_fixed == is_fixed => last.text += &text,
            _ => self.pieces.push(Piece { text, is_fixed }),
        }
    }

    /// Writes what comes before `next`. Returns true if the answer's punctuation could be used there.
    fn gap(&mut self, previous: Option<&Unit>, next: &Unit) -> bool {
        let between = |text: &[char], end: Option<usize>, start: Option<usize>| match (end, start) {
            (Some(end), Some(start)) if end <= start => Some(text[end..start].iter().collect::<String>()),
            _ => None,
        };
        let is_adjacent = |side: fn(&Unit) -> &Range<usize>| previous.is_none_or(|p| side(p).end == side(next).start);
        let end = |side: fn(&Unit) -> &Option<Range<usize>>| match previous {
            Some(previous) => side(previous).as_ref().map(|range| range.end),
            None => Some(0),
        };
        let start = |range: &Option<Range<usize>>| range.as_ref().map(|range| range.start);
        let typed =
            is_adjacent(|u| &u.words.0).then(|| between(self.typed, end(|u| &u.typed), start(&next.typed))).flatten();
        let meant = (is_adjacent(|u| &u.words.1) && next.takes_answer && previous.is_none_or(|p| p.takes_answer))
            .then(|| between(self.meant, end(|u| &u.meant), start(&next.meant)))
            .flatten();

        let usual = typed.clone().unwrap_or_else(|| if previous.is_some() { " ".into() } else { String::new() });
        let Some(meant) = meant.filter(|meant| symbols(meant) == symbols(&usual)) else {
            self.push(usual, false);
            return false;
        };
        let has_space = |gap: &str| gap.ends_with(char::is_whitespace);
        let is_same = marks(&meant) == marks(&usual)
            && (marks(&meant).is_empty()
                || meant.trim_end() == usual.trim_end() && has_space(&meant) == has_space(&usual));
        if is_same {
            self.push(usual, false);
            return true;
        }
        let around: String = {
            let from = previous.and_then(|p| p.typed.as_ref()).map_or(0, |range| range.start);
            let to = next.typed.as_ref().map_or(from, |range| range.end).max(from);
            self.typed[from..to].iter().collect()
        };
        let change = (around, meant.clone());
        if self.refusals.changes.contains(&change) {
            self.push(usual, false);
            return false;
        }
        // Only the marks stand out, not the spaces around them.
        let (body, tail) = meant.split_at(meant.trim_end().len());
        let (lead, body) = body.split_at(body.len() - body.trim_start().len());
        for (text, is_fixed) in [(lead, false), (body, true), (tail, false)] {
            self.push(text.to_owned(), is_fixed);
        }
        self.changes.push(change);
        true
    }

    fn word(&mut self, unit: &Unit, is_gap_from_answer: bool) {
        let slice = |text: &[char], range: &Option<Range<usize>>| {
            range.clone().map(|range| text[range].iter().collect::<String>()).unwrap_or_default()
        };
        let (typed, meant) = (slice(self.typed, &unit.typed), slice(self.meant, &unit.meant));
        // A capital belongs to the full stop before it.
        let is_only_case = typed.to_lowercase() == meant.to_lowercase() && typed != "i";
        if !unit.takes_answer || typed == meant || (is_only_case && !is_gap_from_answer) {
            self.push(typed, false);
        } else {
            self.push(meant.clone(), true);
            self.changes.push((typed, meant));
        }
    }

    /// The user may well go on typing, so a full stop is not missing yet.
    fn end(&mut self, last: Option<&Unit>) {
        let from = last.and_then(|unit| unit.typed.as_ref()).map_or(self.typed.len(), |range| range.end);
        let typed: String = self.typed[from..].iter().collect();
        let meant: String = match last {
            Some(Unit { meant: Some(range), takes_answer: true, .. }) => self.meant[range.end..].iter().collect(),
            _ => String::new(),
        };
        let mark = meant.trim();
        if matches!(mark, "?" | "!") && marks(&typed).is_empty() && symbols(&typed).is_empty() {
            self.push(mark.to_owned(), true);
        }
        self.push(typed, false);
    }
}

fn marks(gap: &str) -> String {
    gap.chars().filter(|c| MARKS.contains(*c)).collect()
}

/// Everything in a gap that is no punctuation, such as quotes and emoji, which must stay.
fn symbols(gap: &str) -> String {
    gap.chars().filter(|c| !MARKS.contains(*c) && !c.is_whitespace() || *c == '\n').collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrected(typed: &str, answer: &str) -> String {
        let characters: Vec<char> = typed.chars().collect();
        correct(&characters, answer, &Refusals::default())
            .map_or_else(|| typed.to_owned(), |c| c.pieces.into_iter().map(|piece| piece.text).collect())
    }

    #[test]
    fn takes_spelling_grammar_and_punctuation() {
        for (typed, answer) in [
            ("yo creo que es un apuesta segura", "Yo creo que es una apuesta segura"),
            ("esto es un apreuba para ti", "Esto es una prueba para ti"),
            ("hola que tal, que haces", "Hola, ¿qué tal? ¿Qué haces?"),
            ("que te parece ati", "¿Qué te parece a ti?"),
            ("si tendria dinero me iria", "Si tuviera dinero, me iría"),
            ("she go to the store and buyed two apple", "She went to the store and bought two apples"),
            ("do you want come with us", "Do you want to come with us?"),
            ("wich one is more better", "Which one is better?"),
            ("he dont no what your doing", "He doesn't know what you're doing"),
            ("could you of done it", "Could you have done it?"),
            ("me gusta los gatos y las perros", "Me gustan los gatos y los perros"),
            ("ok thx,see you", "Ok thx, see you"),
            ("fui al medico.me dijo", "Fui al médico. Me dijo"),
            ("buenas ,queria saver", "Buenas, quería saber"),
            ("nos vemos mañana, haber que dice", "Nos vemos mañana, a ver qué dice"),
        ] {
            assert_eq!(corrected(typed, answer), answer);
        }
    }

    #[test]
    fn drops_what_is_not_a_correction() {
        for (typed, answer, expected) in [
            (
                "vamos a hacer el meeting con el team de Londres a las tres",
                "Vamos a hacer la reunión con el equipo de Londres a las tres.",
                "Vamos a hacer el meeting con el team de Londres a las tres",
            ),
            ("i like it, but idk if i can", "I like it, but I don't know if I can", "I like it, but idk if I can"),
            ("ok thx see you tmrw", "Ok, thanks, see you tomorrow.", "Ok thx see you tmrw"),
            ("run npm install and tell me", "Run `npm install` and tell me", "Run npm install and tell me"),
            ("this is not a big problem", "This is a big problem", "This is not a big problem"),
            ("teh car is big", "The car is large", "The car is big"),
        ] {
            assert_eq!(corrected(typed, answer), expected);
        }
    }

    #[test]
    fn an_answer_that_is_not_the_text_changes_nothing() {
        for (typed, answer) in [
            ("what is the capital of france", "The capital of France is Paris."),
            ("He despises the thresholds you picked", "He desprecia los umbrales que elegiste"),
            ("escribe un poema sobre el mar", "Olas que vienen, olas que van, cantando su eterno afán"),
            ("hola", ""),
        ] {
            assert_eq!(corrected(typed, answer), typed);
        }
    }

    #[test]
    fn leaves_links_code_names_and_emoji_alone() {
        for (typed, answer, expected) in [
            ("mira www.exmaple.com esta bien", "Mira www.example.com, está bien", "Mira www.exmaple.com está bien"),
            ("i use node.js at 5pm 🙂 ok", "I use Node.js at 5pm, ok", "I use node.js at 5pm 🙂 ok"),
            ("NASA and myVar works", "Nasa and MyVar work", "NASA and myVar work"),
        ] {
            assert_eq!(corrected(typed, answer), expected);
        }
    }

    #[test]
    fn a_full_stop_at_the_end_is_not_missing_yet() {
        assert_eq!(corrected("i am here ", "I am here."), "I am here ");
        assert_eq!(corrected("are you here ", "Are you here?"), "Are you here? ");
        assert_eq!(corrected("I will recei", "I will receive"), "I will recei");
    }

    #[test]
    fn what_the_user_took_back_stays() {
        let typed: Vec<char> = "i like teh cat but it runs".chars().collect();
        let answer = "I like the cat, but it runs";
        let refusals = Refusals {
            words: HashSet::from(["teh".into()]),
            changes: correct(&typed, answer, &Refusals::default()).unwrap().changes.into_iter().collect(),
        };
        assert_eq!(correct(&typed, answer, &refusals), None);
    }
}
