"""Python Host와 단일 실행 파일(`game-runtime-mcp-host.exe`)의 답을 대조한다.

두 구현을 실제 프로세스로 띄워 같은 폴더·같은 가짜 Runtime에서 같은 입력을 넣고,
stdout에 쓴 바이트와 Runtime이 받은 요청이 같은지 본다.

- 같아야 하는 기준은 Python 3.12.0에서 돌린 Python Host다. 다른 판에서는 건너뛴다.
- 실행 파일이 없으면 건너뛴다. 위치는 `GAME_RUNTIME_MCP_HOST_EXE`로 바꿀 수 있고,
  기본값은 `rust/target/release/game-runtime-mcp-host.exe`다.
- `GAME_RUNTIME_MCP_PARITY_REQUIRED=1`이면 건너뛰는 대신 실패한다(CI의 대조 작업용).
- `GAME_RUNTIME_MCP_PARITY_SELFCHECK=1`이면 Python Host끼리 대조해 대조 도구 자체를 확인한다.
"""

from __future__ import annotations

import os
import sys
import unittest

from .cases_boundary import check_expected
from .collect import collect
from .harness import EXE_ENV, REQUIRED_ENV, SELFCHECK_ENV, differences, native_executable
from .known_differences import KNOWN, check_known, split_known

BASELINE = (3, 12, 0)
# 입력이 통째로 빠진 채 "다름 0건"이 되는 일을 막는 하한. 지금 묶음은 이보다 많다.
MINIMUM_CASES = 1200


def _enabled(name: str) -> bool:
    return os.environ.get(name, "").strip().lower() in {"1", "true", "yes", "on"}


def _show(lines: list[str], limit: int = 20) -> str:
    shown = "\n".join(line.encode("ascii", "backslashreplace").decode("ascii") for line in lines[:limit])
    more = len(lines) - limit
    return shown + (f"\n... and {more} more" if more > 0 else "")


class ParityTest(unittest.TestCase):
    """기록은 한 번만 모으고 여러 검사가 함께 쓴다(전체 실행에 1분 반쯤 걸린다)."""

    selfcheck = False
    reference: dict = {}
    candidate: dict = {}

    @classmethod
    def setUpClass(cls) -> None:
        required = _enabled(REQUIRED_ENV)
        cls.selfcheck = _enabled(SELFCHECK_ENV)

        def unavailable(reason: str) -> None:
            if required:
                raise AssertionError(f"{REQUIRED_ENV} is set but {reason}")
            raise unittest.SkipTest(reason)

        if sys.platform != "win32":
            unavailable("the native host is Windows-only")
        if cls.selfcheck:
            other = "python:" + sys.executable
        else:
            if sys.version_info[:3] != BASELINE:
                unavailable(
                    "parity is defined against Python %d.%d.%d, not %s"
                    % (*BASELINE, sys.version.split()[0])
                )
            if native_executable() is None:
                unavailable(f"the native host is not built (set {EXE_ENV} or run cargo build --release in rust/)")
            other = "native"
        records = collect(["python", other])
        cls.reference, cls.candidate = records["python"], records[other]

    def test_every_input_ran(self) -> None:
        self.assertGreaterEqual(len(self.reference), MINIMUM_CASES)
        self.assertEqual(sorted(self.reference), sorted(self.candidate))

    def test_same_answers(self) -> None:
        found = differences(self.reference, self.candidate)
        if not self.selfcheck:
            found, _ = split_known(found)
        self.assertEqual([], found, f"{len(found)} inputs answered differently:\n{_show(found)}")

    def test_boundary_answers_are_as_written(self) -> None:
        for name, records in (("python", self.reference), ("candidate", self.candidate)):
            problems = check_expected(records)
            self.assertEqual([], problems, f"{name}:\n{_show(problems)}")

    def test_known_differences_are_as_written(self) -> None:
        if self.selfcheck:
            self.skipTest("known differences are between the two implementations")
        problems = check_known(self.reference, self.candidate)
        self.assertEqual([], problems, _show(problems))

    def test_known_differences_have_reasons(self) -> None:
        for case, known in KNOWN.items():
            self.assertTrue(known.reason.strip(), case)
            self.assertTrue(known.native, case)


if __name__ == "__main__":
    unittest.main()
