# Changelog

All notable changes to this project are documented in this file.

## 미출시

- 단일 실행 파일 `game-runtime-mcp-host.exe`(`rust/`): MCP Host를 Rust로 옮긴 Windows x64 배포본. Python 없이 실행, 외부 crate 없음, 명령행 옵션·환경 변수는 Python Host와 같음
- 같은 동작의 기준은 Python 3.12.0에서 돌린 Python Host. Python Host는 계속 동작의 기준이며 그대로 사용 가능
- 실행 파일만의 거절: http가 아닌 `endpoint`, loopback 숫자 주소가 아닌 연결 대상 표기, 숫자만으로 적지 않았거나 65535를 넘는 포트. 프록시 설정은 쓰지 않음. 전체 목록은 `NATIVE_HOST.ko.md`의 "알고 두는 차이"
- 두 구현 대조 테스트 `tests/parity`와 Python 3.12.0 표준 라이브러리에서 뽑은 정답 표(`rust/testdata`)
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
