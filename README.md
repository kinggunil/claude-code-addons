# claude-code-addons

**English** · [한국어](README.ko.md)

Two zero-dependency **Rust** tools for [Claude Code](https://claude.com/claude-code),
installed together by one command:

1. **Status line** — a two-line CPU/GPU/RAM/VM + cost + weekly-quota-pace bar.
2. **claude-notify** — a cross-platform sound when a **long task finishes** or Claude
   **waits for your answer**. By default it speaks the word *"claude"*. Works over
   SSH too (plays on your local machine, not the remote box).

Both are single static binaries — no interpreter, no runtime dependencies, and
for `claude-notify` no `afplay`/`paplay`/PowerShell subprocess and no external
sound file (the voice is embedded at compile time).

---

## Install

### macOS / Linux

```sh
curl -sSfL https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.sh | sh
```

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.ps1 | iex
```

Then **restart Claude Code** (or start a new session).

The installer downloads the sources + the embedded voice, installs the Rust
toolchain via rustup if `rustc` is missing (macOS/Linux; on Windows install Rust
yourself first), compiles both binaries into `~/.claude`, writes a default
`~/.claude/.claude-notify.json`, and patches `~/.claude/settings.json` — adding
the `statusLine` block **and** four `claude-notify` hooks. Existing settings are
preserved; the file is rewritten, and backed up to `settings.json.bak`, only
when something actually changes, so re-running is idempotent and never turns
the backup into a copy of the already-patched file. On
Windows it finishes by running each command through Git Bash exactly as Claude
Code does, so a bad path shows up as a red line in the installer output instead
of as a status line that never appears.

**It also configures the sound target for you.** The installer detects whether
this machine has speakers or is a headless / SSH box and sets things up
accordingly, so the same one-liner does the right thing on both ends:

- **Speaker machine** (local macOS/desktop, or not in an SSH session) → writes
  `remote: ""` (play locally) **and auto-starts the playback daemon**
  (`install-daemon`) so it's ready to receive chimes from your remote boxes.
- **Headless / SSH box** (installed inside an SSH session, or Linux with no
  sound card) → writes `remote: "127.0.0.1:47291"` so the chime is forwarded to
  your speaker machine's daemon over an SSH tunnel; no local daemon is started.

An existing `.claude-notify.json` is never overwritten. The only manual steps
left for the SSH case are the one-line `RemoteForward` in your local
`~/.ssh/config` and **reconnecting the SSH session** (a running session can't
gain the tunnel retroactively) — see [Using it over SSH](#using-it-over-ssh-eg-an-ec2-box).

**Requirements:** `curl` and a C linker for the Rust compile — `cc`/`clang`/`gcc`
(Xcode Command Line Tools on macOS: `xcode-select --install`; `build-essential`
or `gcc` on Linux). On Windows: [Rust](https://rustup.rs) + a linker (VS Build
Tools "Desktop development with C++") and [Git for Windows](https://git-scm.com/downloads/win),
which Claude Code itself needs — the installer uses its Git Bash for the final
check. Windows PowerShell 5.1 and PowerShell 7 both work; no Python.

### Example config

[`settings.example.json`](settings.example.json) is a reference of a working
`~/.claude/settings.json`, split into two labelled groups:

- **(A) what the add-ons need** — the `statusLine` block and the four
  `claude-notify` hooks. The installer merges *only these* into whatever settings
  you already have; you don't add them by hand.
- **(B) the author's personal preferences** (`model`, `effortLevel`,
  `enabledPlugins`, `permissions.defaultMode`) — the installer never touches
  these; copy only the ones you want. Note `"defaultMode": "bypassPermissions"`
  and `"skipDangerousModePermissionPrompt": true` **turn off Claude Code's
  permission prompts** — understand that before copying them.

**Paths are OS-specific.** The example uses the macOS/Linux form
(`$HOME/.claude/statusline-rs`, no extension). On Windows the installer instead
writes a **quoted, forward-slash** absolute path with `.exe`, e.g.
`"C:/Users/you/.claude/statusline-rs.exe"`. That form matters: Claude Code on
Windows runs status line and hook commands through Git Bash, and bash drops
unquoted backslashes, so `C:\Users\you\.claude\statusline-rs.exe` becomes
`C:Usersyou.claudestatusline-rs.exe` → "command not found" → a status line that
silently never shows. If you edit `settings.json` by hand on Windows, use forward
slashes or wrap the path in quotes. Either way the installer fills in the correct
path for your machine — the example is only a manual-setup reference. (The
`_`-prefixed keys in the file are annotations; Claude Code ignores unknown keys.)

---

## 1. Status line

Two lines under the prompt — your **Claude budget** on top, **where you are and
which session this is** below:

```
Opus 4.8 (1M) · ⚡xhigh · think on | 🟢 █░░░░░░░░░ 126.5K/1M ( 12.7%) | 5h   9% ⏳3h 54m | 7d  23% used ·  5% over pace ( 8h24m) · ⏳5d 17h | 4h 31m · $2.74
CPU  10% · GPU  12% · RAM  56% · VM  62% · 🏠 my-mac | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

With a `/goal` set, a `/loop` waiting for its next wakeup and Remote Control
linked, the three lamps light up — each turns from a dim word into a solid
block of color (bright aquamarine, dark teal, blue; the extra space on each side of `GOAL`
below is the block's padding):

```
CPU  10% · GPU  12% · RAM  56% · VM  62% · 🏠 my-mac | mydir |  GOAL  all tests pass and CI is green ·  LOOP  ⏳12m ·  RC  | 💬 mydir-k3 | v26.12.07
```

On an SSH session the host segment turns orange and switches icon, so the whole
bottom line reads as "the box this session is really on":

```
CPU  10% · RAM  56% · VM   0% · 🌐 ip-10-0-1-23 | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

- **Line 1 — Claude budget**: model, effort, thinking toggle, context gauge,
  then Claude.ai rate-limit usage (Pro/Max) — each window as `used%` plus a reset
  countdown behind an ⏳. The 7-day window adds a **weekly pace** in plain words:
  `N% over pace` (burning faster than the even reset-to-reset line) or
  `N% under pace` (headroom), colored by how much slack you have and annotated
  with that gap re-expressed as time; then elapsed time and cost. The pace is
  measured against the `resets_at` Claude Code reports for the 7-day window.
  Without rate-limit data (API-key sessions) the week is assumed to reset
  Saturday 04:00 KST, the author's plan; set `STATUSLINE_WEEK_ANCHOR` to the
  Unix seconds of any reset instant of yours to change that.
- **Line 2 — where / which session**: CPU/GPU/RAM/VM first (the only live-changing
  values, so they get the leftmost first-read spot), then the machine **host**
  (🏠 cyan = local, 🌐 orange = SSH remote — the hostname comes from wherever the
  status line runs, so under SSH it names the remote box) and the working dir;
  then the **goal · loop · rc lamps** (below), the **session name** (what other
  Claude Code sessions on this machine call this one — the address
  `/list-agents` shows), and a `vYY.MM.DD` build tag at the far right
  (compare it against the repo to spot stale machines; a newer one in the repo
  adds a blue `↑YY.MM.DD`, see below). The lamps sit before
  the name so their place doesn't move with its length.

All stats come from direct syscalls (macOS `mach`/`sysctl`, Linux `/proc`,
Windows `kernel32`) — no subprocesses (the GPU on macOS and the 6-hourly update
check excepted), ~2–5 ms per
refresh. CPU counters are cached per session
(`~/.claude/.statusline-cpu/<session>.json`), so several Claude Code sessions
refreshing at once don't reset each other's measurement interval or slow each
other down.

**GPU** — `GPU nn%` is how busy the busiest GPU is, read where each platform
exposes it, with nothing to install:

| Where | Source |
|---|---|
| Windows, NVIDIA | `nvml.dll` (ships with the driver) |
| Windows, AMD / Intel / any | the "GPU Engine" performance counters behind Task Manager's GPU graph (PDH) — the busiest engine of a hardware adapter (DXGI tells them from the software renderer); ~0.3 s to read, so it is refreshed every 5 s |
| Linux, AMD | `/sys/class/drm/card*/device/gpu_busy_percent` (amdgpu) |
| Linux, NVIDIA | `libnvidia-ml.so.1` (ships with the driver), loaded at run time; also finds WSL2's copy; refreshed every 3 s |
| macOS | `ioreg` `IOAccelerator` "Device Utilization %" — the one subprocess, refreshed every 3 s |

Where nothing is readable (a server, VM or EC2 box without a GPU — on Windows
too, where only the software renderer is there — a container, no driver, Intel
integrated graphics on Linux) the segment is simply not drawn. Reading NVML
costs some time per refresh (about 30 ms on a Windows desktop with an RTX card).
A runtime-suspended NVIDIA GPU on Linux (a laptop's dGPU) is not touched, so
polling never wakes it: it reads 0%, or the segment is left out when an Intel
iGPU — which has no counter to read — sits beside it. `STATUSLINE_GPU=off` hides the segment;
`STATUSLINE_GPU=pdh` (Windows) uses the counters only and never touches the
driver, which keeps a laptop's sleeping NVIDIA GPU asleep.

**Update notice** — when the repo's `main` carries a newer `VERSION` than the
build you are running, a blue `↑26.12.12` (`^26.12.12` in ASCII) follows the
version tag, and it goes away as soon as you reinstall. The refresh itself never
goes online: at most every 6 hours it starts a copy of itself in the background
(`statusline-rs --update-check`, no waiting, no inherited pipes) that asks
`raw.githubusercontent.com` once with `curl` for the first 16 KB of
`statusline.rs` and records the version it finds in
`~/.claude/.statusline-update.json`. Offline, behind a proxy that blocks it, or
without `curl` (Windows 10 1803+, macOS and most Linux have it), there is simply
no marker. `STATUSLINE_UPDATE_CHECK=off` turns it off — no request, no marker;
`STATUSLINE_UPDATE_URL` (http/https) points it at a fork's `statusline.rs`.
It only tells: it never downloads or installs anything — updating is the install
one-liner, run by you.

The context count comes from the payload Claude Code sends: `total_input_tokens`,
then `current_usage`, then `used_percentage`, each accepted only if it fits the
window, so one bogus field falls through to the next instead of blanking the
gauge. The transcript file is read only when none of them is usable.

The host turns 🌐 when the shell descends from `sshd`/`mosh-server`/an SSM
session or the box is an EC2 instance (DMI vendor or the default `ip-A-B-C-D`
hostname), so a tmux server or service manager that dropped the `SSH_*`
variables doesn't make a remote box look local.

### Session name and the goal / loop / rc lamps

The name on line 2 (`💬 mydir-k3`) is the one other Claude Code sessions on the
same machine use to reach this session: `/list-agents` lists sessions by it,
and asking Claude to message one sends it there. With two sessions open, read the
other's name off its status line and say "tell `mydir-k3` to …". Claude Code
derives the name when the session starts; **`/rename <name>`** gives it your
own, which is then shown bold. It isn't in the status-line payload (whose
`session_name` is the session's *title*, the one `claude --resume` lists — not
shown here), so it is read from the session registry. A name longer than 32
columns is cut, and a narrow terminal drops it whole rather than shorten it.

`goal` · `loop` · `rc` are lamps, and on and off differ in shape, not just in
hue, so the state is seen from the corner of the eye and survives a screenshot
without color:

- **off** — the bare word in dim gray, lower case: `goal`
- **on** — a solid block of the lamp's color holding the word in dark bold
  capitals, padded by a space each side: `GOAL` on bright
  aquamarine, `LOOP` on dark teal, `RC` on blue. What the lamp has to say follows the block on the
  normal background.

| lamp | off | on | means |
|---|---|---|---|
| goal | `goal` | `GOAL` `every test in the suite passes…` | a `/goal` is being pursued — its condition follows; cleared, achieved or given up turns it off |
| loop | `loop` | `LOOP` `⏳12m` | a self-paced `/loop` is waiting, 12 minutes to its next wakeup |
| | | `LOOP` `running` | that wakeup has fired and the session is working through the iteration |
| | | `LOOP` `5m` | a fixed-interval `/loop 5m …` (a recurring scheduled job) is armed; `+N` counts further loops |
| rc | `rc` | `RC` | Remote Control (`/remote-control`, `--remote-control`) is linked |

So `goal ·  LOOP  ⏳12m +1 · rc` reads: no goal, two loops armed (one wakes in
12 minutes), Remote Control not linked.

Claude Code doesn't put any of the three in the status-line payload, so they are
read from what it keeps on disk: the session registry
(`~/.claude/sessions/<pid>.json`, the same record the name comes from) for rc,
the session transcript for goal and loop. The transcript is read incrementally — only the bytes appended since the
previous refresh, the position cached in
`~/.claude/.statusline-cpu/<session>.scan.json` — so the cost stays at a
fraction of a millisecond however long the session gets (a 33 MB transcript met
for the first time takes ~20 ms, once). A lamp whose source is missing (an older
Claude Code without the registry, say) is not drawn rather than shown as off.

These files are not a documented interface, so the lamps are a best-effort
reading of them: a loop you cancel by hand keeps counting down until its
wakeup time, and a fixed-interval loop is assumed alive for as long as the
process that created it runs.

### Glyphs: emoji or plain ASCII (garbled / shifting text)

On an old Ubuntu (18.04 and earlier: glibc with Unicode 10 tables) a terminal,
or a tmux/screen/mosh layer in front of it, doesn't know the width of newer
emoji such as 🟢 (Unicode 12, 2019). Claude Code counts it as 2 columns, that
layer as 1, so everything after it sits one column off — and because only the
digits that changed get repainted each second, old digits stay behind: `11%`
turns into `114`, `(13.6%)` into `(13648)`.

The default glyph mode, `auto`, switches to plain ASCII where that is known to
happen: a non-UTF-8 locale, `TERM=linux`/`dumb`, the legacy Windows console, or
a Linux box whose libc `wcwidth()` doesn't report these emoji as 2 columns while
a local terminal or tmux/screen/mosh on that box re-measures the line. It can't
see a terminal program at the far end of an SSH connection, so if the line still
garbles, force it by appending `--ascii` to the command in `settings.json` (or
set `STATUSLINE_GLYPHS=ascii`); `--unicode` forces the emoji set.

```json
"statusLine": { "type": "command", "command": "$HOME/.claude/statusline-rs --ascii", "refreshInterval": 1 }
```

Windows: `"command": "\"C:/Users/you/.claude/statusline-rs.exe\" --ascii"`.

| unicode | ASCII |
|---|---|
| `🟢 █░░░░░░░░░` context gauge (🟢 ⚡ 🔥 🚨 by fill) | `[#.........]`, same colors; `!!` only in the alarm state |
| `⚡max` effort | `eff max` |
| `⏳3d 14h` reset countdown | `~3d 14h` |
| `🏠 host` / `🌐 host` | `@host` / `ssh:host` |
| `💬 name`, cut with `…` | `name`, cut with `..` |
| `GOAL` / `LOOP` / `RC` color blocks when on, `goal` / `loop` / `rc` off | `[GOAL]` / `[LOOP]` / `[RC]` when on (bracketed capitals on the same color blocks), lower case off |
| `·` within a sector | `,` |

```
Fable 5.1, eff max, think on | [#.........] 136.8K/1M ( 13.6%) | 5h  11% ~0h 42m | 7d  33% used, 15% under pace (23h31m), ~3d 14h | 23h 13m, $539.75
CPU  16%, RAM  54%, VM  29%, ssh:ip-172-31-16-160 | accounts | [GOAL] all tests pass and CI is green, [LOOP] ~12m, rc | accounts-k3 | v26.12.07
```

**Every value that changes between refreshes has a fixed width**, in both
modes: percentages are right-aligned to three digits (`  4%`, ` 14%`, `100%`),
token counts to six characters (` 12.3K`, `136.8K`, ` 1.02M`), spans to six
(`0h 42m`, `3d 14h`, `( 8h24m)`), elapsed time and cost to seven (` 0h 42m`,
`  $5.37`). A number growing a digit no longer pushes the rest of the line
along, and a cell-diffing layer repaints only the digits that changed.

### Narrow terminals

Claude Code passes the terminal size in `COLUMNS`, and each line is fitted to it
(2 columns are left for Claude Code's own framing) by shedding pieces in a fixed
order until it fits. Line 1: the pace time in parentheses, cost, elapsed,
`think`, the pace words, effort, the 5h countdown, the gauge, the 7d countdown,
then the token count (its percentage stays). Line 2: the unlit lamps (together),
the goal's condition, version, VM, the loop detail, the update marker, RAM, GPU,
the session name, dir, host, CPU, and only then a lit lamp. Nothing wraps, and the budget numbers and lit lamps are the last to go. `--width N` (or
`STATUSLINE_WIDTH`) overrides the detected width; `--width 0` never shortens.
In a 120-column window the lines above become:

```
Fable 5.1 · ⚡max | 🟢 █░░░░░░░░░ 136.8K/1M ( 13.7%) | 5h  11% ⏳0h 41m | 7d  33% used · 16% under pace · ⏳3d 13h
CPU  23% · GPU  31% · RAM  78% · VM  77% · 🏠 my-mac | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

---

## 2. claude-notify

### When it makes a sound

| Event | Hook | Behaviour |
|-------|------|-----------|
| **Task completed** | `Stop` | plays only if the task took **≥ 60 s** (short tasks stay silent) |
| **Waiting for your answer** | `PreToolUse` / `AskUserQuestion` | plays **immediately** |
| **Waiting for a permission** | `Notification` / `permission_prompt` | plays **immediately** (never fires under `bypassPermissions`) |
| (prompt submitted) | `UserPromptSubmit` | records the start time for the 60 s threshold |

To also be chimed after a minute of idling at the prompt, widen the
`Notification` matcher in `settings.json` to `permission_prompt|idle_prompt`.

### Configure — `~/.claude/.claude-notify.json`

No recompile, no hook edits — just change this file:

```json
{
  "vol": 2.0,
  "completed": "claude",
  "question": "claude",
  "remote": ""
}
```

- **`vol`** — linear volume. The embedded voice peaks at ~56 % full-scale, so
  ~`1.8` is the loudest clean value; higher gets louder with mild clipping.
  Default `2.0`.
- **`completed` / `question`** — the sound for each event: the built-in
  `claude`, or an **absolute path to your own 16-bit PCM `.wav`**. You can set
  them differently. On Windows write the path the way JSON requires, with
  forward slashes or doubled backslashes: `C:/Users/you/ding.wav` or
  `C:\\Users\\you\\ding.wav`.
- **`remote`** — where to play (see below). `""` = play on this machine. The
  installer sets this automatically (`""` on a speaker machine, `127.0.0.1:47291`
  on a headless/SSH box); change it here to override.

### CLI

```
claude-notify mark                                   # record task start
claude-notify play --event completed --threshold 60  # play if >=60s since mark
claude-notify play --event question                  # play now
claude-notify play --sound /path/to.wav --vol 1.5    # explicit overrides
claude-notify listen [--port 47291]                  # local playback daemon (see SSH)
claude-notify install-daemon [--port 47291]          # keep the daemon running
claude-notify --version
```

Typed at a terminal, `play` doesn't wait for stdin (a hook always pipes its JSON
payload in), so `claude-notify play` is the quickest way to hear the current
config.

---

## Using it over SSH (e.g. an EC2 box)

If you **SSH into a server and run Claude Code there**, the hooks fire on the
server — which is headless and has no speakers, and SSH doesn't forward audio.
So the sound has to be sent back to your local machine. Two options, and they
combine:

### The signal rides your existing SSH connection (no firewall changes)

`claude-notify` on the server can hand the play request to a small **daemon on
your local machine** through an **SSH `RemoteForward` tunnel**. That tunnel
travels *inside* the SSH connection you already have — only port 22 crosses the
network, both ends are `127.0.0.1`, so **no security-group / firewall / NAT
changes are needed**. If the tunnel or daemon isn't reachable, it falls back to
a **terminal bell / desktop-notification** over the TTY, which works whenever you
have an SSH session at all.

### Setup

**1. On your local machine (with speakers)** — run the daemon and keep it up.
**The installer already does this for you** on a speaker machine; run it by hand
only if you skipped that or want to re-arm it:

```sh
claude-notify install-daemon          # macOS launchd / Linux systemd --user
# or just run it in a terminal:  claude-notify listen --port 47291
```

**2. In your `~/.ssh/config`** — tunnel the port back to your machine for that host:

```
Host my-ec2
  HostName 1.2.3.4
  User ubuntu
  RemoteForward 47291 127.0.0.1:47291
```

**3. On the server** — install claude-code-addons there too. Because you install
it inside an SSH session, the installer **auto-sets** `remote` to
`127.0.0.1:47291` in its `~/.claude/.claude-notify.json` (no local daemon is
started on the headless box). If you ever need to set it by hand:

```json
{ "vol": 2.0, "completed": "claude", "question": "claude", "remote": "127.0.0.1:47291" }
```

Then **reconnect the SSH session** so the `RemoteForward` tunnel is active for it.

Now when a long task finishes on the server, your **local machine plays its own
`completed` sound**, and a question or permission prompt plays its `question`
sound. The request carries only the event name; the daemon looks the sound up in
the *local* machine's `.claude-notify.json`, so a remote box can never name a
file on your machine. If the daemon is down or forwarding is disabled, you still
get a terminal bell.

**Bell only** (no daemon, zero setup): set `"remote": "bell"` on the server —
it just rings your terminal / posts a desktop notification via the TTY.

**Prerequisites** (not firewalls): the server's `sshd` must allow TCP forwarding
(`AllowTcpForwarding yes`, the default), and the daemon must be running on your
local machine (`install-daemon` keeps it up across reboots/logins).

---

## Platform support

| | Status line | claude-notify playback | daemon auto-start |
|---|---|---|---|
| **macOS** | `mach`/`sysctl` | AudioToolbox AudioQueue | launchd |
| **Linux / Ubuntu** | `/proc` | ALSA (`libasound`, via `dlopen`) | systemd `--user` |
| **Windows** | `kernel32` | winmm `waveOut` | manual (Startup shortcut) |

The status line and `claude-notify` are developed and end-to-end tested on
macOS; the Windows and Linux code paths compile and follow each OS's native
audio API but are less battle-tested — please report issues. On a headless Linux
server without ALSA, local playback is a silent no-op (that's the SSH-remote case
above — use the tunnel/bell).

**Windows notes.** Claude Code on Windows runs the status line and hooks through
Git Bash, so `settings.json` must hold quoted forward-slash paths (the installer
writes them that way and checks them — see [Example config](#example-config)).
If the status line never appears after a hand edit, that path form is the first
thing to check. `install-daemon` only prints instructions on Windows: to receive
chimes from SSH boxes, put a shortcut to `claude-notify.exe listen --port 47291`
in `shell:startup`.

---

## Uninstall

Remove the `statusLine` block and the four `claude-notify` hooks
(`UserPromptSubmit`, `Stop`, `PreToolUse`, `Notification`) from
`~/.claude/settings.json` (or restore `settings.json.bak`), then:

```sh
rm -f ~/.claude/claude-notify ~/.claude/claude-notify.rs ~/.claude/claude.wav \
      ~/.claude/statusline-rs ~/.claude/statusline.rs ~/.claude/.claude-notify.json \
      ~/.claude/.statusline-cpu.json
rm -rf ~/.claude/.claude-notify ~/.claude/.statusline-cpu
# if you installed the daemon:
launchctl unload ~/Library/LaunchAgents/com.kinggunil.claude-notify.plist \
  && rm -f ~/Library/LaunchAgents/com.kinggunil.claude-notify.plist          # macOS
systemctl --user disable --now claude-notify.service \
  && rm -f ~/.config/systemd/user/claude-notify.service                       # Linux
```

Windows (PowerShell):

```powershell
Remove-Item -Force -ErrorAction SilentlyContinue ~\.claude\claude-notify.exe, ~\.claude\claude-notify.rs,
  ~\.claude\claude.wav, ~\.claude\statusline-rs.exe, ~\.claude\statusline.rs,
  ~\.claude\.claude-notify.json, ~\.claude\.statusline-cpu.json
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue ~\.claude\.claude-notify, ~\.claude\.statusline-cpu
```

## License

MIT — see [LICENSE](LICENSE). The bundled `claude.wav` is macOS text-to-speech
output, included as a convenience for personal use and not covered by that
grant; point `completed` / `question` at your own `.wav` if that matters to you.

## Notes

- Only `~/.claude/settings.json` (statusLine + hooks) has to exist on each
  machine; the installer handles it. Everything else is machine-local.
- Bump `VERSION` in each `.rs` on changes so the status line's on-screen tag
  reveals which machines are stale.
