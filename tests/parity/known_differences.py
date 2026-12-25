"""두 구현이 일부러 다르게 답하는 입력.

여기에 없는 입력에서 답이 다르면 단일 실행 파일의 결함이다.
여기에 있는 입력은 답이 실제로 달라야 하고, 단일 실행 파일의 답이 적어 둔 것과 맞아야 한다.
같은 내용을 사람이 읽는 글로 적은 곳은 `NATIVE_HOST.ko.md`의 "알고 두는 차이"다.
"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Known:
    """알고 두는 차이 하나."""

    # 다르게 두는 이유.
    reason: str
    # 단일 실행 파일의 stdout에 들어 있어야 하는 바이트.
    native: tuple[bytes, ...]
    # 단일 실행 파일의 요청을 받아야 하는 가짜 Runtime 이름. 비어 있으면 아무 데도 보내지 않아야 한다.
    requests: tuple[str, ...] = ()
    # 환경에 따라 실행되지 않을 수 있는 입력(IPv6 loopback이 없는 기기 등).
    optional: bool = False


SCHEME = b"Runtime bridge error: Runtime endpoint must use the http scheme."
HOST = (
    b"Runtime bridge error: Runtime endpoint host must be a plain numeric loopback address"
    b" (no user info, percent escapes or IPv6 zone)."
)
PORT = b"Runtime bridge error: Runtime endpoint port must be a number from 0 to 65535 written in plain digits."
TOO_DEEP = b'"code":-32603,"message":"maximum recursion depth exceeded while decoding a JSON '

_NOT_HTTP = "단일 실행 파일은 http 주소로만 요청한다. Python Host는 urllib이 아는 다른 방식의 주소도 연다."
_NOT_LOOPBACK_TARGET = (
    "단일 실행 파일은 실제로 연결할 대상이 127.0.0.1·::1 숫자 주소일 때만 연결한다."
    " Python Host는 loopback 검사를 통과한 뒤 다른 글자가 섞인 이름으로 연결을 시도한다."
)
_PORT_FORM = (
    "단일 실행 파일은 0~65535를 숫자만으로 적은 포트만 받는다."
    " Python Host는 int()가 읽는 표기를 받고, 65535를 넘는 값은 운영체제가 잘라 낸 포트로 연결한다."
)
_DEPTH = (
    "단일 실행 파일은 JSON을 1,000단계까지 읽는다. Python 3.12.0은 약 1,497단계까지 읽는다."
    " 넘을 때의 오류 문장은 같지만, 그 깊이에 있던 값이 배열이냐 객체냐가 문장에 들어간다."
)
_RAW_BYTES = (
    "Python Host는 stdin의 잘못된 UTF-8 바이트(와 그 바이트를 가리키는 \\udc80~\\udcff)를 답에 날 바이트로 되쓴다."
    " 단일 실행 파일은 stdout을 올바른 UTF-8로 유지하려고 \\udcXX로 적는다."
)
_LONE_SURROGATE = (
    "답에 짝 없는 서러게이트가 들어가면 Python Host는 stdout에 쓰다가 종료한다(종료 코드 1)."
    " 단일 실행 파일은 \\udXXX로 적고 다음 메시지를 계속 처리한다."
)
_PROXY = (
    "단일 실행 파일은 프록시 설정을 쓰지 않고 loopback으로 직접 연결한다."
    " Python Host(urllib)는 http_proxy 환경 변수가 있으면 Session Token이 든 요청을 프록시로 보낸다."
)

# 입력 이름 -> 알고 두는 차이.
KNOWN: dict[str, Known] = {
    "native/scheme-https": Known(_NOT_HTTP, (SCHEME,)),
    "native/scheme-ftp": Known(_NOT_HTTP, (SCHEME,)),
    "native/scheme-file": Known(_NOT_HTTP + " file 주소는 로컬 파일을 Runtime 응답으로 읽는다.", (SCHEME,)),
    "native/scheme-data": Known(_NOT_HTTP + " data 주소는 주소에 적힌 글자를 Runtime 응답으로 읽는다.", (SCHEME,)),
    "native/host-user-info": Known(_NOT_LOOPBACK_TARGET, (HOST,)),
    "native/host-ipv6-zone": Known(_NOT_LOOPBACK_TARGET, (HOST,), optional=True),
    "native/port-above-65535": Known(_PORT_FORM, (PORT,)),
    "native/port-plus-sign": Known(_PORT_FORM, (PORT,)),
    "native/port-underscore": Known(_PORT_FORM, (PORT,)),
    "native/port-negative": Known(_PORT_FORM, (PORT,)),
    "native/port-4300-digits": Known(_PORT_FORM, (PORT,)),
    "native/nested-1200-id": Known(_DEPTH, (TOO_DEEP + b"array",)),
    "native/nested-1200-reply": Known(_DEPTH, (TOO_DEEP + b"array",), requests=("A",)),
    "native/nested-3000-mixed": Known(_DEPTH, (TOO_DEEP + b"object",)),
    "native/invalid-byte-echo": Known(_RAW_BYTES, (b'"id":"a\\udcffb"',)),
    "native/escaped-low-surrogate-echo": Known(_RAW_BYTES, (b'"id":"a\\udc80b"',)),
    "native/lone-surrogate-id": Known(_LONE_SURROGATE, (b'"id":"a\\ud800b"', b'"id":"after"')),
    "native/lone-surrogate-reply": Known(_LONE_SURROGATE, (b'a\\ud83db', b'"id":"after"'), requests=("A",)),
    "native/proxy-environment": Known(_PROXY, (b'"isError":false',), requests=("A",)),
}


def split_known(found: list[str]) -> tuple[list[str], list[str]]:
    """다름 목록을 (모르는 다름, 알고 두는 다름)으로 나눈다."""

    unknown, known = [], []
    for line in found:
        first = line.split("\n", 1)[0]
        case = first if "\n" in line else first.split(":", 1)[0]
        (known if case in KNOWN else unknown).append(line)
    return unknown, known


def _stdout(record: dict) -> bytes:
    written = record.get("stdout", b"")
    return written if isinstance(written, bytes) else b"".join(written)


def check_known(reference: dict, candidate: dict) -> list[str]:
    """알고 두는 차이가 적어 둔 대로인지 본다. 어긋난 것을 사람이 읽을 줄로 돌려준다.

    - 실제로 달라야 한다. 같아졌으면 이 목록과 문서에서 지워야 한다.
    - 단일 실행 파일의 답에 적어 둔 바이트가 있어야 한다.
    - 단일 실행 파일의 요청은 적어 둔 Runtime만 받아야 한다.
    """

    problems: list[str] = []
    for case, known in KNOWN.items():
        if case not in reference or case not in candidate:
            if not known.optional:
                problems.append(f"{case}: known difference was not run")
            continue
        if reference[case] == candidate[case]:
            problems.append(f"{case}: no longer differs; remove it from KNOWN and from NATIVE_HOST")
            continue
        written = _stdout(candidate[case])
        for expected in known.native:
            if expected not in written:
                problems.append(f"{case}: native stdout lacks {expected!r}; got {written[:300]!r}")
        received = tuple(sorted(candidate[case].get("requests", {})))
        if received != tuple(sorted(known.requests)):
            problems.append(f"{case}: native sent requests to {received}, expected {known.requests}")
    return problems
