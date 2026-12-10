# claude-code-addons

[English](README.md) · **한국어**

[Claude Code](https://claude.com/claude-code)용 의존성 없는 **Rust** 도구 2종. 명령 한 줄로 함께 설치됩니다.

1. **상태줄(status line)** — CPU/GPU/RAM/VM + 비용 + 주간 사용량 페이스를 보여주는 2줄 표시줄.
2. **claude-notify** — **긴 작업이 끝나거나** Claude가 **답변을 기다릴 때** 소리를 냅니다. 기본은 *"claude"* 라고 음성으로 말합니다. **SSH 원격에서도** 동작합니다(원격 서버가 아니라 내 로컬 머신에서 소리가 남).

둘 다 단일 정적 바이너리라 인터프리터·런타임 의존성이 없고, `claude-notify`는 재생 시 `afplay`/`paplay`/PowerShell 같은 서브프로세스도, 외부 사운드 파일도 필요 없습니다(음성이 컴파일 시 바이너리에 내장됨).

---

## 설치

### macOS / Linux

```sh
curl -sSfL https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.sh | sh
```

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/kinggunil/claude-code-addons/main/install.ps1 | iex
```

그다음 **Claude Code를 재시작**(또는 새 세션 시작)하세요.

설치 스크립트는 소스 + 내장 음성을 내려받고, `rustc`가 없으면 rustup으로 Rust 툴체인을 설치(macOS/Linux; Windows는 Rust를 먼저 직접 설치)한 뒤 두 바이너리를 `~/.claude`에 컴파일하고, 기본 설정 `~/.claude/.claude-notify.json`을 작성하고, `~/.claude/settings.json`에 `statusLine` 블록과 `claude-notify` 훅 4개를 추가합니다. 기존 설정은 보존되며, 파일은 실제로 바뀔 때만 다시 쓰고 그때만 `settings.json.bak`으로 백업하므로 재실행해도 중복되지 않고(idempotent), 백업이 이미 패치된 파일의 복사본으로 바뀌는 일도 없습니다. Windows에서는 마지막에 각 명령을 Claude Code와 똑같이 Git Bash로 실행해 보므로, 경로가 잘못됐다면 상태줄이 조용히 안 보이는 대신 설치 출력에 빨간 줄로 바로 드러납니다.

**소리 전송 대상도 자동으로 설정합니다.** 설치 스크립트가 이 머신이 스피커 있는 기계인지 헤드리스/SSH 박스인지 감지해서 맞게 세팅하므로, 같은 한 줄 명령이 양쪽에서 알아서 올바르게 동작합니다:

- **스피커 있는 기계**(로컬 macOS/데스크톱, 또는 SSH 세션이 아닐 때) → `remote: ""`(로컬 재생)로 쓰고, **재생 데몬을 자동 실행**(`install-daemon`)해서 원격 박스들의 알림을 받을 준비를 합니다.
- **헤드리스/SSH 박스**(SSH 세션 안에서 설치했거나, 사운드카드 없는 Linux) → `remote: "127.0.0.1:47291"`로 써서, 알림을 SSH 터널로 스피커 있는 기계의 데몬에 전달합니다. 이 경우 로컬 데몬은 띄우지 않습니다.

기존 `.claude-notify.json`은 절대 덮어쓰지 않습니다. SSH 상황에서 수동으로 남는 건 로컬 `~/.ssh/config`의 `RemoteForward` 한 줄과 **SSH 세션 재접속**(실행 중인 세션엔 터널을 소급 적용할 수 없음)뿐입니다 — [SSH로 원격 작업할 때](#ssh로-원격-작업할-때-예-ec2) 참고.

**요구 사항:** `curl`과 Rust 컴파일용 C 링커 — `cc`/`clang`/`gcc`(macOS는 Xcode Command Line Tools: `xcode-select --install`, Linux는 `build-essential` 또는 `gcc`). Windows는 [Rust](https://rustup.rs) + 링커(VS Build Tools의 "C++를 사용한 데스크톱 개발")와 [Git for Windows](https://git-scm.com/downloads/win)(Claude Code 자체가 필요로 하며, 설치기는 그 Git Bash로 마지막 점검을 합니다). Windows PowerShell 5.1과 PowerShell 7 모두 되고, Python은 필요 없습니다.

### 설정 예시

[`settings.example.json`](settings.example.json)은 동작하는 `~/.claude/settings.json`
참고 예시이며, 두 그룹으로 나눠 표시해 뒀습니다:

- **(A) 애드온에 필요한 부분** — `statusLine` 블록과 `claude-notify` 훅 4개. 설치
  스크립트는 **이것만** 기존 설정에 병합합니다(직접 넣을 필요 없음).
- **(B) 작성자 개인 취향** (`model`, `effortLevel`, `enabledPlugins`,
  `permissions.defaultMode`) — 설치기가 건드리지 않으니 **원하는 것만 골라 복사**하세요.
  `"defaultMode": "bypassPermissions"`와 `"skipDangerousModePermissionPrompt": true`는
  **Claude Code의 권한 확인 프롬프트를 꺼 버리므로** 복사 전에 이해하고 쓰세요.

**경로는 OS마다 다릅니다.** 예시는 macOS/Linux 형태(`$HOME/.claude/statusline-rs`,
확장자 없음)입니다. Windows에서는 설치기가 **따옴표로 감싼 슬래시(`/`) 절대경로**로
씁니다(예: `"C:/Users/you/.claude/statusline-rs.exe"`). 이 형태가 중요합니다:
Windows의 Claude Code는 상태줄과 훅 명령을 Git Bash로 실행하는데, bash는 따옴표
밖의 역슬래시를 지워 버려서 `C:\Users\you\.claude\statusline-rs.exe`가
`C:Usersyou.claudestatusline-rs.exe`("command not found")가 되고, 상태줄은 아무 에러
없이 그냥 안 보입니다. Windows에서 `settings.json`을 손으로 고칠 때는 슬래시를 쓰거나
경로를 따옴표로 감싸세요. 어느 쪽이든 설치기가 그 머신에 맞는 경로를 알아서 채워 주며,
이 예시는 수동 설치용 참고일 뿐입니다. (파일 안의 `_` 로 시작하는 키는 주석이며,
Claude Code는 모르는 키를 무시합니다.)

---

## 1. 상태줄(status line)

프롬프트 아래 2줄 — 위는 **Claude 사용량**, 아래는 **지금 어디서, 어떤 세션인지**:

```
Opus 4.8 (1M) · ⚡xhigh · think on | 🟢 █░░░░░░░░░ 126.5K/1M ( 12.7%) | 5h   9% ⏳3h 54m | 7d  23% used ·  5% over pace ( 8h24m) · ⏳5d 17h | 4h 31m · $2.74
CPU  10% · GPU  12% · RAM  56% · VM  62% · 🏠 my-mac | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

`/goal`이 걸려 있고, `/loop`이 다음 깨어남을 기다리고, Remote Control이 연결돼 있으면 램프 셋이 켜집니다 — 흐린 단어가 색이 꽉 찬 블록(밝은 청녹색·어두운 청록색·파란색)으로 바뀝니다(아래에서 `GOAL` 양옆에 한 칸씩 더 있는 빈칸은 블록의 여백):

```
CPU  10% · GPU  12% · RAM  56% · VM  62% · 🏠 my-mac | mydir |  GOAL  all tests pass and CI is green ·  LOOP  ⏳12m ·  RC  | 💬 mydir-k3 | v26.12.07
```

SSH 세션에서는 호스트 세그먼트가 주황색 🌐로 바뀌어, 아랫줄 전체가 "이 세션이 실제로 도는 박스"처럼 읽힙니다:

```
CPU  10% · RAM  56% · VM   0% · 🌐 ip-10-0-1-23 | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

- **1줄 — Claude 사용량**: 모델, effort, thinking 토글, 컨텍스트 게이지, 그다음 Claude.ai 사용량 한도(Pro/Max) — 각 창은 `사용%` 와 `⏳` 뒤의 리셋 카운트다운으로 표시. 7일 창은 여기에 **주간 페이스**를 쉬운 말로 덧붙입니다: `N% over pace`(균등 리셋 기준선보다 빠르게 소비) 또는 `N% under pace`(여유), 여유량에 따라 색이 바뀌고 그 차이를 시간으로도 함께 표기. 이어서 경과 시간과 비용. 페이스의 기준은 Claude Code가 보내 주는 7일 창의 `resets_at`입니다. 사용량 한도 데이터가 없을 때(API 키 세션)는 토요일 04:00 KST에 리셋된다고 가정하는데 이는 작성자 플랜 기준이며, `STATUSLINE_WEEK_ANCHOR`에 내 리셋 시각 중 하나를 unix 초로 넣으면 바뀝니다.
- **2줄 — 어디서 / 어떤 세션**: CPU/GPU/RAM/VM을 맨 앞에(실시간으로 변하는 유일한 값이라 왼쪽 첫 자리에 배치), 그다음 머신 **호스트**(🏠 시안=로컬, 🌐 주황=SSH 원격 — 호스트명은 상태줄이 실행되는 머신에서 오므로 SSH에선 원격 서버 이름을 표시)와 작업 디렉터리, 이어서 **goal · loop · rc 램프**(아래 참고), **세션 이름**(같은 머신의 다른 Claude Code 세션이 이 세션을 부르는 이름 — `/list-agents`에 뜨는 주소), 맨 오른쪽에 `vYY.MM.DD` 빌드 태그(저장소 버전과 비교해 오래된 머신 파악. 저장소에 더 새 버전이 있으면 파란 `↑YY.MM.DD`가 붙음 — 아래 참고). 램프를 이름 앞에 둬서 이름 길이에 따라 램프 위치가 흔들리지 않게 했습니다.

모든 수치는 직접 시스템콜로 수집합니다(macOS `mach`/`sysctl`, Linux `/proc`, Windows `kernel32`) — 서브프로세스 없이(macOS의 GPU와 6시간마다의 업데이트 확인만 예외) 갱신당 ~2–5ms. CPU 카운터 캐시는 세션별 파일(`~/.claude/.statusline-cpu/<세션>.json`)이라, Claude Code 세션을 여러 개 띄워도 서로의 측정 간격을 흐트러뜨리거나 느려지게 하지 않습니다.

**GPU** — `GPU nn%`는 가장 바쁜 GPU의 사용률이며, 설치할 것 없이 각 플랫폼이 내놓는 곳에서 읽습니다:

| 환경 | 읽는 곳 |
|---|---|
| Windows, NVIDIA | `nvml.dll` (드라이버에 포함) |
| Windows, AMD·Intel·그 외 | 작업 관리자 GPU 그래프가 쓰는 "GPU Engine" 성능 카운터(PDH) 중, 하드웨어 어댑터(DXGI로 소프트웨어 렌더러와 구분)의 가장 바쁜 엔진. 읽는 데 약 0.3초라서 5초마다 갱신 |
| Linux, AMD | `/sys/class/drm/card*/device/gpu_busy_percent` (amdgpu) |
| Linux, NVIDIA | `libnvidia-ml.so.1` (드라이버에 포함)을 실행 중에 불러옴. WSL2의 사본도 찾음. 3초마다 갱신 |
| macOS | `ioreg`의 `IOAccelerator` "Device Utilization %" — 유일한 서브프로세스이며 3초마다 갱신 |

읽을 수 있는 게 없으면(GPU 없는 서버·가상머신·EC2 — 소프트웨어 렌더러만 있는 Windows 포함 —, 컨테이너, 드라이버 없음, Linux의 Intel 내장 그래픽) 그 칸은 그냥 그려지지 않습니다. NVML을 읽는 데는 갱신마다 시간이 조금 듭니다(RTX 카드가 있는 Windows 데스크톱에서 약 30ms). Linux에서 절전 중인 NVIDIA GPU(노트북 dGPU)는 건드리지 않으므로 폴링이 GPU를 깨우지 않습니다. 이때 0%로 표시하며, 읽을 방법이 없는 Intel 내장 그래픽이 함께 있으면 그 칸을 아예 그리지 않습니다. `STATUSLINE_GPU=off`로 끄고, Windows에서 `STATUSLINE_GPU=pdh`는 성능 카운터만 써서 드라이버를 건드리지 않으므로 노트북의 절전 중인 NVIDIA GPU가 계속 잠들어 있습니다.

**업데이트 알림** — 저장소 `main`의 `VERSION`이 지금 쓰는 빌드보다 새로우면 버전 태그 뒤에 파란 `↑26.12.12`(ASCII 모드는 `^26.12.12`)가 붙고, 다시 설치하는 즉시 사라집니다. 갱신 자체는 인터넷에 나가지 않습니다. 최대 6시간에 한 번, 자기 자신을 백그라운드로 하나 띄워(`statusline-rs --update-check`, 기다리지 않고 파이프도 물려주지 않음) `curl`로 `raw.githubusercontent.com`의 `statusline.rs` 앞 16KB만 한 번 받아 거기 적힌 버전을 `~/.claude/.statusline-update.json`에 기록합니다. 오프라인이거나, 프록시가 막거나, `curl`이 없으면(Windows 10 1803 이상·macOS·대부분의 Linux에는 있음) 표시가 그냥 안 나옵니다. `STATUSLINE_UPDATE_CHECK=off`로 끄면 요청도 표시도 없습니다. `STATUSLINE_UPDATE_URL`(http/https)로 포크의 `statusline.rs`를 가리킬 수 있습니다. 알려 주기만 하고 무언가를 내려받거나 설치하지는 않습니다 — 업데이트는 직접 설치 명령을 실행하세요.

컨텍스트 토큰 수는 Claude Code가 보내는 페이로드에서 가져옵니다: `total_input_tokens`, 그다음 `current_usage`, 그다음 `used_percentage` 순이며, 각 값은 창 크기 안에 들 때만 받아들이므로 한 필드가 엉뚱한 값이어도 게이지가 사라지는 대신 다음 후보로 넘어갑니다. transcript 파일은 셋 다 쓸 수 없을 때만 읽습니다.

호스트는 셸의 조상 프로세스에 `sshd`/`mosh-server`/SSM 세션이 있거나 그 머신이 EC2 인스턴스(DMI 제조사 또는 기본 호스트명 `ip-A-B-C-D`)이면 🌐로 표시됩니다. tmux 서버나 서비스 매니저가 `SSH_*` 변수를 떨어뜨려도 원격 박스가 로컬처럼 보이지 않습니다.

### 세션 이름과 goal / loop / rc 램프

2줄의 이름(`💬 mydir-k3`)은 같은 머신의 다른 Claude Code 세션이 이 세션을 부를 때 쓰는 주소입니다. `/list-agents`가 이 이름으로 세션을 보여 주고, Claude에게 메시지를 보내 달라고 하면 이 이름으로 보냅니다. 세션을 두 개 띄웠다면 다른 쪽 상태줄에서 이름을 읽고 "`mydir-k3`한테 ~ 전달해줘"라고 하면 됩니다. 세션이 시작될 때 Claude Code가 자동으로 짓고, **`/rename <이름>`**으로 직접 정하면 그 이름으로 바뀌며 굵게 표시됩니다. 상태줄 페이로드에는 없어서(페이로드의 `session_name`은 `claude --resume` 목록에 뜨는 세션 *제목*이며, 여기엔 표시하지 않음) 세션 레지스트리에서 읽습니다. 32칸이 넘는 이름은 잘리고, 좁은 터미널에서는 줄여 보이지 않고 통째로 뺍니다.

`goal` · `loop` · `rc`는 램프입니다. 켜짐과 꺼짐은 색조만이 아니라 모양이 다르므로, 곁눈으로도 보이고 색 없는 스크린샷에서도 구분됩니다:

- **꺼짐** — 흐린 회색 소문자 단어만: `goal`
- **켜짐** — 램프 색으로 꽉 채운 블록 안에 굵은 검정 대문자(양옆 한 칸 여백): 밝은 청녹색 `GOAL`, 어두운 청록색 `LOOP`, 파란색 `RC`. 램프의 세부 내용은 블록 뒤에 보통 배경으로 이어집니다.

| 램프 | 꺼짐 | 켜짐 | 의미 |
|---|---|---|---|
| goal | `goal` | `GOAL` `every test in the suite passes…` | `/goal`을 수행 중 — 뒤에 그 조건. 해제·달성·포기되면 꺼짐 |
| loop | `loop` | `LOOP` `⏳12m` | 자율 간격 `/loop`이 대기 중, 다음 깨어남까지 12분 |
| | | `LOOP` `running` | 깨어나서 이번 회차를 수행 중 |
| | | `LOOP` `5m` | 고정 간격 `/loop 5m …`(반복 예약 작업)이 걸려 있음. `+N`은 그 밖의 루프 수 |
| rc | `rc` | `RC` | Remote Control(`/remote-control`, `--remote-control`)이 연결됨 |

예를 들어 `goal ·  LOOP  ⏳12m +1 · rc`는 goal 없음, loop 둘이 걸려 있음(하나는 12분 뒤 깨어남), Remote Control 미연결이라는 뜻입니다.

이 셋은 Claude Code가 상태줄에 넘겨주는 페이로드에 없어서, Claude Code가 디스크에 남기는 기록에서 읽습니다: rc는 세션 레지스트리(`~/.claude/sessions/<pid>.json`, 이름을 읽는 바로 그 기록), goal과 loop는 세션 transcript. transcript는 증분으로 읽습니다 — 직전 갱신 이후 덧붙은 바이트만 읽고 위치를 `~/.claude/.statusline-cpu/<세션>.scan.json`에 저장하므로, 세션이 아무리 길어져도 갱신당 1ms 미만입니다(33MB transcript를 처음 만났을 때 한 번만 ~20ms). 읽을 원본이 아예 없는 램프(레지스트리가 없는 옛 Claude Code 등)는 꺼짐으로 표시하지 않고 그리지 않습니다.

이 파일들은 공식 인터페이스가 아니므로 램프는 최선의 추정입니다: 손으로 취소한 loop는 예정된 깨어남 시각까지 카운트다운이 남고, 고정 간격 loop는 그것을 만든 프로세스가 살아 있는 동안 걸려 있는 것으로 봅니다.

### 글자가 밀리거나 깨질 때 — 이모지 대신 ASCII

오래된 Ubuntu(18.04 이전: glibc가 유니코드 10 표를 씀)의 터미널이나 그 앞단의 tmux/screen/mosh는 🟢(유니코드 12, 2019) 같은 새 이모지의 폭을 모릅니다. Claude Code는 2칸으로 세는데 그 계층은 1칸으로 세니 그 뒤의 글자가 전부 한 칸씩 어긋나고, 매초 바뀐 숫자만 다시 그리기 때문에 옛 숫자가 남습니다. `11%`가 `114`로, `(13.6%)`가 `(13648)`로 보이는 현상이 그것입니다.

기본 글자 모드 `auto`는 이런 환경이 확인되면 ASCII로 바꿉니다: 로케일이 UTF-8이 아니거나, `TERM`이 `linux`/`dumb`이거나, Windows의 구식 콘솔이거나, Linux 박스의 libc `wcwidth()`가 이 이모지들을 2칸으로 답하지 않는데 그 박스의 로컬 터미널이나 tmux/screen/mosh가 줄을 다시 재는 경우. SSH 건너편의 터미널 프로그램은 볼 수 없으므로, 그래도 깨지면 `settings.json`의 명령 뒤에 `--ascii`를 붙여 강제하세요(또는 환경 변수 `STATUSLINE_GLYPHS=ascii`). 반대는 `--unicode`.

```json
"statusLine": { "type": "command", "command": "$HOME/.claude/statusline-rs --ascii", "refreshInterval": 1 }
```

Windows: `"command": "\"C:/Users/you/.claude/statusline-rs.exe\" --ascii"`.

| 유니코드 | ASCII |
|---|---|
| `🟢 █░░░░░░░░░` 컨텍스트 게이지(🟢 ⚡ 🔥 🚨는 사용률별) | `[#.........]`, 색은 동일. 경보 상태에서만 `!!` |
| `⚡max` effort | `eff max` |
| `⏳3d 14h` 리셋 카운트다운 | `~3d 14h` |
| `🏠 host` / `🌐 host` | `@host` / `ssh:host` |
| `💬 이름`, 잘림 표시 `…` | `이름`, 잘림 표시 `..` |
| 켜지면 색 블록 `GOAL` / `LOOP` / `RC`, 꺼지면 `goal` / `loop` / `rc` | 켜지면 `[GOAL]` / `[LOOP]` / `[RC]`(같은 색 블록 위에 대괄호 대문자), 꺼지면 소문자 |
| 구간 안 구분자 `·` | `,` |

```
Fable 5.1, eff max, think on | [#.........] 136.8K/1M ( 13.6%) | 5h  11% ~0h 42m | 7d  33% used, 15% under pace (23h31m), ~3d 14h | 23h 13m, $539.75
CPU  16%, RAM  54%, VM  29%, ssh:ip-172-31-16-160 | accounts | [GOAL] all tests pass and CI is green, [LOOP] ~12m, rc | accounts-k3 | v26.12.07
```

**갱신마다 바뀌는 값은 모두 고정 폭입니다**(두 모드 공통): 퍼센트는 세 자리 오른쪽 정렬(`  4%`, ` 14%`, `100%`), 토큰 수는 6자(` 12.3K`, `136.8K`, ` 1.02M`), 시간은 6자(`0h 42m`, `3d 14h`, `( 8h24m)`), 경과 시간과 비용은 7자(` 0h 42m`, `  $5.37`). 숫자가 자릿수를 넘어도 뒤가 밀리지 않고, 셀 단위로 다시 그리는 계층은 바뀐 숫자만 고칩니다.

### 좁은 터미널

Claude Code는 터미널 크기를 `COLUMNS`로 넘겨주며, 각 줄은 거기에 맞춰집니다(Claude Code 자체 여백용으로 2칸을 남깁니다). 맞을 때까지 정해진 순서로 조각을 뺍니다. 1줄: 페이스의 괄호 시간, 비용, 경과 시간, `think`, 페이스 문구, effort, 5h 카운트다운, 게이지, 7d 카운트다운, 마지막으로 토큰 수(퍼센트는 남음). 2줄: 꺼진 램프(셋이 함께), goal 조건, 버전, VM, loop 세부, 업데이트 표시, RAM, GPU, 세션 이름, 디렉터리, 호스트, CPU, 그리고 맨 마지막에야 켜진 램프. 줄이 꺾이는 일이 없고, 사용량 숫자와 켜진 램프가 가장 늦게 빠집니다. `--width N`(또는 `STATUSLINE_WIDTH`)으로 감지된 폭을 덮어쓸 수 있고, `--width 0`이면 줄이지 않습니다. 120칸 창에서는 위의 줄이 이렇게 됩니다:

```
Fable 5.1 · ⚡max | 🟢 █░░░░░░░░░ 136.8K/1M ( 13.7%) | 5h  11% ⏳0h 41m | 7d  33% used · 16% under pace · ⏳3d 13h
CPU  23% · GPU  31% · RAM  78% · VM  77% · 🏠 my-mac | mydir | goal · loop · rc | 💬 mydir-k3 | v26.12.07
```

---

## 2. claude-notify

### 언제 소리가 나나

| 이벤트 | 훅 | 동작 |
|-------|------|-----------|
| **작업 완료** | `Stop` | 작업이 **60초 이상** 걸렸을 때만 재생(짧은 작업은 무음) |
| **답변 대기** | `PreToolUse` / `AskUserQuestion` | **즉시** 재생 |
| **권한 확인 대기** | `Notification` / `permission_prompt` | **즉시** 재생(`bypassPermissions` 모드에서는 발생하지 않음) |
| (프롬프트 제출) | `UserPromptSubmit` | 60초 기준을 위해 시작 시각 기록 |

프롬프트에서 1분쯤 멈춰 있을 때도 알림을 받으려면 `settings.json`의 `Notification` matcher를 `permission_prompt|idle_prompt`로 넓히세요.

### 설정 — `~/.claude/.claude-notify.json`

재컴파일도, 훅 수정도 필요 없습니다. 이 파일만 바꾸세요:

```json
{
  "vol": 2.0,
  "completed": "claude",
  "question": "claude",
  "remote": ""
}
```

- **`vol`** — 선형 볼륨. 내장 음성 피크가 약 56% FS라 ~`1.8`이 클리핑 없는 최대치이고, 그보다 크면 약간의 클리핑과 함께 더 커집니다. 기본 `2.0`.
- **`completed` / `question`** — 각 이벤트의 소리: 내장 `claude`, 또는 **직접 만든 16-bit PCM `.wav`의 절대 경로**. 둘을 다르게 지정할 수 있습니다. Windows에서는 JSON 규칙대로 슬래시 또는 역슬래시 두 개로 쓰세요: `C:/Users/you/ding.wav` 또는 `C:\\Users\\you\\ding.wav`.
- **`remote`** — 어디서 재생할지(아래 참고). `""`면 이 머신에서 재생. 설치 스크립트가 자동으로 정합니다(스피커 있는 기계면 `""`, 헤드리스/SSH 박스면 `127.0.0.1:47291`). 바꾸려면 여기서 수정.

### CLI

```
claude-notify mark                                   # 작업 시작 기록
claude-notify play --event completed --threshold 60  # 마크 후 60초 이상이면 재생
claude-notify play --event question                  # 즉시 재생
claude-notify play --sound /path/to.wav --vol 1.5    # 명시적 오버라이드
claude-notify listen [--port 47291]                  # 로컬 재생 데몬(SSH 참고)
claude-notify install-daemon [--port 47291]          # 데몬 상시 실행 등록
claude-notify --version
```

터미널에서 직접 입력한 `play`는 stdin을 기다리지 않습니다(훅은 항상 JSON 페이로드를 파이프로 넘겨줍니다). 그래서 `claude-notify play` 한 줄이 현재 설정을 들어 보는 가장 빠른 방법입니다.

---

## SSH로 원격 작업할 때 (예: EC2)

**서버에 SSH로 접속해 그 안에서 Claude Code를 실행**하면 훅은 서버에서 발동합니다 — 서버는 헤드리스라 스피커가 없고, SSH는 오디오를 전달하지 않습니다. 그래서 소리를 **내 로컬 머신으로 되돌려** 보내야 합니다. 방법은 두 가지이고, 함께 쓸 수 있습니다.

### 신호는 기존 SSH 연결을 타고 갑니다 (방화벽 변경 불필요)

서버의 `claude-notify`가 재생 요청을 **로컬 머신의 작은 데몬**에게 **SSH `RemoteForward` 터널**로 넘깁니다. 이 터널은 이미 연결된 SSH 안으로 흐르므로 — 네트워크를 실제로 건너는 건 22번 포트뿐이고 양 끝이 `127.0.0.1`이라 — **security group·방화벽·NAT 변경이 전혀 필요 없습니다.** 터널이나 데몬에 닿지 못하면 **터미널 벨/데스크톱 알림**(TTY 출력)으로 폴백하며, 이건 SSH 세션만 있으면 언제나 동작합니다.

### 설정

**1. 로컬 머신(스피커 있는 쪽)** — 데몬을 상시 실행. **스피커 있는 기계라면 설치 스크립트가 이미 해줍니다.** 건너뛰었거나 다시 걸고 싶을 때만 수동 실행:

```sh
claude-notify install-daemon          # macOS launchd / Linux systemd --user
# 또는 터미널에서 직접:  claude-notify listen --port 47291
```

**2. `~/.ssh/config`** — 해당 호스트에 포트 역터널 추가:

```
Host my-ec2
  HostName 1.2.3.4
  User ubuntu
  RemoteForward 47291 127.0.0.1:47291
```

**3. 서버** — 서버에도 claude-code-addons를 설치합니다. SSH 세션 안에서 설치하므로 설치 스크립트가 서버의 `~/.claude/.claude-notify.json`에서 `remote`를 `127.0.0.1:47291`로 **자동 설정**합니다(헤드리스 박스에는 로컬 데몬을 띄우지 않음). 수동으로 지정해야 할 때:

```json
{ "vol": 2.0, "completed": "claude", "question": "claude", "remote": "127.0.0.1:47291" }
```

그다음 **SSH 세션을 재접속**해야 해당 세션에 `RemoteForward` 터널이 붙습니다.

이제 서버에서 긴 작업이 끝나면 **내 로컬 머신이 자기 `completed` 소리를 재생**하고, 질문이나 권한 확인이면 `question` 소리를 냅니다. 요청에는 이벤트 이름만 실려 가고 데몬은 그 이름을 *로컬* 머신의 `.claude-notify.json`에서 찾기 때문에, 원격 박스가 내 머신의 파일을 지정할 수는 없습니다. 데몬이 꺼져 있거나 포워딩이 막혀 있으면 터미널 벨이 대신 울립니다.

**벨만 쓰기**(데몬 없이, 무설정): 서버에서 `"remote": "bell"`로 설정하면 TTY로 터미널 벨/데스크톱 알림만 보냅니다.

**전제 조건**(방화벽이 아니라): 서버 `sshd`가 TCP 포워딩을 허용해야 하고(`AllowTcpForwarding yes`, 기본값), 로컬 머신에 데몬이 떠 있어야 합니다(`install-daemon`이 재부팅/로그인 후에도 유지).

---

## 플랫폼 지원

| | 상태줄 | claude-notify 재생 | 데몬 자동실행 |
|---|---|---|---|
| **macOS** | `mach`/`sysctl` | AudioToolbox AudioQueue | launchd |
| **Linux / Ubuntu** | `/proc` | ALSA(`libasound`, `dlopen`) | systemd `--user` |
| **Windows** | `kernel32` | winmm `waveOut` | 수동(시작프로그램 바로가기) |

상태줄과 `claude-notify`는 macOS에서 개발·엔드투엔드 테스트했습니다. Windows/Linux 경로는 각 OS의 네이티브 오디오 API를 따라 컴파일되지만 검증이 덜 되었습니다 — 문제가 있으면 알려주세요. ALSA가 없는 헤드리스 Linux 서버에서는 로컬 재생이 조용히 무시됩니다(그게 위의 SSH 원격 상황 — 터널/벨을 사용).

**Windows 참고.** Windows의 Claude Code는 상태줄과 훅을 Git Bash로 실행하므로
`settings.json`의 경로는 따옴표로 감싼 슬래시 형태여야 합니다(설치기가 그렇게 쓰고
점검까지 합니다 — [설정 예시](#설정-예시) 참고). 손으로 고친 뒤 상태줄이 안 보이면 이
경로 형태부터 확인하세요. `install-daemon`은 Windows에서 안내만 출력합니다: SSH 박스의
알림을 받으려면 `claude-notify.exe listen --port 47291` 바로가기를 `shell:startup`에
넣으세요.

---

## 제거

`~/.claude/settings.json`에서 `statusLine` 블록과 `claude-notify` 훅 4개(`UserPromptSubmit`, `Stop`, `PreToolUse`, `Notification`)를 지우고(또는 `settings.json.bak` 복원), 다음을 실행:

```sh
rm -f ~/.claude/claude-notify ~/.claude/claude-notify.rs ~/.claude/claude.wav \
      ~/.claude/statusline-rs ~/.claude/statusline.rs ~/.claude/.claude-notify.json \
      ~/.claude/.statusline-cpu.json
rm -rf ~/.claude/.claude-notify ~/.claude/.statusline-cpu
# 데몬을 설치했다면:
launchctl unload ~/Library/LaunchAgents/com.kinggunil.claude-notify.plist \
  && rm -f ~/Library/LaunchAgents/com.kinggunil.claude-notify.plist          # macOS
systemctl --user disable --now claude-notify.service \
  && rm -f ~/.config/systemd/user/claude-notify.service                       # Linux
```

Windows(PowerShell):

```powershell
Remove-Item -Force -ErrorAction SilentlyContinue ~\.claude\claude-notify.exe, ~\.claude\claude-notify.rs,
  ~\.claude\claude.wav, ~\.claude\statusline-rs.exe, ~\.claude\statusline.rs,
  ~\.claude\.claude-notify.json, ~\.claude\.statusline-cpu.json
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue ~\.claude\.claude-notify, ~\.claude\.statusline-cpu
```

## 라이선스

MIT — [LICENSE](LICENSE) 참고. 번들된 `claude.wav`는 macOS 텍스트-투-스피치 결과물로 개인용 편의를 위해 포함했으며 MIT 허가 범위에 들지 않습니다. 중요하다면 `completed` / `question`을 직접 만든 `.wav`로 지정하세요.

## 참고

- 각 머신에는 `~/.claude/settings.json`(statusLine + 훅)만 있으면 됩니다. 나머지는 모두 머신 로컬이며 설치 스크립트가 처리합니다.
- 변경 시 각 `.rs`의 `VERSION`을 올리면 상태줄의 화면 태그로 어떤 머신이 오래됐는지 알 수 있습니다.
