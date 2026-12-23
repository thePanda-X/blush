//! The help overlay's content and its search.

use std::ops::Range;

use crate::app::{COMMAND_ALIASES, LOCAL_COMMANDS};

/// State of the help overlay.
#[derive(Default)]
pub struct HelpView {
    pub scroll: usize,
    /// Filter: only rows containing this text (or in a section whose title does) show.
    pub query: String,
    /// The search bar has the keyboard.
    pub typing: bool,
}

/// One titled group of rows: (keys, what they do). Alternative keys for the
/// same action are separated by ` · `.
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<(String, String)>,
}

fn section(title: &'static str, rows: &[(&str, &str)]) -> Section {
    Section { title, rows: rows.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
}

/// Everything the help overlay lists, in display order.
pub fn sections() -> Vec<Section> {
    vec![
        section("Prompt", &[
            ("Enter", "Send; queues while Claude is responding"),
            ("Ctrl+Enter", "Steer: in after Claude's next tool call"),
            ("Ctrl+Shift+Enter", "Stop the turn and send this now"),
            ("Shift+Enter · Ctrl+J", "New line (also Alt+Enter, or \\ then Enter)"),
            ("↑ · ↓", "Move between lines, then through history"),
            ("↑ on an empty prompt", "Open the queue: edit, cancel, reorder"),
            ("Shift+Tab", "Cycle the permission mode"),
            ("Esc Esc", "Clear the prompt, or rewind files when empty"),
            ("Ctrl+S", "Stash the prompt, or bring it back"),
            ("Ctrl+V", "Paste text, or the clipboard's image"),
            ("Alt+V", "Attach the clipboard's image"),
            ("Tab", "Focus the scrollback (on an empty prompt)"),
        ]),
        section("Scrollback", &[
            ("Tab · ↑ on an empty prompt", "Enter the scrollback"),
            ("↑ · ↓ · j · k", "Select an entry, and each code block in a response"),
            ("← · → · h · l", "Collapse / expand the entry"),
            ("e · E", "Toggle the entry / every entry"),
            ("Enter · f", "Open the entry in the viewer"),
            ("Enter on a subagent", "Show or hide the calls the subagent made (f opens the viewer)"),
            ("Shift+← · Shift+→ · H · L", "Previous / next turn"),
            ("g · G", "First / last entry"),
            ("Ctrl+U · Ctrl+D", "Half a page up / down"),
            ("PgUp · PgDn · wheel", "Scroll"),
            ("o · r", "Open / reveal the entry's file"),
            ("m", "Markdown source / rendered"),
            ("/", "Find in the scrollback"),
            ("?", "Command palette"),
            ("Esc · Tab · i", "Back to the prompt (or just start typing)"),
        ]),
        section("Copying", &[
            ("y", "Copy the selected entry"),
            ("Y", "Copy a tool's command or file path"),
            ("↓ · ↑ on a response", "Step through its code blocks: y copies the selected one, Esc goes back to the whole response"),
            ("Click a code block", "Select just that block"),
            ("Click copy", "Copy a code block (button on its first line)"),
            ("y in the viewer", "Copy everything in the viewer"),
            ("Ctrl+Y · /copy", "Copy the last response"),
            ("/copy N", "Copy the Nth-latest response"),
            ("Shift+drag", "Your terminal's own text selection"),
            ("--no-mouse", "Turn mouse capture off for native selection"),
        ]),
        section("Find", &[
            ("Ctrl+F · / in the scrollback", "Search the scrollback"),
            ("↑ · Enter · Ctrl+F", "Older match"),
            ("↓ · Shift+Enter", "Newer match"),
            ("Esc", "Close"),
        ]),
        section("Mouse", &[
            ("Wheel", "Scroll"),
            ("Click an entry", "Select it; click again or on its header to fold"),
            ("Click a link", "Open it in the browser"),
            ("Click the ↓ / stop buttons", "Jump to the latest output / stop the response"),
        ]),
        section("Permission & question cards", &[
            ("↑ · ↓ · Enter", "Choose an option"),
            ("1–9", "Pick that option"),
            ("y · n · Esc", "Allow once · reject"),
            ("Space", "Toggle a multiple-choice answer"),
            ("Type", "Write your own answer"),
            ("←", "Back to the previous question"),
        ]),
        section("Prompt prefixes", &[
            ("/", "Run a command (/exit, /model, …)"),
            ("@", "Mention a file"),
            ("!", "Run in your shell, output goes to Claude"),
            ("_", "Run this turn on Haiku"),
            ("+", "Run this turn at max effort"),
        ]),
        section("Editing", &[
            ("Ctrl+← · Ctrl+→", "Move by word (also Alt+B, Alt+F)"),
            ("Ctrl+A · Home", "Start of the line"),
            ("End", "End of the line"),
            ("Ctrl+W · Ctrl+Backspace", "Delete the previous word"),
            ("Ctrl+U · Ctrl+K", "Delete to the start / end of the line"),
            ("Tab · Ctrl+Space", "Apply Bao's hint (Backspace takes a fix back)"),
        ]),
        section("Global", &[
            ("Ctrl+C", "Stop · clear the prompt · quit (press twice)"),
            ("Ctrl+D", "Quit (on an empty prompt)"),
            ("Ctrl+X", "Command palette"),
            ("F2 · Ctrl+,", "Settings"),
            ("Alt+P · Ctrl+B", "Todo pane · tasks pane"),
            ("Alt+J", "Background tasks and their output"),
            ("Ctrl+E · Ctrl+O", "Toggle thinking · toggle all blocks"),
            ("Ctrl+G", "Compact layout: group tools and thinking"),
            ("Alt+↑ · Alt+↓", "Previous / next turn, from anywhere"),
            ("Ctrl+L", "Redraw the screen"),
            ("F1 · Ctrl+.", "This help"),
        ]),
        section("Quick commands", &[
            ("Ctrl+N · Ctrl+R", "New session · resume a session"),
            ("Ctrl+P · Alt+E · Alt+M", "Model · effort · permission mode"),
            ("Ctrl+T", "Theme"),
            ("Alt+X", "Export the transcript"),
            ("Alt+C", "Commit"),
            ("Alt+T", "Time Machine timeline"),
            ("Alt+Z · Alt+Shift+Z", "Undo · redo file changes"),
            ("Alt+K", "Context usage"),
            ("Alt+H · Alt+S · Alt+N", "Thinking · timestamps · narrator"),
        ]),
        commands(),
    ]
}

/// Every local command with its aliases, straight from the command table.
fn commands() -> Section {
    // `/clear` is a second name for `/new`, listed as its own command.
    let aliases = || COMMAND_ALIASES.iter().copied().chain([("clear", "new")]);
    let rows = LOCAL_COMMANDS
        .iter()
        .filter(|(name, _)| !aliases().any(|(a, _)| a == *name))
        .map(|(name, desc)| {
            let alts: Vec<String> = aliases().filter(|(_, t)| t == name).map(|(a, _)| format!("/{a}")).collect();
            let desc = if alts.is_empty() { desc.to_string() } else { format!("{desc} · also {}", alts.join(", ")) };
            (format!("/{name}"), desc)
        })
        .collect();
    Section { title: "Commands", rows }
}

/// Keep the rows that mention `query`; a section whose title matches keeps all of them.
pub fn filter(sections: Vec<Section>, query: &str) -> Vec<Section> {
    if query.is_empty() {
        return sections;
    }
    sections
        .into_iter()
        .filter_map(|mut s| {
            if !contains(s.title, query) {
                s.rows.retain(|(k, v)| contains(k, query) || contains(v, query));
            }
            (!s.rows.is_empty()).then_some(s)
        })
        .collect()
}

fn contains(hay: &str, needle: &str) -> bool {
    !matches(hay, needle).is_empty()
}

/// Byte ranges of `needle` in `hay`, ignoring case, without overlaps.
pub fn matches(hay: &str, needle: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    let mut from = 0;
    for (i, _) in hay.char_indices() {
        if i < from {
            continue;
        }
        let mut h = hay[i..].char_indices();
        let mut end = i;
        let hit = needle.chars().all(|n| match h.next() {
            Some((j, c)) if c.to_lowercase().eq(n.to_lowercase()) => {
                end = i + j + c.len_utf8();
                true
            }
            _ => false,
        });
        if hit {
            out.push(i..end);
            from = end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ignore_case() {
        assert_eq!(matches("Copy the COPY", "copy"), vec![0..4, 9..13]);
        assert_eq!(matches("Shift+← · Shift+→", "shift+→"), vec![13..22]);
        assert!(matches("abc", "").is_empty());
    }

    #[test]
    fn filter_keeps_matching_rows_or_whole_sections() {
        let all = filter(sections(), "copy");
        let copying = all.iter().find(|s| s.title == "Copying").unwrap();
        assert_eq!(copying.rows.len(), sections().iter().find(|s| s.title == "Copying").unwrap().rows.len());
        assert!(all.iter().all(|s| s.title == "Copying" || s.rows.iter().all(|(k, v)| contains(k, "copy") || contains(v, "copy"))));
        assert!(filter(sections(), "zzzz-nothing").is_empty());
    }

    #[test]
    fn commands_list_their_aliases() {
        let cmds = commands();
        let quit = cmds.rows.iter().find(|(k, _)| k == "/quit").unwrap();
        assert_eq!(quit.1, "Exit · also /exit, /q");
        assert!(cmds.rows.iter().any(|(k, v)| k == "/new" && v.ends_with("also /clear")));
        assert!(!cmds.rows.iter().any(|(k, _)| k.starts_with("/clear")));
    }
}
