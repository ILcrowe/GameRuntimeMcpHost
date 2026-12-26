"""대조 검사용 가짜 게임 Runtime.

소켓을 직접 다뤄 HTTP 라이브러리가 걸러 주는 것 없이 Host가 보낸 바이트를 그대로 기록하고,
정해 둔 바이트를 그대로 돌려준다. 깨진 응답·끊긴 응답·답하지 않는 응답도 만들 수 있다.
"""

from __future__ import annotations

import json
import socket
import struct
import threading
from typing import Callable, Union


class Stall:
    """요청을 받은 뒤 정해 둔 바이트만 보내고, Host가 끊을 때까지 연결을 붙잡고 있는다."""

    def __init__(self, prefix: bytes = b""):
        self.prefix = prefix


class Reset:
    """정해 둔 바이트만 보내고 연결을 강제로 끊는다(RST)."""

    def __init__(self, prefix: bytes = b""):
        self.prefix = prefix


Reply = Union[bytes, Stall, Reset, Callable[[dict], Union[bytes, Stall, Reset]]]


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


class FakeRuntime:
    """127.0.0.1 임의 포트에서 듣는 가짜 Runtime.

    `requests`에는 받은 요청이 순서대로 쌓인다. 응답은 `reply`로 정한다.
    `pause()`는 듣기를 멈춰 연결 거부가 나게 하고 `resume()`은 같은 포트로 다시 듣는다.
    """

    def __init__(self, name: str, address: str = "127.0.0.1"):
        self.name = name
        self.address = address
        self.requests: list[dict] = []
        self.reply: Reply = ok_reply(who=name)
        self._lock = threading.Lock()
        self._held: list[socket.socket] = []
        self._server: socket.socket | None = None
        self.port = 0
        self._listen(0)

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
        self.reply = ok_reply(who=self.name)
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
            request = self._read_request(connection)
            with self._lock:
                self.requests.append(request)
            reply = self.reply
            if callable(reply):
                reply = reply(request)
            if isinstance(reply, Stall):
                if reply.prefix:
                    connection.sendall(reply.prefix)
                with self._lock:
                    self._held.append(connection)
                return
            if isinstance(reply, Reset):
                if reply.prefix:
                    connection.sendall(reply.prefix)
                connection.setsockopt(
                    socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("hh", 1, 0)
                )
                connection.close()
                return
            if reply:
                # 보내는 제한 시간은 전체에 걸린다. 큰 응답을 Host가 다 읽기 전에 끊지 않도록 크기만큼 늘린다.
                connection.settimeout(20 + len(reply) / 200_000)
                connection.sendall(reply)
            # Host가 응답을 다 읽기 전에 끊기지 않도록 보낸 쪽만 닫고 상대가 닫기를 기다린다.
            try:
                connection.shutdown(socket.SHUT_WR)
                connection.settimeout(5)
                while connection.recv(65536):
                    pass
            except OSError:
                pass
            connection.close()
        except OSError:
            try:
                connection.close()
            except OSError:
                pass

    @staticmethod
    def _read_request(connection: socket.socket) -> dict:
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = connection.recv(65536)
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
            chunk = connection.recv(65536)
            if not chunk:
                break
            body += chunk
        return {"line": lines[0], "headers": headers, "body": body}


class DeadPort:
    """잡아 두기만 하고 듣지 않는 포트. 여기로 오는 연결은 거부된다."""

    def __init__(self):
        self._socket = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._socket.bind(("127.0.0.1", 0))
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
