use std::collections::HashSet;
use std::ops::Range;

use crate::engine::{Engine, Fix, Scope, TUNING, Tuning};
use crate::proofread::{Correction, Refusals, correct};
use crate::text::{Item, items};

const MAX_TRACKED: usize = 4096;
/// How much text before a finished word helps to judge it. More would only take time.
const MAX_CONTEXT: usize = 600;
/// Everything after a fix is deleted and typed again, which shows, so older mistakes stay. Moving the caret instead
/// is not safe: in a spreadsheet an arrow key leaves the cell.
const MAX_REWRITE: usize = 2000;

/// One key press, reduced to what matters for tracking text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Inserts one character, including space.
    Char(char),
    Enter,
    Backspace,
    /// The caret may have moved: click, arrow, Tab, shortcut, or focus change.
    CaretMoved,
}

/// Delete `backspaces` characters before the caret, then type `text`. If `resend_key`, the pressed key was
/// held back and must be pressed again afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub backspaces: usize,
    pub text: String,
    pub resend_key: bool,
}

/// Fixes found after a pause in typing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    /// What must be in the field right before the caret for the edit to be safe.
    pub expected_before_caret: String,
    /// The corrected text from the start of the sentence with the first fix, up to the caret.
    pub preview: Vec<Piece>,
    fixed: String,
    originals: Vec<String>,
    changes: Vec<(String, String)>,
    id: u64,
}

/// The text to proofread, on its own so that it can wait for an answer while typing goes on.
#[derive(Clone)]
pub struct Draft {
    text: Vec<char>,
    starts_sentence: bool,
    refusals: Refusals,
    id: u64,
}

impl Draft {
    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    /// The text with these fixes, which were found in the same text.
    pub fn text_with(&self, fixes: &Proposal) -> String {
        let text = self.text();
        match text.strip_suffix(&fixes.expected_before_caret) {
            Some(start) => format!("{start}{}", fixes.fixed),
            None => text,
        }
    }

    /// Takes the corrections out of the text as someone else corrected it.
    pub fn compare(&self, answer: &str) -> Option<Proposal> {
        let answer = answer.trim_start();
        let first = answer.chars().next()?;
        // The model cannot know that the sentence began earlier.
        let answer = if !self.starts_sentence && self.text.first().is_some_and(|c| c.is_lowercase()) {
            first.to_lowercase().chain(answer.chars().skip(1)).collect()
        } else {
            answer.to_owned()
        };
        let Correction { pieces, changes } = correct(&self.text, &answer, &self.refusals)?;
        let fixed: Vec<char> = pieces.iter().flat_map(|piece| piece.text.chars()).collect();
        let same = self.text.iter().zip(&fixed).take_while(|(a, b)| a == b).count();
        Some(Proposal {
            expected_before_caret: self.text[same..].iter().collect(),
            preview: from_sentence(pieces, same),
            fixed: fixed[same..].iter().collect(),
            originals: Vec::new(),
            changes,
            id: self.id,
        })
    }
}

/// Drops the sentences that end before the character at `first`.
fn from_sentence(mut pieces: Vec<Piece>, first: usize) -> Vec<Piece> {
    let text: Vec<char> = pieces.iter().flat_map(|piece| piece.text.chars()).collect();
    let mut skip = text[..first.min(text.len())].iter().rposition(|c| ".!?\n".contains(*c)).map_or(0, |i| i + 1);
    for piece in &mut pieces {
        let length = piece.text.chars().count();
        piece.text = piece.text.chars().skip(skip).collect();
        skip = skip.saturating_sub(length);
    }
    pieces.retain(|piece| !piece.text.is_empty());
    pieces
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub is_fixed: bool,
}

/// What comes before the first tracked character.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// Possibly the first half of a word.
    Unknown,
    StartOfLine,
}

/// The fix made by the previous key or pause. Any key clears it, so only the very next one can undo.
struct Undoable {
    originals: Vec<String>,
    changes: Vec<(String, String)>,
    before: String,
    after: String,
}

/// How the last finished word was typed before it was fixed. The next word can show that the fix was wrong:
/// "escribiend" looks like "escribiendo" until "opero" follows.
struct AsTyped {
    range: Range<usize>,
    word: String,
}

/// A change to the tracked text.
struct Change {
    originals: Vec<String>,
    start: usize,
    /// The text from `start` before the change.
    before: String,
}

/// Follows what is typed at the caret. Use it from one thread.
pub struct Session {
    engine: Engine,
    tuning: Tuning,
    typed: Vec<char>,
    origin: Origin,
    ignored: HashSet<String>,
    /// Changes from a `Draft` that the user took back.
    refused: HashSet<(String, String)>,
    just_fixed: Option<Undoable>,
    previous_word: Option<AsTyped>,
    undone: Option<String>,
    /// Counts key presses, so that a proposal made before one is recognised as stale.
    keys: u64,
}

impl Session {
    /// Loads the language data, which takes a moment. Do it before installing any hook.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with_tuning(TUNING)
    }

    pub fn with_tuning(tuning: Tuning) -> Self {
        Self {
            engine: Engine::new(),
            tuning,
            typed: Vec::new(),
            origin: Origin::Unknown,
            ignored: HashSet::new(),
            refused: HashSet::new(),
            just_fixed: None,
            previous_word: None,
            undone: None,
            keys: 0,
        }
    }

    /// Returns the edit that replaces this key press, or `None` to let the key through.
    pub fn on_key(&mut self, key: Key) -> Option<Edit> {
        self.keys += 1;
        let just_fixed = self.just_fixed.take();
        // Before any fix, whose positions this would shift.
        self.trim();
        match key {
            Key::Char(' ' | '\u{a0}') => {
                let fix = self.fix_last_word();
                self.typed.push(' ');
                let Change { originals, start, before } = fix?;
                let edit = self.edit_since(start, &before, true);
                let after = self.typed[start..].iter().collect();
                self.just_fixed = Some(Undoable { originals, changes: Vec::new(), before: before + " ", after });
                Some(edit)
            }
            Key::Char(c) => {
                self.typed.push(c);
                None
            }
            Key::Enter => {
                let edit = self.fix_last_word().map(|Change { start, before, .. }| {
                    self.typed.push('\n');
                    self.edit_since(start, &before, true)
                });
                self.restart(Origin::StartOfLine);
                edit
            }
            Key::Backspace => {
                self.previous_word = None;
                if let Some(fixed) = just_fixed {
                    let start = self.typed.len().saturating_sub(fixed.after.chars().count());
                    self.typed.truncate(start);
                    self.typed.extend(fixed.before.chars());
                    self.undone = fixed.originals.last().cloned();
                    self.ignored.extend(fixed.originals.iter().map(|w| w.to_lowercase()));
                    self.refused.extend(fixed.changes);
                    return Some(replacement(&fixed.after, &fixed.before, false));
                }
                if self.typed.pop().is_none() {
                    self.origin = Origin::Unknown;
                }
                None
            }
            Key::CaretMoved => {
                self.restart(Origin::Unknown);
                None
            }
        }
    }

    /// Tells what the field really holds before the caret, which may start long before the first tracked key: text
    /// from before a click, or that was pasted. `is_all` means that nothing comes before it.
    pub fn extend_back(&mut self, before_caret: &str, is_all: bool) {
        let text = before_caret.replace('\u{a0}', " ").replace("\r\n", "\n").replace('\r', "\n");
        // Backspace may not treat a line break or an embedded object as one character.
        let line = text.rfind(['\n', '\u{fffc}']).map(|at| at + text[at..].chars().next().map_or(0, char::len_utf8));
        let is_whole_line = is_all || line.is_some();
        let text: Vec<char> = text[line.unwrap_or(0)..].chars().collect();
        if self.typed.is_empty() || text.len() < self.typed.len() || !text.ends_with(&self.typed) {
            return;
        }
        let added = text.len() - self.typed.len();
        if let Some(previous) = &mut self.previous_word {
            previous.range = previous.range.start + added..previous.range.end + added;
        }
        self.typed = text;
        self.origin = if is_whole_line { Origin::StartOfLine } else { Origin::Unknown };
    }

    /// The text since the last thing that must not be edited across, for a proofreader that takes its time.
    pub fn draft(&self) -> Option<Draft> {
        let start = self.first_editable(&items(&self.typed));
        // Not from the middle of a word.
        let is_inside = |i: usize| i > 0 && !self.typed[i - 1].is_whitespace();
        let start = if is_inside(start) || (start == 0 && self.origin == Origin::Unknown) {
            start + self.typed[start..].iter().position(|c| c.is_whitespace())?
        } else {
            start
        };
        let start = start + self.typed[start..].iter().position(|c| !c.is_whitespace())?;
        let before = self.typed[..start].iter().rfind(|c| !c.is_whitespace());
        Some(Draft {
            text: self.typed[start..].to_vec(),
            starts_sentence: before.map_or(self.origin == Origin::StartOfLine, |c| ".!?…".contains(*c)),
            refusals: Refusals { words: self.ignored.clone(), changes: self.refused.clone() },
            id: self.keys,
        })
    }

    fn first_editable(&self, items: &[Item]) -> usize {
        // Apps may turn links, mentions and emoji into something else, so never edit across one.
        let after_changeable = items.iter().rev().find_map(|item| match item {
            Item::Opaque { end, may_change: true } => Some(*end),
            _ => None,
        });
        after_changeable.unwrap_or(0).max(self.typed.len().saturating_sub(MAX_REWRITE))
    }

    /// Call once when typing has paused. May take tens of milliseconds.
    pub fn review(&mut self) -> Option<Proposal> {
        let items = items(&self.typed);
        let scope = Scope {
            from: self.first_editable(&items),
            starts_inside_text: self.origin == Origin::Unknown,
            is_word_end: false,
            last_is_unfinished: self.typed.last().is_some_and(|c| c.is_alphabetic()),
            margins: self.tuning.at_pause,
            ignored: &self.ignored,
        };
        let fixes = self.engine.fixes(&items, &scope);
        let start = fixes.first()?.range.start;
        let (mut fixed, mut at) = (String::new(), start);
        for fix in &fixes {
            fixed.extend(&self.typed[at..fix.range.start]);
            fixed.push_str(&fix.text);
            at = fix.range.end;
        }
        fixed.extend(&self.typed[at..]);

        let sentence = self.typed[..start].iter().rposition(|c| ".!?\n".contains(*c)).map_or(0, |i| i + 1);
        let mut preview = Vec::new();
        let mut at = sentence;
        for fix in &fixes {
            preview.push(Piece { text: self.typed[at..fix.range.start].iter().collect(), is_fixed: false });
            preview.push(Piece { text: fix.text.clone(), is_fixed: true });
            at = fix.range.end;
        }
        preview.push(Piece { text: self.typed[at..].iter().collect(), is_fixed: false });
        preview.retain(|piece| !piece.text.is_empty());

        Some(Proposal {
            expected_before_caret: self.typed[start..].iter().collect(),
            preview,
            fixed,
            originals: fixes.iter().map(|f| self.typed[f.range.clone()].iter().collect()).collect(),
            changes: Vec::new(),
            id: self.keys,
        })
    }

    /// False once any key arrived since the proposal was made.
    pub fn is_current(&self, proposal: &Proposal) -> bool {
        proposal.id == self.keys
    }

    /// Returns the edit to send, or `None` if any key arrived since the proposal was made.
    pub fn accept(&mut self, proposal: Proposal) -> Option<Edit> {
        if !self.is_current(&proposal) {
            return None;
        }
        // Counts as a key, so that the same proposal cannot be accepted twice.
        self.keys += 1;
        self.previous_word = None;
        let start = self.typed.len() - proposal.expected_before_caret.chars().count();
        self.typed.truncate(start);
        self.typed.extend(proposal.fixed.chars());
        let edit = replacement(&proposal.expected_before_caret, &proposal.fixed, false);
        self.just_fixed = Some(Undoable {
            originals: proposal.originals,
            changes: proposal.changes,
            before: proposal.expected_before_caret,
            after: proposal.fixed,
        });
        Some(edit)
    }

    /// Never correct this word.
    pub fn ignore(&mut self, word: &str) {
        self.ignored.insert(word.to_lowercase());
    }

    /// Allows corrections of this word again.
    pub fn stop_ignoring(&mut self, word: &str) {
        self.ignored.remove(&word.to_lowercase());
    }

    /// The word whose fix the user took back since the last call, if any.
    pub fn take_undone(&mut self) -> Option<String> {
        self.undone.take()
    }

    /// Fixes the word at the caret, and the one before it if the space between them is misplaced.
    fn fix_last_word(&mut self) -> Option<Change> {
        let previous = self.previous_word.take();
        if self.typed.last().is_none_or(|c| c.is_whitespace()) {
            return None;
        }
        let token = self.typed.iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
        if let Some(change) = self.fix_space_before(token, previous) {
            return Some(change);
        }

        let fix = self.fix_from(token, &self.typed)?;
        let start = fix.range.start;
        let before = self.typed[start..].iter().collect();
        let original: String = self.typed[fix.range.clone()].iter().collect();
        self.previous_word = Some(AsTyped { range: start..start + fix.text.chars().count(), word: original.clone() });
        self.typed.splice(fix.range, fix.text.chars());
        Some(Change { originals: vec![original], start, before })
    }

    fn fix_space_before(&mut self, token: usize, previous: Option<AsTyped>) -> Option<Change> {
        let end = token.checked_sub(1).filter(|&i| self.typed[i] == ' ')?;
        let mut text = self.typed.clone();
        let mut token_as_typed = token;
        if let Some(previous) = previous.filter(|p| p.range.end == end) {
            token_as_typed = token - previous.range.len() + previous.word.chars().count();
            text.splice(previous.range, previous.word.chars());
        }
        let start = text[..token_as_typed - 1].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
        let fix = self
            .fix_from(start, &text)
            .filter(|fix| fix.range.start < token_as_typed && fix.range.end > token_as_typed)?;

        let start = fix.range.start;
        let originals = text[fix.range.clone()].split(|c| *c == ' ').map(|word| word.iter().collect()).collect();
        let before = self.typed[start..].iter().collect();
        text.splice(fix.range, fix.text.chars());
        self.typed = text;
        Some(Change { originals, start, before })
    }

    fn fix_from(&self, from: usize, text: &[char]) -> Option<Fix> {
        let earliest = from.saturating_sub(MAX_CONTEXT);
        let context = match earliest {
            0 => 0,
            _ => (earliest..from).find(|&i| text[i].is_whitespace()).unwrap_or(from),
        };
        let scope = Scope {
            from: from - context,
            starts_inside_text: context == 0 && self.origin == Origin::Unknown,
            is_word_end: true,
            last_is_unfinished: false,
            margins: self.tuning.at_word_end,
            ignored: &self.ignored,
        };
        let mut fix = self.engine.fixes(&items(&text[context..]), &scope).pop()?;
        fix.range = fix.range.start + context..fix.range.end + context;
        Some(fix)
    }

    /// The edit for a change from `before` to the tracked text, whose last character is the pressed key.
    fn edit_since(&self, start: usize, before: &str, resend_key: bool) -> Edit {
        let after: String = self.typed[start..self.typed.len() - 1].iter().collect();
        replacement(before, &after, resend_key)
    }

    fn trim(&mut self) {
        if self.typed.len() > MAX_TRACKED {
            self.typed.drain(..MAX_TRACKED / 2);
            self.origin = Origin::Unknown;
            self.previous_word = None;
        }
    }

    fn restart(&mut self, origin: Origin) {
        self.typed.clear();
        self.previous_word = None;
        self.origin = origin;
    }
}

fn replacement(before: &str, after: &str, resend_key: bool) -> Edit {
    let kept = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).count();
    Edit { backspaces: before.chars().count() - kept, text: after.chars().skip(kept).collect(), resend_key }
}
