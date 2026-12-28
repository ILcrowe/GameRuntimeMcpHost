# Single executable (`game-runtime-mcp-host.exe`)

[한국어](NATIVE_HOST.ko.md)

The MCP host without Python: one executable written in Rust. Through 0.6.0 the repository also carried a Python host (`src/game_runtime_mcp_host.py`). Since then this executable is the only MCP host.

```text
MCP client
  -> stdio
  -> game-runtime-mcp-host.exe
  -> 127.0.0.1 HTTP RPC + per-session token
  -> game-owned runtime adapter
```

| Item | Value |
|---|---|
| Target | Windows x64 (Windows 10 or later; checked on Windows 11) |
| Size | About 1.5 MB |
| Needs | Nothing. No Python and no Visual C++ redistributable (the C runtime is linked in; only DLLs that ship with Windows are used) |
| External Rust crates | None |
| Signature | None |

Included: the MCP host (transport, tool input validation, session discovery, selection, and memory) and the `agent` mode (carrying requests the game queued to Codex or Grok). The boundary of the `agent` mode is in "Agent mode boundary" in `SECURITY.md`.

Not included: the `grok -p` transport that starts Grok per request. The Python adapter has refused to run it on its own since 0.4, so it was not ported.

## Get it

- `game-runtime-mcp-host.exe` attached to a GitHub release. Check it against `game-runtime-mcp-host.exe.sha256`, which is attached next to it.
- When there is no release, build it yourself.

```powershell
(Get-FileHash .\game-runtime-mcp-host.exe -Algorithm SHA256).Hash.ToLower()
Get-Content .\game-runtime-mcp-host.exe.sha256
```

## Build

Rust stable and the Visual Studio C++ build tools. No crates are downloaded, so the build works offline. Checked with Rust 1.100.0.

```powershell
cd rust
cargo build --release
# rust\target\release\game-runtime-mcp-host.exe
```

## Use

The command-line options and environment variables are listed under "Quick start" and "Environment variables" in the [README](../README.md).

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

The tool manifest (`--tools-file`) is not inside the executable. Point it at a file in your game or in this repository's `examples/`.

## Image results

When the game returns a PNG, the executable appends it as MCP image content (`type: image`), so the AI sees the screen as a picture instead of text.

The image can arrive in two ways.

| Way | The game's answer | What the executable does |
|---|---|---|
| Inside the answer | `result.mimeType` is `image/png` and `result.base64` is present | Removes `base64` from the text and appends the image. No manifest setting needed |
| Saved to a file | One field of `result` holds the path of a PNG file | Reads and appends the file only when that tool has `"resultImagePath": "<field name>"` in the manifest. The text is left as is |

The built-in diagnostics command `runtime.capture_screenshot` uses the first way and writes no file. The second way is for game commands that save a file.

```json
{
  "name": "game_save_screenshot",
  "description": "Save one screenshot file.",
  "command": "game.save_screenshot",
  "resultImagePath": "path",
  "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
}
```

- Unity's `ScreenCapture.CaptureScreenshot` writes the file at the end of the frame, so the executable waits up to 3 seconds for the file to be complete
- The file must have an absolute path that starts with a drive letter and ends in `.png`, start with the PNG signature and be at most 3 MiB (4 MiB as base64). Network shares (`\\server\share`) and device paths (`\\.\`) are not read. An image inside the answer has the same limit
- When the image cannot be attached, the command result stays successful and `Image not attached: <reason>.` is appended as text
- Failed answers (`ok` is false) and answers without the marker go out byte for byte as before
- The executable does not start when `resultImagePath` is an empty string or not a string

## The reference for behavior

The reference is the set of frozen answers in `tests/parity/expected_records.txt`. For the same input, these must match it:

```text
the bytes written to stdout (MCP responses, error text, the \r\n line ends)
the request the runtime receives (request line, header order and values, body)
the exit code
which session descriptor is chosen, and when the host searches again and resends
```

The frozen answers are what the 0.6.0 executable returned. Through 0.6.0 the reference was the Python host run on Python 3.12.0, and the executable was built to give the same answers. That is why error sentences and request headers still have the shape that Python's `urllib`, `http.client` and `json` produced. The source of the Python host is at the `v0.6.0` tag.

## Differences from the Python host (through 0.6.0)

| Input | Python host (through 0.6.0, on Python 3.12.0) | Single executable |
|---|---|---|
| JSON nested deeper than 1,000 levels (messages, runtime responses) | Reads up to 1,497 levels counting the whole message | Reads up to 1,000 levels. Past that it answers `-32603` with the same sentence as Python. The sentence names whether the value at that depth was an array or an object, so one word can differ when the two alternate |
| The `User-Agent` the runtime receives | `Python-urllib/3.12` | `game-runtime-mcp-host/<version>` |
| `--help` output and stderr text | argparse help; errors are tracebacks | Help with the program name `game-runtime-mcp-host` (it also lists the environment variables); errors are one line. Exit codes are the same |
| A PNG in the runtime answer (`result.mimeType` is `image/png` with `base64`, or the manifest's `resultImagePath`) | Returns the answer as one text. Does not read `resultImagePath` | Appends it as an image. See "Image results" above |

The connection boundary: an `endpoint` that must be http or https (https with a pinned certificate fingerprint), a numeric loopback address and a port written in plain digits, no proxy, the 64 MiB limit on a runtime response, and the `\uXXXX` escape for text that cannot be written as UTF-8. The reference is [`SECURITY.md`](../SECURITY.md); the inputs and their expected answers are in `tests/parity/cases_boundary.py`.

`https` connections (the TLS handshake, the fingerprint check and failures after the handshake) are not part of the process check yet. The executable uses Windows SChannel. Unit tests cover the checks before connecting, the first hello (TLS 1.2 only, ECDHE + AES-GCM suites only, no server name) and the results of a failed connection, but the executable has not been run against a real TLS server. `https` needs Windows 10 1809 or later.

`User-Agent` is masked and the rest of the request is compared byte for byte. `--help` is compared by exit code only, and stderr is not compared. The sentence Windows writes after `[WinError N]` depends on the display language, so only the number is compared.

## Verification

Three layers.

| Layer | Location | What it holds | Count |
|---|---|---|---|
| Standard library table | `rust/testdata/python312_vectors.txt` | Values the Python standard library returned for random inputs: name matching (fnmatch), paths, the user folder, endpoint checks, address parsing, redirect addresses, case conversion | 7,119 |
| Call table | `rust/testdata/python312_calls.jsonl` | The call path of the 0.6.0 Python host run with the real urllib and http.client and only the socket faked, recorded as (connection target, bytes sent, outcome). Frozen at 0.6.0. The tool that made it left the repository with the Python host | 2,124 |
| Process check | `rust/tests/frozen_records.rs` | Starts the executable in front of a fake runtime, feeds it inputs, and compares stdout and the requests the runtime received with the frozen answers (`tests/parity/expected_records.txt`). For the connection boundary inputs it also checks that the answers are the ones written in `SECURITY.md` | 1,358 |

```powershell
# Rust tests (they include both tables and the process check)
cd rust
cargo test --release

# The same process check with the Python tooling. Build the executable first
cargo build --release
cd ..\tests
python -X utf8 -m unittest parity.test_parity -v
```

- The process check is part of `cargo test` and needs no Python. Its inputs are in `rust/tests/data/frozen_cases.txt` (1,355 of them); the three inputs that wait 12 seconds are written directly in `rust/tests/support/replay.rs`. The fake runtime and the code that replays the inputs are in `rust/tests/support/`.
- The Python tooling (`tests/parity`) runs the same check against the same answer file. It stays because the inputs are first written there. It is skipped when the executable is not built. With `GAME_RUNTIME_MCP_PARITY_REQUIRED=1` it fails instead.
- `GAME_RUNTIME_MCP_HOST_EXE` points at an executable in another location (both checks).
- The fake runtime listens on ports 38611 to 38615 of `127.0.0.1`. The ports are fixed because the port number is part of the answers. The check cannot start while another program holds one of them. Both checks use the same ports, so do not run them at the same time.
- During development, `python -X utf8 -m parity [--only group] [--case input]` (in `tests`) shows the differences and the records directly.
- A record longer than 20,000 characters is stored in the frozen answers as its length and SHA-256 only.

The standard library table and the character table (`rust/src/pycompat/unicode_table.rs`) are frozen values from CPython 3.12.0. The tools that generated them left the repository after 0.6.0, and the tables are not regenerated. The tools are still in `rust/tools` at the `v0.6.0` tag.

GitHub Actions runs the Rust unit tests, the build and the process check. Pushing a tag that starts with `v` attaches an executable that passed the same checks, with its SHA-256, to a **draft** release. A person publishes it.

## Source layout

`rust/src` is split into folders by role.

| Location | Role |
|---|---|
| `agent/` | The `agent` mode: arguments and start order (`mod.rs`), checks on the settings file, request options and scope (`settings.rs`), the exchange with the game's queue (`game.rs`), the loop that carries requests (`pump.rs`), sorting failures into codes (`failure.rs`), and the lock, the watch for the game ending and the job object (`lifetime.rs`) |
| `connect/` | Reading and discovering Session Descriptors, the HTTP and TLS connection to the Runtime Adapter, address checks |
| `manifest/` | Tool Manifest input validation |
| `mcp/` | MCP message handling. `image.rs` attaches a PNG in the answer as an image |
| `provider/` | The floor for talking to a Provider CLI (Codex, Grok): starting it without a window and the `.cmd` command line (`process.rs`), line-based JSON-RPC (`rpc.rs`), the conversation ID file and the conversation log (`store.rs`), the session that keeps Codex running and sends turns to the same conversation (`codex.rs`), and Grok's dedicated runtime profile, pre-start inspection and consent (`grok_profile.rs`) with the Grok session (`grok.rs`). Used by `agent/` |
| `pycompat/` | String, JSON and path rules that reproduce Python's values, and the unit-test vector reader |
| `main.rs`, `args.rs` | Entry point and command-line arguments |

`rust/tests/fake_agent/agent.rs` is the fake program that the `provider/` tests and the `agent` mode tests (`rust/tests/agent_mode.rs`) start in place of a Provider CLI. It reads lines and answers as its script file says. cargo builds it as `fake-agent.exe` alongside the host, and a release carries only `game-runtime-mcp-host.exe`. The tests never start the real Codex or Grok.

## Changing host behavior

1. Change `rust/src`.
2. Add inputs that show the new behavior to a group in `tests/parity`.
3. In `tests`, freeze the answers again with `python -X utf8 -m parity --freeze` and check with `git diff` that only the intended lines changed.
4. In the same folder, write the inputs of the Rust check (`rust/tests/data/frozen_cases.txt`) again with `python -X utf8 -m parity.dump_cases`. It stops without writing when the answers of that run differ from the frozen answers.
5. If you added a rule that must match the Python standard library, write the expected values in that rule's unit tests (the tables are frozen and do not grow).
6. Run the three layers above.

## Measurements

Windows 11, a fake runtime on the same machine (a Python socket server), an explicit session file. Medians. The Python host column is the implementation that was in the repository through 0.6.0, run on Python 3.12.0.

| Item | Python host (through 0.6.0) | Single executable |
|---|---|---|
| Process start to the `initialize` response (25 runs) | 90 ms | 4 ms |
| One `tools/call` (300 calls) | 13 ms | 0.5 ms |
| One `ping` (300 calls) | 0.013 ms | 0.010 ms |
| Memory (working set after the calls) | 27 MB | 5 MB |

The time the runtime takes to handle a command is not included. A real game adds that.

In `agent` mode, attached to a game and waiting for requests (before a Provider CLI is started), the working set is about 6 MB (0.7.0, measured once). The memory of the Provider CLI is not included.

## An unsigned executable

- It is not signed, so Windows may show a warning when you run it from Explorer.
- When an MCP client starts it as a process, a copy carrying the "downloaded from the internet" mark ran as is.
- Check a downloaded file against its SHA-256, or build it yourself.

## Not checked

- Running on Windows 10 or on ARM64 Windows
- Paths longer than 260 characters, symbolic links (junctions are covered by the parity test), descriptors on network drives
- What SmartScreen does when the file is run from Explorer
- Running on a machine with the Windows system proxy turned on (the executable connects its own sockets and reads no proxy setting; the proxy environment variables are covered by the process check)
- How Korean text shows when stdin and stdout are a console instead of pipes
