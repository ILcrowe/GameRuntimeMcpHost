# Security Policy

## Supported versions

Security fixes are applied to the latest tagged release.

## Reporting a vulnerability

Please report vulnerabilities privately through the repository's GitHub Security Advisory page. Do not open a public issue for token disclosure, loopback bypass, arbitrary command routing, or path traversal findings.

Include the affected version, reproduction steps, expected impact, and any suggested mitigation. Never include a live runtime session token.

## Security boundary

- Runtime endpoints must use a numeric loopback address.
- Runtime endpoints must use the `http` scheme. `https`, `file`, `ftp`, `data` and every other scheme are refused, and so is an endpoint written without a scheme. Nothing is opened for them.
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
| The session file names a `file:`, `data:`, `ftp:`, `https:` or any other non-`http` scheme | `Runtime endpoint must use the http scheme.` Nothing is opened or read. |
| The endpoint starts with `//` and names no scheme (`//127.0.0.1:8123/`) | `unknown url type: '//127.0.0.1:8123/rpc'` (the address as written, with the RPC path). Nothing is opened or read. |
| The connection target carries user info, a percent escape or an IPv6 zone, or is not a numeric loopback address | `Runtime endpoint host must be a plain numeric loopback address (no user info, percent escapes or IPv6 zone).` No connection, no name lookup. |
| The port is above 65535 or not written in plain digits (`+8123`, `8_123`, a space before the digits) | `Runtime endpoint port must be a number from 0 to 65535 written in plain digits.` No connection. |
| The runtime sends more than 64 MiB, declares a larger `Content-Length`, or keeps sending `100 Continue` responses | `Runtime response is larger than 67108864 bytes.` once the limit is reached. A declared length above the limit is refused before the body is read. |
| The runtime answers with a redirect | The redirect is not followed. |
| A runtime response or a client request carries a lone surrogate | Not an error. The reply is written with that character as a `\uXXXX` escape. |
