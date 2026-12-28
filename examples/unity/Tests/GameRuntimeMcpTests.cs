using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text;
using NUnit.Framework;
using UnityEngine;
using UnityEngine.Networking;
using UnityEngine.TestTools;

namespace lLCroweTool.GameRuntimeMcpHost.Tests
{
    /// <summary>
    /// 통합 Unity 런타임 샘플의 연결·진단·게임 명령 왕복 테스트입니다.
    /// </summary>
    public sealed class GameRuntimeMcpTests
    {
        [Serializable]
        private sealed class SessionDescriptor
        {
            public string endpoint;
            public string token;
            public string tokenHeader;
            public string rpcPath;
            public string product;
        }

        [Serializable]
        private sealed class RuntimeError
        {
            public string code;
            public string message;
        }

        [Serializable]
        private sealed class StatusResponse
        {
            public bool ok;
            public GameRuntimeMcpBridge.RuntimeStatusResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class BuildInfoResponse
        {
            public bool ok;
            public GameRuntimeMcpBridge.BuildInfoResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class LogsResponse
        {
            public bool ok;
            public GameRuntimeMcpBridge.LogReadResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class MetricsResponse
        {
            public bool ok;
            public GameRuntimeMcpBridge.MetricsSnapshotResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class ScreenshotResponse
        {
            public bool ok;
            public GameRuntimeMcpBridge.ScreenshotResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class StateResponse
        {
            public bool ok;
            public SampleGameRuntimeHandler.GameStateResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class SurroundingsResponse
        {
            public bool ok;
            public SampleGameRuntimeHandler.SurroundingsResult result;
            public RuntimeError error;
        }

        [Serializable]
        private sealed class ActionResponse
        {
            public bool ok;
            public SampleGameRuntimeHandler.ActionResult result;
            public RuntimeError error;
        }

        /// <summary>
        /// 세션 인증부터 게임 행동 검증까지 하나의 공개 계약으로 왕복 확인합니다.
        /// </summary>
        [UnityTest]
        public IEnumerator RuntimeToolsRoundTripThroughOneBridge()
        {
            const string LogMarker =
                "game-runtime-mcp-unified-sample";

            bool previousRunInBackground =
                Application.runInBackground;

            string sessionFileName =
                $"game-runtime-mcp-test-{Guid.NewGuid():N}.json";

            var runtimeServices =
                new GameObject("RuntimeServices");

            GameRuntimeMcpBridge bridge =
                runtimeServices.AddComponent<GameRuntimeMcpBridge>();

            bridge.SessionFileName = sessionFileName;
            bridge.SessionProductName = "UnityGameRuntimeTest";
            bridge.PreferredPort = 19865;
            bridge.EnableDiagnostics = true;

            var player = new GameObject("ControlledPlayer");

            SampleGameRuntimeHandler handler =
                player.AddComponent<SampleGameRuntimeHandler>();

            handler.ControlledEntity = player.transform;
            handler.MoveSpeed = 30f;

            GameObject target =
                GameObject.CreatePrimitive(PrimitiveType.Cube);

            target.name = "SampleTerminal";
            target.transform.position =
                new Vector3(1f, 0f, 1f);

            SampleRuntimeMcpInteractable interactable =
                target.AddComponent<SampleRuntimeMcpInteractable>();

            Physics.SyncTransforms();
            yield return null;

            Assert.That(bridge.IsListenerRunning, Is.True);
            Assert.That(bridge.ActivePort, Is.GreaterThan(0));
            Assert.That(File.Exists(bridge.SessionPath), Is.True);

            SessionDescriptor descriptor =
                JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(
                        bridge.SessionPath,
                        Encoding.UTF8));

            Assert.That(
                descriptor.product,
                Is.EqualTo("UnityGameRuntimeTest"));

            string unauthorizedJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("runtime.status"),
                value => unauthorizedJson = value,
                token: "invalid-token",
                expectedStatusCode: 401);

            StatusResponse unauthorized =
                JsonUtility.FromJson<StatusResponse>(
                    unauthorizedJson);

            Assert.That(unauthorized.ok, Is.False);
            Assert.That(
                unauthorized.error.code,
                Is.EqualTo("unauthorized"));

            string statusJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("runtime.status"),
                value => statusJson = value);

            StatusResponse status =
                JsonUtility.FromJson<StatusResponse>(
                    statusJson);

            Assert.That(status.ok, Is.True);
            Assert.That(
                status.result.product,
                Is.EqualTo("UnityGameRuntimeTest"));
            Assert.That(
                status.result.processId,
                Is.GreaterThan(0));

            string buildInfoJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("runtime.build_info"),
                value => buildInfoJson = value);

            BuildInfoResponse buildInfo =
                JsonUtility.FromJson<BuildInfoResponse>(
                    buildInfoJson);

            Assert.That(buildInfo.ok, Is.True);
            Assert.That(
                buildInfo.result.product,
                Is.EqualTo("UnityGameRuntimeTest"));
            Assert.That(
                buildInfo.result.unityVersion,
                Is.EqualTo(Application.unityVersion));

            Debug.Log(LogMarker);
            yield return null;

            string logsJson = null;

            yield return PostRpc(
                descriptor,
                Rpc(
                    "runtime.logs.read",
                    "\"sinceSequence\":0," +
                    $"\"contains\":\"{LogMarker}\"," +
                    "\"limit\":10"),
                value => logsJson = value);

            LogsResponse logs =
                JsonUtility.FromJson<LogsResponse>(logsJson);

            Assert.That(logs.ok, Is.True);
            Assert.That(logs.result.entries, Is.Not.Null);
            Assert.That(
                Array.Exists(
                    logs.result.entries,
                    entry =>
                        entry.message.Contains(LogMarker)),
                Is.True);
            Assert.That(
                logs.result.nextSequence,
                Is.GreaterThan(0));

            string metricsJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("runtime.metrics.snapshot"),
                value => metricsJson = value);

            MetricsResponse metrics =
                JsonUtility.FromJson<MetricsResponse>(
                    metricsJson);

            Assert.That(metrics.ok, Is.True);
            Assert.That(
                metrics.result.frameCount,
                Is.GreaterThanOrEqualTo(0));
            Assert.That(
                metrics.result.managedMemoryBytes,
                Is.GreaterThan(0));

            string screenshotJson = null;

            // 화면을 그리지 않는 실행에서는 프레임 끝이 오지 않아 기한으로 닫힌다. 그 기한을 짧게 잡는다.
            int previousTimeoutSeconds = bridge.RequestTimeoutSeconds;
            bridge.RequestTimeoutSeconds = 3;

            yield return PostRpc(
                descriptor,
                Rpc("runtime.capture_screenshot"),
                value => screenshotJson = value);

            bridge.RequestTimeoutSeconds = previousTimeoutSeconds;

            ScreenshotResponse screenshot =
                JsonUtility.FromJson<ScreenshotResponse>(
                    screenshotJson);

            StringAssert.DoesNotContain("\"path\"", screenshotJson);

            if (screenshot.ok)
            {
                Assert.That(
                    screenshot.result.mimeType,
                    Is.EqualTo("image/png"));

                byte[] png =
                    Convert.FromBase64String(screenshot.result.base64);

                Assert.That(png.Length, Is.GreaterThan(8));
                Assert.That(png.Length, Is.LessThanOrEqualTo(
                    GameRuntimeMcpBridge.DefaultScreenshotBytes));
                Assert.That(png[0], Is.EqualTo(0x89));
                Assert.That(png[1], Is.EqualTo((byte)'P'));
                Assert.That(png[2], Is.EqualTo((byte)'N'));
                Assert.That(png[3], Is.EqualTo((byte)'G'));
                Assert.That(screenshot.result.width, Is.GreaterThan(0));
                Assert.That(screenshot.result.height, Is.GreaterThan(0));

                Debug.Log(
                    "[GameRuntimeMcpTests] capture: image " +
                    $"{screenshot.result.width}x{screenshot.result.height} " +
                    $"{png.Length} bytes");
            }
            else
            {
                Assert.That(
                    screenshot.error.code,
                    Is.EqualTo("deferred_timeout"));

                Debug.Log(
                    "[GameRuntimeMcpTests] capture: deferred_timeout");
            }

            string stateJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("game.get_state"),
                value => stateJson = value);

            StateResponse initialState =
                JsonUtility.FromJson<StateResponse>(
                    stateJson);

            Assert.That(initialState.ok, Is.True);
            Assert.That(
                initialState.result.entityName,
                Is.EqualTo(player.name));
            Assert.That(
                initialState.result.isMoving,
                Is.False);

            Physics.SyncTransforms();

            string surroundingsJson = null;

            yield return PostRpc(
                descriptor,
                Rpc(
                    "game.get_surroundings",
                    "\"radius\":5,\"maxResults\":10"),
                value => surroundingsJson = value);

            SurroundingsResponse surroundings =
                JsonUtility.FromJson<SurroundingsResponse>(
                    surroundingsJson);

            Assert.That(surroundings.ok, Is.True);
            Assert.That(
                surroundings.result.count,
                Is.GreaterThan(0));

            SampleGameRuntimeHandler.SurroundingObjectResult
                targetResult =
                    Array.Find(
                        surroundings.result.objects,
                        item => item.name == target.name);

            Assert.That(targetResult, Is.Not.Null);
            Assert.That(targetResult.interactable, Is.True);
            Assert.That(targetResult.targetId, Is.Not.Empty);

            string interactionJson = null;

            yield return PostRpc(
                descriptor,
                Rpc(
                    "player.interact",
                    $"\"targetId\":\"{targetResult.targetId}\""),
                value => interactionJson = value);

            ActionResponse interaction =
                JsonUtility.FromJson<ActionResponse>(
                    interactionJson);

            Assert.That(interaction.ok, Is.True);
            Assert.That(interaction.result.accepted, Is.True);
            Assert.That(
                interactable.InteractionCount,
                Is.EqualTo(1));

            string moveJson = null;

            yield return PostRpc(
                descriptor,
                Rpc(
                    "player.move_to",
                    "\"targetX\":2,\"targetZ\":0"),
                value => moveJson = value);

            ActionResponse move =
                JsonUtility.FromJson<ActionResponse>(moveJson);

            Assert.That(move.ok, Is.True);
            Assert.That(move.result.accepted, Is.True);
            Assert.That(move.result.actionId, Is.Not.Empty);

            // 배치 모드의 높은 프레임률에서도 동일한 이동 시간 확보
            double deadline = Time.realtimeSinceStartupAsDouble + 3d;

            while (Time.realtimeSinceStartupAsDouble < deadline &&
                   Vector3.Distance(
                       player.transform.position,
                       new Vector3(2f, 0f, 0f)) > 0.06f)
            {
                yield return null;
            }

            Assert.That(
                player.transform.position.x,
                Is.EqualTo(2f).Within(0.06f));
            Assert.That(
                player.transform.position.z,
                Is.EqualTo(0f).Within(0.06f));

            string finalStateJson = null;

            yield return PostRpc(
                descriptor,
                Rpc("game.get_state"),
                value => finalStateJson = value);

            StateResponse finalState =
                JsonUtility.FromJson<StateResponse>(
                    finalStateJson);

            Assert.That(finalState.ok, Is.True);
            Assert.That(
                finalState.result.isMoving,
                Is.False);
            Assert.That(
                finalState.result.lastActionStatus,
                Is.EqualTo("completed"));

            const string ChatMessage =
                "runtime gameplay sample";

            string chatJson = null;

            yield return PostRpc(
                descriptor,
                Rpc(
                    "chat.send",
                    $"\"message\":\"{ChatMessage}\""),
                value => chatJson = value);

            ActionResponse chat =
                JsonUtility.FromJson<ActionResponse>(
                    chatJson);

            Assert.That(chat.ok, Is.True);
            Assert.That(chat.result.accepted, Is.True);
            Assert.That(
                handler.LastChatMessage,
                Is.EqualTo(ChatMessage));

            string sessionPath = bridge.SessionPath;

            UnityEngine.Object.Destroy(target);
            UnityEngine.Object.Destroy(player);
            UnityEngine.Object.Destroy(runtimeServices);
            yield return null;

            Assert.That(File.Exists(sessionPath), Is.False);
            Assert.That(
                Application.runInBackground,
                Is.EqualTo(previousRunInBackground));
        }

#if UNITY_EDITOR || DEVELOPMENT_BUILD
        /// <summary>
        /// 입력 명령의 명시적 등록, 인증, 선택 모듈 연결, 해제 검증
        /// </summary>
        [UnityTest]
        public IEnumerator InputRequiresHandlerAndSessionToken()
        {
            var services = new GameObject("InputRuntimeServices");
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"input-runtime-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19965;
                yield return null;

                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                const string command = "runtime.input.status";
                string json = null;
                yield return PostRpc(descriptor, Rpc(command), value => json = value);
                StringAssert.Contains("unknown_command", json);

                var handler = services.AddComponent<GameRuntimeInputHandler>();
                yield return PostRpc(descriptor, Rpc(command), value => json = value,
                    token: "invalid-token", expectedStatusCode: 401);
                StringAssert.Contains("unauthorized", json);

                yield return PostRpc(descriptor, Rpc(command), value => json = value);
                Type driver = Type.GetType(
                    "lLCroweTool.RuntimeInput.GameInputDriver, lLCroweTool.MCPToolSuite.RuntimeInput");
                if (driver == null)
                {
                    StringAssert.Contains("input_unavailable", json);
                }
                else
                {
                    StringAssert.Contains("\"result\":{", json);
                    StringAssert.Contains("\"busy\":", json);
                    yield return PostRpc(descriptor,
                        Rpc("runtime.input.key", "\"action\":\"down\",\"key\":\"Space\""),
                        value => json = value);
                    StringAssert.Contains("\"active\":true", json);
                    bridge.StopBridge();
                    Assert.That(bridge.StartBridge(), Is.True);
                    descriptor = JsonUtility.FromJson<SessionDescriptor>(
                        File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                    yield return PostRpc(descriptor, Rpc(command), value => json = value);
                    StringAssert.Contains("\"active\":false", json);
                }

                handler.enabled = false;
                yield return PostRpc(descriptor, Rpc(command), value => json = value);
                StringAssert.Contains("unknown_command", json);

                Assert.That(bridge.RegisterAll(services, out string error,
                    GameRuntimeMcpBridge.Bind("runtime.input.key",
                        _ => GameRuntimeMcpBridge.RuntimeCommandResult.Ok("original"))), Is.True, error);
                LogAssert.Expect(LogType.Warning,
                    new System.Text.RegularExpressions.Regex(@"GameRuntimeInputHandler.*runtime\.input\.key"));
                handler.enabled = true;
                yield return PostRpc(descriptor, Rpc(command), value => json = value);
                StringAssert.Contains("unknown_command", json);
                yield return PostRpc(descriptor, Rpc("runtime.input.key"), value => json = value);
                StringAssert.Contains("original", json);
            }
            finally
            {
                UnityEngine.Object.Destroy(services);
            }
            yield return null;
        }
#endif

        /// <summary>
        /// 맡길 일 명령의 등록, 묻기, 답 넣기, 실패 보고, 거두기, 닫힘 검증
        /// </summary>
        [UnityTest]
        public IEnumerator AgentQueueCarriesRequestsAndReplies()
        {
            var services = new GameObject("AgentRuntimeServices");
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-runtime-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19975;
                yield return null;

                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                const string pending = GameRuntimeAgentQueue.PendingCommand;
                const string submit = GameRuntimeAgentQueue.SubmitCommand;
                string json = null;
                yield return PostRpc(descriptor, Rpc(pending), value => json = value);
                StringAssert.Contains("unknown_command", json);

                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                Assert.That(GameRuntimeAgentQueue.Instance, Is.SameAs(queue));
                yield return PostRpc(descriptor, Rpc(pending), value => json = value);
                StringAssert.Contains("\"requests\":[]", json);

                var replyList = new List<GameRuntimeAgentQueue.AgentReply>();
                Assert.That(queue.TryEnqueue("gm", "첫 일", replyList.Add,
                    out string firstId, out string error), Is.True, error);
                Assert.That(queue.TryEnqueue("gm", "둘째 일", replyList.Add,
                    out string secondId, out error), Is.True, error);
                Assert.That(queue.TryEnqueue(" ", "종류 없음", replyList.Add, out _, out error), Is.False);
                Assert.That(queue.TryEnqueue("gm", "", replyList.Add, out _, out error), Is.False);
                Assert.That(queue.TryEnqueue("gm", "받을 곳 없음", null, out _, out error), Is.False);

                // 오래된 일부터 담고, 묻기만으로는 목록에서 빠지지 않음
                yield return PostRpc(descriptor, Rpc(pending, "\"limit\":1"), value => json = value);
                StringAssert.Contains(firstId, json);
                StringAssert.Contains("첫 일", json);
                StringAssert.DoesNotContain(secondId, json);
                StringAssert.Contains("\"remaining\":1", json);
                Assert.That(queue.PendingCount, Is.EqualTo(2));

                string firstSubmit = Rpc(submit, $"\"requestId\":\"{firstId}\",\"result\":\"답\"");
                yield return PostRpc(descriptor, firstSubmit, value => json = value);
                StringAssert.Contains("\"accepted\":true", json);
                Assert.That(replyList.Count, Is.EqualTo(1));
                Assert.That(replyList[0].RequestId, Is.EqualTo(firstId));
                Assert.That(replyList[0].Success, Is.True);
                Assert.That(replyList[0].Result, Is.EqualTo("답"));

                // 닫힌 일에 다시 넣은 답
                yield return PostRpc(descriptor, firstSubmit, value => json = value);
                StringAssert.Contains("request_not_found", json);
                Assert.That(replyList.Count, Is.EqualTo(1));

                yield return PostRpc(descriptor, Rpc(GameRuntimeAgentQueue.FailCommand,
                        $"\"requestId\":\"{secondId}\",\"code\":\"provider_failed\",\"message\":\"한도\""),
                    value => json = value);
                StringAssert.Contains("\"accepted\":true", json);
                Assert.That(replyList.Count, Is.EqualTo(2));
                Assert.That(replyList[1].Success, Is.False);
                Assert.That(replyList[1].Code, Is.EqualTo("provider_failed"));
                Assert.That(replyList[1].Message, Is.EqualTo("한도"));

                // 게임이 거둔 일
                Assert.That(queue.TryEnqueue("gm", "거둘 일", replyList.Add,
                    out string canceledId, out error), Is.True, error);
                Assert.That(queue.Cancel(canceledId), Is.True);
                Assert.That(queue.Cancel(canceledId), Is.False);
                yield return PostRpc(descriptor,
                    Rpc(submit, $"\"requestId\":\"{canceledId}\",\"result\":\"늦은 답\""),
                    value => json = value);
                StringAssert.Contains("request_not_found", json);
                Assert.That(replyList.Count, Is.EqualTo(2));

                // 답을 받기 전에 꺼지면 닫힘으로 한 번 돌아옴
                Assert.That(queue.TryEnqueue("gm", "남은 일", replyList.Add,
                    out string openId, out error), Is.True, error);
                queue.enabled = false;
                Assert.That(replyList.Count, Is.EqualTo(3));
                Assert.That(replyList[2].RequestId, Is.EqualTo(openId));
                Assert.That(replyList[2].Success, Is.False);
                Assert.That(replyList[2].Code, Is.EqualTo(GameRuntimeAgentQueue.ClosedCode));
                Assert.That(GameRuntimeAgentQueue.Instance, Is.Null);
                Assert.That(queue.TryEnqueue("gm", "꺼진 뒤", replyList.Add, out _, out error), Is.False);
                yield return PostRpc(descriptor, Rpc(pending), value => json = value);
                StringAssert.Contains("unknown_command", json);
            }
            finally
            {
                UnityEngine.Object.Destroy(services);
            }
            yield return null;
        }

        [Serializable]
        private sealed class AgentPendingItem
        {
            public string requestId;
            public string kind;
            public string content;
            public string scope;
            public long deadlineUnixMs;
            public string options;
        }

        [Serializable]
        private sealed class AgentPendingResult
        {
            public AgentPendingItem[] requests;
            public int remaining;
        }

        [Serializable]
        private sealed class AgentPendingResponse
        {
            public bool ok;
            public AgentPendingResult result;
            public RuntimeError error;
        }

        /// <summary>
        /// 맡길 일의 저장 범위·기한·옵션, ID만 묻기, 쓰는 중인 글, 답의 덧붙임, 기한 지남 검증
        /// </summary>
        [UnityTest]
        public IEnumerator AgentQueueCarriesScopeDeadlineProgressAndMeta()
        {
            var services = new GameObject("AgentRuntimeServices");
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-runtime-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19976;
                bridge.MaxRequestBytes = 1048576;
                yield return null;

                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                const string pending = GameRuntimeAgentQueue.PendingCommand;
                const string submit = GameRuntimeAgentQueue.SubmitCommand;
                const string progress = GameRuntimeAgentQueue.ProgressCommand;
                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                var replyList = new List<GameRuntimeAgentQueue.AgentReply>();
                var progressList = new List<string>();
                string json = null;

                // 칸을 주지 않은 일: 기존 칸은 그대로, 새 칸은 빈 값
                Assert.That(queue.TryEnqueue("gm", "옛 모양", replyList.Add,
                    out string plainId, out string error), Is.True, error);
                yield return PostRpc(descriptor, Rpc(pending), value => json = value);
                StringAssert.Contains(
                    $"{{\"requestId\":\"{plainId}\",\"kind\":\"gm\",\"content\":\"옛 모양\"," +
                    "\"scope\":\"\",\"deadlineUnixMs\":0,\"options\":\"\"}",
                    json);

                // 세 칸이 그대로 실려 나감
                const string options = "{\"model\":\"m1\",\"conversation\":\"main\"}";
                long before = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                Assert.That(queue.TryEnqueue(
                    new GameRuntimeAgentQueue.AgentRequest
                    {
                        Kind = "gm",
                        Content = "새 모양",
                        Scope = "scenario/slot_1/run_a",
                        TimeoutSeconds = 30f,
                        Options = options,
                        OnProgress = progressList.Add
                    },
                    replyList.Add, out string fullId, out error), Is.True, error);
                long after = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                yield return PostRpc(descriptor, Rpc(pending), value => json = value);
                AgentPendingResponse listed = JsonUtility.FromJson<AgentPendingResponse>(json);
                Assert.That(listed.ok, Is.True, json);
                Assert.That(listed.result.requests.Length, Is.EqualTo(2));
                Assert.That(listed.result.requests[0].requestId, Is.EqualTo(plainId));
                AgentPendingItem item = listed.result.requests[1];
                Assert.That(item.requestId, Is.EqualTo(fullId));
                Assert.That(item.content, Is.EqualTo("새 모양"));
                Assert.That(item.scope, Is.EqualTo("scenario/slot_1/run_a"));
                Assert.That(item.options, Is.EqualTo(options));
                Assert.That(item.deadlineUnixMs, Is.InRange(before + 30000, after + 30000));

                // ID만 묻기
                yield return PostRpc(descriptor, Rpc(pending, "\"idsOnly\":true"), value => json = value);
                StringAssert.Contains($"\"requestIds\":[\"{plainId}\",\"{fullId}\"]", json);
                StringAssert.DoesNotContain("새 모양", json);
                StringAssert.DoesNotContain("\"requests\"", json);

                // 쓰는 중인 글
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{fullId}\",\"text\":\"쓰는 \""), value => json = value);
                StringAssert.Contains("\"accepted\":true", json);
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{fullId}\",\"text\":\"쓰는 중\""), value => json = value);
                Assert.That(progressList, Is.EqualTo(new[] { "쓰는 ", "쓰는 중" }));

                // 받을 곳을 주지 않은 일의 글은 받아 주고 버림
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{plainId}\",\"text\":\"글\""), value => json = value);
                StringAssert.Contains("\"accepted\":true", json);
                Assert.That(progressList.Count, Is.EqualTo(2));

                // 글과 덧붙임의 크기 상한
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{fullId}\",\"text\":\"{new string('a', 200001)}\""),
                    value => json = value);
                StringAssert.Contains("invalid_request", json);
                Assert.That(progressList.Count, Is.EqualTo(2));
                yield return PostRpc(descriptor,
                    Rpc(submit, $"\"requestId\":\"{fullId}\",\"result\":\"답\",\"meta\":\"{new string('m', 20001)}\""),
                    value => json = value);
                StringAssert.Contains("invalid_request", json);
                Assert.That(replyList.Count, Is.EqualTo(0));
                Assert.That(queue.PendingCount, Is.EqualTo(2));

                // 답의 덧붙임
                yield return PostRpc(descriptor,
                    Rpc(submit, $"\"requestId\":\"{fullId}\",\"result\":\"답\",\"meta\":\"{{\\\"model\\\":\\\"m1\\\"}}\""),
                    value => json = value);
                StringAssert.Contains("\"accepted\":true", json);
                Assert.That(replyList.Count, Is.EqualTo(1));
                Assert.That(replyList[0].Result, Is.EqualTo("답"));
                Assert.That(replyList[0].Meta, Is.EqualTo("{\"model\":\"m1\"}"));

                // 닫힌 일의 글은 버림
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{fullId}\",\"text\":\"늦은 글\""), value => json = value);
                StringAssert.Contains("request_not_found", json);
                Assert.That(progressList.Count, Is.EqualTo(2));

                // 덧붙임 없는 답
                yield return PostRpc(descriptor,
                    Rpc(submit, $"\"requestId\":\"{plainId}\",\"result\":\"답\""), value => json = value);
                Assert.That(replyList.Count, Is.EqualTo(2));
                Assert.That(replyList[1].Meta, Is.Empty);

                // 글을 받다 예외가 나도 일은 열려 있음
                Assert.That(queue.TryEnqueue(
                    new GameRuntimeAgentQueue.AgentRequest
                    {
                        Kind = "gm",
                        Content = "받다가 던지는 일",
                        OnProgress = _ => throw new InvalidOperationException("progress")
                    },
                    replyList.Add, out string throwingId, out error), Is.True, error);
                LogAssert.Expect(LogType.Exception,
                    new System.Text.RegularExpressions.Regex("InvalidOperationException"));
                yield return PostRpc(descriptor,
                    Rpc(progress, $"\"requestId\":\"{throwingId}\",\"text\":\"글\""), value => json = value);
                StringAssert.Contains("progress_handler_failed", json);
                Assert.That(queue.PendingCount, Is.EqualTo(1));
                Assert.That(queue.Cancel(throwingId), Is.True);

                // 쌓을 때 거절되는 값
                var bad = new GameRuntimeAgentQueue.AgentRequest { Kind = "gm", Content = "x" };
                bad.Scope = new string('s', 261);
                Assert.That(queue.TryEnqueue(bad, replyList.Add, out _, out error), Is.False);
                StringAssert.Contains("scope", error);
                bad.Scope = new string('s', 260);
                bad.Options = new string('o', 200001);
                Assert.That(queue.TryEnqueue(bad, replyList.Add, out _, out error), Is.False);
                StringAssert.Contains("options", error);
                bad.Options = string.Empty;
                foreach (float timeout in new[] { -1f, float.NaN, float.PositiveInfinity })
                {
                    bad.TimeoutSeconds = timeout;
                    Assert.That(queue.TryEnqueue(bad, replyList.Add, out _, out error), Is.False);
                    StringAssert.Contains("timeoutSeconds", error);
                }
                Assert.That(queue.PendingCount, Is.EqualTo(0));

                // 기한이 지나면 대기 목록이 스스로 닫음
                Assert.That(queue.TryEnqueue(
                    new GameRuntimeAgentQueue.AgentRequest
                    {
                        Kind = "gm",
                        Content = "기한 있는 일",
                        TimeoutSeconds = 0.3f
                    },
                    replyList.Add, out string timedId, out error), Is.True, error);
                Assert.That(queue.TryEnqueue("gm", "기한 없는 일", replyList.Add,
                    out string openId, out error), Is.True, error);
                float waitStarted = Time.realtimeSinceStartup;
                while (replyList.Count < 3 && Time.realtimeSinceStartup - waitStarted < 5f)
                {
                    yield return null;
                }

                Assert.That(replyList.Count, Is.EqualTo(3));
                Assert.That(Time.realtimeSinceStartup - waitStarted, Is.GreaterThan(0.25f));
                Assert.That(replyList[2].RequestId, Is.EqualTo(timedId));
                Assert.That(replyList[2].Success, Is.False);
                Assert.That(replyList[2].Code, Is.EqualTo(GameRuntimeAgentQueue.DeadlineCode));
                yield return PostRpc(descriptor,
                    Rpc(submit, $"\"requestId\":\"{timedId}\",\"result\":\"늦은 답\""), value => json = value);
                StringAssert.Contains("request_not_found", json);
                yield return PostRpc(descriptor, Rpc(pending, "\"idsOnly\":true"), value => json = value);
                StringAssert.Contains($"\"requestIds\":[\"{openId}\"]", json);
                Assert.That(queue.Cancel(openId), Is.True);
            }
            finally
            {
                UnityEngine.Object.Destroy(services);
            }
            yield return null;
        }

        [Serializable]
        private sealed class DeferredValue
        {
            public string value;
            public int waitedFrames;
        }

        /// <summary>
        /// 나중에 답하는 명령의 등록, 늦은 답, 즉시 답, 기한, 예외, 정지 검증
        /// </summary>
        [UnityTest]
        public IEnumerator DeferredCommandsReplyLaterOrClose()
        {
            var services = new GameObject("DeferredRuntimeServices");
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"deferred-runtime-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19985;
                bridge.RequestTimeoutSeconds = 2;
                yield return null;

                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));

                GameRuntimeMcpBridge.RuntimeReply laterReply = null;
                GameRuntimeMcpBridge.RuntimeReply neverReply = null;
                bool secondSend = true;

                IEnumerator SendLater(GameRuntimeMcpBridge.RuntimeReply reply)
                {
                    int startFrame = Time.frameCount;
                    yield return null;
                    yield return null;
                    yield return null;
                    Assert.That(reply.IsOpen, Is.True);
                    Assert.That(reply.Send(GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                        new DeferredValue
                        {
                            value = "later",
                            waitedFrames = Time.frameCount - startFrame
                        })), Is.True);
                    secondSend = reply.Send(
                        GameRuntimeMcpBridge.RuntimeCommandResult.Ok("twice"));
                }

                Assert.That(bridge.RegisterAll(services, out string error,
                    GameRuntimeMcpBridge.BindDeferred("test.deferred.null", null)), Is.False);
                StringAssert.Contains("test.deferred.null", error);

                Assert.That(bridge.RegisterAll(services, out error,
                    GameRuntimeMcpBridge.BindDeferred("test.deferred.later", (_, reply) =>
                    {
                        laterReply = reply;
                        bridge.StartCoroutine(SendLater(reply));
                    }),
                    GameRuntimeMcpBridge.BindDeferred("test.deferred.now", (_, reply) =>
                        reply.Send(GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                            new DeferredValue { value = "now" }))),
                    GameRuntimeMcpBridge.BindDeferred("test.deferred.never", (_, reply) =>
                        neverReply = reply),
                    GameRuntimeMcpBridge.BindDeferred("test.deferred.throws", (_, reply) =>
                        throw new InvalidOperationException("deferred-boom"))), Is.True, error);

                string json = null;
                yield return PostRpc(descriptor, Rpc("test.deferred.later"), value => json = value);
                StringAssert.Contains("\"ok\":true", json);
                StringAssert.Contains("\"value\":\"later\"", json);
                StringAssert.Contains("\"waitedFrames\":3", json);
                Assert.That(laterReply.IsOpen, Is.False);
                Assert.That(secondSend, Is.False);

                yield return PostRpc(descriptor, Rpc("test.deferred.now"), value => json = value);
                StringAssert.Contains("\"value\":\"now\"", json);

                yield return PostRpc(descriptor, Rpc("test.deferred.throws"), value => json = value);
                StringAssert.Contains("handler_failed", json);
                StringAssert.Contains("deferred-boom", json);

                // 답하지 않으면 요청 제한 시간(2초)보다 1초 이른 기한에 브리지가 닫는다.
                float startedAt = Time.realtimeSinceStartup;
                yield return PostRpc(descriptor, Rpc("test.deferred.never"), value => json = value);
                float waited = Time.realtimeSinceStartup - startedAt;
                StringAssert.Contains("deferred_timeout", json);
                Assert.That(waited, Is.GreaterThan(0.8f).And.LessThan(1.9f));
                Assert.That(neverReply.IsOpen, Is.False);
                Assert.That(neverReply.Send(
                    GameRuntimeMcpBridge.RuntimeCommandResult.Ok("late")), Is.False);

                // 기한으로 닫힌 요청이 자리를 돌려주었으므로 다음 요청이 그대로 지나간다.
                yield return PostRpc(descriptor, Rpc("test.deferred.later"), value => json = value);
                StringAssert.Contains("\"value\":\"later\"", json);

                // 답을 기다리는 중에 브리지가 멈추면 창구가 닫힌다.
                neverReply = null;
                string endpoint = descriptor.endpoint.TrimEnd('/') + descriptor.rpcPath;
                using (var request = new UnityWebRequest(endpoint, UnityWebRequest.kHttpVerbPOST))
                {
                    request.uploadHandler = new UploadHandlerRaw(
                        Encoding.UTF8.GetBytes(Rpc("test.deferred.never")));
                    request.downloadHandler = new DownloadHandlerBuffer();
                    request.SetRequestHeader("Content-Type", "application/json");
                    request.SetRequestHeader(descriptor.tokenHeader, descriptor.token);
                    UnityWebRequestAsyncOperation operation = request.SendWebRequest();

                    // 배치 모드는 프레임이 매우 빨리 돌므로 프레임 수가 아니라 시간으로 기다린다.
                    float waitUntil = Time.realtimeSinceStartup + 5f;
                    while (neverReply == null && Time.realtimeSinceStartup < waitUntil)
                    {
                        yield return null;
                    }

                    Assert.That(neverReply, Is.Not.Null);
                    Assert.That(neverReply.IsOpen, Is.True);
                    bridge.StopBridge();
                    Assert.That(neverReply.IsOpen, Is.False);
                    Assert.That(neverReply.Send(
                        GameRuntimeMcpBridge.RuntimeCommandResult.Ok("stopped")), Is.False);

                    waitUntil = Time.realtimeSinceStartup + 5f;
                    while (!operation.isDone && Time.realtimeSinceStartup < waitUntil)
                    {
                        yield return null;
                    }

                    Assert.That(operation.isDone, Is.True);
                }

                Assert.That(bridge.StartBridge(), Is.True);
                descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                yield return PostRpc(descriptor, Rpc("test.deferred.now"), value => json = value);
                StringAssert.Contains("\"value\":\"now\"", json);
            }
            finally
            {
                UnityEngine.Object.Destroy(services);
            }
            yield return null;
        }

        /// <summary>
        /// 화면 캡처 PNG가 크기 상한을 넘으면 가로세로를 반씩 줄이는지 검증
        /// </summary>
        [Test]
        public void ScreenshotShrinksUntilItFitsTheLimit()
        {
            const BindingFlags Hidden = BindingFlags.NonPublic | BindingFlags.Static;
            MethodInfo halve = typeof(GameRuntimeMcpBridge).GetMethod("HalveImage", Hidden);
            MethodInfo encode = typeof(GameRuntimeMcpBridge).GetMethod("EncodeWithinLimit", Hidden);
            Assert.That(halve, Is.Not.Null);
            Assert.That(encode, Is.Not.Null);

            var four = new[]
            {
                new Color32(0, 0, 0, 255),
                new Color32(255, 255, 255, 255),
                new Color32(10, 20, 30, 255),
                new Color32(1, 2, 3, 255)
            };
            var averaged = (Color32[])halve.Invoke(null, new object[] { four, 2, 2 });
            Assert.That(averaged.Length, Is.EqualTo(1));
            Assert.That(averaged[0], Is.EqualTo(new Color32(67, 69, 72, 255)));

            const int Side = 256;
            var random = new System.Random(20261228);
            var noise = new Color32[Side * Side];
            for (int index = 0; index < noise.Length; index++)
            {
                noise[index] = new Color32(
                    (byte)random.Next(256),
                    (byte)random.Next(256),
                    (byte)random.Next(256),
                    255);
            }

            var texture = new Texture2D(Side, Side, TextureFormat.RGB24, false);
            var loaded = new Texture2D(2, 2, TextureFormat.RGB24, false);
            try
            {
                texture.SetPixels32(noise);

                object[] argumentArray = { texture, int.MaxValue, 0, 0 };
                var full = (byte[])encode.Invoke(null, argumentArray);
                Assert.That(full.Length, Is.GreaterThan(100000));
                Assert.That(argumentArray[2], Is.EqualTo(Side));
                Assert.That(argumentArray[3], Is.EqualTo(Side));

                int limit = full.Length / 3;
                argumentArray = new object[] { texture, limit, 0, 0 };
                var small = (byte[])encode.Invoke(null, argumentArray);
                Assert.That(small, Is.Not.Null);
                Assert.That(small.Length, Is.LessThanOrEqualTo(limit));
                Assert.That(argumentArray[2], Is.EqualTo(Side / 2));
                Assert.That(argumentArray[3], Is.EqualTo(Side / 2));
                Assert.That(loaded.LoadImage(small), Is.True);
                Assert.That(loaded.width, Is.EqualTo(Side / 2));
                Assert.That(loaded.height, Is.EqualTo(Side / 2));

                argumentArray = new object[] { texture, 10, 0, 0 };
                Assert.That(encode.Invoke(null, argumentArray), Is.Null);
            }
            finally
            {
                UnityEngine.Object.Destroy(texture);
                UnityEngine.Object.Destroy(loaded);
            }
        }

        private static string Rpc(
            string command,
            string payloadMembers = "")
        {
            return
                "{\"protocol\":1," +
                $"\"command\":\"{command}\"," +
                "\"payload\":{" +
                payloadMembers +
                "}}";
        }

        private static IEnumerator PostRpc(
            SessionDescriptor descriptor,
            string requestJson,
            Action<string> receive,
            string token = null,
            long expectedStatusCode = 200)
        {
            string endpoint =
                descriptor.endpoint.TrimEnd('/') +
                descriptor.rpcPath;

            byte[] bytes =
                Encoding.UTF8.GetBytes(requestJson);

            using (var request =
                   new UnityWebRequest(
                       endpoint,
                       UnityWebRequest.kHttpVerbPOST))
            {
                request.uploadHandler =
                    new UploadHandlerRaw(bytes);

                request.downloadHandler =
                    new DownloadHandlerBuffer();

                request.SetRequestHeader(
                    "Content-Type",
                    "application/json");

                request.SetRequestHeader(
                    descriptor.tokenHeader,
                    token ?? descriptor.token);

                yield return request.SendWebRequest();

                Assert.That(
                    request.responseCode,
                    Is.EqualTo(expectedStatusCode),
                    request.error);

                UnityWebRequest.Result expectedResult =
                    expectedStatusCode < 400
                        ? UnityWebRequest.Result.Success
                        : UnityWebRequest.Result.ProtocolError;

                Assert.That(
                    request.result,
                    Is.EqualTo(expectedResult),
                    request.error);

                receive(request.downloadHandler.text);
            }
        }
    }
}
