import fnmatch
import gc
import http.client
import io
import json
import os
import random
import tempfile
import time
import unittest
import urllib.error
import urllib.request
import weakref
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

import sys

sys.path.insert(0, str(Path(__file__).parents[1] / "src"))

from game_runtime_mcp_host import (
    DiscoveringRuntimeClient,
    McpHost,
    RuntimeClient,
    _NoRedirectHandler,
    _descriptor_matches,
    discover_session_file,
    load_json,
)


MANIFEST = {
    "serverName": "test-runtime",
    "tools": [
        {
            "name": "runtime_status",
            "description": "status",
            "command": "runtime.status",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": False,
            },
        }
    ],
}


class RuntimeClientTests(unittest.TestCase):
    def test_status_poll_timeout_reaches_http_and_default_stays_twelve_seconds(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "session.json"
            path.write_text(json.dumps({"endpoint": "http://127.0.0.1:18761", "token": "test"}), encoding="utf-8")
            client = DiscoveringRuntimeClient(Path(temp), "session.json", None)
            with patch("game_runtime_mcp_host.discover_session_file", return_value=path), patch("game_runtime_mcp_host._RUNTIME_OPENER.open") as opened:
                opened.return_value.__enter__.return_value.read.return_value = b'{"ok":true,"result":{}}'
                client.call("master.get_request", {"requestId": "one"}, timeout_seconds=0.5)
                self.assertEqual(opened.call_args.kwargs["timeout"], 0.5)
                client.call("master.get_pending", {})
                self.assertEqual(opened.call_args.kwargs["timeout"], 12)

    def test_runtime_redirects_are_rejected(self):
        request = urllib.request.Request(
            "http://127.0.0.1:43121/rpc",
            method="POST",
        )
        handler = _NoRedirectHandler()

        with self.assertRaises(urllib.error.HTTPError) as context:
            handler.redirect_request(
                request,
                None,
                302,
                "Found",
                {},
                "https://example.com/collect",
            )

        self.assertEqual(302, context.exception.code)
        context.exception.close()

    def test_rejects_non_loopback_endpoint(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "session.json"
            path.write_text(
                json.dumps(
                    {
                        "endpoint": "http://192.168.0.10:18761/",
                        "token": "secret",
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "loopback"):
                RuntimeClient(path)

    def test_reloads_session_when_unity_recreates_descriptor(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "session.json"
            path.write_text(
                json.dumps(
                    {"endpoint": "http://127.0.0.1:18761/", "token": "first"}
                ),
                encoding="utf-8",
            )
            client = RuntimeClient(path)
            time.sleep(0.01)
            path.write_text(
                json.dumps(
                    {"endpoint": "http://127.0.0.1:18762/", "token": "second"}
                ),
                encoding="utf-8",
            )

            client._reload_session_if_changed()

            self.assertEqual(client.endpoint, "http://127.0.0.1:18762/rpc")
            self.assertEqual(client.token, "second")

    def test_discovers_latest_matching_lab_session_without_manual_path(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            older = (
                root
                / "DefaultCompany"
                / "Other"
                / "llm-conversation-lab-runtime-mcp.json"
            )
            newer = (
                root
                / "DefaultCompany"
                / "Lab"
                / "llm-conversation-lab-runtime-mcp.json"
            )
            older.parent.mkdir(parents=True)
            newer.parent.mkdir(parents=True)
            older.write_text(
                json.dumps({"product": "OtherLab"}),
                encoding="utf-8",
            )
            time.sleep(0.01)
            newer.write_text(
                json.dumps({"product": "LLMConversationLab"}),
                encoding="utf-8",
            )

            discovered = discover_session_file(
                root,
                "llm-conversation-lab-runtime-mcp.json",
                "LLMConversationLab",
            )

            self.assertEqual(discovered, newer)

    def test_discovers_requested_runtime_instance_from_descriptor(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            client_one = (
                root
                / "Company"
                / "Game"
                / "game-runtime-mcp-session-client-01.json"
            )
            client_two = (
                root
                / "Company"
                / "Game"
                / "game-runtime-mcp-session-client-02.json"
            )
            client_one.parent.mkdir(parents=True)
            client_one.write_text(
                json.dumps(
                    {
                        "product": "ExampleGame",
                        "instanceId": "client-01",
                        "role": "client",
                    }
                ),
                encoding="utf-8",
            )
            time.sleep(0.01)
            client_two.write_text(
                json.dumps(
                    {
                        "product": "ExampleGame",
                        "instanceId": "client-02",
                        "role": "client",
                    }
                ),
                encoding="utf-8",
            )

            discovered = discover_session_file(
                root,
                "game-runtime-mcp-session.json",
                "ExampleGame",
                instance_id="client-01",
                role="client",
            )

            self.assertEqual(discovered, client_one)

    def test_instance_filter_can_use_unique_session_file_suffix(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            path = (
                root
                / "Company"
                / "Game"
                / "game-runtime-mcp-session-server.json"
            )
            path.parent.mkdir(parents=True)
            path.write_text(
                json.dumps({"product": "ExampleGame"}),
                encoding="utf-8",
            )

            discovered = discover_session_file(
                root,
                "game-runtime-mcp-session.json",
                "ExampleGame",
                instance_id="server",
            )

            self.assertEqual(discovered, path)

    def test_role_filter_does_not_select_a_different_runtime_role(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            path = root / "Company" / "Game" / "game-runtime-mcp-session.json"
            path.parent.mkdir(parents=True)
            path.write_text(
                json.dumps(
                    {
                        "product": "ExampleGame",
                        "instanceId": "server-01",
                        "role": "server",
                    }
                ),
                encoding="utf-8",
            )

            with self.assertRaisesRegex(FileNotFoundError, "role='client'"):
                discover_session_file(
                    root,
                    "game-runtime-mcp-session.json",
                    "ExampleGame",
                    role="client",
                )

    def test_session_descriptor_can_disappear_and_recover_without_restarting_host(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "session.json"
            path.write_text(
                json.dumps(
                    {"endpoint": "http://127.0.0.1:18761/", "token": "first"}
                ),
                encoding="utf-8",
            )
            client = RuntimeClient(path)
            host = McpHost(client, MANIFEST)

            path.unlink()
            unavailable = host.handle(
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {"name": "runtime_status", "arguments": {}},
                }
            )
            self.assertTrue(unavailable["result"]["isError"])

            time.sleep(0.01)
            path.write_text(
                json.dumps(
                    {"endpoint": "http://127.0.0.1:18762/", "token": "second"}
                ),
                encoding="utf-8",
            )
            client._reload_session_if_changed()

            self.assertEqual(client.endpoint, "http://127.0.0.1:18762/rpc")
            self.assertEqual(client.token, "second")

    def test_discovering_client_stays_available_when_game_starts_later(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            client = DiscoveringRuntimeClient(
                root,
                "storyllm-runtime-mcp.json",
                "StoryLLMMaster",
            )
            host = McpHost(client, MANIFEST)
            request = {
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {"name": "runtime_status", "arguments": {}},
            }

            unavailable = host.handle(request)
            self.assertTrue(unavailable["result"]["isError"])

            session = (
                root
                / "DefaultCompany"
                / "StoryLLMMaster"
                / "storyllm-runtime-mcp.json"
            )
            session.parent.mkdir(parents=True)
            session.write_text(
                json.dumps(
                    {
                        "endpoint": "http://127.0.0.1:18761/",
                        "token": "runtime-token",
                        "product": "StoryLLMMaster",
                    }
                ),
                encoding="utf-8",
            )
            with patch.object(
                RuntimeClient,
                "call",
                return_value={"ok": True, "result": {"turn": 1}},
            ):
                available = host.handle(request)

            self.assertFalse(available["result"]["isError"])


def _write_session(
    path: Path,
    port: int,
    product: str = "Game",
    instance_id: str | None = None,
    role: str | None = None,
    token: str | None = None,
) -> Path:
    descriptor = {
        "endpoint": f"http://127.0.0.1:{port}/",
        "token": token or f"token-{port}",
        "product": product,
    }
    if instance_id is not None:
        descriptor["instanceId"] = instance_id
    if role is not None:
        descriptor["role"] = role
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(descriptor), encoding="utf-8")
    return path


def _ok_response() -> MagicMock:
    response = MagicMock()
    response.__enter__.return_value.read.return_value = b'{"ok":true,"result":{}}'
    return response


def _refused() -> urllib.error.URLError:
    return urllib.error.URLError(ConnectionRefusedError(10061, "refused"))


class DiscoveringRuntimeClientMemoryTests(unittest.TestCase):
    """찾은 Session을 기억하는 동작과 다시 찾는 조건."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.first = _write_session(self.root / "Company" / "First" / "session.json", 18761)
        self.client = DiscoveringRuntimeClient(self.root, "session.json", "Game")

        opener = patch("game_runtime_mcp_host._RUNTIME_OPENER.open")
        self.opened = opener.start()
        self.addCleanup(opener.stop)
        self.opened.return_value = _ok_response()

        self.real_discover = discover_session_file
        discover = patch(
            "game_runtime_mcp_host.discover_session_file",
            side_effect=lambda *args: self.real_discover(*args),
        )
        self.discover = discover.start()
        self.addCleanup(discover.stop)

    def _requested_urls(self) -> list[str]:
        return [call.args[0].full_url for call in self.opened.call_args_list]

    def _sent_tokens(self) -> list[str]:
        return [
            call.args[0].get_header("X-game-runtime-token")
            for call in self.opened.call_args_list
        ]

    def _http_error(self, code: int) -> urllib.error.HTTPError:
        error = urllib.error.HTTPError(
            "http://127.0.0.1:18761/rpc", code, "error", {}, None
        )
        self.addCleanup(error.close)
        return error

    def _add_newer_session(self, port: int) -> Path:
        time.sleep(0.01)
        return _write_session(self.root / "Company" / "Second" / "session.json", port)

    def _after_next_full_discovery(self, action) -> None:
        """다음 전체 탐색이 파일을 고른 직후, Host가 그 파일을 쓰기 전에 action을 한 번 실행합니다."""
        pending = [action]

        def discover_then_act(*args):
            found = self.real_discover(*args)
            if pending:
                time.sleep(0.01)
                pending.pop()()
            return found

        self.discover.side_effect = discover_then_act

    def test_remembers_found_session_between_calls(self):
        for _ in range(3):
            self.client.call("runtime.status", {})

        self.assertEqual(self.discover.call_count, 1)
        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18761/rpc"] * 3)

    def test_keeps_remembered_runtime_while_it_answers_even_if_newer_one_appears(self):
        self.client.call("runtime.status", {})
        self._add_newer_session(18762)

        self.client.call("runtime.status", {})

        self.assertEqual(self.discover.call_count, 1)
        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18761/rpc")

    def test_rediscovers_when_descriptor_is_recreated(self):
        self.client.call("runtime.status", {})
        time.sleep(0.01)
        _write_session(self.first, 18763)

        self.client.call("runtime.status", {})

        self.assertEqual(self.discover.call_count, 2)
        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18763/rpc")

    def test_recreated_descriptor_is_checked_against_selectors_again(self):
        self.client.call("runtime.status", {})
        time.sleep(0.01)
        _write_session(self.first, 18763, product="OtherGame")

        with self.assertRaises(FileNotFoundError):
            self.client.call("runtime.status", {})

        self.assertEqual(len(self._requested_urls()), 1)

    def test_rediscovers_when_descriptor_disappears(self):
        self.client.call("runtime.status", {})
        second = self._add_newer_session(18762)
        self.first.unlink()

        self.client.call("runtime.status", {})

        self.assertEqual(self.client.session_file, second)
        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18762/rpc")

    def test_reports_missing_session_then_attaches_when_runtime_returns(self):
        self.client.call("runtime.status", {})
        self.first.unlink()

        with self.assertRaises(FileNotFoundError):
            self.client.call("runtime.status", {})
        self.assertIsNone(self.client.client)
        self.assertIsNone(self.client.session_file)

        _write_session(self.first, 18764)
        self.client.call("runtime.status", {})

        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18764/rpc")

    def test_follows_new_runtime_after_connection_refused(self):
        self.client.call("runtime.status", {})
        self._add_newer_session(18762)
        self.opened.side_effect = [_refused(), _ok_response()]

        self.client.call("runtime.status", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18762/rpc"],
        )
        self.assertEqual(self.discover.call_count, 2)

    def test_does_not_retry_same_session_after_connection_refused(self):
        self.client.call("runtime.status", {})
        self.opened.side_effect = [_refused(), _ok_response()]

        with self.assertRaises(urllib.error.URLError):
            self.client.call("runtime.status", {})

        self.assertEqual(len(self._requested_urls()), 2)
        self.assertIsNone(self.client.client)

    def test_first_call_is_not_retried_after_connection_refused(self):
        self.opened.side_effect = [_refused(), _ok_response()]

        with self.assertRaises(urllib.error.URLError):
            self.client.call("runtime.status", {})

        self.assertEqual(len(self._requested_urls()), 1)
        self.assertIsNone(self.client.client)

    def test_never_resends_command_that_may_have_reached_runtime(self):
        maybe_delivered = [
            TimeoutError("timed out"),
            ConnectionResetError(10054, "reset"),
            urllib.error.URLError(TimeoutError("timed out")),
            urllib.error.URLError(ConnectionResetError(10054, "reset")),
            urllib.error.URLError(ConnectionAbortedError(10053, "aborted")),
            urllib.error.URLError(BrokenPipeError(32, "broken pipe")),
            # 연결 단계 밖에서 올라온 거부는 전달 전이라고 단정하지 않는다.
            ConnectionRefusedError(10061, "refused"),
            self._http_error(400),
            self._http_error(403),
            self._http_error(404),
            self._http_error(407),
            self._http_error(413),
            self._http_error(500),
            self._http_error(502),
            self._http_error(503),
            self._http_error(504),
            http.client.IncompleteRead(b""),
            http.client.BadStatusLine("garbage"),
            ValueError("bad response body"),
        ]
        for failure in maybe_delivered:
            with self.subTest(failure=repr(failure)):
                self.opened.side_effect = None
                self.client.call("runtime.status", {})
                self._add_newer_session(18762)
                sent_before = len(self._requested_urls())
                self.opened.side_effect = [failure, _ok_response()]

                with self.assertRaises(type(failure)):
                    self.client.call("game.move", {})

                self.assertEqual(len(self._requested_urls()), sent_before + 1)
                self.assertIsNone(self.client.client)
                (self.root / "Company" / "Second" / "session.json").unlink()

    def test_rediscovers_on_next_call_after_any_failure(self):
        failures = [
            TimeoutError("timed out"),
            ConnectionResetError(10054, "reset"),
            urllib.error.URLError(TimeoutError("timed out")),
            self._http_error(500),
            self._http_error(504),
            http.client.IncompleteRead(b""),
            ValueError("bad response body"),
        ]
        for failure in failures:
            with self.subTest(failure=repr(failure)):
                time.sleep(0.01)
                _write_session(self.first, 18761)
                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                self.opened.side_effect = None
                client.call("runtime.status", {})
                second = self._add_newer_session(18762)
                self.discover.reset_mock()
                self.opened.side_effect = [failure, _ok_response()]

                with self.assertRaises(type(failure)):
                    client.call("runtime.status", {})
                client.call("runtime.status", {})

                self.assertEqual(self.discover.call_count, 1)
                self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18762/rpc")
                second.unlink()

    def test_remembered_and_resent_calls_keep_caller_timeout(self):
        self.client.call("runtime.status", {})
        self.client.call("master.get_request", {}, timeout_seconds=0.5)
        self.assertEqual(self.opened.call_args.kwargs["timeout"], 0.5)

        self._add_newer_session(18762)
        self.opened.side_effect = [_refused(), _ok_response()]
        self.client.call("runtime.status", {}, timeout_seconds=3)

        timeouts = [call.kwargs["timeout"] for call in self.opened.call_args_list]
        self.assertEqual(timeouts, [12, 0.5, 3, 3])

    def test_resends_only_once_when_new_session_is_also_refused(self):
        self.client.call("runtime.status", {})
        self._add_newer_session(18762)
        self.opened.side_effect = [_refused(), _refused(), _ok_response()]

        with self.assertRaises(urllib.error.URLError):
            self.client.call("runtime.status", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18762/rpc"],
        )
        self.assertIsNone(self.client.client)

    def test_one_call_sends_at_most_twice_while_newer_sessions_keep_appearing(self):
        self.client.call("runtime.status", {})
        ports = iter(range(18790, 18796))

        def start_another_then_refuse(request, timeout=None):
            port = next(ports)
            time.sleep(0.01)
            _write_session(self.root / "Company" / f"Next{port}" / "session.json", port)
            raise _refused()

        self.opened.side_effect = start_another_then_refuse
        with self.assertRaises(urllib.error.URLError):
            self.client.call("game.move", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18790/rpc"],
        )
        self.assertIsNone(self.client.client)

    def test_resends_to_different_session_file_that_publishes_same_endpoint_and_token(self):
        self.client.call("runtime.status", {})
        time.sleep(0.01)
        second = _write_session(
            self.root / "Company" / "Second" / "session.json", 18761, token="token-18761"
        )
        self.opened.side_effect = [_refused(), _ok_response()]

        self.client.call("game.move", {})

        # 같은 Session인지는 Descriptor 파일과 수정 시각으로 본다. 주소와 Token이 같아도 다른 파일이면 다시 보낸다.
        self.assertEqual(self._requested_urls()[1:], ["http://127.0.0.1:18761/rpc"] * 2)
        self.assertEqual(self.client.session_file, second)

    def test_does_not_resend_to_same_session_that_could_not_be_confirmed_again(self):
        self.client.call("runtime.status", {})
        self.opened.side_effect = [_refused(), _ok_response()]

        # 다시 찾은 것이 같은 파일·같은 수정 시각이면, 조건 확인에 실패해 기억하지 못했어도 같은 Session이다.
        with patch.object(DiscoveringRuntimeClient, "_still_selected", return_value=False):
            with self.assertRaises(urllib.error.URLError):
                self.client.call("game.move", {})

        self.assertEqual(len(self._requested_urls()), 2)
        self.assertIsNone(self.client.client)

    def test_resends_when_refused_session_was_recreated_meanwhile(self):
        self.client.call("runtime.status", {})

        def restart_then_refuse(request, timeout=None):
            time.sleep(0.01)
            _write_session(self.first, 18765)
            self.opened.side_effect = None
            raise _refused()

        self.opened.side_effect = restart_then_refuse
        self.client.call("runtime.status", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18765/rpc"],
        )

    def test_resends_to_different_session_file_even_with_same_modified_time(self):
        self.client.call("runtime.status", {})
        first_stat = self.first.stat()

        def move_then_refuse(request, timeout=None):
            second = _write_session(
                self.root / "Company" / "Second" / "session.json", 18762
            )
            os.utime(second, ns=(first_stat.st_atime_ns, first_stat.st_mtime_ns))
            self.first.unlink()
            self.opened.side_effect = None
            raise _refused()

        self.opened.side_effect = move_then_refuse
        self.client.call("runtime.status", {})

        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18762/rpc")

    def test_rediscovers_when_descriptor_time_moves_backwards(self):
        self.client.call("runtime.status", {})
        first_stat = self.first.stat()
        _write_session(self.first, 18766)
        os.utime(
            self.first,
            ns=(first_stat.st_atime_ns, first_stat.st_mtime_ns - 1_000_000_000),
        )

        self.client.call("runtime.status", {})

        self.assertEqual(self.discover.call_count, 2)
        self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18766/rpc")

    def test_revalidates_selectors_after_inner_client_reloads_on_its_own(self):
        self.client.call("runtime.status", {})
        time.sleep(0.01)
        _write_session(self.first, 18767, product="OtherGame")
        # 확인과 전송 사이에 Descriptor가 바뀌어 RuntimeClient가 스스로 다시 읽은 상황.
        self.client.client._reload_session_if_changed()

        with self.assertRaises(FileNotFoundError):
            self.client.call("game.move", {})

        self.assertEqual(len(self._requested_urls()), 1)

    def test_rediscovery_applies_instance_and_role_selectors_again(self):
        session = self.root / "Company" / "Selected" / "session.json"
        client = DiscoveringRuntimeClient(
            self.root, "session.json", "Game", instance_id="client-01", role="client"
        )
        mismatches = [
            {"instance_id": "client-02", "role": "client"},
            {"instance_id": "client-01", "role": "server"},
        ]
        for mismatch in mismatches:
            with self.subTest(**mismatch):
                time.sleep(0.01)
                _write_session(session, 18771, instance_id="client-01", role="client")
                client.call("runtime.status", {})
                self.assertEqual(self._requested_urls()[-1], "http://127.0.0.1:18771/rpc")
                sent_before = len(self._requested_urls())

                time.sleep(0.01)
                _write_session(session, 18772, **mismatch)
                with self.assertRaises(FileNotFoundError):
                    client.call("game.move", {})

                self.assertEqual(len(self._requested_urls()), sent_before)

    def test_confirms_selection_by_reading_only_the_found_file(self):
        sibling = _write_session(self.first.with_name("session-other.json"), 18776)
        _write_session(self.first.parent / "Sub" / "session.json", 18779)
        time.sleep(0.01)
        _write_session(self.first, 18761)

        with patch("game_runtime_mcp_host.load_json", side_effect=load_json) as loaded:
            self.client.call("runtime.status", {})

        read = [recorded.args[0] for recorded in loaded.call_args_list]
        # 탐색이 제품 폴더 바로 아래의 후보를 한 번씩 읽고(더 깊은 Sub의 파일은 읽지 않는다),
        # 그 뒤 확인과 RuntimeClient는 고른 파일만 읽는다.
        self.assertEqual(sorted(read[:2]), sorted([self.first, sibling]))
        self.assertEqual(read[2:], [self.first, self.first])

    def test_does_not_remember_descriptor_replaced_during_discovery(self):
        session = self.root / "Company" / "Selected" / "session.json"
        client = DiscoveringRuntimeClient(
            self.root, "session.json", "Game", instance_id="client-01", role="client"
        )
        selected = {"product": "Game", "instance_id": "client-01", "role": "client"}
        for changed in (
            {"product": "OtherGame"},
            {"instance_id": "client-02"},
            {"role": "server"},
        ):
            with self.subTest(**changed):
                time.sleep(0.01)
                _write_session(session, 18773, **selected)
                self._after_next_full_discovery(
                    lambda: _write_session(session, 18774, **{**selected, **changed})
                )
                sent_before = len(self._requested_urls())

                # 탐색과 전송 사이에 바뀐 이번 호출은 기억을 넣기 전과 같게 한 번 간다.
                client.call("runtime.status", {})
                # 조건에 맞지 않게 된 Descriptor는 기억하지 않으므로 다음 호출은 다시 찾는다.
                with self.assertRaises(FileNotFoundError):
                    client.call("game.move", {})

                self.assertEqual(
                    self._requested_urls()[sent_before:], ["http://127.0.0.1:18774/rpc"]
                )

    def test_does_not_remember_when_descriptor_changes_while_it_is_being_read(self):
        real_load = load_json
        real_reload = RuntimeClient._reload_session
        state = {"reading": False, "replaced": False}

        def reload_marking_read(runtime_client):
            state["reading"] = True
            try:
                real_reload(runtime_client)
            finally:
                state["reading"] = False

        def load_then_replace(path):
            value = real_load(path)
            if state["reading"] and not state["replaced"]:
                # RuntimeClient가 내용을 읽은 뒤, 수정 시각을 재기 전에 파일이 다시 쓰인다.
                state["replaced"] = True
                time.sleep(0.01)
                _write_session(self.first, 18775)
            return value

        with patch.object(
            RuntimeClient, "_reload_session", autospec=True, side_effect=reload_marking_read
        ), patch("game_runtime_mcp_host.load_json", side_effect=load_then_replace):
            self.client.call("runtime.status", {})
            self.client.call("runtime.status", {})

        self.assertEqual(
            self._requested_urls(),
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18775/rpc"],
        )
        self.assertEqual(self.discover.call_count, 2)

    def test_does_not_remember_when_only_a_sibling_descriptor_still_matches(self):
        sibling = _write_session(self.first.with_name("session-other.json"), 18776)
        time.sleep(0.01)
        _write_session(self.first, 18761)
        self._after_next_full_discovery(
            lambda: _write_session(self.first, 18777, product="OtherGame")
        )

        self.client.call("runtime.status", {})
        self.client.call("runtime.status", {})

        self.assertEqual(self.client.session_file, sibling)
        self.assertEqual(
            self._requested_urls(),
            ["http://127.0.0.1:18777/rpc", "http://127.0.0.1:18776/rpc"],
        )

    def test_remembers_session_file_whose_name_has_pattern_characters(self):
        bracketed = _write_session(
            self.root / "Company" / "Bracket" / "session[1].json", 18778
        )
        client = DiscoveringRuntimeClient(self.root, "session[[]1].json", "Game")

        client.call("runtime.status", {})
        client.call("runtime.status", {})

        self.assertEqual(client.session_file, bracketed)
        self.assertEqual(self.discover.call_count, 1)

    def test_keeps_remembered_session_when_runtime_answers_not_ok(self):
        not_ok = MagicMock()
        not_ok.__enter__.return_value.read.return_value = b'{"ok":false,"error":"busy"}'
        self.opened.return_value = not_ok

        first = self.client.call("game.move", {})
        self._add_newer_session(18762)
        second = self.client.call("game.move", {})

        self.assertEqual([first["ok"], second["ok"]], [False, False])
        self.assertEqual(self.discover.call_count, 1)
        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18761/rpc"] * 2)

    def test_does_not_resend_when_session_reloaded_by_inner_client_is_refused(self):
        self.client.call("runtime.status", {})
        real_reload_if_changed = RuntimeClient._reload_session_if_changed
        pending = [18769]

        def replace_then_reload(runtime_client):
            if pending:
                # 바뀌지 않았다고 확인한 직후, RuntimeClient가 보내기 전에 Descriptor가 다시 쓰인다.
                time.sleep(0.01)
                _write_session(self.first, pending.pop())
            real_reload_if_changed(runtime_client)

        self.opened.side_effect = [_refused(), _ok_response()]
        with patch.object(
            RuntimeClient,
            "_reload_session_if_changed",
            autospec=True,
            side_effect=replace_then_reload,
        ):
            with self.assertRaises(urllib.error.URLError):
                self.client.call("game.move", {})

        # 거부된 전송이 실제로 쓴 Session과 다시 찾은 Session이 같으므로 한 번 더 보내지 않는다.
        self.assertEqual(self._requested_urls()[1:], ["http://127.0.0.1:18769/rpc"])
        self.assertIsNone(self.client.client)

    def test_remembers_wildcard_selection_next_to_newer_suffixed_file(self):
        folder = self.root / "Company" / "Wild"
        selected = _write_session(folder / "slot1.json", 18780)
        time.sleep(0.01)
        # 와일드카드에는 걸리지 않지만 고른 이름에 접미사가 붙은, 더 새로운 파일.
        _write_session(folder / "slot1-old.json", 18781)
        client = DiscoveringRuntimeClient(self.root, "slot?.json", "Game")

        for _ in range(3):
            client.call("runtime.status", {})

        self.assertEqual(client.session_file, selected)
        self.assertEqual(self.discover.call_count, 1)
        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18780/rpc"] * 3)

    def test_remembers_session_selected_by_instance_and_role(self):
        cases = [
            ("session.json", {"instance_id": "client-01", "role": "client"}),
            # Descriptor에 instanceId가 없어도 파일 이름 접미사로 고른 경우.
            ("session-client-01.json", {"role": "client"}),
        ]
        for index, (file_name, published) in enumerate(cases):
            with self.subTest(file_name=file_name):
                self.discover.reset_mock()
                # 폴더 이름은 파일 이름과 달라야 한다(조건 확인이 파일 이름을 보는지 가려낸다).
                session = _write_session(
                    self.root / "Company" / f"Case{index}" / file_name, 18783, **published
                )
                client = DiscoveringRuntimeClient(
                    self.root, "session.json", "Game", instance_id="client-01", role="client"
                )

                for _ in range(3):
                    client.call("runtime.status", {})

                self.assertEqual(client.session_file, session)
                self.assertEqual(self.discover.call_count, 1)

    def test_does_not_remember_descriptor_replaced_after_selection_was_confirmed(self):
        real_still_selected = DiscoveringRuntimeClient._still_selected
        for label, shift_ns in (("newer", None), ("older", -2_000_000_000)):
            with self.subTest(label):
                time.sleep(0.01)
                _write_session(self.first, 18761)
                selected_stat = self.first.stat()
                pending = [True]

                def confirm_then_replace(client, session_file):
                    confirmed = real_still_selected(client, session_file)
                    if pending:
                        # 조건 확인이 끝난 뒤, RuntimeClient가 읽기 전에 조건 밖 내용으로 다시 쓰인다.
                        pending.pop()
                        time.sleep(0.01)
                        _write_session(self.first, 18782, product="OtherGame")
                        if shift_ns is not None:
                            os.utime(
                                self.first,
                                ns=(
                                    selected_stat.st_atime_ns,
                                    selected_stat.st_mtime_ns + shift_ns,
                                ),
                            )
                    return confirmed

                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                sent_before = len(self._requested_urls())
                with patch.object(
                    DiscoveringRuntimeClient,
                    "_still_selected",
                    autospec=True,
                    side_effect=confirm_then_replace,
                ):
                    client.call("runtime.status", {})
                    with self.assertRaises(FileNotFoundError):
                        client.call("game.move", {})

                self.assertEqual(
                    self._requested_urls()[sent_before:], ["http://127.0.0.1:18782/rpc"]
                )

    def test_rediscovers_when_descriptor_is_replaced_right_after_it_was_read(self):
        real_init = RuntimeClient.__init__
        pending = [True]

        def read_then_replace(runtime_client, session_file):
            real_init(runtime_client, session_file)
            if pending:
                # RuntimeClient가 읽고 수정 시각까지 잰 직후, 조건 밖 내용으로 다시 쓰인다.
                pending.pop()
                time.sleep(0.01)
                _write_session(self.first, 18784, product="OtherGame")

        with patch.object(
            RuntimeClient, "__init__", autospec=True, side_effect=read_then_replace
        ):
            # 전송 직전에 RuntimeClient가 바뀐 파일을 스스로 다시 읽는다(기억을 넣기 전과 같은 동작).
            self.client.call("runtime.status", {})
            with self.assertRaises(FileNotFoundError):
                self.client.call("game.move", {})

        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18784/rpc"])

    def test_descriptor_unreadable_at_confirmation_is_used_once_and_not_remembered(self):
        real_still_selected = DiscoveringRuntimeClient._still_selected
        for failure in (PermissionError(13, "denied"), ValueError("half written")):
            with self.subTest(failure=repr(failure)):
                self.discover.reset_mock()
                state = {"confirming": False, "failed": False}

                def mark_confirmation(client, session_file):
                    state["confirming"] = True
                    try:
                        return real_still_selected(client, session_file)
                    finally:
                        state["confirming"] = False

                def fail_first_confirmation_read(path):
                    if state["confirming"] and not state["failed"]:
                        state["failed"] = True
                        raise failure
                    return load_json(path)

                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                with patch.object(
                    DiscoveringRuntimeClient,
                    "_still_selected",
                    autospec=True,
                    side_effect=mark_confirmation,
                ), patch(
                    "game_runtime_mcp_host.load_json",
                    side_effect=fail_first_confirmation_read,
                ):
                    for _ in range(3):
                        client.call("runtime.status", {})

                # 확인하지 못한 첫 호출은 그대로 보내고, 다음 호출에서 다시 찾아 그때부터 기억한다.
                self.assertTrue(state["failed"])
                self.assertEqual(self.discover.call_count, 2)

    def test_descriptor_whose_time_cannot_be_read_before_confirmation_is_used_once(self):
        real_stat = Path.stat
        armed = []

        def deny_once(path, *args, **kwargs):
            if armed and path == self.first:
                armed.pop()
                raise PermissionError(13, "denied")
            return real_stat(path, *args, **kwargs)

        # 탐색이 끝난 직후, 확인 전에 수정 시각을 재는 한 번만 실패한다.
        self._after_next_full_discovery(lambda: armed.append(True))
        with patch.object(Path, "stat", autospec=True, side_effect=deny_once):
            for _ in range(3):
                self.client.call("runtime.status", {})

        # 시각을 재지 못한 첫 호출은 그대로 보내고 기억하지 않는다. 다음 호출에서 다시 찾아 그때부터 기억한다.
        self.assertFalse(armed)
        self.assertEqual(self.discover.call_count, 2)
        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18761/rpc"] * 3)

    def test_rediscovers_when_remembered_descriptor_cannot_be_checked(self):
        self.client.call("runtime.status", {})
        real_stat = Path.stat
        pending = [True]

        def deny_once(path, *args, **kwargs):
            if pending and path == self.first:
                pending.pop()
                raise PermissionError(13, "denied")
            return real_stat(path, *args, **kwargs)

        with patch.object(Path, "stat", autospec=True, side_effect=deny_once):
            self.client.call("runtime.status", {})

        self.assertFalse(pending)
        self.assertEqual(self.discover.call_count, 2)
        self.assertEqual(self._requested_urls(), ["http://127.0.0.1:18761/rpc"] * 2)

    def test_first_call_failure_leaves_no_memory(self):
        failures = [
            TimeoutError("timed out"),
            ValueError("bad response body"),
            urllib.error.URLError(TimeoutError("timed out")),
            self._http_error(401),
            http.client.IncompleteRead(b""),
            http.client.BadStatusLine("garbage"),
        ]
        for failure in failures:
            with self.subTest(failure=repr(failure)):
                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                self.opened.side_effect = [failure, _ok_response()]
                sent_before = len(self._requested_urls())

                with self.assertRaises(type(failure)):
                    client.call("runtime.status", {})

                self.assertEqual(len(self._requested_urls()), sent_before + 1)
                self.assertIsNone(client.client)
                self.assertIsNone(client.session_file)

    def test_first_remembered_and_resent_calls_carry_the_same_command_and_payload(self):
        self.client.call("runtime.status", {"verbose": True})
        self.client.call("game.move", {"x": 1})
        self._add_newer_session(18762)
        self.opened.side_effect = [_refused(), _ok_response()]

        self.client.call("game.use", {"item": "key"})

        bodies = [json.loads(call.args[0].data) for call in self.opened.call_args_list]
        self.assertEqual(
            [(body["command"], body["payload"]) for body in bodies],
            [
                ("runtime.status", {"verbose": True}),
                ("game.move", {"x": 1}),
                ("game.use", {"item": "key"}),
                ("game.use", {"item": "key"}),
            ],
        )

    def test_follows_new_runtime_after_session_token_is_rejected(self):
        self.client.call("runtime.status", {})
        self._add_newer_session(18762)
        rejected = self._http_error(401)
        closed_before_resend = []

        def reject_then_answer(request, timeout=None):
            if len(self.opened.call_args_list) == 2:
                raise rejected
            closed_before_resend.append(rejected.closed)
            return _ok_response()

        self.opened.side_effect = reject_then_answer

        self.client.call("game.move", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18762/rpc"],
        )
        self.assertEqual(self._sent_tokens()[1:], ["token-18761", "token-18762"])
        self.assertEqual(self.discover.call_count, 2)
        # 거절 응답은 다시 보내기 전에 닫는다.
        self.assertEqual(closed_before_resend, [True])

    def test_does_not_retry_same_session_after_session_token_is_rejected(self):
        self.client.call("runtime.status", {})
        rejected = self._http_error(401)
        self.opened.side_effect = [rejected, _ok_response()]

        with self.assertRaises(urllib.error.HTTPError) as raised:
            self.client.call("game.move", {})

        self.assertIs(raised.exception, rejected)
        self.assertFalse(rejected.closed)
        self.assertEqual(len(self._requested_urls()), 2)
        self.assertIsNone(self.client.client)

    def test_resends_with_new_token_when_rejecting_session_was_recreated_meanwhile(self):
        self.client.call("runtime.status", {})
        rejected = self._http_error(401)

        def restart_then_reject(request, timeout=None):
            # 같은 포트, 같은 파일로 다시 켜져 Token만 바뀐 경우.
            time.sleep(0.01)
            _write_session(self.first, 18761, token="token-restarted")
            self.opened.side_effect = None
            raise rejected

        self.opened.side_effect = restart_then_reject
        self.client.call("game.move", {})

        self.assertEqual(self._requested_urls()[1:], ["http://127.0.0.1:18761/rpc"] * 2)
        self.assertEqual(self._sent_tokens()[1:], ["token-18761", "token-restarted"])

    def test_resends_when_refused_session_was_recreated_with_older_time(self):
        self.client.call("runtime.status", {})
        first_stat = self.first.stat()

        def restart_then_refuse(request, timeout=None):
            _write_session(self.first, 18765)
            os.utime(
                self.first,
                ns=(first_stat.st_atime_ns, first_stat.st_mtime_ns - 1_000_000_000),
            )
            self.opened.side_effect = None
            raise _refused()

        self.opened.side_effect = restart_then_refuse
        self.client.call("runtime.status", {})

        self.assertEqual(
            self._requested_urls()[1:],
            ["http://127.0.0.1:18761/rpc", "http://127.0.0.1:18765/rpc"],
        )

    def test_reports_missing_session_when_rejecting_session_is_gone(self):
        for label in ("refused", "unauthorized"):
            with self.subTest(label):
                time.sleep(0.01)
                _write_session(self.first, 18761)
                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                self.opened.side_effect = None
                client.call("runtime.status", {})
                rejection = _refused() if label == "refused" else self._http_error(401)
                sent_before = len(self._requested_urls())

                def remove_then_reject(request, timeout=None):
                    self.first.unlink()
                    raise rejection

                self.opened.side_effect = remove_then_reject
                with self.assertRaises(FileNotFoundError):
                    client.call("game.move", {})

                self.assertEqual(len(self._requested_urls()), sent_before + 1)
                self.assertIsNone(client.client)
                if label == "unauthorized":
                    self.assertTrue(rejection.closed)

    def test_reports_unusable_descriptor_found_after_rejection_and_closes_rejection(self):
        unusable = [
            (KeyError, {"token": "t", "product": "Game"}),
            (ValueError, {"endpoint": "http://example.com/", "token": "t", "product": "Game"}),
        ]
        for expected, descriptor in unusable:
            with self.subTest(expected=expected.__name__):
                time.sleep(0.01)
                _write_session(self.first, 18761)
                client = DiscoveringRuntimeClient(self.root, "session.json", "Game")
                self.opened.side_effect = None
                client.call("runtime.status", {})
                rejected = self._http_error(401)
                sent_before = len(self._requested_urls())

                def rewrite_then_reject(request, timeout=None):
                    time.sleep(0.01)
                    self.first.write_text(json.dumps(descriptor), encoding="utf-8")
                    raise rejected

                self.opened.side_effect = rewrite_then_reject
                with self.assertRaises(expected):
                    client.call("game.move", {})

                self.assertEqual(len(self._requested_urls()), sent_before + 1)
                self.assertTrue(rejected.closed)
                self.assertIsNone(client.client)

    def test_rejection_raised_again_is_released_without_waiting_for_garbage_collection(self):
        self.client.call("runtime.status", {})
        made = []

        def tracked(error):
            made.append(weakref.ref(error))
            return error

        def reject(request, timeout=None):
            raise tracked(
                urllib.error.HTTPError(request.full_url, 401, "Unauthorized", {}, io.BytesIO())
            )

        self.opened.side_effect = reject
        self.addCleanup(gc.enable)
        gc.disable()
        try:
            self.client.call("game.move", {})
        except urllib.error.HTTPError as raised:
            self.assertFalse(raised.closed)
            raised.close()
        else:
            self.fail("거절 오류가 호출자에게 전달되지 않았다")

        # 호출자가 오류를 놓으면 바로 사라져야 한다. 남아 있으면 열린 응답이 다음 정리 때까지 닫히지 않는다.
        self.assertIsNone(made[0]())


class DescriptorSelectionRuleTests(unittest.TestCase):
    """탐색과 기억 전 확인이 함께 쓰는 선택 조건(Product·Instance·Role)."""

    def test_selection_rules(self):
        cases = [
            # (설명, 파일 이름, Descriptor, product, instance_id, role, 기대)
            ("선택자가 없으면 모두 맞음", "session.json", {"product": "Other"}, None, None, None, True),
            ("빈 Product 선택자는 조건 없음", "session.json", {"product": "Other"}, "", None, None, True),
            ("Product 일치", "session.json", {"product": "Game"}, "Game", None, None, True),
            ("Product는 대소문자 구분", "session.json", {"product": "game"}, "Game", None, None, False),
            ("Product가 없는 Descriptor는 불일치", "session.json", {}, "Game", None, None, False),
            ("문자열이 아닌 Product는 글자로 비교", "session.json", {"product": 7}, "7", None, None, True),
            ("빈 Instance 선택자는 조건 없음", "session.json", {"instanceId": "a"}, None, "", None, True),
            ("Instance 값 일치", "session.json", {"instanceId": "client-01"}, None, "client-01", None, True),
            ("Instance 값 불일치", "session.json", {"instanceId": "client-02"}, None, "client-01", None, False),
            ("문자열이 아닌 Instance는 글자로 비교", "session.json", {"instanceId": 1}, None, "1", None, True),
            ("파일 이름 접미사로 Instance 일치", "session-client-01.json", {}, None, "client-01", None, True),
            ("접미사는 - 뒤에 붙어야 함", "sessionclient-01.json", {}, None, "client-01", None, False),
            ("접미사는 이름 끝이어야 함", "session-client-01-old.json", {}, None, "client-01", None, False),
            ("확장자가 없는 파일 이름", "session-client-01", {}, None, "client-01", None, True),
            ("마지막 확장자만 떼고 비교", "session.v2-client-01.json", {}, None, "client-01", None, True),
            ("빈 Role 선택자는 조건 없음", "session.json", {"role": "host"}, None, None, "", True),
            ("Role 일치", "session.json", {"role": "client"}, None, None, "client", True),
            ("Role 불일치", "session.json", {"role": "host"}, None, None, "client", False),
            ("Role이 없는 Descriptor는 불일치", "session.json", {}, None, None, "client", False),
            ("문자열이 아닌 Role은 글자로 비교", "session.json", {"role": 2}, None, None, "2", True),
        ]
        for label, file_name, descriptor, product, instance_id, role, expected in cases:
            with self.subTest(label):
                self.assertEqual(
                    _descriptor_matches(
                        Path("Company") / "Game" / file_name, descriptor, product, instance_id, role
                    ),
                    expected,
                )


class DiscoverSearchOrderTests(unittest.TestCase):
    """LocalLow/<회사>/<제품> 바로 아래를 먼저 보고, 맞는 Session이 거기에 없을 때만 전체를 훑는 순서."""

    BASE_NS = 1_700_000_000_000_000_000

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.root = self.base / "LocalLow"
        self.root.mkdir()

    def _use_separate_root(self, label: str) -> None:
        """subTest마다 서로의 Session이 보이지 않게 탐색 뿌리를 따로 둡니다."""
        self.root = self.base / label
        self.root.mkdir()

    def _stamp(self, path: Path, age: int) -> Path:
        """수정 시각을 정합니다. age가 클수록 최근입니다."""
        stamp = self.BASE_NS + age * 1_000_000_000
        os.utime(path, ns=(stamp, stamp))
        return path

    def _session(self, *parts: str, age: int = 0, **descriptor) -> Path:
        path = _write_session(self.root.joinpath(*parts), 18761, **descriptor)
        return self._stamp(path, age)

    def _find(self, name: str = "session.json", product: str | None = "Game", **selectors) -> Path:
        return discover_session_file(self.root, name, product, **selectors)

    def _find_without_full_scan(self, *args, **selectors) -> Path:
        with patch.object(Path, "rglob") as full_scan:
            found = self._find(*args, **selectors)
        full_scan.assert_not_called()
        return found

    def test_session_under_company_product_is_found_without_full_scan(self):
        session = self._session("Company", "Game", "session.json")

        self.assertEqual(self._find_without_full_scan(), session)

    def test_instance_suffixed_file_is_found_without_full_scan(self):
        session = self._session("Company", "Game", "session-client-01.json")

        self.assertEqual(
            self._find_without_full_scan(instance_id="client-01"), session
        )

    def test_wildcard_session_name_is_found_without_full_scan(self):
        session = self._session("Company", "Game", "session-a.json")

        self.assertEqual(self._find_without_full_scan("session-*.json"), session)

    def test_newest_wins_among_company_product_sessions(self):
        self._session("Company", "First", "session.json", age=2)
        self._session("Company", "Second", "session-b.json", age=1)
        newest = self._session("Other", "Third", "session.json", age=3)

        self.assertEqual(self._find_without_full_scan(), newest)

    def test_selectors_apply_to_company_product_sessions(self):
        cases = [
            ("product", {"product": "OtherGame"}, {}),
            ("instance", {"instance_id": "client-02"}, {"instance_id": "client-01"}),
            ("role", {"role": "host"}, {"role": "client"}),
        ]
        for label, newer_descriptor, selectors in cases:
            with self.subTest(label):
                self._use_separate_root(label)
                wanted = self._session(
                    "Company", "Wanted", "session.json", age=1, **selectors
                )
                self._session(
                    "Company", "Newer", "session.json", age=5, **newer_descriptor
                )

                self.assertEqual(self._find_without_full_scan(**selectors), wanted)

    def test_company_product_session_wins_over_newer_sessions_at_other_depths(self):
        session = self._session("Company", "Game", "session.json", age=1)
        self._session("Company", "Game", "Saves", "session.json", age=2)
        self._session("Company", "session.json", age=3)
        self._session("session.json", age=4)

        self.assertEqual(self._find(), session)

    def test_full_scan_finds_sessions_at_other_depths(self):
        cases = [
            ("LocalLow 바로 아래", ()),
            ("회사 폴더 바로 아래", ("Company",)),
            ("제품 폴더보다 한 단계 깊음", ("Company", "Game", "Saves")),
            ("제품 폴더보다 세 단계 깊음", ("Company", "Game", "a", "b", "c")),
        ]
        for label, folders in cases:
            with self.subTest(label):
                self._use_separate_root(label)
                session = self._session(*folders, "session.json")

                self.assertEqual(self._find(), session)

    def test_full_scan_finds_instance_suffixed_file_at_other_depth(self):
        session = self._session("Company", "Game", "Saves", "session-client-01.json")

        self.assertEqual(self._find(instance_id="client-01"), session)

    def test_full_scan_still_picks_newest_across_depths(self):
        self._session("Company", "session.json", age=1)
        newest = self._session("Company", "Game", "Saves", "session.json", age=3)
        self._session("Company", "Game", "Saves", "Slot", "session.json", age=2)

        self.assertEqual(self._find(), newest)

    def test_full_scan_runs_when_company_product_session_fails_selectors(self):
        cases = [
            ("product", {"product": "OtherGame"}, {}),
            ("instance", {"instance_id": "client-02"}, {"instance_id": "client-01"}),
            ("role", {"role": "host"}, {"role": "client"}),
        ]
        for label, shallow_descriptor, selectors in cases:
            with self.subTest(label):
                self._use_separate_root(label)
                self._session(
                    "Company", "Game", "session.json", age=5, **shallow_descriptor
                )
                deeper = self._session(
                    "Company", "Game", "Saves", "session.json", age=1, **selectors
                )

                self.assertEqual(self._find(**selectors), deeper)

    def test_full_scan_runs_when_company_product_session_is_unreadable(self):
        for label, text in (("깨진 JSON", "{"), ("객체가 아닌 JSON", "[]")):
            with self.subTest(label):
                self._use_separate_root(label)
                broken = self.root / "Company" / "Game" / "session.json"
                broken.parent.mkdir(parents=True)
                broken.write_text(text, encoding="utf-8")
                self._stamp(broken, 5)
                deeper = self._session(
                    "Company", "Game", "Saves", "session.json", age=1
                )

                self.assertEqual(self._find(), deeper)

    def test_missing_session_reports_same_error_after_full_scan(self):
        self._session("Company", "Game", "other.json")
        real_rglob = Path.rglob

        with patch.object(
            Path, "rglob", autospec=True, side_effect=real_rglob
        ) as full_scan:
            with self.assertRaises(FileNotFoundError) as caught:
                self._find(instance_id="client-01", role="client")

        self.assertEqual(
            str(caught.exception),
            "No runtime session matching 'session.json' "
            "(product='Game', instance='client-01', role='client') "
            f"was found under {self.root}.",
        )
        self.assertEqual(
            [call.args for call in full_scan.call_args_list],
            [(self.root, "session.json"), (self.root, "session-*.json")],
        )

    def test_search_order_matches_reference_on_random_trees(self):
        """무작위 폴더에서 '제품 폴더 바로 아래에 맞는 것이 있으면 그중 최신, 없으면 전체에서 최신'과 대조합니다."""
        rng = random.Random(20261226)
        folder_names = ["Company", "Studio", "Game", "Other", "Saves"]
        file_names = [
            "session.json",
            "session-a.json",
            "session-b.json",
            "other.json",
            "session.txt",
        ]
        queries = [
            (name, product, instance_id, role)
            for name in ("session.json", "session-*.json")
            for product in (None, "Game", "Other")
            for instance_id in (None, "a")
            for role in (None, "host")
        ]
        compared = 0
        chosen_depths: set[int] = set()

        for tree_index in range(40):
            root = self.root / f"tree-{tree_index}"
            root.mkdir()
            ages = list(range(64))
            rng.shuffle(ages)
            for _ in range(rng.randint(0, 14)):
                folders = [rng.choice(folder_names) for _ in range(rng.randint(0, 4))]
                path = root.joinpath(*folders, rng.choice(file_names))
                if path.exists():
                    continue
                path.parent.mkdir(parents=True, exist_ok=True)
                if rng.random() < 0.15:
                    path.write_text(rng.choice(["{", "[]", ""]), encoding="utf-8")
                else:
                    descriptor = {"product": rng.choice(["Game", "Other"])}
                    if rng.random() < 0.5:
                        descriptor["instanceId"] = rng.choice(["a", "b"])
                    if rng.random() < 0.5:
                        descriptor["role"] = rng.choice(["host", "client"])
                    path.write_text(json.dumps(descriptor), encoding="utf-8")
                self._stamp(path, ages.pop())

            for name, product, instance_id, role in queries:
                expected = self._reference_choice(root, name, product, instance_id, role)
                try:
                    actual = discover_session_file(root, name, product, instance_id, role)
                except FileNotFoundError:
                    actual = None

                self.assertEqual(
                    actual, expected, (tree_index, name, product, instance_id, role)
                )
                compared += 1
                if actual is not None:
                    chosen_depths.add(len(actual.relative_to(root).parts) - 1)

        self.assertEqual(compared, 40 * len(queries))
        self.assertTrue({0, 1, 2, 3}.issubset(chosen_depths), chosen_depths)

    @staticmethod
    def _reference_choice(
        root: Path,
        name: str,
        product: str | None,
        instance_id: str | None,
        role: str | None,
    ) -> Path | None:
        patterns = [name]
        if "*" not in name:
            stem, suffix = os.path.splitext(name)
            patterns.append(f"{stem}-*{suffix}")

        matching: list[Path] = []
        for folder, _, files in os.walk(root):
            for file_name in files:
                if not any(fnmatch.fnmatchcase(file_name, item) for item in patterns):
                    continue
                path = Path(folder) / file_name
                try:
                    descriptor = load_json(path)
                except ValueError:
                    continue
                if _descriptor_matches(path, descriptor, product, instance_id, role):
                    matching.append(path)

        under_product = [
            path for path in matching if len(path.relative_to(root).parts) == 3
        ]
        pool = under_product or matching
        return max(pool, key=lambda item: item.stat().st_mtime_ns) if pool else None


class McpHostTests(unittest.TestCase):
    def setUp(self):
        self.client = Mock()
        self.host = McpHost(self.client, MANIFEST)

    def test_lists_manifest_tools(self):
        result = self.host.handle(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {},
            }
        )
        self.assertEqual(result["result"]["tools"][0]["name"], "runtime_status")

    def test_routes_tool_call_to_runtime_command(self):
        self.client.call.return_value = {"ok": True, "result": {"turn": 1}}
        result = self.host.handle(
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "runtime_status", "arguments": {}},
            }
        )
        self.client.call.assert_called_once_with("runtime.status", {})
        self.assertFalse(result["result"]["isError"])

    def test_unknown_tool_returns_json_rpc_error(self):
        result = self.host.handle(
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {"name": "missing", "arguments": {}},
            }
        )
        self.assertEqual(result["error"]["code"], -32602)

    def test_runtime_timeout_is_bounded_error_and_host_stays_available(self):
        self.client.call.side_effect = [
            TimeoutError("timed out"),
            {"ok": True, "result": {}},
        ]
        request = {
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {"name": "runtime_status", "arguments": {}},
        }

        timed_out = self.host.handle(request)
        recovered = self.host.handle(request)

        self.assertTrue(timed_out["result"]["isError"])
        self.assertFalse(recovered["result"]["isError"])

    def test_storyllmmaster_manifest_exposes_complete_turn_control_surface(self):
        manifest_path = (
            Path(__file__).parents[1]
            / "examples"
            / "storyllmmaster.tools.json"
        )
        routes = McpHost(self.client, load_json(manifest_path)).routes

        self.assertEqual(
            {
                route.command
                for route in routes.values()
                if route.command.startswith("turn.")
            },
            {
                "turn.list_units",
                "turn.get_pending",
                "turn.ensure",
                "turn.get_context",
                "turn.submit",
                "turn.get_result",
            },
        )


if __name__ == "__main__":
    unittest.main()
