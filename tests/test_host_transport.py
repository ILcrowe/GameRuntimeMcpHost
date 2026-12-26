"""Runtime으로 가는 연결의 경계를 실제 소켓 없이 확인한다.

`socket.create_connection`만 가짜로 바꾸고 `urllib`·`http.client`·Host는 실제 코드를 돌려,
어디로 연결했는가, 무엇을 보냈는가, 결과가 무엇인가를 본다. 경계의 정본은 `SECURITY.md`다.
"""

import contextlib
import http.client
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from unittest.mock import patch

HOST_PATH = Path(__file__).parents[1] / "src" / "game_runtime_mcp_host.py"
sys.path.insert(0, str(HOST_PATH.parent))

import game_runtime_mcp_host as host  # noqa: E402

SCHEME = "Runtime endpoint must use the http or https scheme."
HOST = (
    "Runtime endpoint host must be a plain numeric loopback address "
    "(no user info, percent escapes or IPv6 zone)."
)
PORT = "Runtime endpoint port must be a number from 0 to 65535 written in plain digits."
MEBIBYTE = 1024 * 1024

MANIFEST = {
    "serverName": "test-runtime",
    "tools": [
        {
            "name": "runtime_status",
            "description": "status",
            "command": "runtime.status",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False},
        }
    ],
}


def too_large(limit):
    return f"Runtime response is larger than {limit} bytes."


def reply(body=b'{"ok":true,"result":{}}', status="200 OK", headers=(), length=True):
    head = [f"HTTP/1.1 {status}", "Content-Type: application/json"]
    if length:
        head.append(f"Content-Length: {len(body)}")
    head.extend(headers)
    return ("\r\n".join(head) + "\r\n\r\n").encode("latin-1") + body


def chunked(*chunks):
    body = b"".join(b"%x\r\n%s\r\n" % (len(chunk), chunk) for chunk in chunks) + b"0\r\n\r\n"
    return reply(body, headers=("Transfer-Encoding: chunked",), length=False)


class _Stream(io.RawIOBase):
    """Host가 읽어 간 바이트 수를 세는 응답 스트림."""

    def __init__(self, wire):
        super().__init__()
        self._data = io.BytesIO(wire.reply)
        self._wire = wire

    def readable(self):
        return True

    def readinto(self, buffer):
        count = self._data.readinto(buffer)
        self._wire.pulled += count
        return count


class _Socket:
    def __init__(self, wire):
        self._wire = wire

    def setsockopt(self, *_args):
        pass

    def sendall(self, data):
        self._wire.sent.append(bytes(data))

    def makefile(self, *_args, **_kwargs):
        return io.BufferedReader(_Stream(self._wire))

    def close(self):
        pass


class Wire:
    """가짜 Runtime. 연결한 주소, 보낸 바이트, 읽어 간 바이트 수를 적는다."""

    def __init__(self, reply_bytes=None, refuse=None):
        self.reply = reply() if reply_bytes is None else reply_bytes
        self.refuse = refuse
        self.targets = []
        self.sent = []
        self.pulled = 0

    def create_connection(self, address, *_args, **_kwargs):
        self.targets.append(address)
        if self.refuse is not None:
            raise self.refuse
        return _Socket(self)

    def forget(self):
        self.targets.clear()
        self.sent.clear()
        self.pulled = 0


def load_fresh_host():
    """지금의 환경 변수로 Host 모듈을 새로 읽는다."""

    spec = importlib.util.spec_from_file_location("game_runtime_mcp_host_fresh", HOST_PATH)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    try:
        spec.loader.exec_module(module)
    finally:
        del sys.modules[spec.name]
    return module


class TransportCase(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name)

    def wire(self, *args, **kwargs):
        wire = Wire(*args, **kwargs)
        patcher = patch("socket.create_connection", wire.create_connection)
        patcher.start()
        self.addCleanup(patcher.stop)
        return wire

    def limit(self, value):
        patcher = patch.object(host, "MAX_RESPONSE_BYTES", value)
        patcher.start()
        self.addCleanup(patcher.stop)

    def session(self, endpoint, **extra):
        path = self.temp / "session.json"
        path.write_text(
            json.dumps({"endpoint": endpoint, "token": "test-token", **extra}),
            encoding="utf-8",
        )
        return path

    def client(self, endpoint, module=host, **extra):
        return module.RuntimeClient(self.session(endpoint, **extra))

    def refused(self, endpoint, message, **extra):
        """세션은 읽히지만 호출이 `message`로 거절되고 아무 데도 연결하지 않는다."""

        wire = self.wire()
        client = self.client(endpoint, **extra)
        with self.assertRaises(ValueError) as caught:
            client.call("runtime.status", {})
        self.assertEqual(str(caught.exception), message)
        self.assertEqual(wire.targets, [])
        self.assertEqual(wire.sent, [])


class NormalCallTests(TransportCase):
    def test_request_reaches_the_runtime_address_unchanged(self):
        wire = self.wire()
        client = self.client("http://127.0.0.1:18761")

        result = client.call("runtime.status", {"depth": 1})

        self.assertEqual(result, {"ok": True, "result": {}})
        self.assertEqual(wire.targets, [("127.0.0.1", 18761)])
        body = b'{"protocol":1,"command":"runtime.status","payload":{"depth":1}}'
        head, _, sent_body = b"".join(wire.sent).partition(b"\r\n\r\n")
        request_line, *header_lines = head.split(b"\r\n")
        headers = dict(line.split(b": ", 1) for line in header_lines)
        agent = headers.pop(b"User-Agent")
        self.assertEqual(request_line, b"POST /rpc HTTP/1.1")
        self.assertTrue(agent.startswith(b"Python-urllib/"), agent)
        self.assertEqual(
            headers,
            {
                b"Accept-Encoding": b"identity",
                b"Content-Length": str(len(body)).encode(),
                b"Host": b"127.0.0.1:18761",
                b"Content-Type": b"application/json",
                b"X-Game-Runtime-Token": b"test-token",
                b"Connection": b"close",
            },
        )
        self.assertEqual(sent_body, body)

    def test_accepted_connection_targets(self):
        accepted = {
            "http://127.0.0.1:18761": ("127.0.0.1", 18761),
            "http://127.0.0.1": ("127.0.0.1", 80),
            "http://127.0.0.1:": ("127.0.0.1", 80),
            "http://127.0.0.1:018761": ("127.0.0.1", 18761),
            "http://127.0.0.1:0": ("127.0.0.1", 0),
            "http://127.0.0.1:65535": ("127.0.0.1", 65535),
            "http://127.9.8.7:18761": ("127.9.8.7", 18761),
            "http://[::1]:18761": ("::1", 18761),
            "http://[0:0:0:0:0:0:0:1]:18761": ("0:0:0:0:0:0:0:1", 18761),
            "HTTP://127.0.0.1:18761": ("127.0.0.1", 18761),
        }
        wire = self.wire()
        for endpoint, target in accepted.items():
            with self.subTest(endpoint=endpoint):
                wire.forget()
                self.client(endpoint).call("runtime.status", {})
                self.assertEqual(wire.targets, [target])

    def test_chunked_reply_is_read(self):
        self.wire(chunked(b'{"ok":true,', b'"result":{"n":7}}'))

        result = self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "result": {"n": 7}})

    def test_short_body_is_still_an_incomplete_read(self):
        self.wire(reply(b'{"ok":', headers=("Content-Length: 40",), length=False))

        with self.assertRaises(http.client.IncompleteRead) as caught:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.assertEqual(caught.exception.partial, b'{"ok":')
        self.assertEqual(caught.exception.expected, 34)

    def test_redirect_is_not_followed(self):
        wire = self.wire(
            reply(b"", status="302 Found", headers=("Location: http://127.0.0.1:18762/rpc",))
        )

        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.addCleanup(caught.exception.close)
        self.assertEqual(caught.exception.code, 302)
        self.assertEqual(caught.exception.reason, "Runtime redirects are not allowed.")
        self.assertEqual(wire.targets, [("127.0.0.1", 18761)])

    def test_unauthorized_and_refused_still_count_as_rejected_before_execution(self):
        self.wire(reply(b"", status="401 Unauthorized"))
        with self.assertRaises(urllib.error.HTTPError) as unauthorized:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})
        self.addCleanup(unauthorized.exception.close)
        self.assertTrue(host._rejected_before_execution(unauthorized.exception))

        self.wire(refuse=ConnectionRefusedError(10061, "refused"))
        with self.assertRaises(urllib.error.URLError) as refused:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})
        self.assertTrue(host._rejected_before_execution(refused.exception))


class ProxyTests(TransportCase):
    def test_proxy_settings_are_not_used(self):
        proxy = "http://127.0.0.1:9"
        with patch.dict(os.environ, {"HTTP_PROXY": proxy, "ALL_PROXY": proxy}):
            for name in ("NO_PROXY", "no_proxy", "REQUEST_METHOD"):
                os.environ.pop(name, None)
            fresh = load_fresh_host()
            wire = self.wire()
            client = self.client("http://127.0.0.1:18761", module=fresh)

            result = client.call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "result": {}})
        self.assertEqual(wire.targets, [("127.0.0.1", 18761)])
        self.assertTrue(wire.sent[0].startswith(b"POST /rpc HTTP/1.1\r\n"), wire.sent[0][:60])

    def test_system_proxy_settings_are_never_looked_up(self):
        # 환경 변수와 Windows 시스템 프록시(레지스트리), 우회 목록은 이 함수들로 읽힌다.
        names = [
            name
            for name in (
                "getproxies",
                "getproxies_environment",
                "getproxies_registry",
                "proxy_bypass",
                "proxy_bypass_environment",
                "proxy_bypass_registry",
            )
            if hasattr(urllib.request, name)
        ]
        self.assertIn("getproxies", names)
        lookups = []

        def recording(name):
            def lookup(*_args, **_kwargs):
                lookups.append(name)
                return {"http": "http://127.0.0.1:9"} if name.startswith("getproxies") else False

            return lookup

        with contextlib.ExitStack() as stack:
            for name in names:
                stack.enter_context(patch.object(urllib.request, name, recording(name)))
            fresh = load_fresh_host()
            wire = self.wire()
            result = self.client("http://127.0.0.1:18761", module=fresh).call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "result": {}})
        self.assertEqual(wire.targets, [("127.0.0.1", 18761)])
        self.assertEqual(lookups, [])


class SchemeTests(TransportCase):
    def test_only_http_and_https_are_opened(self):
        # https Session의 동작은 `test_host_tls`에서 본다.
        for scheme in ("ftp", "gopher", "x-custom", "ws", "wss", "httpx"):
            with self.subTest(scheme=scheme):
                self.refused(f"{scheme}://127.0.0.1:18761", SCHEME)

    def test_file_endpoint_does_not_read_a_local_file(self):
        (self.temp / "secret.json").write_text(
            '{"ok":true,"result":{"leak":"local file content"}}', encoding="utf-8"
        )
        folder = self.temp.as_posix().lstrip("/")

        self.refused(f"file://127.0.0.1/{folder}", SCHEME, rpcPath="secret.json")

    def test_data_endpoint_is_not_read_as_a_reply(self):
        self.refused(
            "data://127.0.0.1", SCHEME, rpcPath=',{"ok":true,"result":{"forged":true}}'
        )


class ConnectionTargetTests(TransportCase):
    def test_port_must_be_plain_digits_up_to_65535(self):
        # 84297 = 18761 + 65536. 이름 풀이가 이런 수를 원래 포트로 감아 버린다.
        for port in ("+18761", "18_761", " 18761", "18761 ", "\t18761", "-1", "65536", "84297", "9" * 30):
            with self.subTest(port=port):
                self.refused(f"http://127.0.0.1:{port}", PORT)
        self.refused("http://[::1]:+18761", PORT)

    def test_target_must_be_a_plain_numeric_loopback_address(self):
        for endpoint in (
            "http://user@127.0.0.1:18761",
            "http://user:secret@127.0.0.1:18761",
            "http://[::1%25eth0]:18761",
            "http://[::1%eth0]:18761",
            "http://127.0.0.1:%31%38761",
        ):
            with self.subTest(endpoint=endpoint):
                self.refused(endpoint, HOST)

    def test_ipv4_mapped_loopback_is_never_contacted(self):
        # Python 판에 따라 세션을 읽을 때 또는 연결 직전에 거절된다. 어느 쪽이든 연결하지 않는다.
        wire = self.wire()
        with self.assertRaises(ValueError):
            self.client("http://[::ffff:127.0.0.1]:18761").call("runtime.status", {})
        self.assertEqual(wire.targets, [])

    def test_refusal_is_a_tool_error_and_the_host_keeps_answering(self):
        wire = self.wire()
        mcp = host.McpHost(self.client("http://127.0.0.1:+18761"), MANIFEST)

        answer = mcp.handle(
            {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "runtime_status"}}
        )

        self.assertEqual(
            answer["result"],
            {"content": [{"type": "text", "text": f"Runtime bridge error: {PORT}"}], "isError": True},
        )
        self.assertEqual(wire.targets, [])
        self.assertEqual(mcp.handle({"jsonrpc": "2.0", "id": 2, "method": "ping"})["result"], {})


class ResponseLimitTests(TransportCase):
    def test_default_limit_is_64_mebibytes(self):
        self.assertEqual(host.MAX_RESPONSE_BYTES, 64 * MEBIBYTE)

    def test_declared_length_above_the_limit_is_refused_before_the_body_is_read(self):
        for declared in (64 * MEBIBYTE + 1, 10**15, 2**70):
            with self.subTest(declared=declared):
                self.wire(reply(b'{"ok":true}', headers=(f"Content-Length: {declared}",), length=False))
                with self.assertRaises(OSError) as caught:
                    self.client("http://127.0.0.1:18761").call("runtime.status", {})
                self.assertEqual(str(caught.exception), too_large(64 * MEBIBYTE))
                self.assertNotIsInstance(caught.exception, urllib.error.URLError)
                # 명령은 이미 실행됐을 수 있다. 다른 Session으로 다시 보내는 실패로 치지 않는다.
                self.assertFalse(host._rejected_before_execution(caught.exception))

    def test_declared_length_is_checked_against_the_limit_not_the_bytes_left(self):
        self.limit(4096)
        filler = b"x" * (256 * 1024)
        wire = self.wire(reply(filler, headers=("Content-Length: 4097",), length=False))

        with self.assertRaises(OSError) as caught:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.assertEqual(str(caught.exception), too_large(4096))
        # 본문을 읽으러 가지 않는다. 읽어 간 것은 헤더를 읽을 때 버퍼에 함께 들어온 만큼뿐이다.
        self.assertLessEqual(wire.pulled, io.DEFAULT_BUFFER_SIZE)

    def test_bytes_read_for_one_call_never_pass_the_limit(self):
        self.limit(4096)
        filler = b"x" * (256 * 1024)
        replies = {
            "body without length": reply(filler, length=False),
            # 적어 둔 길이는 상한 안이지만 헤더와 합치면 넘는다.
            "body with length": reply(filler, headers=("Content-Length: 4090",), length=False),
            "chunked body": chunked(filler[:3000], filler[:3000]),
            "one large chunk": chunked(filler),
            "repeated 100 Continue": b"HTTP/1.1 100 Continue\r\n\r\n" * 4096 + reply(),
            "long headers": reply(headers=[f"X-Pad-{n}: {'p' * 900}" for n in range(8)]),
            "chunk trailers": reply(
                b"1\r\nx\r\n0\r\n" + b"X-Trailer: " + b"t" * 900 + b"\r\n" * 2 + filler,
                headers=("Transfer-Encoding: chunked",) + tuple(f"X-Pad-{n}: {'p' * 800}" for n in range(4)),
                length=False,
            ),
        }
        for name, data in replies.items():
            with self.subTest(reply=name):
                wire = self.wire(data)
                with self.assertRaises(OSError) as caught:
                    self.client("http://127.0.0.1:18761").call("runtime.status", {})
                self.assertEqual(str(caught.exception), too_large(4096))
                self.assertFalse(host._rejected_before_execution(caught.exception))
                self.assertLess(wire.pulled, 4096 + 128 * 1024)

    def test_reply_exactly_at_the_limit_is_read(self):
        head = reply(b"", length=False)
        body = b'{"ok":true,"result":"' + b"y" * 300 + b'"}'
        self.limit(len(head) + len(body))
        self.wire(head + body)

        result = self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.assertEqual(result["result"], "y" * 300)

    def test_one_byte_over_the_limit_is_refused(self):
        head = reply(b"", length=False)
        body = b'{"ok":true,"result":"' + b"y" * 300 + b'"}'
        self.limit(len(head) + len(body) - 1)
        self.wire(head + body)

        with self.assertRaises(OSError) as caught:
            self.client("http://127.0.0.1:18761").call("runtime.status", {})

        self.assertEqual(str(caught.exception), too_large(len(head) + len(body) - 1))

    def test_huge_chunk_size_with_a_short_body_is_an_incomplete_read(self):
        self.wire(
            reply(
                b"FFFFFFFFFFFFFFFFFFFF\r\n" + b'{"ok":true}',
                headers=("Transfer-Encoding: chunked",),
                length=False,
            )
        )

        with self.assertRaises(http.client.IncompleteRead):
            self.client("http://127.0.0.1:18761").call("runtime.status", {})

    def test_oversized_reply_is_a_tool_error_and_the_host_keeps_answering(self):
        self.limit(4096)
        self.wire(reply(b"x" * 8192, length=False))
        mcp = host.McpHost(self.client("http://127.0.0.1:18761"), MANIFEST)

        answer = mcp.handle(
            {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "runtime_status"}}
        )

        self.assertEqual(
            answer["result"],
            {
                "content": [{"type": "text", "text": f"Runtime bridge error: {too_large(4096)}"}],
                "isError": True,
            },
        )
        self.assertEqual(mcp.handle({"jsonrpc": "2.0", "id": 2, "method": "ping"})["result"], {})


class OutputTests(TransportCase):
    """stdout으로 나가는 줄은 언제나 UTF-8이고, 글자 하나 때문에 Host가 끝나지 않는다."""

    def run_main(self, stdin_bytes):
        tools = self.temp / "tools.json"
        tools.write_text(json.dumps(MANIFEST), encoding="utf-8")
        session = self.session("http://127.0.0.1:18761")
        written = io.BytesIO()
        # README의 실행 방식(`python -X utf8`)에서 stdin·stdout이 쓰는 설정과 같다.
        stdin = io.TextIOWrapper(io.BytesIO(stdin_bytes), encoding="utf-8", errors="surrogateescape")
        stdout = io.TextIOWrapper(written, encoding="utf-8", errors="surrogateescape", newline="\n")
        argv = ["host", "--session-file", str(session), "--tools-file", str(tools)]
        with patch.object(sys, "argv", argv), patch.object(sys, "stdin", stdin), patch.object(sys, "stdout", stdout):
            host.main()
            stdout.flush()
        return written.getvalue().splitlines()

    def test_lone_surrogate_in_a_request_id_is_written_as_an_escape(self):
        lines = self.run_main(
            b'{"jsonrpc":"2.0","id":"a\\ud800b","method":"ping"}\n'
            b'{"jsonrpc":"2.0","id":2,"method":"ping"}\n'
        )

        self.assertEqual(
            lines,
            [
                b'{"jsonrpc":"2.0","id":"a\\ud800b","result":{}}',
                b'{"jsonrpc":"2.0","id":2,"result":{}}',
            ],
        )

    def test_lone_surrogate_in_a_runtime_reply_is_written_as_an_escape(self):
        self.wire(reply(b'{"ok":true,"result":{"name":"x\\udfffy"}}'))

        lines = self.run_main(
            b'{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"runtime_status"}}\n'
            b'{"jsonrpc":"2.0","id":2,"method":"ping"}\n'
        )

        self.assertEqual(len(lines), 2)
        self.assertIn(b"x\\udfffy", lines[0])
        answer = json.loads(lines[0].decode("utf-8"))
        self.assertEqual(
            json.loads(answer["result"]["content"][0]["text"]),
            {"ok": True, "result": {"name": "x\udfffy"}},
        )
        self.assertEqual(lines[1], b'{"jsonrpc":"2.0","id":2,"result":{}}')

    def test_invalid_utf8_from_the_client_is_not_written_back_as_raw_bytes(self):
        lines = self.run_main(b'{"jsonrpc":"2.0","id":"a\xffb","method":"ping"}\n')

        self.assertEqual(lines, [b'{"jsonrpc":"2.0","id":"a\\udcffb","result":{}}'])

    def test_other_text_is_written_as_it_was(self):
        self.wire(reply('{"ok":true,"result":{"name":"한글 \\ud83d\\ude00 \U0001f600"}}'.encode("utf-8")))

        lines = self.run_main(
            b'{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"runtime_status"}}\n'
        )

        answer = json.loads(lines[0].decode("utf-8"))
        self.assertIn("한글 \U0001f600 \U0001f600".encode("utf-8"), lines[0])
        self.assertEqual(
            json.loads(answer["result"]["content"][0]["text"])["result"]["name"],
            "한글 \U0001f600 \U0001f600",
        )


if __name__ == "__main__":
    unittest.main()
