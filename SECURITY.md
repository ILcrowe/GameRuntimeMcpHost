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
| The Python host runs on a Python built without the `ssl` module and the endpoint is `https` | `Runtime endpoint uses https but this Python has no ssl module.` No connection. |
