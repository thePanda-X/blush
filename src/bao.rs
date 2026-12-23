//! Bao: corrects English and Spanish typing in the prompt, on this computer
//! only. A finished word is fixed at once. After a pause, a small neural
//! network reads the sentence and the footer offers its fixes as a hint.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use bao_core::tagger::{MARGINS, Network};
use bao_core::{Edit, Key, Piece, Proposal, Session};

use crate::input::Input;

/// Common developer words, which the network would turn into everyday ones
/// (`toml` into `tom`, `vite` into `vote`).
const WORDS: &str = include_str!("bao_words.txt");
/// How long typing must rest before a review.
const PAUSE: Duration = Duration::from_millis(700);
/// Words of unchanged text a hint keeps on each side of a fix.
const CONTEXT: usize = 5;

/// Dropping it ends its thread and frees the language data.
pub struct Bao {
    /// Empty until its thread has loaded the language data.
    session: Arc<OnceLock<Mutex<Session>>>,
    reviews: Sender<Review>,
    /// Changes with every key, which makes earlier reviews and hints stale.
    turn: Arc<AtomicU64>,
    /// The text before the cursor as the session last knew it. When the prompt
    /// differs, something else changed it: a paste, history, an arrow key.
    seen: String,
    /// Where the word being typed started when the session caught up with such
    /// a change. Fixes stay behind it, so pasted text is only changed by a hint.
    own: usize,
    hint: Option<Hint>,
}

struct Review {
    before: String,
    turn: u64,
}

/// Fixes for the text before the cursor, waiting to be accepted.
pub struct Hint {
    before: String,
    turn: u64,
    proposal: Proposal,
    preview: Vec<Piece>,
}

impl Bao {
    /// `ignore` are words never to correct. `send` gets each hint, for [`Bao::offer`].
    pub fn start(ignore: &[String], send: impl Fn(Hint) + Send + 'static) -> Bao {
        let (reviews, waiting) = channel();
        let bao = Bao { session: Arc::default(), reviews, turn: Arc::default(), seen: String::new(), own: 0, hint: None };
        let (session, turn, ignore) = (bao.session.clone(), bao.turn.clone(), ignore.to_vec());
        std::thread::spawn(move || run(&session, &ignore, &waiting, &turn, &send));
        bao
    }

    /// Type `c`, first fixing the word it finishes. A line break finishes one too.
    pub fn type_char(&mut self, input: &mut Input, c: char) {
        self.next_turn();
        let Some(session) = self.session.get().filter(|_| is_prose(input)) else { return input.insert_char(c) };
        let mut session = lock(session);
        let before = &input.text[..input.cursor];
        // Code and attachment labels end in ` and ], so what the session knows never reaches back into one.
        let mut resync = before != self.seen || before.is_empty() || before.ends_with(['\n', '`', ']']);
        if resync {
            session.on_key(Key::CaretMoved);
            self.own = before.trim_end_matches(|c: char| !c.is_whitespace()).len();
        }
        // `Key::Enter` would fix the word as well, but Backspace couldn't take that back.
        let key = Key::Char(if c == '\n' { ' ' } else { c });
        if let Some(edit) = session.on_key(key) {
            if edit_start(input, &edit) >= self.own {
                apply(input, &edit);
            } else {
                session.on_key(Key::CaretMoved);
                session.on_key(key);
                resync = true;
            }
        }
        input.insert_char(c);
        let before = &input.text[..input.cursor];
        if resync {
            // The quote ends a file mention with spaces in it.
            let start = before.rfind(['`', ']', '"']).map_or(0, |i| i + 1);
            session.extend_back(&before[start..], start == 0);
        }
        self.seen = before.to_string();
        drop(session);
        self.ask_review(input);
    }

    /// Delete a character, or take back the fix the previous key made.
    pub fn backspace(&mut self, input: &mut Input) {
        self.next_turn();
        let before = &input.text[..input.cursor];
        let Some(session) = self.session.get().filter(|_| before == self.seen) else { return input.backspace() };
        let after_line_break = before.ends_with('\n');
        let one_less = before.char_indices().next_back().map_or(0, |(i, _)| i);
        if let Some(mut edit) = lock(session).on_key(Key::Backspace) {
            if after_line_break {
                // The session took it for a space.
                edit.text.pop();
                edit.text.push('\n');
            }
            apply(input, &edit);
        } else {
            input.backspace();
            if input.cursor != one_less {
                // One grapheme but several characters: the session lost track.
                self.seen.clear();
                return;
            }
        }
        self.seen = input.text[..input.cursor].to_string();
        self.ask_review(input);
    }

    /// Take a hint from Bao's thread, unless something was typed since.
    pub fn offer(&mut self, hint: Hint) {
        if hint.turn == self.turn.load(Ordering::Relaxed) {
            self.hint = Some(hint);
        }
    }

    /// The corrected text to show, while it still fits the prompt.
    pub fn hint(&self, input: &Input) -> Option<&[Piece]> {
        let hint = self.hint.as_ref()?;
        (hint.before == input.text[..input.cursor] && is_prose(input)).then_some(&hint.preview)
    }

    pub fn accept(&mut self, input: &mut Input) {
        if self.hint(input).is_none() {
            return;
        }
        let (Some(hint), Some(session)) = (self.hint.take(), self.session.get()) else { return };
        if let Some(edit) = lock(session).accept(hint.proposal) {
            self.own = self.own.min(edit_start(input, &edit));
            apply(input, &edit);
            self.seen = input.text[..input.cursor].to_string();
        }
    }

    fn next_turn(&mut self) {
        // Counted across instances, so a hint from before Bao was switched off and on is stale too.
        static TURNS: AtomicU64 = AtomicU64::new(1);
        self.turn.store(TURNS.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        self.hint = None;
    }

    fn ask_review(&self, input: &Input) {
        let (before, after) = input.text.split_at(input.cursor);
        // With more to come on the line, the network would end the sentence at the cursor.
        let at_line_end = after.split('\n').next().is_none_or(|rest| rest.trim().is_empty());
        if at_line_end && !before.ends_with('\n') && is_prose(input) {
            let _ = self.reviews.send(Review { before: before.to_string(), turn: self.turn.load(Ordering::Relaxed) });
        }
    }

    /// Block until the language data is loaded.
    #[cfg(test)]
    pub fn wait_until_loaded(&self) {
        self.session.wait();
    }
}

impl Drop for Bao {
    fn drop(&mut self) {
        // Stops a review that is under way.
        self.turn.store(0, Ordering::Relaxed);
    }
}

/// Bao's thread: load the language data, then review whenever typing pauses.
fn run(session: &OnceLock<Mutex<Session>>, ignore: &[String], waiting: &Receiver<Review>, turn: &AtomicU64, send: &dyn Fn(Hint)) {
    let mut loaded = Session::new();
    for word in WORDS.split_whitespace().chain(ignore.iter().map(String::as_str)) {
        loaded.ignore(word);
    }
    let session = session.get_or_init(|| Mutex::new(loaded));
    let network = Network::built_in();
    while let Ok(mut review) = waiting.recv() {
        loop {
            match waiting.recv_timeout(PAUSE) {
                Ok(newer) => review = newer,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let Review { before, turn: asked } = review;
        let is_wanted = || turn.load(Ordering::Relaxed) == asked;
        let (fixes, draft) = {
            let mut session = lock(session);
            // Checked under the lock: a key counts the turn before it changes the session.
            if !is_wanted() {
                continue;
            }
            (session.review(), session.draft())
        };
        let proposal = match draft {
            Some(draft) => {
                // The quick engine knows more ways to mistype a word, and the network knows what fits the sentence.
                let text = fixes.as_ref().map_or_else(|| draft.text(), |fixes| draft.text_with(fixes));
                let Some(answer) = network.correct(&text, &MARGINS, &is_wanted) else { continue };
                draft.compare(&answer).or(fixes)
            }
            None => fixes,
        };
        if let Some(proposal) = proposal {
            let preview = shorten(proposal.preview.clone());
            send(Hint { before, turn: asked, proposal, preview });
        }
    }
}

fn lock(session: &Mutex<Session>) -> MutexGuard<'_, Session> {
    session.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the cursor is in plain text, rather than a command, code or the middle of a word.
fn is_prose(input: &Input) -> bool {
    let (before, after) = input.text.split_at(input.cursor);
    !input.text.starts_with(['/', '!']) && before.matches('`').count() % 2 == 0 && !after.starts_with(char::is_alphanumeric)
}

fn edit_start(input: &Input, edit: &Edit) -> usize {
    input.text[..input.cursor].char_indices().rev().take(edit.backspaces).last().map_or(input.cursor, |(i, _)| i)
}

/// Make the edit, but leave typing the pressed key to the caller.
fn apply(input: &mut Input, edit: &Edit) {
    input.replace_range(edit_start(input, edit), input.cursor, &edit.text);
}

/// Cut long stretches of unchanged text out of a preview, so the fixes stand out.
fn shorten(pieces: Vec<Piece>) -> Vec<Piece> {
    let last = pieces.len().saturating_sub(1);
    let cut = |(i, piece): (usize, Piece)| {
        if piece.is_fixed {
            return piece;
        }
        let words: Vec<&str> = piece.text.split_inclusive(' ').collect();
        let (after_fix, before_fix) = (if i > 0 { CONTEXT } else { 0 }, if i < last { CONTEXT } else { 0 });
        if words.len() <= after_fix + before_fix + 1 {
            return piece;
        }
        let (start, end) = (words[..after_fix].concat(), words[words.len() - before_fix..].concat());
        // The space before the next fix stays.
        let space = if end.ends_with(' ') { " " } else { "" };
        Piece { text: format!("{start}… {end}").trim_end_matches(' ').to_owned() + space, ..piece }
    };
    let mut pieces: Vec<Piece> = pieces.into_iter().enumerate().map(cut).collect();
    if let Some(first) = pieces.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortened(pieces: &[(&str, bool)]) -> String {
        let pieces = pieces.iter().map(|(text, is_fixed)| Piece { text: text.to_string(), is_fixed: *is_fixed });
        shorten(pieces.collect()).into_iter().map(|piece| piece.text).collect()
    }

    #[test]
    fn dropping_it_ends_the_thread() {
        let (send, hints) = channel();
        let bao = Bao::start(&[], move |hint| send.send(hint).unwrap());
        bao.wait_until_loaded();
        drop(bao);
        // Its end drops `send`.
        assert!(matches!(hints.recv_timeout(Duration::from_secs(60)), Err(RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn keeps_short_text_whole() {
        assert_eq!(shortened(&[(" a letter ", false), ("from", true), (" my friend", false)]), "a letter from my friend");
    }

    #[test]
    fn cuts_far_away_text_but_never_a_fix() {
        let far = "one two three four five six seven eight nine ten eleven twelve ";
        assert_eq!(
            shortened(&[(far, false), ("A", true), (&format!(" {far}"), false), ("B", true), (&format!(" {far}"), false)]),
            "… eight nine ten eleven twelve A one two three four … eight nine ten eleven twelve B one two three four …"
        );
    }
}
