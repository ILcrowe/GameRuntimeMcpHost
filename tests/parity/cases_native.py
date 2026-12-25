"""입력 묶음 3: 두 구현이 일부러 다르게 답하는 입력.

여기 있는 입력은 답이 달라야 맞다. 이유와 단일 실행 파일이 내야 하는 답은
`known_differences.KNOWN`에 입력 이름별로 적혀 있다.
"""

from __future__ import annotations

from .cases_protocol import OK, OPEN_MANIFEST, session_for, start
from .fake_runtime import http_reply
from .harness import Runner, call, message, raw, write_json

ECHO = call("echo", {"x": 1})


def group_native(run: Runner) -> None:
    run.reset_runtimes()
    runtime = run.runtimes["A"]
    runtime.reply = OK
    six = run.runtimes.get("V6")
    dead = run.extras["dead"].port
    process, session, work = start(run, "native", OPEN_MANIFEST)
    tools = work / "tools.json"
    sequence = 1

    def use(**overrides) -> None:
        nonlocal sequence
        sequence += 1
        write_json(session, session_for(runtime, **overrides), sequence)

    def endpoint(case: str, value: str, **overrides) -> None:
        use(endpoint=value, **overrides)
        run.exchange(f"native/{case}", process, ECHO)

    # http가 아닌 주소 ------------------------------------------------------------------------
    local = work / "local"
    local.mkdir()
    (local / "rpc").write_text('{"ok":true,"read":"local file"}', encoding="utf-8")
    endpoint("scheme-https", f"https://127.0.0.1:{dead}/")
    endpoint("scheme-ftp", f"ftp://127.0.0.1:{dead}/")
    endpoint("scheme-file", "file://127.0.0.1/" + local.as_posix())
    endpoint("scheme-data", 'data://127.0.0.1/,{"ok":true,"read":"', rpcPath='the address itself"}')

    # 연결 대상이 127.0.0.1·::1 숫자 주소가 아닌 표기 ---------------------------------------------
    endpoint("host-user-info", f"http://user@127.0.0.1:{runtime.port}/")
    if six is not None:
        six.reply = OK
        endpoint("host-ipv6-zone", f"http://[::1%1]:{six.port}/")

    # 포트 표기 --------------------------------------------------------------------------------
    digits = str(runtime.port)
    endpoint("port-above-65535", f"http://127.0.0.1:{runtime.port + 65536}/")
    endpoint("port-plus-sign", f"http://127.0.0.1:+{digits}/")
    endpoint("port-underscore", f"http://127.0.0.1:{digits[0]}_{digits[1:]}/")
    endpoint("port-negative", "http://127.0.0.1:-1/")
    endpoint("port-4300-digits", "http://127.0.0.1:" + "1" * 4300 + "/")
    use()

    # 1,000단계보다 깊게 겹친 JSON ---------------------------------------------------------------
    run.exchange("native/nested-1200-id", process, raw('{"id":' + "[" * 1200 + "]" * 1200 + ',"method":"ping"}'))
    runtime.reply = http_reply('{"ok":true,"v":' + "[" * 1200 + "]" * 1200 + "}")
    run.exchange("native/nested-1200-reply", process, ECHO)
    runtime.reply = OK
    # 못 읽는 깊이의 값이 배열이냐 객체냐가 오류 문장에 들어간다. 번갈아 겹치면 그 낱말이 달라진다.
    run.exchange("native/nested-3000-mixed", process, raw('{"id":' + '[{"k":' * 1500 + "1" + "}]" * 1500 + ',"method":"ping"}'))

    # stdin의 잘못된 UTF-8 바이트가 답에 되돌아가는 경우 -------------------------------------------
    run.exchange("native/invalid-byte-echo", process, b'{"id":"a\xffb","method":"ping"}\n')
    run.exchange("native/escaped-low-surrogate-echo", process, raw('{"id":"a\\udc80b","method":"ping"}'))

    # 짝 없는 서러게이트가 답에 들어가는 경우. Python Host는 여기서 끝난다 -------------------------
    args = ["--session-file", session, "--tools-file", tools]
    after = message("ping", request_id="after")
    run.run_to_exit("native/lone-surrogate-id", args, raw('{"id":"a\\ud800b","method":"ping"}') + after, cwd=work)
    runtime.reply = http_reply('{"ok":true,"t":"a\\ud83db"}')
    run.run_to_exit("native/lone-surrogate-reply", args, ECHO + after, cwd=work)
    runtime.reply = OK

    # 프록시 환경 변수 ---------------------------------------------------------------------------
    proxy = run.runtimes["B"]
    proxied = run.host(args, cwd=work, HTTP_PROXY=f"http://127.0.0.1:{proxy.port}", NO_PROXY=None)
    run.exchange("native/proxy-environment", proxied, ECHO)
    run.close_hosts()


GROUPS = [group_native]
