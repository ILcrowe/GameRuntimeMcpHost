"""입력 묶음 2: Runtime 연결(endpoint·token·응답 모양), 자동 탐색·기억·재전송, 제한 시간."""

from __future__ import annotations

import json
import os
import random
import subprocess
import threading
from pathlib import Path

from .cases_protocol import OK, OPEN_MANIFEST, session_for, start
from .fake_runtime import Reset, Stall, http_reply, ok_reply
from .harness import Runner, call, set_mtime, write_json

DROP = object()
ECHO = call("echo", {"x": 1})


# endpoint · token · tokenHeader · rpcPath ----------------------------------------------------

def endpoint_variants(port: int, port6: int | None, dead_port: int) -> list[tuple[str, dict]]:
    base = f"http://127.0.0.1:{port}"
    variants = [
        ("plain", {"endpoint": base + "/"}),
        ("no-slash", {"endpoint": base}),
        ("double-slash", {"endpoint": base + "//"}),
        ("base-path", {"endpoint": base + "/api", "rpcPath": "rpc"}),
        ("base-path-slash", {"endpoint": base + "/api/", "rpcPath": "/v1/rpc"}),
        ("rpc-default", {"rpcPath": DROP}),
        ("rpc-no-slash", {"rpcPath": "rpc"}),
        ("rpc-many-slashes", {"rpcPath": "///rpc"}),
        ("rpc-empty", {"rpcPath": ""}),
        ("rpc-query", {"rpcPath": "/rpc?x=1&y=%20"}),
        ("rpc-percent", {"rpcPath": "/r%70c"}),
        ("rpc-number", {"rpcPath": 5}),
        ("rpc-null", {"rpcPath": None}),
        ("rpc-bool", {"rpcPath": True}),
        ("rpc-float", {"rpcPath": 1.0}),
        ("rpc-list", {"rpcPath": ["a", 1]}),
        ("rpc-object", {"rpcPath": {"a": "b"}}),
        ("rpc-space", {"rpcPath": "/a b"}),
        ("rpc-tab", {"rpcPath": "/a\tb"}),
        ("rpc-delete-char", {"rpcPath": "/a\x7fb"}),
        ("rpc-korean", {"rpcPath": "/한글"}),
        ("rpc-one-non-ascii", {"rpcPath": "/caf\u00e9/x"}),
        ("rpc-fragment", {"rpcPath": "/rpc#frag"}),
        ("rpc-two-fragments", {"rpcPath": "/a#b#c"}),
        ("rpc-trailing-space", {"rpcPath": "/rpc "}),
        ("rpc-punctuation", {"rpcPath": "/a;b=c,d'e\"f<g>h[i]{j}|k\\l^m`n"}),
        ("endpoint-fragment", {"endpoint": base + "/#x"}),
        ("endpoint-fragment-no-path", {"endpoint": base + "#x"}),
        ("endpoint-query", {"endpoint": base + "?x=1"}),
        ("endpoint-upper-scheme", {"endpoint": f"HTTP://127.0.0.1:{port}/"}),
        ("endpoint-leading-space", {"endpoint": " " + base + "/"}),
        ("endpoint-trailing-space", {"endpoint": base + "/ "}),
        ("endpoint-newline", {"endpoint": base + "/\n"}),
        ("endpoint-angle-brackets", {"endpoint": "<" + base + "/>"}),
        ("endpoint-number", {"endpoint": 5}),
        ("endpoint-null", {"endpoint": None}),
        ("endpoint-empty", {"endpoint": ""}),
        ("endpoint-list", {"endpoint": [base + "/"]}),
        ("endpoint-missing", {"endpoint": DROP}),
        ("token-missing", {"token": DROP}),
        ("endpoint-localhost", {"endpoint": f"http://localhost:{port}/"}),
        ("endpoint-upper-localhost", {"endpoint": f"http://LocalHost:{port}/"}),
        ("endpoint-name", {"endpoint": "http://game.example.test/"}),
        ("endpoint-korean-host", {"endpoint": "http://게임/"}),
        ("endpoint-quote-host", {"endpoint": "http://it's\"x/"}),
        ("endpoint-private", {"endpoint": f"http://192.168.0.10:{port}/"}),
        ("endpoint-zero", {"endpoint": f"http://0.0.0.0:{port}/"}),
        ("endpoint-leading-zero", {"endpoint": f"http://127.0.0.01:{port}/"}),
        ("endpoint-short-ip", {"endpoint": f"http://127.1:{port}/"}),
        ("endpoint-decimal-ip", {"endpoint": f"http://2130706433:{port}/"}),
        ("endpoint-hex-ip", {"endpoint": f"http://0x7f.0.0.1:{port}/"}),
        ("endpoint-octet-too-big", {"endpoint": f"http://127.0.0.256:{port}/"}),
        ("endpoint-five-octets", {"endpoint": f"http://127.0.0.1.1:{port}/"}),
        ("endpoint-no-scheme", {"endpoint": f"127.0.0.1:{port}/"}),
        ("endpoint-no-slashes", {"endpoint": f"http:127.0.0.1:{port}/"}),
        ("endpoint-one-slash", {"endpoint": f"http:/127.0.0.1:{port}/"}),
        ("endpoint-scheme-relative", {"endpoint": f"//127.0.0.1:{port}/"}),
        ("endpoint-unknown-scheme", {"endpoint": f"gopher://127.0.0.1:{port}/"}),
        ("endpoint-odd-scheme", {"endpoint": f"x+y-z.1://127.0.0.1:{port}/"}),
        ("endpoint-bad-port", {"endpoint": "http://127.0.0.1:abc/"}),
        ("endpoint-empty-host", {"endpoint": f"http://:{port}/"}),
        ("endpoint-ipv4-in-brackets", {"endpoint": f"http://[127.0.0.1]:{port}/"}),
        ("endpoint-bracket-open", {"endpoint": f"http://[::1:{port}/"}),
        ("endpoint-bracket-close", {"endpoint": f"http://::1]:{port}/"}),
        ("endpoint-ipv6-unbracketed", {"endpoint": f"http://::1:{port}/"}),
        ("endpoint-ipv6-not-loopback", {"endpoint": "http://[::2]:9/"}),
        ("endpoint-ipv6-link-local", {"endpoint": "http://[fe80::1]:9/"}),
        ("endpoint-ipv6-garbage", {"endpoint": "http://[zz]:9/"}),
        ("endpoint-other-loopback", {"endpoint": f"http://127.0.0.2:{port}/"}),
        ("endpoint-dead-port", {"endpoint": f"http://127.0.0.1:{dead_port}/"}),
        ("endpoint-ipv4-mapped", {"endpoint": f"http://[::ffff:127.0.0.1]:{port}/"}),
        ("endpoint-ipv4-mapped-hex", {"endpoint": f"http://[::ffff:7f00:1]:{port}/"}),
        ("endpoint-port-zero", {"endpoint": "http://127.0.0.1:0/"}),
        ("endpoint-port-leading-zeros", {"endpoint": f"http://127.0.0.1:000{port}/"}),
        ("endpoint-port-4301-digits", {"endpoint": "http://127.0.0.1:" + "1" * 4301 + "/"}),
        ("endpoint-port-text-after-digits", {"endpoint": f"http://127.0.0.1:{port}x/"}),
        ("token-number", {"token": 123}),
        ("token-null", {"token": None}),
        ("token-bool", {"token": False}),
        ("token-float", {"token": 1.50}),
        ("token-list", {"token": ["a", 1, None, True, 'q"', "it's"]}),
        ("token-object", {"token": {"k": "v"}}),
        ("token-empty", {"token": ""}),
        ("token-latin1", {"token": "caf\u00e9"}),
        ("token-korean", {"token": "토큰"}),
        ("token-one-wide", {"token": "ab\u20acd"}),
        ("token-inner-space", {"token": "a b"}),
        ("token-newline", {"token": "a\nb"}),
        ("token-carriage-return", {"token": "a\rb"}),
        ("token-quotes", {"token": "a'b\"c\\d"}),
        ("header-custom", {"tokenHeader": "X-API-KEY"}),
        ("header-underscore", {"tokenHeader": "x_custom_token"}),
        ("header-lower", {"tokenHeader": "authorization"}),
        ("header-digits", {"tokenHeader": "X-1a-b2c"}),
        ("header-inner-space", {"tokenHeader": "Bad Name"}),
        ("header-leading-space", {"tokenHeader": " lead"}),
        ("header-empty", {"tokenHeader": ""}),
        ("header-colon", {"tokenHeader": "A:B"}),
        ("header-newline", {"tokenHeader": "A\nB"}),
        ("header-korean", {"tokenHeader": "한글"}),
        ("header-number", {"tokenHeader": 5}),
        ("header-null", {"tokenHeader": None}),
        ("header-is-content-type", {"tokenHeader": "content-type"}),
        ("header-is-host", {"tokenHeader": "HOST"}),
        ("header-is-connection", {"tokenHeader": "Connection"}),
        ("header-is-user-agent", {"tokenHeader": "user-agent"}),
        ("header-is-accept-encoding", {"tokenHeader": "Accept-Encoding"}),
        ("extra-fields", {"protocolVersion": 99, "unknown": [1, 2], "instanceId": "x"}),
    ]
    if port6 is not None:
        variants += [
            ("endpoint-ipv6", {"endpoint": f"http://[::1]:{port6}/"}),
            ("endpoint-ipv6-full", {"endpoint": f"http://[0:0:0:0:0:0:0:1]:{port6}/"}),
            ("endpoint-ipv6-upper", {"endpoint": f"http://[0000:0000:0000:0000:0000:0000:0000:0001]:{port6}/api"}),
        ]
    return variants


def group_endpoints(run: Runner) -> None:
    run.reset_runtimes()
    runtime = run.runtimes["A"]
    runtime.reply = OK
    six = run.runtimes.get("V6")
    if six is not None:
        six.reply = OK
    process, session, _ = start(run, "endpoints", OPEN_MANIFEST)
    sequence = 1

    def rewrite(content) -> None:
        nonlocal sequence
        sequence += 1
        if isinstance(content, bytes):
            session.write_bytes(content)
            set_mtime(session, sequence)
        else:
            write_json(session, content, sequence)

    variants = endpoint_variants(runtime.port, six.port if six else None, run.extras["dead"].port)
    for name, overrides in variants:
        content = session_for(runtime, **overrides)
        for key in [key for key, value in content.items() if value is DROP]:
            del content[key]
        rewrite(content)
        run.exchange(f"endpoints/{name}", process, ECHO)

    # 세션 파일 자체가 이상해진 경우. 고친 뒤에는 다시 붙어야 한다.
    for name, content in (
        ("file-invalid-json", b"{"),
        ("file-empty", b""),
        ("file-list", b"[1]"),
        ("file-bom", b"\xef\xbb\xbf" + json.dumps(session_for(runtime)).encode()),
        ("file-invalid-utf8", b'{"endpoint":"\xff"}'),
        ("file-bom-invalid-utf8", b'\xef\xbb\xbf{"endpoint":"\xed\xa0\x80"}'),
        ("file-truncated-utf8", b'{"endpoint":"\xe2\x82'),
        ("file-utf16", json.dumps(session_for(runtime)).encode("utf-16")),
        ("file-nan", ('{"endpoint":"http://127.0.0.1:%d/","token":"t","x":[NaN,-Infinity]}' % runtime.port).encode()),
        ("file-duplicate-keys", ('{"endpoint":"http://127.0.0.1:1/","token":"a","endpoint":"http://127.0.0.1:%d/","token":"b"}' % runtime.port).encode()),
    ):
        rewrite(content)
        run.exchange(f"endpoints/{name}", process, ECHO)
    rewrite(session_for(runtime))
    run.exchange("endpoints/file-restored", process, ECHO)
    session.unlink()
    run.exchange("endpoints/file-deleted", process, ECHO)
    rewrite(session_for(runtime))
    run.exchange("endpoints/file-back", process, ECHO)
    # 수정 시각이 그대로면 내용이 바뀌어도 다시 읽지 않는다.
    session.write_text(json.dumps(session_for(runtime, token="unseen")), encoding="utf-8")
    set_mtime(session, sequence)
    run.exchange("endpoints/file-same-mtime", process, ECHO)
    run.close_hosts()


# HTTP 응답 모양 --------------------------------------------------------------------------------

BODY = b'{"ok":true}'


def _response(head: bytes, body: bytes = BODY) -> bytes:
    return head + body


def _headers(count: int) -> bytes:
    lines = b"".join(b"X-%d: %d\r\n" % (index, index) for index in range(count))
    return b"HTTP/1.1 200 OK\r\n" + lines + b"\r\n" + BODY


REPLIES = [
    ("ok", http_reply(BODY)),
    ("ok-false", http_reply('{"ok":false,"error":"거절"}')),
    ("ok-missing", http_reply('{"result":1}')),
    ("ok-zero", http_reply('{"ok":0}')),
    ("ok-one", http_reply('{"ok":1}')),
    ("ok-string", http_reply('{"ok":"no"}')),
    ("ok-empty-string", http_reply('{"ok":""}')),
    ("ok-null", http_reply('{"ok":null}')),
    ("ok-list", http_reply('{"ok":[]}')),
    ("ok-nonempty-list", http_reply('{"ok":[0]}')),
    ("ok-object", http_reply('{"ok":{}}')),
    ("ok-nonempty-object", http_reply('{"ok":{"a":0}}')),
    ("ok-float-zero", http_reply('{"ok":0.0}')),
    ("ok-negative-zero", http_reply('{"ok":-0.0}')),
    ("ok-tiny", http_reply('{"ok":5e-324}')),
    ("ok-underflow", http_reply('{"ok":1e-400}')),
    ("ok-nan", http_reply('{"ok":NaN}')),
    ("ok-big", http_reply('{"ok":123456789012345678901234567890}')),
    ("ok-big-zero", http_reply('{"ok":' + "0" * 1 + "}")),
    ("ok-duplicate", http_reply('{"ok":true,"ok":false}')),
    ("empty-object", http_reply("{}")),
    ("list", http_reply("[1,2]")),
    ("string", http_reply('"text"')),
    ("number", http_reply("5")),
    ("float", http_reply("1.5")),
    ("true", http_reply("true")),
    ("null", http_reply("null")),
    ("empty-body", http_reply("")),
    ("whitespace-body", http_reply("  \r\n")),
    ("invalid-json", http_reply('{"ok":')),
    ("trailing-garbage", http_reply('{"ok":true} x')),
    ("two-values", http_reply('{"ok":true}{"ok":false}')),
    ("html", http_reply("<html><body>오류</body></html>")),
    ("bom", http_reply(b"\xef\xbb\xbf" + BODY)),
    ("invalid-utf8", http_reply(b'{"ok":true,"t":"\xff"}')),
    ("invalid-continuation", http_reply(b'{"t":"\xe2\x28\xa1"}')),
    ("truncated-utf8", http_reply(b'{"t":"\xed\x95')),
    ("utf8-surrogate-bytes", http_reply(b'{"t":"\xed\xa0\x80"}')),
    ("overlong", http_reply(b'"\xc0\xaf"')),
    ("too-large-code-point", http_reply(b'"\xf4\x90\x80\x80"')),
    ("five-byte-form", http_reply(b'"\xf8\x88\x80\x80\x80"')),
    ("lone-continuation", http_reply(b'"a\x80b"')),
    ("truncated-four-byte", http_reply(b'"\xf0\x9f\x98"')),
    ("utf16", http_reply(BODY.decode().encode("utf-16"))),
    ("escaped-pair", http_reply(r'{"ok":true,"t":"\ud83d\ude00 \u00e9 \u0000 \u001f"}')),
    ("korean", http_reply('{"ok":true,"message":"한글 응답 \\" \\\\ \\n \\/ 😀"}')),
    ("float-forms", http_reply('{"ok":true,"v":[1.0,1e5,1E-7,0.1,1e16,1e22,1e23,123456789012345678,1.5e300,-0.0,2.5e-5,1e-4,0.00001,1.7976931348623157e308,1e309,-1e309]}')),
    ("key-order", http_reply('{"z":1,"ok":true,"a":{"y":1,"b":2},"":0,"한":1}')),
    ("pretty", http_reply('{\n  "ok": true,\n  "list": [ 1 , 2 ]\n}\n')),
    ("large", http_reply('{"ok":true,"data":"' + "가" * 300_000 + '"}')),
    ("status-201", http_reply(BODY, status="201 Created")),
    ("status-204", http_reply(BODY, status="204 No Content")),
    ("status-299", http_reply(BODY, status="299 Whatever It Is")),
    ("status-400", http_reply('{"ok":false}', status="400 Bad Request")),
    ("status-401", http_reply("", status="401 Unauthorized")),
    ("status-403", http_reply("", status="403 Forbidden")),
    ("status-404", http_reply("", status="404 Not Found")),
    ("status-500", http_reply("boom", status="500 Internal Server Error")),
    ("status-no-reason", http_reply("", status="503")),
    ("status-reason-spaces", http_reply("", status="500   Many   Spaces  ")),
    ("status-reason-latin1", b"HTTP/1.1 500 Erreur \xe9\xa0\r\nContent-Length: 0\r\n\r\n"),
    ("status-199", http_reply(BODY, status="199 Early")),
    ("status-101", http_reply(BODY, status="101 Switching Protocols")),
    ("status-100-then-200", b"HTTP/1.1 100 Continue\r\nX-A: 1\r\n\r\n" + http_reply(BODY)),
    ("status-100-twice", b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 100 Continue\r\n\r\n" + http_reply(BODY)),
    ("status-100-only", b"HTTP/1.1 100 Continue\r\n\r\n"),
    ("redirect-301", http_reply("", status="301 Moved Permanently", extra="Location: http://127.0.0.1:1/x\r\n")),
    ("redirect-302", http_reply("", status="302 Found", extra="Location: http://127.0.0.1:1/x\r\n")),
    ("redirect-303", http_reply("", status="303 See Other", extra="Location: /x\r\n")),
    ("redirect-307", http_reply("", status="307 Temporary Redirect", extra="location: x\r\n")),
    ("redirect-308", http_reply("", status="308 Permanent Redirect", extra="Location: http://example.test/\r\n")),
    ("redirect-no-location", http_reply("", status="302 Found")),
    ("redirect-uri-header", http_reply("", status="302 Found", extra="URI: /x\r\n")),
    ("redirect-empty-location", http_reply("", status="302 Found", extra="Location: \r\n")),
    ("redirect-file-scheme", http_reply("", status="302 Found", extra="Location: file:///c:/x\r\n")),
    ("redirect-odd-scheme", http_reply("", status="302 Moved For Now", extra="Location: JavaScript:alert(1)\r\n")),
    ("redirect-https", http_reply("", status="302 Found", extra="Location: https://127.0.0.1/\r\n")),
    ("redirect-ftp", http_reply("", status="302 Found", extra="Location: ftp://127.0.0.1/\r\n")),
    ("redirect-bad-ipv6", http_reply("", status="302 Found", extra="Location: http://[::1/\r\n")),
    ("redirect-300", http_reply("", status="300 Multiple Choices", extra="Location: /x\r\n")),
    ("redirect-304", http_reply(BODY, status="304 Not Modified")),
    ("redirect-305", http_reply("", status="305 Use Proxy", extra="Location: /x\r\n")),
    ("http10", _response(b"HTTP/1.0 200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("http10-no-length", _response(b"HTTP/1.0 200 OK\r\n\r\n")),
    ("http11-no-length", _response(b"HTTP/1.1 200 OK\r\n\r\n")),
    ("http11-keep-alive-with-length", _response(b"HTTP/1.1 200 OK\r\nConnection: keep-alive\r\nContent-Length: 11\r\n\r\n")),
    ("http12", _response(b"HTTP/1.2 200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("http2", _response(b"HTTP/2.0 200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("http09", _response(b"HTTP/0.9 200 OK\r\n\r\n")),
    ("http-no-version", _response(b"HTTP/ 200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("http-lowercase", _response(b"http/1.1 200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("lf-only", _response(b"HTTP/1.1 200 OK\nContent-Length: 11\n\n")),
    ("no-reason", _response(b"HTTP/1.1 200\r\nContent-Length: 11\r\n\r\n")),
    ("extra-spaces", _response(b"HTTP/1.1   200   OK  \r\nContent-Length: 11\r\n\r\n")),
    ("tab-separated", _response(b"HTTP/1.1\t200\tOK\r\nContent-Length: 11\r\n\r\n")),
    ("status-plus", _response(b"HTTP/1.1 +200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("status-underscore", _response(b"HTTP/1.1 2_00 OK\r\nContent-Length: 11\r\n\r\n")),
    ("status-leading-zeros", _response(b"HTTP/1.1 0200 OK\r\nContent-Length: 11\r\n\r\n")),
    ("status-two-digits", _response(b"HTTP/1.1 99 X\r\n\r\n")),
    ("status-four-digits", _response(b"HTTP/1.1 1000 X\r\n\r\n")),
    ("status-negative", _response(b"HTTP/1.1 -200 X\r\n\r\n")),
    ("status-text", _response(b"HTTP/1.1 abc OK\r\n\r\n")),
    ("status-float", _response(b"HTTP/1.1 200.0 OK\r\n\r\n")),
    ("status-only-version", _response(b"HTTP/1.1\r\n\r\n")),
    ("not-http", b"HELLO\r\n\r\n"),
    ("not-http-latin1", b"\xff\xfe binary \x00\r\n\r\n"),
    ("empty-line-first", b"\r\n" + http_reply(BODY)),
    ("nothing", b""),
    ("partial-status", b"HTTP/1.1 200"),
    ("headers-then-end", b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n"),
    ("lowercase-header", _response(b"HTTP/1.1 200 OK\r\ncontent-length: 11\r\n\r\n")),
    ("header-spaces", _response(b"HTTP/1.1 200 OK\r\nContent-Length:   11  \r\n\r\n")),
    ("header-no-space", _response(b"HTTP/1.1 200 OK\r\nContent-Length:11\r\n\r\n")),
    ("header-space-before-colon", _response(b"HTTP/1.1 200 OK\r\nContent-Length : 4\r\n\r\n")),
    ("duplicate-length", _response(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nContent-Length: 11\r\n\r\n")),
    ("length-short", http_reply(BODY, length=5)),
    ("length-long", http_reply(BODY, length=50)),
    ("length-zero", http_reply(BODY, length=0)),
    ("length-negative", _response(b"HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\n")),
    ("length-text", _response(b"HTTP/1.1 200 OK\r\nContent-Length: abc\r\n\r\n")),
    ("length-plus", _response(b"HTTP/1.1 200 OK\r\nContent-Length: +11\r\n\r\n")),
    ("length-underscore", _response(b"HTTP/1.1 200 OK\r\nContent-Length: 1_1\r\n\r\n")),
    ("length-empty", _response(b"HTTP/1.1 200 OK\r\nContent-Length:\r\n\r\n")),
    ("length-float", _response(b"HTTP/1.1 200 OK\r\nContent-Length: 11.0\r\n\r\n")),
    ("length-huge", _response(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999\r\n\r\n")),
    # 길이만 크게 적은 응답. 그만큼의 메모리를 잡으려다 실패하는 자리까지 같아야 한다.
    ("length-2-to-62", _response(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % 2**62)),
    ("length-2-to-63-minus-34", _response(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % (2**63 - 34))),
    ("length-2-to-63-minus-33", _response(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % (2**63 - 33))),
    ("length-2-to-63-minus-1", _response(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % (2**63 - 1))),
    ("length-2-to-63", _response(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % 2**63)),
    ("length-4300-digits", _response(b"HTTP/1.1 200 OK\r\nContent-Length: " + b"1" * 4300 + b"\r\n\r\n")),
    ("length-4301-digits", _response(b"HTTP/1.1 200 OK\r\nContent-Length: " + b"1" * 4301 + b"\r\n\r\n")),
    ("int-4300-digits", http_reply('{"ok":true,"n":' + "8" * 4300 + "}")),
    ("int-4301-digits", http_reply('{"ok":true,"n":' + "8" * 4301 + "}")),
    ("nested-900", http_reply('{"ok":true,"v":' + "[" * 900 + "]" * 900 + "}")),
    ("nested-900-objects", http_reply('{"ok":true,"v":' + '{"k":' * 900 + "1" + "}" * 900 + "}")),
    ("nested-3000", http_reply("[" * 3000 + "]" * 3000)),
    ("nested-3000-objects", http_reply('{"a":' * 3000 + "1" + "}" * 3000)),
    ("chunked", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"ok\"\r\n6\r\n:true}\r\n0\r\n\r\n"),
    ("chunked-extension", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nB;name=value\r\n{\"ok\":true}\r\n0;last\r\n\r\n"),
    ("chunked-lower-hex", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-padded-size", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n 00b \r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-with-length", b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-case", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-trailer", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\nX-T: 1\r\nX-U: 2\r\n\r\n"),
    ("chunked-no-last-line", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n"),
    ("chunked-no-final-chunk", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n"),
    ("chunked-bad-size", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-empty-size", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-truncated", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\""),
    ("chunked-second-truncated", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"ok\"\r\n6\r\n:tr"),
    ("chunked-only-headers", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"),
    ("chunked-gzip-list", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("chunked-trailing-space", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked \r\n\r\n" + BODY),
    ("chunked-on-204", b"HTTP/1.1 204 No Content\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"),
    ("header-no-colon", _response(b"HTTP/1.1 200 OK\r\nGarbage line\r\nContent-Length: 4\r\n\r\n")),
    ("header-continuation", _response(b"HTTP/1.1 200 OK\r\nX-A: 1\r\n folded\r\nContent-Length: 11\r\n\r\n")),
    ("header-length-folded", _response(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n 1\r\n\r\n")),
    ("header-first-continuation", _response(b"HTTP/1.1 200 OK\r\n folded\r\nContent-Length: 11\r\n\r\n")),
    ("header-empty-name", _response(b"HTTP/1.1 200 OK\r\n: x\r\nContent-Length: 11\r\n\r\n")),
    ("header-bare-cr", _response(b"HTTP/1.1 200 OK\r\nX: a\rContent-Length: 4\r\n\r\n")),
    ("header-latin1-name", _response(b"HTTP/1.1 200 OK\r\nX-N\xe9: 1\r\nContent-Length: 4\r\n\r\n")),
    ("header-latin1-value", _response(b"HTTP/1.1 200 OK\r\nX-N: \xe9\r\nContent-Length: 4\r\n\r\n")),
    ("header-from-line", _response(b"HTTP/1.1 200 OK\r\nFrom someone\r\nContent-Length: 4\r\n\r\n")),
    ("header-from-line-later", _response(b"HTTP/1.1 200 OK\r\nX: 1\r\nFrom someone\r\nContent-Length: 4\r\n\r\n")),
    ("headers-99", _headers(99)),
    ("headers-100", _headers(100)),
    ("long-header-line", _response(b"HTTP/1.1 200 OK\r\nX: " + b"a" * 65_536 + b"\r\nContent-Length: 11\r\n\r\n")),
    ("header-line-at-limit", _response(b"HTTP/1.1 200 OK\r\nX: " + b"a" * 65_531 + b"\r\nContent-Length: 11\r\n\r\n")),
    ("long-status-line", _response(b"HTTP/1.1 200 " + b"a" * 65_536 + b"\r\nContent-Length: 11\r\n\r\n")),
    ("reset-immediately", Reset()),
]


def group_replies(run: Runner) -> None:
    run.reset_runtimes()
    runtime = run.runtimes["A"]
    process, _, _ = start(run, "replies", OPEN_MANIFEST)
    for name, reply in REPLIES:
        runtime.reply = reply
        run.exchange(f"replies/{name}", process, ECHO)
    run.close_hosts()


# 자동 탐색 · 기억 · 재전송 ---------------------------------------------------------------------

def _junction(link: Path, target: Path) -> None:
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(link), str(target)],
        check=True,
        capture_output=True,
    )


class Home:
    """가짜 사용자 폴더 하나와 그 안의 LocalLow."""

    def __init__(self, run: Runner, name: str):
        self.run = run
        self.root = run.fresh_dir(name)
        self.local_low = self.root / "AppData" / "LocalLow"
        self.local_low.mkdir(parents=True)
        self.tools = write_json(self.root / "tools.json", OPEN_MANIFEST)
        self.sequence = 0

    def put(self, relative: str, runtime_name: str | None, sequence: int | None = None, raw=None, **fields) -> Path:
        """Descriptor를 쓴다. token에 상대 경로를 넣어 어느 파일이 골라졌는지 요청에서 보이게 한다."""

        if sequence is None:
            self.sequence += 1
            sequence = self.sequence
        path = self.local_low / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        if raw is not None:
            path.write_bytes(raw)
            set_mtime(path, sequence)
            return path
        content = {"product": "ParityGame", "token": relative}
        if runtime_name is not None:
            content["endpoint"] = f"http://127.0.0.1:{self.run.runtimes[runtime_name].port}/"
        content.update(fields)
        for key in [key for key, value in content.items() if value is DROP]:
            del content[key]
        return write_json(path, content, sequence)

    def host(self, *args: str, userprofile: str | None = None, **env: str):
        full = ["--tools-file", self.tools, "--session-name", "s.json", "--session-product", "ParityGame", *args]
        return self.run.host(full, cwd=self.root, USERPROFILE=userprofile or str(self.root), **env)


def group_discovery(run: Runner) -> None:
    run.reset_runtimes()
    a, b = run.runtimes["A"], run.runtimes["B"]

    def scenario(name: str) -> Home:
        run.close_hosts()
        run.reset_runtimes()
        return Home(run, f"d-{name}")

    def step(name: str, process, data: bytes = ECHO) -> None:
        run.exchange(f"discovery/{name}", process, data)

    home = scenario("basic")
    home.put("Co/Game/s.json", "A")
    process = home.host()
    step("basic-first", process)
    step("basic-second", process)

    home = scenario("deeper")
    home.put("Co/Game/sub/more/s.json", "A")
    step("deeper", home.host())

    home = scenario("shallow")
    home.put("s.json", "A", sequence=1)
    home.put("Co/s.json", "B", sequence=2)
    step("shallow", home.host())

    home = scenario("two-level-first")
    home.put("Co/Game/s.json", "A", sequence=1)
    home.put("Co/Game/deep/s.json", "B", sequence=9)
    home.put("s.json", "B", sequence=9)
    step("two-level-first", home.host())

    home = scenario("two-level-filtered-out")
    home.put("Co/Game/s.json", "A", sequence=9, product="Other")
    home.put("Co/Game/deep/s.json", "B", sequence=1)
    step("two-level-filtered-out", home.host())

    home = scenario("newest")
    home.put("Co/Game/s.json", "A", sequence=1)
    home.put("Co/Other/s.json", "B", sequence=2)
    home.put("Zed/Game/s.json", "A", sequence=1)
    step("newest", home.host())

    home = scenario("tie-directories")
    home.put("Co2/Game/s.json", "B", sequence=5)
    home.put("Co1/Game/s.json", "A", sequence=5)
    home.put("co0/game/s.json", "B", sequence=4)
    step("tie-directories", home.host())

    home = scenario("tie-patterns")
    home.put("Co/Game/s-1.json", "B", sequence=5)
    home.put("Co/Game/s.json", "A", sequence=5)
    step("tie-patterns", home.host())

    home = scenario("tie-deep")
    home.put("a/b/c/s.json", "A", sequence=5)
    home.put("a/s.json", "B", sequence=5)
    home.put("z/y/x/w/s.json", "B", sequence=5)
    step("tie-deep", home.host())

    home = scenario("suffix")
    home.put("Co/Game/s-1234.json", "A", sequence=1)
    home.put("Co/Game/s-5678.json", "B", sequence=2)
    home.put("Co/Game/s-.json", "B", sequence=1)
    home.put("Co/Game/xs.json", "B", sequence=9)
    home.put("Co/Game/s.json.bak", "B", sequence=9)
    home.put("Co/Game/s-1.json.tmp", "B", sequence=9)
    home.put("Co/Game/s1234.json", "B", sequence=9)
    step("suffix-newest", home.host())
    step("suffix-instance-by-name", home.host("--session-instance", "1234"))
    step("suffix-instance-missing", home.host("--session-instance", "9999", "--session-role", "gm"))

    home = scenario("instance-field")
    home.put("Co/Game/s-x.json", "A", sequence=1, instanceId="alpha")
    home.put("Co/Game/s-y.json", "B", sequence=2, instanceId="beta")
    home.put("Co/Game/s-alpha.json", "B", sequence=3, instanceId=5)
    step("instance-field", home.host("--session-instance", "alpha"))
    step("instance-number", home.host("--session-instance", "5"))
    step("instance-empty-means-none", home.host("--session-instance", ""))

    home = scenario("product")
    home.put("Co/A/s.json", "B", sequence=9, product="Other")
    home.put("Co/B/s.json", "B", sequence=9, product=DROP)
    home.put("Co/C/s.json", "B", sequence=9, product="paritygame")
    home.put("Co/D/s.json", "A", sequence=1)
    home.put("Co/E/s.json", "B", sequence=2, product=5)
    home.put("Co/F/s.json", "B", sequence=3, product=None)
    step("product-filter", home.host())
    step("product-number", home.host("--session-product", "5"))
    step("product-none-text", home.host("--session-product", "None"))
    step("product-empty-means-any", home.host("--session-product", ""))
    step("product-missing", home.host("--session-product", "it's \"quoted\""))
    step("product-missing-apostrophe", home.host("--session-product", "it's"))
    step("product-missing-korean", home.host("--session-product", "한글\t제품"))

    home = scenario("role")
    home.put("Co/A/s.json", "B", sequence=9, role="player")
    home.put("Co/B/s.json", "A", sequence=1, role="gm")
    home.put("Co/C/s.json", "B", sequence=5)
    step("role-filter", home.host("--session-role", "gm"))
    step("role-missing", home.host("--session-role", "nobody"))
    step("all-filters-missing", home.host("--session-role", "r", "--session-instance", "i"))

    home = scenario("nothing")
    step("nothing", home.host())
    step("nothing-no-product", home.host("--session-product", ""))
    step("nothing-other-name", home.host("--session-name", "없는 이름.json"))

    home = scenario("no-local-low")
    (home.local_low).rmdir()
    step("no-local-low", home.host())

    home = scenario("invalid-candidates")
    home.put("Co/A/s.json", None, sequence=9, raw=b"{")
    home.put("Co/B/s.json", None, sequence=9, raw=b"[]")
    home.put("Co/C/s.json", None, sequence=9, raw=b"")
    home.put("Co/D/s.json", None, sequence=9, raw=json.dumps({"product": "ParityGame"}).encode("utf-16"))
    home.put("Co/E/s.json", None, sequence=9, raw=b'{"product":"ParityGame","x":"\xff"}')
    (home.local_low / "Co" / "F" / "s.json").mkdir(parents=True)
    home.put("Co/G/s.json", "A", sequence=1, raw=b"\xef\xbb\xbf" + json.dumps({"product": "ParityGame", "token": "bom", "endpoint": f"http://127.0.0.1:{a.port}/"}).encode())
    step("invalid-candidates", home.host())

    home = scenario("selected-but-broken")
    home.put("Co/A/s.json", None)
    process = home.host()
    step("selected-no-endpoint", process)
    home.put("Co/A/s.json", "A", endpoint="http://192.168.0.5:1/")
    step("selected-not-loopback", process)
    home.put("Co/A/s.json", "A", token=DROP)
    step("selected-no-token", process)
    home.put("Co/A/s.json", "A")
    step("selected-fixed", process)

    home = scenario("name-case")
    home.put("Co/Game/S.JSON", "A")
    step("name-case", home.host())
    step("name-case-option", home.host("--session-name", "S.Json"))

    home = scenario("name-forms")
    home.put("Co/Game/s.json", "A", sequence=1)
    home.put("Co/Game/st.json", "B", sequence=2)
    home.put("Co/Game/t.json", "B", sequence=3)
    home.put("Co/Game/session", "A", sequence=1)
    home.put("Co/Game/session-9", "B", sequence=2)
    home.put("Co/Game/a.b.json", "A", sequence=1)
    home.put("Co/Game/a.b-7.json", "B", sequence=2)
    home.put("Co/Game/a-7.b.json", "A", sequence=9)
    home.put("Co/Game/[x].json", "A", sequence=1)
    home.put("Co/Game/x.json", "B", sequence=1)
    home.put("Co/Game/.hidden", "A", sequence=1)
    home.put("Co/Game/.hidden-2", "B", sequence=2)
    for label, name in (
        ("star", "s*.json"),
        ("question", "s?.json"),
        ("class", "[st].json"),
        ("negated-class", "[!s].json"),
        ("range", "[r-t].json"),
        ("literal-bracket-name", "[x].json"),
        ("unclosed-bracket", "[x.json"),
        ("directory-part", "ignored/dir/s.json"),
        ("backslash-part", "ignored\\s.json"),
        ("no-suffix", "session"),
        ("two-dots", "a.b.json"),
        ("dot-file", ".hidden"),
        ("upper", "SESSION"),
        ("everything", "*"),
        ("trailing-separator", "s.json/"),
    ):
        step(f"name-{label}", home.host("--session-name", name))

    home = scenario("env")
    home.put("Co/Game/env-1.json", "A", role="gm", product="EnvGame")
    process = run.host(
        ["--tools-file", home.tools],
        cwd=home.root,
        USERPROFILE=str(home.root),
        GAME_RUNTIME_MCP_SESSION_NAME="env.json",
        GAME_RUNTIME_MCP_SESSION_PRODUCT="EnvGame",
        GAME_RUNTIME_MCP_SESSION_INSTANCE="1",
        GAME_RUNTIME_MCP_SESSION_ROLE="gm",
    )
    step("env", process)
    process = run.host(
        ["--tools-file", home.tools, "--session-role", "other"],
        cwd=home.root,
        USERPROFILE=str(home.root),
        GAME_RUNTIME_MCP_SESSION_NAME="env.json",
        GAME_RUNTIME_MCP_SESSION_PRODUCT="EnvGame",
        GAME_RUNTIME_MCP_SESSION_ROLE="gm",
    )
    step("env-overridden", process)

    home = scenario("defaults")
    home.put("Co/Game/llm-conversation-lab-runtime-mcp.json", "A", product="LLMConversationLab")
    step("defaults", run.host(["--tools-file", home.tools], cwd=home.root, USERPROFILE=str(home.root)))

    home = scenario("profile-forms")
    home.put("Co/Game/s.json", "A")
    root = str(home.root)
    step("profile-trailing-separator", home.host(userprofile=root + "\\"))
    step("profile-forward-slashes", home.host(userprofile=root.replace("\\", "/")))
    step("profile-doubled-separators", home.host(userprofile=root.replace("\\", "\\\\")))
    step("profile-dot-segments", home.host(userprofile=root + "\\.\\"))
    step("profile-missing-forward", home.host("--session-name", "none.json", userprofile=root.replace("\\", "/") + "/"))
    step("profile-missing-relative", home.host("--session-name", "none.json", userprofile="no/such/./home"))
    step("profile-missing-drive-relative", home.host("--session-name", "none.json", userprofile="Q:no-home"))
    step("profile-missing-unc", home.host("--session-name", "none.json", userprofile="\\\\127.0.0.1\\no-share-here\\x"))

    home = scenario("junction")
    home.put("Real/Game/s.json", "A", sequence=1)
    _junction(home.local_low / "Alias", home.local_low / "Real")
    outside = home.root / "outside" / "Deep"
    outside.mkdir(parents=True)
    step("junction-same-file", home.host())
    write_json(outside / "j.json", {"product": "ParityGame", "token": "outside", "endpoint": f"http://127.0.0.1:{b.port}/"}, 3)
    _junction(home.local_low / "Real" / "Link", home.root / "outside")
    step("junction-into-outside", home.host("--session-name", "j.json"))
    # 지울 때 정션 안쪽 원본까지 따라가지 않게 연결부터 끊는다.
    run.close_hosts()
    os.rmdir(home.local_low / "Alias")
    os.rmdir(home.local_low / "Real" / "Link")

    # 기억 ----------------------------------------------------------------------------------
    home = scenario("remember")
    first = home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("remember-first", process)
    home.put("Co/Other/s.json", "B", sequence=5)
    step("remember-ignores-newer", process)
    set_mtime(first, 2)
    step("remember-rewritten-picks-newer", process)
    step("remember-second-choice-kept", process)

    home = scenario("remember-deleted")
    first = home.put("Co/Game/s.json", "A", sequence=5)
    home.put("Co/Other/s.json", "B", sequence=1)
    process = home.host()
    step("remember-deleted-first", process)
    first.unlink()
    step("remember-deleted-falls-back", process)
    step("remember-deleted-kept", process)

    home = scenario("remember-endpoint-change")
    first = home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("endpoint-change-first", process)
    home.put("Co/Game/s.json", "B", sequence=2)
    step("endpoint-change-second", process)

    # 재전송 ---------------------------------------------------------------------------------
    home = scenario("refused-same")
    home.put("Co/Game/s.json", "A", sequence=5)
    home.put("Co/Other/s.json", "B", sequence=1)
    process = home.host()
    step("refused-same-first", process)
    a.pause()
    step("refused-same-no-resend", process)
    step("refused-same-again", process)
    a.resume()
    step("refused-same-recovered", process)

    home = scenario("refused-other")
    home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("refused-other-first", process)
    a.pause()
    home.put("Co/Other/s.json", "B", sequence=5)
    step("refused-other-resent", process)
    a.resume()
    step("refused-other-kept", process)

    home = scenario("refused-first-call")
    home.put("Co/Game/s.json", "A", sequence=5)
    home.put("Co/Other/s.json", "B", sequence=1)
    a.pause()
    process = home.host()
    step("refused-first-call", process)
    a.resume()
    step("refused-first-call-recovered", process)

    home = scenario("unauthorized")
    home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("unauthorized-first", process)
    a.reply = http_reply("", status="401 Unauthorized")
    step("unauthorized-same-no-resend", process)
    home.put("Co/Other/s.json", "B", sequence=5)
    a.reply = ok_reply(who="A")
    step("unauthorized-picks-newer", process)
    b.reply = http_reply("", status="401 Unauthorized")
    home.put("Co/Game/s.json", "A", sequence=9)
    step("unauthorized-resent-to-a", process)
    a.reply = http_reply("", status="401 Unauthorized")
    home.put("Co/Other/s.json", "B", sequence=12)
    step("unauthorized-both", process)
    step("unauthorized-first-call-no-resend", process)

    home = scenario("server-error")
    home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("server-error-first", process)
    home.put("Co/Other/s.json", "B", sequence=5)
    a.reply = http_reply("", status="500 Internal Server Error")
    step("server-error-no-resend", process)
    step("server-error-then-rediscovers", process)

    home = scenario("bad-body")
    home.put("Co/Game/s.json", "A", sequence=1)
    process = home.host()
    step("bad-body-first", process)
    home.put("Co/Other/s.json", "B", sequence=5)
    a.reply = http_reply("[1]")
    step("bad-body-list", process)
    step("bad-body-memory-kept", process)
    a.reply = http_reply("{")
    step("bad-body-invalid-json-forgets", process)
    step("bad-body-after-forget", process)

    home = scenario("validation-before-discovery")
    process = home.host()
    step("unknown-tool-no-discovery", process, call("missing", {}))
    step("invalid-arguments-no-discovery", process, call("echo", [1]))
    run.close_hosts()


def group_random_trees(run: Runner) -> None:
    """정해 둔 씨앗으로 폴더 나무를 만들어, 어느 Descriptor가 골라지는지 대조한다."""

    run.reset_runtimes()
    directory_names = ["Co", "co2", "Game", "data", "한글", "a b", "Z", "_x", "9", "Ä", "é", "B", "b1", "A.b"]
    file_names = [
        "s.json", "S.json", "s-1.json", "s-2.json", "s-.json", "s-한.json", "s-A.JSON",
        "xs.json", "s.json.bak", "s.txt", "t.json", "s-1.json.tmp", "s",
    ]
    for seed in range(60):
        rng = random.Random(seed)
        run.close_hosts()
        home = Home(run, "tree")
        directories = [""]
        for _ in range(rng.randrange(1, 14)):
            parent = rng.choice(directories)
            if parent.count("/") >= 4:
                continue
            name = rng.choice(directory_names)
            path = f"{parent}/{name}" if parent else name
            if path.lower() not in {item.lower() for item in directories}:
                directories.append(path)
        used: set[str] = set()
        for _ in range(rng.randrange(0, 12)):
            parent = rng.choice(directories)
            name = rng.choice(file_names)
            relative = f"{parent}/{name}" if parent else name
            if relative.lower() in used or relative.lower() in {item.lower() for item in directories}:
                continue
            used.add(relative.lower())
            kind = rng.randrange(10)
            sequence = rng.randrange(1, 5)
            if kind == 0:
                home.put(relative, None, sequence=sequence, raw=b"{broken")
            elif kind == 1:
                home.put(relative, "A", sequence=sequence, product="Other")
            elif kind == 2:
                home.put(relative, "A", sequence=sequence, role="gm", instanceId="1")
            else:
                home.put(relative, "A", sequence=sequence)
        for directory in directories:
            if directory:
                (home.local_low / directory).mkdir(parents=True, exist_ok=True)
        options = rng.choice([[], [], ["--session-instance", "1"], ["--session-role", "gm"], ["--session-product", ""]])
        run.exchange(f"trees/{seed:02d}", home.host(*options), ECHO)
    run.close_hosts()


# 제한 시간 ------------------------------------------------------------------------------------

def group_slow(run: Runner) -> None:
    """응답이 오지 않을 때 12초 뒤에 내는 답. 세 가지를 동시에 기다린다."""

    run.reset_runtimes()
    stalls = {
        "A": ("no-response", Stall()),
        "B": ("headers-without-body", Stall(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok")),
        "C": ("partial-header-line", Stall(b"HTTP/1.1 200 OK\r\nContent-Le")),
    }
    hosts = {}
    for name, (label, reply) in stalls.items():
        runtime = run.runtimes[name]
        runtime.reply = reply
        work = run.fresh_dir(f"slow-{name}")
        session = write_json(work / "session.json", session_for(runtime), 1)
        tools = write_json(work / "tools.json", OPEN_MANIFEST)
        hosts[name] = run.host(["--session-file", session, "--tools-file", tools])
    results: dict[str, list[bytes]] = {}

    def wait(name: str) -> None:
        results[name] = hosts[name].exchange(ECHO, timeout=40)

    threads = [threading.Thread(target=wait, args=(name,)) for name in stalls]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    for name, (label, _) in stalls.items():
        run.record(f"slow/{label}", {"stdout": results[name], "requests": len(run.runtimes[name].requests)})
    run.close_hosts()
    run.reset_runtimes()


GROUPS = [group_endpoints, group_replies, group_discovery, group_random_trees]
SLOW_GROUPS = [group_slow]
