# Single executable (`game-runtime-mcp-host.exe`)

[한국어](NATIVE_HOST.ko.md)

The MCP host without Python: the Python host (`src/game_runtime_mcp_host.py`) ported to Rust as one executable.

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
| Size | About 0.7 MB |
| Needs | Nothing. No Python and no Visual C++ redistributable (the C runtime is linked in; only DLLs that ship with Windows are used) |
| External Rust crates | None |
| Signature | None |

Included: the MCP host (transport, tool input validation, session discovery, selection, and memory).

Not included: the external agent session adapters (`game_runtime_*_session.py`). Those still need Python.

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

The command-line options and environment variables are the same as the Python host's (see "Quick start" and "Environment variables" in the [README](../README.md)). Put the path of the executable where `python -X utf8 …\game_runtime_mcp_host.py` was. `PYTHONIOENCODING` and `PYTHONUTF8` are not needed.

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

When the game returns a PNG, the executable appends it as MCP image content (`type: image`), so the AI sees the screen as a picture instead of text. The Python host does not have this.

The image can arrive in two ways.

| Way | The game's answer | What the executable does |
|---|---|---|
| Inside the answer | `result.mimeType` is `image/png` and `result.base64` is present | Removes `base64` from the text and appends the image. No manifest setting needed |
| Saved to a file | One field of `result` holds the path of a PNG file | Reads and appends the file only when that tool has `"resultImagePath": "<field name>"` in the manifest. The text is left as is |

```json
{
  "name": "runtime_capture_screenshot",
  "description": "Capture one runtime screenshot.",
  "command": "runtime.capture_screenshot",
  "resultImagePath": "path",
  "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
}
```

- Unity's `ScreenCapture.CaptureScreenshot` writes the file at the end of the frame, so the executable waits up to 3 seconds for the file to be complete
- The file must have an absolute path ending in `.png`, start with the PNG signature and be at most 3 MiB (4 MiB as base64). An image inside the answer has the same limit
- When the image cannot be attached, the command result stays successful and `Image not attached: <reason>.` is appended as text
- Failed answers (`ok` is false) and answers without the marker go out byte for byte as before
- The executable does not start when `resultImagePath` is an empty string or not a string. The Python host does not read this field

## What "the same behavior" means

The reference is **the Python host run on Python 3.12.0 the way the README runs it (`python -X utf8`, `PYTHONUTF8=1`)**.

For the same input, these must be the same:

```text
the bytes written to stdout (MCP responses, error text, the \r\n line ends)
the request the runtime receives (request line, header order and values, body)
the exit code
which session descriptor is chosen, and when the host searches again and resends
```

A difference is a defect in the executable. The only exceptions are the "Known differences" below.

The Python host run on another Python version (3.10, 3.13, and so on) can differ by as much as that version's standard library differs from 3.12.0. Examples: when and with which sentence an IPv6 address that embeds an IPv4 address is refused (no version connects to it), details of URL parsing, and the Unicode version.

## Known differences

| Input | Python host (3.12.0) | Single executable |
|---|---|---|
| JSON nested deeper than 1,000 levels (messages, runtime responses) | Reads up to 1,497 levels counting the whole message | Reads up to 1,000 levels. Past that it answers `-32603` with the same sentence as Python. The sentence names whether the value at that depth was an array or an object, so one word can differ when the two alternate |
| The `User-Agent` the runtime receives | `Python-urllib/3.12` | `game-runtime-mcp-host/<version>` |
| `--help` output and stderr text | argparse help; errors are tracebacks | Help with the program name `game-runtime-mcp-host` (it also lists the environment variables); errors are one line. Exit codes are the same |
| A PNG in the runtime answer (`result.mimeType` is `image/png` with `base64`, or the manifest's `resultImagePath`) | Returns the answer as one text. Does not read `resultImagePath` | Appends it as an image. See "Image results" above |

The connection boundary is the same in both: an `endpoint` that must be http or https (https with a pinned certificate fingerprint), a numeric loopback address and a port written in plain digits, no proxy, the 64 MiB limit on a runtime response, and the `\uXXXX` escape for text that cannot be written as UTF-8. The reference is [`SECURITY.md`](../SECURITY.md); the inputs and their expected answers are in `tests/parity/cases_boundary.py`.

`https` connections (the TLS handshake, the fingerprint check and failures after the handshake) are not part of the process comparison yet. The single executable uses Windows SChannel and the Python host uses OpenSSL. Both are written to give the same fixed error sentences, but they have not been compared against a real TLS server. The Python host's `https` path is covered by `tests/host/test_host_tls.py`, which runs a local TLS server. For the single executable, unit tests cover the checks before connecting, the ClientHello it sends (TLS 1.2, ECDHE with AES-GCM only, no server name) and the result of a failed handshake. `https` in the single executable needs Windows 10 version 1809 or later.

The depth-limit inputs and the PNG-inside-the-answer input are listed in machine-readable form in `tests/parity/known_differences.py`. The parity test also checks that these inputs really are answered differently and that the executable answers as written above. When a difference goes away the test fails, so remove it from both places together. For `User-Agent` only the value is masked and the rest of the request is compared byte for byte. For `--help` only the exit code is compared, and stderr is not compared.

## Verification

Three layers. All are generated and run on the reference version (Python 3.12.0).

| Layer | Location | What it holds | Cases |
|---|---|---|---|
| Standard library table | `rust/testdata/python312_vectors.txt` | Values the Python standard library returned for random input: name matching (fnmatch), paths, the user folder, the endpoint check, URL parsing, redirect URLs, case conversion | 7,119 |
| Call table | `rust/testdata/python312_calls.jsonl` | The call path of the Python host run with the real urllib and http.client and only the socket faked, recorded as (connection target, bytes sent, outcome). Includes inputs that lower the response limit to check its edge | 2,124 |
| Process parity | `tests/parity` | Both implementations started for real, given the same input in the same folder against the same fake runtime, with stdout and the requests the runtime received compared. For the connection-boundary inputs it also checks that both answer as `SECURITY.md` says | 1,359 (3 of them known differences) |

```powershell
# Rust unit tests (they include both tables)
cd rust
cargo test --release

# Process parity. Build the executable first
cargo build --release
cd ..\tests
py -3.12 -X utf8 -m unittest parity.test_parity -v
```

- The parity test is skipped when Python is not 3.12.0 or the executable is missing. With `GAME_RUNTIME_MCP_PARITY_REQUIRED=1` it fails instead of skipping.
- `GAME_RUNTIME_MCP_HOST_EXE` points at an executable in another location.
- `GAME_RUNTIME_MCP_PARITY_SELFCHECK=1` compares the Python host with itself, which checks the parity tooling.
- During development, `py -3.12 -X utf8 -m parity --candidate native [--only group] [--case input]` (run in `tests`) shows the differences and both records directly.

Regenerating the tables:

```powershell
py -3.12 -X utf8 rust\tools\make_unicode_table.py   # rust\src\pycompat\unicode_table.rs
py -3.12 -X utf8 rust\tools\make_test_vectors.py    # rust\testdata\python312_vectors.txt
py -3.12 -X utf8 rust\tools\make_call_vectors.py    # rust\testdata\python312_calls.jsonl
```

`--scale N` multiplies the random input by N. The repository keeps the tables at the default size.

GitHub Actions runs, on Python 3.12.0: a check that the tables match the ones in the repository, the Rust unit tests, the build, and the process parity. Pushing a tag that starts with `v` attaches the executable that passed the same checks, and its SHA-256, to a **draft** release. A person publishes it.

## Source layout

`rust/src` is split into folders by role.

| Location | Role |
|---|---|
| `connect/` | Reading and discovering Session Descriptors, the HTTP and TLS connection to the Runtime Adapter, address checks |
| `manifest/` | Tool Manifest input validation |
| `mcp/` | MCP message handling. `image.rs` attaches a PNG in the answer as an image |
| `pycompat/` | String, JSON and path rules that reproduce Python's values, and the unit-test vector reader |
| `main.rs`, `args.rs` | Entry point and command-line arguments |

## Changing host behavior

1. Change the Python host.
2. Port the same behavior to `rust/src`.
3. Add input that shows the new behavior to a group in `tests/parity`.
4. If the use of the standard library changed, regenerate the tables.
5. Run the three verification layers above.

Behavior that is different on purpose goes into `tests/parity/known_differences.py` and the table in this document, with the reason.

## Measurements

Windows 11, a fake runtime on the same machine (a Python socket server), an explicit session file, Python 3.12.0. Medians.

| Item | Python host | Single executable |
|---|---|---|
| Process start to the `initialize` response (25 runs) | 90 ms | 4 ms |
| One `tools/call` (300 calls) | 13 ms | 0.5 ms |
| One `ping` (300 calls) | 0.013 ms | 0.010 ms |
| Memory (working set after the calls) | 27 MB | 5 MB |

The time the runtime takes to handle a command is not included. A real game adds that.

## An unsigned executable

- It is not signed, so Windows may show a warning when you run it from Explorer.
- When an MCP client starts it as a process, a copy carrying the "downloaded from the internet" mark ran as is.
- Check a downloaded file against its SHA-256, or build it yourself.

## Not checked

- Running on Windows 10 or on ARM64 Windows
- Paths longer than 260 characters, symbolic links (junctions are covered by the parity test), descriptors on network drives
- What SmartScreen does when the file is run from Explorer
- Running on a machine with the Windows system proxy turned on (the proxy environment variable is covered by the parity test, and a unit test checks that the Python host never looks up the system proxy settings)
- How Korean text shows when stdin and stdout are a console instead of pipes
