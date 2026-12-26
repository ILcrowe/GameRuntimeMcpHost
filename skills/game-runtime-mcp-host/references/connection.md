# 런타임 연결

## 정상 연결

```text
Tool 노출 확인
-> 다중 Session이면 Instance·Role 선택
-> runtime_status
-> Product / Process / Scene 확인
-> 필요 시 runtime_build_info
-> 요청 작업
```

Host의 책임: 전송과 Session 선택.

게임 Adapter의 책임:

```text
허용 Command
권한
합법 행동
권위 상태 변경
```

## 연결 범위

- Host와 Runtime은 같은 PC. `endpoint`는 `http://127.0.0.1:<포트>/` 또는 `https://127.0.0.1:<포트>/` 꼴(숫자 loopback 주소)만
- 다른 PC의 Runtime, 프록시 경유 연결 없음. 요청받으면 기능 미지원 보고
- `https` Session은 Descriptor에 `tlsCertificateSha256`(Runtime 인증서 지문)이 있어야 연결. 지문 값을 지어내거나 고쳐 쓰지 않음. 지문이 없거나 인증서와 다르면 Runtime 쪽 게시 문제로 보고
- Descriptor는 Runtime이 게시. `endpoint`를 고쳐 쓰거나 프록시·터널을 만들어 우회 금지

## 다중 Session

같은 Product의 Runtime이 여러 개면 MCP Client 등록 단계에서 대상을 고정.

```text
--session-instance client-01
--session-role client
```

선택 우선순위:

1. `product`
2. `instanceId`
3. `role`
4. 일치 후보 중 최신 Descriptor

`LocalLow/<회사>/<제품>` 바로 아래에 일치 후보가 있으면 그 안에서만 선택. 거기에 없을 때만 `LocalLow` 전체에서 선택. 다른 깊이의 폴더에 있는 Descriptor는 더 최신이어도 앞의 경우에는 후보 아님.

Descriptor에 `instanceId`가 없으면 `game-runtime-mcp-session-client-01.json` 같은 파일명 접미사로 Instance 선택 가능.

`role` 선택은 Descriptor의 `role` 필드 필요.

선택 뒤 `runtime_status`에서 Product·Process·Scene 재확인. 대상 불일치 시 상태 변경 중단.

Host는 선택한 Session을 기억. 기억한 Runtime에 대한 호출이 성공하고 Descriptor가 그대로면 다른 파일로 게시된 더 새로운 Session으로 자동 전환하지 않음. 기억한 Descriptor가 덮어써지면 선택 기준을 다시 적용하므로, 덮어쓴 Runtime이 선택 조건에 맞을 때만 그 Runtime으로 전환.

Descriptor 변경·삭제·호출 실패 뒤에는 다음 호출에서 재탐색. 호출 실패는 연결·HTTP 오류이며, Runtime이 `ok=false`로 답한 결과(`isError=true`)는 해당 없음. 단, 기억한 Session이 연결을 거부하거나 Session Token을 거절(HTTP 401)하면 같은 호출 안에서 재탐색하고, 다른 Session이 선택되면 그 Runtime으로 1회 재전송.

재탐색에서는 오류 없이 대상이 바뀔 수 있고, 같은 호출 안의 재전송은 상태 변경 호출 자체에서도 일어남. 여러 Runtime이 함께 떠 있으면 선택자로 대상 고정. 고정하지 않았으면 상태 변경 전과 뒤에 `runtime_status`로 대상 재확인.

## Session 없음

- 게임 플레이 상태 변경 중단
- 일치하는 Runtime Session 없음 보고
- Runtime의 Session Descriptor 게시 뒤 읽기 Tool 재호출
- `--session-name`·`--session-product` 자동 탐색 사용 시 다음 호출에서 재탐색
- Instance·Role 선택자 오타 확인

## Connection Refused·오래된 Endpoint

- 행동 실행 여부 추측 금지
- Session 재탐색
- 읽기 전용 `runtime_status` 재호출
- 새 Runtime 정상 응답 뒤 작업 재개

## Endpoint 거절

오류 문구: `Runtime endpoint must use the http or https scheme.`, `Runtime session tlsCertificateSha256 must be 64 hexadecimal characters when the endpoint uses https.`, `Runtime endpoint host must be a plain numeric loopback address …`, `Runtime endpoint port must be a number from 0 to 65535 …`, `unknown url type: …`(주소 종류를 적지 않은 `endpoint`)

- Host가 그 주소로 연결하지 않고 거절. 명령은 그 Runtime에 전달되지 않음
- `https`에서 `<urlopen error Runtime endpoint TLS handshake failed.>`·`<urlopen error Runtime endpoint certificate does not match tlsCertificateSha256.>`는 TLS를 맺지 못했거나 인증서가 지문과 달라 명령을 보내지 않은 거절. `Runtime endpoint TLS connection failed.`는 TLS가 맺어진 뒤의 실패이므로 명령 실행 여부를 추측하지 않고 읽기 전용 Tool로 상태 확인
- 같은 호출 반복 금지. Descriptor의 `endpoint` 문제로 보고 (`http://127.0.0.1:<포트>/` 꼴 필요)
- Runtime의 Descriptor 재게시 뒤 읽기 전용 `runtime_status` 재호출

## 응답 상한 초과

오류 문구: `Runtime response is larger than 67108864 bytes.` (호출 하나의 Runtime 응답 64 MiB 초과)

- 명령은 실행됐을 수 있음. 행동 실행 여부 추측 금지
- 같은 호출 반복 금지. 읽기 전용 호출로 상태 재확인
- 응답을 줄이는 인자가 있으면 줄여서 재조회, 없으면 Adapter 문제로 보고

## 인증 실패

Runtime 재시작 시 Session Token 교체 가능.

```text
Token 요청·출력 금지
-> 읽기 전용 상태 호출
-> Host의 최신 Descriptor 재로딩
-> 계속 실패 시 상태 변경 중단
```

## Protocol 불일치

- 반복 재연결 금지
- 상태 변경 중단
- 기대·실제 Protocol Version 보고
- Host·Adapter 호환성 문제로 분류

## 작업 중 Runtime 재시작

```text
runtime_status 재확인
-> 필요 시 runtime_build_info
-> 이전 Process·Session 가정 폐기
-> 최소 상태 재조회
-> 다음 행동
```

## Host 갱신 뒤

- 이미 떠 있는 Host 프로세스는 갱신 전 코드·실행 파일로 계속 동작
- MCP Client에서 서버 재연결 또는 Client 재시작 뒤 읽기 전용 `runtime_status`
- 여러 Client·대화가 각자 Host를 띄운 경우 각각 재연결

## 대상 식별 우선순위

1. Product·Runtime 이름
2. Instance ID·Role
3. Process ID·Session ID
4. Build GUID·Build ID
5. Source Revision·Version

다른 Product·Instance 또는 오래된 Build 확인 시 상태 변경 중단.
