"""입력 묶음 4: 두 구현이 일부러 다르게 답하는 입력.

여기 있는 입력은 답이 달라야 맞다. 이유와 단일 실행 파일이 내야 하는 답은
`known_differences.KNOWN`에 입력 이름별로 적혀 있다.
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
