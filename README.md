# GameRuntimeMcpHost

[한국어 README](README.ko.md)

Dependency-free MCP stdio host for explicit, token-authenticated localhost game runtime commands.

```text
MCP client
  -> stdio
  -> GameRuntimeMcpHost
  -> 127.0.0.1 HTTP RPC + per-session token
  -> game-owned runtime adapter
```

The host owns transport and published tool argument validation. The game adapter owns authorization, legal-action validation, game rules, and authoritative mutation.

## Parts

| Part | Location | Purpose |
|---|---|---|
| MCP host | `rust/` → `game-runtime-mcp-host.exe` | The host between the AI client and the game. One executable, Windows x64, no Python |
| `agent` mode | The same executable (`game-runtime-mcp-host.exe agent …`) | Sends work the game queued to Codex, Grok, Claude or Antigravity and returns the answers to the game. Since 0.7.0, no Python |

- Through 0.6.0 the repository also carried a Python host (`src/game_runtime_mcp_host.py`) and Python session adapters (`src/game_runtime_*_session.py`). Since then only the executable ships and the repository has no Python code. The old sources are at the `v0.6.0` tag.
- The answers of the executable are checked against the frozen answers (`rust/tests/data/expected_records.txt`). `cargo test` does it.
- Getting it, building it, a registration example, and how it is verified: [`docs/NATIVE_HOST.md`](docs/NATIVE_HOST.md)
- Included in the executable: the MCP host (transport, tool input validation, session discovery, selection, and memory) and the `agent` mode.

## Requirements

- Windows x64 (the MCP host executable)
- MCP-compatible client
- Game runtime adapter that publishes a session descriptor and handles the RPC contract
- Host and runtime on the same machine

## Install

Download `game-runtime-mcp-host.exe` from a GitHub release, or build it:

```powershell
git clone https://github.com/ILcrowe/GameRuntimeMcpHost.git
cd GameRuntimeMcpHost\rust
cargo build --release
# rust\target\release\game-runtime-mcp-host.exe
```

Check:

```powershell
.\rust\target\release\game-runtime-mcp-host.exe --help
```

## Quick start

`game-runtime-mcp-host` in the examples below is the executable (`game-runtime-mcp-host.exe`). Write its full path when it is not on PATH.

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product UnityGameRuntime `
  --tools-file examples\unity\game-runtime.tools.json
```

The host looks directly under `LocalLow/<company>/<product>` (Unity's `Application.persistentDataPath`) first and searches all of `LocalLow` only when no matching session is there.

The host may start before the game. The next tool call rediscovers a recreated runtime session. A discovered session is remembered until its descriptor changes or a call fails. A failed call means a connection or HTTP error, not an `ok=false` reply from the runtime.

## Tool input validation

`tools/call` arguments are validated against the manifest `inputSchema` before runtime RPC.

```text
invalid type
missing required argument
unknown argument
range or length violation
anyOf mismatch
-> JSON-RPC -32602
-> no runtime RPC
```

Unsupported schema keywords fail host construction instead of being silently ignored.

Details: [`docs/TOOL_INPUT_VALIDATION.md`](docs/TOOL_INPUT_VALIDATION.md)

## Multiple runtime selection

Select one client, server, or player when several sessions from the same product exist:

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product ExampleGame `
  --session-instance client-01 `
  --session-role client `
  --tools-file C:\path\to\game-runtime.tools.json
```

An exact session name also searches its suffixed form:

```text
game-runtime-mcp-session.json
game-runtime-mcp-session-*.json
```

Without selectors, the newest matching session is chosen when the host searches, then kept until its descriptor changes or a call fails. A matching session directly under `LocalLow/<company>/<product>` wins over sessions at other depths, even newer ones.

Details: [`docs/MULTI_RUNTIME_SELECTION.md`](docs/MULTI_RUNTIME_SELECTION.md)

## Unified Unity sample

```text
examples/unity/
├─ Runtime/
│  ├─ GameRuntimeMcpBridge.cs
│  ├─ GameRuntimeAgentQueue.cs
│  ├─ GameRuntimeAgentHost.cs
│  ├─ SampleGameRuntimeHandler.cs
│  ├─ SampleRuntimeMcpInteractable.cs
│  └─ UI/GameRuntimeAgentPanel.prefab
├─ Tests/
│  └─ GameRuntimeMcpTests.cs
├─ runtime-agent.tools.json
└─ game-runtime.tools.json
```

- `GameRuntimeMcpBridge`: session, token, listener, main-thread queue, command registry, diagnostics
- `GameRuntimeAgentQueue`: optional queue of work the game hands to an AI, with the commands to ask for it and answer it. [Usage](examples/unity/README.md#work-handed-to-an-ai)
- `GameRuntimeAgentHost`: optional component that starts the executable in `agent` mode without a window when play begins and ends it when play ends (Windows). [Usage](examples/unity/README.md#keeping-the-executable-running)
- `GameRuntimeAgentPanel`: optional sample screen (UI Toolkit) for choosing the provider and model in game and starting and stopping the executable. [Usage](examples/unity/README.md#choosing-the-provider-in-game)
- `SampleGameRuntimeHandler`: state, surroundings, movement, interaction, chat
- `SampleRuntimeMcpInteractable`: Inspector-attachable interaction sample
- `game-runtime.tools.json`: MCP schemas and Unity RPC command mappings
- `GameRuntimeMcpTests`: PlayMode round-trip coverage

Guide: [`examples/unity/README.md`](examples/unity/README.md)

## Runtime tools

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

Runtime arbitrary-code execution is intentionally excluded.

## Agent skill

Project-local Codex install:

```powershell
& "C:\path\to\GameRuntimeMcpHost\skills\install-codex.ps1" `
  -TargetProject "C:\path\to\YourUnityProject"
```

The installed skill is a copy and does not follow later changes in this repository. Run the same command again after the skill files change.

Fixed low-reasoning order:

```text
target gate
-> select instance/role when sessions are ambiguous
-> runtime status
-> build identity when relevant
-> exact game-owned tool
-> result/state verification
-> optional diagnostics
```

## How a game hands work to an AI

There is one way: the executable's `agent` mode (since 0.7.0). It needs the executable and one settings file, and works with Codex, Grok, Claude Code and the Antigravity CLI.

```text
game code -> GameRuntimeAgentQueue (queue inside the game) <- game-runtime-mcp-host.exe agent -> Codex, Grok, Claude, Antigravity
```

- The game queues work with `GameRuntimeAgentQueue.TryEnqueue` and gets the answer in a callback.
- The executable attaches to the game, takes the work, sends it to the AI program named in the settings file (Codex, Grok, Claude or Antigravity) and puts answers, failures and text in progress back into the queue.
- Grok is used when the settings file lists `providers.grok`: [Using Grok](EXTERNAL_AGENT_SESSIONS.md#using-grok)
- Claude Code is used when the settings file lists `providers.claude`: [Using Claude](EXTERNAL_AGENT_SESSIONS.md#using-claude)
- The Antigravity CLI is used when the settings file lists `providers.antigravity`: [Using Antigravity](EXTERNAL_AGENT_SESSIONS.md#using-antigravity)
- In Unity, `GameRuntimeAgentHost` starts and ends the executable: [Keeping the executable running](examples/unity/README.md#keeping-the-executable-running)
- Settings example: [`examples/agent-settings.example.json`](examples/agent-settings.example.json)
- The automated tests use a fake AI program and Unity PlayMode tests. Codex CLI 0.177.4, Grok CLI 1.0.116, Claude Code 2.1.357 and Antigravity CLI 1.6.1 each answered requests from a Unity game in play mode (with the game listening over https, only Claude was checked). `GameRuntimeAgentHost` was attached to that game: entering play started the executable, and leaving play ended the executable together with the AI programs it had started.
- The 0.8.0 executable downloaded from the GitHub release, alone in an empty folder, passed the 17 PlayMode tests in a new Unity 6000.7 project that had only the Unity package added (a fake test program stood in for the AI program).
- Who owns what, the settings file and the storage layout: [`EXTERNAL_AGENT_SESSIONS.md`](EXTERNAL_AGENT_SESSIONS.md)

## MCP registration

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
        "C:/path/to/GameRuntimeMcpHost/examples/unity/game-runtime.tools.json"
      ]
    }
  }
}
```

Open a new client session after changing MCP registration or project-local skills.

A host process that is already running keeps the code it started with. After updating the host (`git pull`, or a replaced executable), reconnect the MCP server in the client or restart the client. Each client that launched its own host needs this.

## Session descriptor

```json
{
  "protocolVersion": 1,
  "endpoint": "http://127.0.0.1:18765/",
  "token": "per-session-secret",
  "tokenHeader": "X-Game-Runtime-Token",
  "rpcPath": "/rpc",
  "product": "UnityGameRuntime",
  "processId": 1234,
  "instanceId": "client-01",
  "role": "client"
}
```

`instanceId` and `role` are optional selector metadata. Numeric loopback endpoints only, over `http` or `https`, with the port written in digits (`http://127.0.0.1:<port>/`). An `https` endpoint must come with `tlsCertificateSha256` in the descriptor: the SHA-256 of the adapter's TLS certificate (DER) as 64 hexadecimal characters. The host connects with TLS 1.2 (ECDHE with AES-GCM), checks the certificate against that fingerprint only, and sends nothing when it is missing or different. The single executable needs Windows 10 version 1809 or later for `https`. The Unity adapter in `examples/unity` publishes `http` by default and `https` when `Use Https` is turned on on the bridge. A runtime response may be at most 64 MiB for one call; a larger one becomes a tool error. The runtime has already handled that call, so check the result with a read tool before repeating a state-changing call. Tokens never belong in logs or MCP responses. The adapter must check the token before it handles the command and answer HTTP 401 only for a token mismatch, because the host treats 401 as a rejection before execution and may resend the call once to a different session. For automatic discovery, publish the descriptor directly under `LocalLow/<company>/<product>`; a descriptor at another depth is found by the search of all of `LocalLow`, which runs only when nothing there matches.

## Tool manifests

| Manifest | Purpose |
|---|---|
| `examples/tools.example.json` | Minimal generic contract |
| `examples/runtime-diagnostics.tools.json` | Diagnostics-only contract |
| `examples/unity/game-runtime.tools.json` | Unified Unity diagnostics and gameplay sample |
| `examples/unity/runtime-agent.tools.json` | Optional tools for work the game hands to an AI |

A manifest used by a single game lives in that game's own project.

## Environment variables

| Variable | Option |
|---|---|
| `GAME_RUNTIME_MCP_SESSION` | `--session-file` |
| `GAME_RUNTIME_MCP_SESSION_NAME` | `--session-name` |
| `GAME_RUNTIME_MCP_SESSION_PRODUCT` | `--session-product` |
| `GAME_RUNTIME_MCP_SESSION_INSTANCE` | `--session-instance` |
| `GAME_RUNTIME_MCP_SESSION_ROLE` | `--session-role` |
| `GAME_RUNTIME_MCP_TOOLS` | `--tools-file` |
| `GAME_RUNTIME_GROK_SOURCE_HOME` | Existing Grok home to use in place (default: `GROK_HOME`, then `~/.grok`) |

Command-line values take precedence.

## Automated tests

GitHub Actions runs:

```text
Windows
cargo test (includes the check of the executable's answers against the frozen answers, the `agent` mode, and the cross-check of the Unity sample's code, tool manifests and documents)
cargo build
```

Local run:

```powershell
cd rust
cargo test --release
```

`cargo test` alone covers the executable, the `agent` mode and the Unity sample. No Python is needed. Verifying the single executable: [`docs/NATIVE_HOST.md`](docs/NATIVE_HOST.md#verification)

## Scope

Included:

```text
MCP initialize / ping / tools
tool input schema validation
localhost RPC
token forwarding
bounded timeout
session rediscovery
multiple runtime selection
Unity sample
runtime diagnostics
provider session transport
```

Excluded:

```text
arbitrary runtime C#
remote binding
game-file access
provider SDK calls
game-specific prompts
game-rule validation
```

## Contributing and security

- [`CONTRIBUTING.md`](CONTRIBUTING.md)
- [`SECURITY.md`](SECURITY.md)
- MIT license
