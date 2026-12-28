"""단일 실행 파일(`game-runtime-mcp-host.exe`)의 답이 굳혀 둔 답과 같은지 본다.

실행 파일을 실제 프로세스로 띄워 가짜 Runtime 앞에서 입력을 넣고, stdout에 쓴 바이트와
Runtime이 받은 요청이 `expected_records.txt`와 같은지 본다.

- 굳혀 둔 답은 0.6.0의 실행 파일이 낸 답이다. 그때 Python 3.12.0에서 돌린 Python Host의 답과
  대조해 맞춘 것이다(Python Host는 0.6.0 뒤에 저장소에서 뺐다).
- 답을 일부러 바꿨으면 `python -m parity --freeze`로 다시 굳히고 바뀐 줄을 확인한 뒤 커밋한다.
- 실행 파일이 없으면 건너뛴다. 위치는 `GAME_RUNTIME_MCP_HOST_EXE`로 바꿀 수 있고,
  기본값은 `rust/target/release/game-runtime-mcp-host.exe`다.
- `GAME_RUNTIME_MCP_PARITY_REQUIRED=1`이면 건너뛰는 대신 실패한다(CI용).
- 같은 검사가 `rust/tests/frozen_records.rs`에도 있다(`cargo test`). 입력을 바꿨으면
  `python -m parity.dump_cases`로 그쪽 입력 자료도 다시 떠낸다.
"""

from __future__ import annotations

import os
import sys
import unittest

from .cases_boundary import check_expected
from .collect import collect, read_expected
from .harness import EXE_ENV, REQUIRED_ENV, differences, native_executable

# 입력이 통째로 빠진 채 "다름 0건"이 되는 일을 막는 하한. 지금 묶음은 이보다 많다.
MINIMUM_CASES = 1200


def _enabled(name: str) -> bool:
    return os.environ.get(name, "").strip().lower() in {"1", "true", "yes", "on"}


def _show(lines: list[str], limit: int = 20) -> str:
    shown = "\n".join(line.encode("ascii", "backslashreplace").decode("ascii") for line in lines[:limit])
    more = len(lines) - limit
    return shown + (f"\n... and {more} more" if more > 0 else "")


class FrozenAnswersTest(unittest.TestCase):
    """기록은 한 번만 모으고 여러 검사가 함께 쓴다(전체 실행에 1분쯤 걸린다)."""

    records: dict = {}
    actual: dict = {}
    expected: dict = {}

    @classmethod
    def setUpClass(cls) -> None:
        def unavailable(reason: str) -> None:
            if _enabled(REQUIRED_ENV):
                raise AssertionError(f"{REQUIRED_ENV} is set but {reason}")
            raise unittest.SkipTest(reason)

        if sys.platform != "win32":
            unavailable("the native host is Windows-only")
        if native_executable() is None:
            unavailable(f"the native host is not built (set {EXE_ENV} or run cargo build --release in rust/)")
        cls.expected = read_expected()
        cls.records, cls.actual = collect()

    def test_every_input_ran(self) -> None:
        self.assertGreaterEqual(len(self.actual), MINIMUM_CASES)
        self.assertEqual(sorted(self.expected), sorted(self.actual))

    def test_same_answers(self) -> None:
        found = differences(self.expected, self.actual)
        self.assertEqual([], found, f"{len(found)} inputs answered differently:\n{_show(found)}")

    def test_boundary_answers_are_as_written(self) -> None:
        problems = check_expected(self.records)
        self.assertEqual([], problems, _show(problems))


if __name__ == "__main__":
    unittest.main()
