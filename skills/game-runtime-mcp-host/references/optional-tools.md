# 선택 Tool: 가상 입력·맡길 일

게임이 붙였을 때만 노출되는 두 묶음. 노출되지 않았으면 기능 미노출 보고.

## 가상 입력 (`runtime_input_*`)

게임 안의 가상 마우스·키보드. 편집기와 개발 빌드에서만 등록. 운영체제 커서 이동·창 활성화 없음.

사용 기준:

```text
요청과 일치하는 게임 소유 Tool 존재 -> 그 Tool
화면 조작 자체가 검증 대상, 또는 일치하는 Tool 없음 -> 가상 입력
```

순서:

```text
runtime_input_status
-> 동작 1개 (runtime_input_mouse / runtime_input_key / runtime_input_text)
-> runtime_input_status에서 busy == false, pending == 0
-> 게임 상태 Tool로 실제 결과 확인
-> 다음 동작
-> 끝나면 runtime_input_reset
```

- 동작의 성공 응답은 접수. 실행 결과 아님
- 좌표는 화면 왼쪽 아래가 원점인 픽셀
- `down`으로 누른 버튼·키는 같은 버튼·키의 `up`으로 해제. 조합키는 누름 -> 한 번 누르기 -> 해제 순서
- 처리 중에는 `runtime_input_status`와 `runtime_input_reset`만 가능
- `runtime_input_status`의 `pick`은 참고 정보. 권위 상태 대체 금지

오류:

| 코드 | 처리 |
|---|---|
| `INPUT_BUSY` | `runtime_input_status` 조회 뒤 대기 |
| `INPUT_TIMEOUT` | `runtime_input_reset` 뒤 처음부터 |
| `input_rejected` | 응답의 사유 확인. 같은 인자 재호출 금지 |
| `input_unavailable` | 게임에 입력 모듈 없음. 기능 미노출 보고 |
| `unknown_command` | 게임에 입력 처리기 없음. 기능 미노출 보고 |

## 맡길 일 (`runtime_agent_*`)

게임이 AI에게 맡긴 일의 대기 목록. 보통은 실행 파일의 `agent` 실행 방식이 가져가 답을 넣음.

사용 기준:

```text
대기 목록 관찰 -> runtime_agent_pending (읽기)
답 넣기·실패 알림 -> 사용자가 이 Client에 답을 맡긴 경우만
```

먼저 닫은 쪽의 답만 받아들여짐. `agent` 실행 방식이 처리 중인 게임에 `runtime_agent_submit`·`runtime_agent_fail`을 보내면 그 일이 먼저 닫혀 원래 답이 버려짐.

순서 (답을 맡은 경우):

```text
runtime_agent_pending (작은 limit)
-> requestId 보존, kind·content·options·deadlineUnixMs 확인
-> 필요 시 runtime_agent_progress (지금까지 쓴 전체)
-> runtime_agent_submit 1회 또는 runtime_agent_fail 1회
```

- `runtime_agent_pending`은 가져가도 목록에서 빠지지 않음. 처리 중인 `requestId`를 기억해 두 번 처리 금지
- 열려 있는지 확인: `runtime_agent_pending`의 `idsOnly`
- `request_not_found` → 이미 닫혔거나 기한 지남. 재제출 금지
- `reply_handler_failed` → 게임이 답을 처리하다 실패했고 그 일은 닫힘. 재제출 금지
- `progress_handler_failed` → 그 일은 열린 채. 답은 계속 넣을 수 있음
- Timeout·응답 상한 초과 뒤 `runtime_agent_submit` 재호출 전 `idsOnly`로 열림 여부 확인
- 답과 쓰는 중인 글은 게임의 요청 크기 제한 안(기본 65,536바이트)
