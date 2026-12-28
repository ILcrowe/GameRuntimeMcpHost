# External Agent Sessions

[한국어](#한국어) · [English](#english)

## 한국어

게임이 맡긴 일을 로그인된 AI 프로그램(Provider CLI)에 보내고 답을 받아 오는 방법을 적은 문서입니다. 길은 두 가지입니다.

| 길 | 쓰는 곳 | 지원하는 AI 프로그램 |
|---|---|---|
| 단일 실행 파일의 `agent` 실행 방식 (0.7.0부터) | Python 없이 exe 하나로 돌릴 때. 새로 붙이는 게임은 이쪽을 씁니다 | Codex, Grok Build |
| Python 세션 어댑터 (0.3부터) | Python으로 세션을 직접 다루는 게임 | Codex, Grok Build |

### 책임 경계

| 계층 | 책임 |
|---|---|
| 게임 | 프롬프트 작성, 답의 JSON Schema 선택, 턴·권위·상태 변경 검증, exe를 다시 켤지 결정 |
| GameRuntimeMcpHost | AI 프로그램 띄우기와 끄기, 대화 ID 저장·복원, 곁가지 대화 분리, 기한·중단, 실패를 코드로 알리기 |
| AI 프로그램 | 실제 모델 호출과 자기 대화 저장소 |

시나리오·NPC·대화 규칙 같은 게임의 내용은 이 저장소에 넣지 않습니다. 이 저장소에는 여러 게임이 같이 쓰는 연결 코드만 둡니다.

### `agent` 실행 방식

```text
게임 코드 ─ TryEnqueue ─▶ GameRuntimeAgentQueue ◀─ 0.5초마다 물어 가기 ─ exe(agent) ─▶ Codex 또는 Grok
게임 코드 ◀─ onReply ──── GameRuntimeAgentQueue ◀─ 답·실패·쓰는 중인 글 ─ exe(agent) ◀─ Codex 또는 Grok
```

게임은 맡길 일을 [`GameRuntimeAgentQueue`](examples/unity/README.ko.md#ai에게-맡길-일)에 쌓기만 합니다. exe가 그 일을 하나씩 가져가 설정 파일에 적힌 AI 프로그램(Codex 또는 Grok)에 보내고 답을 넣습니다. 한 번에 하나만 처리합니다.

```powershell
game-runtime-mcp-host.exe agent `
  --session-file <게임이 쓴 세션 파일> `
  --agent-file <설정 파일> `
  --state-root <상태 폴더>
```

Unity에서는 [`GameRuntimeAgentHost`](examples/unity/README.ko.md#exe를-켜-두기) 구성 요소가 플레이가 시작될 때 이 명령으로 exe를 켜고 끝날 때 끕니다.

- Codex는 첫 일이 올 때 켜지고 exe가 끝날 때 함께 끝납니다. `codex app-server --listen stdio://` 프로세스 하나를 띄워 두고 같은 대화에 턴을 이어 보냅니다.
- Codex 로그인은 사용자가 미리 해 둡니다. exe는 로그인을 대신하지 않고, 로그인되어 있지 않으면 그 일을 `provider_authentication_required`로 닫습니다.
- Codex 대화는 늘 승인 없음, 읽기 전용, 네트워크 꺼짐으로 엽니다. 설정 파일과 게임의 요청으로 바꿀 수 없습니다. 전체 경계는 [`SECURITY.md`](SECURITY.md)의 "Agent mode boundary"에 있습니다.
- Grok은 플레이어가 허락한 뒤에만 켭니다. 아래 [Grok을 쓸 때](#grok을-쓸-때)에 적었습니다.

#### 설정 파일

견본: [`examples/agent-settings.example.json`](examples/agent-settings.example.json)

```json
{
  "providers": {
    "codex": {
      "command": "codex",
      "model": "gpt-5.6-sol",
      "reasoningEffort": "medium"
    }
  },
  "kinds": {
    "gm.scene": { "timeoutSeconds": 105 },
    "gm.summary": { "conversation": "summary", "stateless": true, "timeoutSeconds": 60 }
  }
}
```

| 칸 | 뜻 | 기본값 |
|---|---|---|
| `providers.codex.command` | Codex 실행 파일. 폴더 없이 이름만 적으면 `PATH`에서 찾고 현재 폴더는 찾지 않습니다 | `PATH`의 `codex` |
| `providers.codex.model` | 모델 이름. 꼭 적습니다 | 없음 |
| `providers.codex.reasoningEffort` | 추론량 | `medium` |
| `providers.codex.disableMcpServers` | 사용자의 Codex 설정에 등록된 MCP 서버를 이 실행에서 끕니다 | `true` |
| `providers.codex.baseInstructions` | 새 대화를 열 때 붙이는 기본 지시문 | 없음 |
| `providers.codex.roleHistory` | 요청이 `seedHistory` 옵션으로 지난 대화를 넣어 새 대화를 열 수 있게 합니다 | `false` |
| `providers.grok.command` | Grok 실행 파일. 찾는 방식은 Codex와 같습니다 | `PATH`의 `grok` |
| `providers.grok.model` | 모델 이름. 비워 두면 Grok이 고른 모델로 돕니다 | 없음 |
| `providers.grok.reasoningEffort` | 추론량. 비워 두면 건드리지 않습니다. `default`는 Grok이 그 모델의 기본이라고 알린 값입니다 | 없음 |
| `providers.grok.systemPrompt` | Grok에 주는 기본 지시문 | 모듈의 기본 지시문 |
| `defaultProvider` | 종류에 `provider`가 없을 때 쓸 AI 프로그램(`codex` 또는 `grok`). `providers`에 하나만 있으면 생략합니다 | 하나뿐인 것 |
| `kinds.<이름>` | 게임이 `Kind`로 보내는 이름마다 한 칸. 하나 이상 있어야 합니다 | 없음 |
| `kinds.<이름>.provider` | 이 종류에 쓸 AI 프로그램 | `defaultProvider` |
| `kinds.<이름>.conversation` | 대화 이름. `primary`는 이어 가는 본 대화입니다 | `primary` |
| `kinds.<이름>.stateless` | 참이면 일마다 새 대화를 열고 버립니다. `primary`와 Grok에는 쓸 수 없습니다 | `false` |
| `kinds.<이름>.timeoutSeconds` | AI 프로그램의 답을 기다리는 시간(초). 10~3600 | 105 |
| `kinds.<이름>.outputSchemaFile` | 답이 따라야 하는 JSON Schema 파일. 설정 파일이 있는 폴더 안의 상대 경로 | 없음 |
| `kinds.<이름>.model`, `kinds.<이름>.reasoningEffort` | 이 종류에만 쓰는 모델과 추론량 | `providers`의 값 |

모르는 칸이나 틀린 값이 있으면 exe는 시작하지 않고 까닭을 stderr에 적은 뒤 종료 코드 1로 끝납니다. 한 대화 이름을 어떤 종류에서는 `stateless`로, 다른 종류에서는 이어 가는 대화로 쓸 수 없습니다.

#### 일마다 바꾸는 값

게임이 `AgentRequest`에 싣는 값입니다.

| 칸 | 뜻 |
|---|---|
| `Kind` | 설정 파일의 `kinds`에 있는 이름. 없으면 그 일을 `kind_unknown`으로 닫습니다 |
| `Scope` | 상태 폴더 안에서 대화와 기록을 나누는 하위 폴더(예: `scenario/slot_1`). 부분마다 글자·숫자·`_`·`-`·`.`만 쓰고 `/`로 나눕니다. `..`·절대 경로·역슬래시는 `scope_invalid`입니다. 범위가 바뀌면 Codex는 앞의 대화를 닫고 그 범위의 대화를 엽니다. Grok은 켜 둔 채 대화만 바꿉니다 |
| `TimeoutSeconds` | 게임이 답을 기다리는 기한. `kinds`의 `timeoutSeconds`와 견주어 먼저 오는 쪽에서 턴을 멈춥니다 |
| `Options` | 아래 이름만 담은 JSON 객체 글. 다른 이름이 있으면 `options_invalid`입니다 |

| `Options`의 이름 | 뜻 |
|---|---|
| `provider` | 이 일에 쓸 AI 프로그램 |
| `model`, `reasoningEffort` | 이 일에만 쓰는 모델과 추론량. 글자·숫자·`.`·`_`·`-`·`:`만 받습니다 |
| `conversation` | 이 일에 쓸 대화 이름 |
| `outputSchema` | 이 일의 답이 따라야 하는 JSON Schema(객체) |
| `seedHistory` | `[{"role":"user","content":"…"},{"role":"assistant","content":"…"}]` 모양의 지난 대화(200개까지). 이 기록으로 본 대화를 새로 엽니다. `roleHistory`가 켜져 있어야 합니다 |
| `forkThrough` | `{"threadId":"…","turnId":"…"}`. 저장해 둔 대화를 그 턴까지 떠서 본 대화로 삼습니다. `seedHistory`와 함께 쓸 수 없습니다 |

값을 고르는 순서는 `Options`, `kinds`, `providers`입니다. `seedHistory`와 `forkThrough`는 Codex에서만 씁니다.

#### 답과 실패

- exe는 AI의 답에서 JSON 객체 하나를 꺼내 그 글을 `reply.Result`로 돌려줍니다. JSON 객체가 없으면 `generation_failed`입니다. 프롬프트에 JSON으로 답하라고 적어 둡니다.
- `reply.Meta`는 `provider`, `conversation`, `sessionId`, `turnId`(본 대화일 때), `model`, `confirmedModel`을 담은 JSON 글입니다. `sessionId`와 `turnId`를 저장해 두면 `forkThrough`에 쓸 수 있습니다.
- 답을 쓰는 중인 글은 `AgentRequest.OnProgress`로 옵니다. 본 대화의 글만 옵니다.

| 코드 | 뜻 |
|---|---|
| `kind_unknown`, `options_invalid`, `scope_invalid` | 요청이 틀렸습니다. AI 프로그램을 켜지 않고 그 일만 닫습니다 |
| `provider_authentication_required` | AI 프로그램에 로그인되어 있지 않습니다 |
| `provider_consent_required` | 플레이어가 Grok 사용을 허락하지 않았습니다. 메시지 끝의 괄호에 까닭이 있습니다: `consent_required`(답 없음), `consent_denied`(거절), `consent_cancelled`(거둠), `consent_scope_mismatch`(다른 폴더를 허락함) |
| `model_unavailable`, `model_rejected`, `model_selection_unsupported` | 그 모델을 쓸 수 없습니다 |
| `access_denied` | AI 프로그램이 접근을 거절했습니다 |
| `connection_failed` | AI 프로그램을 찾지 못했거나 띄우지 못했거나 시간이 지났습니다 |
| `generation_failed` | 그 밖의 실패. AI 프로그램이 답하다 끝났거나 답에 JSON 객체가 없습니다 |
| `deadline_exceeded` | 기한이 지났습니다. 대기 목록이 닫습니다 |

실패 메시지에는 영어 한 줄 요약과 AI 프로그램이 남긴 오류 글의 끝부분이 들어 있습니다. 이어 갈 수 없는 대화를 새 대화로 몰래 바꾸지 않습니다. 그 일은 실패하고 저장된 대화 ID는 남습니다.

#### Grok을 쓸 때

```json
{
  "providers": {
    "grok": { "command": "grok", "systemPrompt": "You are the game master of this story." }
  },
  "kinds": {
    "gm.scene": { "timeoutSeconds": 150 }
  }
}
```

Grok은 플레이어가 허락한 뒤에만 켭니다. 게임이 플레이어에게 묻고, 답을 상태 폴더의 `grok-consent.json`에 적습니다.

```json
{
  "schema": "story-grok-session-consent/v1",
  "decision": "approved",
  "scope": "C:/Users/me/AppData/LocalLow/MyStudio/MyGame/agent-state"
}
```

| 칸 | 뜻 |
|---|---|
| `schema` | 늘 `story-grok-session-consent/v1` |
| `decision` | `approved`(허락), `denied`(거절), `cancelled`(허락을 거둠), `pending`(아직 답하지 않음) |
| `scope` | 허락한 상태 폴더의 전체 경로. exe에 준 `--state-root`와 같은 폴더를 적습니다 |

- 파일이 없거나, 읽을 수 없거나, 모양이 다르면 허락하지 않은 것으로 봅니다. 그때 exe는 Grok 설정 파일을 만들지 않고 Grok도 켜지 않으며, 그 일을 `provider_consent_required`로 닫습니다.
- exe는 이 파일을 요청을 보내기 전과 답을 기다리는 동안 다시 읽습니다. 도중에 `cancelled`로 바꾸면 기다리던 답을 버리고 새 일을 막습니다. 켜 둔 Grok과 저장된 대화는 그대로 둡니다.
- 허락을 받으면 exe는 스킬·도구·MCP·프로젝트 지시를 모두 끈 전용 실행 설정으로 Grok을 켭니다. 켜기 전에 `grok inspect --json`으로 끼어드는 훅·플러그인·MCP 서버·프로젝트 지시가 없는지 보고, 있으면 켜지 않습니다.
- 턴을 보내기 전과 답을 받은 뒤에, Grok이 남긴 그 대화의 기록에서 전용 설정이 실제로 적용됐는지 확인합니다. 확인되지 않으면 요청을 보내지 않고, 답이 와 있어도 버립니다(`generation_failed`).
- Grok 로그인은 사용자가 미리 해 둡니다. exe는 로그인을 요청하지 않고 `auth.json`을 읽거나 복사하지 않습니다. 로그인이 들어 있는 Grok 홈은 환경 변수 `GAME_RUNTIME_GROK_SOURCE_HOME`, `GROK_HOME`, 사용자 폴더의 `.grok` 순서로 고릅니다.
- Grok 하나를 켜 두고 같은 대화에 턴을 이어 보냅니다(`grok agent … stdio`). `Scope`가 바뀌어도 Grok은 끄지 않고 대화만 그 범위의 것으로 바꿉니다.
- `stateless`, `seedHistory`, `forkThrough`는 Codex에만 있습니다. Grok에 쓰면 설정 파일은 시작할 때 거절하고, 요청은 `options_invalid`로 닫습니다.
- 답을 쓰는 중인 글(`OnProgress`)은 Grok에서는 오지 않습니다. `reply.Meta`에는 `turnId`가 없고 `confirmedReasoningEffort`가 있습니다.

#### 저장 구조와 끝나는 때

```text
<상태 폴더>/
├─ agent.lock                       # 상태 폴더 하나에 exe 하나만 돕니다
├─ grok-consent.json                # Grok을 쓸 때 게임이 적는 플레이어의 답
├─ connection/grok-workspace/       # Grok의 작업 폴더와 전용 실행 설정. 모든 Scope가 함께 씁니다
├─ unscoped/                        # Scope를 주지 않은 일
│  ├─ provider_sessions.json        # AI 프로그램의 대화 ID
│  ├─ memory-stream/external-gm.jsonl   # 대화 기록(맡긴 내용과 답)
│  └─ codex-workspace/              # Codex의 작업 폴더
└─ scopes/<Scope>/                  # Scope마다 같은 구조
```

맡긴 내용과 답은 대화 기록에만 남습니다. stderr에는 요청 ID, 종류, 결과 코드, 걸린 시간만 적고 stdout에는 아무것도 쓰지 않습니다.

| 종료 코드 | 뜻 |
|---|---|
| 0 | 게임 세션이 끝났습니다. 세션 파일이 없어졌거나 다른 세션의 것으로 바뀌었거나 게임 프로세스가 끝났습니다 |
| 1 | 시작하지 못했습니다. 설정 파일이 틀렸거나 세션 파일을 읽지 못했습니다 |
| 2 | 인자가 틀렸습니다 |
| 3 | 같은 상태 폴더로 다른 exe가 이미 돌고 있습니다 |

exe는 스스로 다시 켜지지 않습니다. 끝난 뒤에 다시 켤지는 게임이 정합니다.

### Python 세션 어댑터

Python으로 세션을 직접 다루는 게임을 위한 클래스입니다. `agent` 실행 방식의 Codex 쪽은 이 클래스를 Rust로 옮긴 것(`rust/src/provider/codex.rs`)이고, Codex에 보내는 요청과 오류 글이 같습니다. 다른 점은 하나입니다. 턴 도중 죽은 Codex가 인사 없이 다시 떠 있으면 Rust 쪽은 그 프로세스를 쓰지 않고 다시 띄워 인사한 뒤 저장된 대화를 잇습니다.

Grok 쪽은 `GrokPersistentSession`을 옮긴 것(`rust/src/provider/grok.rs`)입니다. 다른 점은 둘입니다. 동의를 Python 객체가 아니라 상태 폴더의 `grok-consent.json`으로 받습니다. 요청마다 Grok을 새로 띄우는 `grok -p` 방식은 옮기지 않았습니다.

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

Provider CLI가 `.cmd`·`.bat` 파일이면 `cmd.exe`를 거쳐 실행합니다. 이때 인자는 `cmd.exe`가 명령으로 읽지 않고 그대로 넘기도록 감싸서 전달합니다. 줄바꿈이나 NUL이 든 인자는 안전하게 넘길 수 없어 `ValueError`로 거절합니다. 프롬프트는 Codex와 Grok 모두 표준 입력으로 보내므로 이 제한에 걸리지 않습니다.

#### Codex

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

#### Grok Build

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

#### 저장 구조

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

How a game hands work to a signed-in AI program (provider CLI) and gets the answer back. There are two ways.

| Way | When | Providers |
|---|---|---|
| The executable's `agent` mode (since 0.7.0) | One executable, no Python. New games use this | Codex, Grok Build |
| Python session adapters (since 0.3) | Games that drive sessions from Python | Codex, Grok Build |

The game remains responsible for prompt construction, JSON Schemas, turn validation, authoritative state changes, and deciding whether to start the executable again. This repository owns starting and ending the provider CLI, native session ID persistence, side-conversation isolation, deadlines and interruption, and reporting failures as codes. It contains no game-specific prompts, scenario data, or authority rules.

### `agent` mode

```text
game code ─ TryEnqueue ─▶ GameRuntimeAgentQueue ◀─ asks every 0.5 s ─────────── exe (agent) ─▶ Codex or Grok
game code ◀─ onReply ──── GameRuntimeAgentQueue ◀─ answer · failure · progress ─ exe (agent) ◀─ Codex or Grok
```

The game only queues work in [`GameRuntimeAgentQueue`](examples/unity/README.md#work-handed-to-an-ai). The executable takes one piece at a time, sends it to the AI program named in the settings file (Codex or Grok) and puts the answer in.

```powershell
game-runtime-mcp-host.exe agent `
  --session-file <session descriptor the game wrote> `
  --agent-file <settings file> `
  --state-root <state folder>
```

In Unity the [`GameRuntimeAgentHost`](examples/unity/README.md#keeping-the-executable-running) component starts the executable with this command when play begins and ends it when play ends.

- Codex is started when the first piece of work arrives and ends with the executable. One `codex app-server --listen stdio://` process is kept and turns continue the same conversation.
- The user signs in to Codex beforehand. The executable never signs in; without a sign-in the work is closed with `provider_authentication_required`.
- A Codex conversation is always opened with approval policy `never`, a read-only sandbox and network access off. Neither the settings file nor a request can change that. The full boundary is "Agent mode boundary" in [`SECURITY.md`](SECURITY.md).
- Grok is started only after the player has agreed. See [Using Grok](#using-grok) below.

#### Settings file

Example: [`examples/agent-settings.example.json`](examples/agent-settings.example.json)

| Field | Meaning | Default |
|---|---|---|
| `providers.codex.command` | The Codex program. A name without a folder is looked up in `PATH`; the current folder is not searched | `codex` in `PATH` |
| `providers.codex.model` | Model name. Required | none |
| `providers.codex.reasoningEffort` | Reasoning effort | `medium` |
| `providers.codex.disableMcpServers` | Turns off the MCP servers registered in the user's Codex configuration for this run | `true` |
| `providers.codex.baseInstructions` | Base instructions attached when a conversation is opened | none |
| `providers.codex.roleHistory` | Lets a request open a new conversation from earlier turns with the `seedHistory` option | `false` |
| `providers.grok.command` | The Grok program. Looked up the same way as Codex | `grok` in `PATH` |
| `providers.grok.model` | Model name. Left empty, Grok runs with the model it picks | none |
| `providers.grok.reasoningEffort` | Reasoning effort. Left empty, it is not touched. `default` is the value Grok reports as the default for that model | none |
| `providers.grok.systemPrompt` | Base instructions given to Grok | the module's default instructions |
| `defaultProvider` | Provider (`codex` or `grok`) for kinds that name none. Omit it when `providers` lists exactly one | the only one |
| `kinds.<name>` | One entry per name the game sends as `Kind`. At least one is required | none |
| `kinds.<name>.provider` | Provider for this kind | `defaultProvider` |
| `kinds.<name>.conversation` | Conversation name. `primary` is the conversation that continues | `primary` |
| `kinds.<name>.stateless` | When true, each piece of work opens a new conversation and discards it. Not allowed with `primary` or with Grok | `false` |
| `kinds.<name>.timeoutSeconds` | How long to wait for the provider's answer, in seconds. 10 to 3600 | 105 |
| `kinds.<name>.outputSchemaFile` | JSON Schema file the answer must follow. A relative path inside the folder of the settings file | none |
| `kinds.<name>.model`, `kinds.<name>.reasoningEffort` | Model and reasoning effort for this kind only | the `providers` values |

An unknown field or a wrong value stops the start: the executable writes the reason to standard error and exits with code 1. One conversation name cannot be `stateless` in one kind and kept in another.

#### Values per request

| `AgentRequest` field | Meaning |
|---|---|
| `Kind` | A name listed under `kinds`. Otherwise the work is closed with `kind_unknown` |
| `Scope` | A sub-folder of the state folder that separates conversations and logs (for example `scenario/slot_1`). Parts use letters, digits, `_`, `-` and `.` and are separated by `/`. `..`, an absolute path or a backslash gives `scope_invalid`. When the scope changes, Codex closes its conversation and opens the one for the new scope; Grok keeps running and only switches the conversation |
| `TimeoutSeconds` | The game's deadline. The turn is stopped at whichever comes first, this or the kind's `timeoutSeconds` |
| `Options` | JSON object text with the names below only. Any other name gives `options_invalid` |

| Name in `Options` | Meaning |
|---|---|
| `provider` | Provider for this request |
| `model`, `reasoningEffort` | For this request only. Letters, digits, `.`, `_`, `-` and `:` |
| `conversation` | Conversation name for this request |
| `outputSchema` | JSON Schema (object) the answer to this request must follow |
| `seedHistory` | Earlier turns as `[{"role":"user","content":"…"},{"role":"assistant","content":"…"}]`, 200 at most. The primary conversation is opened anew from them. Needs `roleHistory` |
| `forkThrough` | `{"threadId":"…","turnId":"…"}`. Forks a stored conversation through that turn and makes it the primary conversation. Cannot be combined with `seedHistory` |

Values are chosen in the order `Options`, `kinds`, `providers`. `seedHistory` and `forkThrough` are for Codex only.

#### Answers and failures

- The executable takes one JSON object out of the AI's answer and returns its text as `reply.Result`. Without a JSON object the work fails with `generation_failed`, so ask for JSON in the prompt.
- `reply.Meta` is JSON text with `provider`, `conversation`, `sessionId`, `turnId` (primary conversation only), `model` and `confirmedModel`. Keep `sessionId` and `turnId` to use `forkThrough` later.
- Text being written arrives through `AgentRequest.OnProgress`, for the primary conversation only.

| Code | Meaning |
|---|---|
| `kind_unknown`, `options_invalid`, `scope_invalid` | The request is wrong. Only that work is closed and no provider is started for it |
| `provider_authentication_required` | The provider CLI is not signed in |
| `provider_consent_required` | The player has not agreed to using Grok. The reason is in parentheses at the end of the message: `consent_required` (no answer), `consent_denied`, `consent_cancelled` (withdrawn), `consent_scope_mismatch` (another folder was approved) |
| `model_unavailable`, `model_rejected`, `model_selection_unsupported` | The model cannot be used |
| `access_denied` | The provider refused access |
| `connection_failed` | The provider CLI was not found, could not be started, or timed out |
| `generation_failed` | Anything else: the provider ended while answering, or the answer had no JSON object |
| `deadline_exceeded` | The deadline passed. The queue closes the work |

A failure message carries a one-line English summary and the end of the provider's error text. A conversation that cannot be continued is never replaced with a new one silently: the work fails and the stored conversation ID is kept.

#### Using Grok

```json
{
  "providers": {
    "grok": { "command": "grok", "systemPrompt": "You are the game master of this story." }
  },
  "kinds": {
    "gm.scene": { "timeoutSeconds": 150 }
  }
}
```

Grok is started only after the player has agreed. The game asks the player and writes the answer to `grok-consent.json` in the state folder.

```json
{
  "schema": "story-grok-session-consent/v1",
  "decision": "approved",
  "scope": "C:/Users/me/AppData/LocalLow/MyStudio/MyGame/agent-state"
}
```

| Field | Meaning |
|---|---|
| `schema` | Always `story-grok-session-consent/v1` |
| `decision` | `approved`, `denied`, `cancelled` (approval withdrawn) or `pending` (not answered yet) |
| `scope` | Full path of the approved state folder. Write the folder given to the executable as `--state-root` |

- A file that is missing, unreadable or of another shape counts as no approval. The executable then creates no Grok settings file, does not start Grok and closes the work with `provider_consent_required`.
- The executable reads the file again before each request and while it waits for an answer. Changing it to `cancelled` drops the answer being waited for and blocks new work. The running Grok and the stored conversations are kept.
- With approval, the executable starts Grok with a dedicated runtime profile that turns off skills, tools, MCP and project instructions. Before starting, it runs `grok inspect --json` and does not start when a hook, plugin, MCP server or project instruction is active.
- Before a turn is sent and after the answer arrives, the executable checks in the record Grok left for that conversation that the dedicated profile was really applied. Without that proof the request is not sent, and an answer that already arrived is dropped (`generation_failed`).
- The user signs in to Grok beforehand. The executable never asks Grok to sign in and never reads or copies `auth.json`. The Grok home that holds the sign-in is chosen from the environment variables `GAME_RUNTIME_GROK_SOURCE_HOME`, then `GROK_HOME`, then `.grok` in the user folder.
- One Grok process is kept (`grok agent … stdio`) and turns continue the same conversation. When `Scope` changes, Grok keeps running and only the conversation is switched.
- `stateless`, `seedHistory` and `forkThrough` exist for Codex only. With Grok, the settings file is refused at start and a request is closed with `options_invalid`.
- Text being written (`OnProgress`) does not arrive from Grok. `reply.Meta` has no `turnId` and carries `confirmedReasoningEffort`.

#### Storage and exit codes

```text
<state folder>/
├─ agent.lock                       # one executable per state folder
├─ grok-consent.json                # the player's answer, written by the game when Grok is used
├─ connection/grok-workspace/       # Grok working folder and dedicated profile, shared by every Scope
├─ unscoped/                        # work without a Scope
│  ├─ provider_sessions.json        # the provider's conversation IDs
│  ├─ memory-stream/external-gm.jsonl   # conversation log (requests and answers)
│  └─ codex-workspace/              # Codex working folder
└─ scopes/<Scope>/                  # the same layout per Scope
```

Requests and answers are stored in the conversation log only. Standard error carries the request ID, the kind, a result code and the elapsed time; standard output stays empty.

| Exit code | Meaning |
|---|---|
| 0 | The game session ended: the session descriptor was removed or replaced, or the game process ended |
| 1 | Could not start: wrong settings file or unreadable session descriptor |
| 2 | Wrong arguments |
| 3 | Another executable already runs for the same state folder |

The executable never starts itself again. Whether to start it again is the game's decision.

### Python session adapters

Classes for games that drive sessions from Python. The Codex side of `agent` mode is a Rust port of the class below (`rust/src/provider/codex.rs`) with the same requests and error messages. It differs in one place: when a Codex that died during a turn has been started again without a handshake, the Rust port does not use that process; it starts Codex again, greets it and resumes the stored conversation. The Grok side is a port of `GrokPersistentSession` (`rust/src/provider/grok.rs`). It differs in two places: consent comes from `grok-consent.json` in the state folder instead of a Python object, and the `grok -p` transport that starts Grok per request was not ported.

- `CodexPersistentSession` keeps one Codex app-server process and one primary thread.
- `GrokHeadlessSession` is the shared base of the Grok adapter. The headless `grok -p` transport cannot verify a runtime profile, so since 0.4 this class refuses to launch on its own (`GrokConsentDenied`), even with consent.
- `GrokPersistentSession` (0.4, module `game_runtime_grok_acp_session`) keeps one Grok ACP child process alive and continues the save-scoped primary conversation; it starts only after session consent and runtime-profile verification. Pass `consent=GrokSessionConsent("approved", state_root)` once the user has agreed; the scope must cover the state root. Launching is currently supported on Windows only.
- Provider-native IDs are stored in `provider_sessions.json`.
- Grok uses the existing cached authentication in `GROK_HOME` without inspecting or copying `auth.json`; `USERPROFILE` is redirected to a private workspace home and foreign skill/MCP/memory inheritance is disabled.
- When the provider CLI is a `.cmd` or `.bat` file it runs through `cmd.exe`. Arguments are written so that `cmd.exe` passes them on unchanged instead of reading them as commands. An argument with a line break or NUL cannot be passed safely and is refused with `ValueError`. Prompts go over standard input for both Codex and Grok, so they are not affected.
