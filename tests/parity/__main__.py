"""개발용 실행기: `python -m parity` (tests 폴더에서).

단일 실행 파일의 답을 굳혀 둔 답(`expected_records.txt`)과 견준다.
`--freeze`는 이번 답을 새로 굳힌다. 굳힌 뒤에는 `git diff`로 바뀐 줄을 확인한다.
"""

from __future__ import annotations

import argparse
import sys

from .cases_boundary import check_expected
from .collect import collect, read_expected, write_expected
from .harness import differences


def main() -> int:
    parser = argparse.ArgumentParser(prog="parity")
    parser.add_argument("--only", help="이 글자가 이름에 들어간 묶음만 실행")
    parser.add_argument("--show", type=int, default=40, help="보여 줄 다름의 수")
    parser.add_argument("--width", type=int, default=600)
    parser.add_argument("--case", help="이 입력의 굳혀 둔 답과 이번 답을 그대로 출력")
    parser.add_argument("--freeze", action="store_true", help="이번 답을 굳혀 둔 답으로 쓴다")
    options = parser.parse_args()
    if options.freeze and options.only:
        parser.error("--freeze runs every input; do not combine it with --only")

    records, actual = collect(only=options.only)
    problems = check_expected(records) if any(case.startswith("boundary/") for case in records) else []
    print(f"boundary answers not as written: {len(problems)}")
    if options.freeze:
        write_expected(actual)
        print(f"froze {len(actual)} answers")
        return 1 if problems else 0
    expected = read_expected()
    if options.only:
        expected = {case: text for case, text in expected.items() if case in actual}
    if options.case:
        for case in actual:
            if options.case in case:
                print(case)
                print("  expected:", expected.get(case))
                print("  actual  :", actual[case])
        return 0
    found = differences(expected, actual, options.width)
    print(f"cases: {len(actual)}  differences: {len(found)}")
    for line in (problems + found)[: options.show]:
        sys.stdout.buffer.write((line + "\n").encode("utf-8", "backslashreplace"))
    return 1 if found or problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
