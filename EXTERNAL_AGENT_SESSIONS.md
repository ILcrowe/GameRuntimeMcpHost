# External Agent Sessions

[한국어](#한국어) · [English](#english)

## 한국어

게임이 맡긴 일을 로그인된 AI 프로그램(Provider CLI)에 보내고 답을 받아 오는 방법을 적은 문서입니다. 단일 실행 파일의 `agent` 실행 방식(0.7.0부터)으로 하고, Codex, Grok Build, Claude Code, Antigravity CLI를 지원합니다. exe 하나로 돌며 Python은 필요 없습니다.

0.6.0까지 저장소에 있던 Python 세션 어댑터는 뺐습니다. 달라진 점은 아래 [Python 세션 어댑터를 쓰던 게임](#python-세션-어댑터를-쓰던-게임)에 적었습니다.

### 책임 경계

| 계층 | 책임 |
|---|---|
| 게임 | 프롬프트 작성, 답의 JSON Schema 선택, 턴·권위·상태 변경 검증, exe를 다시 켤지 결정 |
| GameRuntimeMcpHost | AI 프로그램 띄우기와 끄기, 대화 ID 저장·복원, 곁가지 대화 분리, 기한·중단, 실패를 코드로 알리기 |
| AI 프로그램 | 실제 모델 호출과 자기 대화 저장소 |

시나리오·NPC·대화 규칙 같은 게임의 내용은 이 저장소에 넣지 않습니다. 이 저장소에는 여러 게임이 같이 쓰는 연결 코드만 둡니다.

### `agent` 실행 방식

```text
게임 코드 ─ TryEnqueue ─▶ GameRuntimeAgentQueue ◀─ 0.5초마다 물어 가기 ─ exe(agent) ─▶ Codex·Grok·Claude·Antigravity
게임 코드 ◀─ onReply ──── GameRuntimeAgentQueue ◀─ 답·실패·쓰는 중인 글 ─ exe(agent) ◀─ Codex·Grok·Claude·Antigravity
```

게임은 맡길 일을 [`GameRuntimeAgentQueue`](examples/unity/README.ko.md#ai에게-맡길-일)에 쌓기만 합니다. exe가 그 일을 하나씩 가져가 설정 파일에 적힌 AI 프로그램(Codex, Grok, Claude)에 보내고 답을 넣습니다. 한 번에 하나만 처리합니다.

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
- Grok은 스킬·도구를 끈 전용 설정으로만 켭니다. 아래 [Grok을 쓸 때](#grok을-쓸-때)에 적었습니다.
- Claude는 도구를 끄고 사용자 설정을 싣지 않은 채로만 켭니다. 아래 [Claude를 쓸 때](#claude를-쓸-때)에 적었습니다.
- Antigravity는 모든 도구 호출을 거절하는 훅 파일만 있는 작업 폴더에서 켭니다. 아래 [Antigravity를 쓸 때](#antigravity를-쓸-때)에 적었습니다.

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
    "turn": { "timeoutSeconds": 105 },
    "summary": { "conversation": "summary", "stateless": true, "timeoutSeconds": 60 }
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
| `providers.claude.command` | Claude Code 실행 파일. 찾는 방식은 Codex와 같습니다 | `PATH`의 `claude` |
| `providers.claude.model` | 모델 이름. 꼭 적습니다 | 없음 |
| `providers.claude.reasoningEffort` | 추론량. 비워 두면 넘기지 않습니다 | 없음 |
| `providers.claude.systemPrompt` | Claude에 주는 기본 지시문 | 모듈의 기본 지시문 |
| `providers.antigravity.command` | Antigravity CLI 실행 파일. 찾는 방식은 Codex와 같습니다 | `PATH`의 `agy` |
| `providers.antigravity.model` | 모델 이름. 꼭 적습니다 | 없음 |
| `providers.antigravity.reasoningEffort` | 추론량. 비워 두면 건드리지 않습니다 | 없음 |
| `providers.antigravity.systemPrompt` | Antigravity의 기본 지시문 뒤에 덧붙이는 지시문 | 모듈의 기본 지시문 |
| `defaultProvider` | 종류에 `provider`가 없을 때 쓸 AI 프로그램(`codex`, `grok`, `claude`, `antigravity`). `providers`에 하나만 있으면 생략합니다 | 하나뿐인 것 |
| `kinds.<이름>` | 게임이 `Kind`로 보내는 이름마다 한 칸. 하나 이상 있어야 합니다 | 없음 |
| `kinds.<이름>.provider` | 이 종류에 쓸 AI 프로그램 | `defaultProvider` |
| `kinds.<이름>.conversation` | 대화 이름. `primary`는 이어 가는 본 대화입니다 | `primary` |
| `kinds.<이름>.stateless` | 참이면 일마다 새 대화를 열고 버립니다. `primary`와 Grok에는 쓸 수 없습니다 | `false` |
| `kinds.<이름>.timeoutSeconds` | AI 프로그램의 답을 기다리는 시간(초). 10~3600 | 105 |
| `kinds.<이름>.outputSchemaFile` | 답이 따라야 하는 JSON Schema 파일. 설정 파일이 있는 폴더 안의 상대 경로 | 없음 |
| `kinds.<이름>.model`, `kinds.<이름>.reasoningEffort` | 이 종류에만 쓰는 모델과 추론량 | `providers`의 값 |

모르는 칸이나 틀린 값이 있으면 exe는 시작하지 않고 까닭을 stderr에 적은 뒤 종료 코드 1로 끝납니다. 한 대화 이름을 어떤 종류에서는 `stateless`로, 다른 종류에서는 이어 가는 대화로 쓸 수 없습니다.

`command`가 `.cmd`·`.bat` 파일이면 `cmd.exe`를 거쳐 실행합니다. 이때 인자는 `cmd.exe`가 명령으로 읽지 않고 그대로 넘기도록 감싸서 전달하고, 줄바꿈이나 NUL이 든 인자는 안전하게 넘길 수 없어 거절합니다. 프롬프트와 Antigravity의 지시문은 표준 입력으로 보내고 Claude의 지시문은 파일에 적어 넘기므로 이 제한에 걸리지 않습니다.

#### 일마다 바꾸는 값

게임이 `AgentRequest`에 싣는 값입니다.

| 칸 | 뜻 |
|---|---|
| `Kind` | 설정 파일의 `kinds`에 있는 이름. 없으면 그 일을 `kind_unknown`으로 닫습니다 |
| `Scope` | 상태 폴더 안에서 대화와 기록을 나누는 하위 폴더(예: `scenario/slot_1`). 부분마다 글자·숫자·`_`·`-`·`.`만 쓰고 `/`로 나눕니다. `..`·절대 경로·역슬래시는 `scope_invalid`입니다. 범위가 바뀌면 Codex는 앞의 대화를 닫고 그 범위의 대화를 엽니다. Grok은 켜 둔 채 대화만 바꿉니다. Claude는 켜 둔 것을 끄고 그 범위의 대화로 다시 켭니다 |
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

값을 고르는 순서는 `Options`, `kinds`, `providers`입니다. 다만 `kinds`에 적은 `model`과 `reasoningEffort`는 그 종류의 AI 프로그램에 맞춘 값이라, `Options`의 `provider`가 그 종류와 다른 AI 프로그램을 고르면 쓰지 않고 고른 AI 프로그램의 `providers` 값을 씁니다. `seedHistory`와 `forkThrough`는 Codex에서만 씁니다.

#### 답과 실패

- exe는 AI의 답에서 JSON 객체 하나를 꺼내 그 글을 `reply.Result`로 돌려줍니다. JSON 객체가 없으면 `generation_failed`입니다. 프롬프트에 JSON으로 답하라고 적어 둡니다.
- `reply.Meta`는 `provider`, `conversation`, `sessionId`, `turnId`(Codex의 본 대화일 때), `model`, `confirmedModel`을 담은 JSON 글입니다. `sessionId`와 `turnId`를 저장해 두면 `forkThrough`에 쓸 수 있습니다.
- 답을 쓰는 중인 글은 `AgentRequest.OnProgress`로 옵니다. 본 대화의 글만 옵니다.

| 코드 | 뜻 |
|---|---|
| `kind_unknown`, `options_invalid`, `scope_invalid` | 요청이 틀렸습니다. AI 프로그램을 켜지 않고 그 일만 닫습니다 |
| `provider_authentication_required` | AI 프로그램에 로그인되어 있지 않습니다 |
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
    "grok": { "command": "grok", "systemPrompt": "Answer only what this game asks for." }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 150 }
  }
}
```

설정 파일에 `providers.grok`을 적으면 그 종류의 일을 Grok에 보냅니다.

- exe는 스킬·도구·MCP·프로젝트 지시를 모두 끈 전용 실행 설정으로 Grok을 켭니다. 켜기 전에 `grok inspect --json`으로 끼어드는 MCP 서버·프로젝트 지시·LSP 서버가 없는지 보고, 있으면 켜지 않습니다. 사용자 Grok 홈에 있는 훅과 플러그인은 있어도 켭니다. 플러그인의 스킬·도구가 모델에 가지 않았는지는 아래의 대화 기록 확인이 보지만, 훅이 실행되는 것은 막지 않습니다.
- 턴을 보내기 전과 답을 받은 뒤에, Grok이 남긴 그 대화의 기록에서 전용 설정이 실제로 적용됐는지 확인합니다. 확인되지 않으면 요청을 보내지 않고, 답이 와 있어도 버립니다(`generation_failed`).
- Grok 로그인은 사용자가 미리 해 둡니다. exe는 로그인을 요청하지 않고 `auth.json`을 읽거나 복사하지 않습니다. 로그인이 들어 있는 Grok 홈은 환경 변수 `GAME_RUNTIME_GROK_SOURCE_HOME`, `GROK_HOME`, 사용자 폴더의 `.grok` 순서로 고릅니다.
- Grok 하나를 켜 두고 같은 대화에 턴을 이어 보냅니다(`grok agent … stdio`). `Scope`가 바뀌어도 Grok은 끄지 않고 대화만 그 범위의 것으로 바꿉니다.
- `seedHistory`와 `forkThrough`는 Codex에만 있고 `stateless`는 Codex, Claude, Antigravity에 있습니다. Grok에 쓰면 설정 파일은 시작할 때 거절하고, 요청은 `options_invalid`로 닫습니다.
- 답을 쓰는 중인 글(`OnProgress`)은 Grok에서는 오지 않습니다. `reply.Meta`에는 `turnId`가 없고 `confirmedReasoningEffort`가 있습니다.

#### Claude를 쓸 때

```json
{
  "providers": {
    "claude": { "command": "claude", "model": "claude-sonnet-5-6", "reasoningEffort": "low" }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 60 }
  }
}
```

설정 파일에 `providers.claude`를 적으면 그 종류의 일을 Claude Code에 보냅니다. `model`은 꼭 적습니다.

- exe는 Claude를 켜 두고(`claude -p --input-format stream-json --output-format stream-json`) 같은 대화에 턴을 이어 보냅니다. 일마다 새로 켜지 않습니다.
- 켤 때마다 도구를 모두 끄고(`--tools ""`), 사용자 설정의 MCP 서버·훅·스킬·플러그인·지시 파일을 싣지 않으며(`--strict-mcp-config`, `--safe-mode`, `--disable-slash-commands`), 승인을 묻지 않게 합니다(`--permission-prompts none`). 설정 파일과 게임의 요청으로 바꿀 수 없습니다.
- 턴마다 Claude가 먼저 알려 주는 목록에서 도구와 MCP 서버가 비어 있는지 확인합니다. 비어 있지 않거나, 목록이 없거나, Claude가 무엇을 해도 되는지 물어 오면 그 턴을 멈추고 답을 받지 않습니다(`generation_failed`). 훅·스킬·지시 파일이 꺼졌는지는 위 실행 인자에 맡기고 따로 확인하지 않습니다.
- Claude 로그인은 사용자가 미리 해 둡니다. exe는 로그인을 요청하지 않고 Claude의 로그인 파일을 읽거나 복사하지 않습니다. Claude는 exe가 물려받은 환경 그대로 켜지므로, 그 환경의 터미널에서 `claude`를 켰을 때와 같은 로그인을 씁니다.
- Claude는 프로세스 하나가 대화 하나입니다. 그래서 대화 이름마다 Claude를 따로 켜 두고, 한꺼번에 네 개까지만 켜 둡니다. 넘으면 가장 오래 쓰지 않은 것을 끄고, 다시 필요해지면 같은 대화를 이어서 켭니다. 확인한 PC에서는 켜 둔 Claude 하나가 메모리를 약 155MB 썼습니다.
- 본 대화(`primary`)의 ID는 첫 답이 제대로 나온 뒤에 저장합니다. exe를 다시 켜면 그 대화를 잇습니다(`--resume`). 대화 내용은 Claude가 자기 홈 폴더에 작업 폴더별로 저장하므로, 상태 폴더를 옮기면 Claude가 그 대화를 찾지 못해 일이 실패합니다. 그때도 저장된 ID는 남습니다. 이름이 다른 대화는 exe가 도는 동안만 이어집니다.
- `stateless`인 종류는 저장하지 않는 Claude를 일마다 새로 켜고 턴이 끝나면 끕니다(`--no-session-persistence`). 켜는 시간만큼 느립니다.
- `Scope`가 바뀌면 켜 둔 Claude를 모두 끄고 그 범위의 대화로 다시 켭니다. 모델이나 추론량이 앞의 일과 다르면 그 대화의 Claude를 끄고 같은 대화를 이어서 다시 켭니다.
- 지시문(`systemPrompt`)은 범위 폴더의 `claude-system-prompt.txt`에 적어 Claude를 켤 때 넘깁니다.
- `outputSchema`가 있으면 프롬프트 끝에 그 스키마를 붙여 보내고, 없으면 JSON 객체로 답하라는 한 줄만 붙입니다. exe는 답에서 JSON 객체를 꺼낼 뿐 스키마에 맞는지는 검사하지 않습니다.
- `seedHistory`와 `forkThrough`는 Claude에 없습니다. 쓰면 그 일을 `options_invalid`로 닫습니다.
- 답을 쓰는 중인 글(`OnProgress`)은 본 대화에서만 옵니다. `reply.Meta`에는 `turnId`가 없습니다.
- Claude Code 2.1.357로 확인했습니다.

#### Antigravity를 쓸 때

```json
{
  "providers": {
    "antigravity": { "command": "agy", "model": "gemini-4-hydrogen", "reasoningEffort": "low" }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 60 }
  }
}
```

설정 파일에 `providers.antigravity`를 적으면 그 종류의 일을 Antigravity CLI(`agy`)에 보냅니다. `model`은 꼭 적습니다. 고를 수 있는 이름은 `agy models`가 보여 줍니다.

- exe는 Antigravity 하나를 켜 두고(`agy acp`) 같은 대화에 턴을 이어 보냅니다. 대화 이름이 여럿이어도, `Scope`가 바뀌어도 프로세스는 하나이고 대화만 바꿉니다. 확인한 PC에서는 메모리를 190~240MB 썼습니다.
- Antigravity에는 도구를 빼고 켜는 실행 인자가 없습니다. 그래서 exe는 Antigravity의 작업 폴더(`<상태 폴더>/connection/antigravity-workspace`)에 모든 도구 호출을 거절하는 훅 파일(`.agents/hooks.json`) 하나만 두고 켭니다. Antigravity는 작업 폴더의 `AGENTS.md` 같은 파일을 지시로 읽으므로, 그 폴더에 다른 파일이나 폴더가 있으면 켜지 않습니다. 훅 파일의 내용이 바뀌어 있으면 켜기 전에 다시 씁니다.
- 훅은 스스로 고장 나면 도구를 그대로 통과시킵니다. 그래서 exe는 턴마다 Antigravity가 알려 오는 도구 호출을 지켜봅니다. 끝까지 돈 도구가 하나라도 보이거나, 거절로 끝났다고 알려 오지 않은 도구 호출이 남아 있으면 Antigravity를 끄고 그 답을 받지 않습니다(`generation_failed`). Antigravity가 승인을 물어 오면 거절로 답합니다. 설정 파일과 게임의 요청으로 바꿀 수 없습니다.
- 사용자가 Antigravity에 직접 등록해 둔 MCP 서버·플러그인·사용자 훅은 exe가 끄지 못합니다. 도구 거절은 Antigravity의 내장 도구(파일 읽기, 명령 실행, 웹 검색)로 확인했고, 등록된 MCP 서버의 도구로는 확인하지 않았습니다. 사용자 훅은 Antigravity를 직접 쓸 때처럼 돕니다.
- 지시문(`systemPrompt`)은 Antigravity의 기본 지시문 뒤에 덧붙습니다. 기본 지시문을 빼는 방법은 없어서 턴마다 그것이 함께 갑니다(확인한 판에서 입력 약 1만 3천 토큰).
- 로그인은 사용자가 미리 해 둡니다(`agy login`). exe는 로그인을 요청하지 않고 로그인 파일을 읽거나 복사하지 않습니다. Antigravity는 exe가 물려받은 환경 그대로 켜집니다.
- 모델과 추론량은 대화마다 고릅니다(`session/set_config_option`). Antigravity가 모르는 이름이면 그 일을 `model_rejected`로 닫고, 알려 온 값이 고른 값과 다르면 `generation_failed`로 닫습니다. 둘 다 프롬프트를 보내기 전입니다. `reasoningEffort`를 비워 두면 Antigravity가 그 모델에 정한 기본으로 돕니다.
- 본 대화(`primary`)의 ID는 첫 답이 제대로 나온 뒤에 저장합니다. exe를 다시 켜면 그 대화를 다시 불러(`session/load`) 잇고, 모델과 추론량을 다시 맞춥니다. Antigravity가 그 대화를 찾지 못하면 일이 실패하고 저장된 ID는 남습니다. 이름이 다른 대화는 exe가 도는 동안만 이어집니다.
- 대화 내용은 Antigravity가 사용자 홈의 자기 폴더에 저장합니다. 상태 폴더로 옮길 수 없습니다. `stateless`인 종류는 일마다 대화를 새로 열고 턴이 끝나면 닫습니다. 닫아도 Antigravity가 저장한 그 대화의 파일은 남습니다(확인한 판에서 대화 하나에 약 0.5MB). exe는 그 파일을 지우지 않으며, 사용자가 `agy conversations clean`으로 지웁니다.
- 거둔 일과 기한이 지난 일은 Antigravity에 멈추라고 알립니다(`session/cancel`). 멈췄다는 답이 3초 안에 오면 켜 둔 채 다음 일에 쓰고, 오지 않으면 끕니다.
- `outputSchema`가 있으면 프롬프트 끝에 그 스키마를 붙여 보내고, 없으면 JSON 객체로 답하라는 한 줄만 붙입니다. exe는 답에서 JSON 객체를 꺼낼 뿐 스키마에 맞는지는 검사하지 않습니다.
- `seedHistory`와 `forkThrough`는 Antigravity에 없습니다. 쓰면 그 일을 `options_invalid`로 닫습니다.
- 답을 쓰는 중인 글(`OnProgress`)은 본 대화에서만 옵니다. `reply.Meta`에는 `turnId`가 없고 `confirmedReasoningEffort`가 있습니다.
- Antigravity CLI 1.6.1로 확인했습니다. `gemini-4-hydrogen`에 추론량 `low`일 때 게임이 일을 맡기고 답을 받기까지 2.4~4.8초 걸렸습니다(켜면서 받는 첫 턴과 다시 켜서 잇는 턴이 긴 쪽).

#### 저장 구조와 끝나는 때

```text
<상태 폴더>/
├─ agent.lock                       # 상태 폴더 하나에 exe 하나만 돕니다
├─ connection/grok-workspace/       # Grok의 작업 폴더와 전용 실행 설정. 모든 Scope가 함께 씁니다
├─ connection/antigravity-workspace/.agents/hooks.json   # Antigravity의 작업 폴더와 도구를 거절하는 훅. 모든 Scope가 함께 씁니다
├─ unscoped/                        # Scope를 주지 않은 일
│  ├─ provider_sessions.json        # AI 프로그램의 대화 ID
│  ├─ memory-stream/conversation.jsonl   # 대화 기록(맡긴 내용과 답)
│  ├─ codex-workspace/              # Codex의 작업 폴더
│  ├─ claude-workspace/             # Claude의 작업 폴더
│  └─ claude-system-prompt.txt      # Claude에 넘기는 지시문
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

### Python 세션 어댑터를 쓰던 게임

0.6.0까지는 Python 클래스(`CodexPersistentSession`, `GrokPersistentSession`)로 세션을 직접 다루는 길이 함께 있었습니다. 지금은 저장소에 없고 옛 소스는 `v0.6.0` 태그의 `src/game_runtime_*_session.py`에 있습니다. `agent` 실행 방식은 그 클래스를 Rust로 옮긴 것(`rust/src/provider/`)이고, 달라진 점은 아래와 같습니다.

- 게임 쪽 Python 스크립트가 세션을 직접 부르는 대신, 게임이 대기 목록에 일을 쌓고 exe가 가져갑니다.
- 턴 도중 죽은 Codex가 인사 없이 다시 떠 있으면 그 프로세스를 쓰지 않고, 다시 띄워 인사한 뒤 저장된 대화를 잇습니다.
- 답 형식을 정하지 않은 일에는 Codex에 `outputSchema`를 보내지 않습니다.
- 요청마다 Grok을 새로 띄우는 `grok -p` 방식은 없습니다.
- 그 뒤에 바뀐 파일·설정 이름과 Grok을 켜는 조건은 [`CHANGELOG.md`](CHANGELOG.md)에 있습니다.

---

## English

How a game hands work to a signed-in AI program (provider CLI) and gets the answer back. It is done with the executable's `agent` mode (since 0.7.0), which supports Codex, Grok Build, Claude Code and the Antigravity CLI. It is one executable and needs no Python.

The Python session adapters that the repository carried through 0.6.0 were removed. What changed is listed below, under [For games that used the Python session adapters](#for-games-that-used-the-python-session-adapters).

The game remains responsible for prompt construction, JSON Schemas, turn validation, authoritative state changes, and deciding whether to start the executable again. This repository owns starting and ending the provider CLI, native session ID persistence, side-conversation isolation, deadlines and interruption, and reporting failures as codes. It contains no game-specific prompts, scenario data, or authority rules.

### `agent` mode

```text
game code ─ TryEnqueue ─▶ GameRuntimeAgentQueue ◀─ asks every 0.5 s ─────────── exe (agent) ─▶ Codex, Grok, Claude, Antigravity
game code ◀─ onReply ──── GameRuntimeAgentQueue ◀─ answer · failure · progress ─ exe (agent) ◀─ Codex, Grok, Claude, Antigravity
```

The game only queues work in [`GameRuntimeAgentQueue`](examples/unity/README.md#work-handed-to-an-ai). The executable takes one piece at a time, sends it to the AI program named in the settings file (Codex, Grok or Claude) and puts the answer in.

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
- Grok is started only with a dedicated profile that turns skills and tools off. See [Using Grok](#using-grok) below.
- Claude is started only with tools off and without the user's configuration. See [Using Claude](#using-claude) below.
- Antigravity is started in a working folder that holds nothing but a hook file refusing every tool call. See [Using Antigravity](#using-antigravity) below.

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
| `providers.claude.command` | The Claude Code program. Looked up the same way as Codex | `claude` in `PATH` |
| `providers.claude.model` | Model name. Required | none |
| `providers.claude.reasoningEffort` | Reasoning effort. Left empty, it is not passed | none |
| `providers.claude.systemPrompt` | Base instructions given to Claude | the module's default instructions |
| `providers.antigravity.command` | The Antigravity CLI program. Looked up the same way as Codex | `agy` in `PATH` |
| `providers.antigravity.model` | Model name. Required | none |
| `providers.antigravity.reasoningEffort` | Reasoning effort. Left empty, it is not touched | none |
| `providers.antigravity.systemPrompt` | Instructions appended to Antigravity's own base instructions | the module's default instructions |
| `defaultProvider` | Provider (`codex`, `grok`, `claude` or `antigravity`) for kinds that name none. Omit it when `providers` lists exactly one | the only one |
| `kinds.<name>` | One entry per name the game sends as `Kind`. At least one is required | none |
| `kinds.<name>.provider` | Provider for this kind | `defaultProvider` |
| `kinds.<name>.conversation` | Conversation name. `primary` is the conversation that continues | `primary` |
| `kinds.<name>.stateless` | When true, each piece of work opens a new conversation and discards it. Not allowed with `primary` or with Grok | `false` |
| `kinds.<name>.timeoutSeconds` | How long to wait for the provider's answer, in seconds. 10 to 3600 | 105 |
| `kinds.<name>.outputSchemaFile` | JSON Schema file the answer must follow. A relative path inside the folder of the settings file | none |
| `kinds.<name>.model`, `kinds.<name>.reasoningEffort` | Model and reasoning effort for this kind only | the `providers` values |

An unknown field or a wrong value stops the start: the executable writes the reason to standard error and exits with code 1. One conversation name cannot be `stateless` in one kind and kept in another.

When `command` is a `.cmd` or `.bat` file it runs through `cmd.exe`. Arguments are written so that `cmd.exe` passes them on unchanged instead of reading them as commands, and an argument with a line break or NUL cannot be passed safely and is refused. Prompts and Antigravity's instructions go over standard input and Claude's instructions are handed over in a file, so they are not affected.

#### Values per request

| `AgentRequest` field | Meaning |
|---|---|
| `Kind` | A name listed under `kinds`. Otherwise the work is closed with `kind_unknown` |
| `Scope` | A sub-folder of the state folder that separates conversations and logs (for example `scenario/slot_1`). Parts use letters, digits, `_`, `-` and `.` and are separated by `/`. `..`, an absolute path or a backslash gives `scope_invalid`. When the scope changes, Codex closes its conversation and opens the one for the new scope; Grok keeps running and only switches the conversation; Claude is ended and started again on the conversation of the new scope |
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

Values are chosen in the order `Options`, `kinds`, `providers`. The `model` and `reasoningEffort` written on a kind belong to that kind's provider, though: when `provider` in `Options` chooses a different provider, they are not used and the chosen provider's values under `providers` are. `seedHistory` and `forkThrough` are for Codex only.

#### Answers and failures

- The executable takes one JSON object out of the AI's answer and returns its text as `reply.Result`. Without a JSON object the work fails with `generation_failed`, so ask for JSON in the prompt.
- `reply.Meta` is JSON text with `provider`, `conversation`, `sessionId`, `turnId` (Codex primary conversation only), `model` and `confirmedModel`. Keep `sessionId` and `turnId` to use `forkThrough` later.
- Text being written arrives through `AgentRequest.OnProgress`, for the primary conversation only.

| Code | Meaning |
|---|---|
| `kind_unknown`, `options_invalid`, `scope_invalid` | The request is wrong. Only that work is closed and no provider is started for it |
| `provider_authentication_required` | The provider CLI is not signed in |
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
    "grok": { "command": "grok", "systemPrompt": "Answer only what this game asks for." }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 150 }
  }
}
```

When the settings file lists `providers.grok`, work of that kind is sent to Grok.

- The executable starts Grok with a dedicated runtime profile that turns off skills, tools, MCP and project instructions. Before starting, it runs `grok inspect --json` and does not start when an MCP server, project instruction or LSP server is active. Hooks and plugins in the user's Grok home do not stop the start. The conversation-record check below still proves that no plugin skill or tool reached the model, but a hook is not kept from running.
- Before a turn is sent and after the answer arrives, the executable checks in the record Grok left for that conversation that the dedicated profile was really applied. Without that proof the request is not sent, and an answer that already arrived is dropped (`generation_failed`).
- The user signs in to Grok beforehand. The executable never asks Grok to sign in and never reads or copies `auth.json`. The Grok home that holds the sign-in is chosen from the environment variables `GAME_RUNTIME_GROK_SOURCE_HOME`, then `GROK_HOME`, then `.grok` in the user folder.
- One Grok process is kept (`grok agent … stdio`) and turns continue the same conversation. When `Scope` changes, Grok keeps running and only the conversation is switched.
- `seedHistory` and `forkThrough` exist for Codex only, and `stateless` for Codex, Claude and Antigravity. With Grok, the settings file is refused at start and a request is closed with `options_invalid`.
- Text being written (`OnProgress`) does not arrive from Grok. `reply.Meta` has no `turnId` and carries `confirmedReasoningEffort`.

#### Using Claude

```json
{
  "providers": {
    "claude": { "command": "claude", "model": "claude-sonnet-5-6", "reasoningEffort": "low" }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 60 }
  }
}
```

When the settings file lists `providers.claude`, work of that kind is sent to Claude Code. `model` is required.

- The executable keeps Claude running (`claude -p --input-format stream-json --output-format stream-json`) and turns continue the same conversation. Claude is not started per request.
- Every start turns all tools off (`--tools ""`), leaves out the MCP servers, hooks, skills, plugins and instruction files of the user's configuration (`--strict-mcp-config`, `--safe-mode`, `--disable-slash-commands`) and turns permission prompts off (`--permission-prompts none`). Neither the settings file nor a request can change that.
- On every turn the executable checks, in the list Claude reports first, that no tool and no MCP server is present. When one is present, when the list is missing, or when Claude asks whether it may do something, the turn is stopped and the answer is not accepted (`generation_failed`). That hooks, skills and instruction files are off is left to the arguments above and is not checked separately.
- The user signs in to Claude beforehand. The executable never asks Claude to sign in and never reads or copies Claude's sign-in files. Claude is started with the environment the executable inherited, so it uses the same sign-in as `claude` started from a terminal with that environment.
- One Claude process is one conversation. So one Claude is kept per conversation name, four at most at a time. Beyond that the one unused for the longest time is ended, and it is started again on the same conversation when needed. On the machine it was checked on, one running Claude used about 155 MB of memory.
- The ID of the primary conversation is stored after its first proper answer. When the executable is started again, that conversation is resumed (`--resume`). Claude stores conversations in its own home folder per working folder, so after the state folder is moved Claude cannot find the conversation and the work fails. The stored ID is kept then too. Conversations with other names continue only while the executable runs.
- A `stateless` kind starts a Claude that stores nothing for each piece of work and ends it after the turn (`--no-session-persistence`). It is slower by the start-up time.
- When `Scope` changes, every running Claude is ended and started again on the conversation of that scope. When the model or the reasoning effort differs from the previous request, the Claude of that conversation is ended and started again on the same conversation.
- The instructions (`systemPrompt`) are written to `claude-system-prompt.txt` in the scope folder and handed to Claude when it starts.
- With an `outputSchema`, the schema is appended to the prompt; without one, a single line asking for a JSON object is appended. The executable takes a JSON object out of the answer and does not check it against the schema.
- `seedHistory` and `forkThrough` do not exist for Claude. A request that uses them is closed with `options_invalid`.
- Text being written (`OnProgress`) arrives for the primary conversation only. `reply.Meta` has no `turnId`.
- Checked with Claude Code 2.1.357.

#### Using Antigravity

```json
{
  "providers": {
    "antigravity": { "command": "agy", "model": "gemini-4-hydrogen", "reasoningEffort": "low" }
  },
  "kinds": {
    "turn": { "timeoutSeconds": 60 }
  }
}
```

When the settings file lists `providers.antigravity`, work of that kind is sent to the Antigravity CLI (`agy`). `model` is required. `agy models` lists the names.

- The executable keeps one Antigravity process running (`agy acp`) and turns continue the same conversation. There is one process however many conversation names there are and whenever `Scope` changes; only the conversation is switched. On the machine it was checked on it used 190 to 240 MB of memory.
- Antigravity has no argument that starts it without tools. So the executable starts it in a working folder (`<state folder>/connection/antigravity-workspace`) that holds a single hook file (`.agents/hooks.json`) refusing every tool call. Antigravity reads files such as `AGENTS.md` in its working folder as instructions, so it is not started when that folder holds any other file or folder. A hook file whose content was changed is written again before the start.
- A hook that breaks lets the tool through. So on every turn the executable watches the tool calls Antigravity reports. When a tool ran to completion, or a tool call was never reported as refused, Antigravity is ended and the answer is not accepted (`generation_failed`). An approval Antigravity asks for is answered with a refusal. Neither the settings file nor a request can change that.
- MCP servers, plugins and user hooks the user registered with Antigravity cannot be turned off by the executable. The refusal was checked with Antigravity's built-in tools (reading a file, running a command, searching the web) and not with the tools of a registered MCP server. A user hook runs as it would in any Antigravity session.
- The instructions (`systemPrompt`) are appended to Antigravity's own base instructions. Those cannot be left out, so they are sent with every turn (about 13 thousand input tokens with the version checked).
- The user signs in beforehand (`agy login`). The executable never asks Antigravity to sign in and never reads or copies its sign-in files. Antigravity is started with the environment the executable inherited.
- The model and the reasoning effort are chosen per conversation (`session/set_config_option`). A name Antigravity does not know closes the request with `model_rejected`, and a reported value that differs from the chosen one closes it with `generation_failed`, both before a prompt is sent. With `reasoningEffort` left empty, Antigravity runs with its default for that model.
- The ID of the primary conversation is stored after its first proper answer. When the executable is started again, that conversation is loaded (`session/load`) and the model and reasoning effort are set again. When Antigravity cannot find the conversation the work fails and the stored ID is kept. Conversations with other names continue only while the executable runs.
- Antigravity stores conversations in its own folder in the user's home. They cannot be moved into the state folder. A `stateless` kind opens a conversation for each piece of work and closes it after the turn. Closing does not remove the files Antigravity stored for it (about 0.5 MB per conversation with the version checked). The executable does not delete them; the user removes them with `agy conversations clean`.
- Withdrawn work and work past its deadline are cancelled (`session/cancel`). When Antigravity confirms within 3 seconds it stays running for the next request; otherwise it is ended.
- With an `outputSchema`, the schema is appended to the prompt; without one, a single line asking for a JSON object is appended. The executable takes a JSON object out of the answer and does not check it against the schema.
- `seedHistory` and `forkThrough` do not exist for Antigravity. A request that uses them is closed with `options_invalid`.
- Text being written (`OnProgress`) arrives for the primary conversation only. `reply.Meta` has no `turnId` and carries `confirmedReasoningEffort`.
- Checked with Antigravity CLI 1.6.1. With `gemini-4-hydrogen` and reasoning effort `low` it took 2.4 to 4.8 seconds from queuing work to receiving the answer (the first turn after a start and the turn that loads a stored conversation are the long ones).

#### Storage and exit codes

```text
<state folder>/
├─ agent.lock                       # one executable per state folder
├─ connection/grok-workspace/       # Grok working folder and dedicated profile, shared by every Scope
├─ connection/antigravity-workspace/.agents/hooks.json   # Antigravity working folder and the hook that refuses tools, shared by every Scope
├─ unscoped/                        # work without a Scope
│  ├─ provider_sessions.json        # the provider's conversation IDs
│  ├─ memory-stream/conversation.jsonl   # conversation log (requests and answers)
│  ├─ codex-workspace/              # Codex working folder
│  ├─ claude-workspace/             # Claude working folder
│  └─ claude-system-prompt.txt      # instructions handed to Claude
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

### For games that used the Python session adapters

Through 0.6.0 the repository also carried Python classes (`CodexPersistentSession`, `GrokPersistentSession`) for driving sessions directly. They are gone from the repository; the old sources are in `src/game_runtime_*_session.py` at the `v0.6.0` tag. The `agent` mode is a Rust port of those classes (`rust/src/provider/`). It differs as follows.

- Instead of a game-side Python script calling a session, the game queues work and the executable takes it.
- When a Codex that died during a turn has been started again without a handshake, that process is not used: Codex is started again, greeted, and the stored conversation is resumed.
- Work that names no answer format sends no `outputSchema` to Codex.
- The `grok -p` transport that starts Grok per request does not exist.
- File and profile names that changed afterwards, and the conditions for starting Grok, are in [`CHANGELOG.md`](CHANGELOG.md).
