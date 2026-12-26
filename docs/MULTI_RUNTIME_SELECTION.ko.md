# 다중 Runtime 선택

같은 제품의 Player·Client·Server를 여러 개 실행할 때 Host가 대상 Session을 고정하는 방법.

## Session 검색

`--session-name`에 Wildcard가 없으면 Host는 두 패턴을 함께 검색한다.

```text
game-runtime-mcp-session.json
game-runtime-mcp-session-*.json
```

검색 순서:

```text
LocalLow/<회사>/<제품> 바로 아래 (Unity의 Application.persistentDataPath)
-> 조건에 맞는 Descriptor가 거기에 없으면 LocalLow 전체
```

`<회사>/<제품>` 바로 아래에 조건에 맞는 Descriptor가 있으면 Host는 `LocalLow` 전체를 검색하지 않는다. 이때 더 깊은 폴더나 `LocalLow/<회사>` 바로 아래처럼 다른 깊이에 있는 Descriptor는 더 최근 것이어도 후보가 아니다. 그 자리에 조건에 맞는 것이 없으면(다른 Product의 Descriptor나 읽을 수 없는 파일만 있는 경우 포함) 전체에서 찾는다.

선택자가 없으면 탐색할 때, 후보가 나온 단계 안에서 다음 기준으로 선택:

```text
Product가 일치하는 후보
-> 가장 최근에 갱신된 Session Descriptor
```

## 선택 시점

Host는 Session을 한 번 찾으면 기억하고, 아래 경우 전까지 `LocalLow`를 다시 검색하지 않는다.

```text
기억한 Descriptor가 사라지거나 다시 쓰임
-> 다음 호출에서 처음부터 재탐색

호출 실패
-> 기억 폐기, 다음 호출에서 처음부터 재탐색

기억한 Session이 명령을 실행하지 않고 거절 (연결 거부, 또는 Session Token 불일치로 HTTP 401)
-> 같은 호출 안에서 재탐색, 다른 Session이 선택되면 1회 재전송
```

방금 탐색한 Session이 거절하면 재탐색 없이 오류를 돌려준다. 재탐색에서 같은 Session이 다시 선택된 경우에도 재전송하지 않는다.

HTTP 401을 실행 전 거절로 보는 것은, Runtime Adapter가 Session Token을 명령보다 먼저 확인하고 Token이 맞지 않을 때만 401을 돌려준다는 전제에 기댄다. 명령을 처리한 뒤 401을 돌려주는 Adapter에서는 같은 명령이 두 Runtime에서 한 번씩 실행될 수 있다.

Host는 고른 Descriptor를 다시 읽어 선택 조건에 맞는지 확인한 뒤 기억한다. 탐색하는 사이에 그 Descriptor가 조건에 맞지 않게 다시 쓰였으면 기억하지 않고 다음 호출에서 다시 탐색한다. 이때 그 한 번의 호출은 이미 고른 Descriptor로 전송된다.

Timeout·연결 끊김·401이 아닌 HTTP 오류처럼 명령이 실행됐을 수 있는 실패는 재전송하지 않는다. 살아 있는 Runtime이 HTTP 오류(예: 504)로 답한 경우도 호출 실패이므로, 다음 호출은 다시 탐색하고 그때 선택 기준에 따라 대상이 바뀔 수 있다.

Runtime이 HTTP 200으로 돌려준 `ok=false` 응답은 연결이 정상이므로 호출 실패로 보지 않는다. MCP 결과에서는 `isError=true`로 보이지만 Host는 기억을 유지한다.

기억한 Runtime에 대한 호출이 성공하고 그 Descriptor가 그대로인 동안에는, 같은 Product의 더 새로운 Session이 다른 파일로 게시돼도 대상이 바뀌지 않는다. 기억한 Descriptor가 덮어써지면 다음 호출에서 선택 기준을 처음부터 다시 적용한다. 덮어쓴 Runtime이 선택 조건에 맞지 않으면 다른 후보가 선택되거나 Session 없음 오류가 난다.

기억한 Runtime의 Descriptor가 다시 쓰이는 중이거나 Runtime이 재시작하는 사이에 호출이 들어오면, 조건에 맞는 다른 Runtime이 선택돼 기억될 수 있다. 그 뒤에는 원래 Runtime이 돌아와도, 새로 기억한 Runtime에 대한 호출이 성공하는 동안 대상이 바뀌지 않는다.

여러 Runtime을 함께 실행하면 Instance마다 파일 이름을 다르게 하고 `--session-instance`·`--session-role`로 대상을 고정한다. 선택자에 맞는 Runtime이 하나일 때 대상이 고정되며, 고정한 대상을 바꾸려면 선택자(등록 인자 또는 환경 변수)를 바꾸고 Host를 다시 시작한다. 선택자 없이 쓰는 Host는 이전 Runtime에 대한 호출이 실패하거나(Runtime 종료 포함) Host가 다시 시작되면 다시 탐색하고, 그때 위 검색 순서에서 가장 최근에 갱신된 Descriptor를 고른다.

Host가 탐색할 때(첫 호출, 또는 기억이 풀린 뒤) 조건에 맞는 가장 최근 Descriptor가 이미 종료된 Runtime이 남긴 것이면, 살아 있는 다른 Runtime이 있어도 그 Descriptor가 선택돼 호출이 실패한다. 대개 연결 거부이고, 그 포트를 다른 Runtime이 쓰고 있으면 HTTP 401이다. `<회사>/<제품>` 바로 아래에 남은 Descriptor는, 살아 있는 Runtime이 다른 깊이의 폴더에 게시한 Descriptor보다 오래됐어도 먼저 선택된다. 남은 Descriptor를 지우거나, 그 Descriptor가 맞지 않는 선택자로 대상을 지정한다. 살아 있는 Runtime을 이미 기억한 Host는 그 호출이 성공하는 동안 영향을 받지 않는다.

기억한 Runtime이 Descriptor를 남긴 채 종료되면 다음 호출은 연결 거부를 확인한 뒤(Windows에서 약 2초) 다시 찾는다. 그 포트를 다른 Runtime이 이어받아 Token 불일치(HTTP 401)로 거절하면 같은 방식으로 다시 찾는다. 그 포트를 Token을 확인하지 않는 다른 프로그램이 이어받아 HTTP 200과 JSON으로 답하면 호출이 실패하지 않으므로 Host는 다시 찾지 않는다. 이때는 남은 Descriptor를 지운다. 재전송에는 호출 제한 시간이 처음부터 다시 적용되므로, 한 번의 호출이 제한 시간의 약 두 배에 탐색 시간을 더한 만큼 걸릴 수 있다. `DiscoveringRuntimeClient`를 직접 쓰면서 호출 제한 시간을 약 2초 이하로 주면, 연결 거부 대신 Timeout으로 실패하고 다음 호출에서 다시 찾는다.

기억은 Host Process(`DiscoveringRuntimeClient` 객체)마다 따로다. Host를 여러 개 띄우면 Host마다 다른 Runtime을 기억할 수 있다.

## Instance 선택

Runtime Adapter가 Descriptor에 `instanceId`를 기록하는 방식:

```json
{
  "product": "ExampleGame",
  "instanceId": "client-01",
  "role": "client"
}
```

Host:

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product ExampleGame `
  --session-instance client-01 `
  --session-role client `
  --tools-file C:\path\to\game-runtime.tools.json
```

환경 변수:

```text
GAME_RUNTIME_MCP_SESSION_INSTANCE
GAME_RUNTIME_MCP_SESSION_ROLE
```

## Unity 통합 샘플

현재 Unity Bridge의 공개 `SessionFileName`을 Instance별로 다르게 설정할 수 있다.

```csharp
bridge.SessionProductName = "ExampleGame";
bridge.SessionFileName =
    "game-runtime-mcp-session-client-01.json";
```

Host의 `--session-instance client-01`은 Descriptor에 `instanceId`가 없어도 파일명 접미사 `-client-01`을 식별한다.

`--session-role`은 Descriptor의 `role` 필드가 필요하다. 기본 Unity 샘플에서 Role이 필요하면 다음 중 하나 사용.

```text
1. Instance ID에 Role 포함
   client-01 / server-01

2. 게임 소유 Session Descriptor 확장에서 role 게시
```

## 권장 이름

```text
client-01
client-02
server-01
spectator-01
```

한 Runtime에 연결된 뒤 `runtime_status`로 Product·Process·Scene 재확인. 대상이 다르면 상태 변경 중단.
