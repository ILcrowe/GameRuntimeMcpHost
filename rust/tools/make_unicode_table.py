"""src/pycompat/unicode_table.rs를 만든다. 기준 판인 Python 3.12로 실행한다.

    python rust/tools/make_unicode_table.py

Python Host와 같은 글자·같은 판정을 내려면 Python이 쓰는 유니코드 표가 필요하다.
Rust 표준 라이브러리의 표는 유니코드 판이 다르고 Python과 정의가 다른 것도 있어서 직접 뽑는다.

- NOT_PRINTABLE: `str.isprintable()`이 거짓인 구간. `repr()`이 이 문자를 `\\xNN`·`\\uNNNN`으로 쓴다.
- DECIMAL_ZEROS: 십진 숫자 묶음의 0. `int("١٢")`처럼 `int()`가 받는 숫자를 가린다.
- NFKC_URL_DELIMITERS: 정규화하면 `/ ? # @ :`가 나오는 문자. `urlsplit`이 호스트 자리에서 거절한다.
- SIMPLE_LOWER, CASED, EXTRA_CASES: `re.IGNORECASE`가 쓰는 대소문자 표. pathlib의 glob이 파일 이름을 이렇게 맞춘다.
- LOWER_*, UPPER_*, TITLE_*: `str.lower()`·`str.upper()`·`str.title()`이 문자 하나를 옮기는 값.
  한 글자로 옮겨 가는 것은 `*_RUNS`, 여러 글자로 옮겨 가는 것은 `*_MULTI`다.
- CASED_PROPERTY, CASE_IGNORABLE: `str.title()`이 낱말을 나누고 `str.lower()`가 낱말 끝의 Σ를 가릴 때 쓰는 성질.
"""

import _sre
import sys
import unicodedata
from pathlib import Path
from re import _casefix

if sys.version_info[:2] != (3, 12):
    raise SystemExit("run with Python 3.12 (the reference version)")

LIMIT = 0x110000
PYTHON_SPACES = {
    *range(0x09, 0x0E), *range(0x1C, 0x21), 0x85, 0xA0, 0x1680, *range(0x2000, 0x200B),
    0x2028, 0x2029, 0x202F, 0x205F, 0x3000,
}


def ranges_where(predicate):
    found = []
    start = None
    for code in range(LIMIT):
        hit = predicate(code)
        if hit and start is None:
            start = code
        if not hit and start is not None:
            found.append((start, code - 1))
            start = None
    if start is not None:
        found.append((start, LIMIT - 1))
    return found


def rows(items, per_row):
    lines = []
    for index in range(0, len(items), per_row):
        lines.append("    " + " ".join(items[index:index + per_row]))
    return lines


# pystr.rs의 is_space가 손으로 적은 목록과 같은지 확인한다.
assert {code for code in range(LIMIT) if chr(code).isspace()} == PYTHON_SPACES

not_printable = ranges_where(lambda code: not chr(code).isprintable())

decimal_zeros = [code for code in range(LIMIT) if unicodedata.decimal(chr(code), None) == 0]
for code in range(LIMIT):
    value = unicodedata.decimal(chr(code), None)
    if value is not None:
        assert code - value in decimal_zeros, hex(code)

nfkc_delimiters = [
    code
    for code in range(0x80, LIMIT)
    if not 0xD800 <= code <= 0xDFFF
    and any(mark in unicodedata.normalize("NFKC", chr(code)) for mark in "/?#@:")
]

def runs_of(pairs):
    """(문자, 옮겨 간 문자) 목록을 (시작, 끝, 간격, 더할 값)으로 묶는다. 시작부터 간격마다 있는 문자가 같은 값만큼 옮겨 간다."""

    runs = []
    index = 0
    while index < len(pairs):
        start, mapped = pairs[index]
        delta = mapped - start
        step = 0
        end = start
        cursor = index + 1
        while cursor < len(pairs):
            code, target = pairs[cursor]
            gap = code - end
            if target - code != delta or gap > 2 or (step and gap != step):
                break
            step = gap
            end = code
            cursor += 1
        runs.append((start, end, step or 1, delta))
        index = cursor
    rebuilt = {}
    for start, end, step, delta in runs:
        for code in range(start, end + 1, step):
            rebuilt[code] = code + delta
    assert rebuilt == dict(pairs)
    return runs


def full_mapping(convert):
    """문자 하나에 `convert`를 한 결과. (한 글자로 가는 것의 묶음, 여러 글자로 가는 것)"""

    single, multi = [], []
    for code in range(LIMIT):
        mapped = convert(chr(code))
        if mapped == chr(code):
            continue
        if len(mapped) == 1:
            single.append((code, ord(mapped)))
        else:
            multi.append((code, [ord(character) for character in mapped]))
    return runs_of(single), multi


lower_runs = runs_of(
    [(code, _sre.unicode_tolower(code)) for code in range(LIMIT) if _sre.unicode_tolower(code) != code]
)
full_lower = full_mapping(str.lower)
full_upper = full_mapping(str.upper)
full_title = full_mapping(str.title)

# Cased와 Case_Ignorable은 Python에 직접 묻는 길이 없어서 `title()`과 `lower()`의 동작으로 알아낸다.
assert "a\u03a3".lower() == "a\u03c2" and "1\u03a3".lower() == "1\u03c3"
assert "a\u03a31".lower() == "a\u03c21" and "a\u03a3a".lower() == "a\u03c3a"


def has_cased_property(code):
    # 앞 글자가 Cased이면 뒤따르는 a는 소문자로 남는다.
    return (chr(code) + "a").title()[-1] == "a"


def is_case_ignorable(code):
    if has_cased_property(code):
        # Σ 뒤: 건너뛰는 글자면 그 뒤의 1을 보고 낱말 끝으로 판정한다.
        return ("a\u03a3" + chr(code) + "1").lower()[1] == "\u03c2"
    # Σ 앞: 건너뛰는 글자면 그 앞의 a를 보고 낱말 끝으로 판정한다.
    return ("a" + chr(code) + "\u03a3").lower()[-1] == "\u03c2"


cased_property = ranges_where(has_cased_property)
case_ignorable = ranges_where(is_case_ignorable)
for mark in "'.:\u00ad\u0301":
    assert is_case_ignorable(ord(mark)), mark
for mark in "a1 -/":
    assert not is_case_ignorable(ord(mark)), mark


def mapping_lines(name, description, mapping):
    runs, multi = mapping
    return [
        "",
        "/// %s, for code points that map to one code point: `(first, last, step, delta)`." % description,
        "pub const %s_RUNS: [(u32, u32, u32, i32); %d] = [" % (name, len(runs)),
        *rows(["(0x%X, 0x%X, %d, %d)," % item for item in runs], 4),
        "];",
        "",
        "/// %s, for code points that map to several code points." % description,
        "pub const %s_MULTI: [(u32, &[u32]); %d] = [" % (name, len(multi)),
        *rows(["(0x%X, &[%s])," % (code, ", ".join("0x%X" % other for other in others)) for code, others in multi], 3),
        "];",
    ]


cased = ranges_where(_sre.unicode_iscased)
extra_cases = sorted(_casefix._EXTRA_CASES.items())

lines = [
    "// Generated by tools/make_unicode_table.py with Python %s (Unicode %s). Do not edit."
    % (".".join(map(str, sys.version_info[:3])), unicodedata.unidata_version),
    "",
    "/// Inclusive ranges of code points for which Python's `str.isprintable()` is false.",
    "pub const NOT_PRINTABLE: [(u32, u32); %d] = [" % len(not_printable),
    *rows(["(0x%X, 0x%X)," % item for item in not_printable], 6),
    "];",
    "",
    "/// Code points whose decimal digit value is 0. The nine code points after each are 1 to 9.",
    "pub const DECIMAL_ZEROS: [u32; %d] = [" % len(decimal_zeros),
    *rows(["0x%X," % item for item in decimal_zeros], 10),
    "];",
    "",
    "/// Code points whose NFKC form contains one of `/ ? # @ :`.",
    "pub const NFKC_URL_DELIMITERS: [u32; %d] = [" % len(nfkc_delimiters),
    *rows(["0x%X," % item for item in nfkc_delimiters], 10),
    "];",
    "",
    "/// Simple lowercase mapping as `(first, last, step, delta)`: every `step`-th code point",
    "/// from `first` to `last` maps to itself plus `delta`.",
    "pub const SIMPLE_LOWER: [(u32, u32, u32, i32); %d] = [" % len(lower_runs),
    *rows(["(0x%X, 0x%X, %d, %d)," % item for item in lower_runs], 4),
    "];",
    "",
    "/// Inclusive ranges of code points that have a simple lowercase or uppercase mapping.",
    "pub const CASED: [(u32, u32); %d] = [" % len(cased),
    *rows(["(0x%X, 0x%X)," % item for item in cased], 6),
    "];",
    "",
    "/// Lowercase code points that also match other lowercase code points when case is ignored.",
    "pub const EXTRA_CASES: [(u32, &[u32]); %d] = [" % len(extra_cases),
    *rows(
        ["(0x%X, &[%s])," % (code, ", ".join("0x%X" % other for other in others)) for code, others in extra_cases],
        3,
    ),
    "];",
    *mapping_lines("LOWER", "`str.lower()` of one code point", full_lower),
    *mapping_lines("UPPER", "`str.upper()` of one code point", full_upper),
    *mapping_lines("TITLE", "`str.title()` of one code point", full_title),
    "",
    "/// Inclusive ranges of code points with the Cased property.",
    "pub const CASED_PROPERTY: [(u32, u32); %d] = [" % len(cased_property),
    *rows(["(0x%X, 0x%X)," % item for item in cased_property], 6),
    "];",
    "",
    "/// Inclusive ranges of code points with the Case_Ignorable property.",
    "pub const CASE_IGNORABLE: [(u32, u32); %d] = [" % len(case_ignorable),
    *rows(["(0x%X, 0x%X)," % item for item in case_ignorable], 6),
    "];",
]
target = Path(__file__).resolve().parents[1] / "src" / "pycompat" / "unicode_table.rs"
target.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
print(
    len(not_printable), "not printable,", len(decimal_zeros), "zeros,", len(nfkc_delimiters), "delimiters,",
    len(lower_runs), "lower runs,", len(cased), "cased,", len(extra_cases), "extra cases,",
    [(len(runs), len(multi)) for runs, multi in (full_lower, full_upper, full_title)], "lower/upper/title,",
    len(cased_property), "cased property,", len(case_ignorable), "case ignorable ->", target,
)
