"""입력 묶음 4: 단일 실행 파일이 0.6.0까지의 Python Host와 일부러 다르게 답하던 입력.

깊게 겹친 JSON과 답 안에 든 PNG다. 이유는 `docs/NATIVE_HOST.ko.md`에 적혀 있다.
"""

from __future__ import annotations

from .cases_protocol import OK, OPEN_MANIFEST, start
from .fake_runtime import http_reply
from .harness import Runner, call, raw

ECHO = call("echo", {"x": 1})
# PNG 서명과 마지막 조각(IEND)만 있는 20바이트.
TINY_PNG_BASE64 = "iVBORw0KGgoAAAAASUVORK5CYII="


def group_native(run: Runner) -> None:
    run.reset_runtimes()
    runtime = run.runtimes["A"]
    runtime.reply = OK
    process, _, _ = start(run, "native", OPEN_MANIFEST)

    # 1,000단계보다 깊게 겹친 JSON ---------------------------------------------------------------
    run.exchange("native/nested-1200-id", process, raw('{"id":' + "[" * 1200 + "]" * 1200 + ',"method":"ping"}'))
    runtime.reply = http_reply('{"ok":true,"v":' + "[" * 1200 + "]" * 1200 + "}")
    run.exchange("native/nested-1200-reply", process, ECHO)
    runtime.reply = OK
    # 못 읽는 깊이의 값이 배열이냐 객체냐가 오류 문장에 들어간다. 번갈아 겹치면 그 낱말이 달라진다.
    run.exchange("native/nested-3000-mixed", process, raw('{"id":' + '[{"k":' * 1500 + "1" + "}]" * 1500 + ',"method":"ping"}'))

    # 답 안에 든 PNG ----------------------------------------------------------------------------
    runtime.reply = http_reply('{"ok":true,"result":{"mimeType":"image/png","base64":"' + TINY_PNG_BASE64 + '","width":1}}')
    run.exchange("native/image-inline", process, ECHO)
    runtime.reply = OK
    run.close_hosts()


GROUPS = [group_native]
