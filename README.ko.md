# GameRuntimeMcpHost

[English README](README.md)

명시적으로 허용한 게임 런타임 명령을 MCP 호환 AI Client에 제공하는 의존성 없는 stdio Host.

```text
MCP Client
  -> stdio
  -> GameRuntimeMcpHost
  -> 127.0.0.1 HTTP RPC + Session별 Token
  -> 게임 소유 Runtime Adapter
```

Host의 책임은 전송과 공개 Tool 입력 검증. 합법 행동 판정, 권한, 게임 규칙, 권위 상태 변경은 게임 소유 Adapter의 책임.

## 구성

| 부품 | 위치 | 용도 |
|---|---|---|
| MCP Host | `rust/` → `game-runtime-mcp-host.exe` | AI Client와 게임 사이의 Host. 실행 파일 하나, Windows x64, Python 불필요 |
| `agent` 실행 방식 | 같은 실행 파일 (`game-runtime-mcp-host.exe agent …`) | 게임이 쌓아 둔 일을 Codex나 Grok에 보내고 답을 게임에 돌려주는 쪽. 0.7.0부터, Python 불필요 |
| 외부 Agent Session Adapter | `src/game_runtime_*_session.py` | 게임 쪽 Python 스크립트가 Codex·Grok을 직접 부를 때 쓰는 쪽. Python 3.10+ 필요 |

- 0.6.0까지는 Python Host(`src/game_runtime_mcp_host.py`)가 함께 있었다. 그 뒤로 MCP Host는 실행 파일만 제공한다. Python Host의 소스는 `v0.6.0` 태그에 있다
- 실행 파일의 답은 굳혀 둔 답(`tests/parity/expected_records.txt`)과 견줘 확인한다. `cargo test`가 한다
- 받기·빌드·등록 예·검증 방법: [`docs/NATIVE_HOST.ko.md`](docs/NATIVE_HOST.ko.md)
- 실행 파일에 들어가는 것: MCP Host(전송, Tool 입력 검증, Session 탐색·선택·기억)와 `agent` 실행 방식
- 실행 파일에 들어가지 않는 것: 외부 Agent Session Adapter와 그것을 쓰는 게임 쪽 스크립트

## 요구사항

- Windows x64 (MCP Host 실행 파일)
- Python 3.10+ (외부 Agent Session Adapter와 테스트 도구를 쓸 때만)
- MCP 호환 Client
- Session Descriptor 생성과 RPC 계약 처리가 가능한 게임 Runtime Adapter
- Host와 Runtime의 동일 PC 실행

## 설치

MCP Host는 GitHub Release의 `game-runtime-mcp-host.exe`를 받거나 직접 빌드한다.

```powershell
git clone https://github.com/ILcrowe/GameRuntimeMcpHost.git
cd GameRuntimeMcpHost\rust
cargo build --release
# rust\target\release\game-runtime-mcp-host.exe
```

외부 Agent Session Adapter(Python)를 쓸 때만:

```powershell
python -m pip install -e .
```

검증:

```powershell
.\rust\target\release\game-runtime-mcp-host.exe --help
python -m unittest discover -s tests -v
```

## 빠른 시작

아래 예의 `game-runtime-mcp-host`는 실행 파일(`game-runtime-mcp-host.exe`)이다. PATH에 없으면 전체 경로로 적는다.

명시적 Session 파일:

```powershell
game-runtime-mcp-host `
  --session-file C:\path\to\runtime-session.json `
  --tools-file C:\path\to\tools.json
```

`LocalLow` 자동 탐색:

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file examples\unity\game-runtime.tools.json
```

`LocalLow/<회사>/<제품>` 바로 아래(Unity `Application.persistentDataPath`)를 먼저 확인하고, 조건에 맞는 Session이 거기에 없을 때만 `LocalLow` 전체 검색.

Host 선실행 지원. Runtime 재시작 뒤 다음 Tool 호출에서 최신 Session 재탐색. 찾은 Session은 Descriptor가 바뀌거나 호출이 실패할 때까지 기억. 호출 실패는 연결·HTTP 오류이며, Runtime의 `ok=false` 응답은 해당 없음.

## Tool 입력 검증

`tools/call` 인자를 Runtime에 전달하기 전에 Manifest `inputSchema` 검사.

```text
잘못된 자료형
필수 인자 누락
허용되지 않은 인자
범위·길이 초과
anyOf 불일치
-> JSON-RPC -32602
-> Runtime RPC 호출 없음
```

지원하지 않는 Schema Keyword는 Host 시작 시 오류. 제약의 조용한 무시 금지.

상세: [`docs/TOOL_INPUT_VALIDATION.ko.md`](docs/TOOL_INPUT_VALIDATION.ko.md)

## 다중 Runtime 선택

같은 제품의 Client·Server·Player를 여러 개 실행할 때 선택자 사용.

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product ExampleGame `
  --session-instance client-01 `
  --session-role client `
  --tools-file C:\path\to\game-runtime.tools.json
```

Wildcard가 없는 `game-runtime-mcp-session.json`은 다음을 함께 검색.

```text
game-runtime-mcp-session.json
game-runtime-mcp-session-*.json
```

선택자가 없으면 탐색할 때 Product가 일치하는 가장 최근 Session 선택. `LocalLow/<회사>/<제품>` 바로 아래에 일치하는 Session이 있으면 다른 깊이의 Session은 더 최근이어도 선택 안 함. 선택한 뒤에는 Descriptor가 바뀌거나 호출이 실패할 때까지 유지.

상세: [`docs/MULTI_RUNTIME_SELECTION.ko.md`](docs/MULTI_RUNTIME_SELECTION.ko.md)

## Unity 통합 샘플

[게임 내부 가상 마우스와 키보드 사용법](examples/unity/README.ko.md#게임-내부-가상-입력)에서 개발용 입력 설정과 기존 진단 도구를 함께 쓰는 방법을 확인할 수 있습니다.

하나의 공통 Bridge에 범용 진단과 등록형 게임 명령을 결합한 샘플:

```text
examples/unity/
├─ Runtime/
│  ├─ GameRuntimeMcpBridge.cs
│  ├─ GameRuntimeInputHandler.cs
│  ├─ GameRuntimeAgentQueue.cs
│  ├─ GameRuntimeAgentHost.cs
│  ├─ SampleGameRuntimeHandler.cs
│  └─ SampleRuntimeMcpInteractable.cs
├─ Tests/
│  └─ GameRuntimeMcpTests.cs
├─ runtime-input.tools.json
├─ runtime-agent.tools.json
└─ game-runtime.tools.json
```

역할:

- `GameRuntimeMcpBridge`: Session·Token·Loopback Listener·Main Thread Queue·Command Registry·범용 진단
- `GameRuntimeAgentQueue`: 게임이 AI에게 맡길 일의 대기 목록과 묻기·답 넣기 명령(선택). [사용법](examples/unity/README.ko.md#ai에게-맡길-일)
- `GameRuntimeAgentHost`: 플레이가 시작될 때 실행 파일을 `agent` 방식으로 창 없이 켜고 끝날 때 끄는 구성 요소(선택, Windows). [사용법](examples/unity/README.ko.md#exe를-켜-두기)
- `SampleGameRuntimeHandler`: 상태·주변·이동·상호작용·채팅
- `SampleRuntimeMcpInteractable`: Inspector 부착형 상호작용 예제
- `game-runtime.tools.json`: MCP Tool Schema와 내부 RPC Command 매핑
- `GameRuntimeMcpTests`: 연결·진단·게임 행동 PlayMode 왕복

상세: [`examples/unity/README.ko.md`](examples/unity/README.ko.md)

## 범용 런타임 진단

| MCP Tool | 역할 |
|---|---|
| `runtime_status` | Runtime·Process·Scene 상태 |
| `runtime_build_info` | Build·Version·Platform·Backend 식별 |
| `runtime_logs_read` | 제한형 증분 Log |
| `runtime_metrics_snapshot` | 단일 성능 Snapshot |
| `runtime_capture_screenshot` | 파일 없이 답에 실어 보내는 화면 Capture |

게임별 명령 대체 금지. Runtime 임의 C# 실행 미포함.

진단 계약: [`docs/RUNTIME_DIAGNOSTICS.ko.md`](docs/RUNTIME_DIAGNOSTICS.ko.md)

## 게임 플레이 Tool

| MCP Tool | Unity RPC |
|---|---|
| `get_game_state` | `game.get_state` |
| `get_surroundings` | `game.get_surroundings` |
| `player_move_to` | `player.move_to` |
| `player_interact` | `player.interact` |
| `send_in_game_chat` | `chat.send` |

확장 방식:

```text
기능군 Handler
-> GameRuntimeMcpBridge.Bind(...)
-> RegisterAll(owner, ...)
-> 게임 소유 Service 호출
-> RuntimeCommandResult.Ok / Fail
-> OnDisable에서 UnregisterAll(owner)
```

## Agent Skill

낮은 추론량용 Skill:

```text
skills/game-runtime-mcp-host/
```

고정 순서:

```text
대상 판별
-> 다중 Session이면 Instance·Role 고정
-> runtime_status
-> 필요 시 runtime_build_info
-> 정확한 게임 소유 Tool
-> 결과·상태 재조회
-> 필요한 진단만 추가
```

프로젝트 로컬 설치:

```powershell
& "C:\path\to\GameRuntimeMcpHost\skills\install-codex.ps1" `
  -TargetProject "C:\path\to\YourUnityProject"
```

설치 위치:

```text
<YourUnityProject>/.agents/skills/game-runtime-mcp-host/
```

설치본은 복사본이라 모듈을 갱신해도 그대로. Skill 문서가 바뀐 뒤에는 같은 명령으로 다시 설치.

MCP 등록은 호출 가능한 Tool 제공. Skill은 선택·재시도·검증 절차 제공.

## 게임이 AI에게 일을 맡기는 두 길

| 길 | 필요한 것 | 붙는 AI 프로그램 |
|---|---|---|
| `agent` 실행 방식 (0.7.0부터) | 실행 파일과 설정 파일 하나 | Codex, Grok |
| 외부 Agent Session Adapter | Python 3.10+와 게임 쪽 Python 스크립트 | Codex, Grok |

`agent` 실행 방식:

```text
게임 코드 -> GameRuntimeAgentQueue(게임 안 대기 목록) <- game-runtime-mcp-host.exe agent -> Codex 또는 Grok
```

- 게임은 `GameRuntimeAgentQueue.TryEnqueue`로 일을 쌓고 답을 콜백으로 받음
- 실행 파일은 게임에 붙어 일을 가져가 설정 파일에 적힌 AI 프로그램(Codex 또는 Grok)에 보내고 답·실패·쓰는 중인 글을 대기 목록에 넣음
- Grok은 플레이어가 허락한 기록(`grok-consent.json`)이 있어야 켬: [Grok을 쓸 때](EXTERNAL_AGENT_SESSIONS.md#grok을-쓸-때)
- Unity에서는 `GameRuntimeAgentHost`가 실행 파일을 켜고 끔: [exe를 켜 두기](examples/unity/README.ko.md#exe를-켜-두기)
- 설정 파일 견본: [`examples/agent-settings.example.json`](examples/agent-settings.example.json)
- 진짜 Codex·Grok과 실제 게임에 붙여서는 아직 돌려 보지 않음. 확인은 가짜 AI 프로그램과 Unity PlayMode 테스트까지

## 외부 Agent Session Adapter

0.4 기능:

- `CodexPersistentSession`: Codex app-server 1개, Primary Thread 1개, 격리 Utility Thread
- `GrokHeadlessSession`: Grok 세션의 공통 기반. 0.4부터 단독 실행은 거절
- `GrokPersistentSession`(`game_runtime_grok_acp_session`): Grok ACP 자식 프로세스 1개 유지, 저장 범위별 대화 연속성
- `JsonRpcStdioClient`
- `ProviderSessionDescriptor`
- `AppendOnlyConversationStream`

소비 게임의 책임:

```text
Prompt
JSON Schema
대화 규칙
권위 상태 변경
```

공용 모듈의 책임:

```text
Provider Process 전송
Native Session 연속성
```

상세: [`EXTERNAL_AGENT_SESSIONS.md`](EXTERNAL_AGENT_SESSIONS.md)

## MCP Client 설정

일반 stdio 등록:

```json
{
  "mcpServers": {
    "game_runtime": {
      "command": "C:/path/to/game-runtime-mcp-host.exe",
      "args": [
        "--session-name",
        "game-runtime-mcp-session.json",
        "--session-product",
        "UnityGameRuntime",
        "--tools-file",
        "C:/path/to/GameRuntimeMcpHost/examples/unity/game-runtime.tools.json"
      ]
    }
  }
}
```

Codex 등록:

```powershell
codex mcp add game_runtime `
  -- C:\path\to\game-runtime-mcp-host.exe `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file C:\path\to\GameRuntimeMcpHost\examples\unity\game-runtime.tools.json
```

등록·Skill 변경 뒤 새 Client Session.

Host 갱신(`git pull`, 실행 파일 교체) 뒤에도 이미 떠 있는 Host 프로세스는 갱신 전 코드로 동작. MCP Client에서 서버 재연결 또는 Client 재시작. Client 여러 개가 각자 Host를 띄웠으면 각각 재연결.

## Session Descriptor

게임 소유 Adapter가 `Application.persistentDataPath` 등에 게시하는 계약:

```json
{
  "protocolVersion": 1,
  "endpoint": "http://127.0.0.1:18765/",
  "token": "per-session-secret",
  "tokenHeader": "X-Game-Runtime-Token",
  "rpcPath": "/rpc",
  "product": "UnityGameRuntime",
  "processId": 1234,
  "instanceId": "client-01",
  "role": "client"
}
```

`instanceId`·`role`은 선택형 식별 메타데이터.

제약:

- 숫자형 Loopback Endpoint (`http://127.0.0.1:<포트>/` 또는 `https://127.0.0.1:<포트>/`): 포트는 숫자만으로 적은 0~65535
- `https` Endpoint는 Descriptor에 `tlsCertificateSha256`(Adapter TLS 인증서 DER의 SHA-256, 16진수 64자리)을 함께 게시. Host는 TLS 1.2(ECDHE + AES-GCM)로 연결하고 인증서를 이 지문으로만 확인. 지문이 없거나 다르면 요청을 보내지 않음. 실행 파일은 Windows 10 1809 이상. `examples/unity`의 샘플 Adapter는 http로 게시
- 실행별 Token
- Token의 Log·MCP 응답 노출 금지
- Token 확인은 명령 처리보다 먼저, HTTP 401은 Token 불일치에만 사용. Host는 401을 실행 전 거절로 보고 다른 Session으로 1회 재전송 가능
- Runtime 응답은 호출 하나에 64 MiB 이하. 넘으면 Host가 Tool 오류로 답함
- 자동 탐색 대상은 `LocalLow/<회사>/<제품>` 바로 아래 게시 권장. 다른 깊이의 Descriptor는 그 자리에 조건에 맞는 것이 없을 때 `LocalLow` 전체 검색으로 탐색

## Tool Manifest

| Manifest | 용도 |
|---|---|
| [`examples/tools.example.json`](examples/tools.example.json) | 최소 범용 계약 |
| [`examples/runtime-diagnostics.tools.json`](examples/runtime-diagnostics.tools.json) | 진단 전용 계약 예시 |
| [`examples/unity/game-runtime.tools.json`](examples/unity/game-runtime.tools.json) | Unity 통합 진단·게임 플레이 샘플 |
| [`examples/unity/runtime-agent.tools.json`](examples/unity/runtime-agent.tools.json) | 게임이 AI에게 맡길 일을 묻고 답하는 선택 도구 |

게임 하나에만 쓰는 Manifest는 그 게임 프로젝트에 둔다.

`clientName`은 관측 메타데이터. 권한 수단 아님.

## 환경 변수

| 환경 변수 | 명령행 옵션 |
|---|---|
| `GAME_RUNTIME_MCP_SESSION` | `--session-file` |
| `GAME_RUNTIME_MCP_SESSION_NAME` | `--session-name` |
| `GAME_RUNTIME_MCP_SESSION_PRODUCT` | `--session-product` |
| `GAME_RUNTIME_MCP_SESSION_INSTANCE` | `--session-instance` |
| `GAME_RUNTIME_MCP_SESSION_ROLE` | `--session-role` |
| `GAME_RUNTIME_MCP_TOOLS` | `--tools-file` |
| `GAME_RUNTIME_GROK_SOURCE_HOME` | 그대로 사용할 기존 Grok 홈(기본값 `GROK_HOME`, 없으면 `~/.grok`) |

명령행 값 우선.

## 자동 테스트

GitHub Actions:

```text
Windows
Python 3.10
compileall
unittest discover

Windows
Python 3.12.0 (굳힌 답 검사의 Python 도구를 돌리는 판)
cargo test (실행 파일의 답을 굳혀 둔 답과 비교하는 검사, Unity 견본의 코드·명령 목록·문서 대조 포함)
cargo build
Python 도구로 같은 비교
```

로컬:

```powershell
cd rust
cargo test --release
cd ..
python -m compileall -q src tests
python -m unittest discover -s tests -v
```

`cargo test`가 실행 파일과 Unity 견본을 본다. `unittest discover`는 외부 Agent Session Adapter(Python)의 테스트와 `tests/parity`를 돌리고, 실행 파일을 빌드하지 않았으면 `tests/parity`를 건너뛴다. 단일 실행 파일 검증: [`docs/NATIVE_HOST.ko.md`](docs/NATIVE_HOST.ko.md#검증)

## 문제 해결

| 증상 | 확인 |
|---|---|
| Tool 미노출 | Manifest JSON, Host 등록 경로, 새 Client Session |
| Host 갱신 뒤에도 이전 동작 | 떠 있는 Host 프로세스가 갱신 전 코드. MCP 서버 재연결 또는 Client 재시작 |
| Tool 인자 거부 | `inputSchema`, 필수 인자, 자료형, 범위, 미정의 인자 |
| Runtime Session 없음 | 게임 실행, Session Name, Product, Instance, Role |
| 잘못된 Player 연결 | `--session-instance`, `--session-role`, `runtime_status` |
| Connection Refused | Runtime Listener, 최신 Descriptor Port |
| Endpoint 거부 | `http://` 주소, `127.0.0.1` 또는 `::1`, 숫자만으로 적은 포트 |
| 다른 PC의 Runtime 연결 | 미지원. Host와 Runtime의 동일 PC 실행 |
| Runtime 응답 상한 초과 | 호출 하나의 응답을 64 MiB 이하로. 상태를 바꾸는 Tool이면 재호출 전에 읽기 Tool로 실행 여부 확인 |
| 인증 실패 | Runtime 재시작 여부, 읽기 Tool 재호출을 통한 최신 Token 재로딩 |
| 진단 비활성 | Bridge의 `Enable Diagnostics` |
| 한글 깨짐 | `python -X utf8`, `PYTHONIOENCODING=utf-8`, `PYTHONUTF8=1` |
| Grok 개인 설정 상속 | `GrokPersistentSession`의 전용 실행 프로필, 작업 폴더 안의 전용 사용자 홈 |

## 범위

포함:

```text
MCP initialize / ping / tools
Tool 입력 Schema 검증
Localhost RPC
Token 전달
Bounded Timeout
Session 재탐색
다중 Runtime 선택
Unity 통합 샘플
범용 Runtime 진단
Provider Session 전송
```

제외:

```text
Runtime 임의 C# 실행
Remote Bind
게임 파일 접근
Provider SDK 직접 호출
게임별 Prompt
게임 규칙 검증
```

## A/B 테스트

동일 게임 요청 기준:

```text
낮은 추론량
vs
높은 추론량
```

비교 항목:

```text
Tool 선택
호출 수
존재하지 않는 Tool 생성
상태 변경 전 조회
상태 변경 후 재검증
Timeout 뒤 비멱등 재호출
최종 상태 일치
```

## 기여·보안

- 기여: [`CONTRIBUTING.md`](CONTRIBUTING.md)
- 보안: [`SECURITY.md`](SECURITY.md)
- License: MIT
