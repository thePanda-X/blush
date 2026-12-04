//! Markdown → ratatui lines, with syntect highlighting for fenced code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::highlighting::{HighlightIterator, HighlightState, Highlighter, Theme as SynTheme, ThemeSet};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::text::{hard_wrap, pad_line, sanitize, wrap_spans, width};
use crate::theme::Theme;

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn themes() -> &'static ThemeSet {
    static T: OnceLock<ThemeSet> = OnceLock::new();
    T.get_or_init(ThemeSet::load_defaults)
}

fn syn_theme(name: &str) -> &'static SynTheme {
    let ts = themes();
    ts.themes.get(name).unwrap_or_else(|| ts.themes.values().next().unwrap())
}

#[cfg(test)]
pub fn preload_now() {
    warm();
}

#[cfg(test)]
pub fn render_streaming(cp: &mut Option<Checkpoint>, md: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    render_incremental(md, width, theme, cp)
}

/// Warm the syntax caches off the UI thread, including the (lazily
/// compiled) patterns of common languages, so the first code block Claude
/// writes doesn't stall a frame.
pub fn preload() {
    std::thread::spawn(warm);
}

fn warm() {
    let ss = syntaxes();
    let _ = themes();
    let sample = "fn f(x: i32) -> bool { let s = \"a\"; /* c */ x > 1 } // done
";
    for ext in ["rs", "js", "py", "sh", "json", "ts", "go", "c", "cpp", "java", "html", "css", "md", "yaml", "ini", "diff"] {
        if let Some(syntax) = ss.find_syntax_by_extension(ext) {
            let mut parse = ParseState::new(syntax);
            for _ in 0..2 {
                let _ = parse.parse_line(sample, ss);
            }
        }
    }
}

type Highlighted = Vec<Vec<Span<'static>>>;

/// Lines of highlighted code kept per cache generation before it rotates.
const HL_GENERATION_LINES: usize = 12_000;

/// Memo of highlighted code, keyed by (code, language, theme). Two
/// generations: a hit in the old one is promoted, and when the current one
/// fills up the old one is dropped, so blocks still on screen stay cached.
#[derive(Default)]
struct HlCache {
    cur: HashMap<u64, Highlighted>,
    old: HashMap<u64, Highlighted>,
    cur_lines: usize,
    /// A code block that is still streaming in: the parser state after its
    /// last complete line, so the next frame only highlights what's new.
    stream: Option<StreamHl>,
}

struct StreamHl {
    lang: String,
    theme: &'static str,
    /// The complete lines highlighted so far (each ending in `\n`).
    done: String,
    lines: Highlighted,
    parse: ParseState,
    state: HighlightState,
    /// Memo key of the last result built from this state; replaced (not
    /// accumulated) as the block grows.
    last_key: Option<u64>,
}

impl HlCache {
    fn get(&mut self, key: u64) -> Option<Highlighted> {
        if let Some(v) = self.cur.get(&key) {
            return Some(v.clone());
        }
        let v = self.old.remove(&key)?;
        self.insert(key, v.clone());
        Some(v)
    }

    fn insert(&mut self, key: u64, v: Highlighted) {
        self.cur_lines += v.len();
        self.cur.insert(key, v);
        if self.cur_lines > HL_GENERATION_LINES {
            self.old = std::mem::take(&mut self.cur);
            self.cur_lines = 0;
        }
    }

    fn remove(&mut self, key: u64) {
        if let Some(v) = self.cur.remove(&key) {
            self.cur_lines = self.cur_lines.saturating_sub(v.len());
        }
        self.old.remove(&key);
    }
}

thread_local! {
    static HL_CACHE: RefCell<HlCache> = RefCell::new(HlCache::default());
}

fn find_syntax<'a>(ss: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference> {
    if lang.is_empty() {
        return None;
    }
    ss.find_syntax_by_token(lang).or_else(|| ss.find_syntax_by_extension(lang)).or_else(|| match lang {
        "ts" | "tsx" | "typescript" | "jsx" => ss.find_syntax_by_extension("js"),
        "sh" | "bash" | "zsh" | "shell" | "console" => ss.find_syntax_by_extension("sh"),
        "toml" | "ini" => ss.find_syntax_by_extension("ini"),
        "ps1" | "powershell" => ss.find_syntax_by_extension("sh"),
        _ => None,
    })
}

/// Highlight one line, advancing the parser and highlighter state.
fn highlight_line(
    line: &str,
    parse: &mut ParseState,
    state: &mut HighlightState,
    hl: &Highlighter,
    ss: &SyntaxSet,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let Ok(ops) = parse.parse_line(line, ss) else {
        return vec![Span::styled(sanitize(line.trim_end_matches('\n')), Style::default().fg(theme.text_secondary))];
    };
    HighlightIterator::new(state, &ops, line, hl)
        .filter_map(|(st, t)| {
            let t = sanitize(t.trim_end_matches('\n'));
            if t.is_empty() {
                return None;
            }
            let mut style = Style::default().fg(Color::Rgb(st.foreground.r, st.foreground.g, st.foreground.b));
            if st.font_style.contains(syntect::highlighting::FontStyle::BOLD) {
                style = style.add_modifier(Modifier::BOLD);
            }
            if st.font_style.contains(syntect::highlighting::FontStyle::ITALIC) {
                style = style.add_modifier(Modifier::ITALIC);
            }
            Some(Span::styled(t, style))
        })
        .collect()
}

/// Highlight `code` (one entry per line) for the language `lang` (name or extension).
///
/// Results are memoized, and a block that grows between calls (streaming)
/// resumes from where the last call stopped instead of starting over.
pub fn highlight(code: &str, lang: &str, theme: &Theme) -> Vec<Vec<Span<'static>>> {
    let ss = syntaxes();
    let lang = lang.trim().split(|c: char| c.is_whitespace() || c == ',').next().unwrap_or("");
    let plain = |l: &str| vec![Span::styled(sanitize(l), Style::default().fg(theme.text_secondary))];
    let Some(syntax) = find_syntax(ss, lang) else {
        return code.lines().map(plain).collect();
    };
    if matches!(theme.bg, Color::Reset) {
        return code.lines().map(plain).collect();
    }
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (code, lang, theme.name, theme.syntax_theme).hash(&mut h);
        h.finish()
    };
    HL_CACHE.with_borrow_mut(|cache| {
        if let Some(v) = cache.get(key) {
            return v;
        }
        let hl = Highlighter::new(syn_theme(theme.syntax_theme));
        // Resume a block that has only grown since last time.
        let resumable =
            cache.stream.as_ref().is_some_and(|st| st.lang == lang && st.theme == theme.name && code.starts_with(&st.done));
        let mut st = match if resumable { cache.stream.take() } else { None } {
            Some(st) => st,
            None => StreamHl {
                lang: lang.to_string(),
                theme: theme.name,
                done: String::new(),
                lines: Vec::new(),
                parse: ParseState::new(syntax),
                state: HighlightState::new(&hl, ScopeStack::new()),
                last_key: None,
            },
        };
        let rest = &code[st.done.len()..];
        let complete = rest.rfind('\n').map_or(0, |i| i + 1);
        for line in rest[..complete].split_inclusive('\n') {
            let spans = highlight_line(line, &mut st.parse, &mut st.state, &hl, ss, theme);
            st.lines.push(spans);
        }
        st.done.push_str(&rest[..complete]);
        let mut out = st.lines.clone();
        let tail = &rest[complete..];
        if !tail.is_empty() {
            // The last line may still grow: highlight it from a copy of the state.
            let (mut parse, mut state) = (st.parse.clone(), st.state.clone());
            out.push(highlight_line(tail, &mut parse, &mut state, &hl, ss, theme));
        }
        if let Some(prev) = st.last_key.replace(key) {
            cache.remove(prev);
        }
        cache.insert(key, out.clone());
        // Single lines (diff rows) don't take the slot from a streaming block.
        if resumable || !st.done.is_empty() {
            cache.stream = Some(st);
        }
        out
    })
}

#[derive(Clone)]
enum ListKind {
    Bullet,
    Ordered(u64),
}

struct Renderer<'t> {
    theme: &'t Theme,
    width: usize,
    out: Vec<Line<'static>>,
    spans: Vec<Span<'static>>,
    style_stack: Vec<Style>,
    lists: Vec<ListKind>,
    /// Hanging indent of each open list: the width of its current marker, so
    /// wrapped lines line up under the item's text (`1. ` is 3 wide, `• ` 2).
    list_widths: Vec<usize>,
    item_prefix: Option<Vec<Span<'static>>>,
    quote_depth: usize,
    code: Option<(String, String)>,
    heading: Option<HeadingLevel>,
    /// Open link: its URL and where its text starts in `spans`.
    link: Option<(String, usize)>,
    table: Option<Table>,
    pending_blank: bool,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Vec<Span<'static>>>>,
    header_rows: usize,
    cur_row: Vec<Vec<Span<'static>>>,
    in_head: bool,
}

impl<'t> Renderer<'t> {
    /// Between top-level blocks with nothing carried over: a safe place to
    /// pick up rendering from.
    fn at_top_level(&self) -> bool {
        self.spans.is_empty()
            && self.style_stack.len() == 1
            && self.lists.is_empty()
            && self.list_widths.is_empty()
            && self.item_prefix.is_none()
            && self.quote_depth == 0
            && self.code.is_none()
            && self.heading.is_none()
            && self.link.is_none()
            && self.table.is_none()
    }

    fn style(&self) -> Style {
        *self.style_stack.last().unwrap_or(&Style::default().fg(self.theme.md_text))
    }

    fn push_style(&mut self, f: impl FnOnce(Style) -> Style) {
        let s = f(self.style());
        self.style_stack.push(s);
    }

    fn indent_prefix(&self) -> Vec<Span<'static>> {
        let mut p = Vec::new();
        for _ in 0..self.quote_depth {
            p.push(Span::styled("┃ ", Style::default().fg(self.theme.md.quote_bar.unwrap_or(self.theme.gray_dim))));
        }
        let list_indent: usize = self.list_widths.iter().sum();
        if list_indent > 0 {
            p.push(Span::raw(" ".repeat(list_indent)));
        }
        p
    }

    fn blank(&mut self) {
        if !self.out.is_empty() {
            self.pending_blank = true;
        }
    }

    fn emit_blank_if_pending(&mut self) {
        if self.pending_blank {
            self.pending_blank = false;
            let q = self.quote_prefix();
            self.out.push(Line::from(q));
        }
    }

    fn quote_prefix(&self) -> Vec<Span<'static>> {
        (0..self.quote_depth)
            .map(|_| Span::styled("┃ ", Style::default().fg(self.theme.md.quote_bar.unwrap_or(self.theme.gray_dim))))
            .collect()
    }

    fn flush_paragraph(&mut self) {
        if self.spans.is_empty() {
            return;
        }
        self.emit_blank_if_pending();
        let spans = std::mem::take(&mut self.spans);
        let rest = self.indent_prefix();
        let first = match self.item_prefix.take() {
            Some(item) => {
                let mut f = self.indent_prefix();
                // Replace the trailing list indent with the bullet.
                let item_w: usize = item.iter().map(|s| width(&s.content)).sum();
                if let Some(last) = f.last_mut() {
                    if last.content.trim().is_empty() && width(&last.content) >= item_w {
                        let keep = width(&last.content) - item_w;
                        *last = Span::raw(" ".repeat(keep));
                    }
                }
                f.extend(item);
                f
            }
            None => rest.clone(),
        };
        let lines = wrap_spans(spans, self.width, first, rest);
        self.out.extend(lines);
    }

    fn handle(&mut self, ev: Event<'_>) {
        if let Some(t) = self.table.as_mut() {
            match &ev {
                Event::Text(s) | Event::Code(s) => {
                    let style = if matches!(ev, Event::Code(_)) {
                        Style::default().fg(self.theme.code_inline)
                    } else {
                        *self.style_stack.last().unwrap_or(&Style::default().fg(self.theme.md_text))
                    };
                    self.spans.push(Span::styled(sanitize(s), style));
                    return;
                }
                Event::Start(Tag::TableHead) => {
                    t.in_head = true;
                    return;
                }
                Event::End(TagEnd::TableHead) => {
                    let row = std::mem::take(&mut t.cur_row);
                    t.rows.push(row);
                    t.header_rows = t.rows.len();
                    t.in_head = false;
                    return;
                }
                Event::Start(Tag::TableRow) => return,
                Event::End(TagEnd::TableRow) => {
                    let row = std::mem::take(&mut t.cur_row);
                    t.rows.push(row);
                    return;
                }
                Event::Start(Tag::TableCell) => {
                    self.spans.clear();
                    return;
                }
                Event::End(TagEnd::TableCell) => {
                    let cell = std::mem::take(&mut self.spans);
                    t.cur_row.push(cell);
                    return;
                }
                Event::End(TagEnd::Table) => {
                    let t = self.table.take().unwrap();
                    self.render_table(t);
                    return;
                }
                _ => {}
            }
        }

        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    self.flush_paragraph();
                    self.blank();
                    self.heading = Some(level);
                    let (c, bold) = match level {
                        HeadingLevel::H1 => (self.theme.h1, true),
                        HeadingLevel::H2 => (self.theme.h2, true),
                        HeadingLevel::H3 => (self.theme.h3, true),
                        _ => (self.theme.h4, true),
                    };
                    self.push_style(|s| {
                        let s = s.fg(c);
                        if bold { s.add_modifier(Modifier::BOLD) } else { s }
                    });
                }
                Tag::BlockQuote(_) => {
                    self.flush_paragraph();
                    self.blank();
                    // The gap before the quote belongs outside it, not on a `┃` row.
                    self.emit_blank_if_pending();
                    self.quote_depth += 1;
                    self.push_style(|s| s.fg(self.theme.md.quote_text.unwrap_or(self.theme.gray_bright)).add_modifier(Modifier::ITALIC));
                }
                Tag::CodeBlock(kind) => {
                    self.flush_paragraph();
                    self.blank();
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    self.flush_paragraph();
                    if self.lists.is_empty() {
                        self.blank();
                    }
                    self.lists.push(match start {
                        Some(n) => ListKind::Ordered(n),
                        None => ListKind::Bullet,
                    });
                    self.list_widths.push(2);
                }
                Tag::Item => {
                    self.flush_paragraph();
                    let depth = self.lists.len();
                    let marker = match self.lists.last_mut() {
                        Some(ListKind::Ordered(n)) => {
                            let m = format!("{n}. ");
                            *n += 1;
                            m
                        }
                        _ => if depth > 1 { "◦ ".to_string() } else { "• ".to_string() },
                    };
                    if let Some(w) = self.list_widths.last_mut() {
                        *w = width(&marker);
                    }
                    self.item_prefix = Some(vec![Span::styled(marker, Style::default().fg(self.theme.md.bullet.unwrap_or(self.theme.gray)))]);
                }
                Tag::Emphasis => self.push_style(|s| s.add_modifier(Modifier::ITALIC)),
                Tag::Strong => self.push_style(|s| s.add_modifier(Modifier::BOLD).fg(self.theme.md.strong.unwrap_or(self.theme.text))),
                Tag::Strikethrough => self.push_style(|s| s.add_modifier(Modifier::CROSSED_OUT)),
                Tag::Link { dest_url, .. } => {
                    self.link = Some((dest_url.to_string(), self.spans.len()));
                    self.push_style(|s| s.fg(self.theme.link).add_modifier(Modifier::UNDERLINED));
                }
                Tag::Image { dest_url, .. } => {
                    self.spans.push(Span::styled(
                        format!("[image: {dest_url}]"),
                        Style::default().fg(self.theme.gray),
                    ));
                    self.push_style(|s| s);
                }
                Tag::Table(_) => {
                    self.flush_paragraph();
                    self.blank();
                    self.table = Some(Table::default());
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    self.flush_paragraph();
                    if self.lists.is_empty() {
                        self.blank();
                    }
                }
                TagEnd::Heading(_) => {
                    self.flush_paragraph();
                    self.style_stack.pop();
                    self.heading = None;
                    self.blank();
                }
                TagEnd::BlockQuote(_) => {
                    self.flush_paragraph();
                    self.quote_depth = self.quote_depth.saturating_sub(1);
                    self.style_stack.pop();
                    self.blank();
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, code)) = self.code.take() {
                        self.emit_blank_if_pending();
                        self.render_code(&lang, &code);
                        self.blank();
                    }
                }
                TagEnd::List(_) => {
                    self.flush_paragraph();
                    self.lists.pop();
                    self.list_widths.pop();
                    if self.lists.is_empty() {
                        self.blank();
                    }
                }
                TagEnd::Item => self.flush_paragraph(),
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Image => {
                    self.style_stack.pop();
                }
                TagEnd::Link => {
                    self.style_stack.pop();
                    // Show where a link goes unless its text already says so.
                    if let Some((url, start)) = self.link.take() {
                        let text: String = self.spans[start.min(self.spans.len())..].iter().map(|s| s.content.as_ref()).collect();
                        let bare = |u: &str| {
                            u.trim_start_matches("mailto:")
                                .trim_start_matches("https://")
                                .trim_start_matches("http://")
                                .trim_end_matches('/')
                                .to_string()
                        };
                        if !url.is_empty() && !url.starts_with('#') && bare(&url) != bare(text.trim()) {
                            let shown = if width(&url) > 60 { crate::text::truncate(&url, 60) } else { url };
                            self.spans.push(Span::styled(format!(" ({shown})"), Style::default().fg(self.theme.gray_dim)));
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some((_, code)) = self.code.as_mut() {
                    code.push_str(&t);
                } else {
                    let s = self.style();
                    self.spans.push(Span::styled(sanitize(&t), s));
                }
            }
            Event::Code(t) => {
                let mut s = Style::default().fg(self.theme.code_inline);
                if self.link.is_some() {
                    s = s.add_modifier(Modifier::UNDERLINED);
                }
                self.spans.push(Span::styled(sanitize(&t), s));
            }
            Event::SoftBreak => {
                let s = self.style();
                self.spans.push(Span::styled(" ", s));
            }
            Event::HardBreak => self.spans.push(Span::raw("\n")),
            Event::Rule => {
                self.flush_paragraph();
                self.emit_blank_if_pending();
                self.out.push(Line::from(Span::styled("───", Style::default().fg(self.theme.md.rule.unwrap_or(self.theme.gray_dim)))));
                self.blank();
            }
            Event::TaskListMarker(done) => {
                let (m, c) = if done { ("✓ ", self.theme.success) } else { ("○ ", self.theme.md.bullet.unwrap_or(self.theme.gray)) };
                self.item_prefix = Some(vec![Span::styled(m, Style::default().fg(c))]);
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                let s = Style::default().fg(self.theme.gray);
                self.spans.push(Span::styled(sanitize(&h), s));
            }
            Event::FootnoteReference(r) => self.spans.push(Span::raw(format!("[{r}]"))),
            Event::InlineMath(m) | Event::DisplayMath(m) => {
                self.spans.push(Span::styled(sanitize(&m), Style::default().fg(self.theme.code_inline)))
            }
        }
    }

    fn render_code(&mut self, lang: &str, code: &str) {
        let bg = self.theme.bg_raised;
        let fill = Style::default().bg(bg);
        let prefix = self.indent_prefix();
        let pw: usize = prefix.iter().map(|s| width(&s.content)).sum();
        let inner = self.width.saturating_sub(pw);
        let code = code.strip_suffix('\n').unwrap_or(code);
        let highlighted = highlight(code, lang, self.theme);
        let label = lang.split_whitespace().next().unwrap_or("");
        for (i, spans) in highlighted.into_iter().enumerate() {
            let spans: Vec<Span<'static>> =
                spans.into_iter().map(|s| Span::styled(s.content, s.style.bg(bg))).collect();
            let mut lead = vec![Span::styled(" ", fill)];
            lead.splice(0..0, prefix.clone());
            for (j, l) in hard_wrap(spans, self.width.saturating_sub(1), lead.clone()).into_iter().enumerate() {
                let mut l = l;
                // Language label at the right of the first row.
                if i == 0 && j == 0 && !label.is_empty() && inner > label.len() + 8 {
                    let used = crate::text::line_width(&l);
                    let target = self.width.saturating_sub(label.len() + 1);
                    if used < target {
                        l.spans.push(Span::styled(" ".repeat(target - used), fill));
                        l.spans.push(Span::styled(label.to_string(), Style::default().fg(self.theme.md.rule.unwrap_or(self.theme.gray_dim)).bg(bg)));
                    }
                }
                self.out.push(pad_line(l, self.width, fill));
            }
        }
        if code.is_empty() {
            self.out.push(pad_line(Line::from(prefix), self.width, fill));
        }
    }

    fn render_table(&mut self, t: Table) {
        self.emit_blank_if_pending();
        if t.rows.is_empty() {
            return;
        }
        let ncols = t.rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let mut widths = vec![0usize; ncols];
        for r in &t.rows {
            for (i, c) in r.iter().enumerate() {
                let w: usize = c.iter().map(|s| width(&s.content)).sum();
                widths[i] = widths[i].max(w);
            }
        }
        let total: usize = widths.iter().sum::<usize>() + ncols.saturating_sub(1) * 3;
        let border = Style::default().fg(self.theme.md.rule.unwrap_or(self.theme.gray_dim));
        let prefix = self.indent_prefix();
        if total + 2 > self.width {
            // Too wide: one "header: value" line per cell.
            for (ri, r) in t.rows.iter().enumerate().skip(t.header_rows) {
                for (ci, c) in r.iter().enumerate() {
                    let mut spans = Vec::new();
                    if let Some(h) = t.rows.first().and_then(|h| h.get(ci)) {
                        for s in h {
                            spans.push(Span::styled(s.content.clone(), Style::default().fg(self.theme.gray)));
                        }
                        spans.push(Span::styled(": ", Style::default().fg(self.theme.gray)));
                    }
                    spans.extend(c.iter().cloned());
                    let first = if ci == 0 {
                        vec![Span::styled("• ", Style::default().fg(self.theme.md.bullet.unwrap_or(self.theme.gray)))]
                    } else {
                        vec![Span::raw("  ")]
                    };
                    self.out.extend(wrap_spans(spans, self.width, first, vec![Span::raw("    ")]));
                }
                let _ = ri;
            }
            self.blank();
            return;
        }
        for (ri, r) in t.rows.iter().enumerate() {
            let mut spans = prefix.clone();
            for ci in 0..ncols {
                let cell = r.get(ci).cloned().unwrap_or_default();
                let w: usize = cell.iter().map(|s| width(&s.content)).sum();
                for s in cell {
                    let st = if ri < t.header_rows { s.style.add_modifier(Modifier::BOLD).fg(self.theme.text) } else { s.style };
                    spans.push(Span::styled(s.content, st));
                }
                spans.push(Span::raw(" ".repeat(widths[ci] - w)));
                if ci + 1 < ncols {
                    spans.push(Span::styled(" │ ", border));
                }
            }
            self.out.push(Line::from(spans));
            if ri + 1 == t.header_rows {
                let mut sep = prefix.clone();
                let parts: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
                sep.push(Span::styled(parts.join("─┼─"), border));
                self.out.push(Line::from(sep));
            }
        }
        self.blank();
    }
}

/// Close an unterminated fence while streaming so the partial block still renders as code.
fn close_fence(md: &str) -> std::borrow::Cow<'_, str> {
    let fences = md.lines().filter(|l| l.trim_start().starts_with("```")).count();
    if fences % 2 == 1 { format!("{md}\n```").into() } else { md.into() }
}

/// The code blocks in `md`, in order: (language, code without the final newline).
pub fn code_blocks(md: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, String)> = None;
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for ev in Parser::new_ext(&close_fence(md), opts) {
        match ev {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                cur = Some((lang, String::new()));
            }
            Event::Text(t) => {
                if let Some((_, code)) = cur.as_mut() {
                    code.push_str(&t);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((lang, mut code)) = cur.take() {
                    if code.ends_with('\n') {
                        code.pop();
                    }
                    out.push((lang, code));
                }
            }
            _ => {}
        }
    }
    out
}

/// The rows of each code block in lines from [`render`]: code rows are the
/// ones that end on the code background `bg`, and blocks are never adjacent.
pub fn code_block_rows(lines: &[Line], bg: Color) -> Vec<std::ops::Range<usize>> {
    let is_code = |l: &Line| l.spans.last().is_some_and(|s| s.style.bg == Some(bg));
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if !is_code(l) {
            continue;
        }
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

pub fn render(md: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    render_from(md, width, theme, None).expect("a render without a checkpoint always completes").0
}

/// What [`render_incremental`] keeps between calls: the lines for the
/// finished top-level blocks of the text seen so far.
pub struct Checkpoint {
    width: usize,
    theme: &'static str,
    /// The source those lines came from, up to where the next block starts.
    src: String,
    lines: Vec<Line<'static>>,
    pending_blank: bool,
}

/// [`render`] for text that grows between calls (a streamed reply): only the
/// blocks after the last finished one are rendered again. Gives exactly what
/// [`render`] gives for the same text.
pub fn render_incremental(md: &str, width: usize, theme: &Theme, cp: &mut Option<Checkpoint>) -> Vec<Line<'static>> {
    let usable = cp.as_ref().is_some_and(|c| c.width == width.max(8) && c.theme == theme.name && md.starts_with(c.src.as_str()));
    if !usable {
        *cp = None;
    }
    // Link reference definitions can change how earlier text parses.
    if has_link_definitions(md) {
        *cp = None;
        return render(md, width, theme);
    }
    match render_from(md, width, theme, cp.as_ref()) {
        Some((lines, next)) => {
            if let Some(next) = next {
                *cp = Some(next);
            }
            lines
        }
        None => {
            // The checkpoint didn't line up with this parse: start over.
            *cp = None;
            render_incremental(md, width, theme, cp)
        }
    }
}

/// `[label]: url` at the start of a line.
fn has_link_definitions(md: &str) -> bool {
    md.lines().any(|l| {
        let t = l.trim_start_matches(' ');
        l.len() - t.len() <= 3 && t.starts_with('[') && t.find("]:").is_some_and(|i| i > 1)
    })
}

/// Render `md`, picking up from `cp` (whose source is a prefix of `md`).
/// Returns the lines and, when a later block boundary was seen, a newer
/// checkpoint. `None` when the parse doesn't agree with `cp`.
fn render_from(md: &str, width: usize, theme: &Theme, cp: Option<&Checkpoint>) -> Option<(Vec<Line<'static>>, Option<Checkpoint>)> {
    let width = width.max(8);
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    let mut r = Renderer {
        theme,
        width,
        out: Vec::new(),
        spans: Vec::new(),
        style_stack: vec![Style::default().fg(theme.md_text)],
        lists: Vec::new(),
        list_widths: Vec::new(),
        item_prefix: None,
        quote_depth: 0,
        code: None,
        heading: None,
        link: None,
        table: None,
        pending_blank: false,
    };
    let skip = match cp {
        Some(c) => {
            r.out = c.lines.clone();
            r.pending_blank = c.pending_blank;
            c.src.len()
        }
        None => 0,
    };
    let src = close_fence(md);
    let mut depth = 0usize;
    // The last top-level block start: (offset, lines before it, pending_blank).
    let mut boundary: Option<(usize, usize, bool)> = None;
    for (ev, range) in Parser::new_ext(&src, opts).into_offset_iter() {
        if range.start < skip {
            if range.end > skip {
                // A block straddles the checkpoint: it wasn't finished after all.
                return None;
            }
            continue;
        }
        if depth == 0 && matches!(ev, Event::Start(_) | Event::Rule) && range.start > skip && range.start <= md.len() && r.at_top_level() {
            boundary = Some((range.start, r.out.len(), r.pending_blank));
        }
        match &ev {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.checked_sub(1)?,
            _ => {}
        }
        r.handle(ev);
    }
    if let Some(t) = r.table.take() {
        r.render_table(t);
    }
    r.flush_paragraph();
    let next = boundary.map(|(off, n, pending_blank)| Checkpoint {
        width,
        theme: theme.name,
        src: md[..off].to_string(),
        lines: r.out[..n].to_vec(),
        pending_blank,
    });
    while r.out.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty()) && l.spans.iter().all(|s| s.style.bg.is_none())) {
        r.out.pop();
    }
    Some((r.out, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim_end().to_string()).collect()
    }

    #[test]
    fn renders_lists_and_headings() {
        let t = Theme::blush();
        let out = plain(&render("# Title\n\nSome **bold** text.\n\n- one\n- two\n", 40, &t));
        assert_eq!(out, vec!["Title", "", "Some bold text.", "", "• one", "• two"]);
    }

    #[test]
    fn blush_is_pinker_than_blush_light() {
        use ratatui::style::Color;
        let md = "Some **bold** and `code`.\n\n- one\n\n> quoted\n\n---\n";
        let fg = |t: &Theme, needle: &str| -> Option<Color> {
            render(md, 40, t).iter().flat_map(|l| l.spans.iter()).find(|s| s.content.contains(needle)).and_then(|s| s.style.fg)
        };
        let pink = Theme::blush();
        let light = Theme::blush_light();
        assert_eq!(fg(&pink, "•"), Some(pink.accent), "bullets are pink");
        assert_eq!(fg(&light, "•"), Some(light.gray), "blush-light keeps grey bullets");
        assert_eq!(fg(&pink, "bold"), pink.md.strong);
        assert_eq!(fg(&light, "bold"), Some(light.text));
        assert_eq!(fg(&pink, "┃"), pink.md.quote_bar);
        assert_eq!(fg(&pink, "───"), pink.md.rule);
        assert_ne!(fg(&pink, "code"), fg(&light, "code"));
        // Themes derived from blush-light don't pick up the pink accents.
        assert!(Theme::by_name("night").unwrap().md.bullet.is_none());
        assert_eq!(Theme::by_name("blush-light").unwrap().name, "blush-light");
    }

    #[test]
    fn renders_code() {
        let t = Theme::blush();
        let out = render("```rust\nfn main() {}\n```", 30, &t);
        assert_eq!(out.len(), 1);
        assert!(plain(&out)[0].contains("fn main() {}"));
    }

    #[test]
    fn finds_code_blocks_in_rendered_lines() {
        let t = Theme::blush();
        let md = "Intro.\n\n```rust\nfn a() {}\nfn b() {}\n```\n\n- item\n\n  ```\n  echo hi\n  ```\n\n```py\nprint(1)";
        let lines = render(md, 40, &t);
        let rows = code_block_rows(&lines, t.bg_raised);
        assert_eq!(rows.iter().map(|r| r.len()).collect::<Vec<_>>(), vec![2, 1, 1], "{:?}", plain(&lines));
        let starts: Vec<usize> = rows.iter().map(|r| r.start).collect();
        assert_eq!(
            code_blocks(md),
            vec![
                ("rust".to_string(), "fn a() {}\nfn b() {}".to_string()),
                (String::new(), "echo hi".to_string()),
                ("py".to_string(), "print(1)".to_string()),
            ]
        );
        assert!(plain(&lines)[starts[0]].contains("fn a() {}"));
        assert!(plain(&lines)[starts[1]].contains("echo hi"));
    }

    #[test]
    fn lists_quotes_and_links_line_up() {
        let th = Theme::blush();
        let md = "Intro.\n\n1. first item that is long enough to wrap onto a second line here\n2. second\n\n- bullet\n  - nested\n\n> quoted\n\nSee [the docs](https://example.com/x) or <https://example.com>.\n";
        let text: Vec<String> = render(md, 40, &th)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect();
        println!("{}", text.join("\n"));
        let item = text.iter().position(|l| l.starts_with("1. first")).expect("numbered item at column 0");
        assert!(text[item + 1].starts_with("   ") && !text[item + 1].starts_with("    "), "hanging indent: {:?}", text[item + 1]);
        let quote = text.iter().position(|l| l.contains("quoted")).unwrap();
        assert!(!text[quote - 1].contains('┃'), "blank before quote is outside it");
        assert!(text.iter().any(|l| l.contains("the docs (https://example.com/x)")));
        assert!(!text.iter().any(|l| l.contains("(https://example.com)")), "autolinks aren't repeated");
    }

    /// Rendering a growing text incrementally, one step at a time, gives
    /// exactly what a full render of each prefix gives.
    #[test]
    fn incremental_render_matches_full_render() {
        let docs = [
            "Intro paragraph\nwith a soft break.\n\n# Heading\n\nSetext heading\n---\n\npara\n- item one\n- item two\n\n  continued item\n\n- third\n\nAfter the list.\n\n1. one\n2. two\n\n10. ten\n\n> quote line\nlazy continuation\n\n> second quote\n\n***\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nText `code` **bold** _em_ ~~gone~~ [link](https://x.y/z).\n",
            "Here:\n\n```rust\nfn main() {\n    let s = \"```\";\n}\n```\n\nThen indented:\n\n    code line\n    more\n\nand ```inline``` text.\n\n- [ ] todo\n- [x] done\n\n<div>\nhtml block\n</div>\n\nafter html\n\n~~~\ntilde fence\n~~~\n\n- a\n  ```py\n  print(1)\n  ```\n- b\n\nend",
            "line\n=\n\ntext\n\n#\n\n#not heading\n\n-\n\n* star\n+ plus\n\n2) paren\n\nfinal *open emphasis",
        ];
        let th = Theme::blush();
        for doc in docs {
            for width in [24usize, 80] {
                let mut cp = None;
                let mut n = 0;
                while n < doc.len() {
                    n += 1;
                    while !doc.is_char_boundary(n) {
                        n += 1;
                    }
                    let prefix = &doc[..n];
                    let inc = render_incremental(prefix, width, &th, &mut cp);
                    let full = render(prefix, width, &th);
                    assert_eq!(inc, full, "width {width}, prefix {prefix:?}");
                }
                assert!(cp.as_ref().is_some_and(|c| c.src.len() > doc.len() / 2), "checkpoints advance through the text");
            }
        }
        // A checkpoint from different text is dropped, not trusted.
        let mut cp = None;
        render_incremental("one\n\ntwo\n\nthree", 40, &th, &mut cp);
        assert_eq!(render_incremental("uno\n\ndos", 40, &th, &mut cp), render("uno\n\ndos", 40, &th));
        // Link definitions can reach back: no checkpointing.
        let doc = "See [x].\n\nMore.\n\n[x]: https://example.com\n";
        let mut cp = None;
        for n in 1..=doc.len() {
            assert_eq!(render_incremental(&doc[..n], 40, &th, &mut cp), render(&doc[..n], 40, &th));
        }
    }

    /// Highlighting a growing block resumes from cached state and still
    /// matches a fresh highlight; a fresh cache gives the same result too.
    #[test]
    fn incremental_highlight_matches_fresh() {
        let th = Theme::blush();
        let code = "fn main() {\n    let s = \"a\nb\";\n    /* multi\n    line */\n    println!(\"{s}\");\n}";
        let mut grown = Vec::new();
        for n in 1..=code.len() {
            grown.push(highlight(&code[..n], "rust", &th));
        }
        HL_CACHE.with_borrow_mut(|c| *c = HlCache::default());
        for n in 1..=code.len() {
            HL_CACHE.with_borrow_mut(|c| *c = HlCache::default());
            assert_eq!(highlight(&code[..n], "rust", &th), grown[n - 1], "prefix {:?}", &code[..n]);
        }
    }
}
