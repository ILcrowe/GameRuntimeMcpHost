# Multiple runtime selection

Use explicit session selectors when several players, clients, or servers from the same product run on one machine.

## Session search

Without a wildcard, `--session-name game-runtime-mcp-session.json` searches both:

```text
game-runtime-mcp-session.json
game-runtime-mcp-session-*.json
```

The host searches in two steps:

```text
directly under LocalLow/<company>/<product> (Unity's Application.persistentDataPath)
-> all of LocalLow, only when no matching descriptor is there
```

When a matching descriptor sits directly under `<company>/<product>`, the host does not search the rest of `LocalLow`. Descriptors at other depths, such as a deeper folder or directly under `LocalLow/<company>`, are then not candidates even when they are newer. When nothing there matches (including when it only holds descriptors of another product or unreadable files), the host searches all of `LocalLow`.

Without selectors, the newest matching product descriptor wins within the step that produced candidates.

## When selection happens

The host remembers the session it found and does not search `LocalLow` again until one of these happens:

- The remembered descriptor disappears or is rewritten: the next call searches again from the start.
- A call fails: the host forgets the session and the next call searches again from the start.
- The remembered session rejects the call without running the command, either by refusing the connection or by answering HTTP 401 because the session token does not match: the host searches again within the same call and resends once if a different session is selected.

A session that rejects the call right after it was found returns the error without another search. The host also does not resend when the new search selects the same session again.

Treating HTTP 401 as a rejection before execution relies on the runtime adapter checking the session token before the command and answering 401 only for a token mismatch. With an adapter that answers 401 after handling the command, the same command can run once on each of two runtimes.

Before it remembers a descriptor, the host reads it again and checks it against the selection criteria. If the descriptor was rewritten during the search so that it no longer matches, the host does not remember it and the next call searches again. That one call is still sent to the descriptor that was already picked.

Failures where the command may have run, such as timeouts, dropped connections, and HTTP errors other than 401, are never resent. An HTTP error from a live runtime (for example 504) is also a failed call, so the next call searches again and the selection rules may pick a different target.

An `ok=false` reply that the runtime returns with HTTP 200 is a normal answer, not a failed call. The MCP result shows `isError=true`, but the host keeps the remembered session.

While calls to the remembered runtime succeed and its descriptor is unchanged, a newer session published by the same product in a different file does not replace it. When the remembered descriptor is overwritten, the next call applies the selection rules from the start. If the runtime that overwrote it does not match the selection criteria (product, instance, role), another candidate is selected or the call reports that no session was found.

If a call arrives while the remembered runtime's descriptor is being rewritten or the runtime is restarting, another matching runtime can be selected and remembered. After that, the target does not change while calls to the newly remembered runtime succeed, even when the original runtime comes back.

When several runtimes run together, give each instance its own file name and pin the target with `--session-instance` and `--session-role`. The target is pinned when exactly one runtime matches the selectors. To change a pinned target, change the selectors (registration arguments or environment variables) and restart the host. A host without selectors searches again after a call to the previous runtime fails (including when that runtime has exited) or the host restarts, and then picks the most recently updated descriptor in the search order above.

When the host searches (on the first call, or after it forgot the session) and the most recently updated matching descriptor was left behind by a runtime that has exited, that descriptor is still selected and the call fails even when another runtime is alive. The failure is usually a refused connection, or HTTP 401 when another runtime now uses that port. A leftover descriptor directly under `<company>/<product>` is selected even when it is older than a descriptor that a live runtime published at another depth. Delete the leftover descriptor, or name the target with selectors that the leftover descriptor does not match. A host that already remembers a live runtime is not affected while its calls succeed.

If the remembered runtime exits and leaves its descriptor behind, the next call waits for the connection to be refused (about two seconds on Windows) before it searches again. If another runtime has taken over that port and rejects the token with HTTP 401, the host searches again the same way. If a program that does not check the token has taken over that port and answers HTTP 200 with JSON, the call does not fail, so the host does not search again. Delete the leftover descriptor in that case. The resend gets the full call timeout again, so one call can take about twice the call timeout plus the search time. Code that uses `DiscoveringRuntimeClient` directly with a call timeout of about two seconds or less gets a timeout instead of a refused connection, and the next call searches again.

Each host process (each `DiscoveringRuntimeClient` object) keeps its own memory. Several hosts can remember different runtimes.

## Instance and role selectors

A game-owned adapter may publish:

```json
{
  "product": "ExampleGame",
  "instanceId": "client-01",
  "role": "client"
}
```

Host registration:

```powershell
game-runtime-mcp-host `
  --session-name game-runtime-mcp-session.json `
  --session-product ExampleGame `
  --session-instance client-01 `
  --session-role client `
  --tools-file C:\path\to\game-runtime.tools.json
```

Environment variables:

```text
GAME_RUNTIME_MCP_SESSION_INSTANCE
GAME_RUNTIME_MCP_SESSION_ROLE
```

## Unity sample

The bundled bridge already exposes `SessionFileName`. Assign a unique file name before `Start`:

```csharp
bridge.SessionProductName = "ExampleGame";
bridge.SessionFileName =
    "game-runtime-mcp-session-client-01.json";
```

`--session-instance client-01` can match the `-client-01` file-name suffix even when the descriptor does not publish `instanceId`.

`--session-role` requires a descriptor `role` field. A game can either encode the role in the instance ID or extend its owned descriptor metadata.

After attachment, verify the target through `runtime_status` before mutation.
