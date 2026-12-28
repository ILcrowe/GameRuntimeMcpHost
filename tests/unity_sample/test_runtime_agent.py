"""Unity 샘플의 맡길 일 Tool Manifest(`runtime-agent.tools.json`)가 브리지 코드와 맞는지 본다.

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

MANIFEST = UNITY / "runtime-agent.tools.json"
SUFFIXES = ("pending", "submit", "fail", "progress")
FIELD_TYPES = {"integer": "int", "boolean": "bool", "string": "string"}


def tools() -> dict[str, dict]:
    manifest = json.loads(MANIFEST.read_text("utf-8"))
    return {tool["name"]: tool for tool in manifest["tools"]}


class RuntimeAgentManifestTests(unittest.TestCase):
    def test_commands_exist_in_the_bridge(self):
        source = (UNITY / "Runtime" / "GameRuntimeAgentQueue.cs").read_text("utf-8")
        routes = tools()
        self.assertEqual(len(routes), len(SUFFIXES))
        for suffix in SUFFIXES:
            with self.subTest(suffix=suffix):
                tool = routes["runtime_agent_" + suffix]
                self.assertEqual(tool["command"], "runtime.agent." + suffix)
                self.assertIn('"' + tool["command"] + '"', source)

    def test_payload_names_are_the_fields_the_bridge_reads(self):
        source = (UNITY / "Runtime" / "GameRuntimeAgentQueue.cs").read_text("utf-8")
        for tool in tools().values():
            for name, schema in tool["inputSchema"]["properties"].items():
                with self.subTest(tool=tool["name"], field=name):
                    kind = FIELD_TYPES[schema["type"]]
                    self.assertIn(f"public {kind} {name} =", source)


@unittest.skipIf(
    sys.platform != "win32" or native_executable() is None,
    "the native host is not built (run cargo build --release in rust/)",
)
class RuntimeAgentHostTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = Path(tempfile.mkdtemp(prefix="grmh-unity-agent-"))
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
        lines = self.host.exchange(call("runtime_agent_" + suffix, arguments))
        self.assertEqual(len(lines), 1, lines)
        return json.loads(lines[0])

    def test_arguments_reach_the_runtime_unchanged(self):
        pending = {"requests": [{"requestId": "a1", "kind": "gm", "content": "한 줄"}], "remaining": 0}
        for suffix, args, result in [
            ("pending", {}, pending),
            ("pending", {"limit": 64}, pending),
            ("pending", {"idsOnly": True}, {"requestIds": ["a1"]}),
            ("submit", dict(requestId="a1", result='{"narration":"답"}'), {"accepted": True, "remaining": 0}),
            ("submit", dict(requestId="a1", result="답", meta='{"model":"m1"}'), {"accepted": True, "remaining": 0}),
            ("progress", dict(requestId="a1", text="쓰는 중"), {"accepted": True, "remaining": 1}),
            ("progress", dict(requestId="a1", text=""), {"accepted": True, "remaining": 1}),
            ("fail", dict(requestId="a1", code="provider_failed"), {"accepted": True, "remaining": 0}),
            ("fail", dict(requestId="a1", code="provider_failed", message=""), {"accepted": True, "remaining": 0}),
        ]:
            with self.subTest(suffix=suffix, args=args):
                self.runtime.reset()
                self.runtime.reply = ok_reply(result=result)
                response = self.call(suffix, args)["result"]
                self.assertFalse(response["isError"])
                self.assertEqual(
                    json.loads(response["content"][0]["text"]), {"ok": True, "result": result}
                )
                self.assertEqual(len(self.runtime.requests), 1)
                sent = json.loads(self.runtime.requests[0]["body"])
                self.assertEqual(sent["command"], "runtime.agent." + suffix)
                self.assertEqual(sent["payload"], args)

    def test_schema_blocks_malformed_input_before_rpc(self):
        for suffix, args in [
            ("pending", {"limit": 0}),
            ("pending", {"limit": 65}),
            ("pending", {"limit": "8"}),
            ("pending", {"kind": "gm"}),
            ("pending", {"idsOnly": "true"}),
            ("submit", dict(requestId="a1", result="답", meta={"model": "m1"})),
            ("submit", dict(requestId="a1", result="답", meta="m" * 20001)),
            ("progress", dict(requestId="a1")),
            ("progress", dict(text="글")),
            ("progress", dict(requestId="a1", text="a" * 200001)),
            ("progress", dict(requestId="a1", text="글", result="답")),
            ("submit", dict(requestId="a1")),
            ("submit", dict(result="답")),
            ("submit", dict(requestId="", result="답")),
            ("submit", dict(requestId="a1", result="")),
            ("submit", dict(requestId="a1", result={"narration": "답"})),
            ("submit", dict(requestId="a" * 65, result="답")),
            ("fail", dict(requestId="a1")),
            ("fail", dict(requestId="a1", code="")),
            ("fail", dict(requestId="a1", code="x", message="가" * 2001)),
            ("fail", dict(requestId="a1", code="x", result="답")),
        ]:
            with self.subTest(suffix=suffix, args=args):
                self.assertEqual(self.call(suffix, args)["error"]["code"], -32602)
                self.assertEqual(self.runtime.requests, [])

    def test_closed_request_is_a_tool_error(self):
        self.runtime.reply = ok_reply(ok=False, error={"code": "request_not_found"})
        self.assertTrue(self.call("submit", dict(requestId="a1", result="답"))["result"]["isError"])


if __name__ == "__main__":
    unittest.main()
