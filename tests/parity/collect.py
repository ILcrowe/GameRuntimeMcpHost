"""입력 묶음을 구현별로 실행해 기록을 모은다."""

from __future__ import annotations

import shutil
import tempfile
from pathlib import Path

from . import cases_boundary, cases_native, cases_protocol, cases_runtime
from .fake_runtime import DeadPort, FakeRuntime
from .harness import Runner

GROUPS = (
    cases_protocol.GROUPS
    + cases_runtime.GROUPS
    + cases_boundary.GROUPS
    + cases_native.GROUPS
    + cases_runtime.SLOW_GROUPS
)


def collect(implementations: list[str], groups=None, only: str | None = None) -> dict[str, dict]:
    """구현마다 같은 폴더·같은 가짜 Runtime 포트에서 차례로 실행한 기록을 돌려준다.

    폴더와 포트가 같아야 경로·포트가 들어간 오류 문장까지 그대로 비교할 수 있다.
    """

    chosen = [
        group
        for group in (groups or GROUPS)
        if only is None or only in group.__name__
    ]
    work = Path(tempfile.mkdtemp(prefix="grmh-parity-")).resolve()
    runtimes = {name: FakeRuntime(name) for name in "ABC"}
    try:
        runtimes["V6"] = FakeRuntime("V6", "::1")
    except OSError:
        pass
    extras = {"dead": DeadPort()}
    records: dict[str, dict] = {}
    try:
        for implementation in implementations:
            runner = Runner(implementation, work, runtimes, extras)
            try:
                for group in chosen:
                    group(runner)
            finally:
                runner.close_hosts()
            records[implementation] = runner.records
    finally:
        for runtime in runtimes.values():
            runtime.close()
        extras["dead"].close()
        shutil.rmtree(work, ignore_errors=True)
    return records
