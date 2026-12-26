"""개발용 실행기: `python -m parity --candidate <구현>` (tests 폴더에서).

`--candidate`는 `native`(단일 실행 파일), `python`, `python:<인터프리터 경로>` 중 하나다.
"""

from __future__ import annotations

import argparse
import sys

from .cases_boundary import check_expected
from .collect import collect
from .harness import differences
from .known_differences import check_known, split_known


def main() -> int:
    parser = argparse.ArgumentParser(prog="parity")
    parser.add_argument("--candidate", default="native")
    parser.add_argument("--only", help="이 글자가 이름에 들어간 묶음만 실행")
    parser.add_argument("--show", type=int, default=40, help="보여 줄 다름의 수")
    parser.add_argument("--width", type=int, default=600)
    parser.add_argument("--case", help="이 입력의 두 기록을 그대로 출력")
    parser.add_argument("--all", action="store_true", help="알고 두는 차이도 다름으로 보여 준다")
    options = parser.parse_args()

    records = collect(["python", options.candidate], only=options.only)
    reference, candidate = records["python"], records[options.candidate]
    if options.case:
        for case in reference:
            if options.case in case:
                print(case)
                print("  python:", reference[case])
                print("  other :", candidate.get(case))
        return 0
    found = differences(reference, candidate, options.width)
    problems: list[str] = []
    if not options.all and options.candidate == "native":
        found, known = split_known(found)
        print(f"known differences seen: {len(known)}")
        if options.only is None:
            problems = check_known(reference, candidate)
            print(f"known differences not as written: {len(problems)}")
    if any(case.startswith("boundary/") for case in reference):
        for name, records in (("python", reference), (options.candidate, candidate)):
            unexpected = [f"{name} {line}" for line in check_expected(records)]
            print(f"boundary answers not as written ({name}): {len(unexpected)}")
            problems += unexpected
    print(f"cases: {len(reference)}  differences: {len(found)}")
    for line in (problems + found)[: options.show]:
        sys.stdout.buffer.write((line + "\n").encode("utf-8", "backslashreplace"))
    return 1 if found or problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
