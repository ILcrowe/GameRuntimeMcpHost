from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
import time
from unittest.mock import Mock
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from game_runtime_agent_session import (
    JsonRpcStdioClient,
    ProviderSessionDescriptor,
    batch_command_line,
    windows_process_command,
)
from game_runtime_grok_session import (
    GrokConsentDenied,
    GrokHeadlessSession,
    GrokSessionConsent,
)


class _CapturingRpcClient(JsonRpcStdioClient):
    def __init__(self):
        super().__init__(["fake"], include_jsonrpc=True, name="test-rpc")
        self.writes = []

    def _write(self, payload):
        self.writes.append(payload)


class _Completed:
    def __init__(self, returncode=0, stdout="", stderr=""):
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


class _QueueRunner:
    def __init__(self, results):
        self.results = list(results)
        self.calls = []

    def __call__(self, command, **kwargs):
        self.calls.append((command, kwargs))
        result = self.results.pop(0)
        if isinstance(result, BaseException):
            raise result
        return result


class _ProfiledHeadlessSession(GrokHeadlessSession):
    """Conversation-only fixture for the shared headless implementation.

    The shipped class refuses to launch over the headless transport. As
    GrokPersistentSession does, this fixture evaluates the same consent object for
    the profiled transport; decision, scope and runtime-profile checks still run.
    """

    def _require_start_consent(self, *, expected_scope=None):
        self.consent.require_start(
            expected_scope=str(self.state_root) if expected_scope is None else expected_scope,
            transport="acp",
        )


def _approved_consent(state_root):
    root = str(Path(state_root).resolve())
    consent = GrokSessionConsent("approved", root)
    consent.bind_runtime_profile(root, "test-only-profile")
    return consent


class AgentSessionPrimitiveTests(unittest.TestCase):
    def test_notification_wait_checks_cancellation_and_keeps_reply_and_deadline(self):
        client = _CapturingRpcClient()
        client.process = Mock()
        client.process.poll.return_value = None
        calls = []
        def check():
            calls.append(True)
            if len(calls) == 2:
                raise RuntimeError("game cancelled")
        started = time.monotonic()
        with self.assertRaisesRegex(RuntimeError, "game cancelled"):
            client.wait_for_notification(lambda _: False, timeout=30, wait_check=check)
        self.assertLess(time.monotonic() - started, 2)
        client._messages.put({"method": "done"})
        self.assertEqual(client.wait_for_notification(lambda m: m.get("method") == "done",
            timeout=1, wait_check=lambda: None), {"method": "done"})
        with self.assertRaises(TimeoutError):
            client.wait_for_notification(lambda _: False, timeout=0.1, wait_check=lambda: None)

    def test_silent_provider_can_be_cancelled_without_waiting_for_deadline(self):
        client = _CapturingRpcClient()
        client.process = Mock()
        client.process.poll.return_value = None
        calls = []
        def check():
            calls.append(True)
            if len(calls) == 3:
                raise RuntimeError("game cancelled")
        started = time.monotonic()
        with self.assertRaisesRegex(RuntimeError, "game cancelled"):
            client.request("session/prompt", {}, timeout=30, wait_check=check)
        self.assertLess(time.monotonic() - started, 2)
        self.assertEqual(len(client.writes), 1)

    def test_checked_wait_keeps_normal_reply_and_deadline(self):
        client = _CapturingRpcClient()
        client.process = Mock()
        client.process.poll.return_value = None
        client._messages.put({"id": 1, "result": {"ok": True}})
        self.assertEqual(client.request("test", wait_check=lambda: None), {"ok": True})
        with self.assertRaises(TimeoutError):
            client.request("test", timeout=0.1, wait_check=lambda: None)

    def test_acp_permission_request_is_rejected(self):
        client = _CapturingRpcClient()
        client._handle_unsolicited(
            {
                "jsonrpc": "2.0",
                "id": 44,
                "method": "session/request_permission",
                "params": {
                    "options": [
                        {"optionId": "allow", "kind": "allow_once"},
                        {"optionId": "reject", "kind": "reject_once"},
                    ]
                },
            },
            None,
        )
        self.assertEqual(client.writes[0]["result"]["outcome"]["optionId"], "reject")

    def test_provider_descriptor_round_trip(self):
        with tempfile.TemporaryDirectory() as temp:
            descriptor = ProviderSessionDescriptor(Path(temp) / "provider_sessions.json")
            descriptor.write_id("grok", "session-a")
            self.assertEqual(descriptor.read_id("grok"), "session-a")


class GrokHeadlessSessionTests(unittest.TestCase):
    schema = {
        "type": "object",
        "properties": {"narration": {"type": "string"}},
        "required": ["narration"],
        "additionalProperties": False,
    }

    @staticmethod
    def _success(session_id, narration):
        return _Completed(
            stdout=json.dumps(
                {
                    "text": json.dumps({"narration": narration}),
                    "structuredOutput": {"narration": narration},
                    "stopReason": "end_turn",
                    "sessionId": session_id,
                    "requestId": "request-1",
                },
                ensure_ascii=False,
            )
        )

    @staticmethod
    def _memory_records(state_root):
        path = Path(state_root) / "memory-stream" / "external-gm.jsonl"
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]

    def test_shipped_headless_transport_never_launches(self):
        for approved in (False, True):
            with self.subTest(approved=approved), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                state = root / "state"
                source_home = root / "source-grok"
                source_home.mkdir()
                runner = _QueueRunner([])
                session = GrokHeadlessSession(
                    state,
                    command="grok",
                    source_grok_home=source_home,
                    consent=_approved_consent(state) if approved else None,
                    process_runner=runner,
                    logger=lambda _: None,
                )
                try:
                    with self.assertRaises(GrokConsentDenied) as denied:
                        session.generate("one", output_schema=self.schema)
                    self.assertEqual(
                        denied.exception.report["reason"],
                        "runtime_profile_required" if approved else "consent_required",
                    )
                    with self.assertRaises(GrokConsentDenied):
                        session.generate_utility("settings", "diag", output_schema=self.schema)
                    self.assertEqual(runner.calls, [])
                    self.assertEqual(session.session_id, "")
                    self.assertFalse((state / "provider_sessions.json").exists())
                    self.assertEqual(self._memory_records(state), [])
                finally:
                    session.close()

    def test_primary_session_is_persisted_and_resumed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source_home = root / "source-grok"
            source_home.mkdir()
            (source_home / "auth.json").write_text("{}", encoding="utf-8")
            runner = _QueueRunner(
                [
                    self._success("session-a", "first"),
                    self._success("session-a", "second"),
                ]
            )
            session = _ProfiledHeadlessSession(
                root / "state",
                command="grok",
                source_grok_home=source_home,
                consent=_approved_consent(root / "state"),
                process_runner=runner,
                logger=lambda _: None,
            )

            try:
                self.assertEqual(
                    session.generate("one", output_schema=self.schema)["narration"],
                    "first",
                )
                self.assertEqual(
                    session.generate("two", output_schema=self.schema)["narration"],
                    "second",
                )

                first_command = runner.calls[0][0]
                second_command = runner.calls[1][0]
                self.assertNotIn("--resume", first_command)
                self.assertIn("--resume", second_command)
                resume_index = second_command.index("--resume")
                self.assertEqual(second_command[resume_index + 1], "session-a")
                self.assertIn("--json-schema", first_command)
                self.assertEqual(
                    ProviderSessionDescriptor(
                        root / "state" / "provider_sessions.json"
                    ).read_id("grok"),
                    "session-a",
                )
                child_env = runner.calls[0][1]["env"]
                self.assertEqual(
                    Path(child_env["GROK_HOME"]).resolve(),
                    source_home.resolve(),
                )
                # Cached authentication stays where it is; nothing is copied into state.
                self.assertFalse((root / "state" / "grok-runtime-home").exists())
                self.assertEqual(list((root / "state").rglob("auth.json")), [])
                self.assertEqual(
                    (source_home / "auth.json").read_text(encoding="utf-8"), "{}"
                )
                self.assertEqual(
                    [
                        (
                            record["type"],
                            record["providerSessionId"],
                            record["payload"]["user"],
                            record["payload"]["assistant"]["narration"],
                        )
                        for record in self._memory_records(root / "state")
                    ],
                    [
                        ("turn", "session-a", "one", "first"),
                        ("turn", "session-a", "two", "second"),
                    ],
                )

                session.set_consent("cancelled")
                with self.assertRaises(GrokConsentDenied):
                    session.generate("three", output_schema=self.schema)
                self.assertEqual(len(runner.calls), 2)
                self.assertEqual(session.session_id, "session-a")
            finally:
                session.close()

    def test_missing_resumed_session_retries_as_new(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            state = root / "state"
            (root / "source-grok").mkdir()
            ProviderSessionDescriptor(state / "provider_sessions.json").write_id(
                "grok", "missing-session"
            )
            runner = _QueueRunner(
                [
                    _Completed(
                        returncode=1,
                        stdout=json.dumps(
                            {
                                "type": "error",
                                "message": "Couldn't start session: Path not found.",
                            }
                        ),
                    ),
                    self._success("replacement-session", "recovered"),
                ]
            )
            session = _ProfiledHeadlessSession(
                state,
                command="grok",
                source_grok_home=root / "source-grok",
                consent=_approved_consent(state),
                process_runner=runner,
                logger=lambda _: None,
            )

            try:
                result = session.generate("recover", output_schema=self.schema)
                self.assertEqual(result["narration"], "recovered")
                self.assertIn("--resume", runner.calls[0][0])
                self.assertNotIn("--resume", runner.calls[1][0])
                self.assertEqual(session.session_id, "replacement-session")
                self.assertEqual(
                    ProviderSessionDescriptor(
                        state / "provider_sessions.json"
                    ).read_id("grok"),
                    "replacement-session",
                )
            finally:
                session.close()

    def test_utility_channel_does_not_replace_primary_descriptor(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "source-grok").mkdir()
            runner = _QueueRunner(
                [
                    self._success("primary", "main"),
                    self._success("utility", "diag"),
                ]
            )
            session = _ProfiledHeadlessSession(
                root / "state",
                command="grok",
                source_grok_home=root / "source-grok",
                consent=_approved_consent(root / "state"),
                process_runner=runner,
                logger=lambda _: None,
            )

            try:
                session.generate("main", output_schema=self.schema)
                session.generate_utility("settings", "diag", output_schema=self.schema)
                self.assertNotIn("--resume", runner.calls[1][0])
                self.assertEqual(session.session_id, "primary")
                self.assertEqual(
                    ProviderSessionDescriptor(
                        root / "state" / "provider_sessions.json"
                    ).read_id("grok"),
                    "primary",
                )
            finally:
                session.close()


class BatchCommandLineTests(unittest.TestCase):
    """A .cmd/.bat provider command runs through cmd.exe, which parses the line itself."""

    ARGUMENTS = (
        "hello world",
        'hello" & echo INJECTED & rem "',
        "os=%OS% and 100%",
        "!OS! wow!",
        "a ^ b | c < d > e & f",
        '{"type":"object","properties":{"a":{"type":"string","description":"x & y > z"}}}',
        'path C:\\dir\\ "quoted\\" end\\',
        '\uc548\ub155 "\uc138\uacc4" 100% & \ub05d',
        "",
        "(a) [b] {c} ;,= 'single' `tick` ~",
        "a\tb",
    )

    def test_other_commands_stay_a_list(self):
        command = ["grok.exe", "-p", "line1\nline2 & echo X"]
        self.assertEqual(windows_process_command(command), command)

    def test_line_break_and_nul_are_rejected(self):
        for value in ("line1\nline2", "line1\rline2", "a\x00b"):
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    batch_command_line(["C:\\tools\\grok.cmd", "-p", value])

    def test_script_path_that_cannot_be_quoted_is_rejected(self):
        for script in ('C:\\to"ols\\grok.cmd', "C:\\tools\\"):
            with self.subTest(script=script):
                with self.assertRaises(ValueError):
                    batch_command_line([script, "-p", "x"])

    def test_percent_and_quote_are_written_so_cmd_leaves_them_alone(self):
        line = batch_command_line(["C:\\tools\\grok.cmd", "--flag", 'a"b', "50%"])
        self.assertTrue(line.endswith(' /e:ON /v:OFF /d /c ""C:\\tools\\grok.cmd" --flag "a""b" "50%%cd:~,%""'), line)

    @unittest.skipUnless(os.name == "nt", "cmd.exe is Windows only")
    def test_batch_file_receives_every_argument_unchanged(self):
        with tempfile.TemporaryDirectory(prefix="batch command ") as temp:
            folder = Path(temp)
            (folder / "argv.py").write_text(
                "import json,sys\nsys.stdout.write(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
            )
            shim = folder / "shim.cmd"
            # Same shape as an npm command wrapper: the batch file forwards %* to the program.
            shim.write_text(f'@"{sys.executable}" "%~dp0argv.py" %*\r\n', encoding="utf-8")
            for argument in self.ARGUMENTS:
                with self.subTest(argument=argument):
                    expected = ["--flag", "-p", argument]
                    completed = subprocess.run(
                        windows_process_command([str(shim), *expected]),
                        capture_output=True,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        timeout=30,
                        check=False,
                    )
                    # Anything cmd.exe ran on its own would add text around the JSON.
                    self.assertEqual(completed.stdout, json.dumps(expected), completed.stderr)

    @unittest.skipUnless(os.name == "nt", "cmd.exe is Windows only")
    def test_grok_headless_builds_one_line_for_a_cmd_command(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            shim = root / "grok.cmd"
            shim.write_text("@exit /b 0\r\n", encoding="utf-8")
            session = GrokHeadlessSession(
                root / "state",
                command=str(shim),
                source_grok_home=root,
                consent=GrokSessionConsent("approved", (root / "state").resolve()),
                process_runner=_QueueRunner([]),
                logger=lambda _message: None,
            )
            try:
                command = session._build_command('say "hi" & calc', {"type": "object"})
                self.assertIsInstance(command, str)
                self.assertIn('-p "say ""hi"" & calc"', command)
                with self.assertRaises(ValueError):
                    session._build_command("line1\nline2", {"type": "object"})
            finally:
                session.close()


if __name__ == "__main__":
    unittest.main()
