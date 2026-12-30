# Unity 런타임 MCP 통합 샘플

[English guide](README.md)

실행 중인 Unity Player와 `GameRuntimeMcpHost`를 연결하고, 범용 진단과 게임 플레이 명령을 하나의 Bridge에서 제공하는 샘플. 패키지로 참조하거나 복사해 사용.

원본 설계의 핵심 구조 유지: LLM Client → MCP Host → 로컬 HTTP RPC → Unity 메인 스레드 → 게임 로직.

## 전체 구조

```text
MCP Client
  -> stdio JSON-RPC
  -> GameRuntimeMcpHost
  -> HTTP POST 127.0.0.1:{port}/rpc + Session Token
  -> GameRuntimeMcpBridge
     ├─ 시스템 명령과 범용 진단
     └─ 등록된 게임 명령
          -> SampleGameRuntimeHandler
```

## 파일 구성

```text
examples/unity/
├─ README.ko.md
├─ README.md
├─ game-runtime.tools.json
├─ runtime-input.tools.json
├─ runtime-agent.tools.json
│
├─ Runtime/
│  ├─ GameRuntimeMcpBridge.cs
│  ├─ GameRuntimeMcpBridgeTransport.cs
│  ├─ GameRuntimeInputHandler.cs
│  ├─ GameRuntimeAgentQueue.cs
│  ├─ GameRuntimeAgentHost.cs
│  ├─ GameRuntimeAgentSettingsFile.cs
│  ├─ SampleGameRuntimeHandler.cs
│  ├─ SampleRuntimeMcpInteractable.cs
│  ├─ lLCroweTool.GameRuntimeMcpHost.UnitySample.asmdef
│  └─ UI/
│     ├─ GameRuntimeAgentPanel.prefab
│     ├─ GameRuntimeAgentPanel.cs
│     ├─ GameRuntimeAgentPanel.uxml
│     ├─ GameRuntimeAgentPanel.uss
│     ├─ GameRuntimeAgentPanel.tss
│     └─ GameRuntimeAgentPanelSettings.asset
│
└─ Tests/
   ├─ GameRuntimeMcpTests.cs
   └─ lLCroweTool.GameRuntimeMcpHost.UnitySample.Tests.asmdef
```

### 역할

| 파일 | 역할 |
|---|---|
| `GameRuntimeMcpBridge.cs` | 세션·토큰·Loopback Listener·메인 스레드 큐·명령 Registry·범용 진단 |
| `GameRuntimeAgentQueue.cs` | 게임이 AI에게 맡길 일의 대기 목록과 묻기·답 넣기 명령(선택) |
| `GameRuntimeAgentHost.cs` | 플레이가 시작될 때 호스트 exe를 `agent` 방식으로 켜고 끝날 때 끄기(선택) |
| `GameRuntimeAgentSettingsFile.cs` | 설정 파일에 적힌 AI 프로그램 이름과 모델만 읽기(화면에 보일 때 씀) |
| `UI/GameRuntimeAgentPanel.*` | 게임 안에서 AI 프로그램과 모델을 고르고 exe를 켜고 끄는 견본 화면(선택, UI Toolkit) |
| `SampleGameRuntimeHandler.cs` | 게임 상태·주변 조회·이동·상호작용·채팅 |
| `SampleRuntimeMcpInteractable.cs` | Inspector에서 바로 붙이는 최소 상호작용 샘플 |
| `game-runtime.tools.json` | MCP Tool 이름·입력 Schema·Unity RPC 명령 매핑 |
| `GameRuntimeMcpTests.cs` | 연결·진단·게임 행동 PlayMode 왕복 검증 |

`SampleRuntimeMcpInteractable`만 별도 파일 유지. Unity Inspector에서 붙일 수 있는 `MonoBehaviour`는 파일 이름과 클래스 이름 일치가 필요한 구조이기 때문.

## Scene 구성

```text
Boot Scene
├─ RuntimeServices
│  └─ GameRuntimeMcpBridge
│
├─ ControlledEntity
│  └─ SampleGameRuntimeHandler
│
└─ Interactable
   ├─ Collider
   └─ SampleRuntimeMcpInteractable
```

### Bridge Inspector

```text
런타임 MCP
├─ Runtime MCP Enabled
├─ Persist Across Scenes
├─ Session Product Name
├─ Session File Name
├─ Preferred Port
├─ Port Search Count
├─ RPC Path
└─ Use Https

요청 제한
├─ Max Request Bytes
├─ Request Timeout Seconds
└─ Max Requests Per Frame

범용 진단
├─ Enable Diagnostics
├─ Log Capacity
├─ Message / Stack Trace 제한
├─ Diagnostics Folder Name
└─ Source Revision
```

### https로 듣기

`Use Https`를 켜면 Bridge가 `https://127.0.0.1:<포트>/`로 듣고, Session 파일에 인증서 지문(`tlsCertificateSha256`)을 함께 적는다. Host는 그 지문과 같은 인증서를 내는 서버에만 Token과 명령을 보낸다. 기본값은 꺼짐이고, 끈 채로는 예전과 같은 http로 듣는다.

- 인증서는 시작할 때마다 새로 만드는 자체 서명 인증서(RSA 2048). 개인 키는 게임 프로세스 메모리에만 두고 파일이나 Windows 인증서 저장소에 넣지 않음. 관리자 권한 불필요
- 인증서를 만드는 데 몇 초 걸림(Unity 6000.7 편집기에서 1.5~3.5초). 플레이가 멈추지 않도록 뒤에서 만들며, 그동안은 Session 파일이 없고 `IsListenerRunning`이 false. `GameRuntimeAgentHost`는 Session 파일이 생길 때까지 기다림
- 연결 하나에 요청 하나. 요청 본문 길이는 `Content-Length`로만 받음
- 암호화하지 않은 요청에는 Token이 맞아도 답하지 않음
- `IRequestObserver.OnAccepted`가 받는 `request`는 https일 때 null
- 코드로 만들 때는 `StartBridge` 전에 `bridge.UseHttps = true`
- Unity 6000.7 편집기(Mono)에서 확인. IL2CPP 빌드에서는 미확인
- Host의 https는 Windows 10 1809 이상에서만 동작

## 제공 Tool

### 시스템·진단

| MCP Tool | Unity RPC | 역할 |
|---|---|---|
| `runtime_status` | `runtime.status` | Player·프로세스·씬·Pause 상태 |
| `runtime_build_info` | `runtime.build_info` | 제품·버전·Build GUID·Platform·Backend |
| `runtime_logs_read` | `runtime.logs.read` | Sequence Cursor 기반 제한형 로그 |
| `runtime_metrics_snapshot` | `runtime.metrics.snapshot` | 현재 프레임·메모리 스냅샷 |
| `runtime_capture_screenshot` | `runtime.capture_screenshot` | 파일 없이 답에 실어 보내는 화면 캡처 |

### 게임 플레이

| MCP Tool | Unity RPC | 역할 |
|---|---|---|
| `get_game_state` | `game.get_state` | 위치·체력·목표·이동·최근 행동 |
| `get_surroundings` | `game.get_surroundings` | 주변 객체와 상호작용 대상 |
| `player_move_to` | `player.move_to` | 제한 거리 안의 X/Z 이동 |
| `player_interact` | `player.interact` | `targetId` 우선 상호작용 |
| `send_in_game_chat` | `chat.send` | 게임 소유 채팅 이벤트 전달 |

첨부안의 다섯 게임 Tool 유지.

## 설치

1. Unity 프로젝트의 `Packages/manifest.json`에 이 폴더를 패키지로 추가: `"com.llcrowe.game-runtime-mcp-host": "file:<이 저장소 경로>/examples/unity"`. 여러 프로젝트가 같은 Bridge 한 벌을 함께 사용. 다른 어셈블리 정의에서 쓰려면 `lLCroweTool.GameRuntimeMcpHost.UnitySample` 참조 추가. 패키지가 쓰는 Unity 기본 모듈(Physics·JSON Serialize·Screen Capture, 견본 화면용 UI Toolkit, 테스트용 Unity Web Request)은 패키지 의존성으로 함께 켜짐
2. 프로젝트 안에 두려면 `examples/unity/Runtime`을 `Assets/GameRuntimeMcp/Runtime`으로 복사하고, 선택적으로 `examples/unity/Tests` 복사. 이 방식에서는 위 기본 모듈을 Package Manager에서 직접 켬
3. `RuntimeServices`에 `GameRuntimeMcpBridge` 추가
4. 제어 대상에 `SampleGameRuntimeHandler` 추가
5. `Controlled Entity` 연결
6. 상호작용 대상에 Collider와 `SampleRuntimeMcpInteractable` 추가
7. Host 준비: GitHub Release의 `game-runtime-mcp-host.exe`를 받거나 `rust` 폴더에서 `cargo build --release`로 빌드 ([`docs/NATIVE_HOST.ko.md`](../../docs/NATIVE_HOST.ko.md))

## Host 실행

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file C:\path\to\GameRuntimeMcpHost\examples\unity\game-runtime.tools.json
```

Unity Play Mode 또는 Desktop Player 시작 시 `Application.persistentDataPath`에 세션 기술자 생성. Host를 먼저 실행한 경우 다음 Tool 호출에서 최신 세션 자동 탐색.

## 게임 내부 가상 입력

유니티 입력 시스템(Input System)에 가상 마우스와 키보드를 추가합니다. 게임이 장치 이벤트를 받아 처리하며 운영체제 커서 이동, 창 활성화, 버튼 콜백 직접 호출은 하지 않습니다. 기존 입력 시스템만 읽는 게임, 특정 장치만 허용하는 플레이어, 물리 장치에 고정된 입력 바인딩에서는 이벤트가 전달되지 않을 수 있습니다.

### 개발 환경 설정

1. 프로젝트에서 입력 시스템 패키지(`com.unity.inputsystem` 1.4 이상)를 활성화하고 `MCPToolSuite/Runtime/RuntimeInput` 폴더를 어셈블리 정의와 함께 설치합니다.
2. 이 샘플의 `Runtime/GameRuntimeMcpBridge.cs`와 `Runtime/GameRuntimeInputHandler.cs`를 같은 어셈블리에 둡니다. 이미 브리지를 복사해 사용 중이면 기존 브리지에 변경된 `SessionStopped` 이벤트 선언과 `StopBridge()` 마지막 호출을 반영하세요. 별도 브리지나 두 번째 수신 포트는 필요 없습니다.
3. 기존 브리지 오브젝트에 `GameRuntimeInputHandler`를 추가하고 재생합니다. 편집기와 개발 빌드(Development Build)에서만 다섯 명령이 등록됩니다. 등록 충돌이 있으면 기존 소유자를 유지하고 입력 묶음 전체를 건너뜁니다.
4. 저장소 루트에서 호스트를 실행합니다. 여러 게임이 실행 중이면 `--session-file`에 대상 세션 파일의 절대 경로를 지정하세요.

```powershell
game-runtime-mcp-host.exe --session-product UnityGameRuntime --session-name game-runtime-mcp-session.json --tools-file examples/unity/runtime-input.tools.json
```

### 기존 진단 도구와 함께 사용

호스트는 명세 파일 하나를 읽습니다. 다음 예시는 기존 진단 명세를 유지하면서 입력 명령을 더한 임시 파일을 만듭니다. 프로젝트 전용 명세를 쓴다면 첫 줄의 경로만 교체하세요. 중복 도구 이름이 있으면 호스트가 시작을 거절합니다.

```powershell
$base = Get-Content examples/runtime-diagnostics.tools.json -Raw | ConvertFrom-Json
$extra = Get-Content examples/unity/runtime-input.tools.json -Raw | ConvertFrom-Json
$base.tools = @($base.tools) + @($extra.tools)
$combined = New-TemporaryFile
$base | ConvertTo-Json -Depth 40 | Set-Content -LiteralPath $combined.FullName -Encoding utf8NoBOM
game-runtime-mcp-host.exe --session-product UnityGameRuntime --session-name game-runtime-mcp-session.json --tools-file $combined.FullName
```

### 호출 순서와 결과

| 도구 | 인자 예시 | 동작 |
|---|---|---|
| `runtime_input_status` | `{}` | 현재 장치와 실행 상태 확인 |
| `runtime_input_mouse` | `{"action":"move","x":320,"y":180}` | 화면 왼쪽 아래가 원점인 픽셀 좌표로 이동 |
| `runtime_input_mouse` | `{"action":"click","x":320,"y":180,"button":"left"}` | 이동 후 누르고 놓기. 버튼은 `left`, `right`, `middle` 중 선택 |
| `runtime_input_mouse` | `{"action":"drag","x":80,"y":90,"toX":300,"toY":200,"steps":8}` | 1~60단계로 끌어서 놓기. 기본 8단계 |
| `runtime_input_mouse` | `{"action":"scroll","x":320,"y":180,"scrollY":-120}` | 축별 −10000~10000 범위에서 `scrollX`, `scrollY` 중 하나 이상을 0 이외로 지정 |
| `runtime_input_key` | `{"action":"press","key":"Space"}` | 입력 시스템의 `Key` 이름으로 누르고 놓기 |
| `runtime_input_text` | `{"text":"안녕하세요"}` | 선택된 입력란에 문자 이벤트 전송. UTF-16 기준 1~256단위 |
| `runtime_input_text` | `{"text":"안녕하세요","uiToolkit":true}` | UI Toolkit 입력란의 문자 전달 누락 보완 |
| `runtime_input_reset` | `{}` | 대기열 취소 및 가상 장치 제거 |

`uiToolkit`은 기본적으로 꺼져 있습니다. `true`로 지정하면 가상 키보드가 문자를 수신했는데도 현재 선택한 `TextField`의 내용이 바뀌지 않은 경우에만 해당 편집기에 패널 키 이벤트로 문자를 전달합니다. 입력란 값을 직접 대입하거나 버튼 이벤트를 호출하지 않습니다.

마우스와 키보드 모두 `down`으로 누른 뒤 같은 버튼 또는 키에 `up`을 보내 해제할 수 있습니다. 마우스는 두 요청에 모두 화면 안쪽의 `x`, `y`가 필요합니다. 조합키는 `LeftShift` 누름, `A` 한 번 누르기, `LeftShift` 해제 순으로 보냅니다.

- 각 동작의 성공 응답은 접수를 뜻합니다. `runtime_input_status`에서 `busy=false`와 `pending=0`을 확인하고 다음 동작을 보냅니다. 처리 중에는 상태 조회와 초기화만 가능합니다.
- `active`는 가상 장치 존재 여부이며 `mouseId`, `keyboardId`는 장치 번호입니다. `frame`은 게임 프레임 번호, `x`, `y`는 위치, `buttons`는 눌린 마우스 버튼 비트, `keys`는 눌린 키 목록입니다. `pick`은 해당 위치에서 찾은 UI Toolkit 요소의 참고 정보입니다. 실제 동작 결과는 게임 상태로 확인하세요.
- 입력 종료 시 초기화를 호출합니다. 입력 없이 30초가 지나거나, 처리기를 비활성화하거나, 브리지 세션을 종료하면 가상 장치를 해제합니다. 호스트 프로세스만 닫으면 유휴 시간 제한까지 장치가 남을 수 있습니다.
- `unknown_command`이면 처리기 활성화와 등록 충돌을 확인합니다. `input_unavailable`이면 입력 모듈 설치와 입력 시스템 설정을 확인합니다. `input_rejected`이면 응답 메시지의 사유를 확인합니다. `INPUT_BUSY`이면 상태를 조회하고 `INPUT_TIMEOUT`이면 초기화한 뒤 다시 시작합니다.

## AI에게 맡길 일

게임이 AI에게 일을 맡기고 답을 돌려받는 선택 기능입니다. 게임은 맡길 일을 쌓아 두기만 하고, 바깥(AI나 AI를 대신 부르는 프로그램)이 "할 일 있어?"를 물어 가져간 뒤 답을 넣습니다. 지금까지의 플레이를 요약하게 하거나 상대의 다음 수를 고르게 하는 경우가 한 예입니다. 맡길 내용, 답의 형식, 프롬프트는 게임이 정하고 이 기능은 나르는 일만 합니다.

```text
게임 코드 ─ TryEnqueue ─▶ 대기 목록 ◀─ runtime_agent_pending ─ 바깥
게임 코드 ◀─ onReply ──── 대기 목록 ◀─ runtime_agent_submit · runtime_agent_fail ─ 바깥
게임 코드 ◀─ OnProgress ─ 대기 목록 ◀─ runtime_agent_progress ─ 바깥
```

### 붙이는 방법

1. 브리지 오브젝트에 `GameRuntimeAgentQueue`를 추가합니다. 추가하지 않으면 네 명령은 등록되지 않고 브리지 동작도 그대로입니다. 등록 충돌이 있으면 기존 소유자를 유지하고 이 묶음 전체를 건너뜁니다.
2. 맡긴 일을 누가 가져갈지 고릅니다.
   - 호스트 exe가 가져가 Codex에 보내게 하려면 [exe를 켜 두기](#exe를-켜-두기)를 따릅니다. 이때 아래 도구는 더하지 않아도 됩니다.
   - MCP로 붙은 AI가 직접 가져가게 하려면 호스트 명세에 `runtime-agent.tools.json`의 도구 네 개를 더합니다. 합치는 방법은 [기존 진단 도구와 함께 사용](#기존-진단-도구와-함께-사용)과 같습니다.

### 게임 코드에서 맡기기

```csharp
GameRuntimeAgentQueue queue = GameRuntimeAgentQueue.Instance;
if (queue != null &&
    queue.TryEnqueue("turn", promptText, OnAgentReply, out string requestId, out string error))
{
    // requestId를 기억해 두면 Cancel(requestId)로 거둘 수 있습니다.
}

void OnAgentReply(GameRuntimeAgentQueue.AgentReply reply)
{
    if (reply.Success)
    {
        // reply.Result를 게임이 정한 형식으로 해석
    }
    else
    {
        // reply.Code, reply.Message를 보고 게임이 대신할 방법 선택
    }
}
```

- `kind`는 일의 종류를 가르는 1~64자 이름이고 `content`는 AI가 읽을 문자열입니다. JSON으로 주고받으려면 JSON 글을 문자열로 넣습니다.
- 맡긴 일은 답, 실패 보고, 기한 지남(`deadline_exceeded`), 닫힘(`agent_queue_closed`, 구성 요소가 꺼질 때) 가운데 하나로 한 번만 `onReply`에 돌아옵니다. `Cancel`로 거둔 일은 돌아오지 않습니다.
- 기다릴 수 있는 일은 기본 64건, 내용은 한 건에 200,000자까지입니다. Inspector와 속성에서 바꿉니다.
- 기한을 주지 않으면 기다리는 시간 제한은 없습니다. 답이 늦을 때는 게임이 `Cancel`로 거두고 대신할 방법을 정합니다.
- `TryEnqueue`와 `Cancel`은 Unity 메인 스레드에서 부릅니다.

저장 범위, 기한, 옵션, 쓰는 중인 글이 필요하면 `AgentRequest`로 맡깁니다. `Kind`와 `Content`만 채우면 위의 짧은 모양과 똑같이 동작합니다.

```csharp
var request = new GameRuntimeAgentQueue.AgentRequest
{
    Kind = "turn",
    Content = promptText,
    Scope = "scenario/slot_1/run_a",
    TimeoutSeconds = 120f,
    Options = "{\"model\":\"…\"}",
    OnProgress = textSoFar => preview.text = textSoFar
};
queue.TryEnqueue(request, OnAgentReply, out string requestId, out string error);
```

| 칸 | 뜻 | 제한 |
|---|---|---|
| `Scope` | 대화와 기록을 나눠 둘 저장 범위. 바깥 프로그램이 해석 | 260자 |
| `TimeoutSeconds` | 답을 기다릴 시간(초). 지나면 대기 목록이 스스로 `deadline_exceeded`로 닫음. 바깥 프로그램이 멈춰 있어도 닫힘 | 0 이상. 0은 기한 없음 |
| `Options` | 이 일에만 쓰는 옵션을 적은 JSON 글. 대기 목록은 내용을 읽지 않고 그대로 전달 | 200,000자 |
| `OnProgress` | 답을 쓰는 중인 글이 올 때마다 메인 스레드에서 불림. 받는 글은 지금까지 쓴 전체 | |

- 답에 덧붙임(`meta`)이 왔으면 `reply.Meta`에 JSON 글로 들어 있습니다. 없으면 빈 문자열입니다.
- 기한은 실제 시간으로 잽니다. `Time.timeScale`을 0으로 두어도 지나갑니다.

### 옵션을 적지 않은 일에 붙일 값

플레이어가 고른 AI 프로그램과 모델을 일마다 적지 않고 한곳에서 바꾸려면 대기 목록의 두 값을 씁니다.

```csharp
queue.DefaultProvider = "claude";
queue.DefaultModel = "claude-sonnet-5-6";
```

- `Options`를 비운 채 맡긴 일에만 `{"provider":"…","model":"…"}`이 붙습니다. `Options`를 직접 적은 일은 그대로 나갑니다. 다른 옵션과 함께 보내려면 게임이 만든 JSON 객체에 `provider`와 `model`을 직접 넣습니다.
- 두 값이 모두 비어 있으면 아무것도 붙지 않고, 설정 파일이 정한 대로 돕니다. 기본값은 둘 다 비어 있습니다.
- 바꾼 뒤에 맡기는 일부터 적용됩니다. 이미 기다리는 일은 바뀌지 않습니다.
- 이름이 설정 파일에 없는 AI 프로그램이거나 모델 이름의 글자가 틀리면 exe가 그 일을 `options_invalid`로 닫습니다. 모델 이름은 `GameRuntimeAgentQueue.IsModelText`로 미리 볼 수 있습니다(영문·숫자·`.`·`_`·`-`·`:` 1~64자).
- `GameRuntimeAgentQueue.BuildOptions(provider, model)`은 같은 모양의 옵션 글을 만들어 줍니다.

맡긴 일이 닫힐 때마다 알림을 받으려면 `RequestClosed`를 씁니다. 그 일의 `onReply`가 먼저 불리고 이 알림이 뒤에 불립니다. 답, 실패 보고, 기한 지남, 닫힘이 모두 오고 `Cancel`로 거둔 일은 오지 않습니다. 마지막 결과를 화면 한곳에 보일 때 씁니다.

```csharp
queue.RequestClosed += reply => lastResultLabel.text = reply.Success ? "answered" : reply.Code;
```

### 바깥에서 부르는 도구

| 도구 | 인자 예시 | 동작 |
|---|---|---|
| `runtime_agent_pending` | `{}`, `{"limit":1}`, `{"idsOnly":true}` | 닫히지 않은 일을 오래된 순서로 반환. 기본 8건, 최대 64건. 가져가도 목록에서 빠지지 않음. `idsOnly`면 열려 있는 일의 ID만 반환 |
| `runtime_agent_progress` | `{"requestId":"…","text":"…"}` | 쓰는 중인 글(지금까지 쓴 전체, 200,000자까지)을 알림. 일은 닫히지 않음 |
| `runtime_agent_submit` | `{"requestId":"…","result":"…"}` 또는 `"meta":"{…}"` 추가 | 답을 넣고 그 일을 닫음. `meta`는 답에 덧붙이는 JSON 글(20,000자까지) |
| `runtime_agent_fail` | `{"requestId":"…","code":"provider_failed","message":"…"}` | 해내지 못했다고 알리고 그 일을 닫음 |

- `runtime_agent_pending`의 답은 `{"requests":[{"requestId":"…","kind":"…","content":"…","scope":"…","deadlineUnixMs":0,"options":"…"}],"remaining":0}` 모양입니다. 게임이 주지 않은 칸은 빈 문자열과 0입니다. `deadlineUnixMs`는 기한을 UTC 1970년부터의 밀리초로 적은 값입니다. 한 번의 답에 담는 내용과 옵션은 합쳐 400,000자까지이고 가장 오래된 한 건은 늘 담습니다. 담지 못한 건수가 `remaining`입니다.
- `idsOnly`의 답은 `{"requestIds":["…"]}`이고 열려 있는 일을 모두 담습니다. 처리 중인 일이 아직 열려 있는지 확인할 때 씁니다.
- 닫힌 일에 보낸 `runtime_agent_progress`는 `request_not_found`입니다. 게임이 글을 받다 예외를 내면 `progress_handler_failed`가 돌아오고 그 일은 열린 채로 남습니다.
- 같은 일을 여러 번 가져갈 수 있습니다. 가져간 쪽이 처리 중인 `requestId`를 기억해 두 번 처리하지 않게 합니다. 먼저 닫은 쪽만 받아들여지고 그 뒤의 답은 `request_not_found`입니다.
- 답과 쓰는 중인 글의 길이는 브리지의 요청 크기 제한(`MaxRequestBytes`, 기본 65,536바이트) 안이어야 합니다.
- `unknown_command`이면 구성 요소 추가와 등록 충돌을 확인합니다. 게임이 답을 처리하다 예외를 내면 `reply_handler_failed`가 돌아오고 그 일은 닫힌 채로 남습니다.

## exe를 켜 두기

맡긴 일을 AI 프로그램(Codex, Grok, Claude, Antigravity)에 보내고 답을 받아 대기 목록에 넣는 것은 호스트 exe의 `agent` 실행 방식입니다. `GameRuntimeAgentHost`는 플레이가 시작될 때 그 exe를 창 없이 켜고, 끝날 때 끕니다. 게임마다 exe를 켜는 코드를 따로 짜지 않습니다. Windows에서만 동작합니다.

```text
게임 코드 ─ TryEnqueue ─▶ 대기 목록 ◀─ 물어 가기 ─ 호스트 exe(agent) ─▶ Codex·Grok·Claude·Antigravity
게임 코드 ◀─ onReply ──── 대기 목록 ◀─ 답 넣기 ─── 호스트 exe(agent) ◀─ Codex·Grok·Claude·Antigravity
```

### exe를 붙이는 방법

1. GitHub Release에서 `game-runtime-mcp-host.exe`(0.7.0 이상)를 받습니다. exe는 이 패키지에 들어 있지 않습니다. 편집기에서는 프로젝트 폴더(`Assets`의 위 폴더), 빌드에서는 게임 실행 파일이 있는 폴더에 두면 기본 설정 그대로 찾습니다.
2. 저장소의 [`examples/agent-settings.example.json`](../agent-settings.example.json)을 `agent-settings.json`이라는 이름으로 exe 옆에 복사하고, 모델 이름과 일의 종류(`kinds`)를 게임에 맞게 고칩니다.
3. 브리지가 있는 게임 오브젝트에 `GameRuntimeAgentHost`를 추가합니다. `GameRuntimeAgentQueue`가 없으면 함께 붙습니다. 플레이가 시작될 때부터 있어야 하므로 장면이나 프리팹에 미리 붙여 둡니다.
4. 플레이하면 Inspector의 `에이전트 호스트` 아래 상태 묶음의 `State`가 `Starting`을 거쳐 `Running`이 됩니다. 창은 뜨지 않습니다.

이 방식에서는 exe가 브리지의 `runtime.agent.*` 명령을 직접 부르므로 `runtime-agent.tools.json`을 호스트 명세에 더하지 않아도 됩니다. Codex는 첫 일이 올 때 켜지고 exe가 끝날 때 함께 끝납니다. Codex 로그인은 사용자가 미리 해 둡니다. exe는 로그인을 대신하지 않습니다.

### Host Inspector

| 칸 | 뜻 | 기본값 |
|---|---|---|
| `Start On Enable` | 구성 요소가 켜질 때 exe도 켭니다. 끄면 `Restart()`를 부를 때 켭니다 | 켬 |
| `Host Executable Path` | exe 경로. 상대 경로는 편집기에서는 프로젝트 폴더, 빌드에서는 게임 실행 파일 폴더를 기준으로 읽습니다 | `game-runtime-mcp-host.exe` |
| `Settings File Path` | 설정 파일 경로. 상대 경로의 기준은 exe 경로와 같습니다 | `agent-settings.json` |
| `State Folder Path` | 대화 기록과 AI 프로그램의 작업 폴더를 두는 곳. 비우면 `Application.persistentDataPath` 아래 `game-runtime-agent`를 씁니다. 상대 경로는 `persistentDataPath`를 기준으로 읽습니다 | 비움 |
| `Stop Wait Seconds` | 끌 때 exe가 스스로 끝나기를 기다리는 시간(초). 지나면 끝냅니다 | 3 |

그 아래 상태 묶음의 네 칸(`State`, `State Reason`, `Exit Code`, `Last Host Message`)은 실행 중에 지금 상태를 보여 줍니다. 고쳐도 반영되지 않습니다.

### 상태

| `State` | `StateReason` | 뜻 |
|---|---|---|
| `Off` | | 켜지 않았거나 이 구성 요소가 껐습니다 |
| `Starting` | `waiting_for_session` | 브리지가 세션을 열기를 기다립니다 |
| `Starting` | `waiting_for_attach` | exe를 띄웠고 게임에 붙기를 기다립니다 |
| `Running` | | exe가 게임에 붙어 일을 나릅니다 |
| `Ended` | `host_missing` | exe 경로에 파일이 없습니다 |
| `Ended` | `settings_missing` | 설정 파일이 없습니다 |
| `Ended` | `start_failed` | exe를 띄우지 못했습니다. 운영체제가 알린 까닭이 `LastHostMessage`에 있습니다 |
| `Ended` | `exited` | exe가 스스로 끝났습니다. `ExitCode`와 `LastHostMessage`를 봅니다 |
| `Ended` | `platform_unsupported` | Windows가 아닙니다 |

`ExitCode`의 뜻은 다음과 같습니다.

| 값 | 뜻 |
|---|---|
| 0 | 게임 세션이 끝났습니다. 브리지가 꺼졌거나 다시 켜졌습니다 |
| 1 | 시작하지 못했습니다. 설정 파일이 틀렸거나 세션에 붙지 못했습니다 |
| 2 | 인자가 틀렸습니다 |
| 3 | 같은 상태 폴더로 다른 exe가 이미 돌고 있습니다. 편집기와 빌드를 함께 켰을 때 생깁니다 |

```csharp
GameRuntimeAgentHost host = GameRuntimeAgentHost.Instance;
host.StateChanged += changed =>
{
    if (changed.State == GameRuntimeAgentHost.HostState.Ended)
    {
        Debug.LogWarning(
            $"agent host: {changed.StateReason} {changed.ExitCode} {changed.LastHostMessage}");
    }
};
```

- 구성 요소는 exe를 스스로 다시 켜지 않습니다. `Ended`가 된 뒤 다시 켤지는 게임이 정해 `Restart()`를 부릅니다. 까닭이 그대로면 다시 `Ended`가 되므로 되풀이 횟수는 게임이 제한합니다.
- 플레이가 끝나거나 브리지가 꺼지면 exe는 세션이 사라진 것을 보고 스스로 끝납니다. 구성 요소는 `Stop Wait Seconds`까지 기다리고, 그래도 남아 있으면 끝냅니다. 브리지를 켜 둔 채 이 구성 요소만 끄거나 `StopHostProcess()`를 부르면 exe를 바로 끝냅니다. 어느 경우든 exe가 띄운 Codex도 함께 끝납니다.
- 게임이 비정상 종료해도 exe는 게임 프로세스가 없어진 것을 보고 스스로 끝납니다.
- `LastHostMessage`는 exe가 알린 마지막 한 줄입니다. 요청 ID, 종류, 결과 코드, 걸린 시간만 있고 맡긴 내용과 답은 들어 있지 않습니다.
- exe의 표준 입력과 출력은 빈 장치(NUL)에, 표준 오류는 알림 통로에 잇고 그 두 손잡이만 물려줍니다. 게임이 열어 둔 파일이나 소켓은 물려주지 않습니다.
- IL2CPP 빌드에서도 쓸 수 있도록 `System.Diagnostics.Process` 대신 Windows 함수를 직접 불러 exe를 띄웁니다. Unity 편집기의 PlayMode 테스트와, 빌드한 게임(Windows, Unity 6000.7, Mono와 IL2CPP)에서 exe를 켜고 끄고 일 한 건의 답을 받는 것까지 확인했습니다.

### 설정 파일과 답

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

- `providers.codex.model`은 꼭 적습니다. `command`는 Codex 실행 파일이고, 폴더 없이 이름만 적으면 `PATH`에서 찾습니다.
- `kinds`에는 게임이 `Kind`로 보내는 이름마다 한 칸을 둡니다. 적히지 않은 종류의 일은 `kind_unknown`으로 닫힙니다. `conversation`을 적지 않으면 이어 가는 본 대화(`primary`)를 쓰고, `stateless`가 참이면 일마다 새 대화를 열고 버립니다.
- 모르는 칸이나 틀린 값이 있으면 exe는 시작하지 않습니다(`ExitCode` 1).
- exe는 AI의 답에서 JSON 객체 하나를 꺼내 `reply.Result`에 JSON 글로 돌려줍니다. JSON 객체가 없으면 `generation_failed`입니다. 프롬프트에 JSON으로 답하라고 적어 둡니다.
- `reply.Meta`에는 `provider`, `conversation`, `sessionId`, `turnId`(본 대화일 때), `model`, `confirmedModel`이 들어 있습니다.
- Grok을 쓰려면 설정 파일의 `providers`에 `grok`을 적습니다. Grok에서 달라지는 점은 [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#grok을-쓸-때)에 있습니다.
- Claude Code를 쓰려면 `providers`에 `claude`와 그 `model`을 적습니다. Claude에서 달라지는 점은 [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#claude를-쓸-때)에 있습니다.
- Antigravity CLI를 쓰려면 `providers`에 `antigravity`와 그 `model`을 적습니다. Antigravity에서 달라지는 점은 [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#antigravity를-쓸-때)에 있습니다.
- `AgentRequest.Scope`는 상태 폴더 안에서 대화와 기록을 나누는 하위 폴더 이름입니다(예: `scenario/slot_1`). `AgentRequest.Options`로는 `provider`, `model`, `reasoningEffort`, `conversation`, `outputSchema`, `seedHistory`, `forkThrough`를 그 일에만 바꿀 수 있습니다.

설정 파일의 모든 칸, 옵션, 실패 코드, 저장 구조는 [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md)에 있고, exe가 띄우는 것과 거절하는 것은 [`SECURITY.md`](../../SECURITY.md)의 "Agent mode boundary"에 있습니다.

## 게임 안에서 AI 프로그램 고르기

플레이어가 게임 안에서 AI 프로그램과 모델을 고르고, exe를 켜고 끄고, 지금 상태와 마지막 결과를 보는 견본 화면입니다. UI Toolkit으로 만들었고 쓰지 않아도 나머지는 그대로 돕니다. 화면이 하는 일은 위의 `DefaultProvider`·`DefaultModel`을 바꾸고 `GameRuntimeAgentHost`의 `Restart()`·`StopHostProcess()`를 부르는 것뿐이라, 게임의 화면에 맞춰 새로 만들 때는 이 코드를 본보기로 씁니다.

### 화면을 붙이는 방법

1. `GameRuntimeAgentHost`와 `GameRuntimeAgentQueue`를 [exe를 켜 두기](#exe를-켜-두기)대로 붙여 둡니다.
2. `Runtime/UI/GameRuntimeAgentPanel.prefab`을 장면에 놓습니다. 호스트를 비워 두면 장면에서 켜져 있는 `GameRuntimeAgentHost`를 찾아 씁니다.
3. 플레이하면 오른쪽 위에 `AI  준비됨` 같은 작은 단추가 보입니다. 누르면 판이 펼쳐지고 `접기`를 누르면 다시 접힙니다.

게임의 화면 크기 기준과 글꼴에 맞추려면 프리팹의 `UIDocument`가 쓰는 `GameRuntimeAgentPanelSettings`를 게임의 Panel Settings로 바꿉니다. 견본은 1920×1080을 기준으로 화면 높이에 맞춰 커지고, 다른 화면보다 위에 그려지도록 `Sort Order`가 100입니다. 색·간격·글자 크기는 `GameRuntimeAgentPanel.uss`의 `:root`에 이름 붙여 모아 두었습니다.

### 고른 것이 쓰이는 방식

| 고른 것 | 대기 목록에 들어가는 값 | 결과 |
|---|---|---|
| `기본` | 둘 다 비움 | 설정 파일이 정한 대로 돕니다. 종류마다 다른 AI 프로그램을 적어 둔 설정도 그대로입니다 |
| AI 프로그램 하나 | `DefaultProvider` | 옵션을 적지 않은 일이 모두 그 AI 프로그램으로 갑니다 |
| AI 프로그램과 모델 | `DefaultProvider`, `DefaultModel` | 그 모델로 돕니다. 모델 칸을 비우면 설정 파일에 적힌 그 AI 프로그램의 모델을 씁니다 |

- 처음에는 `기본`이 골라져 있습니다. 플레이어가 고르기 전에는 설정 파일을 덮지 않습니다.
- 설정 파일의 `providers`에 없는 AI 프로그램은 흐리게 보이고 고를 수 없습니다. 설정 파일을 읽지 못하면 넷 다 고를 수 있게 두고, 틀린 선택은 exe가 그 일을 닫으면서 알립니다.
- 모델은 AI 프로그램마다 따로 기억합니다. 글자 규칙에 맞지 않으면 붉은 줄로 알리고 적용하지 않습니다. Enter를 누르거나 칸을 벗어날 때 적용됩니다.
- AI 프로그램과 모델은 일마다 실려 가므로 바꿔도 exe를 다시 켜지 않습니다. `다시 켜기`는 exe가 멈췄거나 설정 파일을 고친 뒤에 누릅니다.
- 고른 것은 `PlayerPrefs`에 적어 다음 실행에도 씁니다(`Remember Selection`, 이름 앞 글은 `Preference Key`). 저장을 게임이 맡으려면 끄고 `DefaultProvider`·`DefaultModel`을 게임이 넣습니다.
- 다른 AI 프로그램을 고르면 그 종류에 적어 둔 `model`·`reasoningEffort`는 따라가지 않고 고른 AI 프로그램의 값이 쓰입니다. 종류의 `conversation`·`stateless`·`timeoutSeconds`는 그대로입니다.

### Panel Inspector

| 칸 | 뜻 | 기본값 |
|---|---|---|
| `Host` | 상태를 보이고 켜고 끌 호스트. 비우면 장면에서 켜져 있는 것을 찾습니다 | 비움 |
| `Expanded On Start` | 켜면 펼친 판으로, 끄면 작은 단추로 시작합니다 | 끔 |
| `Corner` | 화면에서 놓일 구석(`TopRight`, `TopLeft`, `BottomRight`, `BottomLeft`) | `TopRight` |
| `Remember Selection` | 고른 것을 `PlayerPrefs`에 적습니다 | 켬 |
| `Preference Key` | `PlayerPrefs`에 적을 때 이름 앞에 붙이는 글 | `GameRuntimeAgentPanel` |

코드에서는 `IsExpanded`로 펼치고 접고, `IsVisible`로 작은 단추까지 모두 숨깁니다.

### 화면 뒤의 입력 막기

UI Toolkit은 화면 위의 클릭을 게임의 `Input` 읽기에서 빼 주지 않습니다. 게임이 마우스로 월드를 누르는 코드를 갖고 있으면 먼저 화면에 물어봅니다.

```csharp
if (agentPanel != null && agentPanel.BlocksPointer(Input.mousePosition))
{
    return; // 화면이 가져간 입력
}
```

`BlocksPointer`는 보이는 판이나 작은 단추 위일 때, 그리고 그 위에서 누르기 시작한 포인터를 아직 떼지 않았을 때 true입니다. 판 밖과 숨긴 뒤의 자리는 false입니다. 좌표는 `Input.mousePosition`과 같은 기준(왼쪽 아래가 0, 0)입니다.

### 화면에 보이는 글

| 자리 | 글 | 뜻 |
|---|---|---|
| 상태 | `호스트 없음` | 장면에 `GameRuntimeAgentHost`가 없습니다 |
| 상태 | `꺼짐`, `켜는 중`, `준비됨`, `일하는 중 (n)` | exe가 꺼져 있음, 켜는 중, 붙어서 기다림, 기다리는 일 n건 |
| 상태(붉은 글) | `켜지 못함`, `쓸 수 없음`, `멈춤` | exe나 설정 파일이 없음·띄우지 못함, Windows가 아님, exe가 스스로 끝남. 아랫줄에 까닭과 exe의 마지막 한 줄을 보입니다 |
| 마지막 결과 | `마지막 답`, `마지막 요청 실패` | 가장 최근에 닫힌 일. 답이면 답한 AI 프로그램과 모델, 실패면 코드와 메시지 |

- 단추는 `켜기`(켜져 있으면 `다시 켜기`), `끄기`, `접기`입니다.
- 글은 한국어입니다. 견본은 글꼴을 싣지 않아 한글은 Unity 기본 테마가 OS에서 찾은 글꼴로 그려집니다. 한글 글꼴이 없는 PC에서는 글자가 비어 보일 수 있으므로, 배포하는 게임에서는 한글이 든 글꼴을 Panel Settings의 Text Settings에 넣습니다. 다른 언어로 바꾸려면 `GameRuntimeAgentPanel.uxml`과 `GameRuntimeAgentPanel.cs`의 글을 고치고 그 언어의 글꼴을 같은 자리에 넣습니다.
- 상태는 색만으로 가르지 않습니다. 표식의 모양(빈 원, 찬 원, 마름모)과 글이 함께 바뀝니다.
- 화면에서 종류에 적힌 것과 다른 AI 프로그램을 고르려면 exe 0.8.0 이상을 씁니다. 0.7.0은 종류에 적힌 모델 이름을 그대로 보내 그 일이 실패할 수 있습니다.
- 확인한 것은 Unity 편집기의 PlayMode 테스트(6000.3·6000.5·6000.7)와 빌드한 게임(Windows, Unity 6000.7, Mono와 IL2CPP)입니다. 빌드에서는 창 없이 돌려 화면을 찍어 보았고 exe는 절대 경로로 켰습니다. 창을 띄운 실행, 다른 OS, 한글 글꼴이 없는 PC에서는 돌려 보지 않았습니다.

## Codex MCP 등록

```powershell
codex mcp add unity_game_runtime `
  -- C:\path\to\game-runtime-mcp-host.exe `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file C:\path\to\GameRuntimeMcpHost\examples\unity\game-runtime.tools.json
```

MCP 등록 변경 뒤 새 Codex 세션.

## Skill 설치

```powershell
& "C:\path\to\GameRuntimeMcpHost\skills\install-codex.ps1" `
  -TargetProject "C:\path\to\YourUnityProject"
```

설치 위치:

```text
<YourUnityProject>/.agents/skills/game-runtime-mcp-host/
```

## 게임 명령 추가

기능군 Handler 하나에 관련 명령 묶음 배치.

```csharp
private GameRuntimeMcpBridge.CommandBinding[] bindingList;

private void Awake()
{
    bindingList = new[]
    {
        GameRuntimeMcpBridge.Bind(
            "inventory.get_state",
            HandleGetInventory),
        GameRuntimeMcpBridge.Bind(
            "inventory.use_item",
            HandleUseItem)
    };
}

private void TryRegister()
{
    bridge.RegisterAll(
        this,
        out string error,
        bindingList);
}

private void OnDisable()
{
    bridge.UnregisterAll(this);
}
```

결과 생성:

```csharp
return GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
    new InventoryResult
    {
        // 필요한 필드만 반환
    });
```

실패:

```csharp
return GameRuntimeMcpBridge.RuntimeCommandResult.Fail(
    "inventory_unavailable",
    "인벤토리를 사용할 수 없습니다.");
```

이미 JSON으로 만든 결과는 `RuntimeCommandResult.OkJson(json)`으로 그대로 전달. `runtime.status`는 게임이 같은 이름으로 등록하면 게임의 답으로 대체되고, 나머지 진단 명령 넷은 등록 불가.

나중에 답하는 명령: 요청을 받은 자리에서 답을 만들 수 없는 명령은 `BindDeferred`로 등록. Handler는 `RuntimeReply`를 받아 같은 프레임이나 이후 프레임에 `Send`로 한 번 답함.

```csharp
GameRuntimeMcpBridge.BindDeferred(
    "game.capture",
    (requestJson, reply) =>
        bridge.CaptureScreenPng((png, width, height) =>
            reply.Send(png == null
                ? GameRuntimeMcpBridge.RuntimeCommandResult.Fail(
                    "capture_failed",
                    "화면을 읽지 못했습니다.")
                : GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                    new CaptureResult
                    {
                        mimeType = "image/png",
                        base64 = Convert.ToBase64String(png),
                        width = width,
                        height = height
                    }))));
```

- `Send`는 Unity Main Thread에서 한 번만 유효. 두 번째 호출과 닫힌 뒤의 호출은 `false`
- 요청 제한 시간(`RequestTimeoutSeconds`)보다 1초 이른 기한까지 답이 없으면 Bridge가 `deferred_timeout`으로 닫음
- 답하기 전에 Bridge가 멈추면 `RuntimeReply.IsOpen`이 `false`
- 답을 기다리는 동안 그 요청은 동시 요청 자리(`MaxConcurrentRequests`) 하나를 차지
- `CaptureScreenPng`는 파일을 만들지 않고 프레임 끝에 화면을 PNG로 전달. 3 MiB를 넘으면 가로세로를 반씩 축소. 화면을 그리지 않는 실행(배치 모드)에서는 결과가 오지 않음

게임이 코드에서 정하는 설정(StartBridge 전):

| 속성 | 기본값 | 용도 |
|---|---|---|
| `SessionFileName`, `SessionProductName`, `PreferredPort`, `PortSearchCount` | 샘플 값 | 세션 파일 이름·제품 이름·포트 |
| `TokenHeaderName` | `X-Game-Runtime-Token` | 토큰을 싣는 헤더 이름. 세션 파일의 `tokenHeader`에 기록 |
| `MaxRequestBytes`, `RequestTimeoutSeconds`, `MaxRequestsPerFrame` | 65536, 10, 8 | 요청 제한 |
| `MaxConcurrentRequests` | 1 | 동시에 받아 둘 요청 수. 1이면 한 번에 하나씩. 2 이상이면 요청마다 작업 스레드가 받고, 자리가 찰 때는 새 요청을 받지 않고 기다림 |
| `ProcessRequestsInUpdate` | true | 끄면 Bridge의 Update가 요청을 실행하지 않음. 게임이 자기 Update의 원하는 자리에서 `ProcessPendingRequests()` 호출 |
| `RequestObserver` | null | 요청이 지나가는 시점(받음·대기 줄·실행 시작·실행 끝·응답)을 받아 보는 `IRequestObserver`. 호출 시간 계측용 |

명령 실행은 설정과 관계없이 Unity 메인 스레드에서 한 건씩 진행.

게임이 코드에서 만든 Bridge는 `Destroy` 대신 `Shutdown()`으로 정리. 듣기를 멈추고 등록을 비운 뒤 `Instance`를 바로 내려놓으므로, 같은 프레임에 새 Bridge를 만들어도 정리 중인 것을 집지 않음.

### Handler 분리 기준

| 상황 | 구성 |
|---|---|
| 명령 5~10개, 의존성·수명주기 동일 | 한 Handler 유지 |
| Inventory·Combat 등 서비스와 활성 시점 분리 | 기능군 Handler 분리 |
| Client·Server 권한 분리 | 권한 경계별 Handler 분리 |
| 파일 길이만 증가 | 분리 사유 아님 |

## 낮은 추론량 호출 순서

```text
runtime_status
-> 필요 시 runtime_build_info
-> get_game_state
-> get_surroundings
-> player_move_to
-> get_game_state로 이동 완료 확인
-> get_surroundings로 대상 갱신
-> player_interact
-> 게임별 권위 상태 확인
```

채팅은 별도 행동으로 `send_in_game_chat` 호출.

## 로그 Cursor

```text
runtime_logs_read(sinceSequence = 0)
-> entries 처리
-> nextSequence 보존
-> hasMore == true면 다음 페이지
-> 이후 새 로그는 보존한 nextSequence부터 조회
```

- `truncated`: Ring Buffer에서 과거 항목 제거
- `cursorReset`: 다른 프로세스·세션의 미래 Cursor 감지
- Stack Trace: 필요한 경우에만 `includeStackTrace = true`

## 보안·실행 경계

- 숫자형 Loopback `127.0.0.1` 전용
- `Use Https`를 켜면 TLS 1.2로만 답하고 평문 요청에는 답하지 않음
- 실행별 비공개 Session Token
- 요청 Body·Timeout·프레임당 처리량 제한
- 상태 변경 전 Main Thread 이동
- 시작 전 Timeout과 실행 여부 불명 Timeout 구분
- `Thread.Abort` 미사용
- Runtime C# Eval 미제공
- 원격 Bind·게임 파일 탐색 미제공
- Screenshot 파일 미생성
- 게임 합법 행동과 권위 상태 변경은 게임 Handler 소유

## 테스트

### 정적 계약 테스트

```powershell
cd rust
cargo test --release --test package_files
```

코드·명령 목록·문서가 서로 맞는지 보고, 입력 명령 목록과 맡길 일 명령 목록으로 실행 파일을 가짜 게임 앞에서 돌린다. Python은 필요 없다.

### Unity PlayMode

```text
GameRuntimeMcpTests.RuntimeToolsRoundTripThroughOneBridge
GameRuntimeMcpTests.InputRequiresHandlerAndSessionToken
GameRuntimeMcpTests.AgentQueueCarriesRequestsAndReplies
GameRuntimeMcpTests.AgentQueueCarriesScopeDeadlineProgressAndMeta
GameRuntimeMcpTests.DeferredCommandsReplyLaterOrClose
GameRuntimeMcpTests.HttpsBridgeAnswersOnlyOverItsPinnedCertificate
GameRuntimeMcpTests.HttpsBridgeHandlesConcurrentHeldAndOddRequests
GameRuntimeMcpTests.ScreenshotShrinksUntilItFitsTheLimit
GameRuntimeMcpTests.AgentHostResolvesPathsAndQuotesTheCommandLine
GameRuntimeMcpTests.AgentHostWaitsForTheSessionAndReportsMissingFiles
GameRuntimeMcpTests.AgentHostStartsStopsAndReportsTheRealHost
GameRuntimeMcpTests.AgentHostCarriesOneRequestThroughTheRealHost
GameRuntimeMcpTests.AgentHostCarriesOneRequestThroughTheRealHostOverHttps
GameRuntimeMcpTests.AgentSettingsFileListsProvidersAndTheDefault
GameRuntimeMcpTests.AgentQueueAttachesTheChosenProviderAndAnnouncesClosedRequests
GameRuntimeMcpTests.AgentPanelChoosesTheProviderAndShowsTheHost
GameRuntimeMcpTests.AgentPanelStartsAndStopsTheRealHost
```

패키지로 붙인 프로젝트에서는 `Packages/manifest.json`의 `testables`에 `com.llcrowe.game-runtime-mcp-host`를 넣어야 Test Runner에 표시.

이름에 `RealHost`가 든 네 테스트는 빌드한 프로그램을 실제로 띄우므로 경로를 환경 변수로 받고, 없으면 건너뜀. `rust` 폴더에서 `cargo build --release`를 한 뒤 Unity를 켜기 전에 지정.

| 환경 변수 | 값 |
|---|---|
| `GAME_RUNTIME_MCP_HOST_EXE` | `rust\target\release\game-runtime-mcp-host.exe`의 전체 경로 |
| `GAME_RUNTIME_MCP_FAKE_AGENT_EXE` | `rust\target\release\fake-agent.exe`의 전체 경로. Codex 대신 띄우는 테스트용 프로그램이고, 진짜 Codex는 띄우지 않음 |

검증 범위:

```text
Token 인증
+ Runtime Status
+ Build Identity
+ 증분 Log
+ Metrics
+ Screenshot
+ 나중에 답하는 명령
+ Game State
+ Surroundings
+ Move
+ Interact
+ Chat
+ Session 정리
+ AI에게 맡길 일의 대기 목록
+ 호스트 exe 켜기·끄기·상태와 일 한 건의 왕복
+ https로 듣기(지문에 맞는 인증서, 평문 요청 거절, 호스트 exe가 https로 붙어 일 한 건 왕복)
+ 설정 파일에서 AI 프로그램 이름과 모델 읽기
+ 옵션을 적지 않은 일에 고른 AI 프로그램·모델 붙이기, 닫힌 일 알림
+ 고르는 화면(고르기·모델 적기·기억하기·펼치고 접기·화면 뒤 입력 막기·exe 켜고 끄기)
```

## A/B 테스트

동일 요청을 낮은 추론량과 높은 추론량에서 실행한 뒤 다음 항목 비교.

```text
Tool 선택 정확도
호출 수
잘못된 Tool 이름 생성 여부
상태 변경 전 조회 여부
상태 변경 후 재검증 여부
Timeout 뒤 비멱등 재호출 여부
최종 상태 일치 여부
```

권장 요청:

```text
현재 게임 상태 확인
가장 가까운 상호작용 가능 대상 탐색
대상 근처로 이동
이동 완료 확인
대상 재탐색
상호작용
결과 확인
```

## 샘플 한계

- 3D `Physics.OverlapSphere`
- 직접 `Transform` 이동
- Inspector 기반 샘플 체력·목표
- 샘플 상호작용 Component
- Save·Inventory·Combat·Quest 규칙 미포함

상용 적용 시 프로젝트의 이동·상호작용·채팅·게임 상태 서비스로 Handler 내부 구현 교체.
