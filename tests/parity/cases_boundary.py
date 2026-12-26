"""입력 묶음 3: 연결 경계.

세션 파일이나 Runtime 응답이 경계를 건드릴 때의 답이다. 다른 묶음처럼 두 구현의 답이 같아야 하고,
그 답은 `SECURITY.md`의 "Failure scenarios"에 적은 것이어야 한다.
뒤쪽은 `EXPECTED`에 입력 이름별로 적어 두 구현 모두에서 확인한다.
"""

from __future__ import annotations

from dataclasses import dataclass

from .cases_protocol import OK, OPEN_MANIFEST, session_for, start
from .fake_runtime import http_reply
from .harness import Runner, call, message, raw, stdout_of, write_json

ECHO = call("echo", {"x": 1})
BODY = b'{"ok":true}'
# 호출 하나에서 Runtime으로부터 읽는 바이트의 상한(`MAX_RESPONSE_BYTES`).
LIMIT = 64 * 1024 * 1024

SCHEME = b"Runtime bridge error: Runtime endpoint must use the http or https scheme."
PIN = (
    b"Runtime bridge error: Runtime session tlsCertificateSha256 must be 64 hexadecimal characters "
    b"when the endpoint uses https."
)
HOST = (
    b"Runtime bridge error: Runtime endpoint host must be a plain numeric loopback address"
    b" (no user info, percent escapes or IPv6 zone)."
)
PORT = b"Runtime bridge error: Runtime endpoint port must be a number from 0 to 65535 written in plain digits."
TOO_LARGE = b"Runtime bridge error: Runtime response is larger than %d bytes." % LIMIT
ANSWERED = b'"isError":false'


@dataclass(frozen=True)
class Expected:
    """경계 입력 하나에 두 구현이 내야 하는 답."""

    # stdout에 들어 있어야 하는 바이트.
    contains: tuple[bytes, ...]
    # 요청을 받아야 하는 가짜 Runtime 이름. 비어 있으면 아무 데도 보내지 않아야 한다.
    requests: tuple[str, ...] = ()
    # 환경에 따라 실행되지 않을 수 있는 입력(IPv6 loopback이 없는 기기).
    optional: bool = False


# 입력 이름 -> 내야 하는 답.
EXPECTED: dict[str, Expected] = {
    # 지문(tlsCertificateSha256)이 없는 https는 연결하지 않고 거절한다.
    "boundary/scheme-https": Expected((PIN,)),
    "boundary/scheme-ftp": Expected((SCHEME,)),
    "boundary/scheme-file": Expected((SCHEME,)),
    "boundary/scheme-data": Expected((SCHEME,)),
    "boundary/host-user-info": Expected((HOST,)),
    "boundary/host-percent-escape": Expected((HOST,)),
    "boundary/host-ipv6-zone": Expected((HOST,), optional=True),
    "boundary/port-above-65535": Expected((PORT,)),
    "boundary/port-plus-sign": Expected((PORT,)),
    "boundary/port-underscore": Expected((PORT,)),
    "boundary/port-leading-space": Expected((PORT,)),
    "boundary/port-negative": Expected((PORT,)),
    "boundary/port-4300-digits": Expected((PORT,)),
    "boundary/after-refusals": Expected((ANSWERED,), requests=("A",)),
    "boundary/invalid-byte-echo": Expected((b'"id":"a\\udcffb"',)),
    "boundary/escaped-low-surrogate-echo": Expected((b'"id":"a\\udc80b"',)),
    "boundary/lone-surrogate-id": Expected((b'"id":"a\\ud800b"', b'"id":"after"')),
    "boundary/lone-surrogate-reply": Expected((b"a\\ud83db", b'"id":"after"'), requests=("A",)),
    "boundary/proxy-environment": Expected((ANSWERED,), requests=("A",)),
    "boundary/response-at-limit": Expected((ANSWERED,), requests=("A",)),
    "boundary/response-over-limit": Expected((TOO_LARGE,), requests=("A",)),
    "boundary/response-no-length-over-limit": Expected((TOO_LARGE,), requests=("A",)),
    "boundary/response-declared-over-limit": Expected((TOO_LARGE,), requests=("A",)),
    "boundary/response-chunk-over-limit": Expected((TOO_LARGE,), requests=("A",)),
    "boundary/response-endless-continue": Expected((TOO_LARGE,), requests=("A",)),
    "boundary/after-large-responses": Expected((ANSWERED,), requests=("A",)),
}


def check_expected(records: dict) -> list[str]:
    """경계 입력의 답이 적어 둔 대로인지 본다. 어긋난 것을 사람이 읽을 줄로 돌려준다."""

    problems: list[str] = []
    for case, expected in EXPECTED.items():
        if case not in records:
            if not expected.optional:
                problems.append(f"{case}: boundary input was not run")
            continue
        record = records[case]
        written = stdout_of(record)
        for wanted in expected.contains:
            if wanted not in written:
                problems.append(f"{case}: stdout lacks {wanted!r}; got {written[:300]!r}")
        received = tuple(sorted(record.get("requests", {})))
        if received != tuple(sorted(expected.requests)):
            problems.append(f"{case}: requests went to {received}, expected {expected.requests}")
        if record.get("exit", 0) != 0:
            problems.append(f"{case}: host exited with {record['exit']}")
    for case in records:
        if case.startswith("boundary/") and case not in EXPECTED:
            problems.append(f"{case}: boundary input has no expected answer")
    return problems


def _sized(total: int) -> bytes:
    """길이를 적은 응답. 상태 줄·헤더·본문을 합쳐 `total` 바이트다."""

    head = b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n"
    # 적는 길이의 자릿수에 따라 헤더 길이가 달라진다.
    for digits in range(1, 20):
        length = total - len(head % 0) + 1 - digits
        if len(b"%d" % length) == digits:
            return head % length + BODY + b" " * (length - len(BODY))
    raise ValueError(f"no response is exactly {total} bytes long")


def group_boundary(run: Runner) -> None:
    run.reset_runtimes()
    runtime = run.runtimes["A"]
    runtime.reply = OK
    six = run.runtimes.get("V6")
    dead = run.extras["dead"].port
    process, session, work = start(run, "boundary", OPEN_MANIFEST)
    tools = work / "tools.json"
    sequence = 1

    def use(**overrides) -> None:
        nonlocal sequence
        sequence += 1
        write_json(session, session_for(runtime, **overrides), sequence)

    def endpoint(case: str, value: str, **overrides) -> None:
        use(endpoint=value, **overrides)
        run.exchange(f"boundary/{case}", process, ECHO)

    # http가 아닌 주소. file과 data는 열리면 로컬 파일이나 주소에 적힌 글자가 응답으로 읽힌다 ---------
    local = work / "local"
    local.mkdir()
    (local / "rpc").write_text('{"ok":true,"read":"local file"}', encoding="utf-8")
    endpoint("scheme-https", f"https://127.0.0.1:{dead}/")
    endpoint("scheme-ftp", f"ftp://127.0.0.1:{dead}/")
    endpoint("scheme-file", "file://127.0.0.1/" + local.as_posix())
    endpoint("scheme-data", 'data://127.0.0.1/,{"ok":true,"read":"', rpcPath='the address itself"}')

    # 연결 대상이 127.0.0.1·::1 숫자 주소가 아닌 표기 ---------------------------------------------
    digits = str(runtime.port)
    endpoint("host-user-info", f"http://user@127.0.0.1:{digits}/")
    # `%` 표기를 풀면 듣고 있는 포트가 된다.
    endpoint("host-percent-escape", "http://127.0.0.1:" + "".join(f"%{ord(digit):02x}" for digit in digits) + "/")
    if six is not None:
        six.reply = OK
        endpoint("host-ipv6-zone", f"http://[::1%1]:{six.port}/")

    # 포트 표기. 앞의 네 가지는 표기를 풀거나 65536으로 나눈 나머지가 듣고 있는 포트다 ----------------
    endpoint("port-above-65535", f"http://127.0.0.1:{runtime.port + 65536}/")
    endpoint("port-plus-sign", f"http://127.0.0.1:+{digits}/")
    endpoint("port-underscore", f"http://127.0.0.1:{digits[0]}_{digits[1:]}/")
    endpoint("port-leading-space", f"http://127.0.0.1: {digits}/")
    endpoint("port-negative", "http://127.0.0.1:-1/")
    endpoint("port-4300-digits", "http://127.0.0.1:" + "1" * 4300 + "/")
    # 거절한 뒤에도 Host는 계속 돌고, 올바른 주소로는 다시 붙는다.
    use()
    run.exchange("boundary/after-refusals", process, ECHO)

    # 짝 없는 서러게이트가 답에 들어가는 경우. UTF-8로 쓸 수 없어 `\uXXXX`로 적는다 -----------------
    run.exchange("boundary/invalid-byte-echo", process, b'{"id":"a\xffb","method":"ping"}\n')
    run.exchange("boundary/escaped-low-surrogate-echo", process, raw('{"id":"a\\udc80b","method":"ping"}'))
    args = ["--session-file", session, "--tools-file", tools]
    after = message("ping", request_id="after")
    run.run_to_exit("boundary/lone-surrogate-id", args, raw('{"id":"a\\ud800b","method":"ping"}') + after, cwd=work)
    runtime.reply = http_reply('{"ok":true,"t":"a\\ud83db"}')
    run.run_to_exit("boundary/lone-surrogate-reply", args, ECHO + after, cwd=work)
    runtime.reply = OK

    # 프록시 환경 변수. 요청은 프록시(B)가 아니라 Runtime(A)으로 바로 간다 ---------------------------
    proxy = run.runtimes["B"]
    proxied = run.host(args, cwd=work, HTTP_PROXY=f"http://127.0.0.1:{proxy.port}")
    run.exchange("boundary/proxy-environment", proxied, ECHO)

    # 응답 상한. 상태 줄과 헤더까지 합쳐 정확히 상한이면 읽고, 한 바이트라도 넘으면 거절한다 ------------
    def reply(case: str, data: bytes) -> None:
        runtime.reply = data
        run.exchange(f"boundary/{case}", process, ECHO, timeout=300)
        runtime.reply = OK

    reply("response-at-limit", _sized(LIMIT))
    reply("response-over-limit", _sized(LIMIT + 1))
    head = b"HTTP/1.1 200 OK\r\n\r\n"
    reply("response-no-length-over-limit", head + BODY + b" " * (LIMIT + 1 - len(head) - len(BODY)))
    # 길이만 크게 적은 응답은 본문을 읽기 전에 거절한다.
    reply("response-declared-over-limit", http_reply(BODY, length=LIMIT + 1))
    chunk_head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n7fffffffffffffff\r\n"
    reply("response-chunk-over-limit", chunk_head + b" " * LIMIT)
    interim = b"HTTP/1.1 100 Continue\r\n\r\n"
    reply("response-endless-continue", interim * (LIMIT // len(interim) + 1))
    run.exchange("boundary/after-large-responses", process, ECHO)
    run.close_hosts()


GROUPS = [group_boundary]
