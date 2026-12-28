"""입력 묶음 1: MCP 메시지, Tool 인자 검증, 시작 인자와 Manifest, stdin 줄 처리, JSON 표기."""

from __future__ import annotations

import json
import random

from .fake_runtime import http_reply
from .harness import REPO, Runner, call, message, raw, write_json

UNITY_TOOLS = REPO / "examples" / "unity" / "game-runtime.tools.json"

OPEN_MANIFEST = {
    "serverName": "parity",
    "serverVersion": "1.2.3",
    "tools": [
        {
            "name": "echo",
            "description": "아무 인자나 받는 도구",
            "command": "echo.run",
            "inputSchema": {"type": "object"},
        }
    ],
}

OK = http_reply('{"ok":true,"result":{"n":1,"f":1.0,"t":"정상"}}')

INIT = message(
    "initialize",
    {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "parity", "version": "1"},
    },
)


def session_for(runtime, **overrides) -> dict:
    session = {
        "protocolVersion": 1,
        "endpoint": f"http://127.0.0.1:{runtime.port}/",
        "token": "parity-token",
        "tokenHeader": "X-Game-Runtime-Token",
        "rpcPath": "/rpc",
        "product": "ParityGame",
    }
    session.update(overrides)
    return session


def start(run: Runner, folder: str, manifest=None, **session_overrides):
    """세션 파일을 지정하는 Host 하나를 띄운다. (프로세스, 세션 파일 경로, 폴더)를 돌려준다."""

    work = run.fresh_dir(folder)
    session = write_json(work / "session.json", session_for(run.runtimes["A"], **session_overrides), 1)
    if manifest is None:
        tools = UNITY_TOOLS
    else:
        tools = write_json(work / "tools.json", manifest)
    process = run.host(["--session-file", session, "--tools-file", tools])
    return process, session, work


# MCP 메시지 --------------------------------------------------------------------------------

MESSAGES = [
    ("initialize", INIT),
    ("ping", message("ping")),
    ("ping-string-id", message("ping", request_id="가-1")),
    ("ping-no-id", raw('{"method":"ping"}')),
    ("ping-null-id", raw('{"id":null,"method":"ping"}')),
    ("ping-float-id", raw('{"id":1.50,"method":"ping"}')),
    ("ping-big-int-id", raw('{"id":123456789012345678901234567890,"method":"ping"}')),
    ("ping-object-id", raw('{"id":{"b":1,"a":[true,null]},"method":"ping"}')),
    ("ping-negative-zero-id", raw('{"id":-0,"method":"ping"}')),
    ("ping-float-forms-id", raw('{"id":[1E5,1e-7,0.1,100.0,1e16,1e15,123456789.123456789,5e-324,1.7976931348623157e308,1e400,-1e400],"method":"ping"}')),
    ("ping-nan-id", raw('{"id":[NaN,Infinity,-Infinity],"method":"ping"}')),
    ("tools-list", message("tools/list")),
    ("notification", raw('{"jsonrpc":"2.0","method":"notifications/initialized"}')),
    ("notification-initialize", raw('{"jsonrpc":"2.0","method":"initialize"}')),
    ("unknown-method", message("resources/list")),
    ("unknown-method-null-id", raw('{"id":null,"method":"resources/list"}')),
    ("unknown-method-false-id", raw('{"id":false,"method":"resources/list"}')),
    ("unknown-method-zero-id", raw('{"id":0,"method":"resources/list"}')),
    ("method-list", raw('{"id":1,"method":["a",1]}')),
    ("method-number", raw('{"id":1,"method":5}')),
    ("method-missing", raw('{"id":1}')),
    ("method-escaped", raw('{"id":1,"method":"\\u0070ing"}')),
    ("method-case", raw('{"id":1,"method":"Ping"}')),
    ("duplicate-method", raw('{"id":1,"method":"nope","method":"ping"}')),
    ("duplicate-id", raw('{"id":1,"method":"ping","id":2}')),
    ("blank-line", b"\n"),
    ("space-line", b"   \r\n"),
    ("crlf", b'{"id":7,"method":"ping"}\r\n'),
    ("leading-space", b'  \t {"id":7,"method":"ping"}  \n'),
    ("top-level-list", raw('[{"id":1,"method":"ping"}]')),
    ("top-level-empty-list", raw("[]")),
    ("top-level-string", raw('"ping"')),
    ("top-level-int", raw("1")),
    ("top-level-float", raw("1.5")),
    ("top-level-true", raw("true")),
    ("top-level-null", raw("null")),
    ("params-null", raw('{"id":1,"method":"tools/call","params":null}')),
    ("params-missing", raw('{"id":1,"method":"tools/call"}')),
    ("params-list", raw('{"id":1,"method":"tools/call","params":[1]}')),
    ("params-string", raw('{"id":1,"method":"tools/call","params":"x"}')),
    ("unknown-tool", call("missing", {})),
    ("tool-name-missing", raw('{"id":1,"method":"tools/call","params":{}}')),
    ("tool-name-null", raw('{"id":1,"method":"tools/call","params":{"name":null}}')),
    ("tool-name-int", call(1, {})),
    ("tool-name-float", call(1.5, {})),
    ("tool-name-bool", call(True, {})),
    ("tool-name-nan", raw('{"id":1,"method":"tools/call","params":{"name":NaN}}')),
    ("tool-name-quotes", call("it's \"x\"\n", {})),
    ("tool-name-korean", call("한글 도구", {})),
    ("tool-name-list", call(["a", 1], {})),
    ("tool-name-empty-list", call([], {})),
    ("tool-name-object", call({"a": 1}, {})),
    ("ping-4300-digit-id", raw('{"id":' + "7" * 4300 + ',"method":"ping"}')),
    ("ping-4301-digit-id", raw('{"id":' + "7" * 4301 + ',"method":"ping"}')),
    ("ping-negative-4300-digit-id", raw('{"id":-' + "7" * 4300 + ',"method":"ping"}')),
    ("ping-negative-4301-digit-id", raw('{"id":-' + "7" * 4301 + ',"method":"ping"}')),
    ("ping-4301-digit-float-id", raw('{"id":' + "7" * 4301 + '.5,"method":"ping"}')),
    ("arguments-null", call("runtime_status", None)),
    ("arguments-explicit-null", raw('{"id":1,"method":"tools/call","params":{"name":"runtime_status","arguments":null}}')),
    ("arguments-list", call("runtime_status", [1])),
    ("arguments-string", call("runtime_status", "x")),
    ("arguments-false", raw('{"id":1,"method":"tools/call","params":{"name":"runtime_status","arguments":false}}')),
    ("arguments-zero", raw('{"id":1,"method":"tools/call","params":{"name":"runtime_status","arguments":0}}')),
    ("arguments-missing", message("tools/call", {"name": "runtime_status"})),
    ("status", call("runtime_status", {})),
    ("status-id-echo", call("runtime_status", {}, request_id={"k": [1, "두"]})),
    ("status-no-id", raw('{"method":"tools/call","params":{"name":"runtime_status","arguments":{}}}')),
    ("extra-argument", call("runtime_status", {"x": 1})),
    ("extra-argument-korean", call("runtime_status", {"한글": 1})),
    ("move", call("player_move_to", {"targetX": 1.25, "targetZ": -2})),
    ("move-exponent", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":1e2,"targetZ":1.10}}}')),
    ("move-small-large", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":0.00001234,"targetZ":1e16}}}')),
    ("move-precise", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":123456789012345.6,"targetZ":-0.0}}}')),
    ("move-big-int", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":123456789012345678901234567890,"targetZ":-0}}}')),
    ("move-key-order", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetZ":2,"targetX":1}}}')),
    ("move-required-missing", call("player_move_to", {"targetX": 4})),
    ("move-type-string", call("player_move_to", {"targetX": "1", "targetZ": 2})),
    ("move-type-bool", call("player_move_to", {"targetX": True, "targetZ": 2})),
    ("move-type-null", call("player_move_to", {"targetX": None, "targetZ": 2})),
    ("move-nan", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":NaN,"targetZ":2}}}')),
    ("move-infinity", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":-Infinity,"targetZ":2}}}')),
    ("move-overflow-float", raw('{"id":1,"method":"tools/call","params":{"name":"player_move_to","arguments":{"targetX":1e999,"targetZ":2}}}')),
    ("logs-integer-as-float", call("runtime_logs_read", {"limit": 1.0})),
    ("logs-below-minimum", call("runtime_logs_read", {"limit": 0})),
    ("logs-above-maximum", call("runtime_logs_read", {"limit": 201})),
    ("logs-negative", call("runtime_logs_read", {"sinceSequence": -1})),
    ("logs-huge", call("runtime_logs_read", {"limit": 10**30})),
    ("logs-type-list", call("runtime_logs_read", {"level": ["a"]})),
    ("logs-type-object", call("runtime_logs_read", {"level": {}})),
    ("logs-ok", call("runtime_logs_read", {"sinceSequence": 0, "limit": 50, "includeStackTrace": False, "contains": "따옴표\" \\ \t\u007f é😀\u2028"})),
    ("surroundings-exclusive-minimum", call("get_surroundings", {"radius": 0})),
    ("surroundings-above-maximum", call("get_surroundings", {"radius": 50.5})),
    ("surroundings-ok", call("get_surroundings", {"radius": 0.1, "maxResults": 50})),
    ("interact-any-of-none", call("player_interact", {})),
    ("interact-first", call("player_interact", {"targetId": "a"})),
    ("interact-second", call("player_interact", {"targetName": "문"})),
    ("interact-type", call("player_interact", {"targetId": 3})),
    ("chat-empty", call("send_in_game_chat", {"message": ""})),
    ("chat-500-emoji", call("send_in_game_chat", {"message": "😀" * 500})),
    ("chat-501", call("send_in_game_chat", {"message": "가" * 501})),
    ("chat-duplicate-key", raw('{"id":1,"method":"tools/call","params":{"name":"send_in_game_chat","arguments":{"message":"a","message":"b"}}}')),
    ("chat-escapes", raw(r'{"id":1,"method":"tools/call","params":{"name":"send_in_game_chat","arguments":{"message":"\u00e9\ud83d\ude00\/\b\f\u0001\u007f\u0080\u2028"}}}')),
    ("chat-surrogate-pair-upper", raw(r'{"id":1,"method":"tools/call","params":{"name":"send_in_game_chat","arguments":{"message":"\uD83D\uDE00"}}}')),
    ("chat-lone-surrogates-forwarded", raw(r'{"id":1,"method":"tools/call","params":{"name":"send_in_game_chat","arguments":{"message":"\ud800x\udc00\ud83dA\ude00"}}}')),
    ("chat-lone-surrogate-length", raw('{"id":1,"method":"tools/call","params":{"name":"send_in_game_chat","arguments":{"message":"' + "\\ud800" * 501 + '"}}}')),
]

BROKEN_JSON = [
    "{", '{"a"', '{"a":', '{"a":1', '{"a":1,', '{"a":1,}', "[1,]", "[1", "[", "[1 2]", '{"a" 1}', "{a:1}",
    '"abc', '"a\x01"', '"\\q"', '"\\u12"', '"\\u12G4"', '"\\ud800\\u12"', "1 2", "tru", "truex", "nul", "-", "-x", "01",
    "1.", "1.e5", "1e", "1e+", ".5", "+1", "0x10", "[1,,2]", "{ }x", '{"가나":1, }', '{"가나" 1}', '{"a":1,  \t}',
    "1.5e", "{,}", "[,]", "'a'", "{'a':1}", "// c", "[1]]", '{"a":1}}', "nan", "infinity", "-Infinit", "N", "I",
    '"\t"', '"\\', '"a\\"', '{"a":"b" "c":1}', '{"a":}', "[}", "{]", '{"\\u00zz":1}', "\x00", '"\x7f"', "1e5x",
]


def group_messages(run: Runner) -> None:
    run.reset_runtimes()
    run.runtimes["A"].reply = OK
    process, _, _ = start(run, "messages")
    for name, line in MESSAGES:
        run.exchange(f"messages/{name}", process, line)
    for index, text in enumerate(BROKEN_JSON):
        run.exchange(f"messages/broken-{index:02d}", process, raw(text))
    run.close_hosts()


# Tool 인자 검증 ------------------------------------------------------------------------------

SCHEMA_MANIFEST = {
    "tools": [
        {
            "name": "t",
            "description": "d",
            "command": "c",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {"type": "string", "enum": ["auto", "한글", "it's", 'q"q', "both'\"", "tab\t\\", None, 1, 1.5, True]},
                    "list": {"type": "array", "minItems": 2, "maxItems": 3, "items": {"type": ["integer", "null"]}},
                    "f": {"type": "number", "exclusiveMinimum": 0.5, "exclusiveMaximum": 1e20},
                    "g": {"type": "number", "minimum": 9007199254740993, "maximum": 1e300},
                    "any": {"enum": [1, "a", [1, 2], {"k": 1, "j": [None]}, 2.5, False]},
                    "n": {"type": "object", "additionalProperties": {"type": "string", "minLength": 2}},
                    "s": {"type": "string", "minLength": 2, "maxLength": 4},
                    "nested": {
                        "type": "object",
                        "required": ["a"],
                        "properties": {"a": {"type": "array", "items": {"type": "object", "required": ["id"], "additionalProperties": False, "properties": {"id": {"type": "integer"}}}}},
                    },
                    "union": {"anyOf": [{"type": "string", "minLength": 3}, {"type": "integer", "minimum": 10}, {"type": "array", "minItems": 1}, {"type": "null"}]},
                    "b": {"type": "boolean"},
                    "z": {"type": "null"},
                    "i": {"type": "integer", "minimum": -5, "exclusiveMaximum": 5},
                    "free": {},
                    "typeless-bounds": {"minimum": 3, "minLength": 2, "minItems": 1},
                },
                "additionalProperties": False,
            },
        }
    ]
}

SCHEMA_ARGUMENTS = [
    {"mode": "x"}, {"mode": "auto"}, {"mode": "한글"}, {"mode": 1}, {"mode": None},
    {"list": [1]}, {"list": [1, 2, 3, 4]}, {"list": [1, "a"]}, {"list": [1, None]}, {"list": [1, 2.0]}, {"list": [True, 1]}, {"list": {}},
    {"f": 0.5}, {"f": 1e20}, {"f": 10**20}, {"f": 0.51}, {"f": 10**20 - 1}, {"f": 1}, {"f": "1"},
    {"g": 9007199254740992}, {"g": 9007199254740993}, {"g": 9007199254740992.0}, {"g": 9007199254740994.0}, {"g": 10**300}, {"g": 10**301}, {"g": 1e300},
    {"any": True}, {"any": 1.0}, {"any": [1, 2.0]}, {"any": [1, 2, 3]}, {"any": {"k": True, "j": [None]}}, {"any": {"j": [None], "k": 1}}, {"any": {"k": 2}},
    {"any": None}, {"any": 0}, {"any": 0.0}, {"any": 2.5}, {"any": "a"}, {"any": "A"},
    {"n": {"a": "b"}}, {"n": {"a": "bb"}}, {"n": {"a": 1}}, {"n": {}}, {"n": []},
    {"s": "a"}, {"s": "ab"}, {"s": "abcd"}, {"s": "abcde"}, {"s": "😀😀"}, {"s": "😀"}, {"s": "가나다라마"},
    {"nested": {}}, {"nested": {"a": []}}, {"nested": {"a": [{"id": 1}, {"id": "x"}]}}, {"nested": {"a": [{"id": 1}, {}]}},
    {"nested": {"a": [{"id": 1, "extra": 2}]}}, {"nested": {"a": "x"}}, {"nested": {"a": [1]}}, {"nested": {"a": [], "b": 1}},
    {"union": "abc"}, {"union": "ab"}, {"union": 10}, {"union": 9}, {"union": []}, {"union": [0]}, {"union": None}, {"union": 1.5}, {"union": {}}, {"union": True},
    {"b": True}, {"b": 1}, {"b": "true"}, {"z": None}, {"z": 0}, {"z": False},
    {"i": -5}, {"i": -6}, {"i": 4}, {"i": 5}, {"i": 4.0}, {"i": True},
    {"free": {"anything": [1, {"x": None}]}}, {"free": None},
    {"typeless-bounds": 2}, {"typeless-bounds": 3}, {"typeless-bounds": "a"}, {"typeless-bounds": "ab"}, {"typeless-bounds": []}, {"typeless-bounds": [1]},
    {"typeless-bounds": True}, {"typeless-bounds": None}, {"typeless-bounds": {}},
    {"other": 1}, {"mode": "auto", "other": 1}, {},
]

SCHEMA_RAW = [
    ("nan-in-enum-field", '{"any":NaN}'),
    ("infinity-number", '{"f":Infinity}'),
    ("negative-infinity-bounds", '{"typeless-bounds":-Infinity}'),
    ("nan-bounds", '{"typeless-bounds":NaN}'),
    ("float-exponent-integer", '{"i":1e0}'),
    ("huge-exponent", '{"g":1e400}'),
    ("duplicate-argument", '{"s":"a","s":"abc"}'),
]

# 시작은 되지만 호출할 때 제약 값이 말이 안 되는 Manifest. Python은 이때 형 오류를 낸다.
ODD_CONSTRAINT_MANIFEST = {
    "tools": [
        {
            "name": "t",
            "description": "d",
            "command": "c",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "len-text": {"type": "string", "minLength": "abc"},
                    "len-numeric-text": {"type": "string", "minLength": "3"},
                    "len-float": {"type": "string", "minLength": 2.9},
                    "len-bool": {"type": "string", "maxLength": True},
                    "len-list": {"type": "string", "maxLength": []},
                    "min-text": {"type": "number", "minimum": "x"},
                    "min-bool": {"type": "number", "minimum": True},
                    "min-list": {"type": "number", "maximum": [1]},
                    "min-object": {"type": "number", "exclusiveMinimum": {}},
                    "items-text": {"type": "array", "maxItems": "1"},
                    "items-bool": {"type": "array", "items": {"type": "integer"}, "minItems": False},
                    "required-object": {"type": "object", "required": ["a"], "properties": {"a": {}}},
                    "enum-empty": {"enum": []},
                },
            },
        }
    ]
}

ODD_CONSTRAINT_ARGUMENTS = [
    {"len-text": "a"}, {"len-numeric-text": "ab"}, {"len-numeric-text": "abc"}, {"len-float": "a"}, {"len-float": "ab"},
    {"len-bool": "a"}, {"len-bool": "ab"}, {"len-list": "a"}, {"min-text": 1}, {"min-text": 1.5}, {"min-bool": 0}, {"min-bool": 1},
    {"min-bool": 0.5}, {"min-list": 1}, {"min-object": 1.0}, {"items-text": [1]}, {"items-text": [1, 2]}, {"items-bool": []},
    {"required-object": {}}, {"required-object": {"a": None}}, {"enum-empty": 1},
]


# NaN·Infinity가 제약 값으로 든 Manifest. NaN은 자기 자신과도 같지 않다.
NAN_CONSTRAINT_MANIFEST = {
    "tools": [
        {
            "name": "t",
            "description": "d",
            "command": "c",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "v": {"enum": [float("nan"), 1, "a", float("inf")]},
                    "low": {"type": "number", "minimum": float("nan")},
                    "high": {"type": "number", "maximum": float("inf")},
                    "under": {"type": "number", "exclusiveMaximum": float("-inf")},
                },
            },
        }
    ]
}

NAN_CONSTRAINT_RAW = [
    '{"v":NaN}', '{"v":Infinity}', '{"v":-Infinity}', '{"v":1}', '{"v":1.0}', '{"v":"a"}', '{"v":2}',
    '{"low":1}', '{"low":NaN}', '{"low":-Infinity}', '{"high":1e308}', '{"high":Infinity}', '{"high":NaN}',
    '{"under":-1e308}', '{"under":-Infinity}', '{"under":NaN}',
]

# 키워드 값이 모두 null인 Manifest. Python은 null을 "없음"으로 본다.
NULL_KEYWORD_MANIFEST = {
    "tools": [
        {
            "name": "t",
            "description": "d",
            "command": "c",
            "inputSchema": {"type": None, "properties": None, "items": None, "required": None, "additionalProperties": None, "anyOf": None, "enum": None},
        }
    ]
}

NULL_KEYWORD_ARGUMENTS = [{}, {"a": 1}, {"a": [None, {"b": 1.5}]}, [1], "x", 5, True]


def group_schema(run: Runner) -> None:
    run.reset_runtimes()
    run.runtimes["A"].reply = OK
    process, _, _ = start(run, "schema", SCHEMA_MANIFEST)
    for index, arguments in enumerate(SCHEMA_ARGUMENTS):
        run.exchange(f"schema/{index:03d}", process, call("t", arguments))
    for name, text in SCHEMA_RAW:
        line = '{"id":1,"method":"tools/call","params":{"name":"t","arguments":' + text + "}}"
        run.exchange(f"schema/raw-{name}", process, raw(line))
    process, _, _ = start(run, "schema-odd", ODD_CONSTRAINT_MANIFEST)
    for index, arguments in enumerate(ODD_CONSTRAINT_ARGUMENTS):
        run.exchange(f"schema/odd-{index:02d}", process, call("t", arguments))
    process, _, _ = start(run, "schema-nan", NAN_CONSTRAINT_MANIFEST)
    for index, text in enumerate(NAN_CONSTRAINT_RAW):
        line = '{"id":1,"method":"tools/call","params":{"name":"t","arguments":' + text + "}}"
        run.exchange(f"schema/nan-{index:02d}", process, raw(line))
    process, _, _ = start(run, "schema-null", NULL_KEYWORD_MANIFEST)
    for index, arguments in enumerate(NULL_KEYWORD_ARGUMENTS):
        run.exchange(f"schema/null-{index:02d}", process, call("t", arguments))
    run.close_hosts()


# 시작 인자와 Manifest -------------------------------------------------------------------------

def _tool(**overrides) -> dict:
    tool = {"name": "t", "description": "d", "command": "c", "inputSchema": {"type": "object"}}
    tool.update(overrides)
    return tool


def _schema(schema) -> dict:
    return {"tools": [_tool(inputSchema=schema)]}


BAD_MANIFESTS = [
    ("list", []),
    ("string", "x"),
    ("no-tools", {}),
    ("empty-tools", {"tools": []}),
    ("null-tools", {"tools": None}),
    ("object-tools", {"tools": {}}),
    ("object-tools-with-key", {"tools": {"a": 1}}),
    ("string-tools", {"tools": "ab"}),
    ("number-tools", {"tools": 5}),
    ("tool-not-object", {"tools": ["x"]}),
    ("tool-list", {"tools": [[1]]}),
    ("tool-null", {"tools": [None]}),
    ("missing-name", {"tools": [{"description": "d", "command": "c", "inputSchema": {}}]}),
    ("missing-description", {"tools": [{"name": "t", "command": "c", "inputSchema": {}}]}),
    ("missing-command", {"tools": [{"name": "t", "description": "d", "inputSchema": {}}]}),
    ("missing-schema", {"tools": [{"name": "t", "description": "d", "command": "c"}]}),
    ("schema-null", _schema(None)),
    ("schema-list", _schema([])),
    ("schema-true", _schema(True)),
    ("unsupported-keyword", _schema({"pattern": "x"})),
    ("unsupported-nested", _schema({"properties": {"a": {"format": "x"}}})),
    ("unsupported-in-items", _schema({"items": {"uniqueItems": True}})),
    ("unsupported-in-additional", _schema({"additionalProperties": {"const": 1}})),
    ("unsupported-in-any-of", _schema({"anyOf": [{"type": "string"}, {"not": {}}]})),
    ("type-unknown", _schema({"type": "float"})),
    ("type-empty-list", _schema({"type": []})),
    ("type-number", _schema({"type": 5})),
    ("type-mixed-list", _schema({"type": ["string", 1]})),
    ("type-object", _schema({"type": {}})),
    ("type-list-unknown", _schema({"type": ["string", "any"]})),
    ("properties-list", _schema({"properties": []})),
    ("properties-child-string", _schema({"properties": {"a": "x"}})),
    ("properties-child-true", _schema({"properties": {"a": True}})),
    ("items-false", _schema({"items": False})),
    ("items-list", _schema({"items": [{}]})),
    ("required-string", _schema({"required": "a"})),
    ("required-mixed", _schema({"required": ["a", 1]})),
    ("additional-string", _schema({"additionalProperties": "x"})),
    ("additional-number", _schema({"additionalProperties": 0})),
    ("any-of-empty", _schema({"anyOf": []})),
    ("any-of-object", _schema({"anyOf": {}})),
    ("any-of-child-string", _schema({"anyOf": ["x"]})),
    ("enum-string", _schema({"enum": "a"})),
    ("enum-object", _schema({"enum": {}})),
    ("duplicate-names", {"tools": [_tool(), _tool()]}),
    ("duplicate-after-str", {"tools": [_tool(name=1), _tool(name="1")]}),
]

GOOD_MANIFESTS = [
    ("minimal", {"tools": [_tool()]}),
    ("names-from-other-types", {"serverName": 12, "serverVersion": None, "tools": [_tool(name=1.5, description=None, command=True), _tool(name=["a", 'b"', "it's"], description={"k": "v"}, command=7)]}),
    ("server-name-list", {"serverName": ["x", 1, None, True, 2.50, {"a": "b'c"}], "serverVersion": "", "tools": [_tool()]}),
    ("annotations", _schema({"$schema": "s", "$id": "i", "title": "t", "description": "d", "default": {"a": [1]}, "examples": [1], "deprecated": True, "readOnly": False, "writeOnly": False, "type": "object"})),
    ("null-keywords", _schema({"type": None, "properties": None, "items": None, "required": None, "additionalProperties": None, "anyOf": None, "enum": None})),
    ("additional-true", _schema({"additionalProperties": True})),
    ("additional-schema", _schema({"additionalProperties": {"type": "integer"}})),
    ("empty-required", _schema({"required": []})),
    ("order-kept", {"tools": [_tool(name="z"), _tool(name="a"), _tool(name="m")], "serverName": "ordered"}),
    ("korean", {"serverName": "한글 서버", "tools": [_tool(name="한글", description="설명 \"따옴표\" \\ \n 줄", command="명령")]}),
]


def group_startup(run: Runner) -> None:
    run.reset_runtimes()
    work = run.fresh_dir("startup")
    runtime = run.runtimes["A"]
    session = write_json(work / "session.json", session_for(runtime), 1)
    tools = write_json(work / "tools.json", {"tools": [_tool()]})
    probe = INIT + message("tools/list", request_id=2)

    def launch(case: str, args, stdin: bytes = probe, **env: str) -> None:
        run.run_to_exit(f"startup/{case}", args, stdin, cwd=work, **env)

    # 인자 해석
    launch("no-arguments", [])
    launch("tools-only", ["--tools-file", tools], USERPROFILE=str(work / "no-home"))
    launch("session-only", ["--session-file", session])
    launch("both", ["--session-file", session, "--tools-file", tools])
    launch("equals-form", [f"--session-file={session}", f"--tools-file={tools}"])
    launch("abbreviated", ["--session-f", session, "--tools", tools])
    launch("ambiguous-abbreviation", ["--session", session, "--tools-file", tools])
    launch("unknown-option", ["--zzz", "--tools-file", tools, "--session-file", session])
    launch("unknown-short-option", ["-x", "--tools-file", tools, "--session-file", session])
    launch("positional", ["extra", "--tools-file", tools, "--session-file", session])
    launch("missing-value", ["--session-file", session, "--tools-file"])
    launch("missing-value-before-option", ["--tools-file", "--session-file", session])
    launch("repeated-last-wins", ["--tools-file", work / "nope.json", "--tools-file", tools, "--session-file", session])
    launch("repeated-last-loses", ["--tools-file", tools, "--tools-file", work / "nope.json", "--session-file", session])
    launch("double-dash-end", ["--session-file", session, "--tools-file", tools, "--"])
    launch("double-dash-extra", ["--session-file", session, "--tools-file", tools, "--", "x"])
    launch("empty-equals", ["--session-file", session, "--tools-file="])
    launch("value-negative-number", ["--tools-file", tools, "--session-file", session, "--session-name", "-5"])
    launch("value-dash-word", ["--tools-file", tools, "--session-file", session, "--session-name", "-abc"])
    launch("value-dash-with-space", ["--tools-file", tools, "--session-file", session, "--session-name", "-a b"])
    launch("value-dash-equals", ["--tools-file", tools, "--session-file", session, "--session-name=-abc"])
    launch("value-double-dash", ["--tools-file", tools, "--session-file", session, "--session-name", "--"])
    launch("value-double-dash-then-option", ["--tools-file", tools, "--session-name", "--", "--session-file", session])
    launch("equals-double-dash-name", ["--tools-file", tools, "--session-file", session, "--session-name=--"])
    launch("equals-double-dash-tools", ["--session-file", session, "--tools-file=--"])
    launch("equals-double-dash-session", ["--tools-file", tools, "--session-file=--"])
    launch("equals-option-like-value", ["--tools-file", tools, "--session-file", session, "--session-name=--tools-file"])
    launch("equals-twice", ["--tools-file", tools, "--session-file", session, "--session-name=a=b"])
    launch("relative-paths", ["--session-file", "session.json", "--tools-file", "./tools.json"])
    launch("forward-slashes", ["--session-file", str(session).replace("\\", "/"), "--tools-file", str(tools).replace("\\", "/")])
    launch("stdin-empty", ["--session-file", session, "--tools-file", tools], b"")
    launch("stdin-no-final-newline", ["--session-file", session, "--tools-file", tools], b'{"id":1,"method":"ping"}')
    launch("stdin-final-carriage-return", ["--session-file", session, "--tools-file", tools], b'{"id":1,"method":"ping"}\r')
    launch("stdin-two-without-final-newline", ["--session-file", session, "--tools-file", tools], b'{"id":1,"method":"ping"}\n{"id":2,"method":"ping"}')

    # 환경 변수
    launch("env-both", [], GAME_RUNTIME_MCP_TOOLS=str(tools), GAME_RUNTIME_MCP_SESSION=str(session))
    launch("env-tools-cli-session", ["--session-file", session], GAME_RUNTIME_MCP_TOOLS=str(tools))
    launch("env-overridden-by-cli", ["--tools-file", tools, "--session-file", session], GAME_RUNTIME_MCP_TOOLS=str(work / "nope.json"), GAME_RUNTIME_MCP_SESSION=str(work / "nope.json"))
    launch("env-session-empty-cli", ["--tools-file", tools, "--session-file", ""], GAME_RUNTIME_MCP_SESSION=str(session), USERPROFILE=str(work / "no-home"))

    # 도움말은 문구가 구현마다 다르므로 종료 코드만 본다.
    for name, args in (("help-short", ["-h"]), ("help-long", ["--help"]), ("help-abbreviated", ["--he"]), ("help-with-others", ["--tools-file", tools, "--help"])):
        result = run.run_to_exit(f"startup/_{name}", args, b"", cwd=work)
        run.record(f"startup/{name}", {"exit": result["exit"]})
        del run.records[f"startup/_{name}"]

    # 세션 파일
    def session_case(case: str, content, encoding: str = "utf-8") -> None:
        path = work / f"session-{case}.json"
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content if isinstance(content, str) else json.dumps(content), encoding=encoding)
        launch(f"session-{case}", ["--session-file", path, "--tools-file", tools])

    launch("session-missing", ["--session-file", work / "none.json", "--tools-file", tools])
    launch("session-is-directory", ["--session-file", work, "--tools-file", tools])
    session_case("invalid-json", "{")
    session_case("empty", "")
    session_case("list", [])
    session_case("non-loopback", session_for(runtime, endpoint="http://192.168.0.10:1/"))
    session_case("name-address", session_for(runtime, endpoint=f"http://localhost:{runtime.port}/"))
    session_case("missing-endpoint", {"token": "t"})
    session_case("missing-token", {"endpoint": f"http://127.0.0.1:{runtime.port}/"})
    session_case("bom", "\ufeff" + json.dumps(session_for(runtime)))
    session_case("utf16", json.dumps(session_for(runtime)), encoding="utf-16")
    session_case("invalid-utf8", b'{"endpoint":"\xff"}')
    session_case("nan-fields", '{"endpoint":"http://127.0.0.1:%d/","token":"t","extra":NaN}' % runtime.port)

    # Manifest
    launch("tools-missing", ["--session-file", session, "--tools-file", work / "none.json"])
    launch("tools-is-directory", ["--session-file", session, "--tools-file", work])
    for name, content in (("invalid-json", "{"), ("empty", ""), ("bom", "\ufeff" + json.dumps({"tools": [_tool()]})), ("nan-default", '{"tools":[{"name":"t","description":"d","command":"c","inputSchema":{"default":NaN,"examples":[Infinity,-0.0,1e5]}}]}')):
        path = work / f"tools-text-{name}.json"
        path.write_text(content, encoding="utf-8")
        launch(f"tools-text-{name}", ["--session-file", session, "--tools-file", path])
    for name, manifest in BAD_MANIFESTS:
        path = write_json(work / f"bad-{name}.json", manifest)
        launch(f"manifest-bad-{name}", ["--session-file", session, "--tools-file", path])
    for name, manifest in GOOD_MANIFESTS:
        path = write_json(work / f"good-{name}.json", manifest)
        launch(f"manifest-good-{name}", ["--session-file", session, "--tools-file", path])
    launch("manifest-unity-sample", ["--session-file", session, "--tools-file", UNITY_TOOLS])
    # Tool manifests only: examples/ also holds agent-settings.example.json, which is not a manifest.
    for path in sorted((REPO / "examples").glob("*tools*.json")):
        launch(f"manifest-example-{path.stem}", ["--session-file", session, "--tools-file", path])


# stdin 줄 처리 --------------------------------------------------------------------------------

PING = b'{"id":1,"method":"ping"}'

STDIN_CASES = [
    ("lf", PING + b"\n"),
    ("crlf", PING + b"\r\n"),
    ("cr", PING + b"\r"),
    ("cr-inside", b'{"id":1,\r"method":"ping"}\n'),
    ("crlf-inside", b'{"id":1,\r\n"method":"ping"}\n'),
    ("two-in-one-write", PING + b"\n" + b'{"id":2,"method":"ping"}\n'),
    ("blank-lines-between", b"\n\r\n\r" + PING + b"\n\n"),
    ("tab-line", b"\t\n"),
    ("vertical-tab-line", b"\x0b\n"),
    ("form-feed-line", b"\x0c\n"),
    ("file-separator-line", b"\x1c\x1d\x1e\x1f\n"),
    ("next-line-char-line", "\u0085\n".encode()),
    ("nbsp-line", "\u00a0\n".encode()),
    ("unicode-spaces-line", "\u1680\u2000\u200a\u2028\u2029\u202f\u205f\u3000\n".encode()),
    ("zero-width-space-line", "\u200b\n".encode()),
    ("bom-line", "\ufeff\n".encode()),
    ("bom-before-json", "\ufeff".encode() + PING + b"\n"),
    ("nul-line", b"\x00\n"),
    ("nbsp-around-json", "\u00a0".encode() + PING + "\u00a0\n".encode()),
    ("vertical-tab-around-json", b"\x0b" + PING + b"\x0b\n"),
    ("korean-method", '{"id":"한글","method":"없는/메서드 \u2028 \u007f"}\n'.encode()),
    ("control-chars-echo", b'{"id":1,"method":"\\u0000\\u001f\\u007f\\u0080\\u009f\\u00a0"}\n'),
    ("astral-echo", '{"id":"😀","method":"😀\\ud83d\\ude00"}\n'.encode()),
    ("invalid-utf8-forwarded", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"a":"\xff\xfe","b":"\xed\xa0\x80","c":"\xc3","d":"\xe2\x82","e":"\xf0\x9f\x98","f":"\xc0\xaf","g":"ok\xe2\x82\xacok"}}}\n'),
    ("invalid-utf8-key-forwarded", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"\x80k":1}}}\n'),
    ("long-string", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"a":"' + "가나다라".encode() * 100_000 + b'"}}}\n'),
    ("many-keys", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{' + ",".join(f'"k{i % 700}":{i}' for i in range(2000)).encode() + b"}}}\n"),
    ("nested-50", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"a":' + b'[{"x":' * 50 + b"1" + b"}]" * 50 + b"}}}\n"),
    # 단일 실행 파일이 읽는 깊이(1,000단계) 안쪽은 답이 같아야 한다.
    ("nested-900-arguments", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"a":' + b"[" * 900 + b"]" * 900 + b"}}}\n"),
    ("nested-900-objects", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":' + b'{"k":' * 900 + b"1" + b"}" * 900 + b"}}\n"),
    ("nested-900-id", b'{"id":' + b"[" * 900 + b"]" * 900 + b',"method":"ping"}\n'),
    # 두 구현 모두 못 읽는 깊이에서는 같은 오류를 낸다.
    ("nested-3000-id", b'{"id":' + b"[" * 3000 + b"]" * 3000 + b',"method":"ping"}\n'),
    ("nested-3000-arguments", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"a":' + b"[" * 3000 + b"]" * 3000 + b"}}}\n"),
    ("nested-3000-objects", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":' + b'{"k":' * 3000 + b"1" + b"}" * 3000 + b"}}\n"),
    ("nested-100000-unclosed", b"[" * 100_000 + b"\n"),
    # 4,300자리까지는 정수로 읽고, 한 자리만 넘어도 두 구현이 같은 오류를 낸다.
    ("int-4300-digits-forwarded", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"n":' + b"9" * 4300 + b"}}}\n"),
    ("int-4301-digits", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"n":' + b"9" * 4301 + b"}}}\n"),
    ("float-4301-digits-forwarded", b'{"id":1,"method":"tools/call","params":{"name":"echo","arguments":{"n":' + b"9" * 4301 + b"e0}}}\n"),
]


def group_stdin(run: Runner) -> None:
    run.reset_runtimes()
    process, _, _ = start(run, "stdin", OPEN_MANIFEST)
    for name, data in STDIN_CASES:
        run.exchange(f"stdin/{name}", process, data)
    run.close_hosts()


# JSON 표기 무작위 대조 ------------------------------------------------------------------------

def _random_number_text(rng: random.Random) -> str:
    kind = rng.randrange(9)
    if kind == 0:
        return str(rng.randint(-10, 10))
    if kind == 1:
        return str(rng.randint(-(10**40), 10**40))
    if kind == 2:
        return repr(rng.uniform(-1e6, 1e6))
    if kind == 3:
        return f"{rng.randint(1, 9999)}e{rng.randint(-330, 310)}"
    if kind == 4:
        return f"{'-' if rng.random() < 0.5 else ''}{rng.randint(0, 999)}.{rng.randint(0, 10**rng.randint(1, 20)):0{rng.randint(1, 20)}d}"
    if kind == 5:
        return f"{rng.randint(0, 9)}.{rng.randint(0, 999)}E{rng.choice(['', '+', '-'])}{rng.randint(0, 30)}"
    if kind == 6:
        return rng.choice(["0", "-0", "0.0", "-0.0", "0e0", "1e16", "1e15", "9999999999999998", "1e-5", "1e-4", "0.0001", "0.00001", "1e22", "1e23", "5e-324", "2.2250738585072014e-308", "1.7976931348623157e308", "4.35", "0.1", "0.30000000000000004", "123456789012345680000", "1e21", "9007199254740993"])
    if kind == 7:
        # 정확히 표현되는 값의 한가운데 근처. 반올림 방향이 드러나는 값들이다.
        base = rng.randint(1, 2**53)
        return f"{base}.5" if rng.random() < 0.5 else f"{base}{rng.randint(0, 999):03d}"
    return repr(rng.random() * 10 ** rng.randint(-20, 20))


def _random_string(rng: random.Random) -> str:
    alphabet = ["a", "B", "0", " ", '"', "\\", "/", "\n", "\t", "\r", "\b", "\f", "\x00", "\x1f", "\x7f", "\x80", "\xa0", "é", "한", "글", "\u2028", "\u2029", "\ufeff", "\ufffd", "😀", "𝄞", "'", "<", "&", "\u200b", "\ue000"]
    return "".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 12)))


def _random_json_text(rng: random.Random, depth: int = 0) -> str:
    """파이썬이 받아들이는 JSON 글자를 직접 만든다. 숫자 표기와 이스케이프 방식을 고르게 섞는다."""

    kind = rng.randrange(10 if depth < 4 else 6)
    if kind in (0, 1):
        return _random_number_text(rng)
    if kind in (2, 3):
        text = _random_string(rng)
        if rng.random() < 0.5:
            return json.dumps(text, ensure_ascii=True)
        return json.dumps(text, ensure_ascii=False)
    if kind == 4:
        return rng.choice(["true", "false", "null"])
    if kind == 5:
        return rng.choice(["NaN", "Infinity", "-Infinity", '"\\ud83d\\ude00"', '"\\/"', '"\\u0041\\u00e9\\uD55C"'])
    spacer = rng.choice(["", " ", "\t", " \r\n "])
    if kind in (6, 7):
        items = [_random_json_text(rng, depth + 1) for _ in range(rng.randrange(0, 5))]
        return "[" + spacer + ("," + spacer).join(items) + spacer + "]"
    pairs = []
    for _ in range(rng.randrange(0, 5)):
        key = json.dumps(rng.choice(["a", "b", "ok", "한", "", "k k", "a"]) if rng.random() < 0.7 else _random_string(rng), ensure_ascii=rng.random() < 0.5)
        pairs.append(key + spacer + ":" + spacer + _random_json_text(rng, depth + 1))
    return "{" + spacer + ("," + spacer).join(pairs) + spacer + "}"


def group_json(run: Runner) -> None:
    """같은 JSON 글자를 인자로도 넣고 Runtime 응답으로도 돌려줘, 내보내는 표기까지 비교한다."""

    run.reset_runtimes()
    runtime = run.runtimes["A"]
    process, _, _ = start(run, "json", OPEN_MANIFEST)
    rng = random.Random(20261226)
    for index in range(400):
        text = _random_json_text(rng)
        reply_body = _random_json_text(rng) if rng.random() < 0.5 else '{"ok":' + _random_json_text(rng) + ',"v":' + text + "}"
        runtime.reply = http_reply(reply_body.encode("utf-8", "surrogatepass"))
        line = '{"id":' + _random_json_text(rng, 3) + ',"method":"tools/call","params":{"name":"echo","arguments":{"v":' + text + "}}}"
        run.exchange(f"json/{index:03d}", process, line.encode("utf-8", "surrogatepass") + b"\n")
    run.close_hosts()


GROUPS = [group_messages, group_schema, group_startup, group_stdin, group_json]
