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
| `Runtime/SampleGameRuntimeHandler.cs` | State, surroundings, movement, interaction, chat |
| `Runtime/SampleRuntimeMcpInteractable.cs` | Inspector-attachable interaction sample |
| `game-runtime.tools.json` | MCP tool schemas and Unity RPC command mappings |
| `Tests/GameRuntimeMcpTests.cs` | PlayMode round-trip coverage |

`SampleRuntimeMcpInteractable` remains a separate file because an Inspector-attachable Unity `MonoBehaviour` needs a matching script file name.

## Setup

1. Add this folder to the Unity project as a package in `Packages/manifest.json`: `"com.llcrowe.game-runtime-mcp-host": "file:<path to this repository>/examples/unity"`. Several projects then share one bridge. Reference `lLCroweTool.GameRuntimeMcpHost.UnitySample` from other assembly definitions. To keep the code inside the project instead, copy `Runtime` into it.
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

## Boundaries

- Numeric loopback only
- Per-run unlogged token
- Bounded request body, timeout, and per-frame dispatch
- Main-thread game command execution
- Distinct timeout-before-start and execution-unknown responses
- No `Thread.Abort`
- No arbitrary runtime C# execution
- No remote binding or game-file browsing
- Adapter-controlled screenshot directory
- Game-owned legal-action validation and authoritative mutation

## Tests

```powershell
python -m unittest discover -s tests -v
```

Unity PlayMode test:

```text
GameRuntimeMcpTests.RuntimeToolsRoundTripThroughOneBridge
```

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
