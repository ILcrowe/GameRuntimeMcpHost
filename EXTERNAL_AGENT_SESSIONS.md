# External Agent Session Adapters

[한국어](#한국어) · [English](#english)

## 한국어

GameRuntimeMcpHost 0.3부터 게임 런타임 RPC 전송 계층과 함께 **CLI 기반 외부 Agent 세션 어댑터**를 제공합니다.

```text
게임별 Prompt / JSON Schema / 권위 검증
                    ↓
GameRuntimeMcpHost Provider Session
├─ CodexPersistentSession
├─ GrokHeadlessSession
└─ GrokPersistentSession   # 0.4, Grok ACP
                    ↓
로그인된 Provider CLI
```

### 책임 경계

| 계층 | 책임 |
|---|---|
| 게임/대화 런타임 | 프롬프트 작성, JSON Schema 선택, 턴·권위·상태 변경 검증 |
| GameRuntimeMcpHost | Provider 프로세스 호출, 세션 ID 저장·복원, utility 대화 격리, 타임아웃·전송 진단 |
| Provider CLI | 실제 모델 호출과 Provider 고유 대화 저장소 |

StoryLLMMaster 같은 소비자는 시나리오·NPC·대화 규칙을 이 저장소에 넣지 않습니다. 이 저장소에는 재사용 가능한 Provider 연결 코드만 둡니다.

Provider CLI가 `.cmd`·`.bat` 파일이면 `cmd.exe`를 거쳐 실행합니다. 이때 인자는 `cmd.exe`가 명령으로 읽지 않고 그대로 넘기도록 감싸서 전달합니다. 줄바꿈이나 NUL이 든 인자는 안전하게 넘길 수 없어 `ValueError`로 거절합니다. 프롬프트는 Codex와 Grok 모두 표준 입력으로 보내므로 이 제한에 걸리지 않습니다.

### Codex

`CodexPersistentSession`은 `codex app-server --listen stdio://` 프로세스 하나와 primary thread 하나를 유지합니다. 진단·행동 해석 같은 utility 요청은 별도 thread를 사용합니다.

```python
from pathlib import Path
from game_runtime_codex_session import CodexPersistentSession

session = CodexPersistentSession(Path("state/codex"))
result = session.generate(
    prompt,
    output_schema=schema,
    model="gpt-5.6-sol",
    reasoning_effort="low",
)
```

같은 세션을 Rust로 옮긴 코드가 단일 실행 파일의 소스(`rust/src/provider/codex.rs`)에 있습니다. Codex에 보내는 요청과 오류 글은 위 Python 클래스와 같습니다. 실행 파일의 `agent` 실행 방식(`game-runtime-mcp-host agent`)이 이 코드로 게임이 맡긴 일을 Codex에 보냅니다. 다른 점은 하나입니다. 턴 도중 죽은 Codex가 인사 없이 다시 떠 있으면 Rust 쪽은 그 프로세스를 쓰지 않고 다시 띄워 인사한 뒤 저장된 대화를 잇습니다. Python 클래스는 그대로 있고, Python으로 세션을 직접 다루는 게임은 계속 쓸 수 있습니다.

### Grok Build

게임에서는 `GrokPersistentSession`(0.4, `game_runtime_grok_acp_session`)을 사용합니다. `grok agent ... stdio` ACP 자식 프로세스 하나를 유지하면서 저장 범위별 primary 대화를 이어갑니다. 세션 동의와 게임 전용 실행 프로필을 확인하기 전에는 시작하지 않으며, 지금은 Windows에서만 시작합니다. 사용자가 허락한 뒤, 상태 폴더를 범위로 적은 동의를 함께 넘깁니다.

```python
from pathlib import Path
from game_runtime_grok_acp_session import GrokPersistentSession
from game_runtime_grok_session import GrokSessionConsent

state_root = Path("state/grok").resolve()
consent = GrokSessionConsent("approved", state_root)  # 사용자가 허락한 뒤에만 만든다
session = GrokPersistentSession(state_root, consent=consent)
result = session.generate(prompt, output_schema=schema)
```

동의를 넘기지 않았거나, 거절·취소했거나, 동의한 범위가 상태 폴더를 포함하지 않으면 `GrokConsentDenied`가 발생하고 연결·로그인·모델 요청을 시작하지 않습니다. `session.set_consent("cancelled")`는 응답을 기다리던 요청도 중단하고 다음 요청을 막습니다. 저장된 대화는 지우지 않습니다. utility 채널은 primary session ID를 덮어쓰지 않습니다.

`GrokHeadlessSession`(`game_runtime_grok_session`)은 위 클래스의 공통 기반입니다. `grok -p`를 요청마다 실행하는 headless 방식은 실행 프로필을 확인할 수 없어, 0.4부터는 동의를 넘겨도 단독 실행을 `GrokConsentDenied`로 거절합니다.

Grok child는 기존 `GROK_HOME`의 캐시된 인증을 그대로 사용하며 `auth.json`을 조회·복사하지 않습니다. `USERPROFILE`은 작업 폴더 안의 전용 홈으로 돌리고, 다른 도구의 스킬·MCP·메모리 설정 상속은 환경 변수로 끕니다.

### 저장 구조

```text
state-root/
├─ provider_sessions.json
├─ memory-stream/external-gm.jsonl
├─ codex-workspace/            # Codex 사용 시
├─ grok-workspace/             # Grok 사용 시
└─ grok-runtime-home/          # 0.3 격리 홈(0.4에서는 새로 쓰지 않음)
```

`provider_sessions.json`은 Provider native session/thread ID만 저장합니다. 게임의 Save Slot·Run ID 경로 결정은 소비자가 담당합니다.

---

## English

GameRuntimeMcpHost provides reusable **CLI-backed external-agent session adapters** beside the existing game-runtime RPC transport.

The game remains responsible for prompt construction, JSON Schemas, turn validation, and authoritative state changes. This repository owns provider process transport, native session ID persistence, utility-channel isolation, timeouts, and diagnostics.

- `CodexPersistentSession` keeps one Codex app-server process and one primary thread. A Rust port with the same requests and error messages is in the executable's source (`rust/src/provider/codex.rs`). The executable's `agent` mode (`game-runtime-mcp-host agent`) uses it to send requests the game queued to Codex. It differs in one place: when a Codex that died during a turn has been started again without a handshake, the Rust port does not use that process; it starts Codex again, greets it and resumes the stored conversation. The Python class is unchanged and still works for games that drive sessions from Python.
- `GrokHeadlessSession` is the shared base of the Grok adapter. The headless `grok -p` transport cannot verify a runtime profile, so since 0.4 this class refuses to launch on its own (`GrokConsentDenied`), even with consent.
- `GrokPersistentSession` (0.4, module `game_runtime_grok_acp_session`) keeps one Grok ACP child process alive and continues the save-scoped primary conversation; it starts only after session consent and runtime-profile verification. Pass `consent=GrokSessionConsent("approved", state_root)` once the user has agreed; the scope must cover the state root. Launching is currently supported on Windows only.
- Provider-native IDs are stored in `provider_sessions.json`.
- Grok uses the existing cached authentication in `GROK_HOME` without inspecting or copying `auth.json`; `USERPROFILE` is redirected to a private workspace home and foreign skill/MCP/memory inheritance is disabled.
- When the provider CLI is a `.cmd` or `.bat` file it runs through `cmd.exe`. Arguments are written so that `cmd.exe` passes them on unchanged instead of reading them as commands. An argument with a line break or NUL cannot be passed safely and is refused with `ValueError`. Prompts go over standard input for both Codex and Grok, so they are not affected.

The adapters do not contain game-specific prompts, scenario data, or authority rules.
