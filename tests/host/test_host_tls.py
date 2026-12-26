"""https Session으로 가는 연결을 127.0.0.1에서 TLS로 듣는 가짜 Runtime으로 확인한다.

Host의 `urllib`·`http.client`·`ssl` 코드를 그대로 돌리고, 가짜 Runtime이 무엇을 받았는가와
호출의 결과가 무엇인가를 본다. 연결하지 않아야 하는 경우는 `test_host_transport`의 가짜 소켓으로 본다.
경계의 정본은 `SECURITY.md`다.
"""

import http.client
import json
import os
import ssl
import sys
import time
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parent))
sys.path.insert(0, str(Path(__file__).parents[1]))

import test_host_transport as transport  # noqa: E402
import tls_fixture  # noqa: E402
from parity import harness  # noqa: E402
from parity.fake_runtime import (  # noqa: E402
    FakeRuntime,
    Garbage,
    Hangup,
    Reset,
    Stall,
    Tls,
    client_hello,
)

host = transport.host

PIN = (
    "Runtime session tlsCertificateSha256 must be 64 hexadecimal characters "
    "when the endpoint uses https."
)
HANDSHAKE = "<urlopen error Runtime endpoint TLS handshake failed.>"
CERTIFICATE = "<urlopen error Runtime endpoint certificate does not match tlsCertificateSha256.>"
BROKEN = "Runtime endpoint TLS connection failed."
NO_SSL = "Runtime endpoint uses https but this Python has no ssl module."
TIMED_OUT = "<urlopen error timed out>"

# Host가 제안하는 조합 전부. 번호는 TLS 표준의 것이고 이름은 OpenSSL의 것이다.
SUITES = {
    0xC02B: "ECDHE-ECDSA-AES128-GCM-SHA256",
    0xC02C: "ECDHE-ECDSA-AES256-GCM-SHA384",
    0xC02F: "ECDHE-RSA-AES128-GCM-SHA256",
    0xC030: "ECDHE-RSA-AES256-GCM-SHA384",
}
# 재협상을 하지 않는다는 표시로 OpenSSL이 조합 목록에 함께 적는 값. 조합이 아니다.
RENEGOTIATION_MARK = 0x00FF
SERVER_NAME = 0x0000
SUPPORTED_VERSIONS = 0x002B

SOME_PIN = "ab" * 32
NOT_TLS = b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
BODY = b'{"ok":true,"result":"' + b"y" * 300 + b'"}'
CALL = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "runtime_status"}}


def outcome(action):
    """호출의 결과를 비교할 수 있는 값으로 바꾼다. 실패는 (예외 종류, 문장)이다."""

    try:
        return ("ok", action())
    except Exception as error:  # noqa: BLE001 - 어떤 실패든 종류와 문장을 비교한다.
        if isinstance(error, urllib.error.HTTPError):
            error.close()
        return (type(error).__name__, str(error))


def without_port(requests, port):
    """요청 기록에서 Runtime마다 다른 포트만 가린다."""

    mark = b":%d" % port
    return [
        {**request, "headers": [(name, value.replace(mark, b":<port>")) for name, value in request["headers"]]}
        for request in requests
    ]


class TlsCase(transport.TransportCase):
    def setUp(self):
        super().setUp()
        self._session_count = 0

    def session(self, endpoint, **extra):
        # 한 테스트에서 Session을 여러 개 쓰므로 파일을 따로 둔다.
        self._session_count += 1
        path = self.temp / f"session-{self._session_count}.json"
        path.write_text(
            json.dumps({"endpoint": endpoint, "token": "test-token", **extra}),
            encoding="utf-8",
        )
        return path

    def runtime(self, kind="ec", slot="first", name=None, **setup):
        """TLS로 듣는 가짜 Runtime. `setup`은 `Tls`의 설정이다."""

        runtime = FakeRuntime(name or kind, tls=Tls(tls_fixture.shared(kind, slot), **setup))
        self.addCleanup(runtime.close)
        return runtime

    def plain(self):
        """같은 응답을 http로 돌려주는 가짜 Runtime."""

        runtime = FakeRuntime("plain")
        self.addCleanup(runtime.close)
        return runtime

    def endpoint(self, runtime):
        scheme = "http" if runtime.tls is None else "https"
        return f"{scheme}://127.0.0.1:{runtime.port}"

    def to(self, runtime, module=host, **extra):
        """`runtime`을 가리키는 Session의 RuntimeClient. TLS Runtime이면 그 인증서의 지문을 적는다."""

        if runtime.tls is not None:
            extra.setdefault("tlsCertificateSha256", runtime.tls.identity.fingerprint)
        return self.client(self.endpoint(runtime), module=module, **extra)

    def settle(self, runtime, connections=1):
        """가짜 Runtime이 연결 `connections`개의 처리를 마칠 때까지 기다린다."""

        deadline = time.monotonic() + 10
        while runtime.served < connections:
            if time.monotonic() > deadline:
                self.fail(f"fake runtime finished {runtime.served} of {connections} connections")
            time.sleep(0.002)

    def both(self, reply, **call):
        """같은 응답을 TLS Runtime과 http Runtime에서 받은 결과 둘."""

        secure, plain = self.runtime(), self.plain()
        secure.reply = plain.reply = reply
        return (
            outcome(lambda: self.to(secure).call("runtime.status", {}, **call)),
            outcome(lambda: self.to(plain).call("runtime.status", {}, **call)),
        )


class NormalCallTests(TlsCase):
    def test_runtime_receives_the_same_request_as_over_http(self):
        for kind in ("rsa", "ec"):
            with self.subTest(certificate=kind):
                secure, plain = self.runtime(kind), self.plain()
                secure.reply = plain.reply = transport.reply(b'{"ok":true,"result":{"n":7}}')

                over_tls = self.to(secure).call("runtime.status", {"depth": 1})
                over_http = self.to(plain).call("runtime.status", {"depth": 1})

                self.assertEqual(over_tls, {"ok": True, "result": {"n": 7}})
                self.assertEqual(over_tls, over_http)
                self.settle(secure)
                self.settle(plain)
                self.assertEqual(
                    without_port(secure.requests, secure.port),
                    without_port(plain.requests, plain.port),
                )
                [request] = secure.requests
                self.assertEqual(request["line"], b"POST /rpc HTTP/1.1")
                self.assertIn((b"Host", b"127.0.0.1:%d" % secure.port), request["headers"])
                self.assertIn((b"X-Game-Runtime-Token", b"test-token"), request["headers"])
                self.assertEqual(
                    request["body"], b'{"protocol":1,"command":"runtime.status","payload":{"depth":1}}'
                )
                [(version, suite)] = secure.handshakes
                self.assertEqual(version, "TLSv1.2")
                self.assertIn(suite, SUITES.values())

    def test_pin_may_be_written_in_upper_case(self):
        runtime = self.runtime()
        pin = runtime.tls.identity.fingerprint.upper()

        result = self.to(runtime, tlsCertificateSha256=pin).call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "who": "ec"})

    def test_only_the_hash_of_the_certificate_is_checked(self):
        # 유효기간이 지난 자체 서명 인증서다. 인증 기관·이름·유효기간은 보지 않는다.
        for kind in ("rsa", "ec"):
            with self.subTest(certificate=kind):
                runtime = self.runtime(kind, "expired")

                result = self.to(runtime).call("runtime.status", {})

                self.assertEqual(result, {"ok": True, "who": kind})

    def test_replies_are_read_like_http(self):
        large = b'{"ok":true,"result":"' + b"z" * (3 * transport.MEBIBYTE) + b'"}'
        replies = {
            "chunked": transport.chunked(b'{"ok":true,', b'"result":{"n":7}}'),
            "without a length": transport.reply(b'{"ok":true,"result":{"n":8}}', length=False),
            "three mebibytes": transport.reply(large),
            "three mebibytes in chunks": transport.chunked(large[:70000], large[70000:]),
        }
        secure, plain = self.runtime(), self.plain()
        for name, data in replies.items():
            with self.subTest(reply=name):
                secure.reply = plain.reply = data

                over_tls = self.to(secure).call("runtime.status", {})

                self.assertTrue(over_tls["ok"])
                self.assertEqual(over_tls, self.to(plain).call("runtime.status", {}))

    def test_reply_sent_one_byte_per_record_is_read(self):
        runtime = self.runtime(record_size=1)
        runtime.reply = transport.chunked(b'{"ok":true,', b'"result":{"n":7}}')

        result = self.to(runtime).call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "result": {"n": 7}})

    def test_connection_targets_and_the_default_port(self):
        accepted = {
            "https://127.0.0.1:18761": ("127.0.0.1", 18761),
            "https://127.0.0.1": ("127.0.0.1", 443),
            "https://127.0.0.1:": ("127.0.0.1", 443),
            "https://127.0.0.1:443": ("127.0.0.1", 443),
            "https://127.0.0.1:0": ("127.0.0.1", 0),
            "https://127.9.8.7:18761": ("127.9.8.7", 18761),
            "https://[::1]:18761": ("::1", 18761),
            "HTTPS://127.0.0.1:18761": ("127.0.0.1", 18761),
        }
        wire = self.wire()
        pins = []

        def without_tls(sock, pin):
            pins.append(pin)
            return sock

        # TLS 단계만 건너뛰어, 어디로 연결하고 지문을 어떻게 넘기는지 본다.
        with patch.object(host, "_secure_socket", without_tls):
            for endpoint, target in accepted.items():
                with self.subTest(endpoint=endpoint):
                    wire.forget()
                    self.client(endpoint, tlsCertificateSha256=SOME_PIN.upper()).call("runtime.status", {})
                    self.assertEqual(wire.targets, [target])
            wire.forget()
            self.client("https://127.0.0.1", tlsCertificateSha256=SOME_PIN).call("runtime.status", {})

        # 포트를 적지 않은 주소의 Host 헤더에는 포트가 없다. http Session과 같다.
        self.assertIn(b"\r\nHost: 127.0.0.1\r\n", b"".join(wire.sent))
        # 지문은 Session에 적힌 그대로 TLS 단계로 간다.
        self.assertEqual(pins, [SOME_PIN.upper()] * len(accepted) + [SOME_PIN])


class PinTests(TlsCase):
    def test_certificate_with_another_fingerprint_gets_no_request(self):
        for kind in ("rsa", "ec"):
            with self.subTest(certificate=kind):
                runtime = self.runtime(kind)
                other = tls_fixture.shared(kind, "second").fingerprint

                with self.assertRaises(urllib.error.URLError) as caught:
                    self.to(runtime, tlsCertificateSha256=other).call("runtime.status", {})

                self.assertEqual(str(caught.exception), CERTIFICATE)
                self.assertTrue(host._rejected_before_execution(caught.exception))
                self.settle(runtime)
                # TLS 연결은 맺어졌고 그 위로는 한 바이트도 오지 않았다. 토큰과 명령이 나가지 않았다.
                self.assertEqual(len(runtime.handshakes), 1)
                self.assertEqual(runtime.requests, [{"incomplete": b""}])

    def test_pin_must_be_64_hexadecimal_characters(self):
        shapes = {
            "63 characters": SOME_PIN[:-1],
            "65 characters": SOME_PIN + "a",
            "not hexadecimal": "g" + SOME_PIN[1:],
            "colons between bytes": ":".join(["ab"] * 32),
            "space before and after": f" {SOME_PIN[:62]} ",
            "line break after": SOME_PIN + "\n",
            "fullwidth digits": "\uff11" * 64,
            "sha256 prefix": "sha256:" + SOME_PIN[:57],
            "empty": "",
            "number": 12345,
            "list": [SOME_PIN],
            "object": {"sha256": SOME_PIN},
            "true": True,
            "null": None,
        }
        self.refused("https://127.0.0.1:18761", PIN)
        for name, value in shapes.items():
            with self.subTest(shape=name):
                self.refused("https://127.0.0.1:18761", PIN, tlsCertificateSha256=value)

    def test_pin_field_is_not_read_for_an_http_session(self):
        wire = self.wire()
        self.client("http://127.0.0.1:18761").call("runtime.status", {"depth": 1})
        expected = b"".join(wire.sent)

        for value in (SOME_PIN, "not a fingerprint", 7, None, ["x"]):
            with self.subTest(value=value):
                wire.forget()
                client = self.client("http://127.0.0.1:18761", tlsCertificateSha256=value)

                result = client.call("runtime.status", {"depth": 1})

                self.assertEqual(result, {"ok": True, "result": {}})
                self.assertEqual(wire.targets, [("127.0.0.1", 18761)])
                self.assertEqual(b"".join(wire.sent), expected)


class HandshakeTests(TlsCase):
    def refused_before_the_request(self, runtime):
        with self.assertRaises(urllib.error.URLError) as caught:
            self.to(runtime).call("runtime.status", {})

        self.assertEqual(str(caught.exception), HANDSHAKE)
        self.assertTrue(host._rejected_before_execution(caught.exception))
        self.settle(runtime)
        self.assertEqual(runtime.connections, 1)
        self.assertEqual(runtime.handshakes, [])
        self.assertEqual(runtime.requests, [])

    def test_server_that_does_not_speak_tls(self):
        runtime = self.runtime()
        runtime.refuse_handshake = Hangup(NOT_TLS)

        self.refused_before_the_request(runtime)

    def test_server_that_closes_or_resets_during_the_handshake(self):
        for how in (Hangup(), Reset()):
            with self.subTest(how=type(how).__name__):
                runtime = self.runtime()
                runtime.refuse_handshake = how

                self.refused_before_the_request(runtime)

    def test_server_that_accepts_only_tls_1_3(self):
        self.refused_before_the_request(self.runtime(minimum=ssl.TLSVersion.TLSv1_3))

    def test_server_that_accepts_only_suites_the_host_does_not_offer(self):
        suites = {
            "cbc": "ECDHE-RSA-AES256-SHA384:ECDHE-RSA-AES128-SHA256",
            "rsa key exchange": "AES256-GCM-SHA384:AES128-GCM-SHA256",
            "chacha20": "ECDHE-RSA-CHACHA20-POLY1305",
        }
        for name, ciphers in suites.items():
            with self.subTest(suites=name):
                self.refused_before_the_request(
                    self.runtime("rsa", ciphers=ciphers, maximum=ssl.TLSVersion.TLSv1_2)
                )

    def test_server_that_requires_a_client_certificate(self):
        self.refused_before_the_request(self.runtime(client_certificate="required"))

    def test_server_that_only_asks_for_a_client_certificate_is_served(self):
        runtime = self.runtime(client_certificate="optional")

        self.assertEqual(self.to(runtime).call("runtime.status", {}), {"ok": True, "who": "ec"})

    def test_handshake_that_stalls_times_out(self):
        runtime = self.runtime()
        runtime.refuse_handshake = Stall()

        with self.assertRaises(urllib.error.URLError) as caught:
            self.to(runtime).call("runtime.status", {}, timeout_seconds=0.4)

        self.assertEqual(str(caught.exception), TIMED_OUT)
        # 시간 초과는 다른 Session으로 다시 보내는 실패가 아니다.
        self.assertFalse(host._rejected_before_execution(caught.exception))
        self.settle(runtime)
        self.assertEqual(runtime.requests, [])

    def test_weaker_suites_the_server_prefers_are_not_used(self):
        preferences = {
            "cbc first": "ECDHE-RSA-AES256-SHA384:ECDHE-RSA-AES128-GCM-SHA256",
            "rsa key exchange first": "AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384",
        }
        for name, ciphers in preferences.items():
            with self.subTest(preference=name):
                runtime = self.runtime("rsa", ciphers=ciphers, maximum=ssl.TLSVersion.TLSv1_2)

                result = self.to(runtime).call("runtime.status", {})

                self.assertEqual(result, {"ok": True, "who": "rsa"})
                self.settle(runtime)
                [(version, suite)] = runtime.handshakes
                self.assertEqual(version, "TLSv1.2")
                self.assertIn(suite, SUITES.values())

    def test_client_hello_offers_tls_1_2_four_suites_and_no_server_name(self):
        runtime = self.runtime()
        runtime.refuse_handshake = Hangup()

        with self.assertRaises(urllib.error.URLError):
            self.to(runtime).call("runtime.status", {})

        self.settle(runtime)
        hello = client_hello(runtime.hellos[0])
        self.assertEqual(hello["version"], 0x0303)
        self.assertEqual(set(hello["suites"]) - {RENEGOTIATION_MARK}, set(SUITES))
        self.assertEqual(hello["compression"], [0])
        self.assertNotIn(SERVER_NAME, hello["extensions"])
        # 이 확장이 없으면 TLS 1.3을 제안하지 않은 것이다.
        self.assertNotIn(SUPPORTED_VERSIONS, hello["extensions"])

    def test_context_lists_only_the_four_suites_for_tls_1_2(self):
        listed = {
            entry["id"] & 0xFFFF: entry["name"]
            for entry in host._tls_context().get_ciphers()
            if entry["protocol"] != "TLSv1.3"
        }

        self.assertEqual(listed, SUITES)


class AfterHandshakeTests(TlsCase):
    def test_results_that_are_the_same_as_over_http(self):
        self.limit(4096)
        replies = {
            "unauthorized": ("HTTPError", transport.reply(b"", status="401 Unauthorized")),
            "redirect": (
                "HTTPError",
                transport.reply(b"", status="302 Found", headers=("Location: https://127.0.0.1:1/rpc",)),
            ),
            "server error": ("HTTPError", transport.reply(b'{"ok":false}', status="500 Internal Server Error")),
            "more than the limit": ("_ResponseTooLarge", transport.reply(b"x" * 8192, length=False)),
            "declared length above the limit": (
                "_ResponseTooLarge",
                transport.reply(b'{"ok":true}', headers=("Content-Length: 4097",), length=False),
            ),
            "body shorter than declared": (
                "IncompleteRead",
                transport.reply(BODY[:-20], headers=(f"Content-Length: {len(BODY)}",), length=False),
            ),
            "closed mid body without a close notification": (
                "IncompleteRead",
                Hangup(transport.reply(BODY)[:-20]),
            ),
            "closed without a reply": ("RemoteDisconnected", Hangup()),
            "not json": ("JSONDecodeError", transport.reply(b"<html>")),
            "not a status line": ("BadStatusLine", b"hello\r\n\r\n"),
            "ok false": ("ok", transport.reply(b'{"ok":false,"error":"no such command"}')),
        }
        for name, (kind, reply) in replies.items():
            with self.subTest(reply=name):
                over_tls, over_http = self.both(reply)

                self.assertEqual(over_tls[0], kind)
                self.assertEqual(over_tls, over_http)

    def test_unauthorized_still_counts_as_rejected_before_execution(self):
        runtime = self.runtime()
        runtime.reply = transport.reply(b"", status="401 Unauthorized")

        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.to(runtime).call("runtime.status", {})

        self.addCleanup(caught.exception.close)
        self.assertTrue(host._rejected_before_execution(caught.exception))

    def test_redirect_is_not_followed(self):
        runtime, target = self.runtime(), self.runtime(name="target")
        runtime.reply = transport.reply(
            b"", status="302 Found", headers=(f"Location: https://127.0.0.1:{target.port}/rpc",)
        )

        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.to(runtime).call("runtime.status", {})

        self.addCleanup(caught.exception.close)
        self.assertEqual(caught.exception.reason, "Runtime redirects are not allowed.")
        self.assertEqual(target.connections, 0)

    def test_reply_that_never_comes_times_out_like_http(self):
        replies = {
            "nothing": Stall(),
            "part of the head": Stall(b"HTTP/1.1 200 OK\r\nContent-"),
            "part of the body": Stall(transport.reply(BODY)[:-20]),
        }
        for name, reply in replies.items():
            with self.subTest(reply=name):
                over_tls, over_http = self.both(reply, timeout_seconds=0.3)

                self.assertEqual(over_tls, ("TimeoutError", "timed out"))
                self.assertEqual(over_tls, over_http)

    def test_reset_while_the_reply_is_read_ends_the_reply(self):
        # Python 3.12까지는 TLS 연결의 강제 종료가 EOF로 오고 그 뒤 판은 오류로 온다.
        # Host는 어느 판에서나 응답이 거기서 끝난 것으로 본다. 명령이 실행됐을 수 있으므로 다시 보내지 않는다.
        runtime = self.runtime()
        runtime.reply = Reset()

        with self.assertRaises(http.client.RemoteDisconnected) as caught:
            self.to(runtime).call("runtime.status", {})

        self.assertEqual(str(caught.exception), "Remote end closed connection without response")
        self.assertFalse(host._rejected_before_execution(caught.exception))

        # 본문 도중에 끊기면, 끊기기 전에 받은 양에 따라 본문이 모자라거나 응답이 없는 것이 된다.
        runtime.reply = Reset(transport.reply(BODY)[:-20])
        kind, _ = outcome(lambda: self.to(runtime).call("runtime.status", {}))
        self.assertIn(kind, ("IncompleteRead", "RemoteDisconnected"))

    def test_record_that_cannot_be_decrypted_is_a_fixed_error(self):
        replies = {
            "instead of a reply": Garbage(),
            "mid body": Garbage(transport.reply(BODY)[:-20]),
            "plain text mid body": Garbage(transport.reply(BODY)[:-20], raw=b"HTTP/1.1 200 OK\r\n\r\n"),
            "plain alert": Garbage(raw=b"\x15\x03\x03\x00\x02\x02\x28"),
        }
        for name, reply in replies.items():
            with self.subTest(reply=name):
                runtime = self.runtime()
                runtime.reply = reply

                with self.assertRaises(OSError) as caught:
                    self.to(runtime).call("runtime.status", {})

                self.assertIs(type(caught.exception), OSError)
                self.assertEqual(str(caught.exception), BROKEN)
                self.assertFalse(host._rejected_before_execution(caught.exception))

    def test_record_cut_short_by_the_end_of_the_connection_ends_the_reply(self):
        # 64바이트라고 적은 레코드가 10바이트만 오고 연결이 끝났다. 종료 알림 없이 끝난 연결과 같다.
        runtime = self.runtime()
        runtime.reply = Garbage(transport.reply(BODY)[:-20], raw=b"\x17\x03\x03\x00\x40" + bytes(10))

        with self.assertRaises(http.client.IncompleteRead) as caught:
            self.to(runtime).call("runtime.status", {})

        self.assertEqual(caught.exception.expected, 20)

    def test_failure_while_the_request_is_sent(self):
        # 요청을 읽지 않고 끊는 Runtime. 요청이 커서 끊긴 뒤에도 보낼 것이 남는다.
        runtime = self.runtime()
        runtime.refuse_request = Reset()

        with self.assertRaises(urllib.error.URLError) as caught:
            self.to(runtime).call("runtime.status", {"blob": "x" * (8 * transport.MEBIBYTE)})

        self.assertEqual(str(caught.exception), f"<urlopen error {BROKEN}>")
        self.assertFalse(host._rejected_before_execution(caught.exception))

    def test_request_that_is_not_taken_in_time_times_out(self):
        runtime = self.runtime()
        runtime.refuse_request = Stall()

        with self.assertRaises(urllib.error.URLError) as caught:
            self.to(runtime).call(
                "runtime.status", {"blob": "x" * (16 * transport.MEBIBYTE)}, timeout_seconds=0.4
            )

        self.assertEqual(str(caught.exception), TIMED_OUT)
        self.assertFalse(host._rejected_before_execution(caught.exception))


class AddressTests(TlsCase):
    def test_https_follows_the_address_rules_of_http(self):
        refused = {
            "https://127.0.0.1:+18761": transport.PORT,
            "https://127.0.0.1:65536": transport.PORT,
            "https://127.0.0.1:18_761": transport.PORT,
            "https://user@127.0.0.1:18761": transport.HOST,
            "https://user:secret@127.0.0.1:18761": transport.HOST,
            "https://[::1%25eth0]:18761": transport.HOST,
            "https://127.0.0.1:%31%38761": transport.HOST,
        }
        for endpoint, message in refused.items():
            with self.subTest(endpoint=endpoint):
                self.refused(endpoint, message, tlsCertificateSha256=SOME_PIN)

    def test_address_that_is_not_loopback_is_refused_when_the_session_is_read(self):
        wire = self.wire()
        for address in ("192.168.0.10", "10.0.0.5", "0.0.0.0", "[fe80::1]", "localhost", "example.com"):
            with self.subTest(address=address):
                over_https, over_http = (
                    outcome(lambda: self.client(f"{scheme}://{address}:18761", tlsCertificateSha256=SOME_PIN))
                    for scheme in ("https", "http")
                )

                self.assertEqual(over_https[0], "ValueError")
                self.assertEqual(over_https, over_http)
        self.assertEqual(wire.targets, [])

    def test_order_of_the_checks(self):
        # 주소의 `%` 표기, 지문 칸, 연결 직전의 주소와 포트 순서로 본다.
        self.refused("https://127.0.0.1:%31%38761", transport.HOST)
        self.refused("https://127.0.0.1:+18761", PIN)
        self.refused("https://user@127.0.0.1:18761", PIN, tlsCertificateSha256="short")
        self.refused("https://user@127.0.0.1:+18761", transport.HOST, tlsCertificateSha256=SOME_PIN)


class ProxyTests(TlsCase):
    def test_proxy_settings_are_not_used_for_https(self):
        proxy = "http://127.0.0.1:9"
        runtime = self.runtime()
        with patch.dict(os.environ, {"HTTPS_PROXY": proxy, "HTTP_PROXY": proxy, "ALL_PROXY": proxy}):
            for name in ("NO_PROXY", "no_proxy", "REQUEST_METHOD"):
                os.environ.pop(name, None)
            fresh = transport.load_fresh_host()

            result = self.to(runtime, module=fresh).call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "who": "ec"})
        self.settle(runtime)
        self.assertEqual(runtime.connections, 1)
        self.assertEqual(runtime.requests[0]["line"], b"POST /rpc HTTP/1.1")


class RediscoveryTests(TlsCase):
    """기억한 https Session이 요청을 받기 전에 거절했을 때만 다시 찾아 한 번 보낸다."""

    def setUp(self):
        super().setUp()
        self.root = self.temp / "LocalLow"
        self.first = self.runtime(name="first")
        self.second = self.runtime("ec", "second", name="second")

    def descriptor(self, folder, runtime, order):
        path = self.root / "Company" / folder / "session.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            json.dumps(
                {
                    "endpoint": f"https://127.0.0.1:{runtime.port}/",
                    "token": f"token-{folder}",
                    "product": "Game",
                    "tlsCertificateSha256": runtime.tls.identity.fingerprint,
                }
            ),
            encoding="utf-8",
        )
        # 수정 시각을 정해 둔다. order가 클수록 최근이다.
        harness.set_mtime(path, order)
        return path

    def remembered(self):
        """First Session으로 한 번 호출해 그 Session을 기억한 클라이언트."""

        self.descriptor("First", self.first, 1)
        client = host.DiscoveringRuntimeClient(self.root, "session.json", "Game")
        self.assertEqual(client.call("runtime.status", {}), {"ok": True, "who": "first"})
        self.settle(self.first)
        return client

    def test_changed_certificate_moves_the_call_to_a_newer_session_once(self):
        client = self.remembered()
        # 기억한 Session의 포트에서 다른 인증서를 가진 프로그램이 듣고, 새 Session이 생겼다.
        self.first.tls = Tls(tls_fixture.shared("ec", "third"))
        self.descriptor("Second", self.second, 2)

        result = client.call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "who": "second"})
        self.settle(self.first, 2)
        self.settle(self.second)
        self.assertEqual(self.first.requests[1:], [{"incomplete": b""}])
        [request] = self.second.requests
        self.assertIn((b"X-Game-Runtime-Token", b"token-Second"), request["headers"])

    def test_failed_handshake_moves_the_call_to_a_newer_session_once(self):
        client = self.remembered()
        self.first.refuse_handshake = Hangup(NOT_TLS)
        self.descriptor("Second", self.second, 2)

        result = client.call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "who": "second"})
        self.settle(self.first, 2)
        self.settle(self.second)
        self.assertEqual(len(self.first.requests), 1)
        self.assertEqual(len(self.second.requests), 1)

    def test_same_session_is_not_tried_twice(self):
        client = self.remembered()
        self.first.tls = Tls(tls_fixture.shared("ec", "third"))

        with self.assertRaises(urllib.error.URLError) as caught:
            client.call("runtime.status", {})

        self.assertEqual(str(caught.exception), CERTIFICATE)
        self.settle(self.first, 2)
        self.assertEqual(self.first.connections, 2)

    def test_handshake_timeout_is_not_sent_to_another_session(self):
        client = self.remembered()
        self.first.refuse_handshake = Stall()
        self.descriptor("Second", self.second, 2)

        with self.assertRaises(urllib.error.URLError) as caught:
            client.call("runtime.status", {}, timeout_seconds=0.4)

        self.assertEqual(str(caught.exception), TIMED_OUT)
        self.assertEqual(self.second.connections, 0)

    def test_failure_after_the_handshake_is_not_sent_to_another_session(self):
        client = self.remembered()
        self.first.reply = Garbage()
        self.descriptor("Second", self.second, 2)

        with self.assertRaises(OSError) as caught:
            client.call("runtime.status", {})

        self.assertEqual(str(caught.exception), BROKEN)
        self.assertEqual(self.second.connections, 0)


class NoSslTests(TlsCase):
    def test_python_without_ssl_serves_http_and_refuses_https(self):
        with patch.dict(sys.modules, {"ssl": None}):
            fresh = transport.load_fresh_host()
        self.assertIsNone(fresh.ssl)
        wire = self.wire()

        result = self.client("http://127.0.0.1:18761", module=fresh).call("runtime.status", {})

        self.assertEqual(result, {"ok": True, "result": {}})
        wire.forget()
        # 지문 칸을 먼저 본다. 모양이 맞으면 ssl이 없다는 문장이다.
        for pin, message in ((SOME_PIN, NO_SSL), ("short", PIN)):
            with self.subTest(pin=pin):
                client = self.client("https://127.0.0.1:18761", module=fresh, tlsCertificateSha256=pin)
                with self.assertRaises(ValueError) as caught:
                    client.call("runtime.status", {})
                self.assertEqual(str(caught.exception), message)
        self.assertEqual(wire.targets, [])


class ToolResultTests(TlsCase):
    def tools(self):
        path = self.temp / "tools.json"
        path.write_text(json.dumps(transport.MANIFEST), encoding="utf-8")
        return path

    def run_host(self, session, stdin):
        result = harness.run_to_exit(
            "python",
            ["--session-file", session, "--tools-file", self.tools()],
            harness.base_env(),
            self.temp,
            stdin,
        )
        self.assertEqual(result["exit"], 0)
        return result["stdout"]

    def test_tls_refusal_is_a_tool_error_and_the_host_keeps_answering(self):
        runtime = self.runtime()
        other = tls_fixture.shared("ec", "second").fingerprint
        mcp = host.McpHost(self.to(runtime, tlsCertificateSha256=other), transport.MANIFEST)

        answer = mcp.handle(CALL)

        self.assertEqual(
            answer["result"],
            {"content": [{"type": "text", "text": f"Runtime bridge error: {CERTIFICATE}"}], "isError": True},
        )
        self.assertEqual(mcp.handle({"jsonrpc": "2.0", "id": 2, "method": "ping"})["result"], {})

    def test_host_process_writes_the_same_lines_for_https_and_http(self):
        secure, plain = self.runtime("rsa"), self.plain()
        secure.reply = plain.reply = transport.reply(
            '{"ok":true,"result":{"name":"한글 \\ud83d\\ude00","n":7}}'.encode("utf-8")
        )
        stdin = b"".join(
            [
                harness.message("initialize", {"protocolVersion": "2025-03-26", "capabilities": {}}),
                harness.message("tools/list", request_id=2),
                harness.call("runtime_status", request_id=3),
                harness.call("runtime_status", {}, request_id=4),
                harness.message("ping", request_id=5),
            ]
        )

        over_tls = self.run_host(
            self.session(self.endpoint(secure), tlsCertificateSha256=secure.tls.identity.fingerprint), stdin
        )
        over_http = self.run_host(self.session(self.endpoint(plain)), stdin)

        self.assertEqual(over_tls, over_http)
        lines = over_tls.splitlines()
        self.assertEqual(len(lines), 5)
        self.assertIn(b'"isError":false', lines[2])
        self.settle(secure, 2)
        self.settle(plain, 2)
        self.assertEqual(without_port(secure.requests, secure.port), without_port(plain.requests, plain.port))

    def test_host_process_reports_a_wrong_fingerprint_and_keeps_answering(self):
        runtime = self.runtime()
        other = tls_fixture.shared("ec", "second").fingerprint
        session = self.session(self.endpoint(runtime), tlsCertificateSha256=other)

        written = self.run_host(session, harness.call("runtime_status") + harness.message("ping", request_id=2))

        refusal = {
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{"type": "text", "text": f"Runtime bridge error: {CERTIFICATE}"}],
                "isError": True,
            },
        }
        self.assertEqual(
            written.splitlines(),
            [
                json.dumps(refusal, separators=(",", ":")).encode("utf-8"),
                b'{"jsonrpc":"2.0","id":2,"result":{}}',
            ],
        )
        self.settle(runtime)
        self.assertEqual(runtime.requests, [{"incomplete": b""}])


if __name__ == "__main__":
    unittest.main()
