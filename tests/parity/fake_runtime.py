"""대조 검사용 가짜 게임 Runtime.

소켓을 직접 다뤄 HTTP 라이브러리가 걸러 주는 것 없이 Host가 보낸 바이트를 그대로 기록하고,
정해 둔 바이트를 그대로 돌려준다. 깨진 응답·끊긴 응답·답하지 않는 응답도 만들 수 있다.
`Tls` 설정을 주면 같은 일을 TLS 위에서 한다.
"""

from __future__ import annotations

import json
import socket
import ssl
import struct
import tempfile
import threading
from pathlib import Path
from typing import Callable, Union

# 길이 32바이트라고 적은 application data 레코드. 내용이 암호문이 아니라 받는 쪽에서 풀리지 않는다.
BAD_RECORD = b"\x17\x03\x03\x00\x20" + bytes(32)


class Stall:
    """요청을 받은 뒤 정해 둔 바이트만 보내고, Host가 끊을 때까지 연결을 붙잡고 있는다."""

    def __init__(self, prefix: bytes = b""):
        self.prefix = prefix


class Reset:
    """정해 둔 바이트만 보내고 연결을 강제로 끊는다(RST)."""

    def __init__(self, prefix: bytes = b""):
        self.prefix = prefix


class Hangup:
    """정해 둔 바이트만 보내고 연결을 닫는다. TLS에서는 종료 알림(close_notify) 없이 닫는다."""

    def __init__(self, prefix: bytes = b""):
        self.prefix = prefix


class Garbage:
    """정해 둔 바이트를 TLS로 보낸 뒤, TLS 레코드로 풀리지 않는 바이트를 그대로 보내고 닫는다."""

    def __init__(self, prefix: bytes = b"", raw: bytes = BAD_RECORD):
        self.prefix = prefix
        self.raw = raw


Reply = Union[bytes, Stall, Reset, Hangup, Garbage, Callable[[dict], Union[bytes, Stall, Reset, Hangup, Garbage]]]


def http_reply(
    body: bytes | str,
    status: str = "200 OK",
    extra: str = "",
    length: int | None = None,
) -> bytes:
    """길이를 적은 HTTP/1.1 응답 바이트를 만든다. length를 주면 본문 길이와 다르게 적을 수 있다."""

    data = body if isinstance(body, bytes) else body.encode("utf-8")
    declared = len(data) if length is None else length
    head = f"HTTP/1.1 {status}\r\nContent-Length: {declared}\r\n{extra}\r\n"
    return head.encode("latin-1") + data


def ok_reply(**fields) -> bytes:
    """`{"ok": true, ...}` 응답."""

    body = {"ok": True}
    body.update(fields)
    return http_reply(json.dumps(body, ensure_ascii=False))


class Tls:
    """가짜 Runtime이 TLS로 듣는 방법.

    `identity`는 `tls_fixture`가 만든 인증서와 키다. `ciphers`·`minimum`·`maximum`으로 서버가 받는
    조합과 판을 좁힌다. 조합은 적은 순서대로 서버가 고른다. `record_size`를 주면 응답을 그 크기의
    레코드로 나눠 보내고, `client_certificate`는 클라이언트 인증서를 `optional`(달라고만 한다) 또는
    `required`(없으면 끊는다)로 요구한다.
    """

    def __init__(
        self,
        identity,
        *,
        ciphers: str | None = None,
        minimum: ssl.TLSVersion | None = None,
        maximum: ssl.TLSVersion | None = None,
        record_size: int | None = None,
        client_certificate: str | None = None,
    ):
        self.identity = identity
        self.record_size = record_size
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        # 인증서와 키는 파일로만 읽힌다. 읽자마자 지운다.
        with tempfile.TemporaryDirectory() as folder:
            certificate = Path(folder) / "certificate.pem"
            key = Path(folder) / "key.pem"
            certificate.write_text(identity.certificate_pem, encoding="ascii")
            key.write_text(identity.private_key_pem, encoding="ascii")
            context.load_cert_chain(str(certificate), str(key))
        context.options |= ssl.OP_CIPHER_SERVER_PREFERENCE
        if ciphers is not None:
            context.set_ciphers(ciphers)
        if minimum is not None:
            context.minimum_version = minimum
        if maximum is not None:
            context.maximum_version = maximum
        if client_certificate is not None:
            context.verify_mode = {"optional": ssl.CERT_OPTIONAL, "required": ssl.CERT_REQUIRED}[client_certificate]
        self.context = context


class FakeRuntime:
    """127.0.0.1 임의 포트에서 듣는 가짜 Runtime.

    `requests`에는 받은 요청이 순서대로 쌓인다. 응답은 `reply`로 정한다.
    `pause()`는 듣기를 멈춰 연결 거부가 나게 하고 `resume()`은 같은 포트로 다시 듣는다.

    `tls`가 있으면 TLS로 듣는다. `connections`는 받은 TCP 연결 수, `served`는 그중 처리를 마친 수,
    `handshakes`는 맺어진 TLS 연결의 (판, 조합 이름)이다. `refuse_handshake`를 두면 TLS 연결을 맺지 않고
    상대가 보낸 첫 레코드를 `hellos`에 적은 뒤 그 값(`Stall`·`Reset`·`Hangup`)대로 하고,
    `refuse_request`를 두면 연결을 맺은 뒤 요청을 읽지 않고 그 값대로 한다.
    """

    def __init__(self, name: str, address: str = "127.0.0.1", tls: Tls | None = None, port: int = 0):
        self.name = name
        self.address = address
        self.requests: list[dict] = []
        self.reply: Reply = ok_reply(who=name)
        self.tls = tls
        self.refuse_handshake: Stall | Reset | Hangup | None = None
        self.refuse_request: Stall | Reset | Hangup | None = None
        self.connections = 0
        self.served = 0
        self.handshakes: list[tuple[str, str]] = []
        self.hellos: list[bytes] = []
        self._initial_tls = tls
        self._lock = threading.Lock()
        self._held: list[socket.socket] = []
        self._server: socket.socket | None = None
        self.port = 0
        self._listen(port)

    # 듣기 ---------------------------------------------------------------------------------

    def _listen(self, port: int) -> None:
        family = socket.AF_INET6 if ":" in self.address else socket.AF_INET
        server = socket.socket(family, socket.SOCK_STREAM)
        server.bind((self.address, port))
        server.listen(32)
        self._server = server
        self.port = server.getsockname()[1]
        threading.Thread(target=self._accept_loop, args=(server,), daemon=True).start()

    def pause(self) -> None:
        """듣기를 멈춘다. 이 포트로 오는 연결은 거부된다."""

        if self._server is not None:
            self._server.close()
            self._server = None

    def resume(self) -> None:
        """같은 포트로 다시 듣는다."""

        if self._server is None:
            self._listen(self.port)

    def close(self) -> None:
        self.pause()
        self.release()

    def release(self) -> None:
        """붙잡고 있던 연결을 놓는다."""

        with self._lock:
            held, self._held = self._held, []
        for connection in held:
            try:
                connection.close()
            except OSError:
                pass

    def reset(self) -> None:
        """기록과 응답을 처음 상태로 돌린다."""

        self.release()
        with self._lock:
            self.requests = []
            self.connections = 0
            self.served = 0
            self.handshakes = []
            self.hellos = []
        self.reply = ok_reply(who=self.name)
        self.tls = self._initial_tls
        self.refuse_handshake = None
        self.refuse_request = None
        self.resume()

    # 처리 ---------------------------------------------------------------------------------

    def _accept_loop(self, server: socket.socket) -> None:
        while True:
            try:
                connection, _ = server.accept()
            except OSError:
                return
            threading.Thread(
                target=self._serve, args=(connection,), daemon=True
            ).start()

    def _serve(self, connection: socket.socket) -> None:
        try:
            connection.settimeout(20)
            with self._lock:
                self.connections += 1
            tls = self.tls
            if tls is not None:
                connection = self._secure(connection, tls)
                if connection is None:
                    return
            if self.refuse_request is not None:
                self._turn_away(connection, self.refuse_request)
                return
            # TLS를 맺은 뒤 끊는 방식(FIN·RST)은 구현마다 다를 수 있어, 거기까지 받은 것을 같은 기록으로 둔다.
            request = self._read_request(connection, tolerant=tls is not None)
            with self._lock:
                self.requests.append(request)
            reply = self.reply
            if callable(reply):
                reply = reply(request)
            if isinstance(reply, Stall):
                self._send(connection, reply.prefix, tls)
                with self._lock:
                    self._held.append(connection)
                return
            if isinstance(reply, Reset):
                self._send(connection, reply.prefix, tls)
                self._abort(connection)
                return
            if isinstance(reply, Hangup):
                self._send(connection, reply.prefix, tls)
                # TLS 소켓의 shutdown은 종료 알림을 보내지 않는다.
                self._finish(connection)
                return
            if isinstance(reply, Garbage):
                self._send(connection, reply.prefix, tls)
                if tls is not None:
                    connection = socket.socket(fileno=connection.detach())
                    connection.settimeout(20)
                connection.sendall(reply.raw)
                self._finish(connection)
                return
            if reply:
                # 보내는 제한 시간은 전체에 걸린다. 큰 응답을 Host가 다 읽기 전에 끊지 않도록 크기만큼 늘린다.
                connection.settimeout(20 + len(reply) / 200_000)
                self._send(connection, reply, tls)
            if tls is not None:
                # 종료 알림을 보낸다. 상대가 알림 없이 닫으면 오류가 나지만 보낸 쪽 일은 끝났다.
                try:
                    connection.unwrap()
                except (OSError, ValueError):
                    pass
            self._finish(connection)
        except OSError:
            try:
                connection.close()
            except OSError:
                pass
        finally:
            with self._lock:
                self.served += 1

    def _secure(self, connection: socket.socket, tls: Tls) -> socket.socket | None:
        """TLS 연결을 맺는다. 맺지 않거나 맺지 못하면 연결을 정리하고 None을 돌려준다."""

        if self.refuse_handshake is not None:
            hello = self._read_record(connection)
            with self._lock:
                self.hellos.append(hello)
            self._turn_away(connection, self.refuse_handshake)
            return None
        try:
            secured = tls.context.wrap_socket(connection, server_side=True)
        except OSError:
            # 맺지 못한 연결은 요청으로 적지 않는다. 소켓은 wrap_socket이 닫았다.
            return None
        with self._lock:
            self.handshakes.append((secured.version(), secured.cipher()[0]))
        return secured

    def _turn_away(self, connection: socket.socket, how: Stall | Reset | Hangup) -> None:
        if how.prefix:
            connection.sendall(how.prefix)
        if isinstance(how, Stall):
            with self._lock:
                self._held.append(connection)
        elif isinstance(how, Reset):
            self._abort(connection)
        else:
            self._finish(connection)

    @staticmethod
    def _send(connection: socket.socket, data: bytes, tls: Tls | None) -> None:
        size = tls.record_size if tls is not None else None
        if not size:
            if data:
                connection.sendall(data)
            return
        for start in range(0, len(data), size):
            connection.sendall(data[start : start + size])

    @staticmethod
    def _abort(connection: socket.socket) -> None:
        connection.setsockopt(
            socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("hh", 1, 0)
        )
        connection.close()

    @staticmethod
    def _finish(connection: socket.socket) -> None:
        # Host가 응답을 다 읽기 전에 끊기지 않도록 보낸 쪽만 닫고 상대가 닫기를 기다린다.
        try:
            connection.shutdown(socket.SHUT_WR)
            connection.settimeout(5)
            while connection.recv(65536):
                pass
        except OSError:
            pass
        connection.close()

    @staticmethod
    def _read_record(connection: socket.socket) -> bytes:
        """상대가 처음 보낸 TLS 레코드 하나를 읽는다. 레코드가 아니면 받은 만큼만 돌려준다."""

        data = b""
        while len(data) < 5 or (data[0] == 0x16 and len(data) < 5 + int.from_bytes(data[3:5], "big")):
            chunk = connection.recv(65536)
            if not chunk:
                break
            data += chunk
        return data

    @staticmethod
    def _read_request(connection: socket.socket, tolerant: bool = False) -> dict:
        def receive() -> bytes:
            try:
                return connection.recv(65536)
            except OSError:
                if not tolerant:
                    raise
                return b""

        data = b""
        while b"\r\n\r\n" not in data:
            chunk = receive()
            if not chunk:
                return {"incomplete": data}
            data += chunk
        head, _, body = data.partition(b"\r\n\r\n")
        lines = head.split(b"\r\n")
        headers: list[tuple[bytes, bytes]] = []
        length = 0
        for line in lines[1:]:
            name, _, value = line.partition(b":")
            value = value.strip()
            if name.lower() == b"content-length" and value.isdigit():
                length = int(value)
            headers.append((name, value))
        while len(body) < length:
            chunk = receive()
            if not chunk:
                break
            body += chunk
        return {"line": lines[0], "headers": headers, "body": body}


def client_hello(record: bytes) -> dict:
    """ClientHello 레코드에서 제안한 판, 조합, 압축 방법, 확장을 읽는다."""

    if len(record) < 10 or record[0] != 0x16 or record[5] != 0x01:
        raise ValueError(f"not a ClientHello: {record[:16].hex()}")
    body = record[9 : 5 + int.from_bytes(record[3:5], "big")]
    version = int.from_bytes(body[:2], "big")
    at = 2 + 32
    at += 1 + body[at]
    size = int.from_bytes(body[at : at + 2], "big")
    suites = [int.from_bytes(body[at + 2 + n : at + 4 + n], "big") for n in range(0, size, 2)]
    at += 2 + size
    compression = list(body[at + 1 : at + 1 + body[at]])
    at += 1 + body[at]
    extensions: dict[int, bytes] = {}
    end = at + 2 + int.from_bytes(body[at : at + 2], "big")
    at += 2
    while at < end:
        kind = int.from_bytes(body[at : at + 2], "big")
        size = int.from_bytes(body[at + 2 : at + 4], "big")
        extensions[kind] = body[at + 4 : at + 4 + size]
        at += 4 + size
    return {"version": version, "suites": suites, "compression": compression, "extensions": extensions}


class DeadPort:
    """잡아 두기만 하고 듣지 않는 포트. 여기로 오는 연결은 거부된다."""

    def __init__(self, port: int = 0):
        self._socket = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._socket.bind(("127.0.0.1", port))
        self.port = self._socket.getsockname()[1]

    def close(self) -> None:
        self._socket.close()


def comparable_request(request: dict) -> dict:
    """구현 이름이 들어가는 User-Agent 값만 가린 요청. 나머지는 바이트 그대로 비교한다."""

    if "incomplete" in request:
        return request
    return {
        "line": request["line"],
        "headers": [
            (name, b"<user-agent>" if name.lower() == b"user-agent" else value)
            for name, value in request["headers"]
        ],
        "body": request["body"],
    }
