"""testdata/python312_calls.jsonl을 만든다. 기준 판인 Python 3.12로 실행한다.

    python rust/tools/make_call_vectors.py [--scale N]

`--scale`은 무작위 입력의 수를 N배로 늘린다. 저장소에 두는 표는 기본값(1)으로 만든 것이다.

Python Host의 `RuntimeClient`를 실제 `urllib`·`http.client`로 돌리되 소켓만 가짜로 바꿔,
Descriptor 하나와 응답 하나에서 (어디로 연결했는가, 무엇을 보냈는가, 결과나 오류가 무엇인가)를 적는다.
Rust 단위 테스트(`runtime::tests::calls_like_the_python_host`)가 같은 입력으로 같은 값이 나오는지 견준다.

한 줄이 JSON 한 건이다.

- session: Descriptor 내용
- command, payload: 보낼 명령
- reply: 가짜 소켓이 돌려줄 바이트(한 바이트를 한 글자로 적는다). `[[글자, 반복 수], ...]` 꼴이면 이어 붙인다.
- python.kind: ok | rejected(실행 전 거절) | bridge(Tool 결과로 돌려주는 오류) | other(그 밖의 예외)
- python.text: 결과를 `json.dumps(..., ensure_ascii=False)`한 글자 또는 `str(예외)`
- python.target: 연결한 주소. 연결하지 않았으면 null
- python.sends: 보낸 바이트 덩어리들. 기본 User-Agent 값은 `{UA}`로 바꿔 적는다.
- limit: 이 건에서만 쓰는 응답 상한(바이트). 없으면 기본값(`MAX_RESPONSE_BYTES`)이다.
"""

import http.client
import io
import ipaddress
import json
import os
import random
import sys
import types
import urllib.error
import urllib.parse
from pathlib import Path

if sys.version_info[:2] != (3, 12) or os.name != "nt":
    raise SystemExit("run with Python 3.12 on Windows (the reference version)")

TOOLS = Path(__file__).resolve().parent
REPO = TOOLS.parent.parent
sys.path.insert(0, str(REPO / "src"))
sys.path.insert(0, str(TOOLS))

import game_runtime_mcp_host as host  # noqa: E402
import make_test_vectors  # noqa: E402

OUTPUT = TOOLS.parent / "testdata" / "python312_calls.jsonl"
DEFAULT_AGENT = b"User-Agent: Python-urllib/3.12\r\n"
AGENT_MARK = b"User-Agent: {UA}\r\n"
DEFAULT_LIMIT = host.MAX_RESPONSE_BYTES

CURRENT = {}


class FakeSocket:
    def sendall(self, data):
        CURRENT["sends"].append(bytes(data))

    def makefile(self, *_args, **_kwargs):
        # 실제 소켓 파일과 같은 종류로 읽어야 큰 길이를 읽을 때의 동작이 같다.
        return io.BufferedReader(io.BytesIO(CURRENT["reply"]))

    def close(self):
        pass


def fake_connect(self):
    CURRENT["target"] = (self.host, self.port)
    self.sock = FakeSocket()


http.client.HTTPConnection.connect = fake_connect


def fake_secure(sock, pin):
    """TLS는 맺지 않고 넘어온 지문만 적는다. 요청 바이트는 http와 같은 길로 나간다."""

    CURRENT["pin"] = pin.lower()
    return sock


host._secure_socket = fake_secure


class FakeFile:
    def stat(self):
        return types.SimpleNamespace(st_mtime_ns=1)

    def __str__(self):
        return "session.json"


def expand(reply):
    if isinstance(reply, list):
        return b"".join(part.encode("latin-1") * count for part, count in reply)
    return reply.encode("latin-1")


def shown(target):
    """연결한 주소를 Rust의 `SocketAddr`와 같은 표기로 적는다. Host는 숫자 loopback 주소에만 연결한다."""

    name, port = target
    address = ipaddress.ip_address(name)
    return f"{address}:{port}" if address.version == 4 else f"[{address}]:{port}"


def run(session, command, payload, reply, limit=None):
    CURRENT.clear()
    CURRENT.update(sends=[], target=None, reply=expand(reply))
    host.load_json = lambda _path: session
    host.MAX_RESPONSE_BYTES = DEFAULT_LIMIT if limit is None else limit
    record = {"kind": None, "text": "", "target": None, "sends": []}
    try:
        client = host.RuntimeClient(FakeFile())
        result = client.call(command, payload)
        record["kind"] = "ok"
        record["text"] = json.dumps(result, ensure_ascii=False)
    except Exception as exc:  # noqa: BLE001 - 어떤 예외든 그대로 적는다.
        if host._rejected_before_execution(exc):
            record["kind"] = "rejected"
        elif isinstance(exc, (OSError, urllib.error.URLError, ValueError)):
            record["kind"] = "bridge"
        else:
            record["kind"] = "other"
        record["text"] = str(exc)
        if isinstance(exc, urllib.error.HTTPError):
            exc.close()
    finally:
        host.MAX_RESPONSE_BYTES = DEFAULT_LIMIT
    if CURRENT["target"] is not None:
        record["target"] = shown(CURRENT["target"])
        sends = list(CURRENT["sends"])
        if sends and str(session.get("tokenHeader", "X-Game-Runtime-Token")).capitalize() != "User-agent":
            assert sends[0].count(DEFAULT_AGENT) >= 1, sends[0]
            sends[0] = sends[0].replace(DEFAULT_AGENT, AGENT_MARK, 1)
        record["sends"] = [data.decode("latin-1") for data in sends]
    if "pin" in CURRENT:
        # TLS를 맺으려 한 건에만 적는다.
        record["pin"] = CURRENT["pin"]
    return record


def response(body, status="200 OK", headers=None, length=True):
    head = [f"HTTP/1.1 {status}", "Content-Type: application/json"]
    if length:
        head.append(f"Content-Length: {len(body)}")
    head.extend(headers or [])
    return ("\r\n".join(head) + "\r\n\r\n").encode("latin-1") + body


def text(data):
    return data.decode("latin-1")


OK_BODY = b'{"ok":true}'
OK_REPLY = text(response(OK_BODY))
BASE = {"endpoint": "http://127.0.0.1:8123", "token": "secret"}

ENDPOINTS = [
    "http://127.0.0.1:8123", "http://127.0.0.1:8123/", "http://127.0.0.1:8123///", "http://127.0.0.1", "http://127.0.0.1:80",
    "http://127.0.0.1:", "http://[::1]:8123", "http://[0:0:0:0:0:0:0:1]:9", "http://[::0001]:65535/base",
    "http://127.1.2.3:1/a/b", "HTTP://127.0.0.1:8123", "hTtP://127.0.0.1:8123/x", "http://127.0.0.1:8123/base?x=1",
    "http://127.0.0.1:8123/base#frag", "http://127.0.0.1:8123?q", "http://127.0.0.1:8123#f", "http://127.0.0.1:8123#",
    "http://user@127.0.0.1:8123", "http://u:p@127.0.0.1:8123/", "http://@127.0.0.1:8123/", "http://127.0.0.1:99999",
    "http://127.0.0.1:65535", "http://127.0.0.1:65536", "http://127.0.0.1:0", "http://127.0.0.1:00080",
    "http://127.0.0.1:+80", "http://127.0.0.1:-80", "http://127.0.0.1:8_0", "http://127.0.0.1: 80", "http://127.0.0.1:80 ",
    "http://127.0.0.1:\u0661\u0662", "http://127.0.0.1:abc", "http://127.0.0.1:80:90", "http://127.0.0.1:8123:",
    "https://127.0.0.1:8123", "ftp://127.0.0.1/x", "file://127.0.0.1/C:/x", "data://127.0.0.1/x", "HTTPS://127.0.0.1",
    "x-custom://127.0.0.1/", "unknown://127.0.0.1/", "default://127.0.0.1/", "ht tp://127.0.0.1/", "//127.0.0.1:8123",
    "127.0.0.1:8123", "http://[::1%25eth0]:80/", "http://[::1%eth0]:80", "http://a%40b@127.0.0.1/",
    "http://127.0.0.1:8123/caf\u00e9", "http://127.0.0.1:8123/\uac00", "http://127.0.0.1:8123/a b",
    "http://127.0.0.1:8123/\x7f", "http://127.0.0.1\t:80", "http://127.0.0.1:8123/a\tb", " http://127.0.0.1:8123 ",
    "<http://127.0.0.1:8123>", "URL:http://127.0.0.1", "http://127.0.0.1:8123/%41%zz", "http://127.0.0.1:8123/a;b?c=d&e",
    "http://[::1]", "http://[::1]:", "http://[::1]:x", "http://[::1]x:80", "http://127.0.0.1:8123\\x", "http://127.0.0.1\\x",
    "http://127.0.0.1.:80", "http://127.000.0.1", "http://127.0.0.1:8123/\u00a0", "http://127.0.0.1/\x85x",
    "http://localhost:8123", "http://10.0.0.1:8123", "http://[::ffff:127.0.0.1]:80", "", "http://", "http:///rpc",
]

RPC_PATHS = ["/rpc", "rpc", "//rpc", "", "/", "/a/b?x=1#y", "/caf\u00e9", "/a b", "/%41", "/\x00", "?q", "#f", 5, None, True,
             1.5, [1], {"a": 1}, "/\ud800", "/a\r\nX: y"]

TOKENS = ["", " lead", "trail ", "caf\u00e9", "\uac00", "a\r\nb", "a\n b", "a\r\n\tb", "a\rb", "a\r", "a\n", "a\r\n", "\ud800",
          "\x00", "\x7f\x80\xff", 123, None, True, 1e100, [1, 2], {"k": "v"}, "x" * 300]

TOKEN_HEADERS = [
    "X-Game-Runtime-Token", "x-token", "X Token", " X", "X ", "X:Y", ":X", "", "X\r\nY", "X\nY", "X\rY", "X\tY", "\tX",
    "caf\u00e9", "Content-Type", "content-type", "CONTENT-LENGTH", "Content-Length", "Transfer-Encoding", "transfer-encoding",
    "Host", "host", "User-Agent", "user-agent", "USER-AGENT", "Accept-Encoding", "accept-encoding", "Connection",
    "connection", "\u01c6x", "\u00dfa", "\u0149a", "\ufb01x", "x-y-z", "x1y", "x_y", "o'neil", "xY-zW", "X-\u00e9", "\u0130",
    "i\u0307", "\u03c3\u03c2", "\u1e9e", "a\u0345b", 7, None, True, "\ud800", "x" * 200,
]

COMMANDS = ["runtime.status", "", "caf\u00e9", "\U0001f600", "\ud800", "a\"b\\c\n", "\x7f\u2028\u2029", "x" * 100]

PAYLOADS = [
    {}, {"a": 1}, {"a": {"b": [1, 2.5, None, True, False, "x"]}}, {"\uac00": "\U0001f600"}, {"f": [1e22, 1e-7, 0.1, -0.0, 1e16, 123456789012345680.0]},
    {"n": float("nan"), "i": float("inf"), "m": float("-inf")}, {"big": 10 ** 40, "neg": -(10 ** 40)}, {"s": "\ud800"},
    {"\ud800": 1}, {"e": "\x00\x1f\x7f\"\\/\b\f\n\r\t"}, {"": ""}, {"a": [], "b": {}}, {"u": "\u2028\u2029\xff"},
]


def reply_bodies():
    big = b"1" * 4301
    return [
        response(b'{"ok":false,"error":"x"}'), response('{"ok":true,"name":"\uac00\U0001f600"}'.encode()),
        response(b"\xef\xbb\xbf" + OK_BODY), response(b'{"ok":"\xff"}'), response(b'{"ok":"\xed\xa0\x80"}'),
        response(b'{"ok":"\\ud800"}'), response(b""), response(b"[1,2]"), response(b"3"), response(b'"x"'),
        response(b"null"), response(b"true"), response(b'{"a":NaN,"b":Infinity,"c":-Infinity}'),
        response(b'{"ok":true} x'), response(b'{"ok":true}\n'), response(b' \t\r\n{"ok":true} '), response(b'{"n":' + big + b"}"),
        response(b'{"n":' + big[:-1] + b"}"), response(b'{"f":[1e999,-1e999,1E5,1.0,0.1,1e22,1e16,5e-324,123456789012345678901234567890]}'),
        response(b'{"a":1,"a":2}'), response(b'{"a":{"b":{"c":[[[]]]}}}'), response(b"{'a':1}"), response(b'{"a":01}'),
        response(b'{"a":1,}'), response(b'{"a":"\\x"}'), response(b'{"a":"\t"}'), response(b'{"a":"\x7f"}'), response(b"{"),
        response(OK_BODY, length=False), response(OK_BODY, headers=["Content-Length: 99"], length=False),
        response(OK_BODY, headers=["Content-Length: 5"], length=False), response(OK_BODY, headers=["Content-Length: 0"], length=False),
        response(OK_BODY, headers=["Content-Length: abc"], length=False), response(OK_BODY, headers=["Content-Length: -5"], length=False),
        response(OK_BODY, headers=["Content-Length: +11"], length=False), response(OK_BODY, headers=["Content-Length: 1_1"], length=False),
        response(OK_BODY, headers=["Content-Length:  11 "], length=False), response(OK_BODY, headers=["Content-Length:"], length=False),
        response(OK_BODY, headers=["Content-Length: 5", "Content-Length: 11"], length=False),
        response(OK_BODY, headers=["content-length: 11"], length=False), response(OK_BODY, headers=["CONTENT-LENGTH:11"], length=False),
        response(OK_BODY, headers=["Content-Length : 5"], length=False), response(OK_BODY, headers=["Content-Length: 1e1"], length=False),
        response(OK_BODY, headers=["Content-Length: 0x0b"], length=False), response(OK_BODY, headers=["Content-Length: 5000"], length=False),
        response(OK_BODY, headers=["Content-Length: \xb2"], length=False), response(OK_BODY, headers=["Content-Length: 1\xa01"], length=False),
        response(OK_BODY, headers=["Content-Length: 11", " 22"], length=False), response(OK_BODY, headers=["X: a", "\tb", "Content-Length: 11"], length=False),
        response(OK_BODY, headers=["From x", "Content-Length: 5"], length=False), response(OK_BODY, headers=["X: 1", "From x", "Content-Length: 5"], length=False),
        response(OK_BODY, headers=[": x", "Content-Length: 5"], length=False), response(OK_BODY, headers=["no colon here", "Content-Length: 5"], length=False),
        response(OK_BODY, headers=["X-\xe9: 1", "Content-Length: 5"], length=False), response(OK_BODY, headers=["Content-Length: 5\rX: y"], length=False),
        response(OK_BODY, headers=["X: a\rContent-Length: 5"], length=False), response(OK_BODY, headers=["Content-Length: 5", "X: \x0b\x0c"], length=False),
        response(OK_BODY).replace(b"\r\n", b"\n"), response(OK_BODY).replace(b"\r\n", b"\r"),
        # 응답 상한보다 큰 길이: 본문을 읽기 전에 거절한다. 2xx가 아니면 본문을 읽지 않으므로 상태 오류가 먼저다.
        response(OK_BODY, headers=[f"Content-Length: {2 ** 62}"], length=False),
        response(OK_BODY, headers=[f"Content-Length: {2 ** 63 - 34}"], length=False),
        response(OK_BODY, headers=[f"Content-Length: {2 ** 63 - 33}"], length=False),
        response(OK_BODY, headers=[f"Content-Length: {2 ** 63 - 1}"], length=False),
        response(OK_BODY, headers=[f"Content-Length: {2 ** 63}"], length=False),
        response(OK_BODY, headers=["Content-Length: 99999999999999999999"], length=False),
        response(OK_BODY, "404 Not Found", headers=[f"Content-Length: {2 ** 62}"], length=False),
        response(OK_BODY).replace(b"\r\n\r\n", b"\n\r\n"), response(OK_BODY).replace(b"\r\n\r\n", b"\r\n\n"),
    ]


def chunked(parts, headers=None, status="200 OK"):
    head = [f"HTTP/1.1 {status}"] + (headers or ["Transfer-Encoding: chunked"])
    return ("\r\n".join(head) + "\r\n\r\n").encode("latin-1") + b"".join(parts)


def reply_chunked():
    return [
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"5\r\n", OK_BODY[:5], b"\r\n6\r\n", OK_BODY[5:], b"\r\n0\r\n\r\n"]),
        chunked([b"B;ext=1\r\n", OK_BODY, b"\r\n0\r\nTrailer: x\r\n\r\n"]), chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0"]), chunked([b"b\r\n", OK_BODY, b"\r\n"]), chunked([b"b\r\n", OK_BODY]),
        chunked([b"b\r\n", OK_BODY[:5]]), chunked([b"zz\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"\r\n", OK_BODY]),
        chunked([]), chunked([b"0\r\n\r\n"]), chunked([b"-1\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"-2\r\n", OK_BODY]),
        chunked([b" b\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"0xb\r\n", OK_BODY, b"\r\n0\r\n\r\n"]),
        chunked([b"0_b\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"+b\r\n", OK_BODY, b"\r\n0\r\n\r\n"]),
        chunked([b"b \r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"b\n", OK_BODY, b"\n0\n\n"]), chunked([b"b\r\n", OK_BODY, b"XX0\r\n\r\n"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n00000\r\n\r\n"]), chunked([b"b\r\n", OK_BODY, b"\r\n-0\r\n\r\n"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding: Chunked"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding: gzip, chunked"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding:  chunked "]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding: chunked", "Content-Length: 3"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Content-Length: 3", "Transfer-Encoding: chunked"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding: identity", "Transfer-Encoding: chunked"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\n\r\n"], ["Transfer-Encoding: chunked"], "404 Not Found"),
        chunked([b"\xb2\r\n", OK_BODY, b"\r\n0\r\n\r\n"]), chunked([b"b;" + b"x" * 70000 + b"\r\n", OK_BODY, b"\r\n0\r\n\r\n"]),
        chunked([b"b\r\n", OK_BODY, b"\r\n0\r\nT: " + b"x" * 70000 + b"\r\n\r\n"]),
        chunked([b"4000000000000000\r\n", OK_BODY]), chunked([b"7fffffffffffffde\r\n", OK_BODY]),
        chunked([b"7fffffffffffffdf\r\n", OK_BODY]), chunked([b"7fffffffffffffff\r\n", OK_BODY]),
        chunked([b"8000000000000000\r\n", OK_BODY]), chunked([b"ffffffffffffffffffff\r\n", OK_BODY]),
        chunked([b"5\r\n", OK_BODY[:5], b"\r\n4000000000000000\r\n", OK_BODY[5:]]),
    ]


def reply_status():
    body = b"Content-Length: 11\r\n\r\n" + OK_BODY
    lines = [
        b"HTTP/1.0 200 OK", b"HTTP/0.9 200 OK", b"HTTP/1.1 200", b"HTTP/1.1 200 ", b"HTTP/1.1  200  OK  ", b"HTTP/2 200 OK",
        b"HTTP/1.12 200 OK", b"HTTP/1. 200 OK", b"HTTP/1 200 OK", b"HTTP/ 200 OK", b"HTTP 200 OK", b"ICY 200 OK", b"http/1.1 200 OK",
        b"HTTP/1.1 abc OK", b"HTTP/1.1 99 X", b"HTTP/1.1 1000 X", b"HTTP/1.1 +200 OK", b"HTTP/1.1 2_0_0 OK", b"HTTP/1.1 200\tOK",
        b"HTTP/1.1\x0b200\x0cOK", b"HTTP/1.1\xa0200\x85OK", b"HTTP/1.1\x1c200\x1fOK", b"HTTP/1.1 \xb2\xb0\xb0 OK", b"HTTP/1.1",
        b"", b" ", b"HTTP/1.1 200 OK and more words", b"HTTP/1.1 0200 OK", b"HTTP/1.1 -200 OK", b"HTTP/1.1 2e2 OK",
        b"HTTP/1.1 200OK", b" HTTP/1.1 200 OK", b"HTTP/1.1 200 \xe9t\xe9", b"HTTP/1.1 100 Continue", b"HTTP/1.1 199 X",
        b"HTTP/1.1 204 No Content", b"HTTP/1.1 299 X", b"HTTP/1.1 300 Multiple", b"HTTP/1.1 304 Not Modified",
        b"HTTP/1.1 400 Bad Request", b"HTTP/1.1 401 Unauthorized", b"HTTP/1.1 401", b"HTTP/1.1 0401 X", b"HTTP/1.1 403 Forbidden",
        b"HTTP/1.1 404 Not Found", b"HTTP/1.1 500   Internal   Error  ", b"HTTP/1.1 500", b"HTTP/1.1 999 \x00",
    ]
    replies = [line + b"\r\n" + body for line in lines]
    replies += [
        b"", b"\r\n", b"\n", b"HTTP/1.1 200 OK", b"HTTP/1.1 200 OK\r\n", b"HTTP/1.1 200 OK\r\nContent-Length: 11",
        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n", b"HTTP/1.1 200 OK\n\n" + OK_BODY, b"HTTP/1.1 200 OK\r\r" + OK_BODY,
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n" + body, b"HTTP/1.1 100 Continue\r\nX: y\r\n\r\nHTTP/1.1 100 C\r\n\r\nHTTP/1.1 200 OK\r\n" + body,
        b"HTTP/1.1 100 Continue\r\n\r\n", b"HTTP/1.1 100 Continue\r\n", b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 401 No\r\n\r\n",
        b"HTTP/1.1 101 Switching\r\n" + body, b"HTTP/1.1 204 No Content\r\n" + body, b"HTTP/1.1 200 OK\r\n\r\n",
    ]
    return replies


def reply_long():
    return [
        [["HTTP/1.1 200 ", 1], ["x", 65523], ["\r\n\r\n", 1]], [["HTTP/1.1 200 ", 1], ["x", 65522], ["\r\n\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 ", 1], ["x", 70000], ["\r\n\r\n", 1]], [["x", 70000]],
        [["HTTP/1.1 200 OK\r\nX: ", 1], ["a", 65531], ["\r\n\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 OK\r\nX: ", 1], ["a", 65532], ["\r\n\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 OK\r\n", 1], ["X: y\r\n", 99], ["\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 OK\r\n", 1], ["X: y\r\n", 100], ["\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 OK\r\n", 1], ["X: y\r\n", 101], ["\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 100 Continue\r\n", 1], ["X: y\r\n", 101], ["\r\nHTTP/1.1 200 OK\r\n\r\n" + text(OK_BODY), 1]],
        [["HTTP/1.1 200 OK\r\nContent-Length: 20000\r\n\r\n[", 1], ["1234,", 3999], ["1234]", 1]],
        [["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n", 1], ["5\r\n[1, 2\r\n1\r\n]\r\n1\r\n \r\n", 1], ["1\r\n \r\n", 500], ["0\r\n\r\n", 1]],
    ]


LOCATIONS = [
    "http://127.0.0.1:9/x", "/relative", "relative", "", "//other/x", "https://example.invalid/", "ftp://127.0.0.1/",
    "javascript:alert(1)", "file:///C:/x", "data:text/plain,x", "HTTP://X/", "x y", "caf\xe9", "http://[::1/", "http://[v1.x]/",
    "?q", "#f", "http://a b/", "http:", ":", "://x", "1http://x", "mailto:x", "ht-tp+x.1://x", "http://x\\y", "\tjavascript:x",
    " http://x", "java\tscript:x", "http://\uff0f/".encode("utf-8").decode("latin-1"), "%zz", "a;b?c#d", "/a/../b", ";x", "http://[::1]:x/",
]


def reply_redirects(rng, scale):
    replies = []
    for location in LOCATIONS:
        for status in ("302 Found", rng.choice(["301 Moved", "303 See Other", "307 Temporary", "308 Permanent"])):
            replies.append(response(b"", status, [f"Location: {location}"]))
    replies += [
        response(b"", "302 Found"), response(b"", "302 Found", ["URI: /x"]), response(b"", "302 Found", ["uri: javascript:x"]),
        response(b"", "302 Found", ["URI: /u", "Location: javascript:l"]), response(b"", "302 Found", ["Location: /a", "Location: javascript:b"]),
        response(b"", "302", ["Location: javascript:x"]), response(b"", "302   spaced  out ", ["Location: javascript:x"]),
        response(b"", "300 Multiple", ["Location: /x"]), response(b"", "305 Use Proxy", ["Location: /x"]),
        response(b"", "306 Unused", ["Location: /x"]), response(b"", "302 Found", ["Location:"]), response(b"", "302 Found", ["Location:   "]),
        response(b"", "302 Found", ["Location: /a", " b"]), response(b"", "302 Found", ["LOCATION: javascript:x"]),
    ]
    urls = [url for url in make_test_vectors.url_inputs(random.Random(7), scale) if all(ord(c) <= 0xFF and c not in "\r\n" for c in url)]
    for url in rng.sample(urls, min(len(urls), 220 * scale)):
        replies.append(response(b"", rng.choice(["301 M", "302 Found", "303 S", "307 T", "308 P"]), [f"Location: {url}"]))
    return replies


def mutate(rng, data):
    data = bytearray(data)
    for _ in range(rng.randint(1, 3)):
        choice = rng.random()
        at = rng.randrange(len(data) + 1)
        junk = rng.choice([b"\r", b"\n", b"\r\n", b" ", b"\t", b":", b"0", b"9", b"a", b"-", b"\x00", b"\xff", b"HTTP/1.1", b"chunked",
                           b"Content-Length: 3\r\n", b"Transfer-Encoding: chunked\r\n", b"\r\n\r\n", b"{", b"}", b'"', b"\\", b"5\r\n"])
        if choice < 0.35:
            data[at:at] = junk
        elif choice < 0.6 and data:
            del data[at:at + rng.randint(1, 4)]
        elif choice < 0.8 and data:
            data[min(at, len(data) - 1)] = rng.randrange(256)
        elif choice < 0.9:
            del data[at:]
        else:
            data[at:at] = data[rng.randrange(len(data) + 1):][:rng.randint(1, 30)]
    return bytes(data)


def cases(rng, scale):
    out = []

    def add(session=None, command="runtime.status", payload=None, reply=OK_REPLY, limit=None):
        case = {"session": BASE if session is None else session, "command": command,
                "payload": {} if payload is None else payload, "reply": reply}
        if limit is not None:
            case["limit"] = limit
        out.append(case)

    for endpoint in ENDPOINTS:
        add({**BASE, "endpoint": endpoint})
    for rpc_path in RPC_PATHS:
        add({**BASE, "rpcPath": rpc_path})
        add({**BASE, "endpoint": "http://127.0.0.1:8123/base/", "rpcPath": rpc_path})
    for token in TOKENS:
        add({**BASE, "token": token})
    for token_header in TOKEN_HEADERS:
        add({**BASE, "tokenHeader": token_header})
        add({**BASE, "tokenHeader": token_header, "token": "9"})
    for session in ({}, {"endpoint": "http://127.0.0.1:1"}, {"token": "t"}, {"endpoint": 5, "token": "t"}, {"endpoint": None, "token": "t"},
                    {"endpoint": ["http://127.0.0.1"], "token": "t"}, {"endpoint": "http://127.0.0.1:1", "token": "t", "extra": {"x": 1}},
                    {"endpoint": "http://127.0.0.1:1", "token": "t", "rpcPath": "/r", "tokenHeader": "T", "product": "P", "role": "R"}):
        add(session)
    for command in COMMANDS:
        add(command=command)
    for payload in PAYLOADS:
        add(payload=payload)
        add({**BASE, "tokenHeader": "Transfer-Encoding", "token": "chunked"}, payload=payload)
    for reply in reply_bodies() + reply_chunked() + reply_status() + reply_redirects(rng, scale):
        add(reply=text(reply))
    for reply in reply_long():
        add(reply=reply)

    # 무작위: endpoint 검사를 통과하는 주소들과 통과하지 못하는 주소 조금.
    urls = make_test_vectors.url_inputs(random.Random(11), scale)
    passing, failing = [], []
    for url in urls:
        try:
            parsed = urllib.parse.urlparse(url).hostname
            (passing if parsed is not None and ipaddress.ip_address(parsed).is_loopback else failing).append(url)
        except ValueError:
            failing.append(url)
    for url in passing + rng.sample(failing, min(len(failing), 40 * scale)):
        add({**BASE, "endpoint": url, "rpcPath": rng.choice(RPC_PATHS[:9])})

    # 무작위: 헤더 이름과 값.
    pieces = ["x", "X", "-", "_", "1", " ", "\t", ":", "\r", "\n", "\r\n", "\r\n ", "\xe9", "\u01c6", "\u00df", "\ufb01", "\u0130", "'",
              "a", "B", "content", "length", "host", "\u03a3", "\u03c3", "\u0345", "\x00", "\x7f", "\x80", "\xff", "\u0100"]
    for _ in range(160 * scale):
        name = "".join(rng.choice(pieces) for _ in range(rng.randint(1, 5)))
        value = "".join(rng.choice(pieces) for _ in range(rng.randint(0, 5)))
        add({**BASE, "tokenHeader": name, "token": value})

    # 무작위: 정상 응답을 조금씩 망가뜨린 것.
    seeds = [response(OK_BODY), chunked([b"5\r\n", OK_BODY[:5], b"\r\n6\r\n", OK_BODY[5:], b"\r\n0\r\n\r\n"]),
             response(b"", "302 Found", ["Location: /x"]), response(b'{"ok":false,"n":[1,2.5e3,"\\u00e9"]}', "200 OK", ["X-A: b", " c"]),
             response(b"denied", "401 Unauthorized"), b"HTTP/1.1 100 Continue\r\n\r\n" + response(OK_BODY)]
    for _ in range(420 * scale):
        add(reply=text(mutate(rng, rng.choice(seeds))))

    # 응답 상한: 짧은 응답마다 상한을 0부터 응답 길이 + 1까지 하나씩 옮겨, 상한이 응답의 어느 자리
    # (상태 줄, 헤더, 본문, 조각 크기 줄, 조각 데이터, 조각 끝, trailer, 100 Continue)에 걸려도 같은지 본다.
    swept = [
        response(OK_BODY), response(OK_BODY, length=False),
        chunked([b"5\r\n", OK_BODY[:5], b"\r\n6\r\n", OK_BODY[5:], b"\r\n0\r\nT: x\r\n\r\n"]),
        chunked([b"-1\r\n", OK_BODY, b"\r\n0\r\n\r\n"]),
        b"HTTP/1.1 100 Continue\r\nX: y\r\n\r\n" + response(OK_BODY),
        response(b"denied", "401 Unauthorized"), response(b"", "302 Found", ["Location: /x"]),
    ]
    for reply in swept:
        for limit in range(len(reply) + 2):
            add(reply=text(reply), limit=limit)

    # 적어 둔 길이·조각 크기와 상한.
    continues = [["HTTP/1.1 100 Continue\r\n\r\n", 50], [text(response(OK_BODY)), 1]]
    for limit, reply in (
        (200, text(response(OK_BODY, headers=["Content-Length: 201"], length=False))),
        (200, text(response(OK_BODY, headers=["Content-Length: 200"], length=False))),
        (200, text(response(b"x" * 300, headers=["Content-Length: 200"], length=False))),
        (200, text(response(b"x" * 300, headers=["Content-Length: 100"], length=False))),
        (200, text(response(OK_BODY, headers=["Content-Length: 99999999999999999999"], length=False))),
        (200, text(response(OK_BODY, "404 Not Found", headers=[f"Content-Length: {2 ** 62}"], length=False))),
        (300, text(chunked([b"400\r\n", b"x" * 0x400, b"\r\n0\r\n\r\n"]))),
        (300, text(chunked([b"4000000000000000\r\n", OK_BODY]))),
        (300, text(chunked([b"ffffffffffffffffffff\r\n", b"x" * 400]))),
        (300, text(chunked([b"-1\r\n", b"x" * 400]))),
        (1000, continues), (2000, continues),
    ):
        add(reply=reply, limit=limit)

    # 상한과 줄 길이 한도(65536)가 함께 걸리는 자리. 상한 오류가 먼저다.
    long_lines = [
        [["HTTP/1.1 200 ", 1], ["x", 70000], ["\r\n\r\n", 1]],
        [["HTTP/1.1 200 OK\r\nX: ", 1], ["a", 70000], ["\r\n\r\n", 1]],
        [["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb;", 1], ["x", 70000], ["\r\n" + text(OK_BODY) + "\r\n0\r\n\r\n", 1]],
        [["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n" + text(OK_BODY) + "\r\n0\r\nT: ", 1], ["x", 70000], ["\r\n\r\n", 1]],
    ]
    for reply in long_lines:
        before = reply[0][0]
        # 긴 줄을 한 번 읽으면 65537바이트가 나온다. 그 앞까지 읽은 줄들의 길이를 더한 값이 경계다.
        edge = len(before) - len(before.rsplit("\n", 1)[-1]) + 65537
        for limit in (len(before), edge - 1, edge, 80000):
            add(reply=reply, limit=limit)

    # https: 지문이 있는 주소의 여러 꼴, 지문 칸의 모양, http에서는 지문 칸을 보지 않는 것.
    # 앞의 건들이 쓰는 난수 순서가 바뀌지 않도록 맨 끝에 둔다.
    pin = "0123456789abcdefABCDEF" + "5a" * 21
    secure = {"endpoint": "https://127.0.0.1:8123", "token": "secret", "tlsCertificateSha256": pin}
    for endpoint in ("https://127.0.0.1:8123", "https://127.0.0.1", "https://127.0.0.1:", "https://127.0.0.1:443/base/",
                     "HTTPS://[::1]:8123", "https://[::1]", "https://127.0.0.1:99999", "https://127.0.0.1:8_0",
                     "https://127.0.0.1:abc", "https://user@127.0.0.1:8123", "https://[::1%25eth0]:8123",
                     "https://127.0.0.1:%38%30", "https://localhost:8123", "https://10.0.0.1:8123", "https:///rpc",
                     "https://127.0.0.1:8123/caf\u00e9?x=1"):
        add({**secure, "endpoint": endpoint})
    for odd in (None, "", 5, True, 1.5, [pin], {"sha256": pin}, pin[:-1], pin + "0", pin[:-1] + "g", pin[:-1] + "\n",
                " " + pin[1:], pin[:-1] + "\u0661", pin[:-1] + "\uff11", "0x" + pin[2:], pin.upper(), pin.lower(),
                "\ud800" + pin[1:]):
        add({**secure, "tlsCertificateSha256": odd})
    add({"endpoint": "https://127.0.0.1:8123", "token": "secret"})
    for odd in (None, 5, "not a pin", pin):
        add({**BASE, "tlsCertificateSha256": odd})
    for reply in (text(response(b"denied", "401 Unauthorized")), text(response(OK_BODY, length=False)), ""):
        add(secure, reply=reply)
    return out


def main():
    scale = int(sys.argv[sys.argv.index("--scale") + 1]) if "--scale" in sys.argv else 1
    rng = random.Random(20261226)
    lines = []
    kinds = {}
    for case in cases(rng, scale):
        case["python"] = run(case["session"], case["command"], case["payload"], case["reply"], case.get("limit"))
        label = case["python"]["kind"]
        kinds[label] = kinds.get(label, 0) + 1
        lines.append(json.dumps(case, ensure_ascii=True, separators=(",", ":")))
    OUTPUT.parent.mkdir(exist_ok=True)
    with OUTPUT.open("w", encoding="ascii", newline="\n") as stream:
        stream.write("# Generated by rust/tools/make_call_vectors.py with Python 3.12. Do not edit.\n")
        stream.write("\n".join(lines) + "\n")
    print(f"wrote {OUTPUT} ({len(lines)} lines) {kinds}")


if __name__ == "__main__":
    main()
