"""두 구현이 일부러 다르게 답하는 입력.

여기에 없는 입력에서 답이 다르면 단일 실행 파일의 결함이다.
여기에 있는 입력은 답이 실제로 달라야 하고, 단일 실행 파일의 답이 적어 둔 것과 맞아야 한다.
같은 내용을 사람이 읽는 글로 적은 곳은 `docs/NATIVE_HOST.ko.md`의 "알고 두는 차이"다.
"""

from __future__ import annotations

from dataclasses import dataclass

from .harness import stdout_of


@dataclass(frozen=True)
class Known:
    """알고 두는 차이 하나."""

    # 다르게 두는 이유.
    reason: str
    # 단일 실행 파일의 stdout에 들어 있어야 하는 바이트.
    native: tuple[bytes, ...]
    # 단일 실행 파일의 요청을 받아야 하는 가짜 Runtime 이름. 비어 있으면 아무 데도 보내지 않아야 한다.
    requests: tuple[str, ...] = ()


TOO_DEEP = b'"code":-32603,"message":"maximum recursion depth exceeded while decoding a JSON '

_DEPTH = (
    "단일 실행 파일은 JSON을 1,000단계까지 읽는다. Python 3.12.0은 약 1,497단계까지 읽는다."
    " 넘을 때의 오류 문장은 같지만, 그 깊이에 있던 값이 배열이냐 객체냐가 문장에 들어간다."
)

_IMAGE = (
    "단일 실행 파일은 Runtime 답의 result에 든 PNG(mimeType이 image/png이고 base64가 있음)를 MCP 그림으로 덧붙이고"
    " 글에서는 base64를 뺀다. Python Host는 답을 글 하나로만 돌려준다."
)

# 입력 이름 -> 알고 두는 차이.
KNOWN: dict[str, Known] = {
    "native/nested-1200-id": Known(_DEPTH, (TOO_DEEP + b"array",)),
    "native/nested-1200-reply": Known(_DEPTH, (TOO_DEEP + b"array",), requests=("A",)),
    "native/nested-3000-mixed": Known(_DEPTH, (TOO_DEEP + b"object",)),
    "native/image-inline": Known(
        _IMAGE,
        (
            rb'"text":"{\"ok\": true, \"result\": {\"mimeType\": \"image/png\", \"width\": 1}}"}',
            b'{"type":"image","data":"iVBORw0KGgoAAAAASUVORK5CYII=","mimeType":"image/png"}],"isError":false',
        ),
        requests=("A",),
    ),
}


def split_known(found: list[str]) -> tuple[list[str], list[str]]:
    """다름 목록을 (모르는 다름, 알고 두는 다름)으로 나눈다."""

    unknown, known = [], []
    for line in found:
        first = line.split("\n", 1)[0]
        case = first if "\n" in line else first.split(":", 1)[0]
        (known if case in KNOWN else unknown).append(line)
    return unknown, known


def check_known(reference: dict, candidate: dict) -> list[str]:
    """알고 두는 차이가 적어 둔 대로인지 본다. 어긋난 것을 사람이 읽을 줄로 돌려준다.

    - 실제로 달라야 한다. 같아졌으면 이 목록과 문서에서 지워야 한다.
    - 단일 실행 파일의 답에 적어 둔 바이트가 있어야 한다.
    - 단일 실행 파일의 요청은 적어 둔 Runtime만 받아야 한다.
    """

    problems: list[str] = []
    for case, known in KNOWN.items():
        if case not in reference or case not in candidate:
            problems.append(f"{case}: known difference was not run")
            continue
        if reference[case] == candidate[case]:
            problems.append(f"{case}: no longer differs; remove it from KNOWN and from NATIVE_HOST")
            continue
        written = stdout_of(candidate[case])
        for expected in known.native:
            if expected not in written:
                problems.append(f"{case}: native stdout lacks {expected!r}; got {written[:300]!r}")
        received = tuple(sorted(candidate[case].get("requests", {})))
        if received != tuple(sorted(known.requests)):
            problems.append(f"{case}: native sent requests to {received}, expected {known.requests}")
    return problems
