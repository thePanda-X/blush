//! Conversation model: scrollback entries and session state, plus the
//! reducer that applies ACP `session/update` notifications.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub enum ToolContent {
    Text(String),
    Diff { path: String, old: Option<String>, new: String },
    Terminal(String),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct ToolCall {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub status: ToolStatus,
    pub content: Vec<ToolContent>,
    pub raw_input: Value,
    pub locations: Vec<String>,
    /// First line number reported by the agent (for diff gutters).
    pub line: Option<u64>,
    pub started: Instant,
    pub ended: Option<Duration>,
    /// Calls a subagent made while running this (`Agent`/`Task`) call, oldest
    /// first. The adapter stamps them with `_meta.claudeCode.parentToolUseId`.
    pub children: Vec<ToolCall>,
}

impl ToolCall {
    pub fn new(id: String) -> ToolCall {
        ToolCall {
            id,
            title: String::new(),
            kind: "other".into(),
            status: ToolStatus::Pending,
            content: vec![],
            raw_input: Value::Null,
            locations: vec![],
            line: None,
            started: Instant::now(),
            ended: None,
            children: vec![],
        }
    }
}

/// The tool call a subagent made it under, if any.
fn parent_tool_use_id(u: &Value) -> Option<String> {
    u.get("_meta")?
        .get("claudeCode")?
        .get("parentToolUseId")?
        .as_str()
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Debug)]
pub struct PlanItem {
    pub content: String,
    pub status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
    Success,
}

#[derive(Clone, Debug)]
pub enum Block {
    Welcome,
    /// `tag` notes a per-turn override, e.g. "haiku" or "max effort".
    User { text: String, queued: bool, tag: Option<String> },
    Agent { text: String },
    Thought { text: String, started: Instant, ended: Option<Duration> },
    Tool(ToolCall),
    Plan(Vec<PlanItem>),
    Notice { level: Level, text: String },
    /// End-of-turn marker for cancelled / failed turns.
    TurnEnd { reason: String },
    /// A `/btw` side question, answered in a throwaway fork of the session.
    Aside { question: String, answer: String, started: Instant, ended: Option<Duration>, failed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    Collapsed,
    Expanded,
}

/// Source of [`Entry::uid`]: unique for the life of the process.
static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Entry {
    /// Stable identity, kept when entries move (queued prompts) or others are
    /// removed; the web view syncs by it.
    pub uid: u64,
    pub block: Block,
    pub time: DateTime<Local>,
    pub fold: Fold,
    /// Bumped on every content change (cache key).
    pub rev: u64,
    pub cache: std::cell::RefCell<Option<RenderCache>>,
    /// Compact mode: whether the group this entry anchors is expanded.
    pub group_open: bool,
    /// Show a response's markdown source instead of rendering it.
    pub raw: bool,
    /// Streamed text revealed so far (bytes), while it trickles in; `None`
    /// once it has caught up.
    pub shown: Option<usize>,
    /// Fold state at the last draw, and when it last opened (expand animation).
    pub fold_seen: std::cell::Cell<Fold>,
    pub unfolded_at: std::cell::Cell<Option<Instant>>,
    /// Rendered markdown of the finished blocks of a reply that is still
    /// growing, so each frame only renders what's new. Dropped at turn end.
    pub md_checkpoint: std::cell::RefCell<Option<crate::markdown::Checkpoint>>,
    /// Links and code blocks found in the rendered lines it holds (compared
    /// by pointer), so drawing doesn't scan them again every frame.
    pub decor: std::cell::RefCell<Option<(std::rc::Rc<Vec<ratatui::text::Line<'static>>>, std::rc::Rc<Decor>)>>,
}

/// Where the clickable parts of an entry's rendered lines are.
#[derive(Default)]
pub struct Decor {
    pub links: Vec<crate::links::Hit>,
    /// Rows of each code block, and its language.
    pub code: Vec<(std::ops::Range<usize>, String)>,
}

#[allow(dead_code)]
pub struct RenderCache {
    pub width: u16,
    pub rev: u64,
    pub fold: Fold,
    pub selected: bool,
    pub lines: std::rc::Rc<Vec<ratatui::text::Line<'static>>>,
}

impl Entry {
    pub fn new(block: Block) -> Entry {
        let fold = match &block {
            Block::Thought { .. } => Fold::Collapsed,
            Block::Tool(_) => Fold::Collapsed,
            _ => Fold::Expanded,
        };
        let uid = NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Entry {
            uid,
            block,
            time: Local::now(),
            fold,
            rev: 0,
            cache: Default::default(),
            group_open: false,
            raw: false,
            shown: None,
            fold_seen: std::cell::Cell::new(fold),
            unfolded_at: std::cell::Cell::new(None),
            md_checkpoint: Default::default(),
            decor: Default::default(),
        }
    }

    pub fn touch(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn foldable(&self) -> bool {
        match &self.block {
            Block::Thought { text, .. } => !text.trim().is_empty(),
            Block::Tool(t) => !t.content.is_empty() || !t.raw_input.is_null() || !t.children.is_empty(),
            Block::Plan(_) => true,
            _ => false,
        }
    }

    /// How far (0..1) a tool or thought is through its finish flash, if it
    /// finished very recently.
    pub fn settling(&self) -> Option<f32> {
        const FLASH: Duration = Duration::from_millis(700);
        let (started, ended) = match &self.block {
            Block::Thought { started, ended: Some(d), .. } => (*started, *d),
            Block::Tool(t) if !matches!(t.status, ToolStatus::Pending | ToolStatus::Running) => (t.started, t.ended?),
            _ => return None,
        };
        let since = started.elapsed().checked_sub(ended)?;
        (since < FLASH).then(|| since.as_secs_f32() / FLASH.as_secs_f32())
    }

    /// The part of a streamed response or thought revealed so far.
    pub fn visible<'a>(&self, text: &'a str) -> &'a str {
        match self.shown {
            Some(n) if n < text.len() => &text[..n],
            _ => text,
        }
    }

    /// The markdown this entry renders, if it renders markdown (Claude's
    /// replies and /btw answers): what code blocks and links are found in.
    pub fn markdown(&self) -> Option<&str> {
        match &self.block {
            Block::Agent { text } if !self.raw => Some(self.visible(text)),
            Block::Aside { answer, .. } => Some(answer.trim()),
            _ => None,
        }
    }

    pub fn is_live(&self) -> bool {
        match &self.block {
            Block::Thought { ended, .. } => ended.is_none(),
            Block::Tool(t) => matches!(t.status, ToolStatus::Pending | ToolStatus::Running),
            Block::Aside { ended, .. } => ended.is_none(),
            _ => false,
        }
    }

    /// Plain-text content (for copy / export / viewer).
    pub fn plain_text(&self) -> String {
        match &self.block {
            Block::Welcome => String::new(),
            Block::User { text, .. } => text.clone(),
            Block::Agent { text } => text.clone(),
            Block::Thought { text, .. } => text.clone(),
            Block::Tool(t) => {
                let mut s = t.title.clone();
                if !t.children.is_empty() {
                    s.push_str("
");
                    for c in &t.children {
                        let mark = match c.status {
                            ToolStatus::Done => "✓",
                            ToolStatus::Failed => "✗",
                            _ => "…",
                        };
                        s.push_str(&format!("
{mark} {}", c.title.lines().next().unwrap_or("")));
                    }
                }
                for c in &t.content {
                    s.push_str("\n\n");
                    match c {
                        ToolContent::Text(x) | ToolContent::Terminal(x) => s.push_str(x),
                        ToolContent::Diff { path, old, new } => {
                            s.push_str(&unified_diff(path, old.as_deref().unwrap_or(""), new))
                        }
                    }
                }
                s
            }
            Block::Plan(items) => items
                .iter()
                .map(|i| format!("[{}] {}", if i.status == "completed" { "x" } else { " " }, i.content))
                .collect::<Vec<_>>()
                .join("\n"),
            Block::Notice { text, .. } => text.clone(),
            Block::TurnEnd { reason } => reason.clone(),
            Block::Aside { question, answer, .. } => format!("btw: {question}

{answer}"),
        }
    }
}

/// Whether a tool call changes files (an edit, a move, or anything with a diff).
pub fn is_edit(t: &ToolCall) -> bool {
    matches!(t.kind.as_str(), "edit" | "delete" | "move") || t.content.iter().any(|c| matches!(c, ToolContent::Diff { .. }))
}

pub fn unified_diff(path: &str, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

#[derive(Clone, Debug, Default)]
pub struct ModeInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub category: String,
    pub current: String,
    /// (value, name, description)
    pub options: Vec<(String, String, String)>,
}

impl ConfigOption {
    pub fn current_name(&self) -> String {
        self.options
            .iter()
            .find(|o| o.0 == self.current)
            .map(|o| o.1.clone())
            .unwrap_or_else(|| self.current.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub struct AgentCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

#[derive(Default)]
pub struct Session {
    pub id: Option<String>,
    pub modes: Vec<ModeInfo>,
    pub mode: String,
    pub config: Vec<ConfigOption>,
    /// Legacy `models` field (session/set_model).
    pub models: Vec<ModeInfo>,
    pub model: String,
    pub commands: Vec<AgentCommand>,
    pub title: Option<String>,
    pub used: u64,
    pub size: u64,
    pub cost: Option<f64>,
}

#[allow(dead_code)]
impl Session {
    pub fn option(&self, id: &str) -> Option<&ConfigOption> {
        self.config.iter().find(|o| o.id == id || o.category == id)
    }

    pub fn mode_name(&self) -> String {
        short_mode(&self.mode).to_string()
    }

    pub fn model_label(&self) -> String {
        let mut model = if let Some(o) = self.option("model") {
            match o.options.iter().find(|x| x.0 == o.current) {
                // The "default" entry names the concrete model in its description.
                Some((v, _, desc)) if v == "default" && !desc.is_empty() && desc.len() < 32 => desc.clone(),
                Some((_, name, _)) => name.clone(),
                None => o.current.clone(),
            }
        } else if let Some(m) = self.models.iter().find(|m| m.id == self.model) {
            m.name.clone()
        } else if !self.model.is_empty() {
            self.model.clone()
        } else {
            "Claude".into()
        };
        if !model.to_lowercase().starts_with("claude") && !model.contains('-') {
            model = format!("Claude {model}");
        }
        if self.option("fast").is_some_and(|f| f.current == "on" || f.current == "true") {
            model.push_str(" ⚡");
        }
        match self.option("effort") {
            Some(e) if !e.current.is_empty() && e.current != "default" => {
                format!("{model} ({})", e.current_name().to_lowercase())
            }
            _ => model,
        }
    }

    pub fn apply_new_session(&mut self, res: &Value) {
        if let Some(id) = res.get("sessionId").and_then(|v| v.as_str()) {
            self.id = Some(id.to_string());
        }
        if let Some(m) = res.get("modes") {
            self.apply_modes(m);
        }
        if let Some(m) = res.get("models") {
            self.models = m
                .get("availableModels")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|m| ModeInfo {
                            id: s(m, "modelId"),
                            name: s(m, "name"),
                            description: s(m, "description"),
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.model = s(m, "currentModelId");
        }
        if let Some(c) = res.get("configOptions") {
            self.apply_config(c);
        }
    }

    fn apply_modes(&mut self, m: &Value) {
        if let Some(a) = m.get("availableModes").and_then(|v| v.as_array()) {
            self.modes = a
                .iter()
                .map(|m| ModeInfo { id: s(m, "id"), name: s(m, "name"), description: s(m, "description") })
                .collect();
        }
        if let Some(c) = m.get("currentModeId").and_then(|v| v.as_str()) {
            self.mode = c.to_string();
        }
    }

    pub fn apply_config(&mut self, c: &Value) {
        let Some(arr) = c.as_array() else { return };
        self.config = arr
            .iter()
            .map(|o| {
                let mut options = Vec::new();
                if let Some(opts) = o.get("options").and_then(|v| v.as_array()) {
                    for op in opts {
                        // Options may be grouped: {group, name, options: [...]}
                        if let Some(inner) = op.get("options").and_then(|v| v.as_array()) {
                            for i in inner {
                                options.push((s(i, "value"), s(i, "name"), s(i, "description")));
                            }
                        } else {
                            options.push((s(op, "value"), s(op, "name"), s(op, "description")));
                        }
                    }
                }
                let current = match o.get("currentValue") {
                    Some(Value::String(v)) => v.clone(),
                    Some(Value::Bool(b)) => if *b { "on".into() } else { "off".into() },
                    Some(v) if !v.is_null() => v.to_string(),
                    _ => String::new(),
                };
                ConfigOption {
                    id: s(o, "id"),
                    name: s(o, "name"),
                    category: s(o, "category"),
                    current,
                    options,
                }
            })
            .collect();
        if let Some(mode) = self.option("mode").cloned() {
            if !mode.current.is_empty() {
                self.mode = mode.current.clone();
            }
            if self.modes.is_empty() {
                self.modes = mode
                    .options
                    .iter()
                    .map(|(v, n, d)| ModeInfo { id: v.clone(), name: n.clone(), description: d.clone() })
                    .collect();
            }
        }
    }
}

pub fn short_mode(id: &str) -> &str {
    match id {
        "bypassPermissions" => "always-approve",
        "default" => "ask",
        "acceptEdits" => "accept-edits",
        "plan" => "plan",
        "auto" => "auto",
        "dontAsk" => "dont-ask",
        other => other,
    }
}

pub fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

pub fn content_text(c: &Value) -> Option<String> {
    match c.get("type").and_then(|t| t.as_str()) {
        Some("text") => c.get("text").and_then(|t| t.as_str()).map(str::to_owned),
        Some("resource_link") => Some(format!("@{}", s(c, "name"))),
        Some("resource") => c
            .get("resource")
            .and_then(|r| r.get("uri"))
            .and_then(|u| u.as_str())
            .map(|u| format!("@{}", u.rsplit('/').next().unwrap_or(u))),
        Some("image") => Some("[image]".into()),
        _ => None,
    }
}

/// What a reducer step did, so the UI can react (titles, notices...).
#[derive(Debug, Default)]
pub struct Effects {
    pub title_changed: bool,
    pub output_chars: usize,
    pub mode_changed: bool,
}

pub struct Transcript {
    pub entries: Vec<Entry>,
    pub tool_index: HashMap<String, usize>,
    /// Subagent calls: their id -> the id of the top-level call (in
    /// `tool_index`) they are nested under. Later updates to a call can lose
    /// the parent stamp, so they are routed by this.
    pub child_parent: HashMap<String, String>,
    /// Index of the plan entry for the current turn.
    pub plan_entry: Option<usize>,
    /// When the agent last produced something (thought timing).
    pub last_activity: Instant,
    pub show_thinking: bool,
    pub expand_thinking: bool,
    /// Density "detailed": new tool calls start expanded.
    pub expand_tools: bool,
    /// Density "diff focus": edits stay out of compact groups, so their diffs show.
    pub diff_focus: bool,
    /// Replaying a `/usage` exchange blush ran in the background: skip it.
    pub skipping_usage: bool,
    /// Reveal streamed text gradually (live turns; not history replays).
    pub animate_stream: bool,
    /// Background work the adapter reports as async tasks (shells, monitors,
    /// workflows, turns Claude starts on its own), oldest first.
    pub bg: Vec<BgTask>,
    /// Whether the adapter has reported any async task (it does only when
    /// blush declares the `asyncTasks` capability and the adapter supports it).
    pub bg_seen: bool,
}

/// One background task, from `async_task_spawned` / `_progress` / `_state_update`.
#[derive(Debug, Clone)]
pub struct BgTask {
    pub id: String,
    pub tool_call_id: Option<String>,
    /// `shell`, `monitor`, `workflow`, `turn`, `task`, ...
    pub kind: String,
    pub name: String,
    pub description: String,
    pub summary: Option<String>,
    pub output_file: Option<std::path::PathBuf>,
    /// `running`, `paused`, `completed`, `failed` or `stopped`.
    pub state: String,
    pub can_stop: bool,
    pub started: Instant,
    pub ended: Option<Instant>,
}

impl BgTask {
    pub fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "paused")
    }

    /// How long it ran (or has been running).
    pub fn elapsed(&self) -> Duration {
        self.ended.unwrap_or_else(Instant::now).saturating_duration_since(self.started)
    }
}

impl Transcript {
    pub fn new() -> Transcript {
        Transcript {
            entries: vec![],
            tool_index: HashMap::new(),
            child_parent: HashMap::new(),
            plan_entry: None,
            last_activity: Instant::now(),
            show_thinking: true,
            expand_thinking: false,
            expand_tools: false,
            diff_focus: false,
            skipping_usage: false,
            animate_stream: false,
            bg: vec![],
            bg_seen: false,
        }
    }

    /// The command a background task's tool call ran, if it was a Bash call.
    pub fn bg_command(&self, task: &BgTask) -> Option<String> {
        let idx = *self.tool_index.get(task.tool_call_id.as_deref()?)?;
        let Block::Tool(t) = &self.entries.get(idx)?.block else { return None };
        t.raw_input.get("command").and_then(|c| c.as_str()).map(str::to_owned)
    }

    /// One line naming a background task: its description, else its command.
    pub fn bg_label(&self, task: &BgTask) -> String {
        let cmd = || self.bg_command(task).map(|c| c.lines().next().unwrap_or("").to_string());
        if !task.description.trim().is_empty() {
            task.description.lines().next().unwrap_or("").to_string()
        } else {
            cmd().unwrap_or_else(|| task.name.clone())
        }
    }

    fn apply_async_task(&mut self, kind: &str, u: &Value) {
        let id = s(u, "asyncTaskId");
        if id.is_empty() {
            return;
        }
        self.bg_seen = true;
        let opt = |k: &str| u.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_owned);
        let pos = match self.bg.iter().position(|t| t.id == id) {
            Some(i) => i,
            None => {
                self.bg.push(BgTask {
                    id: id.clone(),
                    tool_call_id: None,
                    kind: "task".into(),
                    name: String::new(),
                    description: String::new(),
                    summary: None,
                    output_file: None,
                    state: "running".into(),
                    can_stop: false,
                    started: Instant::now(),
                    ended: None,
                });
                // Keep the list bounded: drop the oldest finished tasks.
                while self.bg.len() > 200 {
                    match self.bg.iter().position(|t| !t.running()) {
                        Some(i) => self.bg.remove(i),
                        None => break,
                    };
                }
                self.bg.iter().position(|t| t.id == id).unwrap_or(self.bg.len() - 1)
            }
        };
        let t = &mut self.bg[pos];
        if kind == "async_task_spawned" {
            if let Some(v) = opt("taskType") {
                t.kind = v;
            }
            if let Some(v) = opt("name") {
                t.name = v;
            }
            t.can_stop = u.get("canStop").and_then(|v| v.as_bool()).unwrap_or(false);
        }
        if let Some(v) = opt("description") {
            t.description = v;
        }
        if let Some(v) = opt("summary") {
            t.summary = Some(v);
        }
        if let Some(v) = opt("outputFilePath") {
            t.output_file = Some(std::path::PathBuf::from(v));
        }
        if let Some(v) = opt("toolCallId") {
            t.tool_call_id = Some(v);
        }
        if kind == "async_task_state_update" {
            if let Some(v) = opt("state") {
                t.state = v;
                if t.running() {
                    t.ended = None;
                } else {
                    t.ended.get_or_insert_with(Instant::now);
                }
            }
        }
    }

    pub fn push(&mut self, block: Block) -> usize {
        self.close_thoughts();
        // Text only streams into the last entry: the one before is done growing.
        if let Some(prev) = self.entries.last_mut().filter(|e| !matches!(e.block, Block::Aside { ended: None, .. })) {
            prev.md_checkpoint.get_mut().take();
        }
        let mut e = Entry::new(block);
        if matches!(e.block, Block::Thought { .. }) && self.expand_thinking {
            e.fold = Fold::Expanded;
        }
        if matches!(e.block, Block::Tool(_)) && self.expand_tools {
            e.fold = Fold::Expanded;
        }
        self.entries.push(e);
        self.entries.len() - 1
    }

    pub fn notice(&mut self, level: Level, text: impl Into<String>) {
        self.push(Block::Notice { level, text: text.into() });
    }

    pub fn close_thoughts(&mut self) {
        if let Some(e) = self.entries.last_mut() {
            if let Block::Thought { started, ended, .. } = &mut e.block {
                if ended.is_none() {
                    *ended = Some(started.elapsed());
                    e.touch();
                }
            }
        }
    }

    /// Compact-mode groups: maximal runs of visible tool calls and thinking
    /// blocks with at least two members, as (first member, last member + 1).
    /// Hidden thinking blocks neither count nor break a run.
    pub fn groups(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut run: Option<(usize, usize, usize)> = None; // (first, last, count)
        for (i, e) in self.entries.iter().enumerate() {
            let thought = matches!(e.block, Block::Thought { .. });
            if thought && !self.show_thinking {
                continue;
            }
            let groupable_tool = matches!(&e.block, Block::Tool(t) if !(self.diff_focus && is_edit(t)));
            if thought || groupable_tool {
                run = Some(match run {
                    Some((first, _, n)) => (first, i, n + 1),
                    None => (i, i, 1),
                });
            } else if let Some((first, last, n)) = run.take() {
                if n >= 2 {
                    out.push((first, last + 1));
                }
            }
        }
        if let Some((first, last, n)) = run {
            if n >= 2 {
                out.push((first, last + 1));
            }
        }
        out
    }

    /// The most recent plan (Claude Code's todo list), if any.
    pub fn latest_plan(&self) -> Option<&[PlanItem]> {
        self.entries.iter().rev().find_map(|e| match &e.block {
            Block::Plan(items) if !items.is_empty() => Some(items.as_slice()),
            _ => None,
        })
    }

    /// Members of a group that are actually shown (skips hidden thinking).
    pub fn group_members(&self, (start, end): (usize, usize)) -> Vec<&Entry> {
        self.entries[start..end]
            .iter()
            .filter(|e| match &e.block {
                Block::Thought { .. } => self.show_thinking,
                Block::Tool(t) => !(self.diff_focus && is_edit(t)),
                _ => false,
            })
            .collect()
    }

    pub fn begin_turn(&mut self) {
        self.last_activity = Instant::now();
        self.plan_entry = None;
        self.skipping_usage = false;
    }

    /// Mark any still-running tools as finished (turn ended / cancelled).
    pub fn end_turn(&mut self, cancelled: bool) {
        self.close_thoughts();
        for e in self.entries.iter_mut() {
            e.md_checkpoint.get_mut().take();
            if let Block::Tool(t) = &mut e.block {
                // blush's own `!` commands run independently of turns.
                if t.id.starts_with("blush:") {
                    continue;
                }
                if matches!(t.status, ToolStatus::Pending | ToolStatus::Running) {
                    t.status = if cancelled { ToolStatus::Failed } else { ToolStatus::Done };
                    t.ended.get_or_insert(t.started.elapsed());
                    e.rev += 1;
                }
            }
        }
    }

    fn append_text(&mut self, agent: bool, text: &str) -> usize {
        let animate = self.animate_stream;
        if let Some(e) = self.entries.last_mut() {
            let t = match (&mut e.block, agent) {
                (Block::Agent { text: t }, true) => Some(t),
                (Block::Thought { text: t, ended: None, .. }, false) => Some(t),
                _ => None,
            };
            if let Some(t) = t {
                if animate && e.shown.is_none() {
                    e.shown = Some(t.len());
                }
                t.push_str(text);
                e.touch();
                return text.len();
            }
        }
        if agent {
            if text.trim().is_empty() {
                return 0;
            }
            self.push(Block::Agent { text: text.trim_start_matches('\n').to_string() });
        } else {
            self.push(Block::Thought { text: text.to_string(), started: self.last_activity, ended: None });
        }
        if animate {
            if let Some(e) = self.entries.last_mut() {
                e.shown = Some(0);
            }
        }
        text.len()
    }

    /// Advance the streamed-text reveal one tick. True when anything moved.
    pub fn reveal_tick(&mut self) -> bool {
        let mut moved = false;
        let len = self.entries.len();
        for (i, e) in self.entries.iter_mut().enumerate() {
            let Some(n) = e.shown else { continue };
            let text = match &e.block {
                Block::Agent { text } | Block::Thought { text, .. } => text.as_str(),
                _ => "",
            };
            // Only the tail of the transcript animates; older text just shows.
            if n >= text.len() || i + 12 < len {
                e.shown = None;
                moved = true;
                continue;
            }
            let backlog = text[n..].chars().count();
            let step = crate::anim::reveal_step(backlog);
            let next = text[n..].char_indices().nth(step).map(|(i, _)| n + i).unwrap_or(text.len());
            // No `touch()`: rev tracks content (web sync, caches); the renderer
            // skips its cache while `shown` is set.
            e.shown = if next >= text.len() { None } else { Some(next) };
            moved = true;
        }
        moved
    }

    pub fn apply_update(&mut self, session: &mut Session, u: &Value) -> Effects {
        let mut fx = Effects::default();
        let kind = u.get("sessionUpdate").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(
            kind,
            "agent_thought_chunk"
                | "usage_update"
                | "available_commands_update"
                | "session_info_update"
                | "async_task_spawned"
                | "async_task_progress"
                | "async_task_state_update"
        ) {
            self.last_activity = Instant::now();
        }
        if kind == "user_message_chunk" {
            let t = u.get("content").and_then(content_text).unwrap_or_default();
            self.skipping_usage = t.trim() == "/usage";
            if self.skipping_usage {
                return fx;
            }
        } else if self.skipping_usage && matches!(kind, "agent_message_chunk" | "agent_thought_chunk") {
            return fx;
        }
        match kind {
            "agent_message_chunk" => {
                if let Some(t) = u.get("content").and_then(content_text) {
                    fx.output_chars += self.append_text(true, &t);
                }
            }
            "agent_thought_chunk" => {
                if let Some(t) = u.get("content").and_then(content_text) {
                    fx.output_chars += self.append_text(false, &t);
                }
            }
            "user_message_chunk" => {
                if let Some(t) = u.get("content").and_then(content_text) {
                    if let Some(Entry { block: Block::User { text, .. }, rev, .. }) = self.entries.last_mut() {
                        text.push_str(&t);
                        *rev += 1;
                    } else {
                        self.push(Block::User { text: t, queued: false, tag: None });
                    }
                }
            }
            "tool_call" | "tool_call_update" => {
                let id = s(u, "toolCallId");
                if self.merge_child(&id, u) {
                    return fx;
                }
                if let Some(&idx) = self.tool_index.get(&id) {
                    self.merge_tool(idx, u);
                } else if kind == "tool_call" {
                    let mut t = ToolCall::new(id.clone());
                    merge_tool_fields(&mut t, u);
                    if let Some(t) = self.adopt(u, t) {
                        let idx = self.push(Block::Tool(t));
                        self.tool_index.insert(id, idx);
                    }
                }
            }
            "async_task_spawned" | "async_task_progress" | "async_task_state_update" => {
                self.apply_async_task(kind, u);
            }
            "plan" => {
                let items: Vec<PlanItem> = u
                    .get("entries")
                    .and_then(|e| e.as_array())
                    .map(|a| {
                        a.iter()
                            .map(|i| PlanItem { content: s(i, "content"), status: s(i, "status") })
                            .collect()
                    })
                    .unwrap_or_default();
                match self.plan_entry {
                    Some(idx) if idx < self.entries.len() => {
                        self.entries[idx].block = Block::Plan(items);
                        self.entries[idx].touch();
                    }
                    _ => {
                        let idx = self.push(Block::Plan(items));
                        self.plan_entry = Some(idx);
                    }
                }
            }
            "available_commands_update" => {
                session.commands = u
                    .get("availableCommands")
                    .and_then(|c| c.as_array())
                    .map(|a| {
                        a.iter()
                            .map(|c| AgentCommand {
                                name: s(c, "name"),
                                description: s(c, "description"),
                                hint: c
                                    .get("input")
                                    .and_then(|i| i.get("hint"))
                                    .and_then(|h| h.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
            "current_mode_update" => {
                let m = s(u, "currentModeId");
                if !m.is_empty() {
                    session.mode = m;
                    fx.mode_changed = true;
                }
            }
            "config_option_update" => {
                if let Some(c) = u.get("configOptions") {
                    let before = session.mode.clone();
                    session.apply_config(c);
                    fx.mode_changed = before != session.mode;
                }
            }
            "usage_update" => {
                if let Some(v) = u.get("used").and_then(|v| v.as_u64()) {
                    session.used = v;
                }
                if let Some(v) = u.get("size").and_then(|v| v.as_u64()) {
                    session.size = v;
                }
                if let Some(c) = u.get("cost").and_then(|c| c.get("amount")).and_then(|a| a.as_f64()) {
                    session.cost = Some(c);
                }
            }
            "session_info_update" => {
                if let Some(t) = u.get("title").and_then(|t| t.as_str()) {
                    session.title = Some(t.to_string());
                    fx.title_changed = true;
                }
            }
            "notice" => {
                let sev = s(u, "severity");
                let title = s(u, "title");
                let desc = s(u, "description");
                let text = match (title.is_empty(), desc.is_empty()) {
                    (false, false) => format!("{title}: {desc}"),
                    (false, true) => title,
                    _ => desc,
                };
                if !text.is_empty() {
                    let level = match sev.as_str() {
                        "error" => Level::Error,
                        "warning" => Level::Warn,
                        _ => Level::Info,
                    };
                    self.notice(level, text);
                }
            }
            "compaction_update" => {
                let state = s(u, "state");
                if state == "started" || state == "in_progress" {
                    self.notice(Level::Info, "Compacting conversation…");
                } else if state == "completed" {
                    self.notice(Level::Success, "Conversation compacted");
                }
            }
            _ => {}
        }
        fx
    }

    /// Nest a new call under the subagent call it came from. Hands it back
    /// if it has no parent blush knows, so it goes top-level.
    fn adopt(&mut self, u: &Value, child: ToolCall) -> Option<ToolCall> {
        let Some(parent) = parent_tool_use_id(u) else { return Some(child) };
        // A subagent's subagent nests under the outermost call.
        let top = self.child_parent.get(&parent).cloned().unwrap_or(parent);
        let Some(Entry { block: Block::Tool(t), rev, .. }) = self.tool_index.get(&top).and_then(|&i| self.entries.get_mut(i)) else {
            return Some(child);
        };
        self.child_parent.insert(child.id.clone(), top);
        t.children.push(child);
        *rev = rev.wrapping_add(1);
        None
    }

    /// Apply an update to a nested subagent call. False if `id` isn't one.
    fn merge_child(&mut self, id: &str, u: &Value) -> bool {
        let Some(top) = self.child_parent.get(id) else { return false };
        let Some(&idx) = self.tool_index.get(top) else { return false };
        let Some(e) = self.entries.get_mut(idx) else { return false };
        let Block::Tool(t) = &mut e.block else { return false };
        if let Some(c) = t.children.iter_mut().find(|c| c.id == id) {
            merge_tool_fields(c, u);
            e.touch();
        }
        true
    }

    fn merge_tool(&mut self, idx: usize, u: &Value) {
        if let Some(e) = self.entries.get_mut(idx) {
            if let Block::Tool(t) = &mut e.block {
                merge_tool_fields(t, u);
                e.touch();
            }
        }
    }
}

fn merge_tool_fields(t: &mut ToolCall, u: &Value) {
    if let Some(v) = u.get("title").and_then(|v| v.as_str()) {
        t.title = v.to_string();
    }
    if let Some(v) = u.get("kind").and_then(|v| v.as_str()) {
        t.kind = v.to_string();
    }
    if let Some(v) = u.get("status").and_then(|v| v.as_str()) {
        t.status = match v {
            "pending" => ToolStatus::Pending,
            "in_progress" => ToolStatus::Running,
            "completed" => ToolStatus::Done,
            "failed" => ToolStatus::Failed,
            _ => t.status,
        };
        if matches!(t.status, ToolStatus::Done | ToolStatus::Failed) && t.ended.is_none() {
            t.ended = Some(t.started.elapsed());
        }
    }
    if let Some(v) = u.get("rawInput") {
        if !v.is_null() {
            t.raw_input = v.clone();
        }
    }
    if let Some(locs) = u.get("locations").and_then(|v| v.as_array()) {
        t.locations = locs.iter().map(|l| s(l, "path")).filter(|p| !p.is_empty()).collect();
        if let Some(l) = locs.first().and_then(|l| l.get("line")).and_then(|l| l.as_u64()) {
            t.line = Some(l);
        }
    }
    if let Some(arr) = u.get("content").and_then(|v| v.as_array()) {
        let mut content = Vec::new();
        for c in arr {
            match c.get("type").and_then(|t| t.as_str()) {
                Some("content") => {
                    if let Some(text) = c.get("content").and_then(content_text) {
                        content.push(ToolContent::Text(text));
                    }
                }
                Some("diff") => content.push(ToolContent::Diff {
                    path: s(c, "path"),
                    old: c.get("oldText").and_then(|v| v.as_str()).map(str::to_owned),
                    new: s(c, "newText"),
                }),
                Some("terminal") => content.push(ToolContent::Terminal(String::new())),
                _ => {}
            }
        }
        t.content = content;
    }
    // Claude adapter: live terminal output in _meta.
    if let Some(meta) = u.get("_meta") {
        let out = meta
            .get("terminal_output")
            .and_then(|o| o.get("data").or(Some(o)))
            .and_then(|d| d.as_str());
        if let Some(o) = out {
            t.content.retain(|c| !matches!(c, ToolContent::Terminal(_)));
            t.content.push(ToolContent::Terminal(o.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn groups_runs_of_tools_and_thoughts() {
        let mut t = Transcript::new();
        let mut s = Session::default();
        let thought = |text: &str| json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":text}});
        let msg = |text: &str| json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}});
        let tool = |id: &str| json!({"sessionUpdate":"tool_call","toolCallId":id,"title":"Read a.txt","kind":"read"});
        t.push(Block::User { text: "go".into(), queued: false, tag: None }); // 0
        t.apply_update(&mut s, &thought("plan")); // 1
        t.apply_update(&mut s, &tool("a")); // 2
        t.apply_update(&mut s, &tool("b")); // 3
        t.apply_update(&mut s, &msg("Halfway.")); // 4
        t.apply_update(&mut s, &tool("c")); // 5 (alone: not grouped)
        t.apply_update(&mut s, &msg("Then")); // 6
        t.apply_update(&mut s, &thought("x")); // 7
        t.apply_update(&mut s, &tool("d")); // 8
        assert_eq!(t.groups(), vec![(1, 4), (7, 9)]);
        // With thinking hidden, the second run is a lone tool and the first starts at the tool.
        t.show_thinking = false;
        assert_eq!(t.groups(), vec![(2, 4)]);
        assert_eq!(t.group_members((1, 4)).len(), 2);
    }

    #[test]
    fn chunks_merge_and_tools_update() {
        let mut t = Transcript::new();
        let mut s = Session::default();
        t.apply_update(&mut s, &json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hmm"}}));
        t.apply_update(&mut s, &json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hel"}}));
        t.apply_update(&mut s, &json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"lo"}}));
        assert_eq!(t.entries.len(), 2);
        assert!(matches!(&t.entries[0].block, Block::Thought { ended: Some(_), .. }));
        assert!(matches!(&t.entries[1].block, Block::Agent { text } if text == "Hello"));
        t.apply_update(&mut s, &json!({"sessionUpdate":"tool_call","toolCallId":"a","title":"ls","kind":"execute","status":"pending"}));
        t.apply_update(&mut s, &json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed","content":[{"type":"content","content":{"type":"text","text":"out"}}]}));
        let Block::Tool(tc) = &t.entries[2].block else { panic!() };
        assert_eq!(tc.status, ToolStatus::Done);
        assert_eq!(tc.content.len(), 1);
    }

    fn sub(update: &str, id: &str, parent: Option<&str>, extra: Value) -> Value {
        let mut u = json!({"sessionUpdate": update, "toolCallId": id});
        if let Some(p) = parent {
            u["_meta"] = json!({"claudeCode": {"parentToolUseId": p}});
        }
        for (k, v) in extra.as_object().unwrap() {
            u[k] = v.clone();
        }
        u
    }

    fn tool_at(t: &Transcript, i: usize) -> &ToolCall {
        let Block::Tool(tc) = &t.entries[i].block else { panic!("entry {i} isn't a tool") };
        tc
    }

    #[test]
    fn subagent_calls_nest_under_their_agent_call() {
        let mut t = Transcript::new();
        let mut s = Session::default();
        t.apply_update(&mut s, &sub("tool_call", "agent", None, json!({"title": "Explore the repo", "kind": "think", "status": "in_progress"})));
        t.apply_update(&mut s, &sub("tool_call", "r1", Some("agent"), json!({"title": "Read a.rs", "kind": "read"})));
        t.apply_update(&mut s, &sub("tool_call", "g1", Some("agent"), json!({"title": "grep foo", "kind": "search"})));
        // Later updates can lose the stamp; they still find their call.
        t.apply_update(&mut s, &sub("tool_call_update", "r1", None, json!({"status": "completed"})));
        t.apply_update(&mut s, &sub("tool_call_update", "g1", Some("agent"), json!({"status": "failed"})));

        assert_eq!(t.entries.len(), 1, "the subagent's calls stay out of the scrollback");
        let a = tool_at(&t, 0);
        let ids: Vec<_> = a.children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["r1", "g1"]);
        assert_eq!(a.children[0].status, ToolStatus::Done);
        assert_eq!(a.children[1].status, ToolStatus::Failed);
        assert!(t.entries[0].foldable());

        // The Agent call itself still updates normally.
        t.apply_update(&mut s, &sub("tool_call_update", "agent", None, json!({"status": "completed"})));
        assert_eq!(tool_at(&t, 0).status, ToolStatus::Done);
        assert!(t.entries[0].plain_text().contains("✓ Read a.rs"));
    }

    #[test]
    fn subagent_calls_of_a_nested_subagent_go_to_the_outer_call() {
        let mut t = Transcript::new();
        let mut s = Session::default();
        t.apply_update(&mut s, &sub("tool_call", "outer", None, json!({"title": "outer", "kind": "think"})));
        t.apply_update(&mut s, &sub("tool_call", "inner", Some("outer"), json!({"title": "inner", "kind": "think"})));
        t.apply_update(&mut s, &sub("tool_call", "x", Some("inner"), json!({"title": "Read x", "kind": "read"})));
        assert_eq!(t.entries.len(), 1);
        assert_eq!(tool_at(&t, 0).children.len(), 2);
    }

    #[test]
    fn calls_with_an_unknown_parent_stay_top_level() {
        let mut t = Transcript::new();
        let mut s = Session::default();
        t.apply_update(&mut s, &sub("tool_call", "x", Some("nobody"), json!({"title": "Read x", "kind": "read"})));
        t.apply_update(&mut s, &sub("tool_call_update", "x", Some("nobody"), json!({"status": "completed"})));
        assert_eq!(t.entries.len(), 1);
        assert_eq!(tool_at(&t, 0).status, ToolStatus::Done);
        assert!(tool_at(&t, 0).children.is_empty());
    }
}
