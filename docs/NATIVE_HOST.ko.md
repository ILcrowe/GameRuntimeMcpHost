# 단일 실행 파일 (`game-runtime-mcp-host.exe`)

[English](NATIVE_HOST.md)

Python 없이 쓰는 MCP Host. Python Host(`src/game_runtime_mcp_host.py`)를 Rust로 옮긴 실행 파일 하나.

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
| 크기 | 약 0.7 MB |
| 필요한 것 | 없음. Python·Visual C++ 재배포 패키지 불필요 (C 런타임 포함, Windows 기본 DLL만 사용) |
| 외부 Rust crate | 없음 |
| 서명 | 없음 |

들어 있는 것: MCP Host(전송, Tool 입력 검증, Session 탐색·선택·기억).

들어 있지 않은 것: 외부 Agent Session Adapter(`game_runtime_*_session.py`). 이쪽은 계속 Python이 필요하다.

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

명령행 옵션과 환경 변수는 Python Host와 같다([README](../README.ko.md)의 "빠른 시작"·"환경 변수"). `python -X utf8 …\game_runtime_mcp_host.py` 자리에 실행 파일 경로를 넣는다. `PYTHONIOENCODING`·`PYTHONUTF8`은 필요 없다.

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

게임이 PNG를 돌려주면 실행 파일은 그것을 MCP 그림(`type: image`)으로 덧붙인다. AI가 화면을 글자가 아니라 그림으로 본다. Python Host에는 없는 기능이다.

그림이 오는 길은 둘이다.

| 길 | 게임의 답 | 실행 파일이 하는 일 |
|---|---|---|
| 답 안에 들어 있다 | `result.mimeType`이 `image/png`이고 `result.base64`가 있다 | 글에서 `base64`를 빼고 그림으로 붙인다. Manifest 설정이 필요 없다 |
| 파일로 저장했다 | `result`의 한 칸에 PNG 파일 경로가 있다 | Manifest의 그 Tool에 `"resultImagePath": "<칸 이름>"`이 있을 때만 파일을 읽어 붙인다. 글은 그대로 둔다 |

```json
{
  "name": "runtime_capture_screenshot",
  "description": "Capture one runtime screenshot.",
  "command": "runtime.capture_screenshot",
  "resultImagePath": "path",
  "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
}
```

- Unity의 `ScreenCapture.CaptureScreenshot`은 프레임 끝에 파일을 쓴다. 그래서 실행 파일은 파일이 끝까지 쓰일 때까지 최대 3초 기다린다
- 읽는 파일은 절대 경로이고 `.png`로 끝나며 PNG 서명으로 시작하고 3 MiB(base64 4 MiB) 이하여야 한다. 답 안에 든 그림도 같은 상한을 쓴다
- 붙이지 못하면 명령 결과는 성공 그대로 두고 `Image not attached: <이유>.`를 글로 덧붙인다
- 실패한 답(`ok`가 거짓)과 표시가 없는 답은 지금까지와 같은 바이트로 나간다
- `resultImagePath`가 빈 글자이거나 글자가 아니면 실행 파일은 시작하지 않는다. Python Host는 이 칸을 읽지 않는다

## 같은 동작의 기준

기준은 **Python 3.12.0에서 README의 방식(`python -X utf8`, `PYTHONUTF8=1`)으로 돌린 Python Host**다.

같은 입력에서 아래가 같아야 한다.

```text
stdout에 쓰는 바이트 (MCP 응답, 오류 문장, 줄 끝 \r\n 포함)
Runtime이 받는 요청 (요청 줄, 헤더 순서와 값, 본문)
종료 코드
어느 Session Descriptor를 고르는가, 언제 다시 탐색하고 재전송하는가
```

다르면 실행 파일의 결함이다. 예외는 아래 "알고 두는 차이"뿐이다.

Python의 다른 판(3.10, 3.13 등)에서 돌린 Python Host와는 그 판의 표준 라이브러리가 3.12.0과 다른 만큼 다를 수 있다. 예: IPv4를 품은 IPv6 주소를 거절하는 시점과 문장(어느 판에서도 그 주소로 연결하지는 않는다), 주소 해석의 세부, 유니코드 판.

## 알고 두는 차이

| 입력 | Python Host (3.12.0) | 단일 실행 파일 |
|---|---|---|
| 1,000단계보다 깊게 겹친 JSON (메시지, Runtime 응답) | 메시지 전체 기준 1,497단계까지 읽는다 | 1,000단계까지 읽는다. 넘으면 Python과 같은 문장의 `-32603`. 그 깊이의 값이 배열이냐 객체냐가 문장에 들어가므로 번갈아 겹친 입력에서는 낱말 하나가 다를 수 있다 |
| Runtime이 받는 `User-Agent` | `Python-urllib/3.12` | `game-runtime-mcp-host/<버전>` |
| `--help` 출력과 stderr 문구 | argparse 도움말, 오류는 traceback | 프로그램 이름이 `game-runtime-mcp-host`인 도움말(환경 변수 안내 포함), 오류는 한 줄. 종료 코드는 같다 |
| Runtime 답에 든 PNG (`result.mimeType`이 `image/png`이고 `base64`가 있음, 또는 Manifest의 `resultImagePath`) | 답을 글 하나로 돌려준다. `resultImagePath`는 읽지 않는다 | 그림으로 덧붙인다. 위 "그림 결과" |

연결 경계는 두 구현이 같다: http와 https만 받는 `endpoint`(https는 인증서 지문 고정), 숫자 loopback 주소와 숫자만으로 적은 포트, 프록시 미사용, Runtime 응답 상한 64 MiB, UTF-8로 쓸 수 없는 글자의 `\uXXXX` 표기. 기준은 [`SECURITY.md`](../SECURITY.md), 대조하는 입력과 기대 답은 `tests/parity/cases_boundary.py`.

`https` 연결(TLS 맺기, 지문 확인, 맺어진 뒤의 실패)은 프로세스 대조에 아직 들어 있지 않다. 실행 파일은 Windows SChannel을, Python Host는 OpenSSL을 쓴다. 두 구현이 같은 고정 문장을 내도록 만들었지만 실제 TLS 서버에 붙여 견주지는 않았다. Python Host의 `https`는 로컬 TLS 서버를 띄운 `tests/host/test_host_tls.py`가 확인하고, 실행 파일은 단위 테스트가 연결 전 검사, 첫 인사(TLS 1.2, ECDHE + AES-GCM 조합만, 서버 이름 없음), 연결 실패 결과까지 확인한다. 실행 파일의 `https`는 Windows 10 1809 이상이 필요하다.

깊이 한도 입력과 답 안에 든 PNG 입력은 `tests/parity/known_differences.py`에 기계가 읽는 꼴로 적혀 있다. 대조 테스트는 그 입력들이 실제로 다르게 답하는지와 실행 파일의 답이 위와 같은지도 확인한다. 차이가 없어지면 테스트가 실패하므로 두 곳에서 함께 지운다. `User-Agent`는 값만 가리고 요청의 나머지를 바이트 그대로 비교한다. `--help`는 종료 코드만 비교하고, stderr는 비교하지 않는다.

## 검증

세 겹으로 확인한다. 모두 기준 판(Python 3.12.0)에서 만들고 돌린다.

| 겹 | 위치 | 내용 | 건수 |
|---|---|---|---|
| 표준 라이브러리 정답 표 | `rust/testdata/python312_vectors.txt` | Python 표준 라이브러리에 무작위 입력을 넣어 나온 값. 이름 맞추기(fnmatch), 경로, 사용자 폴더, endpoint 검사, 주소 해석, Redirect 주소, 대소문자 바꾸기 | 7,119 |
| 호출 정답 표 | `rust/testdata/python312_calls.jsonl` | Python Host의 호출 부분을 실제 urllib·http.client로 돌리고 소켓만 가짜로 바꿔 적은 (연결 대상, 보낸 바이트, 결과). 응답 상한을 낮춰 그 경계를 확인하는 입력 포함 | 2,124 |
| 프로세스 대조 | `tests/parity` | 두 구현을 실제로 띄워 같은 폴더·같은 가짜 Runtime에 같은 입력을 넣고 stdout과 Runtime이 받은 요청을 비교. 연결 경계 입력은 두 구현의 답이 `SECURITY.md`에 적은 것과 같은지도 확인 | 1,359 (알고 두는 차이 3 포함) |

```powershell
# Rust 단위 테스트 (정답 표 두 개 대조 포함)
cd rust
cargo test --release

# 프로세스 대조. 실행 파일을 먼저 빌드한다
cargo build --release
cd ..\tests
py -3.12 -X utf8 -m unittest parity.test_parity -v
```

- 대조 테스트는 Python 3.12.0이 아니거나 실행 파일이 없으면 건너뛴다. `GAME_RUNTIME_MCP_PARITY_REQUIRED=1`이면 건너뛰는 대신 실패한다
- 다른 위치의 실행 파일은 `GAME_RUNTIME_MCP_HOST_EXE`로 지정
- `GAME_RUNTIME_MCP_PARITY_SELFCHECK=1`은 Python Host끼리 대조해 대조 도구 자체를 확인
- 개발 중에는 `py -3.12 -X utf8 -m parity --candidate native [--only 묶음] [--case 입력]`으로 다름과 두 구현의 기록을 바로 본다 (`tests` 폴더에서)

정답 표 다시 만들기:

```powershell
py -3.12 -X utf8 rust\tools\make_unicode_table.py   # rust\src\pycompat\unicode_table.rs
py -3.12 -X utf8 rust\tools\make_test_vectors.py    # rust\testdata\python312_vectors.txt
py -3.12 -X utf8 rust\tools\make_call_vectors.py    # rust\testdata\python312_calls.jsonl
```

`--scale N`을 주면 무작위 입력이 N배가 된다. 저장소에는 기본 크기로 만든 표를 둔다.

GitHub Actions는 Python 3.12.0에서 정답 표가 저장소의 것과 같은지, Rust 단위 테스트, 빌드, 프로세스 대조를 차례로 돌린다. `v`로 시작하는 태그를 올리면 같은 검증을 거친 실행 파일과 SHA-256을 Release **초안**에 붙인다. 공개는 사람이 직접 누른다.

## 소스 구성

`rust/src`는 역할별 폴더로 나뉜다.

| 자리 | 역할 |
|---|---|
| `connect/` | Session Descriptor를 읽고 찾기, Runtime Adapter와의 HTTP·TLS 연결, 주소 검사 |
| `manifest/` | Tool Manifest의 입력 검사 |
| `mcp/` | MCP 메시지 처리. `image.rs`는 답에 든 PNG를 그림으로 붙인다 |
| `pycompat/` | Python과 같은 값을 내기 위한 문자열·JSON·경로 규칙, 단위 테스트의 정답 표 읽기 |
| `main.rs`, `args.rs` | 진입점과 명령줄 인자 |

## Host 동작을 바꿀 때

1. Python Host를 고친다
2. 같은 동작을 `rust/src`에 옮긴다
3. 새 동작을 보이는 입력을 `tests/parity`의 묶음에 더한다
4. 표준 라이브러리 쓰임이 바뀌었으면 정답 표를 다시 만든다
5. 위 검증 세 겹을 돌린다

일부러 다르게 두는 동작은 `tests/parity/known_differences.py`와 이 문서의 표에 이유와 함께 적는다.

## 측정

Windows 11, 같은 PC의 가짜 Runtime(Python 소켓 서버), Session 파일 지정, Python 3.12.0 기준. 가운데 값.

| 항목 | Python Host | 단일 실행 파일 |
|---|---|---|
| 프로세스 시작부터 `initialize` 응답까지 (25회) | 90 ms | 4 ms |
| `tools/call` 한 번 (300회) | 13 ms | 0.5 ms |
| `ping` 한 번 (300회) | 0.013 ms | 0.010 ms |
| 메모리 (호출 뒤 Working Set) | 27 MB | 5 MB |

Runtime이 명령을 처리하는 시간은 들어 있지 않다. 실제 게임에서는 그 시간이 더해진다.

## 서명이 없는 실행 파일

- 서명이 없어 탐색기에서 직접 실행하면 Windows가 경고를 띄울 수 있다
- MCP Client가 프로세스로 띄우는 경우에는 "인터넷에서 받은 파일" 표시가 붙은 사본도 그대로 실행됐다
- 받은 파일은 SHA-256으로 확인하거나 직접 빌드한다

## 확인하지 않은 것

- Windows 10, ARM64 Windows에서의 실행
- 260자를 넘는 경로, 심볼릭 링크(정션은 대조함), 네트워크 드라이브에 있는 Descriptor
- 탐색기에서 직접 실행할 때의 SmartScreen 동작
- Windows 시스템 프록시가 켜진 기기에서의 실행 (프록시 환경 변수는 대조하고, Python Host가 시스템 프록시 설정을 조회하지 않는 것은 단위 테스트로 확인함)
- stdin·stdout이 파이프가 아니라 콘솔일 때의 한글 표시
