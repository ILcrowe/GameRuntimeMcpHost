import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

ROOT = Path(__file__).resolve().parents[1]
UNITY = ROOT / "examples" / "unity"
sys.path.insert(0, str(ROOT / "src"))

from game_runtime_mcp_host import McpHost


class RuntimeInputTests(unittest.TestCase):
    def setUp(self):
        manifest = json.loads((UNITY / "runtime-input.tools.json").read_text("utf-8"))
        self.client = Mock()
        self.client.call.return_value = {"ok": True, "result": {"busy": True}}
        self.host = McpHost(self.client, manifest)

    def call(self, suffix, arguments):
        return self.host.handle({
            "id": 1, "method": "tools/call",
            "params": {"name": "runtime_input_" + suffix, "arguments": arguments},
        })

    def test_opt_in_routes_match_bridge_and_preserve_arguments(self):
        source = (UNITY / "Runtime" / "GameRuntimeInputHandler.cs").read_text("utf-8")
        self.assertEqual(len(self.host.routes), 5)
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
                command = "runtime.input." + suffix
                self.assertIn('"' + command + '"', source)
                response = self.call(suffix, args)["result"]
                self.assertFalse(response["isError"])
                self.assertEqual(json.loads(response["content"][0]["text"]), self.client.call.return_value)
                self.client.call.assert_called_once_with(command, args)
                self.client.reset_mock()

    def test_text_panel_fallback_is_opt_in(self):
        schema = self.host.routes["runtime_input_text"].input_schema
        self.assertIs(schema["properties"]["uiToolkit"]["default"], False)
        self.assertNotIn("uiToolkit", schema["required"])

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
                self.client.call.assert_not_called()

    def test_driver_failure_is_a_tool_error(self):
        self.client.call.return_value = {"ok": False, "error": {"code": "input_unavailable"}}
        self.assertTrue(self.call("status", {})["result"]["isError"])
