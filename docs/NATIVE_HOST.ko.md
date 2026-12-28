# 단일 실행 파일 (`game-runtime-mcp-host.exe`)

[English](NATIVE_HOST.md)

Python 없이 쓰는 MCP Host. Rust로 만든 실행 파일 하나. 0.6.0까지는 Python Host(`src/game_runtime_mcp_host.py`)가 함께 있었고, 그 뒤로는 이 실행 파일이 유일한 MCP Host다.

```text
MCP Client
  -> stdio
  -> game-runtime-mcp-host.exe
  -> 127.0.0.1 HTTP RPC + Session별 Token
  -> 게임 소유 Runtime Adapter
```

| 항목 | 값 |
|---|---|
| 대상 | Windows x64 (Windows 10 이상, 확인은 Windows 11) |
| 크기 | 약 1.5 MB |
| 필요한 것 | 없음. Python·Visual C++ 재배포 패키지 불필요 (C 런타임 포함, Windows 기본 DLL만 사용) |
| 외부 Rust crate | 없음 |
| 서명 | 없음 |

들어 있는 것: MCP Host(전송, Tool 입력 검증, Session 탐색·선택·기억)와 `agent` 실행 방식(게임이 맡긴 일을 Codex나 Grok에 나르기). `agent` 방식의 경계는 `SECURITY.md`의 "Agent mode boundary"에 있다.

들어 있지 않은 것: 요청마다 Grok을 새로 띄우는 `grok -p` 방식. Python Adapter에서도 0.4부터 단독 실행을 거절하는 방식이라 옮기지 않았다.

## 받기

- GitHub Release에 첨부된 `game-runtime-mcp-host.exe`. 같이 올라가는 `game-runtime-mcp-host.exe.sha256`로 확인
- Release가 없으면 직접 빌드

```powershell
(Get-FileHash .\game-runtime-mcp-host.exe -Algorithm SHA256).Hash.ToLower()
Get-Content .\game-runtime-mcp-host.exe.sha256
```

## 빌드

Rust stable과 Visual Studio C++ 빌드 도구. 내려받는 crate가 없어 네트워크 없이 빌드된다. 확인한 판은 Rust 1.100.0.

```powershell
cd rust
cargo build --release
# rust\target\release\game-runtime-mcp-host.exe
```

## 사용

명령행 옵션과 환경 변수는 [README](../README.ko.md)의 "빠른 시작"·"환경 변수"에 있다.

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
        "C:/path/to/game-runtime.tools.json"
      ]
    }
  }
}
```

```powershell
codex mcp add game_runtime `
  -- C:\path\to\game-runtime-mcp-host.exe `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file C:\path\to\game-runtime.tools.json
```

Tool Manifest(`--tools-file`)는 실행 파일에 들어 있지 않다. 게임이나 이 저장소의 `examples/`에 있는 파일을 가리킨다.

## 그림 결과

게임이 PNG를 돌려주면 실행 파일은 그것을 MCP 그림(`type: image`)으로 덧붙인다. AI가 화면을 글자가 아니라 그림으로 본다.

그림이 오는 길은 둘이다.

| 길 | 게임의 답 | 실행 파일이 하는 일 |
|---|---|---|
| 답 안에 들어 있다 | `result.mimeType`이 `image/png`이고 `result.base64`가 있다 | 글에서 `base64`를 빼고 그림으로 붙인다. Manifest 설정이 필요 없다 |
| 파일로 저장했다 | `result`의 한 칸에 PNG 파일 경로가 있다 | Manifest의 그 Tool에 `"resultImagePath": "<칸 이름>"`이 있을 때만 파일을 읽어 붙인다. 글은 그대로 둔다 |

기본 진단 명령 `runtime.capture_screenshot`은 첫째 길을 쓴다. 파일을 만들지 않는다. 둘째 길은 파일로 저장하는 게임 명령을 위한 것이다.

```json
{
  "name": "game_save_screenshot",
  "description": "Save one screenshot file.",
  "command": "game.save_screenshot",
  "resultImagePath": "path",
  "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
}
```

- Unity의 `ScreenCapture.CaptureScreenshot`은 프레임 끝에 파일을 쓴다. 그래서 실행 파일은 파일이 끝까지 쓰일 때까지 최대 3초 기다린다
- 읽는 파일은 드라이브 문자로 시작하는 절대 경로이고 `.png`로 끝나며 PNG 서명으로 시작하고 3 MiB(base64 4 MiB) 이하여야 한다. 네트워크 공유(`\\server\share`)와 장치(`\\.\`) 경로는 읽지 않는다. 답 안에 든 그림도 같은 상한을 쓴다
- 붙이지 못하면 명령 결과는 성공 그대로 두고 `Image not attached: <이유>.`를 글로 덧붙인다
- 실패한 답(`ok`가 거짓)과 표시가 없는 답은 지금까지와 같은 바이트로 나간다
- `resultImagePath`가 빈 글자이거나 글자가 아니면 실행 파일은 시작하지 않는다

## 동작의 기준

기준은 `tests/parity/expected_records.txt`에 굳혀 둔 답이다. 같은 입력에서 아래가 그 답과 같아야 한다.

```text
stdout에 쓰는 바이트 (MCP 응답, 오류 문장, 줄 끝 \r\n 포함)
Runtime이 받는 요청 (요청 줄, 헤더 순서와 값, 본문)
종료 코드
어느 Session Descriptor를 고르는가, 언제 다시 탐색하고 재전송하는가
```

굳혀 둔 답은 0.6.0의 실행 파일이 낸 답이다. 0.6.0까지는 Python 3.12.0에서 돌린 Python Host가 기준이었고, 실행 파일은 그 답과 같게 만든 것이다. 그래서 오류 문장과 요청 헤더가 Python의 `urllib`·`http.client`·`json`이 내던 모양 그대로다. Python Host의 소스는 `v0.6.0` 태그에 있다.

## Python Host(0.6.0까지)와 다른 점

| 입력 | Python Host (0.6.0까지, Python 3.12.0) | 단일 실행 파일 |
|---|---|---|
| 1,000단계보다 깊게 겹친 JSON (메시지, Runtime 응답) | 메시지 전체 기준 1,497단계까지 읽는다 | 1,000단계까지 읽는다. 넘으면 Python과 같은 문장의 `-32603`. 그 깊이의 값이 배열이냐 객체냐가 문장에 들어가므로 번갈아 겹친 입력에서는 낱말 하나가 다를 수 있다 |
| Runtime이 받는 `User-Agent` | `Python-urllib/3.12` | `game-runtime-mcp-host/<버전>` |
| `--help` 출력과 stderr 문구 | argparse 도움말, 오류는 traceback | 프로그램 이름이 `game-runtime-mcp-host`인 도움말(환경 변수 안내 포함), 오류는 한 줄. 종료 코드는 같다 |
| Runtime 답에 든 PNG (`result.mimeType`이 `image/png`이고 `base64`가 있음, 또는 Manifest의 `resultImagePath`) | 답을 글 하나로 돌려준다. `resultImagePath`는 읽지 않는다 | 그림으로 덧붙인다. 위 "그림 결과" |

연결 경계: http와 https만 받는 `endpoint`(https는 인증서 지문 고정), 숫자 loopback 주소와 숫자만으로 적은 포트, 프록시 미사용, Runtime 응답 상한 64 MiB, UTF-8로 쓸 수 없는 글자의 `\uXXXX` 표기. 기준은 [`SECURITY.md`](../SECURITY.md), 입력과 기대 답은 `tests/parity/cases_boundary.py`.

`https` 연결(TLS 맺기, 지문 확인, 맺어진 뒤의 실패)은 프로세스 검사에 아직 들어 있지 않다. 실행 파일은 Windows SChannel을 쓴다. 단위 테스트가 연결 전 검사, 첫 인사(TLS 1.2, ECDHE + AES-GCM 조합만, 서버 이름 없음), 연결 실패 결과까지 확인하지만 실제 TLS 서버에 붙여 보지는 않았다. `https`는 Windows 10 1809 이상이 필요하다.

`User-Agent`는 값만 가리고 요청의 나머지를 바이트 그대로 견준다. `--help`는 종료 코드만 견주고 stderr는 견주지 않는다. Windows가 지어 주는 오류 문장(`[WinError N]` 뒤)은 표시 언어에 따라 달라 번호까지만 견준다.

## 검증

세 겹으로 확인한다.

| 겹 | 위치 | 내용 | 건수 |
|---|---|---|---|
| 표준 라이브러리 정답 표 | `rust/testdata/python312_vectors.txt` | Python 표준 라이브러리에 무작위 입력을 넣어 나온 값. 이름 맞추기(fnmatch), 경로, 사용자 폴더, endpoint 검사, 주소 해석, Redirect 주소, 대소문자 바꾸기 | 7,119 |
| 호출 정답 표 | `rust/testdata/python312_calls.jsonl` | 0.6.0의 Python Host 호출 부분을 실제 urllib·http.client로 돌리고 소켓만 가짜로 바꿔 적은 (연결 대상, 보낸 바이트, 결과). 0.6.0에서 굳힌 표이고, 다시 만드는 도구는 Python Host와 함께 저장소에서 뺐다 | 2,124 |
| 프로세스 검사 | `rust/tests/frozen_records.rs` | 실행 파일을 실제로 띄워 가짜 Runtime 앞에서 입력을 넣고, stdout과 Runtime이 받은 요청을 굳혀 둔 답(`tests/parity/expected_records.txt`)과 견준다. 연결 경계 입력은 답이 `SECURITY.md`에 적은 것과 같은지도 확인 | 1,358 |

```powershell
# Rust 테스트 (정답 표 두 개 대조와 프로세스 검사 포함)
cd rust
cargo test --release

# Python 도구로 하는 같은 프로세스 검사. 실행 파일을 먼저 빌드한다
cargo build --release
cd ..\tests
python -X utf8 -m unittest parity.test_parity -v
```

- 프로세스 검사는 `cargo test`에 들어 있고 Python 없이 돈다. 입력은 `rust/tests/data/frozen_cases.txt`(1,355건)에 적혀 있고, 12초를 기다리는 3건은 `rust/tests/support/replay.rs`에 직접 적혀 있다. 가짜 Runtime과 입력을 다시 하는 코드는 `rust/tests/support/`에 있다
- Python 도구(`tests/parity`)도 같은 답 파일로 같은 검사를 한다. 입력을 처음 적는 곳이 이쪽이라 함께 둔다. 실행 파일이 없으면 건너뛰고, `GAME_RUNTIME_MCP_PARITY_REQUIRED=1`이면 건너뛰는 대신 실패한다
- 다른 위치의 실행 파일은 `GAME_RUNTIME_MCP_HOST_EXE`로 지정(두 검사 모두)
- 가짜 Runtime은 `127.0.0.1`의 38611~38615 포트를 쓴다. 포트 번호가 답에 들어가므로 정해 둔 값이다. 다른 프로그램이 쓰고 있으면 검사를 시작하지 못한다. 두 검사가 같은 포트를 쓰므로 동시에 돌리지 않는다
- 개발 중에는 `python -X utf8 -m parity [--only 묶음] [--case 입력]`으로 다름과 기록을 바로 본다 (`tests` 폴더에서)
- 20,000자를 넘는 기록은 굳혀 둔 답 파일에 길이와 SHA-256만 적혀 있다

표준 라이브러리 정답 표와 문자 표(`rust/src/pycompat/unicode_table.rs`)는 CPython 3.12.0의 값을 굳힌 자료다. 뽑던 도구는 0.6.0 뒤에 저장소에서 뺐고 표는 다시 만들지 않는다. 도구가 필요하면 `v0.6.0` 태그의 `rust/tools`에 있다.

GitHub Actions는 Rust 단위 테스트, 빌드, 프로세스 검사를 차례로 돌린다. `v`로 시작하는 태그를 올리면 같은 검증을 거친 실행 파일과 SHA-256을 Release **초안**에 붙인다. 공개는 사람이 직접 누른다.

## 소스 구성

`rust/src`는 역할별 폴더로 나뉜다.

| 자리 | 역할 |
|---|---|
| `agent/` | `agent` 실행 방식. 인자와 시작 순서(`mod.rs`), 설정 파일·요청 옵션·범위 검사(`settings.rs`), 게임 대기 목록과 주고받기(`game.rs`), 일을 나르는 고리(`pump.rs`), 실패를 코드로 가르기(`failure.rs`), 잠금·게임 종료 감시·잡 객체(`lifetime.rs`) |
| `connect/` | Session Descriptor를 읽고 찾기, Runtime Adapter와의 HTTP·TLS 연결, 주소 검사 |
| `manifest/` | Tool Manifest의 입력 검사 |
| `mcp/` | MCP 메시지 처리. `image.rs`는 답에 든 PNG를 그림으로 붙인다 |
| `provider/` | Provider CLI(Codex·Grok)와 말하는 바닥. 창 없이 띄우기와 `.cmd` 명령줄(`process.rs`), 줄 단위 JSON-RPC(`rpc.rs`), 대화 ID 파일과 대화 기록(`store.rs`), Codex를 띄워 두고 같은 대화에 턴을 이어 보내는 세션(`codex.rs`), Grok의 전용 실행 설정·켜기 전 점검·동의(`grok_profile.rs`)와 Grok 세션(`grok.rs`). `agent/`가 쓴다 |
| `pycompat/` | Python과 같은 값을 내기 위한 문자열·JSON·경로 규칙, 단위 테스트의 정답 표 읽기 |
| `main.rs`, `args.rs` | 진입점과 명령줄 인자 |

`rust/tests/fake_agent/agent.rs`는 `provider/`의 테스트와 `agent` 방식 테스트(`rust/tests/agent_mode.rs`)가 Provider CLI 대신 띄우는 가짜 프로그램이다. 대본 파일에 적힌 대로 줄을 받고 답한다. cargo가 `fake-agent.exe`로 함께 빌드하지만 Release에는 `game-runtime-mcp-host.exe`만 싣는다. 테스트는 진짜 Codex·Grok을 띄우지 않는다.

## Host 동작을 바꿀 때

1. `rust/src`를 고친다
2. 새 동작을 보이는 입력을 `tests/parity`의 묶음에 더한다
3. `tests` 폴더에서 `python -X utf8 -m parity --freeze`로 답을 다시 굳히고, 바뀐 줄이 의도한 것뿐인지 `git diff`로 확인한다
4. 같은 폴더에서 `python -X utf8 -m parity.dump_cases`로 Rust 검사의 입력 자료(`rust/tests/data/frozen_cases.txt`)를 다시 떠낸다. 떠내는 실행의 답이 굳힌 답과 다르면 쓰지 않고 멈춘다
5. Python 표준 라이브러리와 같아야 하는 규칙을 새로 더했으면, 기대하는 값을 그 규칙의 단위 테스트에 직접 적는다(정답 표는 굳힌 자료라 늘리지 않는다)
6. 위 검증 세 겹을 돌린다

## 측정

Windows 11, 같은 PC의 가짜 Runtime(Python 소켓 서버), Session 파일 지정. 가운데 값. Python Host 열은 0.6.0까지 저장소에 있던 구현을 Python 3.12.0으로 돌린 값이다.

| 항목 | Python Host (0.6.0까지) | 단일 실행 파일 |
|---|---|---|
| 프로세스 시작부터 `initialize` 응답까지 (25회) | 90 ms | 4 ms |
| `tools/call` 한 번 (300회) | 13 ms | 0.5 ms |
| `ping` 한 번 (300회) | 0.013 ms | 0.010 ms |
| 메모리 (호출 뒤 Working Set) | 27 MB | 5 MB |

Runtime이 명령을 처리하는 시간은 들어 있지 않다. 실제 게임에서는 그 시간이 더해진다.

`agent` 방식으로 게임에 붙어 일을 기다리는 동안(Provider CLI를 띄우기 전)의 Working Set은 약 6 MB다(0.7.0, 한 번 잰 값). Provider CLI가 쓰는 메모리는 들어 있지 않다.

## 서명이 없는 실행 파일

- 서명이 없어 탐색기에서 직접 실행하면 Windows가 경고를 띄울 수 있다
- MCP Client가 프로세스로 띄우는 경우에는 "인터넷에서 받은 파일" 표시가 붙은 사본도 그대로 실행됐다
- 받은 파일은 SHA-256으로 확인하거나 직접 빌드한다

## 확인하지 않은 것

- Windows 10, ARM64 Windows에서의 실행
- 260자를 넘는 경로, 심볼릭 링크(정션은 대조함), 네트워크 드라이브에 있는 Descriptor
- 탐색기에서 직접 실행할 때의 SmartScreen 동작
- Windows 시스템 프록시가 켜진 기기에서의 실행 (실행 파일은 소켓에 직접 연결하고 프록시 설정을 읽지 않는다. 프록시 환경 변수가 있을 때의 동작은 프로세스 검사로 확인함)
- stdin·stdout이 파이프가 아니라 콘솔일 때의 한글 표시
