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
| `Runtime/GameRuntimeMcpBridgeTransport.cs` | The two ways the bridge listens (http, https) and the per-run certificate |
| `Runtime/GameRuntimeAgentQueue.cs` | Optional queue of work the game hands to an AI, with the commands to ask for it and answer it |
| `Runtime/GameRuntimeAgentHost.cs` | Optional component that starts the host executable in `agent` mode when play begins and ends it when play ends |
| `Runtime/GameRuntimeAgentSettingsFile.cs` | Reads only the provider names and models from the settings file, for showing them on screen |
| `Runtime/UI/GameRuntimeAgentPanel.*` | Optional sample screen (UI Toolkit) for choosing the provider and model in game and starting and stopping the executable |
| `Runtime/SampleGameRuntimeHandler.cs` | State, surroundings, movement, interaction, chat |
| `Runtime/SampleRuntimeMcpInteractable.cs` | Inspector-attachable interaction sample |
| `game-runtime.tools.json` | MCP tool schemas and Unity RPC command mappings |
| `runtime-agent.tools.json` | Tool schemas for the optional AI work queue |
| `Tests/GameRuntimeMcpTests.cs` | PlayMode round-trip coverage |

`SampleRuntimeMcpInteractable` remains a separate file because an Inspector-attachable Unity `MonoBehaviour` needs a matching script file name.

## Setup

1. Add this folder to the Unity project as a package in `Packages/manifest.json`: `"com.llcrowe.game-runtime-mcp-host": "file:<path to this repository>/examples/unity"`. Several projects then share one bridge. Reference `lLCroweTool.GameRuntimeMcpHost.UnitySample` from other assembly definitions. The package declares the built-in Unity modules it uses (Physics, JSON Serialize, Screen Capture, UI Toolkit for the sample panel, and Unity Web Request for the tests), so they are enabled with it. To keep the code inside the project instead, copy `Runtime` into it and enable those modules in the Package Manager yourself.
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

## Listening over https

Turn on `Use Https` on the bridge (or set `bridge.UseHttps = true` before `StartBridge`) and it listens on `https://127.0.0.1:<port>/` and writes the certificate fingerprint (`tlsCertificateSha256`) into the session file. The host sends the token and the commands only to a server that presents the certificate with that fingerprint. It is off by default, and with it off the bridge listens over http exactly as before.

- The certificate is self-signed (RSA 2048) and made anew on every start. The private key stays in the game process's memory. It is not written to a file or to the Windows certificate store, and no administrator rights are needed
- Making the certificate takes a few seconds (1.5 to 3.5 seconds in the Unity 6000.7 editor). It is made off the main thread so play does not stall. Until it is ready there is no session file and `IsListenerRunning` is false. `GameRuntimeAgentHost` waits for the session file
- One request per connection. The request body length is taken from `Content-Length` only
- A request that is not encrypted gets no answer, even with the right token
- The `request` passed to `IRequestObserver.OnAccepted` is null over https
- Checked in the Unity 6000.7 editor (Mono). Not checked in an IL2CPP build
- The host needs Windows 10 version 1809 or later for https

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

An optional component that lets the game hand work to an AI and get the answer back. The game only queues the work. The outside (an AI, or a program that calls one for it) asks "is there anything to do?", takes the work, and puts the answer in. Asking an AI to summarize the play so far or to pick an opponent's next move is one example. The game decides what the work says, what the answer looks like, and the prompt; this component only carries them.

```text
game code ─ TryEnqueue ─▶ queue ◀─ runtime_agent_pending ─ outside
game code ◀─ onReply ──── queue ◀─ runtime_agent_submit · runtime_agent_fail ─ outside
game code ◀─ OnProgress ─ queue ◀─ runtime_agent_progress ─ outside
```

Setup:

1. Add `GameRuntimeAgentQueue` to the bridge object. Without it the four commands are not registered and the bridge behaves as before. If a command name is already taken, the existing owner stays and this whole set is skipped.
2. Choose who takes the work.
   - To let the host executable take it and send it to Codex, follow [Keeping the executable running](#keeping-the-executable-running). The tools below are not needed then.
   - To let an AI connected over MCP take it, add the four tools in `runtime-agent.tools.json` to the manifest the host reads. The host reads one manifest file, so merge the `tools` arrays into one file.

From game code:

```csharp
GameRuntimeAgentQueue queue = GameRuntimeAgentQueue.Instance;
if (queue != null &&
    queue.TryEnqueue("turn", promptText, OnAgentReply, out string requestId, out string error))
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
    Kind = "turn",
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

To change the provider and model the player chose in one place instead of on every request, set two values on the queue.

```csharp
queue.DefaultProvider = "claude";
queue.DefaultModel = "claude-sonnet-5-6";
```

- Only work handed over with empty `Options` gets `{"provider":"…","model":"…"}`. Work with its own `Options` goes out unchanged; to combine them, put `provider` and `model` into the JSON object the game builds.
- With both values empty nothing is attached and the settings file decides. Both are empty by default.
- The values apply to work handed over after the change. Work already waiting keeps what it had.
- A provider that is not in the settings file, or a model name with a wrong character, makes the executable close that work with `options_invalid`. `GameRuntimeAgentQueue.IsModelText` checks a model name beforehand (letters, digits, `.`, `_`, `-`, `:`; 1 to 64 characters), and `GameRuntimeAgentQueue.BuildOptions(provider, model)` builds the same options text.
- `RequestClosed` is raised on the main thread each time work closes, after that work's own `onReply`. Answers, reported failures, passed deadlines and closing all arrive; work taken back with `Cancel` does not. Use it to show the last result in one place.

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

## Keeping the executable running

Sending queued work to the AI program (Codex, Grok, Claude or Antigravity) and putting the answer back is the job of the host executable's `agent` mode. `GameRuntimeAgentHost` starts that executable without a window when play begins and ends it when play ends, so a game does not write its own launch code. Windows only.

```text
game code ─ TryEnqueue ─▶ queue ◀─ asks for work ─ host exe (agent) ─▶ Codex, Grok, Claude, Antigravity
game code ◀─ onReply ──── queue ◀─ puts answers ── host exe (agent) ◀─ Codex, Grok, Claude, Antigravity
```

Setup:

1. Get `game-runtime-mcp-host.exe` (0.7.0 or later) from a GitHub release. The executable is not part of this package. With the default settings it is found in the project folder (the parent of `Assets`) in the editor and next to the game executable in a build.
2. Copy [`examples/agent-settings.example.json`](../agent-settings.example.json) from the repository next to the executable as `agent-settings.json`, then set the model name and the kinds of work (`kinds`) for your game.
3. Add `GameRuntimeAgentHost` to the object that has the bridge. `GameRuntimeAgentQueue` is added with it when missing. It must exist when play begins, so place it in the scene or a prefab.
4. Enter play mode. `State` in the Inspector goes through `Starting` to `Running`. No window appears.

In this mode the executable calls the bridge's `runtime.agent.*` commands itself, so `runtime-agent.tools.json` does not have to be added to a host manifest. Codex is started when the first piece of work arrives and ends with the executable. The user signs in to Codex beforehand; the executable never signs in.

| Inspector field | Meaning | Default |
|---|---|---|
| `Start On Enable` | Start the executable when the component is enabled. When off, it starts on `Restart()` | on |
| `Host Executable Path` | Path of the executable. A relative path is read from the project folder in the editor and from the folder of the game executable in a build | `game-runtime-mcp-host.exe` |
| `Settings File Path` | Path of the settings file. A relative path uses the same base as the executable path | `agent-settings.json` |
| `State Folder Path` | Where conversation logs and the AI program's working folders are kept. Empty means `game-runtime-agent` under `Application.persistentDataPath`. A relative path is read from `persistentDataPath` | empty |
| `Stop Wait Seconds` | How long to wait for the executable to end by itself when stopping. After that it is ended | 3 |

The four fields below them (`State`, `State Reason`, `Exit Code`, `Last Host Message`) show the current state while playing. Editing them has no effect.

| `State` | `StateReason` | Meaning |
|---|---|---|
| `Off` | | Not started, or stopped by this component |
| `Starting` | `waiting_for_session` | Waiting for the bridge to open its session |
| `Starting` | `waiting_for_attach` | The executable was started and is attaching to the game |
| `Running` | | The executable is attached and carries work |
| `Ended` | `host_missing` | No file at the executable path |
| `Ended` | `settings_missing` | No settings file |
| `Ended` | `start_failed` | The executable could not be started. `LastHostMessage` has the reason the operating system gave |
| `Ended` | `exited` | The executable ended by itself. See `ExitCode` and `LastHostMessage` |
| `Ended` | `platform_unsupported` | Not Windows |

`ExitCode`: 0 the game session ended (the bridge stopped or restarted), 1 could not start (wrong settings file, or could not attach to the session), 2 wrong arguments, 3 another executable already runs for the same state folder (for example the editor and a build at the same time).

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

- The component never starts the executable again by itself. After `Ended` the game decides whether to call `Restart()`. If the reason is unchanged it ends again, so the game should limit how often it retries.
- When play ends or the bridge stops, the executable sees that the session is gone and ends by itself. The component waits up to `Stop Wait Seconds` and ends it if it is still there. Disabling only this component while the bridge stays on, or calling `StopHostProcess()`, ends the executable at once. In every case the Codex it started ends with it.
- If the game ends abnormally, the executable notices that the game process is gone and ends by itself.
- `LastHostMessage` is the last line the executable reported. It carries the request ID, the kind, a result code and the elapsed time, never the request content or the answer.
- The executable's standard input and output go to the null device (NUL) and its standard error to the report pipe; only those two handles are inherited. Files and sockets the game has open are not inherited.
- The executable is started through Windows functions instead of `System.Diagnostics.Process` so that it also works in IL2CPP builds. This was checked with PlayMode tests in the Unity editor and in built games (Windows, Unity 6000.7, Mono and IL2CPP), where the executable was started, stopped and answered one request.

Settings file:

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

- `providers.codex.model` is required. `command` is the Codex program; a name without a folder is looked up in `PATH`.
- `kinds` has one entry per name the game sends as `Kind`. Work of a kind that is not listed is closed with `kind_unknown`. Without `conversation` the kind uses the primary conversation that continues; with `stateless` each piece of work opens a new conversation and discards it.
- An unknown field or a wrong value stops the start (`ExitCode` 1).
- The executable takes one JSON object out of the AI's answer and returns it in `reply.Result` as JSON text. Without a JSON object the work fails with `generation_failed`, so ask for JSON in the prompt.
- `reply.Meta` carries `provider`, `conversation`, `sessionId`, `turnId` (primary conversation only), `model` and `confirmedModel`.
- To use Grok, list `grok` under `providers` in the settings file. What differs with Grok is in [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#using-grok).
- To use Claude Code, list `claude` with its `model` under `providers`. What differs with Claude is in [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#using-claude).
- To use the Antigravity CLI, list `antigravity` with its `model` under `providers`. What differs with Antigravity is in [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md#using-antigravity).
- `AgentRequest.Scope` names a sub-folder of the state folder that separates conversations and logs (for example `scenario/slot_1`). `AgentRequest.Options` can change `provider`, `model`, `reasoningEffort`, `conversation`, `outputSchema`, `seedHistory` and `forkThrough` for that request only.

Every settings field, option, failure code and the storage layout are in [`EXTERNAL_AGENT_SESSIONS.md`](../../EXTERNAL_AGENT_SESSIONS.md). What the executable starts and refuses is in "Agent mode boundary" of [`SECURITY.md`](../../SECURITY.md).

## Choosing the provider in game

A sample screen where the player chooses the provider and model, starts and stops the executable, and sees the current state and the last result. It is built with UI Toolkit and is optional. All it does is set `DefaultProvider` and `DefaultModel` on the queue and call `Restart()` and `StopHostProcess()` on `GameRuntimeAgentHost`, so use it as a model when building the game's own screen.

1. Add `GameRuntimeAgentHost` and `GameRuntimeAgentQueue` as described in [Keeping the executable running](#keeping-the-executable-running).
2. Put `Runtime/UI/GameRuntimeAgentPanel.prefab` in the scene. With `Host` left empty it uses the enabled `GameRuntimeAgentHost` in the scene.
3. In play a small button such as `AI  준비됨` (ready) appears in the top right. Pressing it opens the panel and `접기` (hide) folds it again.

To match the game's reference resolution and font, replace `GameRuntimeAgentPanelSettings` on the prefab's `UIDocument` with the game's Panel Settings. The sample scales with screen height from 1920×1080 and uses `Sort Order` 100 so it draws above other screens. Colors, spacing and text sizes are named in `:root` of `GameRuntimeAgentPanel.uss`.

| Choice | Values put on the queue | Result |
|---|---|---|
| `기본` (default) | Both empty | The settings file decides, including kinds that name different providers |
| A provider | `DefaultProvider` | All work without its own options goes to that provider |
| A provider and a model | `DefaultProvider`, `DefaultModel` | That model is used. With the model field empty, the provider's model from the settings file is used |

- `기본` is selected at first, so the settings file is not overridden before the player chooses.
- Providers missing from `providers` in the settings file are greyed out. If the settings file cannot be read, all four stay selectable and a wrong choice is reported when the executable closes that work.
- The model is remembered per provider, applied on Enter or when the field loses focus, and refused with a red note when a character is not allowed.
- The provider and model travel with each request, so changing them does not restart the executable. Press `다시 켜기` (restart) after the executable stopped or after editing the settings file.
- The choice is saved in `PlayerPrefs` (`Remember Selection`, prefixed with `Preference Key`). Turn it off to let the game store the choice and set `DefaultProvider` and `DefaultModel` itself.
- When a different provider is chosen, the `model` and `reasoningEffort` written on the kind are not carried over; the chosen provider's values are used. The kind's `conversation`, `stateless` and `timeoutSeconds` stay.

| Inspector field | Meaning | Default |
|---|---|---|
| `Host` | The host to show, start and stop. Empty means the enabled one in the scene | empty |
| `Expanded On Start` | Start as the open panel instead of the small button | off |
| `Corner` | Screen corner (`TopRight`, `TopLeft`, `BottomRight`, `BottomLeft`) | `TopRight` |
| `Remember Selection` | Save the choice in `PlayerPrefs` | on |
| `Preference Key` | Prefix of the `PlayerPrefs` names | `GameRuntimeAgentPanel` |

From code, `IsExpanded` opens and folds the panel and `IsVisible` hides it together with the small button.

UI Toolkit does not remove clicks on a screen from the game's own `Input` reads. If the game clicks into the world with the mouse, ask the panel first:

```csharp
if (agentPanel != null && agentPanel.BlocksPointer(Input.mousePosition))
{
    return; // taken by the panel
}
```

`BlocksPointer` is true over the visible panel or small button, and while a pointer pressed on them has not been released. It is false outside the panel and where a hidden panel used to be. The position uses the same origin as `Input.mousePosition` (bottom left is 0, 0).

- The text on the screen is Korean. The state reads `호스트 없음` (no host), `꺼짐` (off), `켜는 중` (starting), `준비됨` (ready) or `일하는 중 (n)` (working, n waiting), and in red `켜지 못함` (not started), `쓸 수 없음` (unavailable) or `멈춤` (stopped) with the reason and the executable's last line below. The last closed work shows as `마지막 답` (last answer) with the provider and model, or `마지막 요청 실패` (last request failed) with the code and message. The buttons are `켜기` (start; `다시 켜기` while running), `끄기` (stop) and `접기` (hide).
- State is not told by color alone: the mark changes shape (hollow circle, filled circle, diamond) together with the text.
- The sample ships no font, so Korean is drawn with a font the default Unity theme finds on the OS. On a PC without a Korean font the text can come out blank, so a shipped game should add a font with Korean glyphs to the Text Settings of the Panel Settings. For another language, change the text in `GameRuntimeAgentPanel.uxml` and `GameRuntimeAgentPanel.cs` and add that language's font in the same place.
- Choosing a provider other than the one written on a kind needs executable 0.8.0 or later. 0.7.0 sends the kind's model name along, so that request can fail.
- Checked with the PlayMode tests in the Unity editor (6000.3, 6000.5, 6000.7) and in built games (Windows, Unity 6000.7, Mono and IL2CPP). The builds ran without a window while the screen was captured, and the executable was started from an absolute path. Not run with a visible window, on another OS, or on a PC without a Korean font.

## Boundaries

- Numeric loopback only
- With `Use Https` on, answers over TLS 1.2 only and gives no answer to a plain request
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
cd rust
cargo test --release --test package_files
```

It cross-checks the code, the tool manifests and the documents, and runs the executable in front of a fake game with the input and agent manifests. No Python is needed.

Unity PlayMode test:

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

When the bridge is added as a package, list `com.llcrowe.game-runtime-mcp-host` under `testables` in `Packages/manifest.json` so the Test Runner shows these tests.

The four tests with `RealHost` in their names start built programs, so they take the paths from environment variables and are skipped without them. Run `cargo build --release` in `rust` and set the variables before starting Unity.

| Environment variable | Value |
|---|---|
| `GAME_RUNTIME_MCP_HOST_EXE` | Full path of `rust\target\release\game-runtime-mcp-host.exe` |
| `GAME_RUNTIME_MCP_FAKE_AGENT_EXE` | Full path of `rust\target\release\fake-agent.exe`, the test program started in place of Codex. The real Codex is never started |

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
