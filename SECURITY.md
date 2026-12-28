# Security Policy

## Supported versions

Security fixes are applied to the latest tagged release.

## Reporting a vulnerability

Please report vulnerabilities privately through the repository's GitHub Security Advisory page. Do not open a public issue for token disclosure, loopback bypass, arbitrary command routing, or path traversal findings.

Include the affected version, reproduction steps, expected impact, and any suggested mitigation. Never include a live runtime session token.

## Security boundary

- Runtime endpoints must use a numeric loopback address.
- Runtime endpoints must use the `http` or `https` scheme. `file`, `ftp`, `data` and every other scheme are refused, and so is an endpoint written without a scheme. Nothing is opened for them.
- An `https` endpoint is contacted only when the session descriptor also carries `tlsCertificateSha256`: the SHA-256 of the runtime's TLS certificate (DER), written as 64 hexadecimal characters. The host completes the TLS handshake, hashes the certificate the runtime presented, and sends the session token and the command only if the hash equals that value (certificate pinning). Certificate authority, subject name and validity dates are not checked, so a self-signed certificate made for one run is expected. `tlsCertificateSha256` is not read for an `http` endpoint.
- For `https` the host uses TLS 1.2 with ECDHE key exchange and AES-GCM only (`TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256`, `TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384`, `TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256`, `TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384`). It sends no server name (SNI) and does not renegotiate. Every other rule in this list applies to `https` unchanged.
- `https` is still loopback-only. It does not let the host connect to another machine. It keeps the token and the commands away from a program that is not the runtime the session descriptor describes (for example one that took the port after the game crashed and left its descriptor behind) and hides them from anyone observing loopback traffic. It does not protect against a program running as the same user that can read or rewrite the session descriptor: that program can read the token, or change the endpoint back to `http`.
- The single executable needs Windows 10 version 1809 or later for `https` endpoints.
- The address the host actually connects to must be a plain numeric loopback address (`127.0.0.0/8` or `::1`) with no user info, percent escape or IPv6 zone, and the port must be written in plain digits from 0 to 65535. Both are checked immediately before connecting. A refused endpoint is never contacted and no name is looked up.
- The host connects to the runtime directly. Proxy settings (environment variables or the system proxy) are not used.
- Runtime HTTP redirects are rejected.
- A runtime response may be at most 64 MiB for one call, counting the status line, headers and chunk framing. The host stops reading a response that passes that size. Such a response, or one that declares a larger `Content-Length`, becomes a tool error and the host keeps running.
- Text that cannot be encoded as UTF-8 (a lone surrogate in a runtime response or a client request) is written back as a JSON `\uXXXX` escape. It does not end the host.
- Session tokens stay inside the host process and are forwarded only to the configured runtime adapter.
- Tool manifests expose an explicit command allowlist.
- The host does not execute arbitrary C#, read game files, or validate game rules.

## Failure scenarios

What the host does when the boundary is tested. In every case the call ends as a tool error (`Runtime bridge error: …`) unless noted, and the host keeps running and answers the next request.

| Situation | Result |
|---|---|
| A proxy is configured for the process or the system | Ignored. The request goes straight to the runtime address. |
| The session file names a `file:`, `data:`, `ftp:` or any other scheme that is neither `http` nor `https` | `Runtime endpoint must use the http or https scheme.` Nothing is opened or read. |
| The endpoint starts with `//` and names no scheme (`//127.0.0.1:8123/`) | `unknown url type: '//127.0.0.1:8123/rpc'` (the address as written, with the RPC path). Nothing is opened or read. |
| The connection target carries user info, a percent escape or an IPv6 zone, or is not a numeric loopback address | `Runtime endpoint host must be a plain numeric loopback address (no user info, percent escapes or IPv6 zone).` No connection, no name lookup. |
| The port is above 65535 or not written in plain digits (`+8123`, `8_123`, a space before the digits) | `Runtime endpoint port must be a number from 0 to 65535 written in plain digits.` No connection. |
| The runtime sends more than 64 MiB, declares a larger `Content-Length`, or keeps sending `100 Continue` responses | `Runtime response is larger than 67108864 bytes.` once the limit is reached. A declared length above the limit is refused before the body is read. |
| The runtime answers with a redirect | The redirect is not followed. |
| A runtime response or a client request carries a lone surrogate | Not an error. The reply is written with that character as a `\uXXXX` escape. |
| An `https` endpoint without `tlsCertificateSha256`, or with a value that is not a string of 64 hexadecimal characters | `Runtime session tlsCertificateSha256 must be 64 hexadecimal characters when the endpoint uses https.` No connection. |
| The program listening on an `https` endpoint does not complete a TLS 1.2 handshake with an allowed cipher suite (it is not a TLS server, accepts only TLS 1.3, offers only CBC suites, or closes midway) | `<urlopen error Runtime endpoint TLS handshake failed.>` The token and the command are not sent. With automatic session discovery the host looks for the session again and, if it finds a different one, sends the call there once. |
| The certificate presented does not hash to `tlsCertificateSha256` | `<urlopen error Runtime endpoint certificate does not match tlsCertificateSha256.>` The token and the command are not sent. The host looks for the session again as above. |
| The certificate is self-signed or outside its validity dates, and hashes to `tlsCertificateSha256` | Accepted. Only the hash is checked. |
| The TLS connection breaks after the handshake | A record that cannot be decrypted, or a TLS alert: `Runtime endpoint TLS connection failed.` A failure while the request is being sent: `<urlopen error Runtime endpoint TLS connection failed.>` A connection that is closed or reset while the response is being read, with or without a TLS close notification: the same result as an `http` connection that ends at that point (`Remote end closed connection without response`, or an incomplete read). In every case the command may have been delivered, so it is not sent again. |
| A TLS handshake, a send or a read passes the time limit | `<urlopen error timed out>` while the TLS connection is being made or the request is being sent, `timed out` while the response is being read. The call is not sent again. |
| An `https` endpoint names another machine, a proxy is configured, the runtime answers with a redirect or sends more than 64 MiB | The same results as for `http` above. |
| A program running as the same user reads the session descriptor, or rewrites its endpoint to `http` | Not prevented. The host trusts the session descriptor. |

## Agent mode boundary

`game-runtime-mcp-host agent` is the only way the executable starts another program. Every other invocation behaves as described above and never starts one.

- What is started: a provider CLI (Codex, Grok, Claude Code or the Antigravity CLI). Its program path comes from the agent settings file (`--agent-file`). A name without a folder, or no name at all, is looked up in `PATH`; the current folder is not searched. The arguments are fixed by the executable. Nothing a game request carries reaches the program path, the arguments, the working directory or the environment.
- The provider CLI runs without a window, in a working directory under the state folder (`--state-root`), and is ended when the executable ends. The executable places itself in a Windows job object that ends every process it started when the executable exits for any reason, including a crash.
- A Codex conversation is always opened with approval policy `never`, a read-only sandbox and network access off. The settings file and game requests cannot change these.
- Grok is used when the agent settings file lists `providers.grok`. The executable asks the player for no approval of its own; whether a game uses Grok is the game's decision.
- Grok runs with a dedicated runtime profile written by the executable (no skills, tools, MCP servers or project instructions, one turn) in a working directory that must hold nothing else. Before Grok is started, `grok inspect --json` is run there; an active MCP server, project instruction or LSP server, or an unknown answer, stops the start. Hooks and plugins installed in the user's Grok home do not stop the start: they come with the signed-in home and Grok has no switch to turn them off for one run. A plugin's skills and tools are still kept from the model by the profile and that is proved by the record check below, but a user hook runs as it would in any Grok session and the executable does not look at what it does. Before a turn is sent and after the answer arrives, the record Grok keeps for that conversation is read to prove that the profile was applied and that no tool definition reached the model. Without that proof the request is not sent and an answer that already arrived is dropped.
- Grok uses the sign-in already present in its home folder (`GAME_RUNTIME_GROK_SOURCE_HOME`, then `GROK_HOME`, then `.grok` in the user folder). The executable never reads or copies `auth.json`. `USERPROFILE` for the Grok process points to a private folder under the working directory, and the switches that let Grok read other tools' skills, rules, agents, MCP servers, hooks and sessions are turned off through its environment.
- Claude Code is used when the agent settings file lists `providers.claude`. It is always started with every tool off (`--tools ""`), without the MCP servers, hooks, skills, plugins and instruction files of the user's configuration (`--strict-mcp-config`, `--safe-mode`, `--disable-slash-commands`) and with permission prompts off (`--permission-prompts none`). The settings file and game requests cannot change these arguments. On every turn the executable reads the list Claude reports before it answers; a tool or an MCP server in it, a missing list, or a permission question from Claude stops the turn and the answer is not accepted. That hooks, skills and instruction files are off rests on the arguments and is not checked separately.
- Claude uses the sign-in of the environment the executable inherited. The executable never reads or copies Claude's sign-in files. The instructions for Claude are written to a file under the state folder and handed over by path. Claude keeps its conversations in its own home folder; the executable stores only the conversation ID.
- The Antigravity CLI is used when the agent settings file lists `providers.antigravity`. It has no argument that starts it without tools, so the boundary rests on two things the executable does itself. First, Antigravity is started in a working directory under the state folder that holds a single hook file written by the executable (`.agents/hooks.json`), which refuses every tool call before it runs; when that directory holds any other file or folder Antigravity is not started, and a hook file with different content is written again first. Second, because a hook that breaks lets the tool through, the executable watches the tool calls Antigravity reports on every turn: when a tool ran to completion, or a tool call was never reported as refused, Antigravity is ended and the answer is not accepted. The settings file and game requests cannot change either.
- What this does not cover for Antigravity: MCP servers, plugins and user hooks registered in the user's own Antigravity configuration are not turned off (there is no switch for one run). The refusal was checked with Antigravity's built-in tools (reading a file, running a command, searching the web) and not with the tools of an MCP server the user registered. A user hook runs as it would in any Antigravity session and the executable does not look at what it does. Antigravity's own base instructions are always sent; the instructions from the settings file are appended to them. Antigravity keeps its conversations in its own folder in the user's home, not under the state folder; the executable stores only the conversation ID.
- Antigravity uses the sign-in of the environment the executable inherited. The executable never reads or copies its sign-in files.
- Every approval Codex, Grok or Antigravity asks for (running a command, writing a file, a permission prompt) is answered with a refusal. A permission question from Claude ends the turn as described above.
- The executable never signs in to a provider and never asks a provider to sign in. When Codex, Claude or Antigravity is not signed in, the request is closed with `provider_authentication_required`.
- A conversation that cannot be continued is never replaced with a new one silently. The request fails and the stored conversation ID is kept.
- The request `content` is passed to the provider CLI over standard input as it is. The executable does not read it as a command, a path or a setting.
- A request may only change values on an allowlist (`options`): `provider`, `model`, `reasoningEffort`, `conversation`, `outputSchema`, `seedHistory`, `forkThrough`. An unknown name closes that request with `options_invalid`. `model` and `reasoningEffort` accept letters, digits, `.`, `_`, `-` and `:` only.
- `scope` is a relative folder under the state folder. Each part may use letters, digits, `_`, `-` and `.` only. `..`, an absolute path, a drive letter, a backslash, a part that ends in `.`, and Windows device names are refused with `scope_invalid`. Nothing is created for a refused scope.
- An output schema file named in the settings file must be a relative path inside the folder that holds the settings file.
- The game is reached through the same client as every other call: the session token, loopback-only and response size rules above apply unchanged. The executable keeps using the connection details it read at start. When the session descriptor is removed or rewritten, or the game process ends, it closes the provider CLI and exits. When the descriptor carries no process ID it can watch and the game cannot be reached for about 15 seconds, it exits as well.
- Only one agent runs per state folder. A second one exits at once.
- Standard output stays empty. Diagnostics on standard error carry the request ID, the kind, a result code and the elapsed time. Request content and answers are never written there. The conversation log under the state folder is the only place they are stored.

### Agent mode failure scenarios

| Situation | Result |
|---|---|
| The provider CLI is not installed or cannot be started | The request is closed with `connection_failed`. The executable keeps running. |
| The provider CLI is not signed in | The request is closed with `provider_authentication_required`. |
| `grok inspect` reports an active MCP server, project instruction or LSP server | Grok is not started. The request is closed with `generation_failed`. |
| `grok inspect` reports hooks or plugins in the user's Grok home | Grok is started. The record check still applies; hooks are not inspected. |
| Grok leaves no record proving that the dedicated profile was applied to the conversation | The request is not sent. The request is closed with `generation_failed`. |
| Claude reports a tool or an MCP server, reports no list, or asks for permission | The turn is stopped and the answer is not accepted. The request is closed with `generation_failed`. |
| Claude cannot find the stored conversation (for example after the state folder was moved) | The request is closed with `generation_failed`. The stored conversation ID is kept. |
| The Antigravity working directory holds a file or folder other than the hook file | Antigravity is not started. The request is closed with `generation_failed`. |
| Antigravity reports a tool that ran to completion, or a tool call that was never reported as refused | Antigravity is ended and the answer is not accepted. The request is closed with `generation_failed`. |
| Antigravity does not know the model or the reasoning effort | No prompt is sent. The request is closed with `model_rejected`. |
| Antigravity cannot find or cannot load the stored conversation | The request is closed with `generation_failed`. The stored conversation ID is kept. |
| The provider CLI ends while it is answering | The request is closed with `generation_failed`. The next request starts the provider CLI again and continues the stored conversation. |
| The provider CLI asks for approval to run a command or write a file | Refused. |
| The game withdraws a request while it is being answered | Noticed within about one second. The provider CLI is told to stop the turn and the answer is dropped. |
| The deadline of a request passes | The game's queue closes it with `deadline_exceeded`. The executable tells the provider CLI to stop the turn. |
| The executable ends unexpectedly | The provider CLI is ended with it (job object). Waiting requests are closed by the queue at their deadline. |
| The game ends and leaves its session descriptor behind | The executable notices that the game process is gone, closes the provider CLI and exits with code 0. |
| A second agent is started for the same state folder | It exits with code 3 without contacting the game. |
| Play mode is stopped and started again in the editor | The first agent exits because its session is gone or replaced. The new play session starts its own. |
| `scope` contains `..` or `options` contains an unknown name | Only that request is closed (`scope_invalid`, `options_invalid`). No file is created and no provider CLI is started for it. |
| The request names a kind the settings file does not list | The request is closed with `kind_unknown`. |
| The settings file is missing or malformed | The executable does not start. It writes the reason to standard error and exits with code 1. |
| Another program running as the same user reads the session descriptor and takes or answers requests | Not prevented. This is the same same-user boundary as above. |
