"""testdata/python312_vectors.txt를 만든다. 기준 판인 Python 3.12로 실행한다.

    python rust/tools/make_test_vectors.py [--scale N]

`--scale`은 무작위 입력의 수를 N배로 늘린다. 저장소에 두는 표는 기본값(1)으로 만든 것이다.

Rust 단위 테스트가 견주는 정답 표다. 입력을 Python 표준 라이브러리에 넣어 나온 값을 그대로 적는다.
한 줄이 한 건이고 칸은 탭으로 나눈다. 글자는 코드 포인트(16진수)를 빈칸으로 이어 적고 빈 글자는 `-`다.

- fnmatch 패턴 이름 0|1: `re.compile(fnmatch.translate(패턴), re.IGNORECASE).match(이름)`
- path 입력 str name stem suffix: `PureWindowsPath(입력)`과 Host가 이름에서 확장자를 떼는 방식
- home USERPROFILE HOMEDRIVE HOMEPATH 결과: `Path.home() / "AppData" / "LocalLow"` (`!`는 RuntimeError)
- normpath 입력 결과: `ntpath.normpath(입력)`
- endpoint 입력 결과: Host가 Descriptor의 endpoint에 하는 검사(`ok` 또는 ValueError 문장)
- request 주소 type host selector full_url: `urllib.request.Request(주소)`(`!` 뒤는 ValueError 문장, host는 `%` 풀이 전)
- redirect 주소 scheme 다시-이은-주소: Redirect 처리가 Location을 다시 잇고 `quote`한 값(`!` 뒤는 ValueError 문장)
- case 입력 lower upper capitalize title: `str`의 대소문자 바꾸기
"""

import fnmatch
import ipaddress
import ntpath
import os
import random
import re
import string
import sys
import urllib.parse
import urllib.request
from pathlib import Path, PureWindowsPath

if sys.version_info[:2] != (3, 12) or os.name != "nt":
    raise SystemExit("run with Python 3.12 on Windows (the reference version)")

OUTPUT = Path(__file__).resolve().parent.parent / "testdata" / "python312_vectors.txt"
ABSENT = "~"


def field(text):
    if text is None:
        return ABSENT
    return " ".join(f"{ord(character):X}" for character in text) or "-"


def fnmatch_cases(rng, scale):
    letters = [
        "a", "b", "c", "A", "B", "z", "0", "9", ".", "-", "-", "!", "!", "[", "[", "]", "]", "*", "?", "\\", "^",
        "&", "~", "|", " ", "\n", "k", "K", "\u212a", "s", "S", "\u017f", "\u00df", "\u1e9e", "i", "I", "\u0130",
        "\u0131", "\u03c3", "\u03c2", "\u03a3", "\u00b5", "\u03bc", "\u01c5", "\u01c4", "\u01c6", "\uac00",
        "\U00010400", "\U00010428", "\U0001f600", "\u0149", "\u02bc",
    ]
    fixed = [
        ("session.json", "SESSION.JSON"), ("s-*.json", "s-1.json"), ("s-*.json", "s.json"), ("*", ""),
        ("a*b*c", "aXbXXbc"), ("a*b*c", "aXbXXb"), ("[!]", "z"), ("[!]", "[!]"), ("[]x]", "]"), ("[", "["),
        ("[c-a]", "b"), ("[!c-a]", "b"), ("[a-]", "-"), ("[-a]", "-"), ("[!-a]", "b"), ("[a-c-e]", "d"),
        ("[\U00010400]", "\U00010400"), ("[\U00010400]", "\U00010428"), ("[\U00010428]", "\U00010400"),
        ("[\U00010400-\U00010400]", "\U00010400"), ("[\U00010400-\U00010400]", "\U00010428"),
        ("[a-\U00010400]", "\u00ff"), ("[\u0200-\U00010400]", "\u0149"), ("[\u0100-\U00010400]", "\u00ff"),
        ("\U00010400", "\U00010428"), ("stra\u00dfe", "STRA\u1e9eE"), ("*.JSON", "a.json\n"), ("a?c", "a\nc"),
    ]
    cases = list(fixed)
    for _ in range(700 * scale):
        pattern = "".join(rng.choice(letters) for _ in range(rng.randint(1, 8)))
        if rng.random() < 0.5:
            # 대괄호가 닫히는 패턴을 더 자주 만든다.
            inside = "".join(rng.choice(letters) for _ in range(rng.randint(0, 6))).replace("]", "")
            pattern = rng.choice(["", "a", "*"]) + "[" + rng.choice(["", "!"]) + inside + "]" + rng.choice(["", "b", "*"])
        for _ in range(2):
            name = "".join(rng.choice(letters) for _ in range(rng.randint(0, 3)))
            cases.append((pattern, name))
    lines = []
    for pattern, name in cases:
        matched = re.compile(fnmatch.translate(pattern), re.IGNORECASE).match(name) is not None
        lines.append(f"fnmatch\t{field(pattern)}\t{field(name)}\t{int(matched)}")
    return lines


def path_inputs(rng, scale):
    pieces = ["a", "B", "x.json", ".", "..", "/", "/", "\\", "\\", ":", "C:", "c:", "?", "*", "-", " ", "UNC", "가",
              ".hidden", "name.", "a.b.c", "server", "share", "NUL", "con"]
    fixed = [
        "", ".", "..", "C:", "C:/", "C:x", "c:\\x\\..\\y", "//server/share", "//server/share/", "//server/share/x",
        "//?/C:/x", "//?/UNC/server/share/x", "//./NUL", "\\\\?\\C:\\", "///x", "//", "/", "\\", "a/", "./a", "./c:x",
        "a/./b/", "a//b", "x/b:c", "a.json", ".json", "a.", "a..", "...", "a/..", "C:\\a\\..", "//?/", "//./", "//x",
        "//x/", "//?/x", "//?/UNC", "//?/UNC/", "//?/UNC/a", "//?/UNC/a/", "//?/UNC/a/b", "//?/unc/a/b/c", "nul",
        "NUL", "a\\nul", "C:nul", " ", " a ", "a b.json", "x:", "x:y.json", "1:", "\u00e9:\\a", "ab:c",
    ]
    inputs = list(fixed)
    for _ in range(500 * scale):
        inputs.append("".join(rng.choice(pieces) for _ in range(rng.randint(1, 7))))
    return inputs


def path_cases(inputs):
    lines = []
    for source in inputs:
        path = PureWindowsPath(source)
        name = path.name
        suffix = PureWindowsPath(name).suffix
        stem = name[: -len(suffix)] if suffix else name
        lines.append(f"path\t{field(source)}\t{field(str(path))}\t{field(name)}\t{field(stem)}\t{field(suffix)}")
    return lines


def normpath_cases(inputs):
    return [f"normpath\t{field(source)}\t{field(ntpath.normpath(source))}" for source in inputs]


def home_cases(inputs, rng, scale):
    names = ("USERPROFILE", "HOMEDRIVE", "HOMEPATH")
    saved = {name: os.environ.get(name) for name in names}
    lines = []
    try:
        combos = [(source, None, None) for source in inputs[:150 * scale]]
        combos.append((None, None, None))
        for _ in range(100 * scale):
            combos.append((None, rng.choice([None, "C:", "D:", "", "\\\\server\\share"]), rng.choice(inputs[:150 * scale] + [None])))
        for combo in combos:
            for name, value in zip(names, combo):
                if value is None:
                    os.environ.pop(name, None)
                else:
                    os.environ[name] = value
            if any(os.environ.get(name) != value for name, value in zip(names, combo)):
                continue  # 이 값은 환경 변수로 넣을 수 없다.
            try:
                result = str(Path.home() / "AppData" / "LocalLow")
            except RuntimeError:
                result = "!"
            lines.append("home\t" + "\t".join(field(value) for value in combo) + "\t" + field(result))
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    return lines


def url_inputs(rng, scale):
    pieces = [
        "http", "HTTP", "https", "ftp", "file", "data", "URL", "x-y", "1x", ":", ":", "//", "//", "/", "/", "127.0.0.1",
        "127.0.0.1", "127.1", "0177.0.0.1", "127.0.0.1.", "127.0.0.256", "127.0.0.01", "10.0.0.1", "localhost", "[::1]",
        "[::1]", "[::1", "::1]", "::1", "[v1.x]", "[vz.x]", "[v1.]", "[V1.x]", "[127.0.0.1]", "[::ffff:127.0.0.1]",
        "[0:0:0:0:0:0:0:1]", "[::0001]", "[0::1]", "[::00001]", "[1::]", "[::]", "[:::1]", "[::1%eth0]", "[::1%]",
        "[::1%a%b]", "[::1%a b]", "[::g]", "[1:2:3:4:5:6:7:8:9]", "[::1.2.3.4]", "[::127.0.0.1]", "[1:2:3:4:5:6:7::]",
        "user@", "u:p@", "@", "@", ":80", ":80", ":", ":0", ":65536", ":8_0", ":+80", ":abc", "?q", "?", "#f", "#", " ",
        " ", "\t", "\n", "\r", "\x00", "\x1f", "\x7f", "\xa0", "\x85", "<", ">", "URL:", "%41", "%", "%2F", "\xe9",
        "\u2100", "\uff0f", "\uff20", "\uff1a", "\uff1f", "\uff03", "\u212a", "\u0130", "rpc", "A", "1", ".", "\\",
        ";p", ";", "..", "[", "]", "+", "-",
    ]
    fixed = [
        "", "http://127.0.0.1", "http://127.0.0.1:8080", "http://127.0.0.1:8080/", "http://[::1]:8080/x", "HTTP://127.0.0.1",
        "http://localhost:8080", "http://10.0.0.1", "//127.0.0.1", "127.0.0.1", "http:127.0.0.1", "http:/127.0.0.1",
        "http:///127.0.0.1", "http://127.0.0.1#f", "http://127.0.0.1?q", "http://127.0.0.1#", "URL://127.0.0.1",
        "<http://127.0.0.1>", "<URL:http://127.0.0.1>", " http://127.0.0.1 ", "\x00http://127.0.0.1", "http://127.0.0.1\x1c",
        "\xa0http://127.0.0.1", "ht\ttp://127.0.0.1", "http://127.0.0.1/a#b#c", "http://evil.example\\@127.0.0.1/",
        "http://127.0.0.1@evil.example/", "http://127.0.0.1:80:90/", "http://[::1]junk:80/", "http://[::1%25eth0]/",
        "http:////[x", "http:////x", "//[::1%a b]/", "x://[y", "http://a/b;c", "http://a/b;", "http://a;b/c;d?e#f",
        "mailto:a@b", "http://\u2100/", "http://127.0.0.1\uff0f/", "http://[::1%\u00c9]/", "http://[::A%Zone]/",
    ]
    inputs = list(fixed)
    for _ in range(1200 * scale):
        body = "".join(rng.choice(pieces) for _ in range(rng.randint(1, 7)))
        inputs.append(rng.choice(["", "", "http://", "http://", "//", "http:", "https://", "x://"]) + body)
    return inputs


def endpoint_cases(inputs):
    lines = []
    for endpoint in inputs:
        try:
            host = urllib.parse.urlparse(endpoint).hostname
            if host is None or not ipaddress.ip_address(host).is_loopback:
                raise ValueError("Runtime endpoint must use a numeric loopback address.")
            outcome = "ok"
        except ValueError as exc:
            outcome = str(exc)
        lines.append(f"endpoint\t{field(endpoint)}\t{field(outcome)}")
    return lines


def request_cases(inputs):
    lines = []
    for url in inputs:
        try:
            request = urllib.request.Request(url)
        except ValueError as exc:
            lines.append(f"request\t{field(url)}\t{field('!')}\t{field(str(exc))}")
            continue
        rest = urllib.parse._splittype(urllib.parse._splittag(urllib.parse.unwrap(url))[0])[1]
        raw_host = urllib.parse._splithost(rest)[0]
        assert (raw_host is None) == (request.host is None), url
        values = [request.type, raw_host, request.selector, request.full_url]
        lines.append(f"request\t{field(url)}\t" + "\t".join(field(value) for value in values))
    return lines


def redirect_cases(inputs):
    lines = []
    for url in inputs:
        if any(ord(character) > 0xFF for character in url):
            continue  # 응답 헤더는 한 바이트 문자로만 읽힌다.
        try:
            parts = urllib.parse.urlparse(url)
        except ValueError as exc:
            lines.append(f"redirect\t{field(url)}\t{field('!')}\t{field(str(exc))}")
            continue
        rebuilt = list(parts)
        if not parts.path and parts.netloc:
            rebuilt[2] = "/"
        quoted = urllib.parse.quote(urllib.parse.urlunparse(rebuilt), encoding="iso-8859-1", safe=string.punctuation)
        lines.append(f"redirect\t{field(url)}\t{field(parts.scheme)}\t{field(quoted)}")
    return lines


def case_cases(rng, scale):
    letters = [
        "a", "A", "z", "Z", "1", " ", "-", "_", "'", ".", ":", "\u00ad", "\u0301", "\u0345", "\u03a3", "\u03a3", "\u03c3",
        "\u03c2", "\u0130", "\u0131", "i", "I", "\u00df", "\u1e9e", "\ufb01", "\ufb03", "\u01c4", "\u01c5", "\u01c6", "\u0149",
        "\u01f0", "\u0390", "\u1f80", "\u1f88", "\u1fb3", "\u1fbc", "\u212a", "\u2126", "\u10d0", "\u1c90", "\u13a0", "\uab70",
        "\u2160", "\u2170", "\u24b6", "\u24d0", "\U00010400", "\U00010428", "\U0001e900", "\U0001e922", "\uac00", "\u00e9",
        "\u00c9", "\u00b5", "\u00aa", "\u02b0", "\u1d2c", "\u2071", "\ud800", "\udc00", "\U0001f600", "\u0587", "\ua7b5",
    ]
    cases = ["", "X-API-KEY", "content-type", "o'neil", "\u03a3", "a\u03a3", "a\u03a3b", "a'\u03a3", "a\u03a3'b", "\u03a3\u03a3",
             "1\u03a3", "a.\u03a3.", "\u00df", "x\u00df", "\ufb01x", "x\ufb01", "\u01c6\u01c6", "\u0130\u0130", "i\u0307"]
    for _ in range(900 * scale):
        cases.append("".join(rng.choice(letters) for _ in range(rng.randint(1, 6))))
    return [
        "case\t" + "\t".join(field(value) for value in (text, text.lower(), text.upper(), text.capitalize(), text.title()))
        for text in cases
    ]


def main():
    scale = int(sys.argv[sys.argv.index("--scale") + 1]) if "--scale" in sys.argv else 1
    rng = random.Random(20261226)
    inputs = path_inputs(rng, scale)
    lines = fnmatch_cases(rng, scale) + path_cases(inputs) + normpath_cases(inputs) + home_cases(inputs, rng, scale)
    # 이미 있던 종류의 입력이 바뀌지 않게 따로 뽑는다.
    lines += case_cases(random.Random(20261227), scale)
    urls = url_inputs(rng, scale)
    lines += endpoint_cases(urls) + request_cases(urls) + redirect_cases(urls)
    OUTPUT.parent.mkdir(exist_ok=True)
    with OUTPUT.open("w", encoding="ascii", newline="\n") as stream:
        stream.write("# Generated by rust/tools/make_test_vectors.py with Python 3.12. Do not edit.\n")
        stream.write("\n".join(lines) + "\n")
    print(f"wrote {OUTPUT} ({len(lines)} lines)")


if __name__ == "__main__":
    main()
