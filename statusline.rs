// Claude Code status line — zero-dependency single-file Rust implementation.
//
// Part of https://github.com/kinggunil/claude-code-addons (installer + claude-notify).
// Install: macOS/Linux  curl -sSfL https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.sh | sh
//          Windows      irm https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.ps1 | iex
// Build:   rustc --edition 2021 -O statusline.rs -o "$HOME/.claude/statusline-rs"
// Test:    rustc --edition 2021 --test statusline.rs -o /tmp/sl-test && /tmp/sl-test
// ~/.claude/settings.json:
//   "statusLine": { "type": "command", "command": "$HOME/.claude/statusline-rs",
//                   "refreshInterval": 1 }
//   Windows: "command": "\"C:/Users/you/.claude/statusline-rs.exe\"" — Claude Code runs
//   it through Git Bash, which drops unquoted backslashes: C:\Users\you\... would become
//   C:Usersyou... ("command not found") and the status line would silently never show.
//
// Reads Claude Code's JSON on stdin and prints a two-line colored status bar,
// split by domain:
//   line 1 (Claude budget): model · effort · think | context gauge | 5h | 7d pace | elapsed · cost
//   line 2 (where / which):  CPU · GPU · RAM · VM · host | dir | goal · loop · rc | session title | version [↑newer]
//
// Session title: the name `claude --resume` lists for this session — what /rename
//   (or `claude -n <name>`) set, bold; else the title Claude Code generated.
// Lamps: `goal`, `loop` and `rc` sit as dim lower-case words while off. On, each
//   becomes a solid block of its color with dark bold capitals (" GOAL ",
//   " LOOP ", " RC "; "[GOAL]" in ASCII) — a shape, not just a hue, so it
//   is seen from the corner of the eye and survives a colorless screenshot. They
//   are on while a /goal is being pursued (its condition follows), a /loop is
//   armed (countdown to the next wakeup, "running" during an iteration, or the
//   interval of a fixed one) and Remote Control is linked. None of the three is
//   in the status-line payload, so they are read from what Claude Code keeps on
//   disk: the session registry (~/.claude/sessions/<pid>.json) for rc, the
//   transcript for goal and loop. The transcript is read incrementally — only the
//   bytes appended since the last refresh — with the position cached next to the
//   CPU counters.
//
// Zero subprocess spawns (macOS GPU excepted: one `ioreg`): macOS stats via mach
//   host_statistics/host_statistics64 + sysctlbyname FFI, Linux via /proc, Windows via
//   kernel32. GPU: NVML (Windows/Linux NVIDIA), amdgpu sysfs (Linux AMD), PDH GPU
//   Engine counters (Windows, any vendor) — see mod gpu.
//   Whole run is ~2-3 ms, so refreshInterval=1 is free.
// Single static binary, no interpreter startup, ~1-2 MB RSS.
// Compile-time type checks + built-in unit tests (see mod tests at the bottom).
//
// Glyphs: emoji + block characters by default. `--ascii` (or STATUSLINE_GLYPHS=ascii)
//   swaps every non-ASCII character for a plain one; the default `auto` does that
//   by itself where emoji widths are known to be mis-measured: a non-UTF-8 locale,
//   TERM=linux/dumb, the legacy Windows console, or a Linux box whose libc
//   wcwidth() tables predate these emoji while a local terminal or tmux/screen/mosh
//   on that box re-measures the line (a one-column disagreement after a glyph plus
//   cell-level redraws leaves stale digits behind every refresh).
// Every changing field is fixed-width ("  4%", "0h 42m", "136.8K", " 1d06h") so
//   the line never shifts as numbers grow, and a cell-diffing layer repaints only
//   the digits that changed.
// Width: Claude Code puts the terminal size in COLUMNS before running the script.
//   Each line is fitted to it (minus a 2-column margin for Claude Code's framing)
//   by shedding pieces in a fixed order — line 1: pace detail, cost, elapsed,
//   think, pace words, effort, 5h countdown, gauge, 7d countdown, token count;
//   line 2: unlit lamps, the long title, the goal text, version, more of the
//   title, VM, loop detail, the title, RAM, dir, host, CPU, lit lamps — so a
//   narrow window never wraps the line.
//   `--width N` (or STATUSLINE_WIDTH) overrides; 0 disables fitting.
//
// CPU% is the average load since the previous refresh: cumulative kernel counters
// are cached per session in ~/.claude/.statusline-cpu/<session>.json, so parallel
// sessions don't reset each other's measurement interval (files untouched for a
// day are swept when a new session starts). A session's first run falls back to
// a 0.1 s inline sample. Counters reset on reboot are detected and discarded.
//
// Context tokens, in order of preference: context_window.total_input_tokens (the
// harness's "tokens currently in the window"), then context_window.current_usage
// (the same count broken out: input + cache_creation + cache_read), then the
// pre-rounded context_window.used_percentage, then the last message's usage in
// the transcript tail. Each is accepted only if it fits the window, so one bogus
// field falls through to the next instead of blanking the gauge; displayed tokens
// and % always come from the same number.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Status line source version — shown dim at the far right of line 2. Bump this
// on every push so each server/PC displays which revision it is running;
// comparing the on-screen version against the repo reveals stale machines.
// Format: YY.MM.DD for the first build of a day, then .2/.3/... appended for
// each further same-day revision (so a newer same-day build sorts after an
// older one). Date-based means a glance tells you how old a build is without
// looking anything up.
const VERSION: &str = "26.12.09.3";

// ---------------- ANSI palette ----------------
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const C_DIM: &str = "\x1b[38;5;240m"; // gray   (line 1: resume cmd, elapsed, cost, hint)
const C_MODEL: &str = "\x1b[38;5;44m"; // cyan
const C_EFFORT: &str = "\x1b[38;5;176m"; // violet (unknown effort levels)
const C_ON: &str = "\x1b[38;5;42m"; // green
const C_OFF: &str = "\x1b[38;5;244m"; // muted gray
const C_DIR: &str = "\x1b[38;5;75m"; // blue
const C_SEP: &str = "\x1b[38;5;238m"; // faint separator
const C_HOST: &str = "\x1b[38;5;44m"; // cyan — local host (cool complement to SSH orange)
const C_ERR: &str = "\x1b[38;5;196m"; // red
const C_TITLE: &str = "\x1b[38;5;223m"; // cream  (session title)
const C_LOOP: &str = "\x1b[38;5;30m"; // dark teal (loop lamp's detail: countdown, interval)
const C_NOTE: &str = "\x1b[38;5;250m"; // light gray (goal condition text)
// A lit lamp is a block: one of these backgrounds under dark text. Index 16, not
// ANSI black, so "bold is bright" terminals don't turn the text gray.
const C_INK: &str = "\x1b[38;5;16m"; // black  (text on a lit lamp)
// lit lamps: one blue-green family, each its own shade
const B_GOAL: &str = "\x1b[48;5;50m"; // bright aquamarine (goal lamp, lit)
const B_LOOP: &str = "\x1b[48;5;30m"; // dark teal         (loop lamp, lit)
const B_RC: &str = "\x1b[48;5;33m"; // blue              (rc lamp, lit)

fn fg(n: u16) -> String {
    format!("\x1b[38;5;{}m", n)
}

fn color_for_pct(p: f64) -> String {
    fg(if p >= 90.0 {
        196 // red
    } else if p >= 75.0 {
        202 // red-orange
    } else if p >= 60.0 {
        214 // orange
    } else if p >= 45.0 {
        220 // yellow
    } else if p >= 30.0 {
        148 // yellow-green
    } else {
        42 // green
    })
}

fn color_for_effort(level: &str) -> String {
    match level.trim().to_ascii_lowercase().as_str() {
        "low" => fg(42),
        "medium" => fg(220),
        "high" => fg(214),
        "xhigh" => fg(202),
        "max" => fg(196),
        _ => C_EFFORT.to_string(),
    }
}

fn ctx_emoji(p: f64) -> &'static str {
    if p >= 90.0 {
        "🚨"
    } else if p >= 75.0 {
        "🔥"
    } else if p >= 50.0 {
        "⚡"
    } else {
        "🟢"
    }
}

fn clip(v: f64) -> f64 {
    v.max(0.0).min(100.0)
}

// ---------------- glyph set: emoji vs plain ASCII ----------------

/// Every non-ASCII character the status line can print is chosen here, so one
/// switch replaces them all. The ASCII set exists because a terminal, or a
/// tmux/screen/mosh layer in front of it, that measures an emoji as 1 column
/// while it is drawn 2 wide shifts the rest of the line, and a cell-level redraw
/// then leaves stale digits behind on every refresh (old Ubuntu: glibc 2.27 has
/// Unicode 10 tables; 🟢 is Unicode 12). Colors are identical in both sets.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glyphs {
    ascii: bool,
}

impl Glyphs {
    const UNICODE: Glyphs = Glyphs { ascii: false };
    const ASCII: Glyphs = Glyphs { ascii: true };

    /// Within-sector separator, colored: " · " or ", ".
    fn dot(&self) -> String {
        if self.ascii {
            format!("{},{} ", C_SEP, RESET)
        } else {
            format!(" {}·{} ", C_SEP, RESET)
        }
    }

    /// Marks a reset countdown: "⏳3d 14h" / "~3d 14h".
    fn hourglass(&self) -> &'static str {
        if self.ascii {
            "~"
        } else {
            "⏳"
        }
    }

    /// Gauge cells (filled, empty) and the frame drawn around them.
    fn bar_cells(&self) -> (&'static str, &'static str) {
        if self.ascii {
            ("#", ".")
        } else {
            ("█", "░")
        }
    }

    fn bar_frame(&self) -> (&'static str, &'static str) {
        if self.ascii {
            ("[", "]")
        } else {
            ("", "")
        }
    }

    /// Context-state marker in front of the gauge, trailing space included. The
    /// gauge color already says ok/warm/hot, so ASCII only flags the alarm state.
    fn ctx_marker(&self, pct: f64, alarm: bool) -> String {
        if self.ascii {
            if alarm || pct >= 90.0 {
                "!! ".to_string()
            } else {
                String::new()
            }
        } else {
            format!("{} ", if alarm { "🚨" } else { ctx_emoji(pct) })
        }
    }

    fn effort(&self, level: &str) -> String {
        if self.ascii {
            format!("eff {}", level)
        } else {
            format!("⚡{}", level)
        }
    }

    /// Host segment: local 🏠 / "@", remote 🌐 / "ssh:".
    fn host(&self, name: &str, remote: bool) -> String {
        match (self.ascii, remote) {
            (true, true) => format!("ssh:{}", name),
            (true, false) => format!("@{}", name),
            (false, true) => format!("🌐 {}", name),
            (false, false) => format!("🏠 {}", name),
        }
    }

    /// Session title: "💬 name" / the bare name.
    fn title(&self, name: &str) -> String {
        if self.ascii {
            name.to_string()
        } else {
            format!("💬 {}", name)
        }
    }

    /// A session lamp's label. Unlit: the bare lower-case word. Lit: capitals with
    /// a space of padding each side for the color block it is drawn on (" GOAL ");
    /// ASCII brackets it instead ("[GOAL]"). Either way on and off differ in shape
    /// as well as color, so the state reads with no color at all.
    fn lamp(&self, word: &str, lit: bool) -> String {
        match (lit, self.ascii) {
            (false, _) => word.to_string(),
            (true, true) => format!("[{}]", word.to_ascii_uppercase()),
            (true, false) => format!(" {} ", word.to_ascii_uppercase()),
        }
    }

    /// Marks text cut to fit.
    fn ellipsis(&self) -> &'static str {
        if self.ascii {
            ".."
        } else {
            "…"
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GlyphMode {
    Auto,
    Unicode,
    Ascii,
}

/// `--ascii` / `--unicode` / `--glyphs=auto|ascii|unicode` on the command line,
/// else STATUSLINE_GLYPHS, else auto. Unknown arguments are ignored.
fn glyph_mode_from<I: IntoIterator<Item = String>>(args: I, env: Option<&str>) -> GlyphMode {
    fn parse_mode(s: &str) -> Option<GlyphMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ascii" | "plain" => Some(GlyphMode::Ascii),
            "unicode" | "emoji" => Some(GlyphMode::Unicode),
            "auto" => Some(GlyphMode::Auto),
            _ => None,
        }
    }
    let mut mode = env.and_then(parse_mode);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let m = match a.as_str() {
            "--ascii" => Some(GlyphMode::Ascii),
            "--unicode" | "--emoji" => Some(GlyphMode::Unicode),
            "--glyphs" => args.next().as_deref().and_then(parse_mode),
            s => s.strip_prefix("--glyphs=").and_then(parse_mode),
        };
        if m.is_some() {
            mode = m;
        }
    }
    mode.unwrap_or(GlyphMode::Auto)
}

/// What `auto` looks at. Collected once per run; the pure `auto_ascii` decides.
#[derive(Clone, Debug)]
struct TermEnv {
    windows: bool,
    /// LC_ALL, else LC_CTYPE, else LANG (None when none is set)
    lang: Option<String>,
    term: String,
    /// tmux/screen (env or ancestry) or mosh-server: something on this box
    /// re-measures the line with this box's width tables
    in_mux: bool,
    remote: bool,
    /// Some(true) when this box's libc wcwidth() agrees with how terminals draw
    /// our glyphs; None where there is no libc to ask (Windows, macOS)
    libc_ok: Option<bool>,
    /// Windows: a terminal that renders emoji (Windows Terminal, VS Code, mintty, ...)
    win_modern: bool,
}

fn env_set(key: &str) -> bool {
    std::env::var_os(key).map(|v| !v.is_empty()).unwrap_or(false)
}

fn term_env(ancestors: &[String], host: Option<&str>) -> TermEnv {
    let lang = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    TermEnv {
        windows: cfg!(windows),
        lang,
        term: std::env::var("TERM").unwrap_or_default(),
        in_mux: in_mux(ancestors),
        remote: is_remote(ancestors, host),
        libc_ok: libc_widths_ok(),
        win_modern: ["WT_SESSION", "TERM_PROGRAM", "WEZTERM_PANE", "ALACRITTY_WINDOW_ID"]
            .iter()
            .any(|k| env_set(k)),
    }
}

/// The auto rule. Only this box can be inspected, so it is conservative: ASCII
/// when something here is known to mis-measure, the emoji set otherwise.
fn auto_ascii(e: &TermEnv) -> bool {
    match &e.lang {
        Some(l) => {
            if !l.to_ascii_lowercase().replace('-', "").contains("utf8") {
                return true; // C / POSIX / EUC-KR ...: can't even encode the glyphs
            }
        }
        // tmux/screen treat input as non-UTF-8 without a locale; Windows rarely sets one
        None if e.in_mux && !e.windows => return true,
        None => {}
    }
    if e.windows {
        return !e.win_modern; // the legacy console draws emoji badly
    }
    if matches!(e.term.as_str(), "dumb" | "linux" | "vt100" | "vt102" | "vt220") {
        return true; // console / no emoji fonts
    }
    // A multiplexer here, or a local terminal on this box, measures with this
    // box's libc tables; over plain SSH the far terminal decides and we can't see it.
    (e.in_mux || !e.remote) && e.libc_ok == Some(false)
}

fn resolve_glyphs(mode: GlyphMode, ancestors: &[String], host: Option<&str>) -> Glyphs {
    match mode {
        GlyphMode::Ascii => Glyphs::ASCII,
        GlyphMode::Unicode => Glyphs::UNICODE,
        GlyphMode::Auto => {
            if auto_ascii(&term_env(ancestors, host)) {
                Glyphs::ASCII
            } else {
                Glyphs::UNICODE
            }
        }
    }
}

/// Names of this process's ancestors ("bash", "node", "tmux: server",
/// "sshd-session", ...), nearest first, read from /proc. Empty elsewhere.
#[cfg(target_os = "linux")]
fn ancestor_comms() -> Vec<String> {
    let mut out = Vec::new();
    let mut pid = std::process::id();
    for _ in 0..64 {
        let stat = match fs::read_to_string(format!("/proc/{}/stat", pid)) {
            Ok(s) => s,
            Err(_) => break,
        };
        // "<pid> (<comm>) <state> <ppid> ..." — comm may itself contain spaces or ')'
        let (open, close) = match (stat.find('('), stat.rfind(')')) {
            (Some(a), Some(b)) if b > a => (a, b),
            _ => break,
        };
        out.push(stat[open + 1..close].to_string());
        let ppid: u32 = stat[close + 1..]
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        if ppid <= 1 {
            break;
        }
        pid = ppid;
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn ancestor_comms() -> Vec<String> {
    Vec::new()
}

fn in_mux(ancestors: &[String]) -> bool {
    env_set("TMUX")
        || env_set("STY")
        || ancestors.iter().any(|c| {
            c.starts_with("tmux") || c.eq_ignore_ascii_case("screen") || c.starts_with("mosh-server")
        })
}

/// SSH/mosh/SSM session, or a cloud VM nobody sits at (EC2 by DMI vendor or its
/// default ip-A-B-C-D hostname): the box is remote even when a multiplexer or a
/// service manager started the shell without the SSH_* variables.
fn is_remote(ancestors: &[String], host: Option<&str>) -> bool {
    if env_set("SSH_CONNECTION") || env_set("SSH_TTY") || env_set("SSH_CLIENT") {
        return true;
    }
    if ancestors.iter().any(|c| {
        c.starts_with("sshd") || c.starts_with("mosh-server") || c.starts_with("ssm-session")
    }) {
        return true;
    }
    host.map(is_ec2_hostname).unwrap_or(false) || dmi_says_ec2()
}

/// EC2's default hostname, "ip-172-31-16-160".
fn is_ec2_hostname(h: &str) -> bool {
    match h.strip_prefix("ip-") {
        Some(rest) => {
            let parts: Vec<&str> = rest.split('-').collect();
            parts.len() == 4
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()))
        }
        None => false,
    }
}

#[cfg(target_os = "linux")]
fn dmi_says_ec2() -> bool {
    fs::read_to_string("/sys/class/dmi/id/sys_vendor")
        .map(|v| v.contains("Amazon EC2"))
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn dmi_says_ec2() -> bool {
    false
}

/// Does this box's libc measure our glyphs the way modern terminals draw them
/// (emoji 2 columns, block/dot 1)? None when there is nothing to ask.
#[cfg(target_os = "linux")]
fn libc_widths_ok() -> Option<bool> {
    extern "C" {
        fn setlocale(category: i32, locale: *const u8) -> *mut u8;
        fn wcwidth(c: i32) -> i32;
    }
    const LC_CTYPE: i32 = 0;
    // the environment's locale, else any UTF-8 one: the width table is per glibc
    // version, not per locale, it only has to be a UTF-8 charmap
    let locales: [&[u8]; 3] = [b"\0", b"C.UTF-8\0", b"en_US.UTF-8\0"];
    let loaded = locales
        .iter()
        .any(|l| !unsafe { setlocale(LC_CTYPE, l.as_ptr()) }.is_null());
    if !loaded {
        return None;
    }
    // 🟢 ⏳ 🏠 🌐 ⚡ 🔥 🚨 💬
    let wide = [0x1F7E2, 0x23F3, 0x1F3E0, 0x1F310, 0x26A1, 0x1F525, 0x1F6A8, 0x1F4AC];
    let narrow = [0x2588, 0x2591, 0x00B7, 0x2026]; // █ ░ · …
    Some(
        wide.iter().all(|&c| unsafe { wcwidth(c) } == 2)
            && narrow.iter().all(|&c| unsafe { wcwidth(c) } == 1),
    )
}

#[cfg(not(target_os = "linux"))]
fn libc_widths_ok() -> Option<bool> {
    None
}

// ---------------- width-aware layout ----------------

// Drop ranks: on a terminal narrower than the line, pieces are shed in this order
// (lowest first) until it fits. Each line is fitted on its own, so a rank only
// competes with the others on its line. The live budget numbers survive longest
// on line 1; on line 2 the lit lamps do (they are short, and rarely on).
const R_LAMP_OFF: u8 = 2; // unlit goal / loop / rc lamps
const R_TITLE_LONG: u8 = 5; // session title: 48 → 30 columns
const R_GOAL_TEXT: u8 = 8; // the goal's condition (the lamp stays)
const R_PACE_TIME: u8 = 10;
const R_COST: u8 = 15;
const R_VERSION: u8 = 20;
const R_TITLE_MID: u8 = 22; // session title: 30 → 18 columns
const R_ELAPSED: u8 = 25;
const R_THINK: u8 = 30;
const R_PACE_WORDS: u8 = 35;
const R_VM: u8 = 36;
const R_LOOP_DETAIL: u8 = 38; // loop countdown / "running" / interval (the lamp stays)
const R_EFFORT: u8 = 40;
const R_RESET_5H: u8 = 45;
const R_GAUGE: u8 = 50;
const R_RESET_7D: u8 = 55;
const R_TITLE: u8 = 58; // session title goes
const R_RAM: u8 = 60;
const R_GPU: u8 = 62; // sheds just after RAM; the CPU number outlasts both
const R_UPDATE: u8 = 52; // "↑<newer version>" (the version tag itself goes at R_VERSION)
const R_DIR: u8 = 65;
const R_TOKENS: u8 = 70;
const R_HOST: u8 = 75;
const R_CPU: u8 = 80;
const R_USED_7D: u8 = 85;
const R_USED_5H: u8 = 90;
const R_LAMP_ON: u8 = 95; // lit goal / loop / rc lamps

/// One piece of a sector with progressively shorter renderings: `cands[0]` is the
/// full text and moving on to `cands[i + 1]` has priority `ranks[i]` (lower goes
/// first). An empty candidate removes the piece, separator included.
struct Item {
    cands: Vec<String>,
    ranks: Vec<u8>,
    idx: usize,
}

impl Item {
    /// Never shortened or dropped.
    fn fixed(text: String) -> Item {
        Item {
            cands: vec![text],
            ranks: Vec::new(),
            idx: 0,
        }
    }
    /// Dropped whole at `rank`.
    fn optional(text: String, rank: u8) -> Item {
        Item {
            cands: vec![text, String::new()],
            ranks: vec![rank],
            idx: 0,
        }
    }
    /// Shortened step by step: `cands` from longest to shortest, one rank per step.
    fn steps(cands: Vec<String>, ranks: Vec<u8>) -> Item {
        debug_assert_eq!(cands.len(), ranks.len() + 1);
        Item {
            cands,
            ranks,
            idx: 0,
        }
    }
    fn text(&self) -> &str {
        &self.cands[self.idx]
    }
    fn next_rank(&self) -> Option<u8> {
        self.ranks.get(self.idx).copied()
    }
}

/// A group of pieces with its own joiner (" · " within a sector, " " in the
/// context and 5h sectors). Sectors are joined by " | " and vanish when empty.
struct Sector {
    items: Vec<Item>,
    joiner: String,
}

impl Sector {
    fn new(joiner: &str) -> Sector {
        Sector {
            items: Vec::new(),
            joiner: joiner.to_string(),
        }
    }
    fn one(item: Item) -> Sector {
        Sector {
            items: vec![item],
            joiner: String::new(),
        }
    }
    fn push(&mut self, item: Item) {
        self.items.push(item);
    }
    fn render(&self) -> String {
        let parts: Vec<&str> = self
            .items
            .iter()
            .map(Item::text)
            .filter(|t| !t.is_empty())
            .collect();
        parts.join(&self.joiner)
    }
}

fn render_line(sectors: &[Sector], sep: &str) -> String {
    let parts: Vec<String> = sectors
        .iter()
        .map(Sector::render)
        .filter(|s| !s.is_empty())
        .collect();
    parts.join(sep)
}

/// Shed the lowest-ranked pieces until the line fits `width` columns (None =
/// unlimited): one piece per step, or every piece of its sector that shares its
/// rank. When nothing is left to shed, the shortest form is returned as is.
fn fit_line(mut sectors: Vec<Sector>, width: Option<usize>, sep: &str) -> String {
    loop {
        let line = render_line(&sectors, sep);
        let w = match width {
            Some(w) => w,
            None => return line,
        };
        if display_width(&line) <= w {
            return line;
        }
        let mut best: Option<(u8, usize, usize)> = None;
        for (si, s) in sectors.iter().enumerate() {
            for (ii, it) in s.items.iter().enumerate() {
                if let Some(r) = it.next_rank() {
                    if best.map_or(true, |b| r < b.0) {
                        best = Some((r, si, ii));
                    }
                }
            }
        }
        match best {
            // pieces of that sector sharing the rank go in the same step: the unlit
            // lamps leave together rather than one by one
            Some((rank, si, _)) => {
                for it in sectors[si].items.iter_mut() {
                    if it.next_rank() == Some(rank) {
                        it.idx += 1;
                    }
                }
            }
            None => return line,
        }
    }
}

/// Columns a terminal uses for `s`: ANSI escape sequences take none, East Asian
/// wide characters and emoji take two, everything else one. This mirrors the
/// tables modern terminals draw with (the ASCII mode exists for the ones that don't).
fn display_width(s: &str) -> usize {
    let mut w = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: ESC [ params... final byte 0x40-0x7E (SGR colors end in 'm')
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&d) {
                        break;
                    }
                }
            }
            continue;
        }
        w += char_cols(c);
    }
    w
}

fn char_cols(c: char) -> usize {
    let u = c as u32;
    if u < 0x20 || (0x7F..0xA0).contains(&u) {
        return 0;
    }
    if matches!(u, 0x0300..=0x036F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F) {
        return 0; // combining marks, zero-width, variation selectors
    }
    let wide = matches!(
        u,
        0x1100..=0x115F
            | 0x231A..=0x231B
            | 0x2329..=0x232A
            | 0x23E9..=0x23EC
            | 0x23F0
            | 0x23F3
            | 0x25FD..=0x25FE
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267F
            | 0x2693
            | 0x26A1
            | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE
            | 0x26C4..=0x26C5
            | 0x26CE
            | 0x26D4
            | 0x26EA
            | 0x26F2..=0x26F3
            | 0x26F5
            | 0x26FA
            | 0x26FD
            | 0x2705
            | 0x270A..=0x270B
            | 0x2728
            | 0x274C
            | 0x274E
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27B0
            | 0x27BF
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F004
            | 0x1F0CF
            | 0x1F18E
            | 0x1F191..=0x1F19A
            | 0x1F200..=0x1F251
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F7E0..=0x1F7EB
            | 0x1F90C..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x20000..=0x3FFFD
    );
    if wide {
        2
    } else {
        1
    }
}

/// Columns each line may use: `--width N` (0 = unlimited), else STATUSLINE_WIDTH,
/// else the COLUMNS Claude Code sets before running the script, less a 2-column
/// margin for its own framing. None when nothing is known: no fitting.
fn target_width<I: IntoIterator<Item = String>>(
    args: I,
    env_width: Option<&str>,
    columns: Option<&str>,
) -> Option<usize> {
    fn num(s: &str) -> Option<usize> {
        s.trim().parse::<usize>().ok()
    }
    let mut explicit: Option<usize> = None;
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let v = match a.as_str() {
            "--width" => args.next().as_deref().and_then(num),
            s => s.strip_prefix("--width=").and_then(num),
        };
        if v.is_some() {
            explicit = v;
        }
    }
    match explicit.or_else(|| env_width.and_then(num)) {
        Some(0) => None,
        Some(w) => Some(w),
        None => columns.and_then(num).map(|c| c.saturating_sub(2)),
    }
}

// ---------------- minimal JSON ----------------
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(m) = self {
            m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn path(&self, keys: &[&str]) -> Option<&Json> {
        let mut cur = self;
        for k in keys {
            cur = cur.get(k)?;
        }
        Some(cur)
    }
    fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn as_f64(&self) -> Option<f64> {
        if let Json::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

fn parse(s: &str) -> Result<Json, ()> {
    let mut p = P {
        b: s.as_bytes(),
        i: 0,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(()); // trailing garbage
    }
    Ok(v)
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<Json, ()> {
        match self.peek() {
            Some(b'{') => self.obj(),
            Some(b'[') => self.arr(),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(_) => self.num(),
            None => Err(()),
        }
    }
    fn lit(&mut self, w: &[u8], v: Json) -> Result<Json, ()> {
        if self.b.len() - self.i >= w.len() && &self.b[self.i..self.i + w.len()] == w {
            self.i += w.len();
            Ok(v)
        } else {
            Err(())
        }
    }
    fn obj(&mut self) -> Result<Json, ()> {
        self.i += 1; // '{'
        let mut m = Vec::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(m));
        }
        loop {
            self.ws();
            if self.peek() != Some(b'"') {
                return Err(());
            }
            let k = self.string()?;
            self.ws();
            if self.peek() != Some(b':') {
                return Err(());
            }
            self.i += 1;
            self.ws();
            let v = self.value()?;
            m.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(m));
                }
                _ => return Err(()),
            }
        }
    }
    fn arr(&mut self) -> Result<Json, ()> {
        self.i += 1; // '['
        let mut a = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(a));
        }
        loop {
            self.ws();
            a.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(a));
                }
                _ => return Err(()),
            }
        }
    }
    fn string(&mut self) -> Result<String, ()> {
        self.i += 1; // opening quote
        let mut s = String::new();
        let mut start = self.i;
        loop {
            let c = self.peek().ok_or(())?;
            if c == b'"' {
                s.push_str(std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?);
                self.i += 1;
                return Ok(s);
            } else if c == b'\\' {
                s.push_str(std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?);
                self.i += 1;
                let e = self.peek().ok_or(())?;
                self.i += 1;
                match e {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'b' => s.push('\u{8}'),
                    b'f' => s.push('\u{c}'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' => {
                        let u1 = self.hex4()?;
                        let cp = if (0xD800..0xDC00).contains(&u1) {
                            // high surrogate: must be followed by \uDC00-\uDFFF
                            if self.peek() == Some(b'\\') && self.b.get(self.i + 1) == Some(&b'u')
                            {
                                self.i += 2;
                                let u2 = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&u2) {
                                    return Err(());
                                }
                                0x10000 + ((u1 - 0xD800) << 10) + (u2 - 0xDC00)
                            } else {
                                return Err(());
                            }
                        } else if (0xDC00..0xE000).contains(&u1) {
                            return Err(()); // lone low surrogate
                        } else {
                            u1
                        };
                        s.push(char::from_u32(cp).ok_or(())?);
                    }
                    _ => return Err(()),
                }
                start = self.i;
            } else {
                self.i += 1; // raw byte (multi-byte UTF-8 passes through untouched)
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, ()> {
        let mut v = 0u32;
        for _ in 0..4 {
            let c = self.peek().ok_or(())?;
            self.i += 1;
            v = v * 16
                + match c {
                    b'0'..=b'9' => (c - b'0') as u32,
                    b'a'..=b'f' => (c - b'a' + 10) as u32,
                    b'A'..=b'F' => (c - b'A' + 10) as u32,
                    _ => return Err(()),
                };
        }
        Ok(v)
    }
    fn num(&mut self) -> Result<Json, ()> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if self.i == start {
            return Err(());
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()
            .and_then(|t| t.parse::<f64>().ok())
            .map(Json::Num)
            .ok_or(())
    }
}

// ---------------- system stats: CPU busy%, RAM used%, swap used% ----------------

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Machine hostname, short form (domain stripped, e.g. "ip-10-0-1-23.ec2.internal"
/// -> "ip-10-0-1-23"). gethostname(2) on unix, COMPUTERNAME on Windows — both
/// zero-cost, no subprocess. Runs wherever the status line runs, so under SSH it
/// reports the *remote* box you're working on.
#[cfg(unix)]
fn hostname() -> Option<String> {
    extern "C" {
        fn gethostname(name: *mut u8, len: usize) -> i32;
    }
    let mut buf = [0u8; 256];
    if unsafe { gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
        return std::env::var("HOSTNAME").ok().filter(|s| !s.is_empty());
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let full = String::from_utf8_lossy(&buf[..end]).into_owned();
    full.split('.')
        .next()
        .filter(|s| !s.is_empty())
        .map(String::from)
}

#[cfg(windows)]
fn hostname() -> Option<String> {
    std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty())
}

#[cfg(not(any(unix, windows)))]
fn hostname() -> Option<String> {
    std::env::var("HOSTNAME").ok().filter(|s| !s.is_empty())
}

// -- cumulative (busy, total) CPU time since boot, per OS --

#[cfg(target_os = "macos")]
mod plat {
    use super::clip;
    use std::ffi::c_void;

    extern "C" {
        fn mach_host_self() -> u32;
        fn host_statistics(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        fn host_statistics64(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        fn host_page_size(host: u32, out: *mut usize) -> i32;
        fn sysctlbyname(
            name: *const u8,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> i32;
    }

    const HOST_CPU_LOAD_INFO: i32 = 3;
    const HOST_VM_INFO64: i32 = 4;

    /// <mach/vm_statistics.h> vm_statistics64 — 152 bytes, count 38
    #[repr(C)]
    #[allow(dead_code)]
    struct VmStats64 {
        free_count: u32,
        active_count: u32,
        inactive_count: u32,
        wire_count: u32,
        zero_fill_count: u64,
        reactivations: u64,
        pageins: u64,
        pageouts: u64,
        faults: u64,
        cow_faults: u64,
        lookups: u64,
        hits: u64,
        purges: u64,
        purgeable_count: u32,
        speculative_count: u32,
        decompressions: u64,
        compressions: u64,
        swapins: u64,
        swapouts: u64,
        compressor_page_count: u32,
        throttled_count: u32,
        external_page_count: u32,
        internal_page_count: u32,
        total_uncompressed_pages_in_compressor: u64,
    }

    /// <sys/sysctl.h> xsw_usage — field order is total, AVAIL, used
    #[repr(C)]
    #[allow(dead_code)]
    struct XswUsage {
        total: u64,
        avail: u64,
        used: u64,
        pagesize: u32,
        encrypted: u32, // boolean_t
    }

    pub fn cpu_counters() -> Option<(u64, u64)> {
        unsafe {
            let mut ticks = [0u32; 4]; // user, system, idle, nice
            let mut count = 4u32;
            if host_statistics(
                mach_host_self(),
                HOST_CPU_LOAD_INFO,
                ticks.as_mut_ptr() as *mut i32,
                &mut count,
            ) != 0
            {
                return None;
            }
            let (u, s, i, n) = (
                ticks[0] as u64,
                ticks[1] as u64,
                ticks[2] as u64,
                ticks[3] as u64,
            );
            Some((u + s + n, u + s + n + i))
        }
    }

    pub fn mem() -> (Option<f64>, Option<f64>) {
        let mut ram = None;
        let mut swap = None;
        unsafe {
            let host = mach_host_self();
            // RAM: (active + wired + compressed) / total — Activity-Monitor-style "used"
            let mut page: usize = 0;
            if host_page_size(host, &mut page) != 0 || page == 0 {
                page = 4096;
            }
            let mut vs: VmStats64 = std::mem::zeroed();
            let mut count = (std::mem::size_of::<VmStats64>() / 4) as u32;
            if host_statistics64(
                host,
                HOST_VM_INFO64,
                &mut vs as *mut _ as *mut i32,
                &mut count,
            ) == 0
            {
                let used = (vs.active_count as u64
                    + vs.wire_count as u64
                    + vs.compressor_page_count as u64)
                    * page as u64;
                let mut total: u64 = 0;
                let mut len = std::mem::size_of::<u64>();
                if sysctlbyname(
                    b"hw.memsize\0".as_ptr(),
                    &mut total as *mut _ as *mut c_void,
                    &mut len,
                    std::ptr::null(),
                    0,
                ) == 0
                    && total > 0
                {
                    ram = Some(clip(used as f64 / total as f64 * 100.0));
                }
            }
            // swap ("VM"): macOS creates/deflates the swap file on demand, so
            // total == 0 is a common, legitimate "nothing swapped" state, not
            // a read failure — report 0% instead of hiding the segment.
            let mut xs: XswUsage = std::mem::zeroed();
            let mut len = std::mem::size_of::<XswUsage>();
            if sysctlbyname(
                b"vm.swapusage\0".as_ptr(),
                &mut xs as *mut _ as *mut c_void,
                &mut len,
                std::ptr::null(),
                0,
            ) == 0
            {
                swap = Some(if xs.total > 0 {
                    clip(xs.used as f64 / xs.total as f64 * 100.0)
                } else {
                    0.0
                });
            }
        }
        (ram, swap)
    }
}

#[cfg(target_os = "linux")]
mod plat {
    use super::clip;
    use std::fs;

    pub fn cpu_counters() -> Option<(u64, u64)> {
        let s = fs::read_to_string("/proc/stat").ok()?;
        let v: Vec<u64> = s
            .lines()
            .next()?
            .split_whitespace()
            .skip(1)
            .filter_map(|t| t.parse().ok())
            .collect();
        if v.len() < 4 {
            return None;
        }
        let idle = v[3] + v.get(4).copied().unwrap_or(0); // idle + iowait
        // sum only the 8 standard fields (user..steal); guest/guest_nice (fields
        // 9/10, kernel >= 2.6.24) are already counted inside user/nice, so
        // summing all fields would double-count them and understate CPU% on
        // hosts running VMs.
        let total: u64 = v.iter().take(8).sum();
        Some((total - idle, total))
    }

    pub fn mem() -> (Option<f64>, Option<f64>) {
        let s = match fs::read_to_string("/proc/meminfo") {
            Ok(s) => s,
            Err(_) => return (None, None),
        };
        let (mut total, mut free, mut buffers, mut cached, mut st, mut sf) =
            (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
        let mut avail: Option<f64> = None;
        for line in s.lines() {
            let mut it = line.splitn(2, ':');
            let k = it.next().unwrap_or("");
            let v: f64 = it
                .next()
                .unwrap_or("")
                .split_whitespace()
                .next()
                .and_then(|t| t.parse().ok())
                .unwrap_or(0.0); // kB
            match k {
                "MemTotal" => total = v,
                "MemAvailable" => avail = Some(v),
                "MemFree" => free = v,
                "Buffers" => buffers = v,
                "Cached" => cached = v,
                "SwapTotal" => st = v,
                "SwapFree" => sf = v,
                _ => {}
            }
        }
        let avail = avail.unwrap_or(free + buffers + cached);
        let ram = if total > 0.0 {
            Some(clip((total - avail) / total * 100.0))
        } else {
            None
        };
        // SwapTotal == 0 means no swap configured — legitimately 0% used, not unknown.
        let swap = Some(if st > 0.0 {
            clip((st - sf) / st * 100.0)
        } else {
            0.0
        });
        (ram, swap)
    }
}

#[cfg(target_os = "windows")]
mod plat {
    use super::clip;

    #[repr(C)]
    struct Filetime {
        lo: u32,
        hi: u32,
    }
    #[repr(C)]
    #[allow(dead_code)]
    struct MemStatusEx {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page: u64,
        avail_page: u64,
        total_virt: u64,
        avail_virt: u64,
        avail_ext: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemTimes(
            idle: *mut Filetime,
            kernel: *mut Filetime,
            user: *mut Filetime,
        ) -> i32;
        fn GlobalMemoryStatusEx(m: *mut MemStatusEx) -> i32;
    }

    fn ft(f: &Filetime) -> u64 {
        ((f.hi as u64) << 32) | f.lo as u64
    }

    pub fn cpu_counters() -> Option<(u64, u64)> {
        unsafe {
            let (mut i, mut k, mut u) = (
                Filetime { lo: 0, hi: 0 },
                Filetime { lo: 0, hi: 0 },
                Filetime { lo: 0, hi: 0 },
            );
            if GetSystemTimes(&mut i, &mut k, &mut u) == 0 {
                return None;
            }
            let (i, k, u) = (ft(&i), ft(&k), ft(&u));
            // kernel time already includes idle, so k+u >= i in principle;
            // saturate defensively since this path is untested in practice.
            Some(((k + u).saturating_sub(i), k + u))
        }
    }

    pub fn mem() -> (Option<f64>, Option<f64>) {
        unsafe {
            let mut m: MemStatusEx = std::mem::zeroed();
            m.length = std::mem::size_of::<MemStatusEx>() as u32;
            if GlobalMemoryStatusEx(&mut m) == 0 {
                return (None, None);
            }
            let ram = Some(clip(m.load as f64));
            // total_page == 0 means no page file configured — legitimately 0%, not unknown.
            let swap = Some(if m.total_page > 0 {
                clip((m.total_page - m.avail_page) as f64 / m.total_page as f64 * 100.0)
            } else {
                0.0
            });
            (ram, swap)
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod plat {
    pub fn cpu_counters() -> Option<(u64, u64)> {
        None
    }
    pub fn mem() -> (Option<f64>, Option<f64>) {
        (None, None)
    }
}

// ---------------- GPU utilisation ----------------
// "GPU nn%": how busy the busiest GPU is, read the way each platform exposes it —
// no root, no vendor tool, nothing to install:
//   Windows  NVIDIA        nvml.dll (shipped with the driver): exact, about 1 ms
//            AMD / Intel / any   the "GPU Engine" performance counters Task Manager
//                          draws its GPU graph from (PDH): the busiest engine
//   Linux    AMD           /sys/class/drm/card*/device/gpu_busy_percent (amdgpu)
//            NVIDIA        libnvidia-ml.so.1 (shipped with the driver) via dlopen
//   macOS    ioreg IOAccelerator "Device Utilization %"  (the one subprocess, every 3 s)
// Nothing readable (no GPU, VM, container, driver missing) → None, and the segment
// is simply not drawn (a server / EC2 box without a GPU just skips a few failed
// lookups; Intel integrated graphics on Linux has no counter to read). STATUSLINE_GPU=off
// hides it; STATUSLINE_GPU=pdh forces the Windows counter path, which never touches the
// driver (the way to keep a laptop's sleeping NVIDIA dGPU asleep). That path is slow —
// ~0.2 s just to list the counter instances plus a 0.1 s sample — so it runs at most
// every 5 s per session and the answer is reused in between (macOS's ioreg and Linux's
// NVML, 3 s). On Linux a runtime-suspended NVIDIA GPU is not read, so polling never
// wakes it: it shows 0%, or nothing if an Intel iGPU we cannot measure sits beside it.
mod gpu {
    use super::clip;

    #[allow(dead_code)]
    pub fn max_of(a: Option<f64>, b: Option<f64>) -> Option<f64> {
        match (a, b) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, None) => x,
            (None, y) => y,
        }
    }

    pub fn percent(sid: &str) -> Option<f64> {
        match std::env::var("STATUSLINE_GPU").ok().as_deref().map(str::trim) {
            Some("0") | Some("off") | Some("none") | Some("false") => return None,
            #[cfg(target_os = "windows")]
            Some("pdh") => return cached(sid, 5.0, 10.0, pdh::busiest).map(clip),
            _ => {}
        }
        read(sid).map(clip)
    }

    #[cfg(target_os = "windows")]
    fn read(sid: &str) -> Option<f64> {
        nvml::max_util().or_else(|| cached(sid, 5.0, 10.0, pdh::busiest))
    }

    /// `f()` at most every `ttl` seconds per session — a failed read (`None`: no GPU
    /// counters at all) is remembered for `ttl_none` — with the last answer kept in
    /// this session's state file. For the readers that cost far more than a refresh
    /// can spare: PDH (~0.3 s), macOS's `ioreg` (a subprocess), and NVML on Linux (each
    /// init/shutdown pair can make a driver without persistence mode re-initialise the GPU).
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    fn cached(sid: &str, ttl: f64, ttl_none: f64, f: impl FnOnce() -> Option<f64>) -> Option<f64> {
        cached_at(&super::state_path(sid, "gpu.json"), ttl, ttl_none, f)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", test))]
    pub fn cached_at(
        path: &std::path::Path,
        ttl: f64,
        ttl_none: f64,
        f: impl FnOnce() -> Option<f64>,
    ) -> Option<f64> {
        use super::Json;
        use std::time::{SystemTime, UNIX_EPOCH};
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let stored = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| super::parse(t.trim()).ok());
        if let Some(st) = &stored {
            let t = st.get("t").and_then(Json::as_f64).unwrap_or(0.0);
            let v = st.get("v").and_then(Json::as_f64);
            let limit = if v.is_some() { ttl } else { ttl_none };
            if now >= t && now - t < limit {
                return v;
            }
        }
        let v = f();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let body = match v {
            Some(x) => format!("{{\"t\": {:.6}, \"v\": {:.2}}}", now, x),
            None => format!("{{\"t\": {:.6}, \"v\": null}}", now),
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        v
    }

    #[cfg(target_os = "linux")]
    fn read(sid: &str) -> Option<f64> {
        let pci = linux::pci_scan();
        let nvidia = if pci.nvidia && !pci.nvidia_awake {
            // asleep: don't wake it. 0% is only honest when it is the machine's one
            // GPU — beside an Intel iGPU we cannot read, say nothing instead.
            if pci.unmeasured {
                None
            } else {
                Some(0.0)
            }
        } else if pci.nvidia || linux::nvidia_driver_loaded() {
            cached(sid, 3.0, 30.0, nvml::max_util)
        } else {
            None // no NVIDIA driver: nothing for NVML to find, and no state file written
        };
        max_of(linux::amd_busy(), nvidia)
    }

    #[cfg(target_os = "macos")]
    fn read(sid: &str) -> Option<f64> {
        cached(sid, 3.0, 30.0, ioreg)
    }

    #[cfg(target_os = "macos")]
    fn ioreg() -> Option<f64> {
        use std::process::{Command, Stdio};
        let out = Command::new("/usr/sbin/ioreg")
            .args(["-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        parse_ioreg(&String::from_utf8_lossy(&out.stdout))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    fn read(_sid: &str) -> Option<f64> {
        None
    }

    /// macOS: every `"Device Utilization %"=NN` in `ioreg -c IOAccelerator` output
    /// (one per GPU) → the largest.
    #[allow(dead_code)]
    pub fn parse_ioreg(text: &str) -> Option<f64> {
        let key = "\"Device Utilization %\"";
        let mut best: Option<f64> = None;
        let mut rest = text;
        while let Some(i) = rest.find(key) {
            rest = &rest[i + key.len()..];
            let after = match rest.trim_start().strip_prefix('=') {
                Some(a) => a.trim_start(),
                None => continue,
            };
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<f64>() {
                best = max_of(best, Some(v));
            }
        }
        best.map(clip)
    }

    /// Windows "GPU Engine" counter instances → the busiest engine's %. A name looks
    /// like `pid_4396_luid_0x00000000_0x00013dcd_phys_0_eng_0_engtype_3D`: one per
    /// (process, engine). The processes sharing an engine are summed, then the busiest
    /// engine (3D, Compute, Copy, VideoDecode …) of any adapter wins — the figure Task
    /// Manager shows as the GPU's headline percentage.
    ///
    /// `adapters`, when known, lists the LUIDs (`luid_0x…_0x…`) of the real GPUs: the
    /// engines of anything else — the software renderer every Windows box has, which
    /// is all a GPU-less VM or EC2 instance has — are left out.
    #[allow(dead_code)]
    pub fn busiest_engine(items: &[(String, f64)], adapters: Option<&[String]>) -> Option<f64> {
        let mut sums: Vec<(String, f64)> = Vec::new();
        for (name, v) in items {
            if !v.is_finite() {
                continue;
            }
            let n = name.to_ascii_lowercase();
            let key = match n.find("luid_") {
                Some(i) => n[i..].to_string(),
                None => continue,
            };
            if let Some(list) = adapters {
                if !list.iter().any(|l| key.starts_with(l.as_str())) {
                    continue;
                }
            }
            match sums.iter_mut().find(|(k, _)| *k == key) {
                Some(e) => e.1 += *v,
                None => sums.push((key, *v)),
            }
        }
        sums.iter().fold(None, |m, e| max_of(m, Some(e.1))).map(clip)
    }

    // ---- NVIDIA: NVML, loaded at run time (a machine without the driver just gets None) ----
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    mod nvml {
        use std::ffi::c_void;

        #[cfg(target_os = "windows")]
        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
            fn FreeLibrary(module: *mut c_void) -> i32;
        }

        #[cfg(target_os = "linux")]
        #[link(name = "dl")]
        extern "C" {
            fn dlopen(name: *const u8, flags: i32) -> *mut c_void;
            fn dlsym(handle: *mut c_void, name: *const u8) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> i32;
        }

        #[cfg(target_os = "windows")]
        unsafe fn open() -> *mut c_void {
            // System32 only (0x800 = LOAD_LIBRARY_SEARCH_SYSTEM32): never a stray
            // nvml.dll next to the exe or in the current directory.
            let name: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            let h = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), 0x800);
            if !h.is_null() {
                return h;
            }
            // drivers older than the DCH model keep it in the NVSMI folder (absolute
            // path, so nothing is searched for)
            let old: Vec<u16> = "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll\0"
                .encode_utf16()
                .collect();
            LoadLibraryExW(old.as_ptr(), std::ptr::null_mut(), 0x900) // SYSTEM32 | DLL_LOAD_DIR
        }
        #[cfg(target_os = "windows")]
        unsafe fn sym(lib: *mut c_void, name: &[u8]) -> *mut c_void {
            GetProcAddress(lib, name.as_ptr())
        }
        #[cfg(target_os = "windows")]
        unsafe fn close(lib: *mut c_void) {
            FreeLibrary(lib);
        }

        #[cfg(target_os = "linux")]
        unsafe fn open() -> *mut c_void {
            // RTLD_NOW; the second path is where WSL2 keeps the Windows driver's copy
            for p in [
                &b"libnvidia-ml.so.1\0"[..],
                &b"/usr/lib/wsl/lib/libnvidia-ml.so.1\0"[..],
            ] {
                let h = dlopen(p.as_ptr(), 2);
                if !h.is_null() {
                    return h;
                }
            }
            std::ptr::null_mut()
        }
        #[cfg(target_os = "linux")]
        unsafe fn sym(lib: *mut c_void, name: &[u8]) -> *mut c_void {
            dlsym(lib, name.as_ptr())
        }
        #[cfg(target_os = "linux")]
        unsafe fn close(lib: *mut c_void) {
            dlclose(lib);
        }

        #[repr(C)]
        struct Util {
            gpu: u32,
            memory: u32,
        }

        /// The busiest NVIDIA GPU's utilisation (over NVML's last sample window,
        /// 1/6 s – 1 s), or None without a driver / device.
        pub fn max_util() -> Option<f64> {
            unsafe {
                let lib = open();
                if lib.is_null() {
                    return None;
                }
                let r = query(lib);
                close(lib);
                r
            }
        }

        unsafe fn query(lib: *mut c_void) -> Option<f64> {
            // NVML_API_CALL is __stdcall on Windows ("system" = cdecl everywhere else)
            type Init = unsafe extern "system" fn() -> i32;
            type Count = unsafe extern "system" fn(*mut u32) -> i32;
            type Handle = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
            type Rates = unsafe extern "system" fn(*mut c_void, *mut Util) -> i32;
            type Shutdown = unsafe extern "system" fn() -> i32;
            let (init, count, handle, rates, shutdown) = (
                sym(lib, b"nvmlInit_v2\0"),
                sym(lib, b"nvmlDeviceGetCount_v2\0"),
                sym(lib, b"nvmlDeviceGetHandleByIndex_v2\0"),
                sym(lib, b"nvmlDeviceGetUtilizationRates\0"),
                sym(lib, b"nvmlShutdown\0"),
            );
            if init.is_null() || count.is_null() || handle.is_null() || rates.is_null() {
                return None;
            }
            let init: Init = std::mem::transmute(init);
            let count: Count = std::mem::transmute(count);
            let handle: Handle = std::mem::transmute(handle);
            let rates: Rates = std::mem::transmute(rates);
            if init() != 0 {
                return None;
            }
            let mut best: Option<f64> = None;
            let mut n = 0u32;
            if count(&mut n) == 0 {
                for i in 0..n.min(16) {
                    let mut h: *mut c_void = std::ptr::null_mut();
                    if handle(i, &mut h) != 0 {
                        continue;
                    }
                    let mut u = Util { gpu: 0, memory: 0 };
                    if rates(h, &mut u) == 0 {
                        best = super::max_of(best, Some(u.gpu as f64));
                    }
                }
            }
            if !shutdown.is_null() {
                let shutdown: Shutdown = std::mem::transmute(shutdown);
                shutdown();
            }
            best
        }
    }

    // ---- Windows, any vendor: PDH "GPU Engine" counters (Windows 10 1709+ / WDDM 2.0+) ----
    #[cfg(target_os = "windows")]
    mod pdh {
        use std::time::Duration;

        /// PDH_FMT_COUNTERVALUE: a DWORD status, then the (8-aligned) value union
        #[repr(C)]
        struct FmtValue {
            status: u32,
            value: f64,
        }

        /// PDH_FMT_COUNTERVALUE_ITEM_W — 24 bytes on x64, and also on x86, where the
        /// 8-aligned FmtValue starts at offset 8 (a flat name/status/value struct
        /// would be 16 bytes there and misread every item after the first)
        #[repr(C)]
        struct Item {
            name: *const u16,
            fmt: FmtValue,
        }

        #[link(name = "pdh")]
        extern "system" {
            fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut isize) -> i32;
            fn PdhAddEnglishCounterW(
                query: isize,
                path: *const u16,
                user: usize,
                counter: *mut isize,
            ) -> i32;
            fn PdhCollectQueryData(query: isize) -> i32;
            fn PdhGetFormattedCounterArrayW(
                counter: isize,
                format: u32,
                size: *mut u32,
                count: *mut u32,
                buffer: *mut Item,
            ) -> i32;
            fn PdhCloseQuery(query: isize) -> i32;
        }

        /// A rate counter needs two samples, so this waits 100 ms between them. Only the
        /// hardware adapters DXGI reports count; with none (a GPU-less VM / EC2 box) the
        /// counters are not read at all.
        pub fn busiest() -> Option<f64> {
            let hw = super::dxgi::hardware_luids();
            if hw.as_ref().map_or(false, |h| h.is_empty()) {
                return None;
            }
            unsafe {
                let mut q: isize = 0;
                if PdhOpenQueryW(std::ptr::null(), 0, &mut q) != 0 {
                    return None;
                }
                let r = sample(q, hw.as_deref());
                PdhCloseQuery(q);
                r
            }
        }

        unsafe fn sample(q: isize, adapters: Option<&[String]>) -> Option<f64> {
            let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0"
                .encode_utf16()
                .collect();
            let mut c: isize = 0;
            if PdhAddEnglishCounterW(q, path.as_ptr(), 0, &mut c) != 0 {
                return None;
            }
            if PdhCollectQueryData(q) != 0 {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
            if PdhCollectQueryData(q) != 0 {
                return None;
            }
            const PDH_FMT_DOUBLE: u32 = 0x200;
            const PDH_MORE_DATA: u32 = 0x8000_07D2;
            // The first call (no buffer) only reports the size needed. The instance
            // list can grow before the second one — a process starting mid-sample —
            // which answers PDH_MORE_DATA again, so ask a few times.
            let (mut size, mut count) = (0u32, 0u32);
            // u64 elements keep the buffer 8-byte aligned for the Item array
            let mut buf: Vec<u64> = Vec::new();
            let mut got = false;
            for _ in 0..4 {
                let ptr = if buf.is_empty() {
                    std::ptr::null_mut()
                } else {
                    buf.as_mut_ptr() as *mut Item
                };
                let r = PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, ptr);
                if r == 0 {
                    got = true;
                    break;
                }
                if r as u32 != PDH_MORE_DATA || size == 0 {
                    return None;
                }
                buf = vec![0u64; size as usize / 8 + 1];
            }
            if !got {
                return None;
            }
            let items = std::slice::from_raw_parts(buf.as_ptr() as *const Item, count as usize);
            let mut v: Vec<(String, f64)> = Vec::new();
            for it in items {
                // PDH_CSTATUS_VALID_DATA (0) / PDH_CSTATUS_NEW_DATA (1)
                if it.fmt.status > 1 || it.name.is_null() {
                    continue;
                }
                let mut len = 0usize;
                while *it.name.add(len) != 0 {
                    len += 1;
                }
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.name, len));
                v.push((name, it.fmt.value));
            }
            super::busiest_engine(&v, adapters)
        }
    }

    // ---- Windows: which adapters are real GPUs (DXGI) ----
    #[cfg(target_os = "windows")]
    pub mod dxgi {
        use std::ffi::c_void;

        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        }

        #[repr(C)]
        struct Guid {
            d1: u32,
            d2: u16,
            d3: u16,
            d4: [u8; 8],
        }
        // IID_IDXGIFactory1 {770aae78-f26f-4dba-a829-253c83d1b387}
        const IID_IDXGI_FACTORY1: Guid = Guid {
            d1: 0x770a_ae78,
            d2: 0xf26f,
            d3: 0x4dba,
            d4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
        };

        /// DXGI_ADAPTER_DESC1
        #[repr(C)]
        struct Desc1 {
            description: [u16; 128],
            vendor_id: u32,
            device_id: u32,
            sub_sys_id: u32,
            revision: u32,
            dedicated_video_memory: usize,
            dedicated_system_memory: usize,
            shared_system_memory: usize,
            luid_low: u32,
            luid_high: i32,
            flags: u32,
        }
        const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
        const VENDOR_MICROSOFT: u32 = 0x1414; // Basic Render Driver, remote-display adapters

        type Create = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        type EnumAdapters1 = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
        type GetDesc1 = unsafe extern "system" fn(*mut c_void, *mut Desc1) -> i32;

        /// Slot `i` of a COM object's vtable.
        unsafe fn slot(obj: *mut c_void, i: usize) -> *const c_void {
            let vtbl = *(obj as *const *const *const c_void);
            *vtbl.add(i)
        }

        unsafe fn release(obj: *mut c_void) {
            let f: Release = std::mem::transmute(slot(obj, 2)); // IUnknown::Release
            f(obj);
        }

        /// The LUIDs of the hardware adapters, spelled as in the PDH instance names
        /// ("luid_0x00000000_0x00013dcd"); None when DXGI cannot be asked. Loaded only
        /// here (System32 only) so the usual refresh never pays for dxgi.dll.
        pub fn hardware_luids() -> Option<Vec<String>> {
            unsafe {
                let name: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
                let lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), 0x800);
                if lib.is_null() {
                    return None;
                }
                // dxgi.dll stays loaded: it may keep threads of its own, and the
                // process is about to exit anyway
                let create = GetProcAddress(lib, b"CreateDXGIFactory1\0".as_ptr());
                if create.is_null() {
                    return None;
                }
                let create: Create = std::mem::transmute(create);
                let mut factory: *mut c_void = std::ptr::null_mut();
                if create(&IID_IDXGI_FACTORY1, &mut factory) < 0 || factory.is_null() {
                    return None;
                }
                // IDXGIFactory1::EnumAdapters1 = slot 12 (IUnknown 3 + IDXGIObject 4 +
                // IDXGIFactory 5); IDXGIAdapter1::GetDesc1 = slot 10 (3 + 4 + IDXGIAdapter 3)
                let enum_adapters: EnumAdapters1 = std::mem::transmute(slot(factory, 12));
                let mut out = Vec::new();
                for i in 0..16u32 {
                    let mut a: *mut c_void = std::ptr::null_mut();
                    // DXGI_ERROR_NOT_FOUND (negative) ends the list
                    if enum_adapters(factory, i, &mut a) < 0 || a.is_null() {
                        break;
                    }
                    let get_desc: GetDesc1 = std::mem::transmute(slot(a, 10));
                    let mut d: Desc1 = std::mem::zeroed();
                    if get_desc(a, &mut d) >= 0
                        && d.flags & DXGI_ADAPTER_FLAG_SOFTWARE == 0
                        && d.vendor_id != VENDOR_MICROSOFT
                    {
                        out.push(format!(
                            "luid_0x{:08x}_0x{:08x}",
                            d.luid_high as u32, d.luid_low
                        ));
                    }
                    release(a);
                }
                release(factory);
                Some(out)
            }
        }
    }

    // ---- Linux: amdgpu's sysfs counter, and "is this GPU asleep?" ----
    #[cfg(target_os = "linux")]
    mod linux {
        use super::max_of;
        use std::fs;
        use std::path::Path;

        fn read_trim(p: &Path) -> Option<String> {
            fs::read_to_string(p).ok().map(|s| s.trim().to_string())
        }

        /// Runtime-suspended PCI device. Reading its counters would wake it (a hybrid
        /// laptop's dGPU idles at 0 W and a 1 Hz poll would keep it up), and a sleeping
        /// GPU is 0% busy anyway. A device without the file counts as awake.
        fn asleep(dev: &Path) -> bool {
            matches!(
                read_trim(&dev.join("power/runtime_status")).as_deref(),
                Some("suspended") | Some("suspending")
            )
        }

        /// amdgpu exposes the busy percentage as a plain file; Intel's i915/xe has no
        /// such file and is left out (no GPU meter rather than a wrong one).
        pub fn amd_busy() -> Option<f64> {
            let mut best: Option<f64> = None;
            for e in fs::read_dir("/sys/class/drm").ok()?.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                // "card0", not the "card0-DP-1" connector entries
                if !name.starts_with("card") || name.contains('-') {
                    continue;
                }
                let dev = e.path().join("device");
                let file = dev.join("gpu_busy_percent");
                if !file.exists() {
                    continue;
                }
                let v = if asleep(&dev) {
                    Some(0.0)
                } else {
                    read_trim(&file).and_then(|s| s.parse::<f64>().ok())
                };
                best = max_of(best, v);
            }
            best
        }

        /// The NVIDIA kernel driver is loaded (/proc/driver/nvidia, also mounted into GPU
        /// containers) or this is WSL2, whose GPU (/dev/dxg) is not on a PCI bus.
        pub fn nvidia_driver_loaded() -> bool {
            ["/proc/driver/nvidia/version", "/dev/nvidiactl", "/dev/dxg"]
                .iter()
                .any(|p| Path::new(p).exists())
        }

        pub struct Pci {
            /// an NVIDIA display device is on the bus
            pub nvidia: bool,
            /// at least one of them is not runtime-suspended
            pub nvidia_awake: bool,
            /// a display adapter this module cannot read (Intel, a virtual VGA …)
            pub unmeasured: bool,
        }

        /// The PCI display devices (class 0x03xx): which are NVIDIA, are they asleep —
        /// NVML would wake them — and is there anything else we cannot measure.
        pub fn pci_scan() -> Pci {
            let mut p = Pci {
                nvidia: false,
                nvidia_awake: false,
                unmeasured: false,
            };
            let rd = match fs::read_dir("/sys/bus/pci/devices") {
                Ok(r) => r,
                Err(_) => return p,
            };
            for e in rd.flatten() {
                let d = e.path();
                if !read_trim(&d.join("class")).map_or(false, |c| c.starts_with("0x03")) {
                    continue;
                }
                match read_trim(&d.join("vendor")).as_deref() {
                    Some("0x10de") => {
                        p.nvidia = true;
                        if !asleep(&d) {
                            p.nvidia_awake = true;
                        }
                    }
                    Some("0x1002") => {} // AMD: amd_busy() reads it
                    _ => p.unmeasured = true,
                }
            }
            p
        }
    }
}

// ---------------- update check ----------------
// The version tag at the far right gains "↑26.12.12" (blue; "^26.12.12" in ASCII)
// once the repo's main branch carries a newer VERSION than this build. Asked at most
// every 6 hours per machine, and never by the refresh itself: when the last answer is
// older than that, the refresh starts `<this binary> --update-check` in the
// background — no waiting, no inherited pipes — and goes on with what it had. That
// child runs curl once for the first 16 KB of statusline.rs on
// raw.githubusercontent.com and records the VERSION it finds in
// ~/.claude/.statusline-update.json. Offline, no curl, a proxy in the way: no
// marker and no error. STATUSLINE_UPDATE_CHECK=off turns it off (no request, no
// marker); STATUSLINE_UPDATE_URL (http/https only) points it at a fork's copy of
// statusline.rs. It only tells; updating stays the installer one-liner.
mod update {
    use super::{fg, home, parse, Item, Json, C_DIM, RESET, R_UPDATE, R_VERSION, VERSION};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    const URL: &str =
        "https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/statusline.rs";
    const EVERY: f64 = 6.0 * 3600.0;

    fn state_file() -> PathBuf {
        home().join(".claude").join(".statusline-update.json")
    }

    /// STATUSLINE_UPDATE_URL when it is an http(s) URL — never something curl would
    /// read as an option — else the upstream file.
    fn url() -> String {
        std::env::var("STATUSLINE_UPDATE_URL")
            .ok()
            .map(|u| u.trim().to_string())
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .unwrap_or_else(|| URL.to_string())
    }

    fn now() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn enabled() -> bool {
        !matches!(
            std::env::var("STATUSLINE_UPDATE_CHECK").ok().as_deref().map(str::trim),
            Some("0") | Some("off") | Some("false") | Some("no") | Some("none")
        )
    }

    /// The newer version to announce, if any. Starts a background check when the last
    /// one is 6 hours old or there never was one.
    pub fn newer() -> Option<String> {
        if !enabled() {
            return None;
        }
        newer_at(&state_file(), now(), VERSION, spawn_check)
    }

    /// The state file holds `t` (the last check started) and `latest` (the repo's
    /// VERSION as last seen). `spawn` runs when a check is due; the new `t` is written
    /// first, so sessions refreshing at the same moment don't all start one.
    pub fn newer_at(path: &Path, now: f64, current: &str, spawn: impl FnOnce()) -> Option<String> {
        let st = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| parse(t.trim()).ok());
        let t = st.as_ref().and_then(|s| s.get("t")).and_then(Json::as_f64);
        let latest = st
            .as_ref()
            .and_then(|s| s.get("latest"))
            .and_then(Json::as_str)
            .filter(|v| key_of(v).is_some())
            .map(String::from);
        // never checked, 6 h ago, or a time from the future (the clock moved back)
        let due = t.map_or(true, |t| now < t || now - t >= EVERY);
        if due {
            write_state(path, now, latest.as_deref());
            spawn();
        }
        latest.filter(|l| is_newer(l, current))
    }

    fn write_state(path: &Path, t: f64, latest: Option<&str>) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let body = match latest {
            Some(v) => format!("{{\"t\": {:.6}, \"latest\": \"{}\"}}", t, v),
            None => format!("{{\"t\": {:.6}, \"latest\": null}}", t),
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// `const VERSION: &str = "…";` in a piece of statusline.rs → the version.
    pub fn version_in(text: &str) -> Option<String> {
        let key = "const VERSION: &str = \"";
        let rest = &text[text.find(key)? + key.len()..];
        let v = &rest[..rest.find('"')?];
        key_of(v).map(|_| v.to_string())
    }

    /// "26.12.09.2" → [26, 12, 9, 2]: digits and dots only, compared part by part
    /// (a day's first build, "26.12.09", sorts before its ".2").
    fn key_of(v: &str) -> Option<Vec<u32>> {
        if v.is_empty() || v.len() > 24 || !v.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return None;
        }
        v.split('.').map(|p| p.parse::<u32>().ok()).collect()
    }

    pub fn is_newer(latest: &str, current: &str) -> bool {
        match (key_of(latest), key_of(current)) {
            (Some(a), Some(b)) => a > b,
            _ => false,
        }
    }

    /// The version tag, plus "↑<latest>" when there is a newer one. On a narrow line
    /// the tag goes first (R_VERSION) and the marker much later (R_UPDATE).
    pub fn version_item(latest: Option<&str>, ascii: bool) -> Item {
        let tag = format!("{}v{}{}", C_DIM, VERSION, RESET);
        match latest {
            None => Item::optional(tag, R_VERSION),
            Some(v) => {
                let mark = format!("{}{}{}{}", fg(75), if ascii { "^" } else { "↑" }, v, RESET);
                Item::steps(
                    vec![format!("{} {}", tag, mark), mark, String::new()],
                    vec![R_VERSION, R_UPDATE],
                )
            }
        }
    }

    fn spawn_check() {
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return,
        };
        let mut cmd = Command::new(exe);
        cmd.arg("--update-check")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut cmd);
        keep_std_handles_to_ourselves();
        let _ = cmd.spawn();
    }

    /// Windows hands every inheritable handle to a child, whatever its own stdio is
    /// set to — our stdout pipe included, and Claude Code reads that pipe until it
    /// closes: the refresh would wait out the whole check. So mark our three standard
    /// handles non-inheritable first. (Unix replaces the child's 0/1/2 and closes the
    /// rest on exec: nothing to do.)
    #[cfg(windows)]
    fn keep_std_handles_to_ourselves() {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(which: u32) -> *mut c_void;
            fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
        }
        const HANDLE_FLAG_INHERIT: u32 = 1;
        // STD_INPUT_HANDLE / STD_OUTPUT_HANDLE / STD_ERROR_HANDLE = (DWORD)-10 / -11 / -12
        for which in [-10i32, -11, -12] {
            unsafe {
                let h = GetStdHandle(which as u32);
                if !h.is_null() && h as isize != -1 {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }

    #[cfg(not(windows))]
    fn keep_std_handles_to_ourselves() {}

    /// `--update-check`: the background half. Writes only on success, so a failed
    /// attempt keeps the last answer until the next round.
    pub fn run_check() {
        if !enabled() {
            return;
        }
        let mut cmd = Command::new(curl());
        cmd.args(["-fsSL", "--max-time", "20", "-r", "0-16383"])
            .arg(url())
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut cmd);
        let found = cmd
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| version_in(&String::from_utf8_lossy(&o.stdout)));
        if let Some(v) = found {
            write_state(&state_file(), now(), Some(&v));
        }
    }

    /// Windows: System32's curl.exe (Windows 10 1803+) rather than whatever a search
    /// finds first; elsewhere the one on PATH.
    fn curl() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("SystemRoot") {
                let p = PathBuf::from(root).join("System32").join("curl.exe");
                if p.exists() {
                    return p;
                }
            }
        }
        PathBuf::from("curl")
    }

    #[cfg(windows)]
    fn detach(cmd: &mut Command) {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP: no console flash, and not hit
        // by a Ctrl+C aimed at the status line
        cmd.creation_flags(0x0800_0000 | 0x0000_0200);
    }

    #[cfg(unix)]
    fn detach(cmd: &mut Command) {
        use std::os::unix::process::CommandExt;
        // its own process group: outlives a kill of the status line's group
        cmd.process_group(0);
    }

    #[cfg(not(any(windows, unix)))]
    fn detach(_cmd: &mut Command) {}
}

/// Delta busy% between two (busy, total) tick snapshots, or None if the
/// tick counter hasn't advanced yet (see `cpu_percent` for why that happens).
fn delta_pct(p: (u64, u64), c: (u64, u64)) -> Option<f64> {
    let db = c.0.saturating_sub(p.0) as f64;
    let dt = c.1.saturating_sub(p.1) as f64;
    if dt > 0.0 {
        Some(clip(db / dt * 100.0))
    } else {
        None
    }
}

/// Where this session caches its CPU counters: one file per Claude Code session
/// under ~/.claude/.statusline-cpu/. A single shared file meant two sessions
/// refreshing at once kept resetting each other's interval, which pushed every
/// other run onto the 100 ms inline-sample path (30 ms → 145 ms per refresh).
fn cpu_state_path(sid: &str) -> PathBuf {
    state_path(sid, "json")
}

/// A per-session cache file under ~/.claude/.statusline-cpu/: "<session>.<ext>",
/// the session id reduced to file-name-safe characters.
fn state_path(sid: &str, ext: &str) -> PathBuf {
    let safe: String = sid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = if safe.is_empty() { "anon" } else { safe.as_str() };
    home()
        .join(".claude")
        .join(".statusline-cpu")
        .join(format!("{}.{}", name, ext))
}

/// Delete state files no session has touched for `max_age` (sessions that have
/// ended). Called only when a session writes its first file, so the steady state
/// costs nothing.
fn sweep_cpu_state(dir: &Path, max_age: Duration) {
    let now = SystemTime::now();
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map_or(false, |age| age > max_age);
        if stale {
            let _ = fs::remove_file(&p);
        }
    }
}

/// Busy% averaged since the previous run, via counters cached in this session's
/// state file.
///
/// Always returns Some — never blanks the CPU segment. On some platforms
/// (observed on Apple Silicon) the underlying tick counter only advances at
/// roughly 1 Hz, coarser than this binary's own refresh cadence, so two
/// samples taken well under a second apart routinely read back identical
/// counters (a zero delta, not an error). Rather than surface that as
/// "unknown" and flicker the segment away, or stall the refresh on an inline
/// sample, fall back to the last computed percentage (cached alongside the
/// counters). Only a session's very first run, with nothing to compare
/// against, takes a 0.1 s inline sample.
fn cpu_percent(sid: &str) -> Option<f64> {
    let state_path = cpu_state_path(sid);
    let cached = fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| parse(t.trim()).ok());
    let first_run = cached.is_none();
    let last_pct = cached.as_ref().and_then(|st| st.get("pct")).and_then(Json::as_f64);

    let cur = match plat::cpu_counters() {
        Some(c) => c,
        None => return Some(last_pct.unwrap_or(0.0)),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let mut prev: Option<(u64, u64)> = None;
    if let Some(st) = &cached {
        let t = st.get("t").and_then(Json::as_f64).unwrap_or(0.0);
        let busy = st.get("busy").and_then(Json::as_f64).unwrap_or(-1.0);
        let total = st.get("total").and_then(Json::as_f64).unwrap_or(-1.0);
        let dt = now - t;
        // reject too-close (parallel sessions), stale, or pre-reboot samples
        // (cumulative counters reset on boot, so total must not decrease)
        if busy >= 0.0 && total >= 0.0 && (0.1..=600.0).contains(&dt) && total as u64 <= cur.1 {
            prev = Some((busy as u64, total as u64));
        }
    }

    let pct = prev
        .and_then(|p| delta_pct(p, cur))
        // no usable delta (sample too close, or the ticks haven't moved): keep
        // showing the last value rather than stall this refresh
        .or(last_pct)
        // first run of this session, nothing to compare against: one inline sample
        .or_else(|| {
            std::thread::sleep(Duration::from_millis(100));
            plat::cpu_counters().and_then(|c2| delta_pct(cur, c2))
        })
        .unwrap_or(0.0);

    if first_run {
        if let Some(dir) = state_path.parent() {
            let _ = fs::create_dir_all(dir);
            sweep_cpu_state(dir, Duration::from_secs(86_400));
        }
        // the single shared file older builds used
        let _ = fs::remove_file(home().join(".claude").join(".statusline-cpu.json"));
    }

    // save current sample + the pct we're reporting, for next run's fallback
    // (atomic replace; tmp name includes our pid so two runs of one session
    // writing at the same instant don't tear each other's write)
    let tmp = PathBuf::from(format!("{}.{}.tmp", state_path.display(), std::process::id()));
    if fs::write(
        &tmp,
        format!(
            "{{\"t\": {:.6}, \"busy\": {}, \"total\": {}, \"pct\": {:.4}}}",
            now, cur.0, cur.1, pct
        ),
    )
    .is_ok()
        && fs::rename(&tmp, &state_path).is_err()
    {
        let _ = fs::remove_file(&tmp); // never leave a stray .tmp behind
    }

    Some(pct)
}

// ---------------- formatting ----------------

/// Fixed 6 characters, right-aligned: "   999", " 12.3K", "136.8K", " 1.02M".
fn fmt_tokens(n: u64) -> String {
    let s = if n >= 999_950 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    };
    format!("{:>6}", s)
}

/// "4h 31m", "0h 05m": minutes zero-padded, so the field is 6 characters until
/// the hours reach two digits.
fn fmt_duration(ms: f64) -> Option<String> {
    if ms <= 0.0 {
        return None;
    }
    let s = (ms / 1000.0) as u64;
    Some(format!("{}h {:02}m", s / 3600, (s % 3600) / 60))
}

/// Percentages right-aligned to a fixed 3-char field ("  4", " 14", "100") so a
/// value crossing a digit boundary doesn't shift everything after it on the line.
fn fmt_pct(v: f64) -> String {
    format!("{:>3.0}", v)
}

/// e.g. "5h  23% ⏳4h 12m" — reset countdown omitted when resets_at/now is
/// unavailable or already in the past (clock skew / stale sample). `pct` is
/// clipped to 0-100 defensively since it comes straight from the harness JSON,
/// not a locally-computed value. On a narrow terminal the countdown is shed
/// long before the percentage.
fn rate_limit_sector(
    label: &str,
    pct: f64,
    resets_at: Option<f64>,
    now: Option<f64>,
    g: &Glyphs,
) -> Sector {
    let pct = clip(pct);
    let mut s = Sector::new(" ");
    s.push(Item::optional(
        format!("{}{} {}{}%{}", C_DIM, label, color_for_pct(pct), fmt_pct(pct), RESET),
        R_USED_5H,
    ));
    if let (Some(r), Some(n)) = (resets_at, now) {
        if r > n {
            if let Some(rem) = fmt_duration((r - n) * 1000.0) {
                // ⏳ marks the reset countdown, matching the 7d segment
                s.push(Item::optional(
                    format!("{}{}{}{}", C_OFF, g.hourglass(), rem, RESET),
                    R_RESET_5H,
                ));
            }
        }
    }
    s
}

#[cfg(test)]
fn rate_limit_segment(
    label: &str,
    pct: f64,
    resets_at: Option<f64>,
    now: Option<f64>,
    g: &Glyphs,
) -> String {
    rate_limit_sector(label, pct, resets_at, now, g).render()
}

// ---- weekly usage pace (Claude Max weekly quota) ----
// The weekly quota resets every Saturday 04:00 KST (= Friday 19:00 UTC). "wk N%"
// is how far through that week we are — a linear baseline: at 10% of the week
// elapsed, ~10% used is "on pace"; using less leaves comfortable headroom, more
// means throttle. When the harness reports the real seven_day window we derive
// the position from its resets_at (authoritative, and keeps the number in step
// with the countdown); otherwise we fall back to a fixed KST anchor so the
// segment still renders without any rate-limit data.
const WEEK_SECS: f64 = 604_800.0; // 7 * 24 * 3600
const WEEK_ANCHOR: f64 = 1_704_481_200.0; // Sat 2024-01-06 04:00 KST, unix seconds

/// Seconds elapsed in the current weekly window. Prefers the harness-reported
/// next-reset instant (the window is exactly one week, so elapsed = week -
/// remaining); falls back to the fixed Saturday-04:00-KST grid when resets_at is
/// absent or out of range (already past / >1 week away from clock skew).
fn week_elapsed_secs(resets_at: Option<f64>, now: f64) -> f64 {
    week_elapsed_secs_at(resets_at, now, week_anchor())
}

/// Same, against an explicit fallback grid: any instant at which the week resets.
fn week_elapsed_secs_at(resets_at: Option<f64>, now: f64, anchor: f64) -> f64 {
    match resets_at {
        Some(r) if r > now && r - now <= WEEK_SECS => WEEK_SECS - (r - now),
        _ => (now - anchor).rem_euclid(WEEK_SECS),
    }
}

/// The fallback reset grid: STATUSLINE_WEEK_ANCHOR (unix seconds of any reset
/// instant of your plan) when set and sane, else the built-in Saturday 04:00 KST.
/// Only consulted when the harness sends no 7-day resets_at (API-key sessions).
fn week_anchor() -> f64 {
    std::env::var("STATUSLINE_WEEK_ANCHOR")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|a| a.is_finite() && *a > 0.0)
        .unwrap_or(WEEK_ANCHOR)
}

/// "3d 14h", "0d 05h" — fixed 6-character span for the weekly reset countdown
/// (hour resolution: it counts down a week).
fn fmt_span(secs: f64) -> Option<String> {
    if secs <= 0.0 {
        return None;
    }
    let s = secs as u64;
    Some(format!("{}d {:02}h", s / 86_400, (s % 86_400) / 3600))
}

/// Compact span for inline annotations, fixed 6 characters: " 8h24m", " 2d16h".
/// No inner space, so the value doesn't visually split from the token before it.
fn fmt_span_compact(secs: f64) -> Option<String> {
    if secs <= 0.0 {
        return None;
    }
    let s = secs as u64;
    let (d, h, m) = (s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60);
    Some(if d > 0 {
        format!("{:>2}d{:02}h", d, h)
    } else {
        format!("{:>2}h{:02}m", h, m)
    })
}

/// Color for the pace delta = used - elapsed (percentage points). Uses the rounded
/// delta for the under/on boundary so the color always agrees with the words.
/// Under pace (headroom) steps warm→cool as the cushion grows — yellow-green →
/// green → cyan → blue — so bluer == more room to spare. On-pace is yellow, and
/// over pace burns ahead of the clock through yellow→orange→red — 여유에 따라 색깔 다르게.
fn pace_color(delta: f64) -> String {
    fg(if delta.round() < 0.0 {
        // under pace: stepped by how much headroom (-delta), warm → cool
        let headroom = -delta;
        if headroom < 5.0 {
            148 // yellow-green — 연두: only a little ahead
        } else if headroom < 15.0 {
            42 // green — 초록: comfortably ahead
        } else if headroom < 30.0 {
            45 // cyan — 하늘색: lots of room
        } else {
            33 // blue — 파랑: way ahead, tons of headroom
        }
    } else if delta < 5.0 {
        220 // yellow — on pace
    } else if delta < 15.0 {
        214 // orange
    } else if delta < 30.0 {
        202 // red-orange
    } else {
        196 // red — throttle
    })
}

/// Time-equivalent of a pace delta (percentage points). Usage maps linearly to
/// the week, so 1pp == WEEK_SECS/100 of schedule time: at +5pp you've consumed
/// what an on-pace user reaches 5% of a week — ~8h24m — later, i.e. you're that
/// far *ahead* of the clock (over budget); a negative delta is that much slack.
/// Computed from the rounded delta so the shown "+5%" and its time always agree.
fn pace_time(delta: f64) -> Option<String> {
    let r = delta.round();
    if r == 0.0 {
        return None; // on pace to the nearest %: no meaningful time offset
    }
    fmt_span_compact(r.abs() / 100.0 * WEEK_SECS)
}

/// Line-1 weekly segment, written in plain language so it reads without a legend.
/// With usage: "N% used", then the pace as words ("N% over pace" burning fast /
/// "N% under pace" headroom / "on pace"), annotated with that same gap re-expressed
/// as time in parens, colored by headroom (used - elapsed); then the reset countdown
/// behind an ⏳. Without rate-limit data, just the week time-progress.
///   with usage: "7d  39% used · 18% over pace ( 1d06h) · ⏳5d 12h"
///   time only:  "wk  21% · ⏳5d 12h"
/// Every number is fixed-width so the segment only changes length when the pace
/// flips between over/under/on.
fn weekly_sector(used: Option<f64>, resets_at: Option<f64>, now: f64, g: &Glyphs) -> Sector {
    let elapsed = week_elapsed_secs(resets_at, now);
    let elapsed_pct = clip(elapsed / WEEK_SECS * 100.0);
    let countdown = fmt_span(WEEK_SECS - elapsed);

    let mut s = Sector::new(&g.dot());
    if let Some(u) = used {
        let u = clip(u);
        let delta = u - elapsed_pct;
        let col = pace_color(delta);
        let d = delta.round() as i64;
        s.push(Item::optional(
            format!("{}7d {}% used{}", C_DIM, fmt_pct(u), RESET),
            R_USED_7D,
        ));
        let words = if d > 0 {
            format!("{:>2}% over pace", d)
        } else if d < 0 {
            format!("{:>2}% under pace", -d)
        } else {
            "on pace".to_string()
        };
        // the same gap re-expressed as time, in parens right after the words; on a
        // narrow terminal the parens go first and the words much later
        let short = format!("{}{}{}", col, words, RESET);
        s.push(match pace_time(delta) {
            Some(t) => Item::steps(
                vec![format!("{}{} ({}){}", col, words, t, RESET), short, String::new()],
                vec![R_PACE_TIME, R_PACE_WORDS],
            ),
            None => Item::optional(short, R_PACE_WORDS),
        });
    } else {
        s.push(Item::optional(
            format!("{}wk {}%{}", C_OFF, fmt_pct(elapsed_pct), RESET),
            R_USED_7D,
        ));
    }
    if let Some(c) = countdown {
        s.push(Item::optional(
            format!("{}{}{}{}", C_OFF, g.hourglass(), c, RESET),
            R_RESET_7D,
        ));
    }
    s
}

#[cfg(test)]
fn weekly_segment(used: Option<f64>, resets_at: Option<f64>, now: f64, g: &Glyphs) -> String {
    weekly_sector(used, resets_at, now, g).render()
}

fn bar(pct: f64, width: usize, g: &Glyphs) -> String {
    let filled = ((pct / 100.0 * width as f64).round() as i64).clamp(0, width as i64) as usize;
    let (full, empty) = g.bar_cells();
    let (open, close) = g.bar_frame();
    format!(
        "{}{}{}{}{}{}{}{}{}",
        C_SEP,
        open,
        color_for_pct(pct),
        full.repeat(filled),
        C_OFF,
        empty.repeat(width - filled),
        C_SEP,
        close,
        RESET
    )
}

// ---------------- context window ----------------

/// Tokens in the context window, from the harness payload: total_input_tokens,
/// else current_usage (input + cache_creation + cache_read), else used_percentage
/// of the window. Each is accepted only when it fits the window — a field can
/// occasionally report a bogus, out-of-range value — so one bad field falls
/// through to the next instead of blanking the gauge. 0 when nothing is usable.
/// The percent shown is later derived from this raw count, keeping its decimals
/// (the pre-rounded integer `used_percentage` is the last choice for that reason).
fn context_tokens(cw: Option<&Json>, max_ctx: u64) -> u64 {
    let cw = match cw {
        Some(c) => c,
        None => return 0,
    };
    let fits = |v: f64| v > 0.0 && (v as u64) <= max_ctx;
    if let Some(v) = cw.get("total_input_tokens").and_then(Json::as_f64) {
        if fits(v) {
            return v as u64;
        }
    }
    if let Some(u) = cw.get("current_usage") {
        let g = |k: &str| u.get(k).and_then(Json::as_f64).unwrap_or(0.0);
        let v = g("input_tokens") + g("cache_creation_input_tokens") + g("cache_read_input_tokens");
        if fits(v) {
            return v as u64;
        }
    }
    if let Some(p) = cw.get("used_percentage").and_then(Json::as_f64) {
        if p > 0.0 && p <= 100.0 {
            return (p / 100.0 * max_ctx as f64).round() as u64;
        }
    }
    0
}

/// Last resort for the context count: the usage block of the last message in
/// the transcript tail (input + cache_read + cache_creation == tokens actually
/// sent == current context). Reads at most the final 256 KB; 0 when the file or
/// a usage block isn't there. Covers older Claude Code builds that send no
/// context_window at all.
fn transcript_context_tokens(path: &str) -> u64 {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return 0,
    };
    let len = match f.seek(SeekFrom::End(0)) {
        Ok(l) => l,
        Err(_) => return 0,
    };
    if f.seek(SeekFrom::Start(len.saturating_sub(256 * 1024))).is_err() {
        return 0;
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return 0;
    }
    let tail = String::from_utf8_lossy(&buf);
    for ln in tail.lines().rev() {
        let ln = ln.trim();
        if ln.is_empty() {
            continue;
        }
        if let Ok(obj) = parse(ln) {
            if let Some(u) = obj.path(&["message", "usage"]) {
                let g = |k: &str| u.get(k).and_then(Json::as_f64).unwrap_or(0.0);
                return (g("input_tokens") + g("cache_read_input_tokens") + g("cache_creation_input_tokens"))
                    as u64;
            }
        }
    }
    0
}

// ---------------- session: title, goal, loop, remote control ----------------
//
// The payload carries the session title (`session_name`). Goal, loop and Remote
// Control are not in it, so they come from what Claude Code itself keeps on disk:
//   rc   — ~/.claude/sessions/<pid>.json of the process running this session:
//          `bridgeSessionId` is a string while Remote Control is linked, null after
//   goal — the transcript: /goal and every verdict of its evaluator append a
//          `goal_status` attachment; the last one says whether a goal is active
//   loop — the transcript: the result of each ScheduleWakeup call (`scheduledFor`,
//          or `stopped`) for a self-paced /loop; CronCreate / CronDelete for a
//          fixed-interval one
// Nothing here is a documented interface: every reader below accepts only the
// exact shape it knows and otherwise reports "off", and a lamp whose source is
// missing altogether is not drawn.

/// Claude Code's config directory: CLAUDE_CONFIG_DIR when set, else ~/.claude.
fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"))
}

/// One line of plain text: control characters (a newline or an escape sequence
/// would break the status line) become spaces, runs of whitespace collapse.
fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = true; // swallows leading whitespace
    for c in s.chars() {
        if c.is_whitespace() || c.is_control() {
            if !gap {
                out.push(' ');
                gap = true;
            }
        } else {
            out.push(c);
            gap = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// `s` cut to at most `max` terminal columns (a Hangul syllable takes two), the
/// cut marked with `ellipsis`.
fn truncate_cols(s: &str, max: usize, ellipsis: &str) -> String {
    if display_width(s) <= max {
        return s.to_string();
    }
    let room = max.saturating_sub(display_width(ellipsis));
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = char_cols(c);
        if w + cw > room {
            break;
        }
        out.push(c);
        w += cw;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out.push_str(ellipsis);
    out
}

/// "2026-12-07T05:28:53.551Z" → unix milliseconds. Transcript timestamps are
/// always UTC in this form; None for anything else.
fn iso_ms(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let num = |from: usize, to: usize| s.get(from..to).and_then(|t| t.parse::<i64>().ok());
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut ms = 0.0;
    if b.get(19) == Some(&b'.') {
        let frac: String = s[20..].chars().take_while(char::is_ascii_digit).take(3).collect();
        if !frac.is_empty() {
            ms = frac.parse::<f64>().ok()? * 10f64.powi(3 - frac.len() as i32);
        }
    }
    // days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's days_from_civil)
    let y = if mo <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + sec) as f64 * 1000.0 + ms)
}

/// A JSON string literal.
fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

// -- the session registry: is Remote Control linked, is the session working --

/// What Claude Code publishes about a live session in ~/.claude/sessions/<pid>.json.
#[derive(Debug, Clone, Default, PartialEq)]
struct Registry {
    /// Remote Control is linked: `bridgeSessionId` is a non-empty string
    rc: bool,
    /// "busy" / "idle" / "waiting"; empty when this Claude Code doesn't report it
    status: String,
    /// when the process started, unix ms (0 = unknown)
    started_ms: f64,
}

fn registry_from(o: &Json) -> Registry {
    Registry {
        rc: o
            .get("bridgeSessionId")
            .and_then(Json::as_str)
            .map_or(false, |s| !s.is_empty()),
        status: o
            .get("status")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string(),
        started_ms: o.get("startedAt").and_then(Json::as_f64).unwrap_or(0.0),
    }
}

/// The record of the process running session `sid`: the most recently started
/// one when several name it (a process that crashed leaves its file behind).
/// None when no record names the session — then nothing is known about it.
fn read_registry(dir: &Path, sid: &str) -> Option<Registry> {
    if sid.is_empty() {
        return None;
    }
    let mut best: Option<Registry> = None;
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if e.metadata().map_or(true, |m| m.len() > 65_536) {
            continue;
        }
        // Claude Code rewrites the record in place: a read that lands mid-write
        // sees a torn file, and the second look gets the whole one
        let record = (0..2).find_map(|_| {
            let text = fs::read_to_string(&p).ok()?;
            if !text.contains(sid) {
                return Some(None); // another session's record
            }
            parse(text.trim()).ok().map(Some)
        });
        let o = match record {
            Some(Some(o)) => o,
            _ => continue,
        };
        if o.get("sessionId").and_then(Json::as_str) != Some(sid) {
            continue;
        }
        let r = registry_from(&o);
        if best.as_ref().map_or(true, |b| r.started_ms >= b.started_ms) {
            best = Some(r);
        }
    }
    best
}

// -- the transcript: titles, the goal, the loops --

/// A fixed-interval /loop: a recurring CronCreate job.
#[derive(Debug, Clone, Default, PartialEq)]
struct CronJob {
    id: String,
    /// its 5-field expression (the tool's own wording when the call wasn't seen)
    cron: String,
    /// when it was created, unix ms — jobs live in the process that made them
    made_ms: f64,
}

/// What the transcript has said so far, and how far it has been read. Cached per
/// session in ~/.claude/.statusline-cpu/<session>.scan.json so a refresh reads
/// only the bytes appended since the previous one.
#[derive(Debug, Clone, Default, PartialEq)]
struct Scan {
    path: String,
    /// bytes read so far; always just past a newline, or inside a line being skipped
    off: u64,
    /// `off` is inside a line longer than a whole read: drop bytes up to its newline
    skip: bool,
    /// the name /rename (or `claude -n`) gave the session
    custom_title: String,
    /// the title Claude Code generated
    ai_title: String,
    /// the active goal's condition; empty = no goal
    goal: String,
    /// when the self-paced loop wakes next, unix ms; 0 = none scheduled
    wake_ms: f64,
    /// that wakeup came and went without the loop arming another
    wake_over: bool,
    crons: Vec<CronJob>,
    /// CronCreate calls whose result hasn't been read yet: (tool_use id, expression)
    pend: Vec<(String, String)>,
}

/// Lines worth parsing all carry one of these. Claude Code writes compact JSON
/// and a quote inside a string value is always escaped, so text that merely
/// mentions a key (this file open in a session, say) cannot match.
const SCAN_NEEDLES: [&str; 8] = [
    "\"goal_status\"",
    "\"scheduledFor\"",
    "\"humanSchedule\"",
    "\"name\":\"CronCreate\"",
    "\"name\":\"CronDelete\"",
    "\"session_cron_carry\"",
    "\"type\":\"custom-title\"",
    "\"type\":\"ai-title\"",
];

/// The longest transcript line worth a look: the records read here run to a few
/// KB, while tool results and request dumps — most of the file — run to megabytes.
const SCAN_LINE_MAX: usize = 256 * 1024;
/// The most bytes read per refresh. A long transcript met for the first time is
/// caught up over a few refreshes instead of stalling one.
const SCAN_SLICE: usize = 32 * 1024 * 1024;

fn put_cron(st: &mut Scan, job: CronJob) {
    st.crons.retain(|c| c.id != job.id);
    st.crons.push(job);
    if st.crons.len() > 32 {
        st.crons.remove(0);
    }
}

/// Fold one transcript line into the state.
fn scan_line(st: &mut Scan, line: &str) {
    if !SCAN_NEEDLES.iter().any(|n| line.contains(n)) {
        return;
    }
    let o = match parse(line) {
        Ok(o) => o,
        Err(_) => return,
    };
    if o.get("isSidechain").and_then(Json::as_bool) == Some(true) {
        return; // a subagent's row, not the session's
    }
    let ts = o
        .get("timestamp")
        .and_then(Json::as_str)
        .and_then(iso_ms)
        .unwrap_or(0.0);
    let text = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).map(clean_text);
    let is = |j: &Json, k: &str| j.get(k).and_then(Json::as_bool) == Some(true);

    match o.get("type").and_then(Json::as_str).unwrap_or("") {
        "custom-title" => {
            if let Some(t) = text(&o, "customTitle") {
                st.custom_title = t;
            }
        }
        "ai-title" => {
            if let Some(t) = text(&o, "aiTitle") {
                st.ai_title = t;
            }
        }
        "attachment" => {
            let a = match o.get("attachment") {
                Some(a) => a,
                None => return,
            };
            match a.get("type").and_then(Json::as_str) {
                // set: {met:false, sentinel:true}; "not yet" verdict: {met:false, reason};
                // achieved or cleared: {met:true}; given up: {failed:true}
                Some("goal_status") => {
                    st.goal = if is(a, "met") || is(a, "failed") {
                        String::new()
                    } else {
                        text(a, "condition").unwrap_or_default()
                    };
                }
                // loops handed over by /clear or a resume
                Some("session_cron_carry") => {
                    for key in ["tasks", "otherArmed"] {
                        if let Some(Json::Arr(tasks)) = a.get(key) {
                            for t in tasks {
                                let recurring = t.get("recurring").and_then(Json::as_bool) != Some(false);
                                if let (Some(id), Some(cron), true) = (text(t, "id"), text(t, "cron"), recurring) {
                                    put_cron(st, CronJob { id, cron, made_ms: ts });
                                }
                            }
                        }
                    }
                    if let Some(at) = a.path(&["wakeup", "scheduledFor"]).and_then(Json::as_f64) {
                        if at > 0.0 {
                            st.wake_ms = at;
                            st.wake_over = false;
                        }
                    }
                }
                _ => {}
            }
        }
        "assistant" => {
            if let Some(Json::Arr(blocks)) = o.path(&["message", "content"]) {
                for b in blocks {
                    if b.get("type").and_then(Json::as_str) != Some("tool_use") {
                        continue;
                    }
                    let input = match b.get("input") {
                        Some(i) => i,
                        None => continue,
                    };
                    match b.get("name").and_then(Json::as_str) {
                        // the job's id only arrives with the result: remember the call
                        Some("CronCreate") => {
                            if let (Some(call), Some(cron)) = (text(b, "id"), text(input, "cron")) {
                                st.pend.retain(|(c, _)| *c != call);
                                st.pend.push((call, cron));
                                if st.pend.len() > 16 {
                                    st.pend.remove(0);
                                }
                            }
                        }
                        Some("CronDelete") => {
                            if let Some(id) = text(input, "id") {
                                st.crons.retain(|c| c.id != id);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "user" => {
            let r = match o.get("toolUseResult") {
                Some(r) => r,
                None => return,
            };
            if let Some(at) = r.get("scheduledFor").and_then(Json::as_f64) {
                // ScheduleWakeup: {scheduledFor: ms, clampedDelaySeconds, wasClamped}, and
                // {scheduledFor: 0, stopped: true, ...} when the model ends the loop
                if r.get("clampedDelaySeconds").is_some() {
                    st.wake_ms = if is(r, "stopped") || at <= 0.0 { 0.0 } else { at };
                    st.wake_over = false;
                }
            } else if let (Some(id), Some(human)) = (text(r, "id"), text(r, "humanSchedule")) {
                // CronCreate: {id, humanSchedule, recurring, durable, nextFireAt}
                let call = match o.path(&["message", "content"]) {
                    Some(Json::Arr(blocks)) => blocks.iter().find_map(|b| text(b, "tool_use_id")),
                    _ => None,
                };
                let seen = call.and_then(|c| st.pend.iter().position(|(p, _)| *p == c));
                let cron = match seen {
                    Some(i) => st.pend.remove(i).1,
                    None => human,
                };
                // a one-shot reminder is not a loop
                if r.get("recurring").and_then(Json::as_bool) != Some(false) {
                    put_cron(st, CronJob { id, cron, made_ms: ts });
                }
            }
        }
        _ => {}
    }
}

/// Read what was appended to the transcript since `st.off` (at most `slice`
/// bytes) and fold its complete lines into `st`. A transcript that is not the one
/// `st` describes, or that has shrunk, is read again from the start.
fn scan_transcript(st: &mut Scan, path: &str, slice: usize) {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return, // not written yet (a session's first seconds)
    };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(_) => return,
    };
    if st.path != path || len < st.off {
        *st = Scan {
            path: path.to_string(),
            ..Scan::default()
        };
    }
    if len == st.off || f.seek(SeekFrom::Start(st.off)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if f.take(slice as u64).read_to_end(&mut buf).is_err() || buf.is_empty() {
        return;
    }
    let mut start = 0;
    if st.skip {
        match buf.iter().position(|&b| b == b'\n') {
            Some(i) => {
                start = i + 1;
                st.skip = false;
            }
            None => {
                st.off += buf.len() as u64;
                return;
            }
        }
    }
    match buf.iter().rposition(|&b| b == b'\n') {
        Some(end) if end >= start => {
            for line in buf[start..end].split(|&b| b == b'\n') {
                if line.is_empty() || line.len() > SCAN_LINE_MAX {
                    continue;
                }
                if let Ok(s) = std::str::from_utf8(line) {
                    scan_line(st, s.trim_end_matches('\r'));
                }
            }
            st.off += end as u64 + 1;
        }
        // no complete line in what was read:
        _ if start == 0 && buf.len() >= slice => {
            // one line longer than a whole read — far past anything read here
            st.off += buf.len() as u64;
            st.skip = true;
        }
        // the tail is a line still being written, or one this read only caught
        // the head of: the next read starts at its first byte
        _ => st.off += start as u64,
    }
}

fn scan_state_path(sid: &str) -> PathBuf {
    state_path(sid, "scan.json")
}

fn scan_to_json(st: &Scan) -> String {
    let crons: Vec<String> = st
        .crons
        .iter()
        .map(|c| {
            format!(
                "{{\"id\": {}, \"cron\": {}, \"made\": {}}}",
                json_str(&c.id),
                json_str(&c.cron),
                c.made_ms
            )
        })
        .collect();
    let pend: Vec<String> = st
        .pend
        .iter()
        .map(|(call, cron)| format!("[{}, {}]", json_str(call), json_str(cron)))
        .collect();
    format!(
        "{{\"path\": {}, \"off\": {}, \"skip\": {}, \"custom\": {}, \"ai\": {}, \"goal\": {}, \"wake\": {}, \"wake_over\": {}, \"crons\": [{}], \"pend\": [{}]}}",
        json_str(&st.path),
        st.off,
        st.skip,
        json_str(&st.custom_title),
        json_str(&st.ai_title),
        json_str(&st.goal),
        st.wake_ms,
        st.wake_over,
        crons.join(", "),
        pend.join(", ")
    )
}

fn scan_from_json(o: &Json) -> Scan {
    let text = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let num = |j: &Json, k: &str| j.get(k).and_then(Json::as_f64).unwrap_or(0.0);
    let flag = |j: &Json, k: &str| j.get(k).and_then(Json::as_bool).unwrap_or(false);
    let mut st = Scan {
        path: text(o, "path"),
        off: num(o, "off").max(0.0) as u64,
        skip: flag(o, "skip"),
        custom_title: text(o, "custom"),
        ai_title: text(o, "ai"),
        goal: text(o, "goal"),
        wake_ms: num(o, "wake"),
        wake_over: flag(o, "wake_over"),
        crons: Vec::new(),
        pend: Vec::new(),
    };
    if let Some(Json::Arr(v)) = o.get("crons") {
        for c in v {
            st.crons.push(CronJob {
                id: text(c, "id"),
                cron: text(c, "cron"),
                made_ms: num(c, "made"),
            });
        }
    }
    if let Some(Json::Arr(v)) = o.get("pend") {
        for p in v {
            if let Json::Arr(pair) = p {
                if let (Some(call), Some(cron)) =
                    (pair.first().and_then(Json::as_str), pair.get(1).and_then(Json::as_str))
                {
                    st.pend.push((call.to_string(), cron.to_string()));
                }
            }
        }
    }
    st
}

fn load_scan(path: &Path) -> Scan {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| parse(t.trim()).ok())
        .map(|o| scan_from_json(&o))
        .unwrap_or_default()
}

fn save_scan(path: &Path, st: &Scan) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    // atomic replace, as for the CPU counters
    let tmp = PathBuf::from(format!("{}.{}.tmp", path.display(), std::process::id()));
    if fs::write(&tmp, scan_to_json(st)).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

// -- loops --

/// What the loop lamp shows.
#[derive(Debug, Clone, Default, PartialEq)]
struct LoopView {
    /// seconds until the self-paced loop wakes
    wake_in: Option<f64>,
    /// its wakeup has come and the session is working through the iteration
    running: bool,
    /// the fixed-interval loops alive in this process: "5m", "2h", or "" for a
    /// schedule that isn't a plain interval
    every: Vec<String>,
}

impl LoopView {
    fn count(&self) -> usize {
        (self.wake_in.is_some() || self.running) as usize + self.every.len()
    }
}

/// How long after its time a wakeup may still be on its way in (the scheduler
/// fires when the session is idle, on its own tick).
const WAKE_GRACE_MS: f64 = 20_000.0;
/// Past this a busy session is no longer assumed to be inside the iteration.
const WAKE_RUN_MAX_MS: f64 = 6.0 * 3_600_000.0;
/// Claude Code retires a recurring job after 30 days.
const CRON_MAX_AGE_MS: f64 = 30.0 * 86_400_000.0;

/// The interval a cron expression repeats at, for the plain shapes /loop makes:
/// "*/5 * * * *" → "5m", "7 */2 * * *" → "2h", "7 * * * *" → "1h",
/// "57 8 * * *" → "1d". None for anything else.
fn cron_every(expr: &str) -> Option<String> {
    let f: Vec<&str> = expr.split_whitespace().collect();
    if f.len() != 5 || f[2] != "*" || f[3] != "*" || f[4] != "*" {
        return None;
    }
    let fixed = |s: &str| s.parse::<u32>().is_ok();
    let step = |s: &str| {
        s.strip_prefix("*/")
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| *n > 0)
    };
    match (f[0], f[1]) {
        ("*", "*") => Some("1m".to_string()),
        (m, "*") => match step(m) {
            Some(n) => Some(format!("{}m", n)),
            None if fixed(m) => Some("1h".to_string()),
            None => None,
        },
        (m, h) if fixed(m) => match step(h) {
            Some(n) => Some(format!("{}h", n)),
            None if fixed(h) => Some("1d".to_string()),
            None => None,
        },
        _ => None,
    }
}

/// The loops as of `now_ms`. A self-paced loop is "waiting" until its wakeup
/// time and "running" after it while the session works; once the session is
/// seen idle past that time without a new wakeup, the loop has ended (the model
/// didn't schedule another) and `st.wake_over` latches. Fixed-interval jobs
/// count while the process that created them is the one running the session.
fn loop_view(st: &mut Scan, reg: Option<&Registry>, now_ms: f64) -> LoopView {
    let mut v = LoopView::default();
    let started = reg.map_or(0.0, |r| r.started_ms);
    if st.wake_ms > 0.0 && !st.wake_over {
        if st.wake_ms > now_ms {
            v.wake_in = Some((st.wake_ms - now_ms) / 1000.0);
        } else {
            let late = now_ms - st.wake_ms;
            let working = reg.map_or(false, |r| r.status == "busy" || r.status == "waiting");
            // due while no process had the session: Claude Code doesn't fire it late
            let missed = started > st.wake_ms;
            if !missed && (late <= WAKE_GRACE_MS || (working && late <= WAKE_RUN_MAX_MS)) {
                v.running = true;
            } else {
                st.wake_over = true;
            }
        }
    }
    for c in &st.crons {
        let other_process = started > 0.0 && c.made_ms + 5000.0 < started;
        if !other_process && now_ms - c.made_ms <= CRON_MAX_AGE_MS {
            v.every.push(cron_every(&c.cron).unwrap_or_default());
        }
    }
    v
}

/// "12m", " 5m", "45s" — three characters (a wakeup is at most an hour away).
fn fmt_wake(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 60 {
        format!("{:>2}m", (s / 60).min(99))
    } else {
        format!("{:>2}s", s)
    }
}

// -- line-2 pieces --

/// The session title, shortened in steps as the terminal narrows. A name the
/// user gave is bold; a generated one is not.
fn title_item(title: &str, named: bool, g: &Glyphs) -> Item {
    let paint = |cols: usize| {
        format!(
            "{}{}{}{}",
            if named { BOLD } else { "" },
            C_TITLE,
            g.title(&truncate_cols(title, cols, g.ellipsis())),
            RESET
        )
    };
    let sizes = [(48, R_TITLE_LONG), (30, R_TITLE_MID), (18, R_TITLE)];
    let mut cands = Vec::new();
    let mut ranks = Vec::new();
    for (i, (cols, rank)) in sizes.iter().enumerate() {
        let text = paint(*cols);
        // a title that already fits the next size has no step to take here
        if sizes.get(i + 1).map(|(c, _)| paint(*c)).as_deref() == Some(text.as_str()) {
            continue;
        }
        cands.push(text);
        ranks.push(*rank);
    }
    cands.push(String::new());
    Item::steps(cands, ranks)
}

fn lamp_off(word: &str, g: &Glyphs) -> Item {
    Item::optional(format!("{}{}{}", C_DIM, g.lamp(word, false), RESET), R_LAMP_OFF)
}

/// A lit lamp: dark bold capitals on a block of the lamp's color. The block is
/// closed by RESET right after the label, so the background never runs on into
/// whatever follows it on the line.
fn lamp_on(word: &str, bg: &str, g: &Glyphs) -> String {
    format!("{}{}{}{}{}", bg, C_INK, BOLD, g.lamp(word, true), RESET)
}

/// " GOAL  all tests pass and CI is…" → " GOAL " when narrow; dim "goal" when none.
fn goal_item(goal: &str, g: &Glyphs) -> Item {
    if goal.is_empty() {
        return lamp_off("goal", g);
    }
    let head = lamp_on("goal", B_GOAL, g);
    let full = format!(
        "{} {}{}{}",
        head,
        C_NOTE,
        truncate_cols(goal, 32, g.ellipsis()),
        RESET
    );
    Item::steps(vec![full, head, String::new()], vec![R_GOAL_TEXT, R_LAMP_ON])
}

/// " LOOP  ⏳12m" waiting, " LOOP  running", " LOOP  5m" on an interval,
/// with " +N" for further loops; dim "loop" when none. The detail is in the
/// lamp's color (green for "running"), so it reads as part of the lamp.
fn loop_item(v: &LoopView, g: &Glyphs) -> Item {
    if v.count() == 0 {
        return lamp_off("loop", g);
    }
    let head = lamp_on("loop", B_LOOP, g);
    let mut detail = if let Some(secs) = v.wake_in {
        format!(" {}{}{}{}", C_LOOP, g.hourglass(), fmt_wake(secs), RESET)
    } else if v.running {
        format!(" {}running{}", C_ON, RESET)
    } else {
        match v.every.iter().find(|e| !e.is_empty()) {
            Some(every) => format!(" {}{}{}", C_LOOP, every, RESET),
            None => String::new(),
        }
    };
    if v.count() > 1 {
        detail.push_str(&format!(" {}+{}{}", C_LOOP, v.count() - 1, RESET));
    }
    if detail.is_empty() {
        return Item::optional(head, R_LAMP_ON);
    }
    Item::steps(
        vec![format!("{}{}", head, detail), head, String::new()],
        vec![R_LOOP_DETAIL, R_LAMP_ON],
    )
}

fn rc_item(linked: bool, g: &Glyphs) -> Item {
    if linked {
        Item::optional(lamp_on("rc", B_RC, g), R_LAMP_ON)
    } else {
        lamp_off("rc", g)
    }
}

/// Line 2's session part: the lamps, then the title. The lamps — goal, loop, rc;
/// a dim word while off, a color block while a goal is pursued / a loop is armed /
/// Remote Control is linked — come first so their place doesn't move with the
/// title's length. The title, the longest and least-watched piece, goes last, so
/// a narrow terminal cuts it from the end. `goal_loop` is None when
/// there is no transcript to read those two from, `rc` when no registry record
/// names the session: a lamp without a source is not drawn.
fn session_sectors(
    title: &str,
    named: bool,
    goal_loop: Option<(&str, &LoopView)>,
    rc: Option<bool>,
    g: &Glyphs,
) -> Vec<Sector> {
    let mut lamps = Sector::new(&g.dot());
    if let Some((goal, loops)) = goal_loop {
        lamps.push(goal_item(goal, g));
        lamps.push(loop_item(loops, g));
    }
    if let Some(linked) = rc {
        lamps.push(rc_item(linked, g));
    }
    let mut out = vec![lamps];
    if !title.is_empty() {
        out.push(Sector::one(title_item(title, named, g)));
    }
    out
}

// ---------------- main ----------------

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--update-check") {
        update::run_check(); // the background half of the update check (mod update)
        return;
    }
    let ancestors = ancestor_comms();
    let host = hostname();
    let g = resolve_glyphs(
        glyph_mode_from(
            std::env::args().skip(1),
            std::env::var("STATUSLINE_GLYPHS").ok().as_deref(),
        ),
        &ancestors,
        host.as_deref(),
    );
    let width = target_width(
        std::env::args().skip(1),
        std::env::var("STATUSLINE_WIDTH").ok().as_deref(),
        std::env::var("COLUMNS").ok().as_deref(),
    );

    let mut input = String::new();
    let _ = io::stdin().read_to_string(&mut input);
    let d = match parse(input.trim()) {
        Ok(v) => v,
        Err(_) => {
            print!("{}statusline parse error{}", C_ERR, RESET);
            return;
        }
    };

    let sid = d.get("session_id").and_then(Json::as_str).unwrap_or("");
    let model = d
        .path(&["model", "display_name"])
        .and_then(Json::as_str)
        .unwrap_or("");
    let cwd = d
        .get("cwd")
        .and_then(Json::as_str)
        .map(String::from)
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.display().to_string())
        })
        .unwrap_or_default();
    let base = Path::new(&cwd)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let transcript = d
        .get("transcript_path")
        .and_then(Json::as_str)
        .unwrap_or("");

    // ---- context window ----
    let cw = d.get("context_window");
    let cw_size = cw
        .and_then(|c| c.get("context_window_size"))
        .and_then(Json::as_f64);
    let max_ctx: u64 = match cw_size {
        Some(s) if s > 0.0 => s as u64,
        _ => {
            if model.contains("1M") {
                1_000_000
            } else {
                200_000
            }
        }
    };
    let max_label = if max_ctx >= 1_000_000 {
        format!("{}M", max_ctx / 1_000_000)
    } else if max_ctx >= 1000 {
        format!("{}K", max_ctx / 1000)
    } else {
        max_ctx.to_string()
    };

    // the harness payload first (no file I/O, always current), the transcript
    // only when every payload field is absent or rejected
    let mut ctx_tokens = context_tokens(cw, max_ctx);
    if ctx_tokens == 0 && !transcript.is_empty() {
        ctx_tokens = transcript_context_tokens(transcript);
    }

    let cost_usd = d
        .path(&["cost", "total_cost_usd"])
        .and_then(Json::as_f64)
        .unwrap_or(0.0);
    let dur_str = d
        .path(&["cost", "total_duration_ms"])
        .and_then(Json::as_f64)
        .and_then(fmt_duration);
    let effort = d
        .path(&["effort", "level"])
        .and_then(Json::as_str)
        .unwrap_or("");
    let thinking = d
        .path(&["thinking", "enabled"])
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let exceeds_200k = d
        .get("exceeds_200k_tokens")
        .and_then(Json::as_bool)
        .unwrap_or(false);

    let sep = format!(" {}|{} ", C_SEP, RESET); // between sectors
    let dot = g.dot(); // within a sector

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs_f64());

    // ---- session: title (payload), remote control (registry), goal + loop (transcript) ----
    let reg = read_registry(&claude_dir().join("sessions"), sid);
    // nothing to read from: the goal and loop lamps are not drawn at all
    let scanned = !sid.is_empty() && !transcript.is_empty();
    let mut scan = Scan::default();
    let mut loops = LoopView::default();
    if scanned {
        let state = scan_state_path(sid);
        scan = load_scan(&state);
        let before = scan.clone();
        scan_transcript(&mut scan, transcript, SCAN_SLICE);
        loops = loop_view(&mut scan, reg.as_ref(), now.unwrap_or(0.0) * 1000.0);
        if scan != before {
            save_scan(&state, &scan);
        }
    }
    // the name `claude --resume` lists: what /rename set, else the generated title.
    // The payload has it; the transcript covers a Claude Code that doesn't send it.
    let sent = d
        .get("session_name")
        .and_then(Json::as_str)
        .map(clean_text)
        .unwrap_or_default();
    let (title, named) = if !sent.is_empty() {
        let named = sent == scan.custom_title;
        (sent, named)
    } else if !scan.custom_title.is_empty() {
        (scan.custom_title.clone(), true)
    } else {
        (scan.ai_title.clone(), false)
    };

    // ---- Two lines, each fitted to the terminal width ----
    //   Claude budget:  mode · context | 5h | 7d | elapsed · cost
    //   where / which:  CPU · GPU · RAM · VM · host | dir | goal · loop · rc | title | version
    // Every piece carries a drop rank (R_*): on a narrow terminal the lowest go first.
    let mut claude: Vec<Sector> = Vec::new();

    // mode sector: model · effort · think
    let mut mode = Sector::new(&dot);
    // drop the verbose " context" suffix (e.g. "Opus 4.8 (1M context)" -> "(1M)")
    mode.push(Item::fixed(format!(
        "{}{}{}{}",
        BOLD,
        C_MODEL,
        model.replace(" context", ""),
        RESET
    )));
    if !effort.is_empty() {
        mode.push(Item::optional(
            format!("{}{}{}", color_for_effort(effort), g.effort(effort), RESET),
            R_EFFORT,
        ));
    }
    mode.push(Item::optional(
        if thinking {
            format!("{}think on{}", C_ON, RESET)
        } else {
            format!("{}think off{}", C_OFF, RESET)
        },
        R_THINK,
    ));
    claude.push(mode);

    // context sector: the most-actionable live metric, placed right after mode.
    if ctx_tokens > 0 {
        // % is derived from the same number as the displayed X/Y — they always agree.
        let pct = if max_ctx > 0 {
            clip(ctx_tokens as f64 / max_ctx as f64 * 100.0)
        } else {
            0.0
        };
        let col = color_for_pct(pct);
        let marker = g.ctx_marker(pct, exceeds_200k && max_ctx <= 200_000);
        let mut ctx = Sector::new(" ");
        ctx.push(Item::optional(
            format!("{}{}", marker, bar(pct, 10, &g)),
            R_GAUGE,
        ));
        // the count shrinks to the bare percentage, late, and the percentage stays
        ctx.push(Item::steps(
            vec![
                format!(
                    "{}{}/{} ({:>5.1}%){}",
                    col,
                    fmt_tokens(ctx_tokens),
                    max_label,
                    pct,
                    RESET
                ),
                format!("{}{:>5.1}%{}", col, pct, RESET),
            ],
            vec![R_TOKENS],
        ));
        claude.push(ctx);
    }

    // limits — the real constraints (colored, high value). Pro/Max only, appears
    // after the first API response; each window may be independently absent.
    let mut seven_used = None;
    let mut seven_reset = None;
    if let Some(rl) = d.get("rate_limits") {
        if let Some(pct) = rl.path(&["five_hour", "used_percentage"]).and_then(Json::as_f64) {
            let resets_at = rl.path(&["five_hour", "resets_at"]).and_then(Json::as_f64);
            claude.push(rate_limit_sector("5h", pct, resets_at, now, &g));
        }
        seven_used = rl.path(&["seven_day", "used_percentage"]).and_then(Json::as_f64);
        seven_reset = rl.path(&["seven_day", "resets_at"]).and_then(Json::as_f64);
    }
    if let Some(n) = now {
        claude.push(weekly_sector(seven_used, seven_reset, n, &g));
    }

    // lower priority: elapsed · cost — demoted to the right, plain dim (cost is an
    // API-equivalent figure, not a subscription charge). Both right-aligned to 7
    // characters, so they only widen past 99 hours / $999.
    let mut spend = Sector::new(&dot);
    if let Some(ds) = &dur_str {
        spend.push(Item::optional(
            format!("{}{:>7}{}", C_DIM, ds, RESET),
            R_ELAPSED,
        ));
    }
    if cost_usd > 0.0 {
        spend.push(Item::optional(
            format!("{}{:>7}{}", C_DIM, format!("${:.2}", cost_usd), RESET),
            R_COST,
        ));
    }
    claude.push(spend);

    // ---- where / which line: CPU · GPU · RAM · VM · host | dir | goal · loop · rc | title | version ----
    let mut local: Vec<Sector> = Vec::new();

    // machine sector first, live meters leading: CPU · GPU · RAM · VM at the very left
    // edge (first-read anchor), then host (🏠 local / 🌐 SSH remote)
    let mut machine = Sector::new(&dot);
    let cpu = cpu_percent(sid);
    let gpu = gpu::percent(sid);
    let (ram, vm) = plat::mem();
    for (label, val, rank) in [
        ("CPU", cpu, R_CPU),
        ("GPU", gpu, R_GPU),
        ("RAM", ram, R_RAM),
        ("VM", vm, R_VM),
    ] {
        if let Some(v) = val {
            machine.push(Item::optional(
                format!("{} {}{}%{}", label, color_for_pct(v), fmt_pct(v), RESET),
                rank,
            ));
        }
    }
    if let Some(h) = &host {
        let remote = is_remote(&ancestors, Some(h.as_str()));
        let hc = if remote { fg(214) } else { C_HOST.to_string() };
        machine.push(Item::optional(
            format!("{}{}{}", hc, g.host(h, remote), RESET),
            R_HOST,
        ));
    }
    local.push(machine);

    // dir sector
    local.push(Sector::one(Item::optional(
        format!("{}{}{}", C_DIR, base, RESET),
        R_DIR,
    )));

    // which session: the goal / loop / rc lamps, then its title
    local.extend(session_sectors(
        &title,
        named,
        if scanned { Some((scan.goal.as_str(), &loops)) } else { None },
        reg.as_ref().map(|r| r.rc),
        &g,
    ));

    // version: build tag for cross-machine update checks (dim, far right), followed
    // by "↑<newer>" once the repo has moved on (see mod update)
    let newer = update::newer();
    local.push(Sector::one(update::version_item(newer.as_deref(), g.ascii)));

    let claude_line = fit_line(claude, width, &sep);
    let local_line = fit_line(local, width, &sep);

    if claude_line.is_empty() {
        print!("{}", local_line);
    } else {
        // Claude session on top, this machine below (nearest the prompt)
        print!("{}\n{}", claude_line, local_line);
    }
}

// ---------------- tests: rustc --edition 2021 --test statusline.rs ----------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let j = parse(r#"{"a": 1.5, "b": [true, null, "x\ny"], "c": {"d": -2e3}}"#).unwrap();
        assert_eq!(j.path(&["a"]).unwrap().as_f64(), Some(1.5));
        assert_eq!(j.path(&["c", "d"]).unwrap().as_f64(), Some(-2000.0));
        match j.get("b").unwrap() {
            Json::Arr(a) => {
                assert_eq!(a.len(), 3);
                assert_eq!(a[0].as_bool(), Some(true));
                assert_eq!(a[1], Json::Null);
                assert_eq!(a[2].as_str(), Some("x\ny"));
            }
            _ => panic!("expected array"),
        }
    }

    #[test]
    fn parse_unicode_and_escapes() {
        let j = parse(r#"{"s": "😀 café \"q\" \\ /"}"#).unwrap();
        assert_eq!(j.get("s").unwrap().as_str(), Some("😀 café \"q\" \\ /"));
        // raw multi-byte UTF-8 passes through
        let j2 = parse("{\"k\": \"한글 🟢\"}").unwrap();
        assert_eq!(j2.get("k").unwrap().as_str(), Some("한글 🟢"));
    }

    #[test]
    fn parse_rejects_garbage() {
        assert!(parse("").is_err());
        assert!(parse("{oops}").is_err());
        assert!(parse("{\"a\":1}trailing").is_err());
        assert!(parse(r#"{"s": "\ud800"}"#).is_err()); // lone surrogate
    }

    #[test]
    fn transcript_usage_extraction() {
        let line = r#"{"type":"assistant","message":{"usage":{"input_tokens":2,"cache_read_input_tokens":117727,"cache_creation_input_tokens":8781,"output_tokens":1845}}}"#;
        let obj = parse(line).unwrap();
        let u = obj.path(&["message", "usage"]).unwrap();
        let g = |k: &str| u.get(k).and_then(Json::as_f64).unwrap_or(0.0);
        let ctx = (g("input_tokens") + g("cache_read_input_tokens")
            + g("cache_creation_input_tokens")) as u64;
        assert_eq!(ctx, 126_510);
    }

    #[test]
    fn context_tokens_fall_through_bad_fields() {
        let max = 1_000_000;
        let j = |s: &str| parse(s).unwrap();
        // the usual case: total_input_tokens fits the window and wins
        let a = j(r#"{"total_input_tokens":136779,"current_usage":{"input_tokens":2,"cache_creation_input_tokens":8000,"cache_read_input_tokens":112000},"used_percentage":12}"#);
        assert_eq!(context_tokens(Some(&a), max), 136_779);
        // an out-of-range total falls through to current_usage, not to a blank gauge
        let b = j(r#"{"total_input_tokens":4457100,"current_usage":{"input_tokens":2,"cache_creation_input_tokens":8000,"cache_read_input_tokens":112000},"used_percentage":12}"#);
        assert_eq!(context_tokens(Some(&b), max), 120_002);
        // current_usage is null right after /compact: the pre-rounded percentage then
        let c = j(r#"{"total_input_tokens":0,"current_usage":null,"used_percentage":12}"#);
        assert_eq!(context_tokens(Some(&c), max), 120_000);
        // nothing usable
        assert_eq!(context_tokens(Some(&j(r#"{"total_input_tokens":0}"#)), max), 0);
        assert_eq!(context_tokens(Some(&j(r#"{"used_percentage":250}"#)), max), 0);
        assert_eq!(context_tokens(None, max), 0);
    }

    #[test]
    fn transcript_tail_is_the_last_resort() {
        let p = std::env::temp_dir().join(format!("sl-transcript-{}.jsonl", std::process::id()));
        fs::write(
            &p,
            concat!(
                "{\"type\":\"user\",\"message\":{\"role\":\"user\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":2,\"cache_read_input_tokens\":117727,\"cache_creation_input_tokens\":8781,\"output_tokens\":1845}}}\n",
                "{\"type\":\"progress\"}\n",
                "not json at all\n",
            ),
        )
        .unwrap();
        assert_eq!(transcript_context_tokens(p.to_str().unwrap()), 126_510);
        let _ = fs::remove_file(&p);
        assert_eq!(transcript_context_tokens("/definitely/not/here.jsonl"), 0);
    }

    #[test]
    fn cpu_state_is_per_session_and_swept() {
        assert_ne!(cpu_state_path("abc-123"), cpu_state_path("other"));
        assert!(cpu_state_path("abc-123").ends_with(Path::new(".statusline-cpu").join("abc-123.json")));
        assert_eq!(cpu_state_path("").file_name().unwrap(), "anon.json");
        assert_eq!(cpu_state_path("a/b").file_name().unwrap(), "a_b.json");
        // the sweep removes only stale .json files
        let dir = std::env::temp_dir().join(format!("sl-cpu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let stale = dir.join("gone.json");
        let fresh = dir.join("live.json");
        let other = dir.join("live.json.123.tmp");
        for p in [&stale, &fresh, &other] {
            fs::write(p, "{}").unwrap();
        }
        let long_ago = SystemTime::now() - Duration::from_secs(3 * 86_400);
        for p in [&stale, &other] {
            fs::File::options().write(true).open(p).unwrap().set_modified(long_ago).unwrap();
        }
        sweep_cpu_state(&dir, Duration::from_secs(86_400));
        assert!(!stale.exists(), "stale state should be gone");
        assert!(fresh.exists(), "fresh state must survive");
        assert!(other.exists(), "only .json files are touched");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_units() {
        assert_eq!(fmt_tokens(999), "   999");
        assert_eq!(fmt_tokens(126_510), "126.5K");
        assert_eq!(fmt_tokens(999_949), "999.9K");
        assert_eq!(fmt_tokens(999_950), " 1.00M"); // never "1000.0K"
        assert_eq!(fmt_tokens(4_457_100), " 4.46M");
    }

    #[test]
    fn duration_units() {
        assert_eq!(fmt_duration(16_260_000.0), Some("4h 31m".to_string()));
        assert_eq!(fmt_duration(60_000.0), Some("0h 01m".to_string()));
        assert_eq!(fmt_duration(0.0), None);
        assert_eq!(fmt_duration(-5.0), None);
    }

    #[test]
    fn bar_always_ten_cells() {
        for pct in [0.0, 12.7, 45.0, 99.9, 100.0, 250.0] {
            let b = bar(pct, 10, &Glyphs::UNICODE);
            assert_eq!(
                b.matches('█').count() + b.matches('░').count(),
                10,
                "pct={}",
                pct
            );
            let a = visible(&bar(pct, 10, &Glyphs::ASCII));
            assert_eq!(a.matches('#').count() + a.matches('.').count(), 10, "pct={}", pct);
            assert!(a.starts_with('[') && a.ends_with(']'), "{}", a);
        }
    }

    #[test]
    fn pct_color_thresholds() {
        assert_eq!(color_for_pct(29.9), fg(42));
        assert_eq!(color_for_pct(30.0), fg(148));
        assert_eq!(color_for_pct(90.0), fg(196));
    }

    #[test]
    fn delta_pct_zero_tick_delta_is_none() {
        // same (busy, total) twice = no new tick data, not "0% busy"
        assert_eq!(delta_pct((10, 100), (10, 100)), None);
    }

    #[test]
    fn delta_pct_normal_case() {
        assert_eq!(delta_pct((10, 100), (15, 200)), Some(5.0));
    }

    #[test]
    fn fmt_pct_pads_single_digit_to_match_double_digit_width() {
        assert_eq!(fmt_pct(4.0), "  4");
        assert_eq!(fmt_pct(14.0), " 14");
        assert_eq!(fmt_pct(100.0), "100"); // reserved: 100% never widens the field
    }

    #[test]
    fn rate_limit_segment_with_reset() {
        let g = Glyphs::UNICODE;
        let s = rate_limit_segment("5h", 23.0, Some(2000.0), Some(1000.0), &g);
        assert!(s.contains("5h"));
        assert!(s.contains("23%"));
        assert!(s.contains("⏳0h 16m")); // (2000-1000)s = 1000s = 16m
        let a = rate_limit_segment("5h", 23.0, Some(2000.0), Some(1000.0), &Glyphs::ASCII);
        assert!(a.contains("~0h 16m"));
    }

    #[test]
    fn rate_limit_segment_no_reset_info() {
        let s = rate_limit_segment("7d", 41.0, None, None, &Glyphs::UNICODE);
        assert!(s.contains("7d"));
        assert!(s.contains("41%"));
        assert!(!s.contains('⏳')); // no countdown when resets_at/now missing
    }

    #[test]
    fn rate_limit_segment_clips_out_of_range_pct() {
        // defensive: this comes straight from harness JSON, not a locally
        // computed/bounded value, so malformed input shouldn't render garbage
        let g = Glyphs::UNICODE;
        assert!(rate_limit_segment("5h", 150.0, None, None, &g).contains("100%"));
        assert!(rate_limit_segment("5h", -20.0, None, None, &g).contains("  0%"));
    }

    #[test]
    fn rate_limit_segment_past_reset_omitted() {
        // resets_at already elapsed (stale/clock skew) — no countdown, no panic
        let s = rate_limit_segment("5h", 90.0, Some(500.0), Some(1000.0), &Glyphs::UNICODE);
        assert!(!s.contains('⏳'));
    }

    #[test]
    fn gpu_percent_is_a_percentage_or_absent() {
        // no GPU / no driver (CI runners, containers) → None; otherwise 0..=100
        let sid = format!("test-gpu-{}", std::process::id());
        if let Some(v) = gpu::percent(&sid) {
            assert!((0.0..=100.0).contains(&v), "{}", v);
        }
        // the PDH / ioreg / NVML cache may have written a state file: don't leave it
        let _ = fs::remove_file(state_path(&sid, "gpu.json"));
    }

    #[test]
    fn gpu_engines_sum_per_engine_and_take_the_busiest() {
        let it = |n: &str, v: f64| (n.to_string(), v);
        // two processes share engine 0 of the 3D queue → summed; video engine is separate
        let v = vec![
            it("pid_4396_luid_0x00000000_0x00013dcd_phys_0_eng_0_engtype_3D", 61.5),
            it("pid_26468_luid_0x00000000_0x00013dcd_phys_0_eng_0_engtype_3D", 8.5),
            it("pid_26468_luid_0x00000000_0x00013dcd_phys_0_eng_1_engtype_VideoDecode", 40.0),
            it("pid_7_luid_0x00000000_0x0000aaaa_phys_0_eng_0_engtype_3D", 12.0), // other adapter
        ];
        assert_eq!(gpu::busiest_engine(&v, None), Some(70.0));
        // only the listed (hardware) adapters count: the other one's 12% stands alone
        let only = vec!["luid_0x00000000_0x0000aaaa".to_string()];
        assert_eq!(gpu::busiest_engine(&v, Some(&only)), Some(12.0));
        // a box whose only adapter is the software renderer: nothing to show
        assert_eq!(gpu::busiest_engine(&v, Some(&[])), None);
        // more than 100 in one engine (rounding across processes) is clipped
        let v = vec![
            it("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 70.0),
            it("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 45.0),
        ];
        assert_eq!(gpu::busiest_engine(&v, None), Some(100.0));
        // idle GPU: instances exist, all zero → 0%, not "unknown"
        assert_eq!(
            gpu::busiest_engine(&[it("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 0.0)], None),
            Some(0.0)
        );
        // no instances / unparseable / NaN → unknown
        assert_eq!(gpu::busiest_engine(&[], None), None);
        assert_eq!(gpu::busiest_engine(&[it("garbage", 50.0)], None), None);
        assert_eq!(
            gpu::busiest_engine(&[it("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", f64::NAN)], None),
            None
        );
    }

    #[test]
    fn gpu_cache_reuses_the_last_answer_until_it_expires() {
        use std::cell::Cell;
        let dir = std::env::temp_dir().join(format!("sl-gpu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("s.gpu.json"); // parent created on first write
        let calls = Cell::new(0);
        let run = |ttl: f64, ttl_none: f64, v: Option<f64>| {
            gpu::cached_at(&file, ttl, ttl_none, || {
                calls.set(calls.get() + 1);
                v
            })
        };
        assert_eq!(run(100.0, 100.0, Some(42.0)), Some(42.0));
        assert_eq!(calls.get(), 1);
        // fresh: the reader is not called again and the old value comes back
        assert_eq!(run(100.0, 100.0, Some(7.0)), Some(42.0));
        assert_eq!(calls.get(), 1);
        // expired (ttl 0): read again
        assert_eq!(run(0.0, 0.0, Some(7.0)), Some(7.0));
        assert_eq!(calls.get(), 2);
        // "nothing readable" is cached too, on its own (longer) clock
        assert_eq!(run(0.0, 100.0, None), None);
        assert_eq!(calls.get(), 3);
        assert_eq!(run(0.0, 100.0, Some(9.0)), None);
        assert_eq!(calls.get(), 3);
        // a timestamp from the future (clock moved back) is not trusted
        fs::write(&file, r#"{"t": 99999999999.0, "v": 55.0}"#).unwrap();
        assert_eq!(run(100.0, 100.0, Some(1.0)), Some(1.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn gpu_dxgi_luids_are_spelled_like_pdh_instances() {
        // every Windows has at least the software renderer, which must not be listed;
        // whatever is listed must match the "luid_0x<high>_0x<low>" of a PDH instance
        if let Some(list) = gpu::dxgi::hardware_luids() {
            eprintln!("hardware adapters: {:?}", list);
            for l in &list {
                assert_eq!(l.len(), 26, "{}", l);
                assert!(l.starts_with("luid_0x") && &l[15..18] == "_0x", "{}", l);
                assert!(l[7..].chars().all(|c| c == '_' || c == 'x' || c.is_ascii_hexdigit()), "{}", l);
            }
        }
    }

    #[test]
    fn gpu_ioreg_output_is_parsed() {
        let one = r#"    | |   "PerformanceStatistics" = {"Alloc system memory"=2037612544,"Device Utilization %"=37,"Renderer Utilization %"=35,"In use system memory"=0}"#;
        assert_eq!(gpu::parse_ioreg(one), Some(37.0));
        // two GPUs (iGPU + dGPU): the busier one; spaces around '=' tolerated
        let two = format!(
            "{}\n    \"PerformanceStatistics\" = {{\"Device Utilization %\" = 92,\"x\"=1}}",
            one
        );
        assert_eq!(gpu::parse_ioreg(&two), Some(92.0));
        assert_eq!(gpu::parse_ioreg("no accelerator here"), None);
        assert_eq!(gpu::parse_ioreg(r#""Device Utilization %"=abc"#), None);
    }

    #[test]
    fn update_version_is_read_from_the_source_header() {
        let head = "// ...\nconst VERSION: &str = \"26.12.12\";\n\n// more";
        assert_eq!(update::version_in(head), Some("26.12.12".to_string()));
        assert_eq!(update::version_in("const VERSION: &str = \"26.12.12.3\";"), Some("26.12.12.3".to_string()));
        // cut off mid-line, junk, signs, empty parts: nothing
        assert_eq!(update::version_in("const VERSION: &str = \"26.12"), None);
        assert_eq!(update::version_in("const VERSION: &str = \"<html>\";"), None);
        assert_eq!(update::version_in("const VERSION: &str = \"+26.1\";"), None);
        assert_eq!(update::version_in("const VERSION: &str = \"26..1\";"), None);
        assert_eq!(update::version_in("404: Not Found"), None);
        // this file's own header parses to its own version
        assert_eq!(update::version_in(include_str!("statusline.rs")), Some(VERSION.to_string()));
    }

    #[test]
    fn update_versions_compare_part_by_part() {
        assert!(update::is_newer("26.12.10", "26.12.09.2"));
        assert!(update::is_newer("26.12.09.2", "26.12.09")); // a day's .2 after its first
        assert!(update::is_newer("26.12.09.10", "26.12.09.9")); // numbers, not text
        assert!(update::is_newer("27.01.01", "26.12.31.4"));
        assert!(!update::is_newer("26.12.09", "26.12.09"));
        assert!(!update::is_newer("26.12.08", "26.12.09"));
        assert!(!update::is_newer("garbage", "26.12.09"));
    }

    #[test]
    fn update_check_runs_at_most_every_six_hours() {
        use std::cell::Cell;
        let dir = std::env::temp_dir().join(format!("sl-upd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("update.json");
        let spawned = Cell::new(0);
        let ask = |now: f64, current: &str| {
            update::newer_at(&file, now, current, || spawned.set(spawned.get() + 1))
        };
        let t0 = 1_800_000_000.0;
        // never checked: a check starts, nothing to announce yet
        assert_eq!(ask(t0, "26.12.09"), None);
        assert_eq!(spawned.get(), 1);
        // the background check found a newer version
        fs::write(&file, format!("{{\"t\": {}, \"latest\": \"26.12.12\"}}", t0 + 5.0)).unwrap();
        assert_eq!(ask(t0 + 10.0, "26.12.09"), Some("26.12.12".to_string()));
        assert_eq!(spawned.get(), 1, "fresh answer: no new check");
        // installed it: nothing to announce, still no new check
        assert_eq!(ask(t0 + 20.0, "26.12.12"), None);
        // six hours on: a new check, the last answer still shown meanwhile
        assert_eq!(ask(t0 + 5.0 + 6.0 * 3600.0, "26.12.09"), Some("26.12.12".to_string()));
        assert_eq!(spawned.get(), 2);
        // the claim was written first, so a second session a second later doesn't start one
        assert_eq!(ask(t0 + 6.0 + 6.0 * 3600.0, "26.12.09"), Some("26.12.12".to_string()));
        assert_eq!(spawned.get(), 2);
        // a timestamp from the future (clock moved back) counts as due
        fs::write(&file, r#"{"t": 99999999999.0, "latest": "26.12.12"}"#).unwrap();
        ask(t0, "26.12.09");
        assert_eq!(spawned.get(), 3);
        // a damaged file: due, and a junk "latest" is never shown
        fs::write(&file, r#"{"t": 1.0, "latest": "rm -rf"}"#).unwrap();
        assert_eq!(ask(t0, "26.12.09"), None);
        assert_eq!(spawned.get(), 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_marker_follows_the_version_tag_and_outlasts_it() {
        let it = update::version_item(None, false);
        assert_eq!(visible(&it.cands[0]), format!("v{}", VERSION));
        let it = update::version_item(Some("99.1.1"), false);
        assert_eq!(visible(&it.cands[0]), format!("v{} ↑99.1.1", VERSION));
        assert_eq!(visible(&it.cands[1]), "↑99.1.1");
        assert_eq!(it.ranks, vec![R_VERSION, R_UPDATE]);
        assert!(R_UPDATE > R_VERSION);
        let it = update::version_item(Some("99.1.1"), true);
        assert_eq!(visible(&it.cands[0]), format!("v{} ^99.1.1", VERSION));
        assert!(it.cands[0].is_ascii());
    }

    #[test]
    fn cpu_counters_sane() {
        // on supported platforms busy <= total and both nonzero after boot
        if let Some((busy, total)) = plat::cpu_counters() {
            assert!(busy <= total);
            assert!(total > 0);
        }
    }

    #[test]
    fn week_anchor_is_saturday_0400_kst() {
        // the anchor itself is a reset instant → 0s elapsed
        assert_eq!(week_elapsed_secs(None, WEEK_ANCHOR), 0.0);
        // +3.5 days → exactly half the week
        assert_eq!(week_elapsed_secs(None, WEEK_ANCHOR + 302_400.0), 302_400.0);
        // a much later Saturday 04:00 KST (anchor + 130 weeks) also lands on 0
        assert_eq!(week_elapsed_secs(None, WEEK_ANCHOR + 130.0 * WEEK_SECS), 0.0);
    }

    #[test]
    fn week_elapsed_from_real_timestamp() {
        // 2026-07-04 06:45:00 UTC == Sat 15:45 KST → 11h45m into the week
        let now = 1_783_147_500.0;
        assert_eq!(week_elapsed_secs(None, now), 42_300.0); // 11h45m
        let pct = week_elapsed_secs(None, now) / WEEK_SECS * 100.0;
        assert!((pct - 6.994).abs() < 0.01, "pct={}", pct);
    }

    #[test]
    fn week_prefers_resets_at_when_present() {
        // resets in 1 day → 6 days already elapsed
        assert_eq!(
            week_elapsed_secs(Some(1000.0 + 86_400.0), 1000.0),
            WEEK_SECS - 86_400.0
        );
        // out-of-range resets_at (already past) falls back to the KST anchor
        assert_eq!(
            week_elapsed_secs(Some(500.0), 1000.0),
            (1000.0 - WEEK_ANCHOR).rem_euclid(WEEK_SECS)
        );
    }

    #[test]
    fn pace_color_tracks_headroom() {
        // under pace: stepped warm -> cool as headroom grows
        assert_eq!(pace_color(-3.0), fg(148)); // slight headroom -> yellow-green
        assert_eq!(pace_color(-0.5), fg(148)); // rounds to -1% under pace -> yellow-green
        assert_eq!(pace_color(-10.0), fg(42)); // comfortable -> green
        assert_eq!(pace_color(-20.0), fg(45)); // lots of room -> cyan
        assert_eq!(pace_color(-30.0), fg(33)); // way ahead -> blue
        // on pace and over pace
        assert_eq!(pace_color(-0.3), fg(220)); // rounds to on pace -> yellow
        assert_eq!(pace_color(0.0), fg(220)); // on pace -> yellow
        assert_eq!(pace_color(10.0), fg(214)); // over -> orange
        assert_eq!(pace_color(34.0), fg(196)); // way over -> red
        assert_ne!(pace_color(-30.0), pace_color(30.0));
    }

    #[test]
    fn fmt_span_units() {
        assert_eq!(fmt_span(0.0), None);
        assert_eq!(fmt_span(90_000.0), Some("1d 01h".to_string()));
        assert_eq!(fmt_span(3_660.0), Some("0d 01h".to_string()));
        assert_eq!(fmt_span(120.0), Some("0d 00h".to_string()));
    }

    #[test]
    fn version_is_set() {
        // guards against an empty/placeholder version reaching a machine, which
        // would defeat the cross-machine update check
        assert!(!VERSION.is_empty());
        assert!(VERSION.chars().next().unwrap().is_ascii_digit());
    }

    #[test]
    fn fmt_span_compact_units() {
        assert_eq!(fmt_span_compact(0.0), None);
        assert_eq!(fmt_span_compact(90_000.0), Some(" 1d01h".to_string()));
        assert_eq!(fmt_span_compact(3_660.0), Some(" 1h01m".to_string()));
        assert_eq!(fmt_span_compact(120.0), Some(" 0h02m".to_string()));
        assert_eq!(fmt_span_compact(30_240.0), Some(" 8h24m".to_string()));
    }

    #[test]
    fn pace_time_converts_delta_to_span() {
        // 1pp == 1% of a week; +5pp -> 5% of 604800s == 8h24m, sign-independent
        assert_eq!(pace_time(5.0), Some(" 8h24m".to_string()));
        assert_eq!(pace_time(-5.0), Some(" 8h24m".to_string()));
        // multi-day offset for a large delta
        assert_eq!(pace_time(40.0), Some(" 2d19h".to_string()));
        // rounds to 0% -> on pace -> no time shown
        assert_eq!(pace_time(0.4), None);
        assert_eq!(pace_time(-0.3), None);
    }

    #[test]
    fn weekly_segment_with_and_without_usage() {
        // used 12%, resets in 6 days -> ~1 day (~14%) of the week elapsed ->
        // "12% used", 2% under pace, that gap re-expressed as ~3h21m of headroom
        let g = Glyphs::UNICODE;
        let s = weekly_segment(Some(12.0), Some(1000.0 + 6.0 * 86_400.0), 1000.0, &g);
        assert!(s.contains("7d"));
        assert!(s.contains(" 12% used"));
        assert!(s.contains(" 2% under pace"));
        assert!(s.contains("( 3h21m)")); // gap re-expressed as time
        assert!(s.contains("⏳6d 00h")); // reset countdown marker
        assert!(!s.contains("wk")); // usage mode has no wk label
        let t = weekly_segment(None, None, WEEK_ANCHOR + 86_400.0, &g);
        assert!(t.contains("wk"));
        assert!(t.contains('⏳'));
        assert!(!t.contains("7d"));
    }

    /// The text a terminal shows: the same string with the ANSI color codes removed.
    fn visible(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn glyph_mode_parsing() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(glyph_mode_from(a(&[]), None), GlyphMode::Auto);
        assert_eq!(glyph_mode_from(a(&["--ascii"]), None), GlyphMode::Ascii);
        assert_eq!(glyph_mode_from(a(&["--glyphs", "ascii"]), None), GlyphMode::Ascii);
        // a flag beats the environment, the environment beats the default
        assert_eq!(glyph_mode_from(a(&["--glyphs=unicode"]), Some("ascii")), GlyphMode::Unicode);
        assert_eq!(glyph_mode_from(a(&["--bogus"]), Some("ASCII")), GlyphMode::Ascii);
        assert_eq!(glyph_mode_from(a(&[]), Some("nonsense")), GlyphMode::Auto);
    }

    #[test]
    fn auto_ascii_rules() {
        let good = TermEnv {
            windows: false,
            lang: Some("en_US.UTF-8".to_string()),
            term: "xterm-256color".to_string(),
            in_mux: false,
            remote: true,
            libc_ok: Some(true),
            win_modern: false,
        };
        assert!(!auto_ascii(&good));
        assert!(auto_ascii(&TermEnv { lang: Some("C".to_string()), ..good.clone() }));
        assert!(auto_ascii(&TermEnv { lang: Some("ko_KR.EUC-KR".to_string()), ..good.clone() }));
        assert!(!auto_ascii(&TermEnv { lang: Some("ko_KR.utf8".to_string()), ..good.clone() }));
        assert!(auto_ascii(&TermEnv { term: "linux".to_string(), ..good.clone() }));
        // old libc tables matter only when something on this box re-measures the line
        assert!(!auto_ascii(&TermEnv { libc_ok: Some(false), ..good.clone() })); // plain SSH
        assert!(auto_ascii(&TermEnv { libc_ok: Some(false), in_mux: true, ..good.clone() })); // tmux here
        assert!(auto_ascii(&TermEnv { libc_ok: Some(false), remote: false, ..good.clone() })); // local terminal
        assert!(!auto_ascii(&TermEnv { libc_ok: None, in_mux: true, ..good.clone() })); // nothing to go on
        assert!(auto_ascii(&TermEnv { lang: None, in_mux: true, ..good.clone() }));
        assert!(!auto_ascii(&TermEnv { lang: None, ..good.clone() }));
        let win = TermEnv { windows: true, win_modern: true, ..good.clone() };
        assert!(!auto_ascii(&win));
        assert!(!auto_ascii(&TermEnv { lang: None, ..win.clone() })); // LANG is rarely set on Windows
        assert!(auto_ascii(&TermEnv { lang: Some("C".to_string()), ..win.clone() })); // but an explicit non-UTF-8 one counts
        assert!(auto_ascii(&TermEnv { win_modern: false, ..win }));
    }

    #[test]
    fn remote_detection_without_ssh_variables() {
        assert!(is_ec2_hostname("ip-172-31-16-160"));
        assert!(!is_ec2_hostname("ip-172-31-16"));
        assert!(!is_ec2_hostname("my-mac"));
        assert!(!is_ec2_hostname("ip-1234-1-1-1"));
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // ancestry is consulted even with no SSH_* in the environment of a test run
        assert!(is_remote(&v(&["statusline-rs", "bash", "node", "bash", "sshd-session"]), Some("box")));
        assert!(is_remote(&v(&["statusline-rs", "bash", "node", "zsh", "mosh-server"]), Some("box")));
        assert!(in_mux(&v(&["statusline-rs", "bash", "node", "bash", "tmux: server"])));
        assert!(in_mux(&v(&["statusline-rs", "sh", "SCREEN"])));
        assert!(!in_mux(&v(&["statusline-rs", "bash", "node", "bash", "sshd-session"])) || env_set("TMUX") || env_set("STY"));
    }

    #[test]
    fn ascii_mode_prints_only_ascii() {
        let g = Glyphs::ASCII;
        let mut all = String::new();
        all.push_str(&rate_limit_segment("5h", 23.0, Some(2000.0), Some(1000.0), &g));
        all.push_str(&weekly_segment(Some(12.0), Some(1000.0 + 6.0 * 86_400.0), 1000.0, &g));
        all.push_str(&weekly_segment(Some(73.0), Some(1000.0 + 6.0 * 86_400.0), 1000.0, &g));
        all.push_str(&weekly_segment(None, None, WEEK_ANCHOR + 86_400.0, &g));
        all.push_str(&bar(37.0, 10, &g));
        all.push_str(&g.ctx_marker(95.0, true));
        all.push_str(&g.ctx_marker(10.0, false));
        all.push_str(&g.effort("max"));
        all.push_str(&g.host("ip-172-31-16-160", true));
        all.push_str(&g.host("mac", false));
        all.push_str(&g.dot());
        all.push_str(g.hourglass());
        all.push_str(&g.title("fix the parser"));
        all.push_str(g.ellipsis());
        let waiting = LoopView { wake_in: Some(725.0), ..LoopView::default() };
        for s in session_sectors("fix the parser", true, Some(("all tests pass", &waiting)), Some(true), &g)
            .iter()
            .chain(session_sectors("", false, Some(("", &LoopView::default())), Some(false), &g).iter())
        {
            all.push_str(&s.render());
        }
        assert!(all.is_ascii(), "{:?}", all);
        // and the unicode set still carries the glyphs
        assert!(bar(37.0, 10, &Glyphs::UNICODE).contains('█'));
        assert!(Glyphs::UNICODE.host("x", true).contains('🌐'));
        assert!(Glyphs::UNICODE.ctx_marker(10.0, false).contains('🟢'));
    }

    #[test]
    fn changing_fields_keep_their_width() {
        // every value that moves between refreshes renders at one width, so nothing
        // after it on the line shifts, and a cell-diffing layer repaints only digits
        let w = |s: String| visible(&s).chars().count();
        for v in [0.0, 4.0, 14.0, 99.0, 100.0] {
            assert_eq!(fmt_pct(v).len(), 3, "pct {}", v);
        }
        for n in [0, 999, 1_000, 12_345, 136_779, 999_949, 1_020_000, 9_999_999] {
            assert_eq!(fmt_tokens(n).len(), 6, "tokens {}", n);
        }
        for ms in [60_000.0, 2_520_000.0, 16_260_000.0, 5.0 * 3_600_000.0] {
            assert_eq!(fmt_duration(ms).unwrap().len(), 6, "duration {}", ms);
        }
        for s in [120.0, 3_660.0, 90_000.0, 6.9 * 86_400.0] {
            assert_eq!(fmt_span(s).unwrap().len(), 6, "span {}", s);
            assert_eq!(fmt_span_compact(s).unwrap().len(), 6, "compact {}", s);
        }
        for g in [Glyphs::UNICODE, Glyphs::ASCII] {
            // 16 minutes vs 4h12m left, 4% vs 44% used
            let a = w(rate_limit_segment("5h", 4.0, Some(1960.0), Some(1000.0), &g));
            let b = w(rate_limit_segment("5h", 44.0, Some(16_120.0), Some(1000.0), &g));
            assert_eq!(a, b);
            // both under pace: 12% used after 1 day vs 3% used after half a day
            let c = w(weekly_segment(Some(12.0), Some(1000.0 + 6.0 * 86_400.0), 1000.0, &g));
            let d = w(weekly_segment(Some(3.0), Some(1000.0 + 6.5 * 86_400.0), 1000.0, &g));
            assert_eq!(c, d);
            assert_eq!(w(bar(0.0, 10, &g)), w(bar(100.0, 10, &g)));
        }
    }

    #[test]
    fn week_anchor_override_shifts_the_fallback_grid() {
        // with resets_at the anchor is irrelevant; without it, elapsed is measured
        // from the given grid
        let now = WEEK_ANCHOR + 86_400.0;
        assert_eq!(week_elapsed_secs_at(Some(now + 3600.0), now, 0.0), WEEK_SECS - 3600.0);
        assert_eq!(week_elapsed_secs_at(None, now, WEEK_ANCHOR), 86_400.0);
        assert_eq!(week_elapsed_secs_at(None, now, WEEK_ANCHOR + 3600.0), 86_400.0 - 3600.0);
        assert_eq!(week_elapsed_secs_at(None, now, now), 0.0);
    }

    #[test]
    fn display_width_counts_terminal_columns() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("🟢 █░ ⏳3d"), 2 + 1 + 1 + 1 + 1 + 2 + 2);
        assert_eq!(display_width("한글 host"), 4 + 5);
        assert_eq!(display_width(&format!("{}x{}", C_DIM, RESET)), 1);
        assert_eq!(display_width(&bar(50.0, 10, &Glyphs::UNICODE)), 10);
        assert_eq!(display_width(&bar(50.0, 10, &Glyphs::ASCII)), 12);
        assert_eq!(display_width(" · "), 3);
    }

    #[test]
    fn target_width_precedence() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(target_width(a(&[]), None, None), None);
        assert_eq!(target_width(a(&[]), None, Some("120")), Some(118)); // COLUMNS minus the margin
        assert_eq!(target_width(a(&[]), Some("100"), Some("120")), Some(100));
        assert_eq!(target_width(a(&["--width", "90"]), Some("100"), Some("120")), Some(90));
        assert_eq!(target_width(a(&["--width=80"]), None, None), Some(80));
        assert_eq!(target_width(a(&["--width", "0"]), None, Some("120")), None); // 0 = never shorten
        assert_eq!(target_width(a(&["--ascii"]), None, Some("abc")), None);
    }

    #[test]
    fn fit_line_sheds_lowest_rank_first() {
        let sep = " | ";
        let build = || {
            let mut a = Sector::new(" . ");
            a.push(Item::fixed("model".to_string()));
            a.push(Item::optional("think on".to_string(), 30));
            let mut b = Sector::new(" . ");
            b.push(Item::fixed("7d 33% used".to_string()));
            b.push(Item::steps(
                vec![
                    "16% under pace ( 1d02h)".to_string(),
                    "16% under pace".to_string(),
                    String::new(),
                ],
                vec![10, 35],
            ));
            let c = Sector::one(Item::optional("a long session title".to_string(), 5));
            vec![a, b, c]
        };
        let full = "model . think on | 7d 33% used . 16% under pace ( 1d02h) | a long session title";
        assert_eq!(fit_line(build(), None, sep), full);
        assert_eq!(fit_line(build(), Some(200), sep), full);
        // 1st: the lowest rank goes, separator included
        assert_eq!(
            fit_line(build(), Some(full.len() - 1), sep),
            "model . think on | 7d 33% used . 16% under pace ( 1d02h)"
        );
        // 2nd: the pace parenthetical
        assert_eq!(
            fit_line(build(), Some(50), sep),
            "model . think on | 7d 33% used . 16% under pace"
        );
        // 3rd: think; 4th: the pace words
        assert_eq!(fit_line(build(), Some(40), sep), "model | 7d 33% used . 16% under pace");
        assert_eq!(fit_line(build(), Some(20), sep), "model | 7d 33% used");
        // nothing left to shed: the shortest form comes back even if it still overflows
        assert_eq!(fit_line(build(), Some(5), sep), "model | 7d 33% used");
    }

    #[test]
    fn narrow_terminal_keeps_the_budget_numbers() {
        // a realistic ~150-column line 1 squeezed into narrower terminals
        let g = Glyphs::UNICODE;
        let dot = g.dot();
        let sep = format!(" {}|{} ", C_SEP, RESET);
        let line = |width: Option<usize>| {
            let mut mode = Sector::new(&dot);
            mode.push(Item::fixed(format!("{}{}Fable 5.1{}", BOLD, C_MODEL, RESET)));
            mode.push(Item::optional(
                format!("{}{}{}", color_for_effort("max"), g.effort("max"), RESET),
                R_EFFORT,
            ));
            mode.push(Item::optional(format!("{}think on{}", C_ON, RESET), R_THINK));
            let mut ctx = Sector::new(" ");
            ctx.push(Item::optional(
                format!("{}{}", g.ctx_marker(13.7, false), bar(13.7, 10, &g)),
                R_GAUGE,
            ));
            ctx.push(Item::steps(
                vec![
                    format!("{}/1M ({:>5.1}%)", fmt_tokens(136_779), 13.7),
                    format!("{:>5.1}%", 13.7),
                ],
                vec![R_TOKENS],
            ));
            let five = rate_limit_sector("5h", 11.0, Some(3520.0), Some(1000.0), &g);
            let seven = weekly_sector(
                Some(33.0),
                Some(1000.0 + 3.0 * 86_400.0 + 13.0 * 3600.0),
                1000.0,
                &g,
            );
            let mut spend = Sector::new(&dot);
            spend.push(Item::optional(format!("{:>7}", "23h 13m"), R_ELAPSED));
            spend.push(Item::optional(format!("{:>7}", "$539.75"), R_COST));
            fit_line(vec![mode, ctx, five, seven, spend], width, &sep)
        };
        let full = line(None);
        assert!(display_width(&full) > 150, "{}", visible(&full));
        for w in [118usize, 100, 80, 60] {
            let l = line(Some(w));
            let v = visible(&l);
            assert!(display_width(&l) <= w, "width {}: {} cols: {}", w, display_width(&l), v);
            assert!(v.contains("5h  11%") && v.contains("7d  33% used"), "width {}: {}", w, v);
        }
        let at_118 = visible(&line(Some(118)));
        assert!(at_118.contains("% under pace"), "pace words outlive think: {}", at_118);
        assert!(!at_118.contains("think on"), "{}", at_118);
    }

    // ---- session: title, goal, loop, remote control ----

    #[test]
    fn iso_timestamps_become_unix_ms() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(iso_ms("2000-03-01T00:00:00.5Z"), Some(951_868_800_500.0));
        // a ScheduleWakeup result of that day said 15:28:00 KST == this instant
        assert_eq!(iso_ms("2026-12-07T06:28:00.000Z"), Some(1_796_624_880_000.0));
        assert_eq!(iso_ms("2026-12-07T05:28:53.551Z"), Some(1_796_621_333_551.0));
        assert_eq!(iso_ms("2026-12-07"), None);
        assert_eq!(iso_ms("2026-13-07T05:28:53Z"), None);
        assert_eq!(iso_ms("not a timestamp at all"), None);
    }

    #[test]
    fn text_is_cleaned_and_cut_by_columns() {
        assert_eq!(clean_text("  fix\n\tthe   parser \r\n"), "fix the parser");
        // an escape sequence in a title must not reach the terminal
        assert_eq!(clean_text("a\x1b[31mb"), "a [31mb");
        assert_eq!(truncate_cols("short", 10, "…"), "short");
        assert_eq!(truncate_cols("abcdefghij", 6, "…"), "abcde…");
        assert_eq!(truncate_cols("abcdefghij", 6, ".."), "abcd..");
        // Hangul is two columns a syllable: 7 columns hold three of them and the mark
        let cut = truncate_cols("한글제목입니다", 7, "…");
        assert_eq!(cut, "한글제…");
        assert_eq!(display_width(&cut), 7);
        // no dangling space in front of the mark
        assert_eq!(truncate_cols("ab cdef", 4, "…"), "ab…");
    }

    #[test]
    fn json_strings_round_trip() {
        for s in ["plain", "quote \" back \\ slash", "line\nbreak\ttab", "한글 🎯", "\u{1}"] {
            let j = parse(&json_str(s)).unwrap();
            assert_eq!(j.as_str(), Some(s));
        }
    }

    // transcript lines in the exact shapes Claude Code 2.1.3xx writes
    const T_AI: &str = r#"{"type":"ai-title","aiTitle":"Status line session lamps","sessionId":"s1"}"#;
    const T_CUSTOM: &str = r#"{"type":"custom-title","customTitle":"statusline v2","sessionId":"s1"}"#;
    const T_WAKE: &str = r#"{"parentUuid":"p","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_w","type":"tool_result","content":"Next wakeup scheduled for 15:28:00 (in 3546s)."}]},"uuid":"u","timestamp":"2026-12-07T05:28:53.551Z","toolUseResult":{"scheduledFor":1796624880000,"clampedDelaySeconds":3600,"wasClamped":false},"sessionId":"s1"}"#;
    const T_WAKE_STOP: &str = r#"{"parentUuid":"p","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_x","type":"tool_result","content":"Loop stopped"}]},"uuid":"u","timestamp":"2026-12-07T05:29:04.193Z","toolUseResult":{"scheduledFor":0,"clampedDelaySeconds":0,"wasClamped":false,"stopped":true,"cancelledWakeups":1},"sessionId":"s1"}"#;
    const T_CRON_CALL: &str = r#"{"parentUuid":"p","isSidechain":false,"message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_c","name":"CronCreate","input":{"cron":"*/5 * * * *","prompt":"/check-deploy","recurring":true},"caller":{"type":"direct"}}]},"type":"assistant","uuid":"u","timestamp":"2026-12-07T05:28:52.741Z","sessionId":"s1"}"#;
    const T_CRON_MADE: &str = r#"{"parentUuid":"p","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_c","type":"tool_result","content":"Scheduled recurring task 14c22577"}]},"uuid":"u","timestamp":"2026-12-07T05:28:53.579Z","toolUseResult":{"id":"14c22577","humanSchedule":"Every 5 minutes","recurring":true,"durable":false,"nextFireAt":1796621700000},"sessionId":"s1"}"#;
    const T_CRON_ONESHOT: &str = r#"{"parentUuid":"p","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_o","type":"tool_result","content":"Scheduled one-shot task aa11bb22"}]},"uuid":"u","timestamp":"2026-12-07T05:28:54.000Z","toolUseResult":{"id":"aa11bb22","humanSchedule":"17 3 31 12 *","recurring":false,"durable":false,"nextFireAt":1798654620000},"sessionId":"s1"}"#;
    const T_CRON_DELETE: &str = r#"{"parentUuid":"p","isSidechain":false,"message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_d","name":"CronDelete","input":{"id":"14c22577"},"caller":{"type":"direct"}}]},"type":"assistant","uuid":"u","timestamp":"2026-12-07T05:29:04.300Z","sessionId":"s1"}"#;

    fn goal_line(body: &str) -> String {
        format!(
            r#"{{"parentUuid":"p","isSidechain":false,"attachment":{{"type":"goal_status",{}}},"type":"attachment","uuid":"u","timestamp":"2026-12-07T05:30:00.000Z","sessionId":"s1"}}"#,
            body
        )
    }

    #[test]
    fn transcript_records_set_titles() {
        let mut st = Scan::default();
        scan_line(&mut st, T_AI);
        assert_eq!(st.ai_title, "Status line session lamps");
        assert_eq!(st.custom_title, "");
        scan_line(&mut st, T_CUSTOM);
        assert_eq!(st.custom_title, "statusline v2");
        // the generated title keeps being rewritten; it never touches the given name
        scan_line(&mut st, T_AI);
        assert_eq!(st.custom_title, "statusline v2");
    }

    #[test]
    fn transcript_records_follow_the_goal() {
        let mut st = Scan::default();
        scan_line(&mut st, &goal_line(r#""met":false,"sentinel":true,"condition":"all tests pass""#));
        assert_eq!(st.goal, "all tests pass");
        // the evaluator said "not yet": still pursuing it
        scan_line(&mut st, &goal_line(r#""met":false,"condition":"all tests pass","reason":"2 tests fail""#));
        assert_eq!(st.goal, "all tests pass");
        scan_line(&mut st, &goal_line(r#""met":true,"condition":"all tests pass","reason":"green","iterations":3,"durationMs":9000,"tokens":1200"#));
        assert_eq!(st.goal, "");
        // set again, then given up as impossible
        scan_line(&mut st, &goal_line(r#""met":false,"sentinel":true,"condition":"ship\nit""#));
        assert_eq!(st.goal, "ship it");
        scan_line(&mut st, &goal_line(r#""met":false,"failed":true,"condition":"ship it","reason":"no access""#));
        assert_eq!(st.goal, "");
        // /goal clear writes a met sentinel
        scan_line(&mut st, &goal_line(r#""met":false,"sentinel":true,"condition":"x""#));
        scan_line(&mut st, &goal_line(r#""met":true,"sentinel":true,"condition":"x""#));
        assert_eq!(st.goal, "");
    }

    #[test]
    fn transcript_mentions_and_subagent_rows_are_not_records() {
        let mut st = Scan::default();
        // a tool result that quotes a goal record: the quotes are escaped inside
        // the string, so it is not a record of this session
        let quoted = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t","type":"tool_result","content":"{\"attachment\":{\"type\":\"goal_status\",\"met\":false,\"condition\":\"fake\"},\"type\":\"attachment\"}"}]},"timestamp":"2026-12-07T05:30:00.000Z","toolUseResult":{"stdout":"{\"scheduledFor\":1796624880000,\"clampedDelaySeconds\":60}"}}"#;
        scan_line(&mut st, quoted);
        assert_eq!(st, Scan::default());
        // a subagent's own goal / wakeup rows
        let side = goal_line(r#""met":false,"sentinel":true,"condition":"subagent goal""#)
            .replace("\"isSidechain\":false", "\"isSidechain\":true");
        scan_line(&mut st, &side);
        scan_line(&mut st, &T_WAKE.replace("\"isSidechain\":false", "\"isSidechain\":true"));
        assert_eq!(st, Scan::default());
        // some other tool's result that happens to carry a scheduledFor
        scan_line(&mut st, r#"{"type":"user","timestamp":"2026-12-07T05:30:00.000Z","toolUseResult":{"scheduledFor":1796624880000}}"#);
        assert_eq!(st.wake_ms, 0.0);
        scan_line(&mut st, "not json \"goal_status\"");
        assert_eq!(st, Scan::default());
    }

    #[test]
    fn transcript_records_follow_the_loops() {
        let mut st = Scan::default();
        scan_line(&mut st, T_WAKE);
        assert_eq!(st.wake_ms, 1_796_624_880_000.0);
        st.wake_over = true;
        // a new wakeup re-arms; the model's stop clears
        scan_line(&mut st, T_WAKE);
        assert!(!st.wake_over);
        scan_line(&mut st, T_WAKE_STOP);
        assert_eq!(st.wake_ms, 0.0);

        // a fixed interval: the call carries the expression, the result the id
        scan_line(&mut st, T_CRON_CALL);
        assert_eq!(st.pend, vec![("toolu_c".to_string(), "*/5 * * * *".to_string())]);
        scan_line(&mut st, T_CRON_MADE);
        assert!(st.pend.is_empty());
        assert_eq!(
            st.crons,
            vec![CronJob {
                id: "14c22577".to_string(),
                cron: "*/5 * * * *".to_string(),
                made_ms: 1_796_621_333_579.0,
            }]
        );
        // a one-shot reminder is not a loop
        scan_line(&mut st, T_CRON_ONESHOT);
        assert_eq!(st.crons.len(), 1);
        scan_line(&mut st, T_CRON_DELETE);
        assert!(st.crons.is_empty());
        // the result without its call (read from mid-file): the tool's wording stands in
        scan_line(&mut st, T_CRON_MADE);
        assert_eq!(st.crons[0].cron, "Every 5 minutes");

        // loops handed over by /clear
        let mut carried = Scan::default();
        scan_line(
            &mut carried,
            r#"{"attachment":{"type":"session_cron_carry","tasks":[{"id":"c1","cron":"7 * * * *","prompt":"p","createdAt":1,"recurring":true},{"id":"c2","cron":"0 9 1 1 *","prompt":"p","createdAt":1,"recurring":false}],"wakeup":{"prompt":"p","scheduledFor":1796624880000}},"type":"attachment","timestamp":"2026-12-07T05:30:00.000Z"}"#,
        );
        assert_eq!(carried.crons.len(), 1);
        assert_eq!(carried.crons[0].id, "c1");
        assert_eq!(carried.wake_ms, 1_796_624_880_000.0);
    }

    #[test]
    fn transcript_is_read_incrementally() {
        let p = std::env::temp_dir().join(format!("sl-scan-{}.jsonl", std::process::id()));
        let path = p.to_str().unwrap();
        let goal = goal_line(r#""met":false,"sentinel":true,"condition":"all tests pass""#);
        let half = T_WAKE.len() / 2;
        // two whole lines and half of a third, as a reader catches a writer mid-line
        fs::write(&p, format!("{}\n{}\n{}", T_AI, goal, &T_WAKE[..half])).unwrap();
        let mut st = Scan::default();
        scan_transcript(&mut st, path, SCAN_SLICE);
        assert_eq!(st.off as usize, T_AI.len() + goal.len() + 2);
        assert_eq!((st.ai_title.as_str(), st.goal.as_str()), ("Status line session lamps", "all tests pass"));
        assert_eq!(st.wake_ms, 0.0);
        // nothing new: nothing changes
        let same = st.clone();
        scan_transcript(&mut st, path, SCAN_SLICE);
        assert_eq!(st, same);
        // the rest of the line arrives
        let mut f = fs::File::options().append(true).open(&p).unwrap();
        use std::io::Write;
        write!(f, "{}\n", &T_WAKE[half..]).unwrap();
        scan_transcript(&mut st, path, SCAN_SLICE);
        assert_eq!(st.wake_ms, 1_796_624_880_000.0);
        assert_eq!(st.off, fs::metadata(&p).unwrap().len());

        // a shorter file under the same name is a different transcript: start over
        fs::write(&p, format!("{}\n", T_CUSTOM)).unwrap();
        scan_transcript(&mut st, path, SCAN_SLICE);
        assert_eq!(st.custom_title, "statusline v2");
        assert_eq!((st.goal.as_str(), st.wake_ms), ("", 0.0));

        // a line longer than a whole read is stepped over, in as many reads as it
        // takes, and the lines after it are still seen
        let huge = format!("{{\"type\":\"user\",\"blob\":\"{}\"}}", "x".repeat(1000));
        fs::write(&p, format!("{}\n{}\n{}\n", T_AI, huge, goal)).unwrap();
        let mut st = Scan::default();
        let len = fs::metadata(&p).unwrap().len();
        for _ in 0..200 {
            if st.off == len {
                break;
            }
            scan_transcript(&mut st, path, 300);
        }
        assert_eq!(st.off, len);
        assert!(!st.skip);
        assert_eq!((st.ai_title.as_str(), st.goal.as_str()), ("Status line session lamps", "all tests pass"));

        // a missing file leaves the state alone
        let _ = fs::remove_file(&p);
        let kept = st.clone();
        scan_transcript(&mut st, path, SCAN_SLICE);
        assert_eq!(st, kept);
    }

    #[test]
    fn scan_state_round_trips() {
        let st = Scan {
            path: "C:\\Users\\me\\.claude\\projects\\p\\s.jsonl".to_string(),
            off: 123_456_789_012,
            skip: true,
            custom_title: "say \"hi\"".to_string(),
            ai_title: "상태창 설정".to_string(),
            goal: "all tests pass".to_string(),
            wake_ms: 1_796_624_880_000.0,
            wake_over: true,
            crons: vec![CronJob {
                id: "14c22577".to_string(),
                cron: "*/5 * * * *".to_string(),
                made_ms: 1_796_621_333_579.0,
            }],
            pend: vec![("toolu_c".to_string(), "7 * * * *".to_string())],
        };
        assert_eq!(scan_from_json(&parse(&scan_to_json(&st)).unwrap()), st);
        assert_eq!(scan_from_json(&parse(&scan_to_json(&Scan::default())).unwrap()), Scan::default());
        // a state file from nowhere reads as "nothing known"
        assert_eq!(scan_from_json(&parse("{}").unwrap()), Scan::default());
        assert_eq!(scan_state_path("abc").file_name().unwrap(), "abc.scan.json");
    }

    #[test]
    fn registry_names_the_live_process() {
        let dir = std::env::temp_dir().join(format!("sl-reg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // a crashed process of session X left its record; the live one started later
        fs::write(dir.join("100.json"), r#"{"pid":100,"sessionId":"X","startedAt":1000,"status":"idle","bridgeSessionId":"cse_old"}"#).unwrap();
        fs::write(dir.join("200.json"), r#"{"pid":200,"sessionId":"X","startedAt":2000,"status":"busy","bridgeSessionId":null}"#).unwrap();
        fs::write(dir.join("300.json"), r#"{"pid":300,"sessionId":"Y","startedAt":3000,"bridgeSessionId":"cse_01ABC"}"#).unwrap();
        // mentions X without being its record
        fs::write(dir.join("400.json"), r#"{"pid":400,"sessionId":"Z","startedAt":9000,"hostSessionId":"X"}"#).unwrap();
        fs::write(dir.join("200.abc.key"), "X").unwrap();
        fs::write(dir.join("500.json"), "{ torn").unwrap();

        let x = read_registry(&dir, "X").unwrap();
        assert_eq!(x, Registry { rc: false, status: "busy".to_string(), started_ms: 2000.0 });
        let y = read_registry(&dir, "Y").unwrap();
        assert!(y.rc);
        assert_eq!(y.status, "");
        assert_eq!(read_registry(&dir, "nobody"), None);
        assert_eq!(read_registry(&dir, ""), None);
        assert_eq!(read_registry(&dir.join("missing"), "X"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cron_intervals() {
        assert_eq!(cron_every("*/5 * * * *").as_deref(), Some("5m"));
        assert_eq!(cron_every("* * * * *").as_deref(), Some("1m"));
        assert_eq!(cron_every("7 * * * *").as_deref(), Some("1h"));
        assert_eq!(cron_every("7 */2 * * *").as_deref(), Some("2h"));
        assert_eq!(cron_every("57 8 * * *").as_deref(), Some("1d"));
        assert_eq!(cron_every("0 9 * * 1-5"), None); // weekdays: not a plain interval
        assert_eq!(cron_every("*/0 * * * *"), None);
        assert_eq!(cron_every("Every 5 minutes"), None);
    }

    #[test]
    fn loop_view_follows_the_wakeup() {
        let now = 1_000_000_000.0;
        let reg = |status: &str, started: f64| Registry {
            rc: false,
            status: status.to_string(),
            started_ms: started,
        };
        let armed = |at: f64| Scan { wake_ms: at, ..Scan::default() };

        // waiting: the countdown, whatever the session is doing meanwhile
        let mut st = armed(now + 725_000.0);
        let v = loop_view(&mut st, Some(&reg("busy", 1.0)), now);
        assert_eq!((v.wake_in, v.running, v.count()), (Some(725.0), false, 1));
        // just due: on its way in, even with nothing to ask
        let mut st = armed(now - 5_000.0);
        assert!(loop_view(&mut st, None, now).running);
        assert!(!st.wake_over);
        // due a while ago and the session is working: that is the iteration
        let mut st = armed(now - 300_000.0);
        assert!(loop_view(&mut st, Some(&reg("busy", 1.0)), now).running);
        assert!(loop_view(&mut st, Some(&reg("waiting", 1.0)), now).running);
        assert!(!st.wake_over);
        // idle after it: the model scheduled nothing further — the loop has ended,
        // and a later busy turn is not mistaken for it
        let v = loop_view(&mut st, Some(&reg("idle", 1.0)), now);
        assert_eq!(v.count(), 0);
        assert!(st.wake_over);
        assert_eq!(loop_view(&mut st, Some(&reg("busy", 1.0)), now).count(), 0);
        // due while no process had the session: it never fires
        let mut st = armed(now - 5_000.0);
        assert_eq!(loop_view(&mut st, Some(&reg("busy", now - 1_000.0)), now).count(), 0);
        // nothing scheduled
        assert_eq!(loop_view(&mut Scan::default(), None, now), LoopView::default());
    }

    #[test]
    fn loop_view_counts_this_process_cron_jobs() {
        let now = 40.0 * 86_400_000.0;
        let job = |id: &str, cron: &str, made: f64| CronJob {
            id: id.to_string(),
            cron: cron.to_string(),
            made_ms: made,
        };
        let mut st = Scan {
            crons: vec![
                job("old-process", "*/5 * * * *", now - 7_200_000.0),
                job("live", "*/10 * * * *", now - 60_000.0),
                job("odd", "0 9 * * 1-5", now - 30_000.0),
                job("expired", "7 * * * *", now - 31.0 * 86_400_000.0),
            ],
            ..Scan::default()
        };
        let started = now - 3_600_000.0;
        let reg = Registry { rc: false, status: "idle".to_string(), started_ms: started };
        // jobs die with the process that made them, and after 30 days
        let v = loop_view(&mut st, Some(&reg), now);
        assert_eq!(v.every, vec!["10m".to_string(), String::new()]);
        assert_eq!(v.count(), 2);
        // without a registry record there is no process start to compare against
        assert_eq!(loop_view(&mut st, None, now).every.len(), 3);
    }

    #[test]
    fn lamps_render_lit_and_unlit() {
        let u = Glyphs::UNICODE;
        let a = Glyphs::ASCII;
        let show = |it: Item| visible(it.text());
        // with the colors stripped: a lit lamp is capitals, padded for its color
        // block (bracketed in ASCII); an unlit one is the bare lower-case word
        assert_eq!(show(goal_item("", &u)), "goal");
        assert_eq!(show(goal_item("", &a)), "goal");
        assert_eq!(show(goal_item("all tests pass", &u)), " GOAL  all tests pass");
        assert_eq!(show(goal_item("all tests pass", &a)), "[GOAL] all tests pass");
        let long = "every test in the suite passes and CI is green on main";
        // the condition gets 32 columns (one fewer when the cut lands after a space)
        let cut = show(goal_item(long, &u));
        assert_eq!(cut, " GOAL  every test in the suite passes…");

        let waiting = LoopView { wake_in: Some(725.0), ..LoopView::default() };
        let running = LoopView { running: true, ..LoopView::default() };
        let every = LoopView { every: vec!["5m".to_string()], ..LoopView::default() };
        let both = LoopView { wake_in: Some(45.0), every: vec![String::new(), "1h".to_string()], ..LoopView::default() };
        let odd = LoopView { every: vec![String::new()], ..LoopView::default() };
        assert_eq!(show(loop_item(&LoopView::default(), &u)), "loop");
        assert_eq!(show(loop_item(&waiting, &u)), " LOOP  ⏳12m");
        assert_eq!(show(loop_item(&waiting, &a)), "[LOOP] ~12m");
        assert_eq!(show(loop_item(&running, &u)), " LOOP  running");
        assert_eq!(show(loop_item(&running, &a)), "[LOOP] running");
        assert_eq!(show(loop_item(&every, &u)), " LOOP  5m");
        assert_eq!(show(loop_item(&both, &u)), " LOOP  ⏳45s +2");
        assert_eq!(show(loop_item(&odd, &u)), " LOOP ");
        // the countdown keeps its width as it runs down
        for s in [3599.0, 600.0, 61.0, 59.0, 9.0, 0.0] {
            assert_eq!(fmt_wake(s).len(), 3, "{}", s);
        }
        assert_eq!((fmt_wake(3599.0), fmt_wake(61.0), fmt_wake(59.0)), ("59m".to_string(), " 1m".to_string(), "59s".to_string()));

        assert_eq!(show(rc_item(true, &u)), " RC ");
        assert_eq!(show(rc_item(false, &u)), "rc");
        assert_eq!(show(rc_item(true, &a)), "[RC]");
        assert_eq!(show(rc_item(false, &a)), "rc");

        // a lamp with no source to read is not drawn
        let s = session_sectors("t", false, None, None, &u);
        assert_eq!(visible(&render_line(&s, " | ")), "💬 t");
        let s = session_sectors("", false, None, Some(false), &u);
        assert_eq!(visible(&render_line(&s, " | ")), "rc");
    }

    /// The text drawn while a background color is on, one string per block, and
    /// whether the string ends with a background still on (it would then run on
    /// across the rest of the line).
    fn blocks(s: &str) -> (Vec<String>, bool) {
        let mut out: Vec<String> = Vec::new();
        let mut on = false;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                if on {
                    out.last_mut().unwrap().push(c);
                }
                continue;
            }
            assert_eq!(chars.next(), Some('['), "only CSI sequences are printed: {:?}", s);
            let mut params = String::new();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    assert_eq!(d, 'm', "only SGR sequences are printed: {:?}", s);
                    break;
                }
                params.push(d);
            }
            if params == "0" {
                on = false;
            } else if params.starts_with("48;") {
                assert!(!on, "a block opened inside a block: {:?}", s);
                on = true;
                out.push(String::new());
            }
        }
        (out, on)
    }

    #[test]
    fn lit_lamps_are_color_blocks_that_end_with_the_label() {
        let waiting = LoopView { wake_in: Some(725.0), every: vec!["1d".to_string()], ..LoopView::default() };
        let off = LoopView::default();
        for (g, labels) in [
            (Glyphs::UNICODE, [" GOAL ", " LOOP ", " RC "]),
            (Glyphs::ASCII, ["[GOAL]", "[LOOP]", "[RC]"]),
        ] {
            // every form a lit lamp can shrink to: the block holds the label and
            // nothing else — the detail after it is back on the normal background
            let lit = [goal_item("all tests pass", &g), loop_item(&waiting, &g), rc_item(true, &g)];
            for (it, label) in lit.iter().zip(labels) {
                for cand in it.cands.iter().filter(|c| !c.is_empty()) {
                    assert_eq!(blocks(cand), (vec![label.to_string()], false), "{:?}", cand);
                    assert!(cand.contains(C_INK) && cand.contains(BOLD), "{:?}", cand);
                }
            }
            for (it, bg) in lit.iter().zip([B_GOAL, B_LOOP, B_RC]) {
                assert!(it.cands[0].starts_with(bg), "{:?}", it.cands[0]);
            }
            // an unlit lamp has no block: it is the dim word and nothing more
            for it in [goal_item("", &g), loop_item(&off, &g), rc_item(false, &g)] {
                assert_eq!(blocks(it.text()), (Vec::new(), false));
                assert!(it.text().starts_with(C_DIM), "{:?}", it.text());
            }
            // on the assembled line, at any width: three blocks, each closed, down
            // to the columns the bare labels need (22, or 20 in ASCII); below that
            // they leave together
            let sep = format!(" {}|{} ", C_SEP, RESET);
            let need = labels.iter().map(|l| display_width(l)).sum::<usize>() + 2 * display_width(&g.dot());
            assert_eq!(need, if g.ascii { 20 } else { 22 });
            for width in [None, Some(100), Some(60), Some(need), Some(need - 1), Some(5)] {
                let mut v = session_sectors("fix the parser", true, Some(("all tests pass", &waiting)), Some(true), &g);
                v.push(Sector::one(Item::optional(format!("{}v26.12.07{}", C_DIM, RESET), R_VERSION)));
                let line = fit_line(v, width, &sep);
                let want: Vec<String> = match width {
                    Some(w) if w < need => Vec::new(),
                    _ => labels.iter().map(|l| l.to_string()).collect(),
                };
                assert_eq!(blocks(&line), (want, false), "width {:?}: {:?}", width, line);
            }
        }
        // the label's columns are what the layout counts: the padded or bracketed word
        assert_eq!(display_width(rc_item(true, &Glyphs::UNICODE).text()), 4);
        assert_eq!(display_width(rc_item(true, &Glyphs::ASCII).text()), 4);
        assert_eq!(display_width(goal_item("x", &Glyphs::UNICODE).text()), 6 + 2);
    }

    #[test]
    fn title_shrinks_in_steps() {
        let u = Glyphs::UNICODE;
        let long = "kinggunil/claude-code-addons 상태창 설정 그리고 아주 긴 제목의 나머지 부분";
        let it = title_item(long, false, &u);
        // "💬 " + the title cut to 48 / 30 / 18 columns (a two-column syllable that
        // would straddle the limit leaves one column unused), then nothing
        let shown: Vec<String> = it.cands.iter().map(|c| visible(c)).collect();
        assert_eq!(
            shown,
            vec![
                "💬 kinggunil/claude-code-addons 상태창 설정 그리고…",
                "💬 kinggunil/claude-code-addons…",
                "💬 kinggunil/claude-…",
                "",
            ]
        );
        assert!(it.cands.iter().zip([51usize, 33, 21, 0]).all(|(c, max)| display_width(c) <= max));
        assert_eq!(it.ranks, vec![R_TITLE_LONG, R_TITLE_MID, R_TITLE]);
        // a title that already fits has no shorter forms to step through
        let it = title_item("fix parser", true, &u);
        assert_eq!(it.cands.len(), 2);
        assert_eq!(visible(&it.cands[0]), "💬 fix parser");
        assert!(it.cands[0].starts_with(BOLD), "a given name is bold");
        assert!(!title_item("fix parser", false, &u).cands[0].contains(BOLD));
        let it = title_item("a title of twenty-five col", false, &u);
        assert_eq!(it.ranks, vec![R_TITLE_MID, R_TITLE]);
    }

    #[test]
    fn line_two_sheds_unlit_lamps_first_and_lit_ones_last() {
        let g = Glyphs::UNICODE;
        let dot = g.dot();
        let sep = format!(" {}|{} ", C_SEP, RESET);
        let line = |goal: &str, loops: &LoopView, rc: bool, width: Option<usize>| {
            let mut machine = Sector::new(&dot);
            for (label, rank) in [("CPU", R_CPU), ("GPU", R_GPU), ("RAM", R_RAM), ("VM", R_VM)] {
                machine.push(Item::optional(format!("{}  10%", label), rank));
            }
            machine.push(Item::optional(g.host("my-mac", false), R_HOST));
            let mut v = vec![machine, Sector::one(Item::optional("claude-code-addons".to_string(), R_DIR))];
            v.extend(session_sectors(
                "kinggunil/claude-code-addons 상태창 설정",
                false,
                Some((goal, loops)),
                Some(rc),
                &g,
            ));
            v.push(Sector::one(Item::optional("v26.12.07".to_string(), R_VERSION)));
            visible(&fit_line(v, width, &sep))
        };
        let off = LoopView::default();
        let full = line("", &off, false, None);
        assert!(full.ends_with("| claude-code-addons | goal · loop · rc | 💬 kinggunil/claude-code-addons 상태창 설정 | v26.12.07"), "{}", full);
        // one column short: the three unlit lamps leave together, nothing else moves
        let w = display_width(&full);
        let tight = line("", &off, false, Some(w - 1));
        assert!(tight.ends_with("| claude-code-addons | 💬 kinggunil/claude-code-addons 상태창 설정 | v26.12.07"), "{}", tight);
        // lit lamps stay while the title shortens and the machine numbers go
        let waiting = LoopView { wake_in: Some(725.0), ..LoopView::default() };
        for width in [140usize, 120, 100, 80, 60, 40] {
            let l = line("all tests pass", &waiting, true, Some(width));
            assert!(display_width(&l) <= width, "width {}: {}", width, l);
            assert!(l.contains(" GOAL ") && l.contains(" LOOP ") && l.contains(" RC "), "width {}: {}", width, l);
        }
        let l = line("all tests pass", &waiting, true, Some(120));
        assert!(l.contains("💬 kinggunil/") && l.contains(" LOOP  ⏳12m"), "{}", l);
        // unlit and lit side by side: only the lit one changes shape
        let l = line("", &waiting, false, None);
        assert!(l.ends_with("| goal ·  LOOP  ⏳12m · rc | 💬 kinggunil/claude-code-addons 상태창 설정 | v26.12.07"), "{}", l);
        // with one lamp lit, the unlit two still go as a pair
        let l = line("", &off, true, Some(w - 1));
        assert!(l.contains("|  RC  |") && !l.contains("goal") && !l.contains("loop"), "{}", l);
    }
}
