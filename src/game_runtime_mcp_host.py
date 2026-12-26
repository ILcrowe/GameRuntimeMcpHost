#!/usr/bin/env python3
"""MCP stdio proxy for token-authenticated localhost game runtime adapters."""

from __future__ import annotations

import argparse
import hashlib
import http.client
import ipaddress
import json
import math
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

try:
    import ssl
except ImportError:  # ssl 없이 빌드한 파이썬입니다. http 세션은 그대로 됩니다.
    ssl = None


MCP_PROTOCOL_VERSION = "2025-03-26"

# 호출 하나에서 Runtime으로부터 읽는 바이트의 상한입니다. 상태 줄·헤더·조각 틀도 셉니다.
MAX_RESPONSE_BYTES = 64 * 1024 * 1024

_SCHEME_MESSAGE = "Runtime endpoint must use the http or https scheme."
_HOST_MESSAGE = (
    "Runtime endpoint host must be a plain numeric loopback address "
    "(no user info, percent escapes or IPv6 zone)."
)
_PORT_MESSAGE = "Runtime endpoint port must be a number from 0 to 65535 written in plain digits."
_PIN_MESSAGE = (
    "Runtime session tlsCertificateSha256 must be 64 hexadecimal characters "
    "when the endpoint uses https."
)
_TLS_UNAVAILABLE_MESSAGE = "Runtime endpoint uses https but this Python has no ssl module."
_TLS_HANDSHAKE_MESSAGE = "Runtime endpoint TLS handshake failed."
_TLS_CERTIFICATE_MESSAGE = "Runtime endpoint certificate does not match tlsCertificateSha256."
_TLS_CONNECTION_MESSAGE = "Runtime endpoint TLS connection failed."
_PIN_PATTERN = re.compile("[0-9A-Fa-f]{64}")
_LONE_SURROGATE = re.compile("[\ud800-\udfff]")


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(
            req.full_url,
            code,
            "Runtime redirects are not allowed.",
            headers,
            fp,
        )


class _ResponseTooLarge(OSError):
    """Runtime 응답이 상한을 넘었습니다. Tool 결과의 `Runtime bridge error`로 나갑니다."""


def _response_too_large(limit: int) -> _ResponseTooLarge:
    return _ResponseTooLarge(f"Runtime response is larger than {limit} bytes.")


class _BoundedReader:
    """응답 스트림에서 꺼낸 바이트를 세고, 상한을 넘으면 오류를 냅니다.

    `http.client`가 응답을 읽을 때 쓰는 `read`·`readline`·`flush`·`close`만 둡니다.
    """

    def __init__(self, stream, limit: int):
        self._stream = stream
        self._limit = limit
        self._left = limit

    def _spend(self, count: int) -> None:
        self._left -= count
        if self._left < 0:
            raise _response_too_large(self._limit)

    def readline(self, size: int = -1) -> bytes:
        line = self._stream.readline(size)
        self._spend(len(line))
        return line

    def read(self, size: int | None = -1) -> bytes:
        if size is not None and size < -1:
            return self._stream.read(size)
        # 남은 양보다 한 바이트만 더 읽으면 넘었는지 알 수 있습니다.
        # 응답이 적어 둔 크기만큼의 메모리를 한 번에 잡지 않습니다.
        wanted = self._left + 1
        if size is not None and 0 <= size < wanted:
            wanted = size
        pieces = []
        while wanted > 0:
            piece = self._stream.read(min(wanted, 65536))
            if not piece:
                break
            pieces.append(piece)
            wanted -= len(piece)
        data = b"".join(pieces)
        self._spend(len(data))
        return data

    def flush(self) -> None:
        self._stream.flush()

    def close(self) -> None:
        self._stream.close()


class _BoundedResponse(http.client.HTTPResponse):
    """읽는 양에 상한이 있는 Runtime 응답입니다."""

    def __init__(self, sock, *args, **kwargs):
        super().__init__(sock, *args, **kwargs)
        self._runtime_limit = MAX_RESPONSE_BYTES
        self.fp = _BoundedReader(self.fp, self._runtime_limit)

    def read(self, amt=None):
        # 적어 둔 길이가 상한보다 크면 본문을 읽으러 가지 않습니다.
        if (
            self.fp is not None
            and isinstance(self.length, int)
            and self.length > self._runtime_limit
        ):
            raise _response_too_large(self._runtime_limit)
        return super().read(amt)


class _LoopbackConnection(http.client.HTTPConnection):
    """숫자 loopback 주소와 숫자로만 적은 포트에만 연결합니다.

    세션을 읽을 때의 검사는 주소에 적힌 호스트만 봅니다. 여기서는 실제로 연결할 대상을
    소켓을 열기 직전에 다시 확인합니다. 이름 풀이는 하지 않습니다.
    """

    response_class = _BoundedResponse

    def __init__(self, host, **kwargs):
        super().__init__(host, **kwargs)
        colon = host.rfind(":")
        self._port_text = host[colon + 1 :] if colon > host.rfind("]") else ""

    def connect(self):
        try:
            address = ipaddress.ip_address(self.host)
        except ValueError:
            raise ValueError(_HOST_MESSAGE) from None
        if address.version == 4:
            loopback = int(address) >> 24 == 127
        else:
            loopback = int(address) == 1 and address.scope_id is None
        if not loopback:
            raise ValueError(_HOST_MESSAGE)
        # `int()`는 `+8123`·`8_123`도 읽고, 65535를 넘는 수는 이름 풀이가 다른 포트로 감습니다.
        if not all(digit in "0123456789" for digit in self._port_text) or self.port > 65535:
            raise ValueError(_PORT_MESSAGE)
        super().connect()


class _TlsRejected(OSError):
    """TLS 연결이 맺어지지 않았거나 인증서가 지문과 달랐습니다. 요청은 한 바이트도 보내지 않았습니다."""


if ssl is not None:

    class _RuntimeTlsSocket(ssl.SSLSocket):
        """TLS가 맺어진 뒤의 읽기·쓰기 실패를 Python·OpenSSL 판과 무관한 결과로 바꿉니다.

        OpenSSL이 만든 오류 문구는 판마다 달라 그대로 내보내지 않습니다.
        """

        def recv_into(self, *args, **kwargs):
            try:
                return super().recv_into(*args, **kwargs)
            except ssl.SSLError:
                # 풀리지 않는 레코드나 TLS 경고입니다.
                raise OSError(_TLS_CONNECTION_MESSAGE) from None
            except OSError as error:
                if isinstance(error, TimeoutError) and error.errno is None:
                    raise TimeoutError("timed out") from None
                # 상대가 연결을 강제로 끊었습니다. Python 3.12까지는 이 경우가 종료 알림 없는 EOF와
                # 똑같이 0바이트로 오므로, 그 뒤 판에서도 응답이 거기서 끝난 것으로 봅니다.
                return 0

        def sendall(self, *args, **kwargs):
            try:
                return super().sendall(*args, **kwargs)
            except OSError as error:
                if isinstance(error, TimeoutError) and error.errno is None:
                    raise TimeoutError("timed out") from None
                raise OSError(_TLS_CONNECTION_MESSAGE) from None


def _tls_context():
    """상대를 인증서 지문으로만 확인하는 TLS 1.2 문맥을 만듭니다.

    인증 기관·이름·유효기간은 보지 않습니다. 상대가 맞는지는 `_secure_socket`이 확인합니다.
    조합은 ECDHE 키 교환과 AES-GCM만 제안하고, 재협상은 하지 않습니다.
    """

    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    context.set_ciphers("ECDHE+AESGCM")
    context.options |= ssl.OP_NO_RENEGOTIATION
    context.sslsocket_class = _RuntimeTlsSocket
    return context


def _secure_socket(sock, pin: str):
    """연결된 소켓을 TLS로 감싸고, 받은 인증서의 지문이 `pin`과 같을 때만 돌려줍니다.

    서버 이름(SNI)은 보내지 않습니다. 실패하면 소켓을 닫고 오류를 냅니다.
    이 함수가 돌아오기 전에는 토큰과 명령이 나가지 않습니다.
    """

    try:
        secured = _tls_context().wrap_socket(sock)
    except TimeoutError:
        raise TimeoutError("timed out") from None
    except OSError:
        raise _TlsRejected(_TLS_HANDSHAKE_MESSAGE) from None
    certificate = secured.getpeercert(binary_form=True)
    if not certificate or hashlib.sha256(certificate).hexdigest() != pin.lower():
        secured.close()
        raise _TlsRejected(_TLS_CERTIFICATE_MESSAGE)
    return secured


class _PinnedConnection(_LoopbackConnection):
    """`_LoopbackConnection`의 주소·포트 검사와 TCP 연결 뒤에 TLS 단계를 붙입니다."""

    default_port = 443

    def __init__(self, host, *, tls_certificate_sha256: str, **kwargs):
        super().__init__(host, **kwargs)
        self._pin = tls_certificate_sha256

    def connect(self):
        super().connect()
        self.sock = _secure_socket(self.sock, self._pin)


class _RuntimeHandler(urllib.request.HTTPHandler):
    """Runtime 요청을 여는 하나뿐인 처리기입니다. http와 https만 열고 프록시를 거치지 않습니다."""

    https_request = urllib.request.AbstractHTTPHandler.do_request_

    def http_open(self, req):
        # `Request.host`는 `%` 표기를 이미 푼 값이므로 적힌 그대로의 주소에서 확인합니다.
        if "%" in urllib.parse.urlsplit(req.full_url).netloc:
            raise ValueError(_HOST_MESSAGE)
        return self.do_open(_LoopbackConnection, req)

    def https_open(self, req):
        if "%" in urllib.parse.urlsplit(req.full_url).netloc:
            raise ValueError(_HOST_MESSAGE)
        # 지문이 없는 https는 상대를 확인할 방법이 없으므로 연결하지 않습니다.
        pin = getattr(req, "tls_certificate_sha256", None)
        if not isinstance(pin, str) or _PIN_PATTERN.fullmatch(pin) is None:
            raise ValueError(_PIN_MESSAGE)
        if ssl is None:
            raise ValueError(_TLS_UNAVAILABLE_MESSAGE)
        return self.do_open(_PinnedConnection, req, tls_certificate_sha256=pin)

    def unknown_open(self, req):
        raise ValueError(_SCHEME_MESSAGE)


def _build_runtime_opener() -> urllib.request.OpenerDirector:
    """Runtime 전용 opener를 만듭니다. 프록시·file·ftp·data 처리기는 넣지 않습니다."""

    opener = urllib.request.OpenerDirector()
    for handler in (
        _RuntimeHandler(),
        urllib.request.HTTPDefaultErrorHandler(),
        _NoRedirectHandler(),
        urllib.request.HTTPErrorProcessor(),
    ):
        opener.add_handler(handler)
    return opener


_RUNTIME_OPENER = _build_runtime_opener()


@dataclass(frozen=True)
class ToolRoute:
    name: str
    description: str
    command: str
    input_schema: dict[str, Any]


class ToolArgumentValidationError(ValueError):
    """MCP Tool 인자가 게시된 입력 Schema와 일치하지 않을 때 발생합니다."""


def _matches_json_type(value: Any, expected_type: str) -> bool:
    if expected_type == "object":
        return isinstance(value, dict)
    if expected_type == "array":
        return isinstance(value, list)
    if expected_type == "string":
        return isinstance(value, str)
    if expected_type == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if expected_type == "number":
        if isinstance(value, bool):
            return False
        if isinstance(value, int):
            return True
        return isinstance(value, float) and math.isfinite(value)
    if expected_type == "boolean":
        return isinstance(value, bool)
    if expected_type == "null":
        return value is None
    raise ToolArgumentValidationError(f"Unsupported schema type: {expected_type}")


_SCHEMA_KEYS = {
    "$id",
    "$schema",
    "additionalProperties",
    "anyOf",
    "default",
    "deprecated",
    "description",
    "enum",
    "examples",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "items",
    "maxItems",
    "maxLength",
    "maximum",
    "minItems",
    "minLength",
    "minimum",
    "properties",
    "readOnly",
    "required",
    "title",
    "type",
    "writeOnly",
}


def _validate_schema_definition(schema: dict[str, Any], path: str) -> None:
    if not isinstance(schema, dict):
        raise ValueError(f"{path} must be a JSON Schema object.")

    unknown_keys = sorted(set(schema) - _SCHEMA_KEYS)
    if unknown_keys:
        raise ValueError(
            f"{path} uses unsupported schema keyword(s): {', '.join(unknown_keys)}"
        )

    expected_type = schema.get("type")
    if expected_type is not None:
        expected_types = (
            expected_type
            if isinstance(expected_type, list)
            else [expected_type]
        )
        allowed_types = {
            "array",
            "boolean",
            "integer",
            "null",
            "number",
            "object",
            "string",
        }
        if (
            not expected_types
            or not all(isinstance(item, str) for item in expected_types)
            or not set(expected_types).issubset(allowed_types)
        ):
            raise ValueError(f"{path}.type is not supported.")

    properties = schema.get("properties")
    if properties is not None:
        if not isinstance(properties, dict):
            raise ValueError(f"{path}.properties must be an object.")
        for name, child_schema in properties.items():
            _validate_schema_definition(child_schema, f"{path}.properties.{name}")

    items = schema.get("items")
    if items is not None:
        _validate_schema_definition(items, f"{path}.items")

    required = schema.get("required")
    if required is not None and (
        not isinstance(required, list)
        or not all(isinstance(item, str) for item in required)
    ):
        raise ValueError(f"{path}.required must be an array of strings.")

    additional_properties = schema.get("additionalProperties")
    if (
        additional_properties is not None
        and not isinstance(additional_properties, (bool, dict))
    ):
        raise ValueError(
            f"{path}.additionalProperties must be a boolean or schema object."
        )
    if isinstance(additional_properties, dict):
        _validate_schema_definition(
            additional_properties,
            f"{path}.additionalProperties",
        )

    any_of = schema.get("anyOf")
    if any_of is not None:
        if not isinstance(any_of, list) or not any_of:
            raise ValueError(f"{path}.anyOf must be a non-empty array.")
        for index, child_schema in enumerate(any_of):
            _validate_schema_definition(
                child_schema,
                f"{path}.anyOf[{index}]",
            )

    enum = schema.get("enum")
    if enum is not None and not isinstance(enum, list):
        raise ValueError(f"{path}.enum must be an array.")


def _validate_json_value(value: Any, schema: dict[str, Any], path: str) -> None:
    if not isinstance(schema, dict):
        raise ToolArgumentValidationError(f"{path} schema must be an object.")

    expected_type = schema.get("type")
    if expected_type is not None:
        expected_types = (
            list(expected_type)
            if isinstance(expected_type, list)
            else [expected_type]
        )
        if not expected_types or not all(isinstance(item, str) for item in expected_types):
            raise ToolArgumentValidationError(f"{path} has an invalid schema type.")
        if not any(_matches_json_type(value, item) for item in expected_types):
            expected_text = " or ".join(expected_types)
            raise ToolArgumentValidationError(
                f"{path} must be {expected_text}; got {type(value).__name__}."
            )

    if "enum" in schema and value not in schema["enum"]:
        raise ToolArgumentValidationError(
            f"{path} must be one of {schema['enum']!r}."
        )

    if isinstance(value, str):
        minimum_length = schema.get("minLength")
        if minimum_length is not None and len(value) < int(minimum_length):
            raise ToolArgumentValidationError(
                f"{path} must contain at least {minimum_length} characters."
            )
        maximum_length = schema.get("maxLength")
        if maximum_length is not None and len(value) > int(maximum_length):
            raise ToolArgumentValidationError(
                f"{path} must contain at most {maximum_length} characters."
            )

    if (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and (isinstance(value, int) or math.isfinite(value))
    ):
        minimum = schema.get("minimum")
        if minimum is not None and value < minimum:
            raise ToolArgumentValidationError(
                f"{path} must be greater than or equal to {minimum}."
            )
        maximum = schema.get("maximum")
        if maximum is not None and value > maximum:
            raise ToolArgumentValidationError(
                f"{path} must be less than or equal to {maximum}."
            )
        exclusive_minimum = schema.get("exclusiveMinimum")
        if exclusive_minimum is not None and value <= exclusive_minimum:
            raise ToolArgumentValidationError(
                f"{path} must be greater than {exclusive_minimum}."
            )
        exclusive_maximum = schema.get("exclusiveMaximum")
        if exclusive_maximum is not None and value >= exclusive_maximum:
            raise ToolArgumentValidationError(
                f"{path} must be less than {exclusive_maximum}."
            )

    if isinstance(value, dict):
        required = schema.get("required", [])
        if not isinstance(required, list):
            raise ToolArgumentValidationError(f"{path}.required must be an array.")
        for name in required:
            if name not in value:
                raise ToolArgumentValidationError(f"{path}.{name} is required.")

        properties = schema.get("properties", {})
        if not isinstance(properties, dict):
            raise ToolArgumentValidationError(f"{path}.properties must be an object.")

        additional_properties = schema.get("additionalProperties", True)
        for name, child in value.items():
            child_path = f"{path}.{name}"
            child_schema = properties.get(name)
            if child_schema is not None:
                _validate_json_value(child, child_schema, child_path)
                continue
            if additional_properties is False:
                raise ToolArgumentValidationError(
                    f"{child_path} is not an allowed argument."
                )
            if isinstance(additional_properties, dict):
                _validate_json_value(child, additional_properties, child_path)

    if isinstance(value, list):
        minimum_items = schema.get("minItems")
        if minimum_items is not None and len(value) < int(minimum_items):
            raise ToolArgumentValidationError(
                f"{path} must contain at least {minimum_items} items."
            )
        maximum_items = schema.get("maxItems")
        if maximum_items is not None and len(value) > int(maximum_items):
            raise ToolArgumentValidationError(
                f"{path} must contain at most {maximum_items} items."
            )
        item_schema = schema.get("items")
        if isinstance(item_schema, dict):
            for index, item in enumerate(value):
                _validate_json_value(item, item_schema, f"{path}[{index}]")

    any_of = schema.get("anyOf")
    if any_of is not None:
        if not isinstance(any_of, list) or not any_of:
            raise ToolArgumentValidationError(f"{path}.anyOf must be a non-empty array.")
        branch_errors: list[str] = []
        for branch in any_of:
            try:
                _validate_json_value(value, branch, path)
                break
            except ToolArgumentValidationError as exc:
                branch_errors.append(str(exc))
        else:
            detail = " | ".join(branch_errors[:3])
            raise ToolArgumentValidationError(
                f"{path} must match at least one allowed shape: {detail}"
            )


def validate_tool_arguments(
    arguments: dict[str, Any], input_schema: dict[str, Any]
) -> None:
    """현재 Manifest가 사용하는 의존성 없는 JSON Schema 부분집합을 검사합니다."""

    _validate_json_value(arguments, input_schema, "arguments")


class RuntimeClient:
    def __init__(self, session_file: Path):
        self.session_file = session_file
        self.session_mtime_ns: int | None = None
        self.endpoint = ""
        self.token = ""
        self.token_header = ""
        self.tls_certificate_sha256: Any = None
        self._reload_session()

    def _reload_session(self) -> None:
        session = load_json(self.session_file)
        endpoint = str(session["endpoint"])
        parsed = urllib.parse.urlparse(endpoint)
        host = parsed.hostname
        if host is None or not ipaddress.ip_address(host).is_loopback:
            raise ValueError("Runtime endpoint must use a numeric loopback address.")

        rpc_path = str(session.get("rpcPath", "/rpc"))
        self.endpoint = endpoint.rstrip("/") + "/" + rpc_path.lstrip("/")
        self.token = str(session["token"])
        self.token_header = str(session.get("tokenHeader", "X-Game-Runtime-Token"))
        # https 세션에서만 쓰는 값입니다. 모양 검사는 연결을 여는 처리기가 합니다.
        self.tls_certificate_sha256 = session.get("tlsCertificateSha256")
        self.session_mtime_ns = self.session_file.stat().st_mtime_ns

    def _reload_session_if_changed(self) -> None:
        current_mtime_ns = self.session_file.stat().st_mtime_ns
        if current_mtime_ns != self.session_mtime_ns:
            self._reload_session()

    def call(self, command: str, payload: dict[str, Any], *, timeout_seconds: float = 12) -> dict[str, Any]:
        self._reload_session_if_changed()
        body = json.dumps(
            {"protocol": 1, "command": command, "payload": payload},
            separators=(",", ":"),
        ).encode("utf-8")
        request = urllib.request.Request(
            self.endpoint,
            data=body,
            headers={
                "Content-Type": "application/json",
                self.token_header: self.token,
            },
            method="POST",
        )
        request.tls_certificate_sha256 = self.tls_certificate_sha256
        with _RUNTIME_OPENER.open(request, timeout=timeout_seconds) as response:
            return json.loads(response.read().decode("utf-8"))


def _rejected_before_execution(error: BaseException) -> bool:
    """Runtime이 명령을 실행하지 않고 거절한 실패인지 확인합니다.

    연결 거부, TLS 연결 실패, 인증서 지문 불일치는 요청이 전달되지 않은 실패입니다.
    HTTP 401은 Runtime Adapter가 Session Token을 명령보다 먼저 확인하고 맞지 않을 때만
    돌려준다는 계약에 기대어 실행 전 거절로 봅니다.
    """

    if isinstance(error, urllib.error.HTTPError):
        return error.code == 401
    return isinstance(error, urllib.error.URLError) and isinstance(
        error.reason, (ConnectionRefusedError, _TlsRejected)
    )


def _discard(error: BaseException) -> None:
    """다시 던지지 않을 HTTP 오류의 응답을 닫습니다."""

    if isinstance(error, urllib.error.HTTPError):
        error.close()


class DiscoveringRuntimeClient:
    """Session Descriptor를 한 번 찾아 기억하고, 바뀌거나 호출이 실패하면 다시 찾습니다."""

    def __init__(
        self,
        local_low_root: Path,
        session_name: str,
        product: str | None,
        instance_id: str | None = None,
        role: str | None = None,
    ):
        self.local_low_root = local_low_root
        self.session_name = session_name
        self.product = product
        self.instance_id = instance_id
        self.role = role
        self.session_file: Path | None = None
        self.client: RuntimeClient | None = None
        self._selected_mtime_ns: int | None = None

    def _discover(self) -> RuntimeClient:
        session_file = discover_session_file(
            self.local_low_root,
            self.session_name,
            self.product,
            self.instance_id,
            self.role,
        )
        # 탐색이 이 파일을 읽은 뒤에 파일이 다시 쓰였을 수 있다. 이 파일을 다시 읽어 조건을 확인하고,
        # 그 확인 전부터 RuntimeClient가 읽은 뒤까지 수정 시각이 그대로일 때만 기억한다.
        # 확인 단계의 실패는 호출을 실패시키지 않는다. 확인하지 못한 것으로 두고 읽기는 RuntimeClient에 맡긴다.
        try:
            mtime_before_ns = session_file.stat().st_mtime_ns
        except OSError:
            mtime_before_ns = None
        confirmed = self._still_selected(session_file)
        client = RuntimeClient(session_file)
        self.session_file = session_file
        self.client = client
        # None이면 이번 호출에만 쓰고 기억하지 않는다.
        # RuntimeClient가 나중에 스스로 다시 읽어도 이 값은 바꾸지 않는다.
        self._selected_mtime_ns = (
            client.session_mtime_ns
            if confirmed and mtime_before_ns == client.session_mtime_ns
            else None
        )
        return client

    def _still_selected(self, session_file: Path) -> bool:
        """방금 고른 Descriptor 하나를 다시 읽어 선택 조건에 맞는지 확인합니다."""

        try:
            session = load_json(session_file)
        except (OSError, ValueError):
            return False
        return _descriptor_matches(
            session_file, session, self.product, self.instance_id, self.role
        )

    def _forget(self) -> None:
        self.session_file = None
        self.client = None
        self._selected_mtime_ns = None

    def _descriptor_unchanged(self, client: RuntimeClient) -> bool:
        try:
            return client.session_file.stat().st_mtime_ns == self._selected_mtime_ns
        except OSError:
            return False

    def _call_discovered(
        self,
        client: RuntimeClient,
        command: str,
        payload: dict[str, Any],
        timeout_seconds: float,
    ) -> dict[str, Any]:
        try:
            return client.call(command, payload, timeout_seconds=timeout_seconds)
        except Exception:
            self._forget()
            raise

    def call(self, command: str, payload: dict[str, Any], *, timeout_seconds: float = 12) -> dict[str, Any]:
        remembered = self.client
        if remembered is not None and not self._descriptor_unchanged(remembered):
            # Descriptor가 사라졌거나 다시 쓰였으면 선택 규칙을 처음부터 다시 적용한다.
            self._forget()
            remembered = None

        if remembered is None:
            return self._call_discovered(self._discover(), command, payload, timeout_seconds)

        try:
            return remembered.call(command, payload, timeout_seconds=timeout_seconds)
        except Exception as error:
            self._forget()
            if not _rejected_before_execution(error):
                # 명령이 실행됐을 수 있는 실패는 다시 보내지 않는다.
                raise
            rejection = error

        # 기억한 Session이 명령을 실행하지 않고 거절했다.
        # 같은 호출 안에서 다시 찾고, 다른 Session이 잡히면 한 번만 다시 보낸다.
        try:
            try:
                client = self._discover()
            except Exception:
                _discard(rejection)
                raise
            if (
                client.session_file == remembered.session_file
                and client.session_mtime_ns == remembered.session_mtime_ns
            ):
                # 방금 거절한 것과 같은 Session이면 같은 요청을 한 번 더 보내지 않는다.
                self._forget()
                raise rejection
            _discard(rejection)
            return self._call_discovered(client, command, payload, timeout_seconds)
        finally:
            # 거절 오류와 이 호출의 실행 프레임이 서로를 붙잡아, 열린 응답이 늦게 닫히지 않게 한다.
            del rejection


class McpHost:
    def __init__(self, client: RuntimeClient, manifest: dict[str, Any]):
        self.client = client
        self.server_name = str(manifest.get("serverName", "game-runtime-mcp"))
        self.server_version = str(manifest.get("serverVersion", "0.1.0"))
        self.routes = self._parse_routes(manifest)

    @staticmethod
    def _parse_routes(manifest: dict[str, Any]) -> dict[str, ToolRoute]:
        routes: dict[str, ToolRoute] = {}
        for item in manifest.get("tools", []):
            input_schema = item["inputSchema"]
            if not isinstance(input_schema, dict):
                raise ValueError(f"Tool inputSchema must be an object: {item['name']}")
            _validate_schema_definition(
                input_schema,
                f"tools[{item['name']}].inputSchema",
            )
            route = ToolRoute(
                name=str(item["name"]),
                description=str(item["description"]),
                command=str(item["command"]),
                input_schema=input_schema,
            )
            if route.name in routes:
                raise ValueError(f"Duplicate tool name: {route.name}")
            routes[route.name] = route
        if not routes:
            raise ValueError("Tool manifest must define at least one tool.")
        return routes

    def handle(self, message: dict[str, Any]) -> dict[str, Any] | None:
        request_id = message.get("id")
        method = message.get("method")
        if method == "initialize":
            return rpc_response(
                request_id,
                {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {
                        "name": self.server_name,
                        "version": self.server_version,
                    },
                },
            )
        if method == "ping":
            return rpc_response(request_id, {})
        if method == "tools/list":
            return rpc_response(
                request_id,
                {
                    "tools": [
                        {
                            "name": route.name,
                            "description": route.description,
                            "inputSchema": route.input_schema,
                        }
                        for route in self.routes.values()
                    ]
                },
            )
        if method == "tools/call":
            params = message.get("params", {})
            if not isinstance(params, dict):
                return rpc_response(
                    request_id,
                    error={"code": -32602, "message": "Tool call params must be an object."},
                )
            name = params.get("name")
            route = self.routes.get(name)
            if route is None:
                return rpc_response(
                    request_id,
                    error={"code": -32602, "message": f"Unknown tool: {name}"},
                )

            arguments = params.get("arguments", {})
            if arguments is None:
                arguments = {}
            if not isinstance(arguments, dict):
                return rpc_response(
                    request_id,
                    error={
                        "code": -32602,
                        "message": f"Arguments for tool '{name}' must be an object.",
                    },
                )
            try:
                validate_tool_arguments(arguments, route.input_schema)
            except ToolArgumentValidationError as exc:
                return rpc_response(
                    request_id,
                    error={
                        "code": -32602,
                        "message": f"Invalid arguments for tool '{name}': {exc}",
                    },
                )

            try:
                runtime_result = self.client.call(route.command, dict(arguments))
                return rpc_response(
                    request_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": json.dumps(runtime_result, ensure_ascii=False),
                            }
                        ],
                        "isError": not bool(runtime_result.get("ok", False)),
                    },
                )
            except (OSError, urllib.error.URLError, ValueError) as exc:
                return rpc_response(
                    request_id,
                    {
                        "content": [
                            {"type": "text", "text": f"Runtime bridge error: {exc}"}
                        ],
                        "isError": True,
                    },
                )
        if request_id is None:
            return None
        return rpc_response(
            request_id,
            error={"code": -32601, "message": f"Method not found: {method}"},
        )


def load_json(path: Path) -> dict[str, Any]:
    with path.open("r", encoding="utf-8-sig") as stream:
        value = json.load(stream)
    if not isinstance(value, dict):
        raise ValueError(f"Expected a JSON object: {path}")
    return value


def _session_search_patterns(session_name: str) -> list[str]:
    name = Path(session_name).name
    patterns = [name]
    if any(character in name for character in "*?[]"):
        return patterns

    suffix = Path(name).suffix
    stem = name[: -len(suffix)] if suffix else name
    suffixed = f"{stem}-*{suffix}"
    if suffixed != name:
        patterns.append(suffixed)
    return patterns


def _descriptor_matches(
    path: Path,
    session: dict[str, Any],
    product: str | None,
    instance_id: str | None,
    role: str | None,
) -> bool:
    """Descriptor 하나가 선택 조건(Product·Instance·Role)에 맞는지 확인합니다."""

    if product and str(session.get("product", "")) != product:
        return False

    if instance_id:
        descriptor_instance = str(session.get("instanceId", ""))
        suffix = Path(path.name).suffix
        file_stem = path.name[: -len(suffix)] if suffix else path.name
        expected_suffix = f"-{instance_id}"
        if (
            descriptor_instance != instance_id
            and not file_stem.endswith(expected_suffix)
        ):
            return False

    if role and str(session.get("role", "")) != role:
        return False

    return True


def _matching_descriptors(
    found: Iterable[Path],
    product: str | None,
    instance_id: str | None,
    role: str | None,
) -> list[Path]:
    """찾은 경로 중 읽을 수 있고 선택 조건에 맞는 Descriptor만 찾은 순서대로 남깁니다."""

    candidates: list[Path] = []
    seen: set[Path] = set()

    for path in found:
        resolved = path.resolve()
        if resolved in seen:
            continue
        seen.add(resolved)

        try:
            session = load_json(path)
        except (OSError, ValueError, json.JSONDecodeError):
            continue

        if not _descriptor_matches(path, session, product, instance_id, role):
            continue

        candidates.append(path)

    return candidates


def discover_session_file(
    local_low_root: Path,
    session_name: str,
    product: str | None,
    instance_id: str | None = None,
    role: str | None = None,
) -> Path:
    patterns = _session_search_patterns(session_name)

    # Unity의 Application.persistentDataPath는 LocalLow/<회사>/<제품>이다.
    # 그 바로 아래를 먼저 보고, 조건에 맞는 Descriptor가 거기에 없을 때만 전체를 훑는다.
    candidates = _matching_descriptors(
        (
            path
            for pattern in patterns
            for path in local_low_root.glob(f"*/*/{pattern}")
        ),
        product,
        instance_id,
        role,
    )
    if not candidates:
        candidates = _matching_descriptors(
            (path for pattern in patterns for path in local_low_root.rglob(pattern)),
            product,
            instance_id,
            role,
        )

    if not candidates:
        filters = []
        if product:
            filters.append(f"product={product!r}")
        if instance_id:
            filters.append(f"instance={instance_id!r}")
        if role:
            filters.append(f"role={role!r}")
        filter_text = f" ({', '.join(filters)})" if filters else ""
        raise FileNotFoundError(
            f"No runtime session matching '{session_name}'{filter_text} "
            f"was found under {local_low_root}."
        )

    return max(candidates, key=lambda item: item.stat().st_mtime_ns)


def rpc_response(
    request_id: Any,
    result: Any = None,
    error: dict[str, Any] | None = None,
) -> dict[str, Any]:
    message = {"jsonrpc": "2.0", "id": request_id}
    if error is None:
        message["result"] = result
    else:
        message["error"] = error
    return message


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--session-file",
        default=os.environ.get("GAME_RUNTIME_MCP_SESSION"),
    )
    parser.add_argument(
        "--session-name",
        default=os.environ.get(
            "GAME_RUNTIME_MCP_SESSION_NAME", "llm-conversation-lab-runtime-mcp.json"
        ),
    )
    parser.add_argument(
        "--session-product",
        default=os.environ.get("GAME_RUNTIME_MCP_SESSION_PRODUCT", "LLMConversationLab"),
    )
    parser.add_argument(
        "--session-instance",
        default=os.environ.get("GAME_RUNTIME_MCP_SESSION_INSTANCE"),
    )
    parser.add_argument(
        "--session-role",
        default=os.environ.get("GAME_RUNTIME_MCP_SESSION_ROLE"),
    )
    parser.add_argument(
        "--tools-file",
        default=os.environ.get("GAME_RUNTIME_MCP_TOOLS"),
        required="GAME_RUNTIME_MCP_TOOLS" not in os.environ,
    )
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    client = (
        RuntimeClient(Path(args.session_file).resolve())
        if args.session_file
        else DiscoveringRuntimeClient(
            Path.home() / "AppData" / "LocalLow",
            args.session_name,
            args.session_product or None,
            args.session_instance or None,
            args.session_role or None,
        )
    )
    host = McpHost(client, load_json(Path(args.tools_file).resolve()))

    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            output = host.handle(json.loads(line))
        except Exception as exc:
            output = rpc_response(None, error={"code": -32603, "message": str(exc)})
        if output is not None:
            line = json.dumps(output, ensure_ascii=False, separators=(",", ":"))
            # 짝 없는 서러게이트는 UTF-8로 쓸 수 없어 Host가 끝나므로 JSON escape로 적습니다.
            line = _LONE_SURROGATE.sub(lambda match: "\\u%04x" % ord(match.group()), line)
            sys.stdout.write(line + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
