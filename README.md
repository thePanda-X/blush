<div align="center">

# blush

**A full-screen, mouse-driven terminal UI for Claude Code.**

Grok Build's look and feel, with Claude Code doing the work underneath, connected over the
[Agent Client Protocol](https://agentclientprotocol.com).

[![Rust 2024](https://img.shields.io/badge/rust-1.85%2B%20·%20edition%202024-f2b8cf?style=flat-square&logo=rust&logoColor=white&labelColor=1b1b1f)](https://www.rust-lang.org)
[![Node 20+](https://img.shields.io/badge/node-20%2B-f2b8cf?style=flat-square&logo=nodedotjs&logoColor=white&labelColor=1b1b1f)](https://nodejs.org)
[![Platforms](https://img.shields.io/badge/platforms-windows%20·%20macos%20·%20linux-f2b8cf?style=flat-square&labelColor=1b1b1f)](#install)
[![License](https://img.shields.io/badge/license-Apache--2.0-f2b8cf?style=flat-square&labelColor=1b1b1f)](#license)

[Install](#install) · [Usage](#usage) · [Web](#blush-web) · [Keys](#keyboard--mouse) · [Commands](#slash-commands) · [Power tools](#power-tools) · [Themes](#themes) · [Config](#configuration) · [How it works](#how-it-works)

</div>

> **Note:** I built blush for my own day-to-day use, so it follows my needs and habits, and things
> may change without warning. You're still welcome to try it, fork it, or borrow ideas from it.

<p align="center">
  <img src="docs/images/tui.png" alt="blush in a terminal: a finished turn with tool calls, an inline diff, and the prompt box" width="100%">
</p>

## Why blush?

- **Claude Code underneath.** blush talks ACP to
  [`@agentclientprotocol/claude-agent-acp`](https://www.npmjs.com/package/@agentclientprotocol/claude-agent-acp),
  which runs Claude Code through the Claude Agent SDK. You keep your models, your login,
  your `CLAUDE.md`, and your custom slash commands.
- **Built on Grok Build's stack:** Rust, ratatui, crossterm, tokio, syntect, pulldown-cmark, and similar.
  It's a single native binary that starts instantly.
- **A transcript you can browse.** You can fold any tool call, open it in a viewer, copy it,
  and jump from one turn to the next. Diffs show inline with line gutters, and code blocks
  are syntax-highlighted.
- **The mouse works.** Scroll with the wheel, click a block to select it, and click its header to fold it.
- **Gets out of your way.** Sessions start in `bypassPermissions` mode (shown as
  `always-approve`). Press `Shift+Tab` to switch to a stricter mode whenever you like.
- **Power tools built in.** A Time Machine that snapshots your files after every turn, `/commit`
  into Conventional Commits, meters for your subscription, context, and tokens, a spoken summary
  of each turn, and one-character prefixes that run a single turn on Haiku or at max effort.
- **Headless mode.** `blush -p "…"` streams the answer to stdout, so you can use it in scripts and pipes.
- **Five themes.** The default is a grey `#1b1b1f` canvas with a soft pink `#f2b8cf` accent.
- **Cross-platform.** It runs on Windows, macOS, and Linux. On Windows it launches the adapter
  with `node` directly, without going through `.cmd` shims.

## Requirements

| | |
|---|---|
| **Rust 1.85+** | Edition 2024. Only needed to build. |
| **Node.js 20+** | `node` and `npm` must be on your PATH. On first launch blush installs the ACP adapter into `~/.blush/adapter`. |
| **A Claude Code account** | If you aren't signed in, run `/login` inside blush, or `claude auth login` in a shell. |

## Install

```sh
git clone https://github.com/thePanda-X/blush.git
cd blush
make          # detects your OS, checks prerequisites, builds a release binary, installs it
blush
```

`make` installs into `~/.cargo/bin`, which rustup already adds to your PATH.

<details>
<summary><b>Platform notes and other make targets</b></summary>

<br>

- **Windows:** you need GNU Make (`choco install make` or `winget install GnuWin32.Make`).
  The recipes run in PowerShell. If the install folder isn't on your user PATH, `make` adds it.
- **macOS:** `make` clears the quarantine flag and ad-hoc signs the binary, so Gatekeeper
  doesn't kill it.
- **Without make:** `cargo install --path .`

| Target | What it does |
|---|---|
| `make` | Build and install (the default) |
| `make build` | Release build only |
| `make install BINDIR=/usr/local/bin` | Install somewhere else |
| `make uninstall` | Remove the installed binary |
| `make adapter` | Install or update the Claude Code ACP adapter ahead of time |
| `make check` | Check that cargo, node, npm, and claude are available |
| `make test` | Run the unit tests |
| `make clean` | `cargo clean` |

</details>

### Updates

blush keeps itself up to date. Each time you open it, it asks GitHub whether there's a newer
release. If there is, blush downloads the new binary, checks it, swaps it in place, and relaunches
with the same arguments. A full-screen progress animation runs while it works.

Prebuilt binaries cover Windows (x86_64), macOS, and Linux (x86_64 and arm64, glibc 2.35 or newer).
On other platforms, and on the `experimental` channel, blush fetches the source into `~/.blush/src`
and compiles it with cargo instead, which takes a few minutes.

- Press `Esc` during the download or compile to skip that update and open your current version.
- If anything fails, blush launches the version you already have. The details go to
  `~/.blush/logs/update.log`.
- Dev builds are never replaced automatically. That covers debug builds, builds from a dirty
  tree, and commits GitHub doesn't know about.
- Run `blush --update` to update right away, or `blush --no-update` (or `BLUSH_NO_UPDATE=1`) to skip
  the check for one run. To turn it off for good, set `update.auto = false`.
- Pick an update channel under **Update channel** in Settings (F2). `main` is the stable channel
  and follows releases. `experimental` follows every commit. It gets bigger features first, and
  they may break things. Switching takes effect on the next launch (or right away with
  `blush --update`), and that includes going back from `experimental` to `main`.

## Usage

```sh
blush                              # interactive TUI in the current directory
blush "fix the failing test"       # start with a prompt
blush -c                           # continue the most recent session here
blush -r                           # pick a session to resume
blush -r <session-id>              # resume a specific session
blush -p "summarize README.md"     # headless: stream the answer to stdout and exit
blush --cwd ../other-project       # run the agent in another directory
blush --mode plan --model sonnet --theme night
blush --no-mouse                   # keep your terminal's native selection
blush --update-adapter             # reinstall the latest Claude Code ACP adapter
blush --update                     # update blush itself to the latest version and exit
blush --no-update                  # skip the launch-time update check once
blush web up                       # start the web companion (see below)
```

When you quit, blush prints a `blush --resume <id>` line so you can return to the session later.

In headless mode (`-p`), the agent's text goes to **stdout** and tool activity goes to **stderr**.
That means `blush -p "…" > answer.md` saves only the answer.

## blush web

`blush web` lets you follow and drive your sessions from a browser, for example from your phone
while Claude works on your desktop.

```sh
blush web          # is it running, and where to open it
blush web up       # start the server in the background (prints links and a QR code)
blush web down     # stop it, along with any sessions it opened
```

`/web`, `/web up`, and `/web down` do the same from inside the TUI.

<p align="center">
  <img src="docs/images/web-desktop.png" alt="blush web on a desktop browser: a finished turn with a plan, an inline diff, and a highlighted code block" width="100%">
</p>

<p align="center">
  <img src="docs/images/web-phone-turn.png" alt="blush web on a phone: a finished turn" width="32%">
  &nbsp;
  <img src="docs/images/web-phone-permission.png" alt="blush web on a phone: a permission request with Allow, Always allow, and Reject" width="32%">
</p>

- **Attach to running sessions.** While the server is up, every blush TUI shares its session.
  Pick one under **Live** to watch it stream and to send prompts, stop a turn, answer
  permission requests and questions, or switch the model, effort, and permission mode. The
  terminal shows everything you do from the web, and the web shows everything you type in the terminal.
  **Detach** (or the back button on a phone) leaves the session running.
- **Open any other session.** **Recent** lists past sessions from every project. Opening one
  starts it on this machine without a terminal, and **New** starts a fresh one in a folder you
  choose. These sessions are tagged `web`, and **End session** stops them.
- **Browse the session's files.** The folder button in a session's header opens its working
  folder read-only: **Recently changed** lists the newest files first (handy for screenshots the
  agent saves), **All files** is a tree, and the viewer shows images, video, and highlighted code.
  Browsing stays inside the session's folder.
- **Shut the computer down.** The power button (bottom of the session list, or the session menu)
  turns this computer off after a 30-second countdown that any open browser can cancel. Set
  `web.power = false` to remove it.
- **Stays awake.** While the server runs, it keeps the computer from sleeping when idle, so
  a session you left running is still reachable later. The screen can still turn off, and closing a
  laptop's lid still does what your OS settings say. Set `web.keep_awake = false` to turn it off.
- **The same look.** The web app uses blush's themes, which follow `ui.theme` by default, and
  you can pick another one per browser.

Each machine has its own web password, set with `web.password`. If you leave it empty, blush
generates one the first time the server starts. To open a machine, browse to its address and
enter the password. Or use the link (or QR code) `blush web up` prints: the link carries the
password base64-encoded, so it isn't readable at a glance. This is encoding, not encryption.
Once you open the link, the password is kept in a cookie, so you can bookmark the plain address.

When Tailscale is running with MagicDNS, the first link and the QR code use this machine's
tailnet name (`box.tail1234.ts.net`). Without it, they use the Tailscale IP, then LAN addresses.

```sh
blush web password              # show it
blush web password <new>        # set your own (at least 4 characters)
blush web password --generate   # replace it with a random one
```

`/web password` does the same from the TUI, and the **Web password** row in Settings (F2)
generates a new one. A running server switches to the new password straight away, and
browsers signed in with the old one have to sign in again.

> **Security.** Anyone with the link can run Claude Code on this computer, with your
> permissions. The server listens on your local network over plain HTTP. Use it on a network
> you trust (or over a VPN such as Tailscale), or set `web.bind = "127.0.0.1"` to keep it on
> this machine.

```toml
[web]
port = 4777          # where the server listens
bind = "0.0.0.0"     # "127.0.0.1" keeps it to this machine
share = true         # share running TUI sessions while the server is up
keep_awake = true    # keep the computer from sleeping while the server runs
power = true         # show a button that shuts the computer down
password = ""        # what browsers sign in with; empty = generate one
```

## Keyboard & mouse

| Key | Action |
|---|---|
| `Enter` | Send. If Claude is still responding, the prompt is queued. |
| `Ctrl+Enter` while Claude responds | Steer: Claude gets this after its next tool call, without stopping the turn (see [Queue and steering](#queue-and-steering)) |
| `Ctrl+Shift+Enter` while Claude responds | Send now: stop the turn and send this prompt next (queued prompts follow; nothing is held) |
| `Shift+Enter` · `Alt+Enter` · `Ctrl+J` · `\` + `Enter` | New line |
| `Shift+Tab` | Cycle permission mode: always-approve → ask → accept-edits → plan → auto |
| `Ctrl+C` | First press stops the response, the next clears the prompt, and pressing twice on an empty prompt quits. If you stop a turn with prompts queued, they're held: `Enter` sends them, `Ctrl+C` drops them |
| `Ctrl+D` on an empty prompt | Quit (press twice while Claude is working) |
| `↑` / `↓` in the prompt | Move between lines, then through prompt history |
| `↑` on an empty prompt with prompts queued | Open the queue panel: `↑`/`↓` select, `Enter` edits, `Del` cancels, `s` switches steer/queue, `Shift+↑`/`Shift+↓` reorder, `Esc` goes back |
| `Esc` `Esc` | Clear the prompt. On an empty prompt, open the Time Machine to rewind files |
| `Ctrl+S` | Stash the prompt (and its attachments). On an empty prompt, bring it back |
| `!` at the start of the prompt | Shell mode: run the line in your shell (see [Shell mode](#shell-mode)) |
| `Alt+V` | Attach the clipboard's image (see [Attachments](#attachments)) |
| `Tab` on an empty prompt | Move focus to the scrollback |
| `Tab` · `Ctrl+Space` while the footer shows a hint | Apply [Bao](#bao)'s correction |
| `↑` `↓` · `←` `→` · `Enter` · `y` | In the scrollback: select an entry, fold or unfold it, open it in the viewer, copy it. On a response, `↑` `↓` also step through its code blocks one at a time (`y` copies the selected block, `Esc` goes back to the whole response) |
| `o` / `r` | In the scrollback: open the selected tool's file, or reveal it in Explorer / Finder |
| `Y` · `m` | In the scrollback: copy a tool's command or path · show a response's markdown source |
| `j` `k` · `g` `G` · `Ctrl+U` `Ctrl+D` | In the scrollback: select · top and bottom · half a page up and down |
| `Ctrl+F` · `/` in the scrollback | Find in the scrollback. `↑` / `Enter` older match, `↓` newer, `Esc` closes |
| `Ctrl+X` · `?` in the scrollback | Command palette: every command, fuzzy-searchable, with its shortcut |
| `F2` | Settings |
| `Alt+P` · `Ctrl+B` | Toggle the todo pane · the tasks pane |
| `Alt+J` | Background tasks: follow their output, stop them |
| `Shift+←` / `Shift+→` | Jump between turns |
| `Ctrl+E` / `Ctrl+O` | Toggle thinking blocks / toggle all blocks (and, in compact mode, all groups) |
| `Ctrl+G` | Toggle the compact layout |
| `Alt+↑` / `Alt+↓` | Jump between turns from anywhere, including the prompt |
| `Ctrl+N` / `Ctrl+R` | New session / resume a session |
| `Ctrl+P` · `Alt+E` · `Alt+M` | Pick the model / effort / permission mode |
| `Ctrl+T` | Pick a theme |
| `Ctrl+Y` / `Alt+X` | Copy the last response / export the transcript |
| `Alt+C` | Commit (`/commit`) |
| `Alt+T` · `Alt+Z` · `Alt+Shift+Z` | Time Machine: timeline / undo / redo |
| `Alt+K` | Show context usage |
| `Alt+H` · `Alt+S` · `Alt+N` | Toggle thinking blocks / timestamps / narrator |
| `PgUp` / `PgDn`, mouse wheel | Scroll |
| Click | Click a block to select it; click its header to fold it; click inside a code block to select just that block (`y` copies it, `Esc` goes back to the whole response), or click its `copy` button |
| `Ctrl+.` / `F1` | Help: every shortcut and command. Press `/` to search it, `Esc` clears the search |

> **Tip:** Hold **Shift** while dragging to use your terminal's own text selection.
> If you'd rather turn mouse capture off entirely, pass `--no-mouse` or set `ui.mouse = false`.

## Slash commands

| Command | Description |
|---|---|
| `/new` (`/clear`) | Start a fresh session |
| `/resume` | Pick a previous session |
| `/model` · `/effort` · `/fast` | Change the model, reasoning effort, or fast mode |
| `/mode` | Choose a permission mode |
| `/always-approve` (`/yolo`) · `/ask` · `/accept-edits` · `/plan` | Switch directly to a permission mode |
| `/theme` (`/t`) | Change the theme |
| `/copy` · `/export` | Copy the last answer, or export the transcript as Markdown |
| `/context` · `/session-info` | Show context usage and cost, or session, model, and adapter details |
| `/copy 2` | Copy the second-latest answer (any N) |
| `/thinking` | Toggle thinking blocks |
| `/timestamps [on\|minimal\|off]` | Clock times on every entry, on prompts only, or nowhere. No argument toggles |
| `/density [detailed\|balanced\|diff\|grouped]` | How much of each tool call shows (see [Density](#density)). No argument opens a chooser |
| `/restart` | Restart the agent process |
| `/web` · `/web up` · `/web down` · `/web password` | Web companion status, start, stop, password (see [blush web](#blush-web)) |
| `/login` | Run `claude auth login` without leaving blush |
| `/settings` (`/config`) | Open the settings modal (`F2`) |
| `/shortcuts` (`/help`, `/keys`) | Show the shortcut overlay |
| `/commit` | Commit your changes as Conventional Commits, on Haiku |
| `/timeline` · `/undo` · `/redo` | Browse and restore Time Machine snapshots |
| `/after <task>` | Queue a task to run once Claude finishes |
| `/btw <question>` | Ask a side question without interrupting (see [`/btw`](#btw)) |
| `/rename <title>` | Name the session. The name shows in the header, the terminal title, and `/resume` |
| `/find [text]` | Find in the scrollback (`Ctrl+F`) |
| `/queue` · `/tasks` | List queued prompts · list running tools, background commands, and side questions |
| `/stash` | Stash the prompt, or bring it back (`Ctrl+S`) |
| `/bg` | Background tasks Claude started: live output, stop (`Alt+J`) |
| `/todos` · `/tasks-pane` | Toggle the todo pane (`Alt+P`) · the tasks pane (`Ctrl+B`) |
| `/narrator` | Turn spoken turn summaries on or off |
| `/compact-mode` | Toggle the compact layout (same as `Ctrl+G`) |
| `/quit` (`/exit`, `/q`) | Quit |

Every command Claude Code advertises works too, including `/compact`, `/review`, and your own
custom commands.

Type **`@path`** to fuzzy-search files in the project. The file you pick is attached to your prompt
as a resource link.

## Power tools

### Compact layout

Press **`Ctrl+G`** (or run `/compact-mode`) to fold each run of tool calls and thinking blocks into
a single line between Claude's replies:

```
  ❯ add a div function that raises on zero

  ◆ 2 tools · 1 thought · 1 edit +9 -1  6s

  I added div to calc.py …
```

While Claude works, the line pulses and shows the current step (`Running cargo test`, `Thinking…`).
To open just one group, select it and press `→` or `Enter`, or click it. A `▾` header line appears
above the group. Click that header, or press `←` on any entry in the group, to fold it back.
`Ctrl+O` opens or closes every group at once, and `y` or `f` on a folded group copies or views
everything inside it.
Only runs of two or more blocks are grouped, because a single tool call already takes one line.
The setting is saved as `ui.compact`.

### Per-turn model and effort

Start a prompt with **`_`** to run just that turn on Haiku, or with **`+`** to run it at max effort.
You can combine them (`_+`). The override shows on the prompt, on the spinner, and next to the
turn's stats, and the session's own model and effort come back as soon as the turn ends.

```
_ rename these variables to snake_case
+ find the race condition in the scheduler
```

`__init__.py …` and `+1 …` are left alone, so prompts that happen to start with those characters still work.

### Time Machine

blush takes a git snapshot of your working tree before the first turn and after every turn that
changes files. That includes changes made through Bash, not just through edit tools. Snapshots go
into a private index (`.git/blush-timeline.index`) and `refs/blush/timeline/*`, so your staging
area, `HEAD`, and branches are never touched.

- `/timeline` lists every state: `◉` is where you are, `●` is earlier, and `○` is undone.
  Press `→` to preview a snapshot's diff and `Enter` to restore it.
- `/undo` and `/redo` step back and forth one snapshot at a time.
- Before any jump, blush snapshots your current files, so you never lose edits you haven't saved.

The Time Machine restores files, not the conversation: Claude still remembers the turns you undid.
It needs the working directory to be inside a git repository.

### `/commit`

`/commit` asks how to finish: **commit and push** (recommended), **commit only**, or **commit on a
new branch**. Then a Haiku turn reads your diff and splits it into one Conventional Commit per
logical change on your branch. It won't stage secrets such as `.env` files or keys, and it adds no
AI attribution. You can skip the menu with `/commit push`, `/commit commit`, or `/commit branch`.

### Meters

| Meter | Where | What it shows |
|---|---|---|
| **Context** | Above the prompt, right | How full the context window is. Dim below 50%, yellow from 50% (a good time to `/compact`), red from 75% (consider `/new`). |
| **Tokens** | Above the prompt, right | The last turn's input, output, and cache reads and writes, plus running totals for the session. |
| **Subscription** | Footer, right | Your 5-hour and weekly limits, alternating every few seconds, with a bar, the percentage used, and the time until each resets. |

The subscription meter comes from Claude Code's `/usage` command. That command runs locally and
doesn't call the model. blush runs it at startup and then at most every five minutes, in a
throwaway background session that it closes and deletes right away. It never touches your own
session or history.

### Narrator

`/narrator`, or a click on the `⏸ narrator off` toggle in the footer, turns on spoken summaries.
After each turn, blush reads the opening of Claude's final message aloud with your system voice:
System.Speech on Windows, `say` on macOS, and `spd-say` or `espeak-ng` on Linux. The toggle shows
`⏹ narrating` while it speaks, and clicking it stops the speech. `/narrator` and `Alt+N` stop it and turn
the narrator off. Sending a new prompt also stops it.

### Bao

Bao fixes your typing in the prompt, in English and Spanish. It's off until you turn it on in settings (`F2`).

- **Typos** are fixed when you finish a word. Press `Backspace` right after to get your own word back.
- **Grammar and punctuation** wait until you pause. The footer then shows the corrected sentence, and
  `Tab` or `Ctrl+Space` applies it. `Backspace` right after takes it back. Keep typing to ignore it.

Everything runs on this computer: no text is sent anywhere to be corrected. Bao leaves `/` commands, `!` shell
lines and code in backticks alone. It never changes pasted text or prompts from your history on its own, and
`Enter` always sends what you see. It knows common developer words such as `kubectl` and `tokio`. Add your
own with `features.bao_ignore`. While it's on, Bao uses about 140 MB of memory.

### Quick Peek

Select a tool entry in the scrollback (click it, or `Tab` and then `↑`/`↓`). The footer shows the
file's name, type, size, and how long ago it was modified. Press `o` to open the file in its
default app, or `r` to reveal it in Explorer / Finder / your file manager. Scripts and executables
(`.js`, `.bat`, `.ps1`, `.exe`, …) are always revealed, never run.

### Shell mode

Start a prompt with **`!`** to run it in your own shell in the project directory, without asking
Claude. That's PowerShell on Windows (`pwsh` if it's installed), and `$SHELL` elsewhere. The prompt
turns into a shell line as soon as you type the `!`.

```
! cargo test -p parser
```

The command and its output appear in the scrollback like any tool call. `Ctrl+C` stops it. The
output (up to 30,000 characters, trimmed in the middle) is saved, and goes to Claude ahead of your
next prompt. The prompt box shows `+1 shell output` until then. So you can run something, then
just ask "why did that fail?".

### `/btw`

`/btw <question>` asks something on the side while Claude keeps working. blush forks the session,
so the answer knows the conversation, and asks the question in the fork. The answer streams into
its own `btw` block, and then the fork is deleted. Nothing is added to your session. The fork runs
in ask mode, and blush refuses anything it asks permission for, so it can read but can't change
files or run commands.

### Find, palette, stash

- **`Ctrl+F`** (or `/` in the scrollback, or `/find text`) searches every entry, including folded
  tool output and grouped blocks, which open to show the match. The newest match is selected first.
- **`Ctrl+X`** (or `?` in the scrollback) opens the command palette, with every blush and Claude
  Code command and the key that runs it.
- **`Ctrl+S`** sets the prompt aside. On an empty prompt it brings it back, and on a full one it
  swaps the two.

### Attachments

- **Images.** `Alt+V` attaches the clipboard's image (a screenshot, say) as `[Image #1]`.
  Dragging an image file into the terminal does the same. On macOS and Linux, so does pasting when
  the clipboard holds only an image. On Windows, use `Alt+V`, because the terminal pastes nothing in
  that case. PNG, JPEG, GIF, and WebP files up to about 3.7 MB are accepted. Delete the placeholder
  to drop the image.
- **Long pastes** (12 lines or more, or 1,500 characters) collapse into a
  `[Pasted text #2 +40 lines]` placeholder, so the prompt box stays readable. The full text is sent.

### Density

`/density` sets how much of each tool call you see. It's saved, and `/density` with no argument
opens a chooser.

| Density | What you see |
|---|---|
| `detailed` | Every tool call expanded |
| `balanced` | Each tool call folded to one line. This is the default |
| `diff` | Like the compact layout, but edits stay out of the groups so their diffs show |
| `grouped` | The compact layout (`Ctrl+G`) |

### Todo and tasks panes

- The **todo pane** pins Claude's todo list above the prompt while it has open items. You see
  the item in progress and its neighbours, plus a done count. `Alt+P` hides it.
- The **tasks pane** (`Ctrl+B`, off by default) lists what's in flight: running tool calls and
  subagents, `!` commands, `/btw` questions, and the commands Claude runs in the background,
  until they end.

### Queue and steering

What you send while Claude is working waits in the **queue panel** above the prompt, not in the
transcript. Each prompt joins the transcript when it goes out, so it sits right above its answer.

- `Enter` queues a prompt for when the turn ends. The panel marks the one that goes `next`.
- `Ctrl+Enter` **steers**: the prompt goes into the running turn as soon as Claude's current tool
  calls finish, without stopping anything. It shows in the transcript tagged `steer`, right after
  the tool call it followed. If the turn ends before another tool call, it goes out first as the
  next prompt. This needs an adapter that supports steering (`claude-agent-acp` does); with
  others, `Ctrl+Enter` queues.
- `Ctrl+Shift+Enter` stops the turn and sends the prompt straight away.
- `↑` on an empty prompt opens the panel, where you can edit, cancel, reorder, or switch a prompt
  between steer and queue. In blush web, each queued prompt has the same buttons.

### Background tasks

When Claude runs a command in the background (a dev server, a long test run, a `Monitor`), the
adapter reports when it starts and ends. While any run, the footer shows **● N in background**.
Click it, press `Alt+J`, or type `/bg` to open the background tasks viewer:

- The list shows every background task in the session, running first, with its state and how
  long it ran.
- Below it, the selected task's command and the end of its output, updated live as the command
  writes. `PgUp`/`PgDn` scroll back, `End` follows again.
- `Enter` opens the full output in the viewer, `y` copies it, `o` shows the output file in your
  file manager, and `x` stops the task.

This uses the adapter's async task extension, which blush asks for when it connects. With an
older adapter that lacks it, the tasks pane falls back to listing the last few background
commands without knowing when they end.

### Notifications

When Claude needs a permission or an answer, blush plays a little "too-tah" chime
([`sound/too-tah.wav`](sound/too-tah.wav), built into the binary). It also plays when a turn
finishes while the terminal is in the background. blush knows the terminal is in the background
from focus reports. If your terminal doesn't send them, the chime plays after turns longer than
20 seconds instead. On macOS it uses `afplay`; on Linux `paplay` or `aplay`. Turn it off with
`features.notify = false` or in
settings (`F2`).

### `/after`

`/after <task>` queues a task to run when the current turn finishes, without interrupting it.
Pressing `Enter` while Claude is responding does the same. `/after` just makes your intent explicit,
and it accepts the `_` and `+` prefixes.

## Themes

| Theme | Description |
|---|---|
| `blush` | A grey canvas with pink through every reply: headings, bullets, bold text, inline code, links, quotes, and rules. This is the default. |
| `blush-light` | The same grey canvas with only a light touch of pink, the original look |
| `night` | Neutral near-black with a violet accent |
| `rosepine` | A muted palette inspired by Rosé Pine Moon |
| `day` | A light theme for bright terminals |
| `terminal` | Uses your terminal's own colors, with no background fills |

Switch with `/theme`, `--theme <name>`, or `ui.theme` in the config.
You can also override any theme's colors with `ui.accent` and `ui.background`.

## Configuration

blush creates `~/.blush/config.toml` the first time it runs. Set `BLUSH_HOME` to keep it somewhere else.

```toml
[ui]
theme = "blush"          # blush | blush-light | night | rosepine | day | terminal
accent = "#f2b8cf"       # optional override
background = "#1b1b1f"   # optional override
show_timestamps = true
mouse = true
block_cursor = false     # block text cursor instead of a thin bar (also in settings, F2)
show_thinking = true
expand_thinking = false
animations = true        # glide the prompt's cursor when it moves
compact = false          # group tool calls & thinking between replies (Ctrl+G)
timestamps_minimal = false  # timestamps on prompts only (/timestamps minimal)
expand_tools = false     # new tool calls start expanded (/density detailed)
diff_focus = false       # edits stay out of compact groups (/density diff)
todo_pane = true         # pin Claude's todo list while it has open items (Alt+P)
tasks_pane = false       # running and queued work above the prompt (Ctrl+B)

[agent]
default_mode = "bypassPermissions"   # default | acceptEdits | plan | auto | bypassPermissions (also in settings, F2)
model = ""                           # e.g. "opus", "sonnet", or a full model id
effort = ""                          # low | medium | high | xhigh | max
use_system_claude = false            # drive the `claude` on PATH instead of the SDK's bundled CLI
command = ""                         # run any other ACP agent instead
args = []

[agent.env]                          # extra env for the agent process
# CLAUDE_CODE_THINKING_DISPLAY = "omitted"

[features]
narrator = false      # spoken turn summaries (toggle with /narrator)
sub_meter = true      # 5-hour / weekly subscription meter
token_meter = true    # per-turn and session token counts
timeline = true       # Time Machine snapshots after each turn
notify = true         # chime when Claude finishes or needs you
bao = false           # fix typos in the prompt as you type (also in settings, F2)
bao_ignore = []       # words Bao never corrects, e.g. ["blush"]; read when Bao starts

[web]
port = 4777           # blush web: where the server listens
bind = "0.0.0.0"      # "127.0.0.1" keeps it on this machine
share = true          # share running TUI sessions with the web
keep_awake = true     # don't let the computer sleep while blush web runs
power = true          # allow shutting the computer down from the web
password = ""         # what browsers sign in with; empty = generate one (blush web password)

[update]
auto = true                  # check GitHub on launch and self-update
repo = "thePanda-X/blush"    # where updates come from
branch = "main"              # update channel: "main" (stable) or "experimental"
```

> **Bring your own agent.** blush speaks plain ACP, so setting `agent.command` and `agent.args` lets
> you point it at any ACP-compatible agent instead of Claude Code.

### Files

| Path | Contents |
|---|---|
| `~/.blush/config.toml` | Settings |
| `~/.blush/history` | Prompt history |
| `~/.blush/titles.json` | Session names set with `/rename` |
| `~/.blush/logs/agent.log` | The adapter's stderr, which is the first place to look when something goes wrong |
| `~/.blush/adapter/` | The npm install of the ACP adapter that blush manages |
| `~/.blush/src/` | The source checkout for updates that compile (the `experimental` channel) |
| `~/.blush/logs/update.log` | Output from failed self-updates |
| `~/.blush/web/` | blush web: the running server's port and pid (and the old access token, adopted as the password) |
| `~/.blush/logs/web.log` | blush web server and web-opened session logs |

### About bypass mode

Claude Code refuses bypass mode for root and sudo users unless `IS_SANDBOX=1` is set. Managed
settings can also disable it. In either case blush shows a warning and starts in the agent's
default mode instead.

## How it works

```
┌──────────────────┐   JSON-RPC over stdio (ACP)   ┌──────────────────────┐        ┌──────────────────────┐
│ blush            │ ────────────────────────────▶ │ claude-agent-acp     │ ─────▶ │ Claude Code          │
│ ratatui TUI      │ ◀──────────────────────────── │ node                 │        │ Claude Agent SDK     │
└──────────────────┘   session/update, permission  └──────────────────────┘        └──────────────────────┘
```

| Module | Responsibility |
|---|---|
| [`src/acp.rs`](src/acp.rs) | A small ACP client that accepts loosely formed input (newline-delimited JSON-RPC 2.0). It keeps messages as untyped JSON, so the adapter's many extensions never break it. |
| [`src/launcher.rs`](src/launcher.rs) | Finds or installs the adapter, runs it with `node` directly, and kills the whole process tree on exit. |
| [`src/model.rs`](src/model.rs) | The transcript model and the `session/update` reducer, which handles message and thought chunks, tool calls, plans, modes, config options, usage, and titles. |
| [`src/app.rs`](src/app.rs) | App state, keyboard and mouse handling, slash commands, and the permission and question cards (`session/request_permission`, `elicitation/create`). |
| [`src/ui.rs`](src/ui.rs), [`src/blocks.rs`](src/blocks.rs) | Grok-style rendering: the accent rail, the ◆ bullets that pulse while a tool runs, the user-prompt band, inline diffs, the status row, and the rounded prompt box. |
| [`src/markdown.rs`](src/markdown.rs) | Renders markdown for ratatui, with syntect highlighting and tables. |
| [`src/headless.rs`](src/headless.rs) | The one-shot `-p` mode. |
| [`src/input.rs`](src/input.rs), [`src/files.rs`](src/files.rs) | The prompt editor and `@path` fuzzy file completion. |
| [`src/theme.rs`](src/theme.rs), [`src/config.rs`](src/config.rs) | Themes, colour overrides, and `config.toml`. |
| [`src/timeline.rs`](src/timeline.rs) | The Time Machine: snapshots in a private git index, and restores that only touch the paths that changed. |
| [`src/usage.rs`](src/usage.rs) | Parses `/usage` into the subscription meter, and reads per-turn token usage from prompt responses. |
| [`src/narrator.rs`](src/narrator.rs), [`src/peek.rs`](src/peek.rs) | Text-to-speech summaries, and opening or revealing files. |
| [`src/bao.rs`](src/bao.rs), [`crates/bao-core/`](crates/bao-core) | Typing correction in the prompt: the link to the prompt and the review after a pause, and the engine with its dictionaries and neural network. |
| [`src/app/extras.rs`](src/app/extras.rs) | The command palette, find, stash, send-now, queue editing, shell mode, `/btw`, `/rename`, density, the panes, settings, and notifications. |
| [`src/attach.rs`](src/attach.rs), [`src/shell.rs`](src/shell.rs), [`src/notify.rs`](src/notify.rs) | Image and long-paste attachments, running `!` commands, and the notification chime. |
| [`src/web/`](src/web) | blush web: the hub server (`hub.rs`), the link each session keeps to it and the headless runner (`host.rs`), and transcript diffs (`sync.rs`) |
| [`web/`](web) | The web app: Bun, React, Tailwind, and Radix UI. `make web` builds it into `web/dist`, which is embedded in the binary |
| [`src/update.rs`](src/update.rs), [`build.rs`](build.rs) | The self-updater: compares the build with the latest GitHub release, downloads or compiles the new binary, swaps it in, and plays the update animation. |

## Troubleshooting

- **Sign-in or auth errors:** run `/login` inside blush, or `claude auth login` in a shell.
- **The adapter fails to start:** check `~/.blush/logs/agent.log`, then try `blush --update-adapter`.
- **`blush` isn't found after installing:** open a new terminal. On macOS and Linux, also check
  that `~/.cargo/bin` is on your `PATH`.
- **Text selection doesn't work:** hold **Shift** while dragging, or run with `--no-mouse`.
- **To see raw protocol data:** set `BLUSH_DEBUG=1` in headless mode to print the `session/new` response.

## Development

```sh
cargo run -- "hello"     # debug build
cargo test               # unit tests (cargo test -p bao-core for Bao's engine)
make                     # release build and install
make web                 # rebuild the web app (needs bun), then cargo build to embed it
cd web && node e2e/run.ts   # end-to-end web tests against a scripted mock agent (Windows)
```

## License

[Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0)

<sub>blush is an independent project. It is not affiliated with Anthropic or xAI. "Claude" and
"Claude Code" are trademarks of Anthropic.</sub>
