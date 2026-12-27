"""Unity 샘플의 입력 Tool Manifest(`runtime-input.tools.json`)가 브리지 코드와 맞는지 본다.

Manifest와 C# 소스를 견주는 검사는 늘 돌고, Host를 거치는 검사는 단일 실행 파일을
가짜 Runtime 앞에서 돌린다. 실행 파일이 없으면 그 검사는 건너뛴다(위치는 `tests/parity`와 같다).
"""

import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
UNITY = ROOT / "examples" / "unity"
sys.path.insert(0, str(ROOT / "tests"))

from parity.fake_runtime import FakeRuntime, ok_reply
from parity.harness import HostProcess, base_env, call, native_executable, write_json

MANIFEST = UNITY / "runtime-input.tools.json"


def tools() -> dict[str, dict]:
    manifest = json.loads(MANIFEST.read_text("utf-8"))
    return {tool["name"]: tool for tool in manifest["tools"]}


class RuntimeInputManifestTests(unittest.TestCase):
    def test_opt_in_commands_exist_in_the_bridge(self):
        source = (UNITY / "Runtime" / "GameRuntimeInputHandler.cs").read_text("utf-8")
        routes = tools()
        self.assertEqual(len(routes), 5)
        for suffix in ("status", "mouse", "key", "text", "reset"):
            with self.subTest(suffix=suffix):
                tool = routes["runtime_input_" + suffix]
                self.assertEqual(tool["command"], "runtime.input." + suffix)
                self.assertIn('"' + tool["command"] + '"', source)

    def test_text_panel_fallback_is_opt_in(self):
        schema = tools()["runtime_input_text"]["inputSchema"]
        self.assertIs(schema["properties"]["uiToolkit"]["default"], False)
        self.assertNotIn("uiToolkit", schema["required"])


@unittest.skipIf(
    sys.platform != "win32" or native_executable() is None,
    "the native host is not built (run cargo build --release in rust/)",
)
class RuntimeInputHostTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = Path(tempfile.mkdtemp(prefix="grmh-unity-input-"))
        cls.runtime = FakeRuntime("A")
        session = write_json(
            cls.work / "session.json",
            {
                "protocolVersion": 1,
                "endpoint": f"http://127.0.0.1:{cls.runtime.port}/",
                "token": "test-token",
                "tokenHeader": "X-Game-Runtime-Token",
                "rpcPath": "/rpc",
            },
        )
        cls.host = HostProcess(
            "native", ["--session-file", session, "--tools-file", MANIFEST], base_env(), cls.work
        )

    @classmethod
    def tearDownClass(cls):
        cls.host.close()
        cls.runtime.close()
        shutil.rmtree(cls.work, ignore_errors=True)

    def setUp(self):
        self.runtime.reset()

    def call(self, suffix, arguments):
        lines = self.host.exchange(call("runtime_input_" + suffix, arguments))
        self.assertEqual(len(lines), 1, lines)
        return json.loads(lines[0])

    def test_arguments_reach_the_runtime_unchanged(self):
        reply = {"ok": True, "result": {"busy": True}}
        for suffix, args in [
            ("status", {}),
            ("mouse", dict(action="click", x=0, y=0)),
            ("mouse", dict(action="drag", x=50.5, y=1, toX=0, toY=0, steps=60)),
            ("mouse", dict(action="scroll", x=5, y=9, scrollY=-120)),
            ("mouse", dict(action="scroll", x=5, y=9, scrollX=10, scrollY=0)),
            ("key", dict(action="press", key="Space")),
            ("text", dict(text="테스트")),
            ("text", dict(text="한글", uiToolkit=True)),
            ("text", dict(text="A", uiToolkit=False)),
            ("reset", {}),
        ]:
            with self.subTest(suffix=suffix, args=args):
                self.runtime.reset()
                self.runtime.reply = ok_reply(result={"busy": True})
                response = self.call(suffix, args)["result"]
                self.assertFalse(response["isError"])
                self.assertEqual(json.loads(response["content"][0]["text"]), reply)
                self.assertEqual(len(self.runtime.requests), 1)
                sent = json.loads(self.runtime.requests[0]["body"])
                self.assertEqual(sent["command"], "runtime.input." + suffix)
                self.assertEqual(sent["payload"], args)

    def test_schema_blocks_malformed_input_before_rpc(self):
        for suffix, args in [
            ("status", {"extra": True}),
            ("mouse", dict(action="click", y=0)),
            ("mouse", dict(action="invoke", x=0, y=0)),
            ("mouse", dict(action="drag", x=0, y=1, toX=0)),
            ("mouse", dict(action="drag", x=0, y=1, toX=0, toY=0, steps=61)),
            ("mouse", dict(action="down", x=-1, y=0)),
            ("mouse", dict(action="scroll", x=5, y=9, scrollX=0, scrollY=0)),
            ("mouse", dict(action="scroll", x=5, y=9, scrollY=10001)),
            ("key", dict(action="press", key="")),
            ("text", dict(text="가" * 257)),
            ("text", dict(text="A", uiToolkit="true")),
            ("text", dict(text="A", uiToolkit=1)),
            ("reset", {"command": "execute"}),
        ]:
            with self.subTest(suffix=suffix, args=args):
                self.assertEqual(self.call(suffix, args)["error"]["code"], -32602)
                self.assertEqual(self.runtime.requests, [])

    def test_driver_failure_is_a_tool_error(self):
        self.runtime.reply = ok_reply(ok=False, error={"code": "input_unavailable"})
        self.assertTrue(self.call("status", {})["result"]["isError"])


if __name__ == "__main__":
    unittest.main()
