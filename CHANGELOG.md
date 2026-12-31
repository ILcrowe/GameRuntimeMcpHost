# Changelog

All notable changes to this project are documented in this file.

## Unreleased

- Agent Skill: 게임이 붙였을 때만 노출되는 Tool 두 묶음(가상 입력 `runtime_input_*`, 맡길 일 `runtime_agent_*`)의 사용 기준·순서·오류 처리를 더함(`skills/game-runtime-mcp-host/references/optional-tools.md`, `SKILL.md`의 "선택 Tool"). 설치본은 복사본이라 `install-codex.ps1 -Force`로 다시 설치해야 반영됨
- 문서: README의 실제 게임 확인 내용을 지금 상태로 고침(AI 프로그램 넷 모두 플레이 중인 Unity 게임에서 확인, `GameRuntimeAgentHost`로 켜고 끄기 확인, Release에서 받은 실행 파일만으로 새 Unity 프로젝트의 PlayMode 테스트 17건 통과). 한국어 README 문제 해결 표의 Endpoint 줄에 `https://`를 더함. `docs/NATIVE_HOST`의 실행 파일 크기를 약 1.6 MB로 고침

## 0.8.0 — 2026-12-30

- Unity: 게임 안에서 AI 프로그램과 모델을 고르는 견본 화면을 더함(`Runtime/UI/GameRuntimeAgentPanel.prefab`, UI Toolkit). 구석의 작은 단추를 누르면 펼쳐지고, AI 프로그램 넷 가운데 설정 파일에 있는 것과 모델을 고르고, exe를 켜고 끄고, 지금 상태와 마지막으로 닫힌 일의 결과를 보임. 쓰지 않으면 달라지는 것 없음
  - 처음에는 `기본`(설정 파일을 따름)이 골라져 있어 플레이어가 고르기 전에는 아무것도 덮지 않음. 고른 것은 `PlayerPrefs`에 적음(끌 수 있음)
  - 화면 뒤의 월드 입력을 막을 수 있도록 `BlocksPointer(screenPosition)`를 둠. 보이는 판·단추 위와, 그 위에서 누르기 시작해 아직 떼지 않은 동안 true
  - 화면의 글은 한국어. 글꼴은 싣지 않아 한글은 OS의 글꼴로 그려짐. 색·간격·글자 크기는 `GameRuntimeAgentPanel.uss`의 `:root`에 모음
  - 패키지가 `com.unity.modules.uielements`에 기댐
- `GameRuntimeAgentQueue`: `DefaultProvider`·`DefaultModel`을 더함. `Options`를 비운 채 맡긴 일에만 `{"provider":…,"model":…}`을 붙이고, 둘 다 비어 있으면(기본값) 동작이 그대로임. `BuildOptions`·`IsModelText`도 더함
- `GameRuntimeAgentQueue`: 맡긴 일이 닫힐 때마다 불리는 `RequestClosed`를 더함. 그 일의 `onReply` 뒤에 불리고 `Cancel`로 거둔 일은 오지 않음
- Unity: 설정 파일에서 AI 프로그램 이름·모델·기본 AI 프로그램만 읽는 `GameRuntimeAgentSettingsFile`을 더함
- 단일 실행 파일: 요청의 `Options`가 그 종류와 다른 AI 프로그램을 고르면 종류에 적힌 `model`·`reasoningEffort`를 쓰지 않고 고른 AI 프로그램의 값을 씀. 전에는 다른 AI 프로그램용 모델 이름이 딸려 가 그 일이 실패했음. 같은 AI 프로그램이면 전과 같음
- Unity PlayMode 테스트 4건 추가(전체 17건): 설정 파일 요약 읽기, 고른 AI 프로그램·모델 붙이기와 닫힌 일 알림, 고르는 화면(고르기·모델 적기·기억하기·펼치고 접기·화면 뒤 입력 막기), 화면에서 진짜 실행 파일 켜고 끄기. Unity 6000.3·6000.5·6000.7 편집기에서 통과
- 견본 화면을 빌드한 게임(Windows, Unity 6000.7, Mono와 IL2CPP)에서 돌려 봄: 화면이 빌드에 들어가고, 한글이 그려지고, 단추로 실행 파일을 켜고 끄고, AI 프로그램과 모델을 골라 맡긴 일의 답이 돌아옴. 실행 파일은 절대 경로로 켰고, 창을 띄운 실행과 한글 글꼴이 없는 PC에서는 확인하지 않음
- 버전을 0.8.0으로 올림(`rust/Cargo.toml`, `examples/unity/package.json`). 실행 파일 크기 약 1.6 MB

## 0.7.0 — 2026-12-30

- Unity Bridge: https로 듣는 선택지를 더함(`Use Https`, 코드에서는 `UseHttps`). 켜면 `https://127.0.0.1:<포트>/`로 듣고 Session 파일에 인증서 지문(`tlsCertificateSha256`)을 적어, Host가 그 인증서를 내는 서버에만 Token과 명령을 보냄. 기본값은 꺼짐이고 끈 채로는 http 동작과 Session 파일 모양이 그대로
  - 인증서는 시작할 때마다 새로 만드는 자체 서명 인증서(RSA 2048). 개인 키는 게임 프로세스 메모리에만 두고 파일이나 Windows 인증서 저장소에 넣지 않음. 관리자 권한 불필요
  - 인증서를 만드는 데 Unity 6000.7 편집기에서 1.5~3.5초가 걸려 메인 스레드 밖에서 만듦. 그동안은 Session 파일이 없음
  - `HttpListener`는 메모리에만 있는 키로 https를 열 수 없어, https는 `TcpListener` 위에 TLS 1.2(`SslStream`)를 얹고 HTTP 요청을 직접 읽음. TLS 악수와 요청 읽기는 작업 스레드에서 5초 안에 끝내고 다 읽은 요청만 넘겨, 말없이 붙어 있는 연결이 다음 요청을 막지 못함
  - 요청 처리 코드는 두 전송이 함께 쓰도록 고침(`Runtime/GameRuntimeMcpBridgeTransport.cs`). `IRequestObserver.OnAccepted`의 `request`는 https일 때 null
  - Unity PlayMode 테스트 3건 추가(전체 13건): 지문에 맞는 인증서로만 답함·평문 요청 거절·http Session 파일 모양 유지, 여러 요청을 함께 받기·답을 기다리는 중 멈춤·모양이 틀린 요청의 답(400·401·404·413), 진짜 실행 파일이 https로 붙어 일 한 건 왕복. Unity 6000.7 편집기(Mono)에서 확인했고 IL2CPP 빌드는 확인하지 않음
- 단일 실행 파일: `agent` 실행 방식이 Antigravity CLI(`agy`)를 받음. 설정 파일에 `providers.antigravity`(`command`, `model` 필수, `reasoningEffort`, `systemPrompt`)를 적으면 그 종류의 일을 켜 둔 Antigravity(`agy acp`)에 이어 보냄. Rust로 새로 씀(`rust/src/provider/antigravity.rs`)
  - 프로세스 하나를 모든 대화 이름과 `Scope`가 함께 쓰고 대화만 바꿈
  - Antigravity에는 도구를 빼고 켜는 인자가 없어, 모든 도구 호출을 거절하는 훅 파일(`.agents/hooks.json`) 하나만 둔 작업 폴더에서 켬. 그 폴더에 다른 것이 있으면 켜지 않음. 턴마다 도구 호출을 지켜보다 끝까지 돈 도구나 거절로 끝나지 않은 호출이 보이면 Antigravity를 끄고 답을 받지 않음(`generation_failed`)
  - 지시문은 Antigravity의 기본 지시문 뒤에 덧붙음. 모델과 추론량은 대화마다 고르고, 모르는 이름이면 프롬프트를 보내기 전에 `model_rejected`로 닫음
  - 본 대화의 ID는 첫 답이 제대로 나온 뒤에 저장하고 실행 파일을 다시 켜면 다시 불러(`session/load`) 이으며 모델·추론량을 다시 맞춤. 찾지 못하면 실패하고 ID는 남김. `stateless`는 일마다 대화를 열고 닫음(닫아도 Antigravity가 사용자 홈에 저장한 대화 파일은 남음). `seedHistory`·`forkThrough`는 Codex에만 있음
  - 거둔 일·기한이 지난 일은 멈추라고 알리고(`session/cancel`), 멈췄다는 답이 3초 안에 오면 켜 둔 채 다음 일에 씀
  - 로그인은 요청하지 않고 로그인 파일을 읽지 않음. 사용자가 Antigravity에 직접 등록한 MCP 서버·플러그인·사용자 훅은 끄지 못함
  - 가짜 Provider CLI 테스트(`cargo test` 244건)와 Antigravity CLI 1.6.1(`gemini-4-hydrogen`, 추론량 `low`)에 가짜 게임 앞에서 손으로 붙여 확인. 한 턴 2.4~4.8초, 켜 둔 Antigravity의 메모리 190~240MB
- `EXTERNAL_AGENT_SESSIONS.md`에 "Antigravity를 쓸 때"와 설정 칸을 더하고 `SECURITY.md`의 "Agent mode boundary"와 장애 표에 Antigravity 줄을 더함
- 단일 실행 파일: `agent` 실행 방식이 Claude Code를 받음. 설정 파일에 `providers.claude`(`command`, `model` 필수, `reasoningEffort`, `systemPrompt`)를 적으면 그 종류의 일을 켜 둔 Claude(`claude -p --input-format stream-json --output-format stream-json`)에 이어 보냄. Python 구현 없이 Rust로 새로 씀(`rust/src/provider/claude.rs`)
  - Claude는 프로세스 하나가 대화 하나라 대화 이름마다 따로 켜 둠. 한꺼번에 네 개까지이고, 넘으면 가장 오래 쓰지 않은 것을 끄고 필요할 때 같은 대화를 이어서 다시 켬
  - 켤 때마다 도구를 끄고 사용자 설정의 MCP 서버·훅·스킬·플러그인·지시 파일을 싣지 않음(`--tools ""`, `--strict-mcp-config`, `--safe-mode`, `--disable-slash-commands`, `--permission-prompts none`). 턴마다 Claude가 알린 목록에서 도구와 MCP 서버가 비어 있는지 보고, 아니면 턴을 멈추고 답을 받지 않음(`generation_failed`)
  - 본 대화의 ID는 첫 답이 제대로 나온 뒤에 저장하고 실행 파일을 다시 켜면 이어 감(`--resume`). 저장된 대화를 Claude가 찾지 못하면 실패하고 ID는 남김. `stateless`는 저장하지 않는 Claude를 일마다 새로 켬. `seedHistory`·`forkThrough`는 Codex에만 있음
  - 거둔 일·기한이 지난 일은 Claude에 멈추라고 알리고, 멈췄다는 답이 3초 안에 오면 켜 둔 채 다음 일에 씀
  - 로그인은 요청하지 않고 Claude의 로그인 파일을 읽지 않음
  - 가짜 Provider CLI 테스트(`cargo test` 227건)와 Claude Code 2.1.357(`claude-sonnet-5-6`)에 가짜 게임 앞에서 손으로 붙여 확인. 이어지는 턴은 0.7~0.9초, 켜면서 받는 첫 턴은 약 2초, 켜 둔 Claude 하나의 메모리는 약 155MB
- `EXTERNAL_AGENT_SESSIONS.md`에 "Claude를 쓸 때"와 설정 칸을 더하고 `SECURITY.md`의 "Agent mode boundary"와 장애 표에 Claude 줄을 더함
- Python 코드를 저장소에서 모두 뺌. 고치는 사람은 Rust 도구만 깔면 됨
  - Python 세션 어댑터(`src/game_runtime_*_session.py`)와 그 테스트를 지움. 같은 일은 실행 파일의 `agent` 실행 방식이 함. 옛 소스는 `v0.6.0` 태그에 있음
  - Python 검사 도구(`tests/parity`), `pyproject.toml`, `tests/test_packaging_contract.py`를 지움
  - 굳혀 둔 답 파일을 `tests/parity/expected_records.txt`에서 `rust/tests/data/expected_records.txt`로 옮김. 내용은 그대로
  - 답을 다시 굳히는 방법: `rust` 폴더에서 `cargo test --release --test frozen_records freeze_answers -- --ignored`. 입력은 `rust/tests/data/frozen_cases.txt`에 손으로 더함
  - GitHub Actions에서 Python 설치와 Python 테스트 단계를 뺌. 워크플로 파일은 `python-tests.yml`에서 `tests.yml`로 이름을 바꿈
- Codex: 답 형식(`outputSchema`)을 정하지 않은 일이 실패하던 것을 고침. 빈 객체를 보내면 Codex가 턴을 거절함(`invalid_json_schema`). 이제 정하지 않았으면 그 칸을 보내지 않음. 가짜 프로그램 테스트로는 드러나지 않았고 Codex CLI 0.177.4에 붙여 보고 찾음
- Grok: 사용자 Grok 홈에 훅이나 플러그인이 있어도 켬(Rust와 Python이 같음). 앞에서는 켜기 전 점검이 `Grok 실행 제한 실패: plugins=…, hooks=…`로 거절해, 터미널 도구가 상태 알림 훅을 넣어 두는 PC에서는 Grok을 쓸 수 없었음. MCP 서버·프로젝트 지시·LSP 서버가 켜져 있으면 지금도 켜지 않음. 플러그인의 스킬·도구가 모델에 가지 않았는지는 대화 기록 확인이 그대로 봄. 훅이 실행되는 것은 막지 않음
- 스토리 게임 하나를 전제로 한 이름을 모듈 기준 이름으로 바꿈. Rust와 Python이 같음
  - 대화 기록 파일: `memory-stream/external-gm.jsonl` → `memory-stream/conversation.jsonl`. 앞 이름의 파일은 읽지 않고 그대로 둠
  - Grok 전용 실행 설정: 이름 `storyllm-runtime` → `game-runtime-agent`, 파일 `story-runtime-agent.md` → `game-runtime-agent.md`, 전용 사용자 폴더 `story-user-home` → `game-runtime-user-home`, 설명 `Game runtime responses only`. 적용 확인이 Grok의 대화 기록에서 이 이름을 찾으므로, 앞 이름으로 저장된 Grok 대화는 확인에 걸려 이어 가지 못할 수 있음
  - Grok에 알리는 클라이언트 이름(`clientType`): `storyllm-master` → `game-runtime-mcp-host`
  - 오류 글: `Grok cannot restore the saved session.`, `Codex resumed a different thread; stored session was preserved`
  - Python 함수: `story_runtime_profile`·`story_runtime_environment`·`verify_story_runtime_inventory` → `runtime_profile`·`runtime_environment`·`verify_runtime_inventory`
  - 문서와 설정 견본의 일 종류 예시: `gm.scene`·`gm.summary` → `turn`·`summary`
  - 테스트가 주고받는 가짜 답의 키: `narration` → `answer`(Rust·Python·Unity 테스트)
- Python Grok 세션에서 사용자 동의를 뺌. `GrokSessionConsent`, `GrokConsentDenied`, `consent=` 인자, `set_consent`가 없어졌으므로 `consent=`를 넘기던 코드는 그 인자를 지워야 함. 전용 실행 설정 점검과 적용 확인은 그대로이고, 점검 전에 보내는 요청은 `RuntimeError`로 거절. `GrokHeadlessSession`의 단독 실행 거절은 `PermissionError`로 바뀜
- 실행 파일도 동의 파일 없이 설정 파일의 `providers.grok`만으로 Grok을 켬
- Unity 견본 검사를 Rust 테스트로 옮김(`rust/tests/package_files.rs`, 17건). 견본 코드·명령 목록(`game-runtime.tools.json`, `runtime-input.tools.json`, `runtime-agent.tools.json`)·README가 서로 맞는지 보고, 입력·맡길 일 명령 목록으로 실행 파일을 가짜 게임 앞에서 돌려 인자가 그대로 가는지와 틀린 인자가 막히는지 봄. Python 판 `tests/unity_sample/`은 지움
- `tests/test_packaging_contract.py`는 남김. `pyproject.toml`을 보는 검사라 그 파일과 함께 정리할 것
- 테스트가 함께 쓰는 작은 JSON 읽기를 `rust/tests/support/json.rs`로 뺌(`agent_mode.rs`에 있던 것). `cargo test` 205건
- 굳힌 답 검사를 Rust 테스트로 옮김(`rust/tests/frozen_records.rs`). `cargo test`가 실행 파일을 가짜 Runtime 앞에 띄워 답 1,358건을 `tests/parity/expected_records.txt`와 견주고, 연결 경계 26건이 `SECURITY.md`에 적은 답인지도 봄. Python 없이 돎. 굳힌 답은 그대로
- Rust 검사의 입력은 `rust/tests/data/frozen_cases.txt`(1,355건). Python 입력 묶음을 `python -m parity.dump_cases`로 떠낸 자료이고, 12초를 기다리는 3건은 `rust/tests/support/replay.rs`에 직접 적음. 가짜 Runtime(`rust/tests/support/fake_game.rs`)은 표준 라이브러리 TCP로만 짬
- Python 도구(`tests/parity`)의 같은 검사는 아직 함께 돎. 입력을 바꾸면 `--freeze` 뒤에 `parity.dump_cases`로 Rust 쪽 자료도 다시 떠냄(`docs/NATIVE_HOST.ko.md` "Host 동작을 바꿀 때"). `cargo test` 196건
- 단일 실행 파일: `agent` 실행 방식이 Grok을 받음. 설정 파일에 `providers.grok`(`command`, `model`, `reasoningEffort`, `systemPrompt`. 모두 선택)을 적으면 그 종류의 일을 `grok agent … stdio`(ACP) 프로세스 하나에 이어 보냄. Python `GrokPersistentSession`을 Rust로 옮긴 것(`rust/src/provider/grok.rs`, `grok_profile.rs`)이고 Python은 필요 없음. 지금까지는 `providers.grok`이 있으면 시작하지 않았음
- Grok은 스킬·도구·MCP·프로젝트 지시를 끈 전용 실행 설정으로만 켬. 켜기 전에 `grok inspect --json`으로 끼어드는 것이 없는지 보고, 턴을 보내기 전과 답을 받은 뒤에 Grok이 남긴 대화 기록에서 그 설정이 적용됐는지 확인. 확인되지 않으면 요청을 보내지 않고 온 답도 버림(`generation_failed`). 로그인은 요청하지 않고 `auth.json`을 읽지 않음
- Grok에서는 저장 범위(`Scope`)가 바뀌어도 프로세스를 끄지 않고 대화만 바꿈. 작업 폴더는 `<상태 폴더>/connection/grok-workspace` 하나. `stateless`·`seedHistory`·`forkThrough`는 Codex에만 있어 Grok에 쓰면 거절. 쓰는 중인 글은 오지 않고, `meta`에 `turnId` 대신 `confirmedReasoningEffort`가 붙음
- Python과 다른 곳: 요청마다 Grok을 새로 띄우는 `grok -p` 방식은 옮기지 않음. 대화 ID에 `..`·`:`가 있으면 거절. 턴 실패 뒤 멈춤 알림이 실패해도 원래 오류를 돌려줌
- Grok 쪽은 가짜 Provider CLI로만 확인(`cargo test` 189건). 진짜 Grok으로는 돌려 보지 않음
- 실행 파일 크기 약 1.5 MB(1,484,800바이트)
- `EXTERNAL_AGENT_SESSIONS.md`에 "Grok을 쓸 때", 설정 칸, 실패 코드, 저장 구조를 더하고 `SECURITY.md`의 "Agent mode boundary"와 장애 표에 Grok 줄을 더함
- Unity Bridge: 실행 파일을 켜 두는 선택 구성 요소 `GameRuntimeAgentHost` 추가(Windows). 브리지가 세션을 연 뒤 실행 파일을 `agent` 방식으로 창 없이 켜고, 구성 요소가 꺼지면 끝냄. Inspector 칸은 `Start On Enable`, `Host Executable Path`(기본 `game-runtime-mcp-host.exe`, 상대 경로는 편집기에서 프로젝트 폴더·빌드에서 게임 실행 파일 폴더 기준), `Settings File Path`(기본 `agent-settings.json`), `State Folder Path`(비우면 `persistentDataPath/game-runtime-agent`), `Stop Wait Seconds`(기본 3). 상태는 `State`(`Off`·`Starting`·`Running`·`Ended`)·`StateReason`·`ExitCode`·`LastHostMessage`와 `StateChanged` 알림으로 알리고, 스스로 다시 켜지 않음(`Restart()`는 게임이 부름). 실행 파일이나 설정 파일이 없으면 켜지 않고 `host_missing`·`settings_missing`으로 적음
- `GameRuntimeAgentHost`는 IL2CPP 빌드에서도 쓸 수 있도록 `System.Diagnostics.Process` 대신 Windows 함수로 실행 파일을 띄우고, 빈 장치(NUL)와 알림 통로 두 손잡이만 물려줌. 확인은 Unity 편집기의 PlayMode 테스트(6000.3·6000.5·6000.7)까지이고 IL2CPP 빌드에서는 아직 돌려 보지 않음
- `agent` 방식 설정 파일 견본 `examples/agent-settings.example.json` 추가. 견본이 실제 설정 읽기를 통과하는지 `cargo test`가 확인
- Unity PlayMode 테스트 4건 추가: 경로·명령줄, 세션 기다리기와 파일 없음, 진짜 실행 파일의 켜짐·꺼짐·종료 코드, 가짜 AI 프로그램까지 일 한 건의 왕복. 뒤의 둘은 환경 변수 `GAME_RUNTIME_MCP_HOST_EXE`·`GAME_RUNTIME_MCP_FAKE_AGENT_EXE`가 없으면 건너뜀
- `EXTERNAL_AGENT_SESSIONS.md`를 `agent` 실행 방식 기준으로 다시 씀(설정 파일, 요청 옵션, 답과 실패 코드, 저장 구조, 종료 코드). Python 세션 어댑터 설명은 뒤에 그대로 둠. 루트 README와 Unity 샘플 README에 `agent` 방식과 "exe를 켜 두기"를 더함
- Unity Bridge 패키지 버전을 0.7.0으로 올림(`examples/unity/package.json`)
- `tests/parity`가 `examples/`에서 Tool Manifest 견본(`*tools*.json`)만 실행 파일에 넣게 함. 설정 견본은 Manifest가 아님. 굳힌 답 1,358건 그대로
- 버전을 0.7.0으로 올림. 실행 파일 크기 약 1.2 MB(0.6.0은 약 0.7 MB)
- 단일 실행 파일: `agent` 실행 방식 추가. `game-runtime-mcp-host agent --session-file <세션 파일> --agent-file <설정 파일> --state-root <상태 폴더>`로 켜면 게임의 `GameRuntimeAgentQueue`에 쌓인 일을 0.5초마다 물어 하나씩 Codex에 보내고, 답은 `runtime.agent.submit`, 실패는 `runtime.agent.fail`, 쓰는 중인 글은 `runtime.agent.progress`로 넣음. 첫 인자가 `agent`가 아니면 동작은 그대로(굳힌 답 1,358건 그대로)
- `agent` 방식의 설정 파일(JSON): `providers.codex`(`command`, `model` 필수, `reasoningEffort`, `disableMcpServers` 기본 켬, `baseInstructions`, `roleHistory`), `defaultProvider`, `kinds.<종류>`(`provider`, `conversation`, `stateless`, `timeoutSeconds` 10~3600, `outputSchemaFile`, `model`, `reasoningEffort`). 모르는 이름이나 틀린 값이 있으면 시작하지 않음(종료 코드 1). `providers.grok`은 아직 받지 않음
- `agent` 방식의 요청: `options`는 허용 목록(`provider`, `model`, `reasoningEffort`, `conversation`, `outputSchema`, `seedHistory`, `forkThrough`)만 바꾸고 그 밖의 이름은 `options_invalid`. `scope`는 상태 폴더 아래 `scopes/<scope>`(빈 값은 `unscoped`)만 쓰고 `..`·절대 경로·드라이브 문자·역슬래시·장치 이름은 `scope_invalid`. 설정에 없는 종류는 `kind_unknown`. 이 세 가지는 Codex를 띄우지 않고 그 요청만 닫음
- `agent` 방식의 실패 코드: `provider_authentication_required`, `model_selection_unsupported`, `model_rejected`, `model_unavailable`, `access_denied`, `connection_failed`(Codex를 찾지 못했거나 띄우지 못함, 시간 넘김), `generation_failed`, `deadline_exceeded`. 답에 붙는 `meta`는 `provider`, `conversation`, `sessionId`, `turnId`(본 대화만), `model`, `confirmedModel`
- `agent` 방식의 끝: 게임이 일을 거두거나 기한이 지나면 1초쯤 안에 턴을 중단. 세션 파일이 없어지거나 다른 세션의 것으로 바뀌면, 또는 세션 파일에 적힌 게임 프로세스가 끝나면 Codex를 닫고 종료(코드 0). 상태 폴더 하나에 하나만 돌고 둘째는 게임에 말을 걸기 전에 종료(코드 3). Windows 잡 객체에 들어가 실행 파일이 강제로 끝나도 띄운 Codex가 남지 않음. stdout에는 아무것도 쓰지 않고 stderr에는 요청 ID·종류·코드·걸린 시간만 적음
- `SECURITY.md`에 "Agent mode boundary"와 장애 시나리오 표 추가. 실행 파일이 다른 프로그램을 띄우는 것은 `agent` 방식뿐
- `agent` 방식은 가짜 Provider CLI와 가짜 게임(`rust/tests/agent_mode.rs`)으로만 확인. 진짜 Codex와 실제 게임에 붙여서는 아직 돌려 보지 않음
- Python Host(`src/game_runtime_mcp_host.py`)를 저장소에서 뺌. MCP Host는 단일 실행 파일(`game-runtime-mcp-host.exe`)만 제공. Python Host가 든 마지막 판은 0.6.0(`v0.6.0` 태그). `pip install`이 만들던 `game-runtime-mcp-host` 명령도 없어짐. 외부 Agent Session Adapter(`game_runtime_*_session.py`)는 그대로 Python
- `tests/parity`: 두 구현을 대조하던 검사를, 실행 파일의 답을 굳혀 둔 답(`expected_records.txt`, 0.6.0 실행 파일의 답 1,358건)과 견주는 검사로 바꿈. Python 판 조건(3.12.0) 없이 돌고, 가짜 Runtime은 정해 둔 포트(38611~38615)를 사용. 답을 다시 굳히는 명령은 `python -m parity --freeze`
- Python Host의 단위 테스트(`tests/host`)와 호출 정답 표를 만드는 도구(`rust/tools/make_call_vectors.py`)를 뺌. 호출 정답 표(`rust/testdata/python312_calls.jsonl`)는 0.6.0에서 굳힌 것을 그대로 사용
- Unity 입력 샘플 테스트(`tests/unity_sample/test_runtime_input.py`)가 실행 파일을 띄워 확인하게 바꿈
- Unity Bridge: 게임이 AI에게 맡길 일을 쌓아 두고 바깥에서 물어 가져가 답을 넣게 하는 선택 구성 요소 `GameRuntimeAgentQueue` 추가. 명령은 `runtime.agent.pending`·`runtime.agent.submit`·`runtime.agent.fail`, 견본 Manifest는 `examples/unity/runtime-agent.tools.json`. 구성 요소를 붙이지 않으면 기존 동작 그대로
- Unity Bridge: 맡길 일에 저장 범위·기한·옵션을 싣고 쓰는 중인 글과 답의 덧붙임을 받게 넓힘. `TryEnqueue`가 `AgentRequest`(`Scope`, `TimeoutSeconds`, `Options`, `OnProgress`)를 받는 모양을 더했고 지금 모양은 그대로 동작. `runtime.agent.pending`의 항목에 `scope`·`deadlineUnixMs`·`options`가 실리고(주지 않으면 빈 문자열과 0), `idsOnly`가 참이면 열려 있는 일의 `requestIds`만 반환. 기한이 지난 일은 대기 목록이 스스로 `deadline_exceeded`로 닫음. 새 명령 `runtime.agent.progress`(쓰는 중인 글 전체, 200,000자까지), `runtime.agent.submit`의 `meta`(JSON 글, 20,000자까지, `AgentReply.Meta`로 전달). 견본 Manifest `runtime-agent.tools.json`에 `runtime_agent_progress`와 새 인자를 더함
- Unity Bridge 패키지(`examples/unity/package.json`)에 패키지가 쓰는 Unity 기본 모듈을 의존성으로 적음(`com.unity.modules.imageconversion`·`jsonserialize`·`physics`·`unitywebrequest`). 이 모듈이 꺼진 프로젝트에 패키지를 붙이면 `Collider`를 찾지 못해 컴파일이 실패하던 것을 고침
- Unity Bridge: `runtime.capture_screenshot`이 파일을 만들지 않고 PNG를 답에 실어 보냄. 답은 `mimeType`·`base64`·`width`·`height`·`frameCount`이고 전의 `queued`·`path`는 없어짐. PNG가 3 MiB를 넘으면 넘지 않을 때까지 가로세로를 반씩 줄임. 화면을 그리지 않는 실행(배치 모드)에서는 `deferred_timeout`으로 답함. 저장 폴더 설정(`diagnosticsFolderName`)은 없어짐. 견본 Manifest 두 개의 이 Tool에서 `resultImagePath`를 빼고 설명을 고침
- Unity Bridge: 답을 나중에 보내는 명령 추가. `BindDeferred`로 등록하면 Handler가 `RuntimeReply`를 받아 같은 프레임이나 이후 프레임에 `Send`로 답함. 요청 제한 시간보다 1초 이른 기한까지 답이 없으면 Bridge가 `deferred_timeout`으로 닫음. 화면을 파일 없이 PNG로 잡는 `CaptureScreenPng` 추가
- 단일 실행 파일 소스에 Provider CLI와 말하는 바닥(`rust/src/provider`)을 더함. Python `game_runtime_agent_session.py`를 옮긴 것으로, 창 없이 띄우기와 `.cmd`·`.bat` 명령줄, 줄 단위 JSON-RPC(승인 요청은 모두 거절), 대화 ID 파일, 대화 기록을 다룸. `agent` 실행 방식이 사용. 테스트는 가짜 Provider CLI(`rust/tests/fake_agent`)만 띄움
- 단일 실행 파일 소스에 Codex 세션(`rust/src/provider/codex.rs`)을 더함. Python `CodexPersistentSession`(`game_runtime_codex_session.py`)을 옮긴 것으로, 보내는 요청과 오류 글이 같음. 본 대화 잇기, 곁가지 대화, 역할 기록을 넣은 새 대화, 저장 지점에서 가지치기, 다른 MCP 서버 끄기를 다룸. `agent` 실행 방식이 사용하고, Python 클래스도 그대로 둠. Python과 다른 곳 하나: 턴 도중 죽은 Codex가 중단 요청 때문에 인사 없이 다시 떠 있으면 다음 턴을 그 프로세스에 보내지 않고, 닫고 다시 띄워 인사한 뒤 저장된 대화를 이음
- 표준 라이브러리 정답 표를 만드는 도구 두 개(`rust/tools/make_test_vectors.py`, `make_unicode_table.py`)를 뺌. 정답 표(`rust/testdata/python312_vectors.txt`)와 문자 표(`rust/src/pycompat/unicode_table.rs`)는 CPython 3.12.0에서 굳힌 것을 그대로 쓰고 다시 만들지 않음. CI에서 표를 다시 만들어 견주던 단계도 뺌
- 단일 실행 파일: `resultImagePath`로 읽는 파일은 드라이브 문자로 시작하는 경로만 받음. 네트워크 공유(`\\server\share`)와 장치(`\\.\`) 경로는 읽지 않고 `Image not attached: image path must start with a drive letter.`를 덧붙임

## 0.6.0 — 2026-12-27

- Provider Session: Provider CLI가 `.cmd`·`.bat` 파일일 때 `cmd.exe`에 넘기는 명령줄을 직접 조립. 인자 안의 `"`, `&`, `|`, `%NAME%`가 명령이나 환경 변수로 읽히지 않고 적힌 그대로 전달. 줄바꿈이나 NUL이 든 인자는 `ValueError`로 거절(전에는 첫 줄바꿈에서 알림 없이 잘림). 경로에 공백이 있는 `.cmd`도 실행. `.exe`를 직접 실행하는 경우와 표준 입력으로 보내는 프롬프트는 그대로
- 단일 실행 파일: Runtime 답에 든 PNG를 MCP 그림으로 덧붙임. 답 안의 `mimeType`·`base64`, 또는 Manifest의 `resultImagePath`가 가리킨 파일 경로(파일 기록을 최대 3초 대기, 3 MiB 상한). 견본 Manifest의 `runtime_capture_screenshot`에 `resultImagePath` 지정. Python Host에는 없는 기능
- Unity Bridge: 여러 요청을 동시에 받는 설정 `MaxConcurrentRequests` 추가(기본 1, 지금까지와 같은 동작). 토큰 헤더 이름(`TokenHeaderName`), 포트 탐색 개수·요청 제한 값을 코드에서 정하는 속성, 요청 실행 시점을 게임이 정하는 `ProcessRequestsInUpdate`·`ProcessPendingRequests()`, 요청 시점 관측용 `IRequestObserver` 추가. 코드에서 만든 Bridge를 정리하는 `Shutdown()` 추가
- Unity Bridge: 이미 직렬화한 JSON을 그대로 돌려주는 `RuntimeCommandResult.OkJson` 추가. 게임이 `runtime.status`를 등록하면 기본 답 대신 게임의 답을 사용
- `examples/unity`를 Unity 패키지(`com.llcrowe.game-runtime-mcp-host`)로 참조할 수 있게 `package.json`과 `.meta`를 추가. 게임마다 Bridge를 복사하지 않고 `Packages/manifest.json`의 `file:` 한 줄로 같은 코드를 함께 사용
- 단일 실행 파일의 소스(`rust/src`)를 역할별 폴더(`connect/`, `manifest/`, `mcp/`, `pycompat/`)로 나눔. 동작은 그대로
- `examples/`에서 게임 하나에만 쓰는 Tool Manifest 두 개(`storyllmmaster.tools.json`, `llm-conversation-runtime.tools.json`)를 뺌. 각 게임 프로젝트로 옮김
- 기능 문서 8개(`NATIVE_HOST`, `MULTI_RUNTIME_SELECTION`, `RUNTIME_DIAGNOSTICS`, `TOOL_INPUT_VALIDATION`)를 `docs/`로 옮김
- Host 테스트를 `tests/host/`로, Unity 샘플 테스트를 `tests/unity_sample/`로 옮김

## 0.5.0 — 2026-12-26

- 단일 실행 파일 `game-runtime-mcp-host.exe`(`rust/`): MCP Host를 Rust로 옮긴 Windows x64 배포본. Python 없이 실행, 외부 crate 없음, 명령행 옵션·환경 변수는 Python Host와 같음
- 같은 동작의 기준은 Python 3.12.0에서 돌린 Python Host. Python Host는 계속 동작의 기준이며 그대로 사용 가능
- 연결 경계 강화 (Python Host와 실행 파일 공통, 기준은 `SECURITY.md`)
- 프록시 설정(환경 변수, Windows 시스템 설정) 미사용: Runtime에 직접 연결, Session Token이 든 요청이 프록시로 가지 않음
- `endpoint`는 http와 https만: `ftp:`·`file:`·`data:` 등은 아무것도 열지 않고 Tool 오류
- `https` endpoint 지원 (Python Host와 실행 파일 공통): Session Descriptor에 `tlsCertificateSha256`(Runtime TLS 인증서 DER의 SHA-256, 16진수 64자리)이 있을 때만 연결. TLS 1.2, ECDHE 키 교환과 AES-GCM 조합만, 서버 이름(SNI) 미전송, 인증서는 지문으로만 확인(인증 기관·이름·유효기간 미확인), 연결 대상은 http와 같은 숫자 loopback 주소만
- TLS 연결 실패와 지문 불일치는 요청을 보내기 전의 거절: 기억한 Session이면 다시 찾고 다른 Session이 잡히면 1회 재전송. 오류는 고정 문장(`SECURITY.md`)
- 실행 파일의 `https`는 Windows SChannel 사용, Windows 10 1809 이상. 확인 범위: Python Host는 로컬 TLS 서버를 띄운 테스트(`tests/test_host_tls.py`), 실행 파일은 단위 테스트(연결 전 검사, 첫 인사 구성, 연결 실패 결과)까지이며 TLS 서버와의 전체 연결 테스트와 두 구현의 프로세스 대조는 아직 없음
- `examples/unity`의 Adapter 샘플은 계속 http로 게시. `https`로 게시하는 Adapter는 아직 없음
- 연결 대상은 숫자 loopback 주소(`127.0.0.0/8`, `::1`)만: user info·`%` 표기·IPv6 zone이 든 주소는 연결하지 않고 Tool 오류
- 포트는 숫자만으로 적은 0~65535만: `+8765`·`8_765`·65535를 넘는 값은 연결하지 않고 Tool 오류
- Runtime 응답 상한 64 MiB (상태 줄·헤더·조각 틀 포함): 넘는 응답과 더 큰 `Content-Length`를 적은 응답은 Tool 오류, Host는 계속 동작
- UTF-8로 쓸 수 없는 글자(짝 없는 서러게이트)가 답에 들어가면 `\uXXXX`로 표기, Host는 계속 동작
- 동작 변경: Python Host는 전에 프록시 설정을 따랐고, http가 아닌 주소를 열었고, 위 표기의 주소·포트로 연결을 시도했고, 응답을 크기 제한 없이 읽었고, 짝 없는 서러게이트를 쓰다가 종료했음. 위 경계에 걸리지 않는 Descriptor와 응답의 동작은 그대로
- 두 구현이 다르게 답하는 입력은 세 가지: 1,000단계보다 깊게 겹친 JSON, `User-Agent` 값, `--help`·stderr 문구. 내용은 `NATIVE_HOST.ko.md`의 "알고 두는 차이"
- 두 구현 대조 테스트 `tests/parity`와 Python 3.12.0 표준 라이브러리에서 뽑은 정답 표(`rust/testdata`)
- 연결 경계 테스트: 소켓만 가짜로 바꾼 Python Host 단위 테스트(`tests/test_host_transport.py`), 두 구현의 경계 답 대조(`tests/parity/cases_boundary.py`)
- Agent Skill 보강: 연결 범위(같은 PC의 http loopback만), Endpoint 거절·응답 상한 초과 대응, Host 갱신 뒤 MCP 서버 재연결, 설치본 교체 안내
- README 보강: Host 갱신 뒤 MCP 서버 재연결, Skill 설치본 다시 설치, 문제 해결 항목(다른 PC의 Runtime 연결·응답 상한 초과·갱신 뒤 이전 동작)
- GitHub Actions: Rust 단위 테스트·빌드·대조 작업 추가, `v*` 태그에서 실행 파일과 SHA-256을 Release 초안에 첨부
- 패키징 계약 테스트: `rust/Cargo.toml`과 `pyproject.toml`의 버전 일치
- Unity 개발 환경에서 선택적으로 등록하는 가상 마우스·키보드·문자 입력 명령과 별도 입력 도구 명세 추가
- 자동 탐색으로 찾은 Session 기억: Descriptor가 바뀌거나 호출이 실패하기 전에는 Tool 호출마다 `LocalLow`를 다시 검색하지 않음
- 기억한 Session이 연결을 거부하거나 Session Token을 거절(HTTP 401)하면 같은 호출 안에서 재탐색 후 다른 Session일 때 1회 재전송, 명령이 실행됐을 수 있는 실패는 재전송 없음
- 동작 변경: 기억한 Runtime에 대한 호출이 성공하고 Descriptor가 그대로인 동안에는 다른 파일로 게시된 같은 Product의 더 새로운 Session으로 자동 전환하지 않음
- Runtime Adapter 계약 명시: Session Token 확인은 명령 처리보다 먼저, HTTP 401은 Token 불일치에만 사용
- 자동 탐색 순서: `LocalLow/<회사>/<제품>` 바로 아래를 먼저 확인하고, 조건에 맞는 Session이 거기에 없을 때만 `LocalLow` 전체 검색 (Runtime이 켜져 있을 때 탐색하는 호출이 전체 검색을 하지 않음)
- 동작 변경: `LocalLow/<회사>/<제품>` 바로 아래에 조건에 맞는 Session이 있으면 다른 깊이의 폴더에 있는 더 새로운 Session을 선택하지 않음

## 0.4.0 — 2026-12-13

- 배포 모듈 목록에 `game_runtime_grok_acp_session` 추가: 설치 패키지에서도 `GrokPersistentSession` import 가능
- 배포 목록과 `src/` 모듈의 일치를 확인하는 패키징 계약 테스트
- `GrokPersistentSession`: Grok ACP 자식 프로세스 1개를 유지하며 저장 범위별 대화 연속성 제공
- Grok 전송기의 자동 인증·설정 복사 제거, 세션 동의와 실행 프로필 확인 뒤에만 시작
- 저장 대화 복원·분기, 행동 해석용 독립 요청 문맥, 취소된 턴 분리, 추론량 확인 등 Provider Session 보강
- Tool Manifest `inputSchema`의 의존성 없는 부분집합을 Host에서 사전 검증
- 잘못된 Tool 인자의 Runtime 전달 차단과 JSON-RPC `-32602` 응답
- `--session-instance`·`--session-role` 기반 다중 Runtime 선택
- 기본 Session 이름과 접미사형 Session 파일 동시 검색
- 구형 Unity 샘플 경로를 참조하던 Host 테스트 제거
- Windows Python 구문 검사·단위 테스트 GitHub Actions
- 공통 `GameRuntimeMcpBridge` 기반 Unity 통합 샘플
- Owner 단위 원자적 `RegisterAll`·`UnregisterAll` 명령 등록
- 게임 상태·주변 조회·이동·상호작용·채팅 샘플
- Bridge 내장 Build·Log·Metrics·Screenshot 진단
- 실행별 Token·Loopback Listener·메인 스레드 처리 예산
- 시작 전 Timeout과 실행 여부 불명 Timeout 구분
- 한글 XML Summary 주석과 한글 중심 연동 문서
- 낮은 추론량 연결·행동·검증 Skill
- 통합 Tool Manifest 정적 계약 테스트
- 연결·진단·게임 행동 PlayMode 왕복 테스트
- 중복 Unity Bridge·진단 Provider·게임 플레이 샘플 폴더 제거

## 0.3.0 — 2026-09-04

- Added provider-neutral JSON-RPC subprocess, session-descriptor, and append-only audit-stream primitives.
- Added a reusable persistent Codex app-server adapter with isolated utility threads.
- Added a resumable Grok Build headless adapter using `--output-format json`, `--json-schema`, and `--resume` rather than a consumer-owned ACP lifecycle.
- Added save-scope-friendly provider session persistence and isolated Grok homes that copy authentication without inheriting personal MCP/plugin configuration.
- Added regression coverage for provider session persistence, Grok resume recovery, utility isolation, and ACP permission rejection.

## 0.2.0 — 2026-08-19

- Added a copy-ready Unity C# runtime adapter sample with explicit scene placement, loopback token authentication, bounded main-thread dispatch, a companion tool manifest, and a PlayMode round-trip test.
- Added English and Korean Unity sample setup, extension, and security guidance.

## 0.1.0 — 2026-08-18

- Published the dependency-free MCP stdio host as an independent project.
- Added explicit loopback-only endpoint validation and per-session token forwarding.
- Rejected runtime HTTP redirects so session credentials remain inside the loopback boundary.
- Added session rediscovery for Unity runtime restarts.
- Added example manifests for generic runtimes, StoryLLMMaster, and LLMConversationRuntime.
- Added English and Korean setup, configuration, security, and troubleshooting documentation.
