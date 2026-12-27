"""입력 묶음을 단일 실행 파일에 넣어 기록을 모으고, 굳혀 둔 답을 읽고 쓴다."""

from __future__ import annotations

import shutil
import tempfile
from pathlib import Path

from . import cases_boundary, cases_native, cases_protocol, cases_runtime
from .fake_runtime import DeadPort, FakeRuntime
from .harness import Runner, frozen

GROUPS = (
    cases_protocol.GROUPS
    + cases_runtime.GROUPS
    + cases_boundary.GROUPS
    + cases_native.GROUPS
    + cases_runtime.SLOW_GROUPS
)

EXPECTED = Path(__file__).with_name("expected_records.txt")

# 가짜 Runtime이 듣는 포트. 포트 번호가 답(오류 문장, Host 머리말)에 들어가므로 정해 둔다.
# 다른 프로그램이 이 포트를 쓰고 있으면 검사를 시작하지 못한다.
PORTS = {"A": 38611, "B": 38612, "C": 38613, "V6": 38614, "dead": 38615}


def collect(groups=None, only: str | None = None) -> tuple[dict[str, dict], dict[str, str]]:
    """입력 묶음을 실행해 (기록, 굳혀 둔 답과 견줄 글자 기록)을 돌려준다.

    폴더 이름과 포트가 늘 같아야 경로·포트가 들어간 오류 문장까지 그대로 견줄 수 있다.
    """

    chosen = [
        group
        for group in (groups or GROUPS)
        if only is None or only in group.__name__
    ]
    work = Path(tempfile.mkdtemp(prefix="grmh-parity-")).resolve()
    runtimes: dict[str, FakeRuntime] = {}
    extras: dict = {}
    try:
        for name in "ABC":
            runtimes[name] = FakeRuntime(name, port=PORTS[name])
        try:
            runtimes["V6"] = FakeRuntime("V6", "::1", port=PORTS["V6"])
        except OSError:
            pass
        extras["dead"] = DeadPort(PORTS["dead"])
        runner = Runner("native", work, runtimes, extras)
        try:
            for group in chosen:
                group(runner)
        finally:
            runner.close_hosts()
        return runner.records, frozen(runner.records, work)
    finally:
        for runtime in runtimes.values():
            runtime.close()
        if "dead" in extras:
            extras["dead"].close()
        shutil.rmtree(work, ignore_errors=True)


def read_expected() -> dict[str, str]:
    """굳혀 둔 답. 한 줄에 `입력 이름<TAB>기록`."""

    expected: dict[str, str] = {}
    with EXPECTED.open(encoding="utf-8") as stream:
        for line in stream:
            case, _, text = line.rstrip("\n").partition("\t")
            expected[case] = text
    return expected


def write_expected(records: dict[str, str]) -> None:
    with EXPECTED.open("w", encoding="utf-8", newline="\n") as stream:
        for case, text in records.items():
            stream.write(f"{case}\t{text}\n")
