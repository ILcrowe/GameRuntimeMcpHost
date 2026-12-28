# Unity runtime MCP sample

[한국어 가이드](README.ko.md)

Copy-ready Unity Player adapter with one bridge for transport, command registration, generic diagnostics, and game-owned actions.

## Structure

```text
MCP client
  -> stdio JSON-RPC
  -> GameRuntimeMcpHost
  -> token-authenticated 127.0.0.1 HTTP RPC
  -> GameRuntimeMcpBridge
     ├─ runtime status and diagnostics
     └─ registered game commands
          -> SampleGameRuntimeHandler
```

## Files

| File | Purpose |
|---|---|
| `Runtime/GameRuntimeMcpBridge.cs` | Session, token, listener, main-thread queue, command registry, diagnostics |
| `Runtime/GameRuntimeAgentQueue.cs` | Optional queue of work the game hands to an AI, with the commands to ask for it and answer it |
| `Runtime/SampleGameRuntimeHandler.cs` | State, surroundings, movement, interaction, chat |
| `Runtime/SampleRuntimeMcpInteractable.cs` | Inspector-attachable interaction sample |
| `game-runtime.tools.json` | MCP tool schemas and Unity RPC command mappings |
| `runtime-agent.tools.json` | Tool schemas for the optional AI work queue |
| `Tests/GameRuntimeMcpTests.cs` | PlayMode round-trip coverage |

`SampleRuntimeMcpInteractable` remains a separate file because an Inspector-attachable Unity `MonoBehaviour` needs a matching script file name.

## Setup

1. Add this folder to the Unity project as a package in `Packages/manifest.json`: `"com.llcrowe.game-runtime-mcp-host": "file:<path to this repository>/examples/unity"`. Several projects then share one bridge. Reference `lLCroweTool.GameRuntimeMcpHost.UnitySample` from other assembly definitions. The package declares the built-in Unity modules it uses (Physics, JSON Serialize, Screen Capture, and Unity Web Request for the tests), so they are enabled with it. To keep the code inside the project instead, copy `Runtime` into it and enable those modules in the Package Manager yourself.
2. Add `GameRuntimeMcpBridge` to a runtime-services object.
3. Add `SampleGameRuntimeHandler` to the controlled entity.
4. Assign `Controlled Entity`.
5. Add a Collider and `SampleRuntimeMcpInteractable` to a nearby test object.
6. Get the host (`game-runtime-mcp-host.exe` from a GitHub release, or `cargo build --release` in `rust`; see [`docs/NATIVE_HOST.md`](../../docs/NATIVE_HOST.md)) and start it.

```powershell
game-runtime-mcp-host.exe `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file C:\path\to\GameRuntimeMcpHost\examples\unity\game-runtime.tools.json
```

## Tools

Diagnostics:

```text
runtime_status
runtime_build_info
runtime_logs_read
runtime_metrics_snapshot
runtime_capture_screenshot
```

Gameplay:

```text
get_game_state
get_surroundings
player_move_to
player_interact
send_in_game_chat
```

## Game command registration

```csharp
bindingList = new[]
{
    GameRuntimeMcpBridge.Bind(
        "inventory.get_state",
        HandleGetInventory),
    GameRuntimeMcpBridge.Bind(
        "inventory.use_item",
        HandleUseItem)
};

bridge.RegisterAll(this, out string error, bindingList);
```

Cleanup:

```csharp
bridge.UnregisterAll(this);
```

Results:

```csharp
return GameRuntimeMcpBridge.RuntimeCommandResult.Ok(data);
```

```csharp
return GameRuntimeMcpBridge.RuntimeCommandResult.Fail(
    "inventory_unavailable",
    "Inventory is unavailable.");
```

Return already-serialized JSON with `RuntimeCommandResult.OkJson(json)`. A game may register `runtime.status` to replace the built-in answer; the other four diagnostics commands cannot be registered.

Commands that answer later: register a command with `BindDeferred` when the answer cannot be built where the request arrives. The handler receives a `RuntimeReply` and calls `Send` once, in the same frame or a later one.

```csharp
GameRuntimeMcpBridge.BindDeferred(
    "game.capture",
    (requestJson, reply) =>
        bridge.CaptureScreenPng((png, width, height) =>
            reply.Send(png == null
                ? GameRuntimeMcpBridge.RuntimeCommandResult.Fail(
                    "capture_failed",
                    "The screen could not be read.")
                : GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                    new CaptureResult
                    {
                        mimeType = "image/png",
                        base64 = Convert.ToBase64String(png),
                        width = width,
                        height = height
                    }))));
```

- `Send` works once, on the Unity main thread. A second call, or a call after the reply is closed, returns `false`
- The bridge closes the request with `deferred_timeout` when no answer arrives by one second before the request timeout (`RequestTimeoutSeconds`)
- `RuntimeReply.IsOpen` is `false` once the bridge has stopped
- A request that is waiting for its answer holds one concurrent-request slot (`MaxConcurrentRequests`)
- `CaptureScreenPng` writes no file and delivers the screen as a PNG at the end of the frame. A PNG larger than 3 MiB is halved in width and height until it fits. In a run that does not draw the screen (batch mode) the result never arrives

Settings a game sets from code (before `StartBridge`):

| Property | Default | Purpose |
|---|---|---|
| `SessionFileName`, `SessionProductName`, `PreferredPort`, `PortSearchCount` | sample values | Session file name, product name, port |
| `TokenHeaderName` | `X-Game-Runtime-Token` | Header that carries the token. Written to `tokenHeader` in the session file |
| `MaxRequestBytes`, `RequestTimeoutSeconds`, `MaxRequestsPerFrame` | 65536, 10, 8 | Request limits |
| `MaxConcurrentRequests` | 1 | Requests held at once. 1 handles one at a time. With 2 or more, each request gets a worker thread, and the listener stops accepting while all slots are in use |
| `ProcessRequestsInUpdate` | true | When off, the bridge's Update does not run requests. The game calls `ProcessPendingRequests()` where it wants in its own Update |
| `RequestObserver` | null | An `IRequestObserver` that sees each request stage (accepted, queued, dispatch start, dispatch end, response). For call timing |

Commands always run one at a time on the Unity main thread.

When the game creates the bridge from code, clean it up with `Shutdown()` instead of `Destroy`. It stops listening, clears registrations, and releases `Instance` immediately, so a bridge created in the same frame does not pick up the one being torn down.

Keep related commands in one handler while they share dependencies and lifetime. Split only at a real service, authority, or lifecycle boundary.

## Recommended low-reasoning order

```text
runtime_status
-> runtime_build_info when build identity matters
-> get_game_state
-> get_surroundings
-> player_move_to
-> get_game_state until movement completes
-> get_surroundings to refresh target identity
-> player_interact
-> verify authoritative game state
```

## Work handed to an AI

An optional component that lets the game hand work to an AI and get the answer back. The game only queues the work. The outside (an AI, or a program that calls one for it) asks "is there anything to do?", takes the work, and puts the answer in. Asking an AI game master to narrate a scene is one example. The game decides what the work says, what the answer looks like, and the prompt; this component only carries them.

```text
game code ─ TryEnqueue ─▶ queue ◀─ runtime_agent_pending ─ outside
game code ◀─ onReply ──── queue ◀─ runtime_agent_submit · runtime_agent_fail ─ outside
game code ◀─ OnProgress ─ queue ◀─ runtime_agent_progress ─ outside
```

Setup:

1. Add `GameRuntimeAgentQueue` to the bridge object. Without it the four commands are not registered and the bridge behaves as before. If a command name is already taken, the existing owner stays and this whole set is skipped.
2. Add the four tools in `runtime-agent.tools.json` to the manifest the host reads. The host reads one manifest file, so merge the `tools` arrays into one file.

From game code:

```csharp
GameRuntimeAgentQueue queue = GameRuntimeAgentQueue.Instance;
if (queue != null &&
    queue.TryEnqueue("gm.scene", promptText, OnAgentReply, out string requestId, out string error))
{
    // Keep requestId to withdraw the work later with Cancel(requestId).
}

void OnAgentReply(GameRuntimeAgentQueue.AgentReply reply)
{
    if (reply.Success)
    {
        // Read reply.Result in the format the game chose.
    }
    else
    {
        // Use reply.Code and reply.Message to pick what the game does instead.
    }
}
```

- `kind` is a 1–64 character name for the sort of work. `content` is the string the AI reads. To exchange JSON, put JSON text in the string.
- Each piece of work comes back to `onReply` exactly once: an answer, a reported failure, a passed deadline (`deadline_exceeded`), or a close (`agent_queue_closed`, when the component is disabled). Work withdrawn with `Cancel` does not come back.
- Defaults: 64 waiting pieces of work, 200,000 characters of content each. Change them in the Inspector or through the properties.
- Without a deadline there is no time limit on waiting. When an answer is late, the game withdraws the work with `Cancel` and decides what to do instead.
- Call `TryEnqueue` and `Cancel` on the Unity main thread.

Use `AgentRequest` when the work needs a storage scope, a deadline, options, or the text being written. With only `Kind` and `Content` set it behaves exactly like the short form above.

```csharp
var request = new GameRuntimeAgentQueue.AgentRequest
{
    Kind = "gm.scene",
    Content = promptText,
    Scope = "scenario/slot_1/run_a",
    TimeoutSeconds = 120f,
    Options = "{\"model\":\"…\"}",
    OnProgress = textSoFar => preview.text = textSoFar
};
queue.TryEnqueue(request, OnAgentReply, out string requestId, out string error);
```

| Field | Meaning | Limit |
|---|---|---|
| `Scope` | Storage scope that keeps conversations and records apart. The outside program interprets it | 260 characters |
| `TimeoutSeconds` | Seconds to wait for an answer. After that the queue closes the work itself with `deadline_exceeded`, even if the outside program has stopped | 0 or more. 0 means no deadline |
| `Options` | JSON text with options for this piece of work only. The queue does not read it and passes it on as is | 200,000 characters |
| `OnProgress` | Called on the main thread each time text being written arrives. The text is everything written so far | |

- If the answer came with `meta`, `reply.Meta` holds it as JSON text. Otherwise it is an empty string.
- The deadline is measured in real time. It passes even when `Time.timeScale` is 0.

| Tool | Example arguments | Behavior |
|---|---|---|
| `runtime_agent_pending` | `{}`, `{"limit":1}`, `{"idsOnly":true}` | Returns open work, oldest first. 8 by default, 64 at most. Taking work does not remove it. With `idsOnly` it returns only the IDs of open work |
| `runtime_agent_progress` | `{"requestId":"…","text":"…"}` | Reports the text being written (everything so far, up to 200,000 characters). The work stays open |
| `runtime_agent_submit` | `{"requestId":"…","result":"…"}`, optionally with `"meta":"{…}"` | Puts the answer in and closes that work. `meta` is JSON text attached to the answer (up to 20,000 characters) |
| `runtime_agent_fail` | `{"requestId":"…","code":"provider_failed","message":"…"}` | Reports that the work could not be done and closes it |

- `runtime_agent_pending` answers with `{"requests":[{"requestId":"…","kind":"…","content":"…","scope":"…","deadlineUnixMs":0,"options":"…"}],"remaining":0}`. Fields the game did not set are an empty string and 0. `deadlineUnixMs` is the deadline in milliseconds since 1970 UTC. One answer carries at most 400,000 characters of content and options together, and always the oldest piece. `remaining` counts what did not fit.
- With `idsOnly` the answer is `{"requestIds":["…"]}` and lists all open work. Use it to check that the work in progress is still open.
- `runtime_agent_progress` for closed work gets `request_not_found`. If the game throws while receiving the text, the caller gets `progress_handler_failed` and the work stays open.
- The same work can be taken more than once. The side that takes it should remember the `requestId` it is working on. Only the first close is accepted; later ones get `request_not_found`.
- An answer and the text being written must fit the bridge's request size limit (`MaxRequestBytes`, 65,536 bytes by default).
- `unknown_command` means the component is missing or its registration was skipped. If the game throws while handling an answer, the caller gets `reply_handler_failed` and the work stays closed.

## Boundaries

- Numeric loopback only
- Per-run unlogged token
- Bounded request body, timeout, and per-frame dispatch
- Main-thread game command execution
- Distinct timeout-before-start and execution-unknown responses
- No `Thread.Abort`
- No arbitrary runtime C# execution
- No remote binding or game-file browsing
- Screenshots written to no file
- Game-owned legal-action validation and authoritative mutation

## Tests

```powershell
python -m unittest discover -s tests -v
```

Unity PlayMode test:

```text
GameRuntimeMcpTests.RuntimeToolsRoundTripThroughOneBridge
GameRuntimeMcpTests.InputRequiresHandlerAndSessionToken
GameRuntimeMcpTests.AgentQueueCarriesRequestsAndReplies
```

When the bridge is added as a package, list `com.llcrowe.game-runtime-mcp-host` under `testables` in `Packages/manifest.json` so the Test Runner shows these tests.

## A/B test

Compare low and high reasoning with the same request:

```text
tool selection
call count
invented tool names
read-before-write
verification-after-write
unsafe retry after timeout
final state match
```
