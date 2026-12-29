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
using UnityEngine.UIElements;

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
            public string tlsCertificateSha256;
        }

        // 세션 파일의 지문과 같은 인증서일 때만 연결을 받아들임. 호스트 exe가 하는 것과 같은 검사
        private sealed class PinnedCertificate : CertificateHandler
        {
            private readonly string fingerprint;

            public PinnedCertificate(string fingerprint)
            {
                this.fingerprint = fingerprint;
            }

            protected override bool ValidateCertificate(byte[] certificateData)
            {
                return Fingerprint(certificateData) == fingerprint;
            }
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
        /// https로 켠 브리지가 세션 파일의 지문과 같은 인증서로 답하고, 평문 요청에는 HTTP로 답하지 않으며,
        /// 말없이 붙어 있는 연결에 막히지 않는지 검증. http로 켠 세션 파일은 예전 모양 그대로인지도 함께 확인
        /// </summary>
        [UnityTest]
        public IEnumerator HttpsBridgeAnswersOnlyOverItsPinnedCertificate()
        {
            var services = new GameObject("HttpsBridgeServices");
            services.SetActive(false);
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"https-bridge-test-{Guid.NewGuid():N}.json";
                bridge.SessionProductName = "UnityGameRuntimeHttpsTest";
                bridge.PreferredPort = 19915;
                bridge.UseHttps = true;
                services.SetActive(true);
                yield return null;

                // 인증서를 만드는 동안에는 세션 파일이 없고, 다 만든 뒤에 듣기 시작함
                yield return WaitUntil(
                    () => bridge.IsListenerRunning && File.Exists(bridge.SessionPath),
                    "https 세션 파일");
                SessionDescriptor descriptor =
                    JsonUtility.FromJson<SessionDescriptor>(
                        File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                Assert.That(descriptor.endpoint, Is.EqualTo($"https://127.0.0.1:{bridge.ActivePort}/"));
                Assert.That(descriptor.tlsCertificateSha256, Does.Match("^[0-9a-f]{64}$"));

                string json = null;
                yield return PostRpc(descriptor, Rpc("runtime.status"), value => json = value);
                StatusResponse status = JsonUtility.FromJson<StatusResponse>(json);
                Assert.That(status.ok, Is.True, json);
                Assert.That(status.result.product, Is.EqualTo("UnityGameRuntimeHttpsTest"));

                // 토큰 검사는 https에서도 같음
                yield return PostRpc(
                    descriptor,
                    Rpc("runtime.status"),
                    value => json = value,
                    token: "invalid-token",
                    expectedStatusCode: 401);
                Assert.That(
                    JsonUtility.FromJson<StatusResponse>(json).error.code,
                    Is.EqualTo("unauthorized"));

                // 붙기만 하고 아무것도 보내지 않는 연결이 있어도 다음 요청은 지나감
                using (var silent = new System.Net.Sockets.TcpClient())
                {
                    silent.Connect(System.Net.IPAddress.Loopback, bridge.ActivePort);
                    yield return PostRpc(descriptor, Rpc("runtime.status"), value => json = value);
                    Assert.That(JsonUtility.FromJson<StatusResponse>(json).ok, Is.True, json);
                }

                // 암호화하지 않은 요청은 토큰이 맞아도 HTTP 답을 받지 못함
                using (var plain = new System.Net.Sockets.TcpClient())
                {
                    plain.Connect(System.Net.IPAddress.Loopback, bridge.ActivePort);
                    System.Net.Sockets.NetworkStream stream = plain.GetStream();
                    byte[] request = Encoding.ASCII.GetBytes(
                        $"POST {descriptor.rpcPath} HTTP/1.1\r\nHost: 127.0.0.1\r\n" +
                        $"{descriptor.tokenHeader}: {descriptor.token}\r\nContent-Length: 2\r\n\r\n{{}}");
                    stream.Write(request, 0, request.Length);
                    byte[] buffer = new byte[256];
                    System.Threading.Tasks.Task<int> read =
                        stream.ReadAsync(buffer, 0, buffer.Length);
                    yield return WaitUntil(() => read.IsCompleted, "평문 요청이 끊김", 15f);

                    // 연결이 끊기거나 TLS 경고만 돌아옴
                    if (read.Status == System.Threading.Tasks.TaskStatus.RanToCompletion &&
                        read.Result > 0)
                    {
                        StringAssert.DoesNotStartWith(
                            "HTTP/",
                            Encoding.ASCII.GetString(buffer, 0, read.Result));
                    }
                }

                // 멈추면 세션 파일이 없어지고, http로 다시 켜면 세션 파일에 지문 칸이 없음
                string sessionPath = bridge.SessionPath;
                bridge.StopBridge();
                Assert.That(File.Exists(sessionPath), Is.False);
                Assert.That(bridge.IsListenerRunning, Is.False);

                bridge.UseHttps = false;
                Assert.That(bridge.StartBridge(), Is.True);
                Assert.That(bridge.IsListenerRunning, Is.True);
                string plainSession = File.ReadAllText(bridge.SessionPath, Encoding.UTF8);
                StringAssert.DoesNotContain("tlsCertificateSha256", plainSession);
                descriptor = JsonUtility.FromJson<SessionDescriptor>(plainSession);
                Assert.That(descriptor.endpoint, Is.EqualTo($"http://127.0.0.1:{bridge.ActivePort}/"));
                yield return PostRpc(descriptor, Rpc("runtime.status"), value => json = value);
                Assert.That(JsonUtility.FromJson<StatusResponse>(json).ok, Is.True, json);
                bridge.StopBridge();

                // 인증서를 만드는 중에 멈추면 듣기를 열지 않고 세션 파일도 만들지 않음
                bridge.UseHttps = true;
                Assert.That(bridge.StartBridge(), Is.True);
                bridge.StopBridge();
                float settleUntil = Time.realtimeSinceStartup + 6f;
                while (Time.realtimeSinceStartup < settleUntil)
                {
                    Assert.That(bridge.IsListenerRunning, Is.False);
                    Assert.That(bridge.SessionPath, Is.Empty);
                    yield return null;
                }
            }
            finally
            {
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }
            }

            yield return null;
        }

        /// <summary>
        /// https로 켠 브리지가 여러 요청을 함께 받는지, 답을 기다리는 중에 멈추면 연결을 끊는지,
        /// 나눠서 온 요청·HTTP 모양이 아닌 요청·너무 큰 요청·토큰이 틀린 요청에 무엇을 답하는지 검증
        /// </summary>
        [UnityTest]
        public IEnumerator HttpsBridgeHandlesConcurrentHeldAndOddRequests()
        {
            var services = new GameObject("HttpsOddRequestServices");
            services.SetActive(false);
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"https-odd-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19905;
                bridge.UseHttps = true;
                bridge.MaxConcurrentRequests = 4;
                bridge.RequestTimeoutSeconds = 6;
                bridge.MaxRequestBytes = 2048;
                services.SetActive(true);
                yield return null;
                yield return WaitUntil(
                    () => bridge.IsListenerRunning && File.Exists(bridge.SessionPath),
                    "https 세션 파일");
                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                int port = bridge.ActivePort;

                var heldList = new List<GameRuntimeMcpBridge.RuntimeReply>();
                Assert.That(bridge.RegisterAll(services, out string error,
                    GameRuntimeMcpBridge.BindDeferred("test.https.hold", (_, reply) =>
                        heldList.Add(reply)),
                    GameRuntimeMcpBridge.BindDeferred("test.https.echo", (_, reply) =>
                        reply.Send(GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                            new DeferredValue { value = "echo" }))),
                    GameRuntimeMcpBridge.BindDeferred("test.https.big", (_, reply) =>
                        reply.Send(GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                            new DeferredValue { value = new string('x', 1500000) })))), Is.True, error);

                string tokenLine = $"{descriptor.tokenHeader}: {descriptor.token}\r\n";
                string Post(string body, string headers) =>
                    $"POST {descriptor.rpcPath} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}" +
                    $"Content-Length: {Encoding.UTF8.GetByteCount(body)}\r\n\r\n{body}";

                // 세 요청이 답을 기다리는 동안 함께 받아져 있음
                var holdTaskList = new List<System.Threading.Tasks.Task<string>>();
                for (int index = 0; index < 3; index++)
                {
                    holdTaskList.Add(SendRawOverTls(
                        descriptor, port, Post(Rpc("test.https.hold"), tokenLine)));
                }

                yield return WaitUntil(() => heldList.Count == 3, "세 요청이 함께 받아짐");
                for (int index = 0; index < heldList.Count; index++)
                {
                    Assert.That(heldList[index].Send(GameRuntimeMcpBridge.RuntimeCommandResult.Ok(
                        new DeferredValue { value = "held" + index })), Is.True);
                }

                foreach (System.Threading.Tasks.Task<string> task in holdTaskList)
                {
                    yield return WaitUntil(() => task.IsCompleted, "기다리던 요청의 답");
                    StringAssert.StartsWith("HTTP/1.1 200 OK\r\n", task.Result);
                    StringAssert.Contains("\"value\":\"held", task.Result);
                    StringAssert.Contains("Connection: close", task.Result);
                }

                // 머리와 본문이 따로 와도 한 요청으로 읽음
                string whole = Post(Rpc("test.https.echo"), tokenLine);
                int split = whole.IndexOf("\r\n\r\n", StringComparison.Ordinal) + 4;
                System.Threading.Tasks.Task<string> answer = SendRawOverTls(
                    descriptor, port, whole.Substring(0, 20), whole.Substring(20, split - 20), whole.Substring(split));
                yield return WaitUntil(() => answer.IsCompleted, "나눠 보낸 요청의 답");
                StringAssert.StartsWith("HTTP/1.1 200 OK\r\n", answer.Result);
                StringAssert.Contains("\"value\":\"echo\"", answer.Result);

                var oddCaseList = new List<(string what, string request, string status, string code)>
                {
                    ("HTTP 모양이 아닌 요청", "hello there\r\n\r\n",
                        "400 Bad Request", "bad_request"),
                    ("이어 쓴 헤더", $"POST {descriptor.rpcPath} HTTP/1.1\r\nX-A: 1\r\n folded\r\n{tokenLine}\r\n",
                        "400 Bad Request", "bad_request"),
                    ("chunked 본문", $"POST {descriptor.rpcPath} HTTP/1.1\r\n{tokenLine}Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
                        "400 Bad Request", "bad_request"),
                    ("숫자가 아닌 길이", $"POST {descriptor.rpcPath} HTTP/1.1\r\n{tokenLine}Content-Length: 1e3\r\n\r\n",
                        "400 Bad Request", "bad_request"),
                    ("다른 길이가 두 번", $"POST {descriptor.rpcPath} HTTP/1.1\r\n{tokenLine}Content-Length: 2\r\nContent-Length: 3\r\n\r\n{{}}",
                        "400 Bad Request", "bad_request"),
                    ("너무 큰 본문", $"POST {descriptor.rpcPath} HTTP/1.1\r\n{tokenLine}Content-Length: 5000\r\n\r\n",
                        "413 Request Entity Too Large", "request_too_large"),
                    ("다른 경로", $"POST /other HTTP/1.1\r\n{tokenLine}Content-Length: 0\r\n\r\n",
                        "404 Not Found", "not_found"),
                    ("GET", $"GET {descriptor.rpcPath} HTTP/1.1\r\n{tokenLine}\r\n",
                        "404 Not Found", "not_found"),
                    ("토큰 없음", Post(Rpc("test.https.echo"), string.Empty),
                        "401 Unauthorized", "unauthorized"),
                    ("토큰이 두 번", Post(Rpc("test.https.echo"), tokenLine + tokenLine),
                        "401 Unauthorized", "unauthorized"),
                };

                foreach ((string what, string request, string statusLine, string code) in oddCaseList)
                {
                    float oddStartedAt = Time.realtimeSinceStartup;
                    System.Threading.Tasks.Task<string> odd =
                        SendRawOverTls(descriptor, port, request);
                    yield return WaitUntil(() => odd.IsCompleted, what);
                    // 틀린 요청에도 기다리게 하지 않고 바로 답함
                    Assert.That(Time.realtimeSinceStartup - oddStartedAt, Is.LessThan(3f), what);
                    StringAssert.StartsWith($"HTTP/1.1 {statusLine}\r\n", odd.Result, what);
                    StringAssert.Contains($"\"code\":\"{code}\"", odd.Result, what);
                }

                // 틀린 요청들 뒤에도 다음 요청은 그대로 지나감
                string json = null;
                yield return PostRpc(descriptor, Rpc("test.https.echo"), value => json = value);
                StringAssert.Contains("\"value\":\"echo\"", json);

                // 상한(2048바이트)에 가까운 본문과 큰 답(1.5MB)도 그대로 오감
                string padded = Rpc("test.https.echo", "\"pad\":\"" + new string('p', 1900) + "\"");
                Assert.That(Encoding.UTF8.GetByteCount(padded), Is.InRange(1900, 2048));
                yield return PostRpc(descriptor, padded, value => json = value);
                StringAssert.Contains("\"value\":\"echo\"", json);
                yield return PostRpc(descriptor, Rpc("test.https.big"), value => json = value);
                Assert.That(json.Length, Is.GreaterThan(1500000));
                StringAssert.Contains("xxxx\",\"waitedFrames\":0}", json);

                // 답을 기다리는 중에 브리지가 멈추면 창구가 닫히고 연결이 끊김
                heldList.Clear();
                System.Threading.Tasks.Task<string> cut = SendRawOverTls(
                    descriptor, port, Post(Rpc("test.https.hold"), tokenLine));
                yield return WaitUntil(() => heldList.Count == 1, "멈추기 전에 받아진 요청");
                float stopStartedAt = Time.realtimeSinceStartup;
                bridge.StopBridge();
                Assert.That(Time.realtimeSinceStartup - stopStartedAt, Is.LessThan(2f));
                Assert.That(heldList[0].IsOpen, Is.False);
                yield return WaitUntil(() => cut.IsCompleted, "끊긴 요청", 10f);
                StringAssert.DoesNotContain("200 OK", cut.Result);

                // 다시 켜면 인증서를 새로 만들어 지문이 달라짐
                string firstFingerprint = descriptor.tlsCertificateSha256;
                Assert.That(bridge.StartBridge(), Is.True);
                yield return WaitUntil(
                    () => bridge.IsListenerRunning && File.Exists(bridge.SessionPath),
                    "다시 켠 https 세션 파일");
                descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                Assert.That(descriptor.tlsCertificateSha256, Is.Not.EqualTo(firstFingerprint));
                yield return PostRpc(descriptor, Rpc("test.https.echo"), value => json = value);
                StringAssert.Contains("\"value\":\"echo\"", json);
            }
            finally
            {
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }
            }

            yield return null;
        }

        // 세션 파일의 지문으로 서버를 확인한 TLS 연결에 글을 그대로 보내고, 연결이 닫힐 때까지 받은 것을 돌려줌
        // 조각을 여러 개 주면 사이를 두고 나눠 보냄. 연결이 중간에 끊기면 그때까지 받은 것을 돌려줌
        private static System.Threading.Tasks.Task<string> SendRawOverTls(
            SessionDescriptor descriptor,
            int port,
            params string[] parts)
        {
            string fingerprint = descriptor.tlsCertificateSha256;
            return System.Threading.Tasks.Task.Run(() =>
            {
                var received = new MemoryStream();
                using (var client = new System.Net.Sockets.TcpClient())
                {
                    client.Connect(System.Net.IPAddress.Loopback, port);
                    client.ReceiveTimeout = 15000;
                    client.SendTimeout = 15000;
                    using (var stream = new System.Net.Security.SslStream(
                               client.GetStream(),
                               false,
                               (sender, certificate, chain, errors) =>
                                   certificate != null &&
                                   Fingerprint(certificate.GetRawCertData()) == fingerprint))
                    {
                        stream.AuthenticateAsClient(
                            "127.0.0.1",
                            null,
                            System.Security.Authentication.SslProtocols.Tls12,
                            false);

                        try
                        {
                            for (int index = 0; index < parts.Length; index++)
                            {
                                if (index > 0)
                                {
                                    System.Threading.Thread.Sleep(80);
                                }

                                byte[] bytes = Encoding.UTF8.GetBytes(parts[index]);
                                stream.Write(bytes, 0, bytes.Length);
                                stream.Flush();
                            }

                            byte[] buffer = new byte[4096];
                            while (true)
                            {
                                int read = stream.Read(buffer, 0, buffer.Length);
                                if (read <= 0)
                                {
                                    break;
                                }

                                received.Write(buffer, 0, read);
                            }
                        }
                        catch (IOException)
                        {
                        }
                        catch (System.Net.Sockets.SocketException)
                        {
                        }
                        catch (ObjectDisposedException)
                        {
                        }
                    }
                }

                return Encoding.UTF8.GetString(received.ToArray());
            });
        }

        private static string Fingerprint(byte[] certificateData)
        {
            using (var sha = System.Security.Cryptography.SHA256.Create())
            {
                var builder = new StringBuilder();
                foreach (byte value in sha.ComputeHash(certificateData))
                {
                    builder.Append(value.ToString("x2"));
                }

                return builder.ToString();
            }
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

        private const string HostExeVariable = "GAME_RUNTIME_MCP_HOST_EXE";
        private const string FakeAgentExeVariable = "GAME_RUNTIME_MCP_FAKE_AGENT_EXE";

        /// <summary>
        /// 상대 경로의 기준과 exe에 넘기는 명령줄의 따옴표 처리 검증
        /// </summary>
        [Test]
        public void AgentHostResolvesPathsAndQuotesTheCommandLine()
        {
            string baseFolder = Path.Combine(Path.GetTempPath(), "grmh base");
            Assert.That(
                GameRuntimeAgentHost.ResolvePath("host.exe", baseFolder),
                Is.EqualTo(Path.Combine(baseFolder, "host.exe")));
            Assert.That(
                GameRuntimeAgentHost.ResolvePath("tools/../host.exe", baseFolder),
                Is.EqualTo(Path.Combine(baseFolder, "host.exe")));
            string absolute = Path.Combine(Path.GetTempPath(), "elsewhere", "host.exe");
            Assert.That(GameRuntimeAgentHost.ResolvePath(absolute, baseFolder), Is.EqualTo(absolute));
            Assert.That(GameRuntimeAgentHost.ResolvePath("  ", baseFolder), Is.EqualTo(string.Empty));
            Assert.That(
                GameRuntimeAgentHost.BaseFolder,
                Is.EqualTo(Path.GetDirectoryName(Path.GetFullPath(Application.dataPath))));

            string line = GameRuntimeAgentHost.BuildCommandLine(
                @"C:\Games\My Game\host.exe",
                @"C:\Users\a b\session.json",
                @"C:\cfg\agent.json",
                @"C:\state\");
            Assert.That(line, Is.EqualTo(
                "\"C:\\Games\\My Game\\host.exe\" agent" +
                " --session-file \"C:\\Users\\a b\\session.json\"" +
                " --agent-file \"C:\\cfg\\agent.json\"" +
                " --state-root \"C:\\state\\\\\""));
        }

        /// <summary>
        /// 세션을 기다리는 동안과 exe·설정 파일이 없을 때 아무것도 띄우지 않고 상태로 알리는지 검증
        /// </summary>
        [UnityTest]
        public IEnumerator AgentHostWaitsForTheSessionAndReportsMissingFiles()
        {
            if (Application.platform != RuntimePlatform.WindowsEditor &&
                Application.platform != RuntimePlatform.WindowsPlayer)
            {
                Assert.Ignore("호스트 exe는 Windows용이라 건너뜀");
            }

            string folder = NewAgentHostFolder();
            var services = new GameObject("AgentHostMissingServices");
            services.SetActive(false);
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-host-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19955;
                bridge.enabled = false;
                services.AddComponent<GameRuntimeAgentQueue>();
                var host = services.AddComponent<GameRuntimeAgentHost>();
                host.StartOnEnable = false;
                host.HostExecutablePath = Path.Combine(folder, "missing-host.exe");
                host.SettingsFilePath = Path.Combine(folder, "missing-settings.json");
                host.StateFolderPath = Path.Combine(folder, "state");
                var changeList = new List<string>();
                host.StateChanged += changed => changeList.Add($"{changed.State}:{changed.StateReason}");
                services.SetActive(true);
                yield return null;

                // 켜라고 하기 전에는 꺼짐
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Off));
                Assert.That(GameRuntimeAgentHost.Instance, Is.SameAs(host));

                // 브리지가 세션을 열기 전에는 기다림
                Assert.That(host.Restart(), Is.True);
                for (int frame = 0; frame < 5; frame++)
                {
                    yield return null;
                }

                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Starting));
                Assert.That(host.StateReason, Is.EqualTo(GameRuntimeAgentHost.WaitingForSessionReason));

                bridge.enabled = true;
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Ended,
                    "exe 없음 상태");
                Assert.That(host.StateReason, Is.EqualTo(GameRuntimeAgentHost.HostMissingReason));
                Assert.That(host.HostProcessId, Is.EqualTo(0));
                Assert.That(host.ExitCode, Is.EqualTo(GameRuntimeAgentHost.NoExitCode));

                // exe 자리에 파일은 있지만 설정 파일이 없음. 띄우기 전에 멈추므로 이 파일은 실행되지 않음
                string placeholder = Path.Combine(folder, "placeholder-host.exe");
                File.WriteAllText(placeholder, "not a program");
                host.HostExecutablePath = placeholder;
                Assert.That(host.Restart(), Is.True);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Ended,
                    "설정 파일 없음 상태");
                Assert.That(host.StateReason, Is.EqualTo(GameRuntimeAgentHost.SettingsMissingReason));
                Assert.That(host.HostProcessId, Is.EqualTo(0));
                Assert.That(Directory.Exists(host.ResolvedStateFolderPath), Is.False);

                host.enabled = false;
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Off));
                Assert.That(GameRuntimeAgentHost.Instance, Is.Null);
                Assert.That(host.Restart(), Is.False);
                Assert.That(changeList, Is.EqualTo(new[]
                {
                    "Starting:waiting_for_session",
                    "Ended:host_missing",
                    "Starting:waiting_for_session",
                    "Ended:settings_missing",
                    "Off:"
                }));
            }
            finally
            {
                // 띄운 exe가 폴더를 잡고 있으므로 구성 요소를 바로 없애 exe를 끝낸 뒤에 지운다.
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }

                DeleteAgentHostFolder(folder);
            }

            yield return null;
            Assert.That(Directory.Exists(folder), Is.False, "테스트 폴더가 남음");
        }

        /// <summary>
        /// 빌드한 호스트 exe를 창 없이 켜고, 끄고, 스스로 끝난 것을 알리고, 다시 켜라고 할 때만 켜는지 검증
        /// 환경 변수 GAME_RUNTIME_MCP_HOST_EXE에 exe 경로가 있을 때만 실행
        /// </summary>
        [UnityTest]
        public IEnumerator AgentHostStartsStopsAndReportsTheRealHost()
        {
            string hostPath = RequireProgram(HostExeVariable);
            string folder = NewAgentHostFolder();
            string settingsPath = Path.Combine(folder, "agent settings.json");
            // AI 프로그램은 일이 올 때 처음 켜지므로 이 테스트에서는 켜지지 않음
            string settings =
                "{\"providers\":{\"codex\":{\"command\":" +
                JsonText(Path.Combine(folder, "codex-never-started.cmd")) +
                ",\"model\":\"test-model\"}},\"kinds\":{\"turn\":{\"timeoutSeconds\":20}}}";
            File.WriteAllText(settingsPath, settings, new UTF8Encoding(false));

            var services = new GameObject("AgentHostRealServices");
            services.SetActive(false);
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-host-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19945;
                services.AddComponent<GameRuntimeAgentQueue>();
                var host = services.AddComponent<GameRuntimeAgentHost>();
                host.HostExecutablePath = hostPath;
                host.SettingsFilePath = settingsPath;
                host.StateFolderPath = Path.Combine(folder, "state");
                var changeList = new List<string>();
                host.StateChanged += changed => changeList.Add($"{changed.State}:{changed.StateReason}");
                services.SetActive(true);

                // 플레이가 시작되면 켜짐
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "처음 켜짐");
                Assert.That(changeList, Is.EqualTo(new[]
                {
                    "Starting:waiting_for_session",
                    "Starting:waiting_for_attach",
                    "Running:"
                }));
                Assert.That(host.LastHostMessage, Is.EqualTo("agent: attached"));
                int firstId = host.HostProcessId;
                Assert.That(IsProcessAlive(firstId), Is.True);
                Assert.That(File.Exists(Path.Combine(host.ResolvedStateFolderPath, "agent.lock")), Is.True);

                // 구성 요소를 끄면 꺼짐
                host.enabled = false;
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Off));
                Assert.That(host.HostProcessId, Is.EqualTo(0));
                Assert.That(IsProcessAlive(firstId), Is.False);

                host.enabled = true;
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "다시 켜짐");
                int secondId = host.HostProcessId;
                Assert.That(secondId, Is.Not.EqualTo(firstId));

                // 브리지가 세션을 닫으면 exe가 스스로 끝나고, 구성 요소는 다시 켜지 않음
                bridge.enabled = false;
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Ended,
                    "exe가 스스로 끝남");
                Assert.That(host.StateReason, Is.EqualTo(GameRuntimeAgentHost.ExitedReason));
                Assert.That(host.ExitCode, Is.EqualTo(0));
                StringAssert.StartsWith("agent: stopped:", host.LastHostMessage);
                Assert.That(IsProcessAlive(secondId), Is.False);

                bridge.enabled = true;
                for (int frame = 0; frame < 30; frame++)
                {
                    yield return null;
                }

                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Ended));
                Assert.That(host.HostProcessId, Is.EqualTo(0));

                // 게임이 다시 켜라고 하면 켜짐
                Assert.That(host.Restart(), Is.True);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "Restart로 켜짐");
                int thirdId = host.HostProcessId;

                // 설정이 틀리면 exe가 종료 코드 1로 끝나고 그 까닭이 마지막 줄에 남음
                File.WriteAllText(settingsPath, "{", new UTF8Encoding(false));
                Assert.That(host.Restart(), Is.True);
                Assert.That(IsProcessAlive(thirdId), Is.False);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Ended,
                    "틀린 설정으로 끝남");
                Assert.That(host.StateReason, Is.EqualTo(GameRuntimeAgentHost.ExitedReason));
                Assert.That(host.ExitCode, Is.EqualTo(1));
                StringAssert.Contains("could not start", host.LastHostMessage);

                // 게임 오브젝트가 사라지면 꺼짐
                File.WriteAllText(settingsPath, settings, new UTF8Encoding(false));
                Assert.That(host.Restart(), Is.True);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "마지막으로 켜짐");
                int fourthId = host.HostProcessId;
                UnityEngine.Object.Destroy(services);
                yield return null;
                Assert.That(IsProcessAlive(fourthId), Is.False);
            }
            finally
            {
                // 띄운 exe가 폴더를 잡고 있으므로 구성 요소를 바로 없애 exe를 끝낸 뒤에 지운다.
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }

                DeleteAgentHostFolder(folder);
            }

            yield return null;
            Assert.That(Directory.Exists(folder), Is.False, "테스트 폴더가 남음");
        }

        /// <summary>
        /// 게임이 쌓은 일 하나가 진짜 호스트 exe와 가짜 AI 프로그램을 거쳐 답으로 돌아오는지,
        /// exe를 끝내면 exe가 띄운 AI 프로그램도 함께 끝나는지 검증
        /// 환경 변수 GAME_RUNTIME_MCP_HOST_EXE와 GAME_RUNTIME_MCP_FAKE_AGENT_EXE가 있을 때만 실행
        /// </summary>
        [UnityTest]
        public IEnumerator AgentHostCarriesOneRequestThroughTheRealHost()
        {
            yield return CarryOneRequestThroughTheRealHost(false);
        }

        /// <summary>
        /// 브리지를 https로 켰을 때도 진짜 호스트 exe가 세션 파일의 지문으로 붙어 일 하나를 나르는지 검증
        /// 환경 변수 GAME_RUNTIME_MCP_HOST_EXE와 GAME_RUNTIME_MCP_FAKE_AGENT_EXE가 있을 때만 실행
        /// </summary>
        [UnityTest]
        public IEnumerator AgentHostCarriesOneRequestThroughTheRealHostOverHttps()
        {
            yield return CarryOneRequestThroughTheRealHost(true);
        }

        private IEnumerator CarryOneRequestThroughTheRealHost(bool useHttps)
        {
            string hostPath = RequireProgram(HostExeVariable);
            string fakeAgentPath = RequireProgram(FakeAgentExeVariable);
            string folder = NewAgentHostFolder();
            string scriptPath = Path.Combine(folder, "script.txt");
            File.WriteAllText(
                scriptPath,
                "expect \"method\":\"initialize\"\n" +
                "send {\"id\":{id},\"result\":{}}\n" +
                "expect \"method\":\"initialized\"\n" +
                "expect \"method\":\"thread/start\"\n" +
                "send {\"id\":{id},\"result\":{\"thread\":{\"id\":\"thread-1\"}}}\n" +
                "expect \"method\":\"turn/start\" && \"threadId\":\"thread-1\"\n" +
                "send {\"id\":{id},\"result\":{\"turn\":{\"id\":\"turn-1\",\"model\":\"confirmed-model\"}}}\n" +
                "send {\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"agentMessage\",\"text\":\"{\\\"answer\\\":\\\"게임에 돌아갈 답\\\"}\"}}}\n" +
                "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"turn-1\",\"status\":\"completed\"}}}\n" +
                "wait-eof\n",
                new UTF8Encoding(false));
            string wrapperPath = Path.Combine(folder, "codex.cmd");
            File.WriteAllText(
                wrapperPath,
                $"@\"{fakeAgentPath}\" \"{scriptPath}\" --log \"{Path.Combine(folder, "received.log")}\" %*\r\n",
                new UTF8Encoding(false));
            string settingsPath = Path.Combine(folder, "agent settings.json");
            File.WriteAllText(
                settingsPath,
                "{\"providers\":{\"codex\":{\"command\":" + JsonText(wrapperPath) +
                ",\"model\":\"test-model\",\"disableMcpServers\":false,\"roleHistory\":true}}," +
                "\"kinds\":{\"turn\":{\"timeoutSeconds\":20}}}",
                new UTF8Encoding(false));
            int fakeAgentCountBefore = CountProcesses(fakeAgentPath);

            var services = new GameObject("AgentHostRoundTripServices");
            services.SetActive(false);
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-host-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = useHttps ? 19925 : 19935;
                bridge.UseHttps = useHttps;
                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                var host = services.AddComponent<GameRuntimeAgentHost>();
                host.HostExecutablePath = hostPath;
                host.SettingsFilePath = settingsPath;
                host.StateFolderPath = Path.Combine(folder, "state");
                services.SetActive(true);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "exe 켜짐");
                StringAssert.Contains(
                    useHttps ? "\"https://127.0.0.1:" : "\"http://127.0.0.1:",
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));

                var replyList = new List<GameRuntimeAgentQueue.AgentReply>();
                Assert.That(queue.TryEnqueue("turn", "hello from the game", replyList.Add,
                    out string requestId, out string error), Is.True, error);
                yield return WaitUntil(() => replyList.Count == 1, "맡긴 일의 답");
                Assert.That(replyList[0].RequestId, Is.EqualTo(requestId));
                Assert.That(replyList[0].Success, Is.True, $"{replyList[0].Code}: {replyList[0].Message}");
                // exe는 AI의 답에서 JSON 객체 하나를 꺼내 그 글을 돌려줌
                Assert.That(
                    JsonUtility.FromJson<AnswerResult>(replyList[0].Result).answer,
                    Is.EqualTo("게임에 돌아갈 답"));
                StringAssert.Contains("codex", replyList[0].Meta);
                StringAssert.Contains("thread-1", replyList[0].Meta);
                // exe는 답을 게임에 넣은 뒤에 요청 번호와 결과 코드만 한 줄로 알림
                yield return WaitUntil(
                    () => host.LastHostMessage.Contains("request=" + requestId),
                    "exe의 처리 알림");
                StringAssert.Contains("code=ok", host.LastHostMessage);
                StringAssert.DoesNotContain("hello from the game", host.LastHostMessage);
                StringAssert.Contains("hello from the game", File.ReadAllText(Path.Combine(folder, "received.log"), Encoding.UTF8));

                // 세션이 열린 채로 끄면 exe를 바로 끝냄. exe가 띄운 AI 프로그램도 같이 끝나야 함
                Assert.That(CountProcesses(fakeAgentPath), Is.EqualTo(fakeAgentCountBefore + 1));
                int hostId = host.HostProcessId;
                host.enabled = false;
                Assert.That(IsProcessAlive(hostId), Is.False);
                yield return WaitUntil(
                    () => CountProcesses(fakeAgentPath) == fakeAgentCountBefore,
                    "exe가 띄운 AI 프로그램이 끝남");
            }
            finally
            {
                // 띄운 exe가 폴더를 잡고 있으므로 구성 요소를 바로 없애 exe를 끝낸 뒤에 지운다.
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }

                DeleteAgentHostFolder(folder);
            }

            yield return null;
            Assert.That(Directory.Exists(folder), Is.False, "테스트 폴더가 남음");
        }

        [Serializable]
        private sealed class AnswerResult
        {
            public string answer;
        }

        /// <summary>
        /// 설정 파일에서 화면에 보일 것(적힌 AI 프로그램, 그 모델, 기본 AI 프로그램)만 읽는지 검증
        /// </summary>
        [Test]
        public void AgentSettingsFileListsProvidersAndTheDefault()
        {
            Assert.That(GameRuntimeAgentSettingsFile.TryParse(
                "\uFEFF{ \"kinds\": {\"turn\": {\"timeoutSeconds\": 20, \"tags\": [1, [2, {\"a\": null}], \"x\"]}},\n" +
                "  \"providers\": {\"codex\": {\"command\": \"C:\\\\tools\\\\codex.cmd\", \"model\": \"gpt-\\u0035\", \"roleHistory\": true},\n" +
                "                \"grok\": {}, \"claude\": {\"model\": \"claude-x\", \"systemPrompt\": \"say \\\"hi\\\"\"}},\n" +
                "  \"defaultProvider\": \"claude\" }",
                out GameRuntimeAgentSettingsFile.Summary summary, out string error), Is.True, error);
            Assert.That(summary.DefaultProvider, Is.EqualTo("claude"));
            Assert.That(summary.Providers.Count, Is.EqualTo(3));
            Assert.That(summary.Providers[0].Name, Is.EqualTo("codex"));
            Assert.That(summary.ModelOf("codex"), Is.EqualTo("gpt-5"));
            Assert.That(summary.Has("grok"), Is.True);
            Assert.That(summary.ModelOf("grok"), Is.EqualTo(string.Empty));
            Assert.That(summary.ModelOf("claude"), Is.EqualTo("claude-x"));
            Assert.That(summary.Has("antigravity"), Is.False);

            // AI 프로그램이 하나뿐이면 적지 않아도 그것이 기본
            Assert.That(GameRuntimeAgentSettingsFile.TryParse(
                "{\"providers\":{\"grok\":{}},\"kinds\":{}}", out summary, out error), Is.True, error);
            Assert.That(summary.DefaultProvider, Is.EqualTo("grok"));
            Assert.That(GameRuntimeAgentSettingsFile.TryParse(
                "{\"providers\":{\"grok\":{},\"codex\":{\"model\":\"m\"}}}", out summary, out error), Is.True, error);
            Assert.That(summary.DefaultProvider, Is.EqualTo(string.Empty));

            foreach (string broken in new[] { "", "[]", "{", "{\"providers\":{\"codex\":{\"model\":\"m\"}", "{\"providers\":{\"codex\":{\"model\":\"m\\q\"}}}", "{\"a\":1,}" })
            {
                Assert.That(GameRuntimeAgentSettingsFile.TryParse(broken, out summary, out error), Is.False, broken);
                Assert.That(summary, Is.Null, broken);
                Assert.That(error, Is.Not.Empty, broken);
            }

            Assert.That(GameRuntimeAgentSettingsFile.TryRead(
                Path.Combine(Path.GetTempPath(), $"grmh-missing-{Guid.NewGuid():N}.json"), out summary, out error), Is.False);
        }

        /// <summary>
        /// 옵션을 적지 않은 일에만 고른 AI 프로그램과 모델이 붙는지, 닫힌 일마다 알림이 한 번씩 오는지 검증
        /// </summary>
        [UnityTest]
        public IEnumerator AgentQueueAttachesTheChosenProviderAndAnnouncesClosedRequests()
        {
            Assert.That(GameRuntimeAgentQueue.BuildOptions(null, " "), Is.EqualTo(string.Empty));
            Assert.That(GameRuntimeAgentQueue.BuildOptions(" claude ", null), Is.EqualTo("{\"provider\":\"claude\"}"));
            Assert.That(GameRuntimeAgentQueue.BuildOptions("", "m-1"), Is.EqualTo("{\"model\":\"m-1\"}"));
            Assert.That(GameRuntimeAgentQueue.BuildOptions("a\"b\\c\n", "m"), Is.EqualTo("{\"provider\":\"a\\\"b\\\\c\",\"model\":\"m\"}"));
            Assert.That(GameRuntimeAgentQueue.IsModelText("gpt-5.6_sol:x"), Is.True);
            Assert.That(GameRuntimeAgentQueue.IsModelText(new string('a', 64)), Is.True);
            foreach (string wrong in new[] { null, "", "a b", "모델", "a/b", new string('a', 65) })
            {
                Assert.That(GameRuntimeAgentQueue.IsModelText(wrong), Is.False, wrong);
            }

            var services = new GameObject("AgentDefaultsServices");
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-runtime-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19905;
                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                yield return null;

                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                var orderList = new List<string>();
                queue.RequestClosed += reply => orderList.Add($"closed:{reply.RequestId}:{reply.Code}");
                Action<GameRuntimeAgentQueue.AgentReply> onReply = reply => orderList.Add($"reply:{reply.RequestId}:{reply.Code}");

                Assert.That(queue.TryEnqueue("turn", "고르기 전", onReply, out string plainId, out string error), Is.True, error);
                queue.DefaultProvider = " claude ";
                queue.DefaultModel = "claude-x";
                Assert.That(queue.DefaultProvider, Is.EqualTo("claude"));
                Assert.That(queue.TryEnqueue("turn", "고른 뒤", onReply, out string chosenId, out error), Is.True, error);
                Assert.That(queue.TryEnqueue(
                    new GameRuntimeAgentQueue.AgentRequest { Kind = "turn", Content = "직접 적음", Options = "{\"conversation\":\"notes\"}" },
                    onReply, out string ownId, out error), Is.True, error);
                queue.DefaultModel = string.Empty;
                Assert.That(queue.TryEnqueue("turn", "모델 비움", onReply, out string providerOnlyId, out error), Is.True, error);

                string json = null;
                yield return PostRpc(descriptor, Rpc(GameRuntimeAgentQueue.PendingCommand), value => json = value);
                AgentPendingResponse pending = JsonUtility.FromJson<AgentPendingResponse>(json);
                Assert.That(pending.ok, Is.True, json);
                Assert.That(pending.result.requests.Length, Is.EqualTo(4));
                Assert.That(pending.result.requests[0].options, Is.EqualTo(string.Empty));
                Assert.That(pending.result.requests[1].options, Is.EqualTo("{\"provider\":\"claude\",\"model\":\"claude-x\"}"));
                Assert.That(pending.result.requests[2].options, Is.EqualTo("{\"conversation\":\"notes\"}"));
                Assert.That(pending.result.requests[3].options, Is.EqualTo("{\"provider\":\"claude\"}"));

                // 일의 onReply가 먼저, 닫힘 알림이 뒤에 한 번씩
                yield return PostRpc(descriptor,
                    Rpc(GameRuntimeAgentQueue.SubmitCommand, $"\"requestId\":\"{plainId}\",\"result\":\"답\""),
                    value => json = value);
                yield return PostRpc(descriptor,
                    Rpc(GameRuntimeAgentQueue.FailCommand, $"\"requestId\":\"{chosenId}\",\"code\":\"options_invalid\",\"message\":\"x\""),
                    value => json = value);
                Assert.That(queue.Cancel(ownId), Is.True);
                queue.enabled = false;
                Assert.That(orderList, Is.EqualTo(new[]
                {
                    $"reply:{plainId}:OK",
                    $"closed:{plainId}:OK",
                    $"reply:{chosenId}:options_invalid",
                    $"closed:{chosenId}:options_invalid",
                    $"reply:{providerOnlyId}:{GameRuntimeAgentQueue.ClosedCode}",
                    $"closed:{providerOnlyId}:{GameRuntimeAgentQueue.ClosedCode}"
                }));
            }
            finally
            {
                UnityEngine.Object.Destroy(services);
            }

            yield return null;
        }

#if UNITY_EDITOR
        private const string AgentPanelPrefabPath =
            "Packages/com.llcrowe.game-runtime-mcp-host/Runtime/UI/GameRuntimeAgentPanel.prefab";

        // 프리팹을 꺼진 부모 아래에 놓아, 켜지기 전에 값을 바꿀 수 있게 함
        private static GameRuntimeAgentPanel NewAgentPanel(out GameObject holder)
        {
            var prefab = UnityEditor.AssetDatabase.LoadAssetAtPath<GameObject>(AgentPanelPrefabPath);
            Assert.That(prefab, Is.Not.Null, AgentPanelPrefabPath);
            holder = new GameObject("AgentPanelHolder");
            holder.SetActive(false);
            GameObject panelObject = UnityEngine.Object.Instantiate(prefab, holder.transform);
            return panelObject.GetComponent<GameRuntimeAgentPanel>();
        }

        private static VisualElement PanelRoot(GameRuntimeAgentPanel panel)
        {
            return panel.GetComponent<UIDocument>().rootVisualElement;
        }

        // 화면의 그 자리를 누르고 떼는 포인터 사건을 패널에 보냄. 단추의 메서드를 직접 부르지 않음
        private static void PressAt(IPanel panel, Vector2 panelPosition)
        {
            var systemEvent = new Event { type = EventType.MouseDown, mousePosition = panelPosition, button = 0, clickCount = 1 };
            using (var pointerEvent = PointerDownEvent.GetPooled(systemEvent))
            {
                panel.visualTree.SendEvent(pointerEvent);
            }
        }

        private static void ReleaseAt(IPanel panel, Vector2 panelPosition)
        {
            var systemEvent = new Event { type = EventType.MouseUp, mousePosition = panelPosition, button = 0, clickCount = 1 };
            using (var pointerEvent = PointerUpEvent.GetPooled(systemEvent))
            {
                panel.visualTree.SendEvent(pointerEvent);
            }
        }

        private static void Click(VisualElement element)
        {
            Vector2 center = element.worldBound.center;
            PressAt(element.panel, center);
            ReleaseAt(element.panel, center);
        }

        // 패널 좌표를 Input.mousePosition과 같은 화면 좌표(왼쪽 아래가 0,0)로 바꿈
        private static Vector2 PanelToScreen(IPanel panel, Vector2 panelPosition)
        {
            Vector2 panelSize = RuntimePanelUtils.ScreenToPanel(
                panel, new Vector2(Screen.width, Screen.height));
            return new Vector2(
                panelPosition.x / panelSize.x * Screen.width,
                Screen.height - panelPosition.y / panelSize.y * Screen.height);
        }

        private static bool IsShown(VisualElement element)
        {
            return element.resolvedStyle.display != DisplayStyle.None;
        }

        /// <summary>
        /// 패널에서 AI 프로그램과 모델을 고르면 옵션을 적지 않은 일에 붙는지, 설정 파일에 없는 것은 고를 수 없는지,
        /// 호스트의 상태와 마지막으로 닫힌 일을 보이는지, 보이는 자리의 포인터만 가져가는지, 고른 것을 다음에도 쓰는지 검증
        /// </summary>
        [UnityTest]
        public IEnumerator AgentPanelChoosesTheProviderAndShowsTheHost()
        {
            string folder = NewAgentHostFolder();
            string settingsPath = Path.Combine(folder, "agent settings.json");
            File.WriteAllText(
                settingsPath,
                "{\"providers\":{\"codex\":{\"model\":\"codex-model\"},\"claude\":{\"model\":\"claude-model\"}}," +
                "\"defaultProvider\":\"codex\",\"kinds\":{\"turn\":{}}}",
                new UTF8Encoding(false));
            string preferenceKey = $"GameRuntimeAgentPanelTest{Guid.NewGuid():N}";
            var services = new GameObject("AgentPanelServices");
            services.SetActive(false);
            GameObject holder = null;
            GameObject secondHolder = null;
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-panel-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19895;
                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                var host = services.AddComponent<GameRuntimeAgentHost>();
                host.StartOnEnable = false;
                host.HostExecutablePath = Path.Combine(folder, "missing-host.exe");
                host.SettingsFilePath = settingsPath;
                host.StateFolderPath = Path.Combine(folder, "state");
                services.SetActive(true);

                GameRuntimeAgentPanel panel = NewAgentPanel(out holder);
                panel.PreferenceKey = preferenceKey;
                holder.SetActive(true);
                var root = PanelRoot(panel);
                var chip = root.Q<Button>("agent-chip");
                var card = root.Q("agent-card");
                yield return WaitUntil(() => chip.worldBound.width > 1f, "패널 배치");
                Assert.That(panel.Host, Is.SameAs(host));

                // 접힌 채로 시작하고, 작은 단추 자리의 포인터만 가져감
                Assert.That(panel.IsExpanded, Is.False);
                Assert.That(IsShown(chip), Is.True);
                Assert.That(IsShown(card), Is.False);
                Vector2 chipScreen = PanelToScreen(root.panel, chip.worldBound.center);
                Vector2 emptyScreen = PanelToScreen(root.panel, new Vector2(40f, root.worldBound.height - 40f));
                Assert.That(panel.BlocksPointer(chipScreen), Is.True);
                Assert.That(panel.BlocksPointer(emptyScreen), Is.False);

                Click(chip);
                yield return WaitUntil(() => card.worldBound.width > 1f, "펼친 판 배치");
                Assert.That(panel.IsExpanded, Is.True);
                Assert.That(IsShown(chip), Is.False);
                Vector2 cardPanelPoint = new Vector2(card.worldBound.xMin + 8f, card.worldBound.yMax - 8f);
                Vector2 cardScreen = PanelToScreen(root.panel, cardPanelPoint);
                Assert.That(panel.BlocksPointer(cardScreen), Is.True);
                Assert.That(panel.BlocksPointer(emptyScreen), Is.False);

                // 판 위에서 누르기 시작하면 밖으로 나가 뗄 때까지 가져감
                PressAt(root.panel, cardPanelPoint);
                Assert.That(panel.BlocksPointer(emptyScreen), Is.True);
                ReleaseAt(root.panel, new Vector2(40f, root.worldBound.height - 40f));
                Assert.That(panel.BlocksPointer(emptyScreen), Is.False);

                // 처음에는 설정 파일을 따름. 설정 파일에 없는 것은 고를 수 없음
                var defaultButton = root.Q<Button>("agent-provider-default");
                var claudeButton = root.Q<Button>("agent-provider-claude");
                var grokButton = root.Q<Button>("agent-provider-grok");
                var modelField = root.Q<TextField>("agent-model");
                var modelNote = root.Q<Label>("agent-model-note");
                Assert.That(panel.SelectedProvider, Is.EqualTo(string.Empty));
                Assert.That(defaultButton.ClassListContains("agent-choice--selected"), Is.True);
                Assert.That(claudeButton.enabledSelf, Is.True);
                Assert.That(grokButton.enabledSelf, Is.False);
                Assert.That(root.Q<Button>("agent-provider-antigravity").enabledSelf, Is.False);
                Assert.That(modelField.enabledSelf, Is.False);
                StringAssert.Contains("Codex", root.Q<Label>("agent-provider-note").text);
                Click(grokButton);
                Assert.That(panel.SelectedProvider, Is.EqualTo(string.Empty));
                Assert.That(queue.DefaultProvider, Is.EqualTo(string.Empty));

                Click(claudeButton);
                Assert.That(panel.SelectedProvider, Is.EqualTo("claude"));
                Assert.That(queue.DefaultProvider, Is.EqualTo("claude"));
                Assert.That(queue.DefaultModel, Is.EqualTo(string.Empty));
                Assert.That(claudeButton.ClassListContains("agent-choice--selected"), Is.True);
                Assert.That(defaultButton.ClassListContains("agent-choice--selected"), Is.False);
                Assert.That(modelField.enabledSelf, Is.True);
                StringAssert.Contains("claude-model", modelNote.text);

                // 쓸 수 없는 모델 글은 적용하지 않고 까닭을 보임
                modelField.value = "claude model!";
                Assert.That(queue.DefaultModel, Is.EqualTo(string.Empty));
                Assert.That(modelNote.ClassListContains("agent-note--problem"), Is.True);
                StringAssert.StartsWith("Not applied", modelNote.text);
                modelField.value = " claude-big ";
                Assert.That(queue.DefaultModel, Is.EqualTo("claude-big"));
                Assert.That(modelNote.ClassListContains("agent-note--problem"), Is.False);
                StringAssert.Contains("claude-big", modelNote.text);

                var replyList = new List<GameRuntimeAgentQueue.AgentReply>();
                Assert.That(queue.TryEnqueue("turn", "첫 일", replyList.Add, out string firstId, out string error), Is.True, error);
                Assert.That(queue.TryEnqueue("turn", "둘째 일", replyList.Add, out string secondId, out error), Is.True, error);
                SessionDescriptor descriptor = JsonUtility.FromJson<SessionDescriptor>(
                    File.ReadAllText(bridge.SessionPath, Encoding.UTF8));
                string json = null;
                yield return PostRpc(descriptor, Rpc(GameRuntimeAgentQueue.PendingCommand), value => json = value);
                AgentPendingResponse pending = JsonUtility.FromJson<AgentPendingResponse>(json);
                Assert.That(pending.result.requests[0].options, Is.EqualTo("{\"provider\":\"claude\",\"model\":\"claude-big\"}"));

                // 마지막으로 닫힌 일: 실패는 코드와 까닭, 답은 누가 어떤 모델로 답했는지
                var lastGroup = root.Q("agent-last");
                var lastTitle = root.Q<Label>("agent-last-title");
                var lastDetail = root.Q<Label>("agent-last-detail");
                Assert.That(IsShown(lastGroup), Is.False);
                yield return PostRpc(descriptor,
                    Rpc(GameRuntimeAgentQueue.FailCommand, $"\"requestId\":\"{firstId}\",\"code\":\"model_rejected\",\"message\":\"unknown model\""),
                    value => json = value);
                yield return null;
                Assert.That(IsShown(lastGroup), Is.True);
                Assert.That(lastTitle.text, Is.EqualTo("Last request failed"));
                Assert.That(lastDetail.text, Is.EqualTo("model_rejected: unknown model"));
                yield return PostRpc(descriptor,
                    Rpc(GameRuntimeAgentQueue.SubmitCommand,
                        $"\"requestId\":\"{secondId}\",\"result\":\"답\"," +
                        "\"meta\":\"{\\\"provider\\\":\\\"claude\\\",\\\"model\\\":\\\"claude-big\\\",\\\"confirmedModel\\\":\\\"claude-big-1\\\"}\""),
                    value => json = value);
                Assert.That(lastTitle.text, Is.EqualTo("Last answer"));
                Assert.That(lastDetail.text, Is.EqualTo("Answered by Claude with claude-big-1."));

                // 호스트: 꺼짐 → 켜는 중(주 단추 못 누름) → exe가 없어 켜지 못함
                var stateLabel = root.Q<Label>("agent-state");
                var startButton = root.Q<Button>("agent-start");
                var stopButton = root.Q<Button>("agent-stop");
                Assert.That(stateLabel.text, Is.EqualTo("Off"));
                Assert.That(startButton.text, Is.EqualTo("Start"));
                Assert.That(startButton.enabledSelf, Is.True);
                Assert.That(stopButton.enabledSelf, Is.False);
                bridge.enabled = false;
                yield return null;
                var changeList = new List<string>();
                host.StateChanged += changed => changeList.Add($"{changed.State}:{changed.StateReason}");
                Click(startButton);
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Starting));
                Assert.That(stateLabel.text, Is.EqualTo("Starting"));
                Assert.That(startButton.enabledSelf, Is.False);
                Assert.That(stopButton.enabledSelf, Is.True);
                // 켜는 중에 거듭 눌러도 다시 켜지 않음
                Click(startButton);
                Assert.That(changeList, Is.EqualTo(new[] { "Starting:waiting_for_session" }));
                Click(stopButton);
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Off));
                Assert.That(stateLabel.text, Is.EqualTo("Off"));

                bridge.enabled = true;
                Click(startButton);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Ended,
                    "exe 없음 상태");
                Assert.That(stateLabel.text, Is.EqualTo("Not started"));
                Assert.That(stateLabel.ClassListContains("agent-status__state--problem"), Is.True);
                StringAssert.Contains("missing-host.exe", root.Q<Label>("agent-state-detail").text);
                Assert.That(startButton.text, Is.EqualTo("Start"));
                Assert.That(startButton.enabledSelf, Is.True);

                // 접으면 판 자리는 더 막지 않고, 작은 단추가 문제를 알림
                Click(root.Q<Button>("agent-collapse"));
                Assert.That(panel.IsExpanded, Is.False);
                yield return null;
                yield return null;
                Assert.That(panel.BlocksPointer(cardScreen), Is.False);
                Assert.That(chip.ClassListContains("agent-chip--problem"), Is.True);
                StringAssert.Contains("Not started", root.Q<Label>("agent-chip-label").text);
                panel.IsVisible = false;
                yield return null;
                Assert.That(panel.BlocksPointer(chipScreen), Is.False);

                // 다시 만든 패널이 고른 것을 이어 씀
                UnityEngine.Object.DestroyImmediate(holder);
                holder = null;
                queue.DefaultProvider = string.Empty;
                queue.DefaultModel = string.Empty;
                GameRuntimeAgentPanel secondPanel = NewAgentPanel(out secondHolder);
                secondPanel.PreferenceKey = preferenceKey;
                secondPanel.ExpandedOnStart = true;
                secondHolder.SetActive(true);
                yield return null;
                Assert.That(secondPanel.IsExpanded, Is.True);
                Assert.That(secondPanel.SelectedProvider, Is.EqualTo("claude"));
                Assert.That(queue.DefaultProvider, Is.EqualTo("claude"));
                Assert.That(queue.DefaultModel, Is.EqualTo("claude-big"));
                Assert.That(PanelRoot(secondPanel).Q<TextField>("agent-model").value, Is.EqualTo("claude-big"));
            }
            finally
            {
                if (holder != null)
                {
                    UnityEngine.Object.DestroyImmediate(holder);
                }

                if (secondHolder != null)
                {
                    UnityEngine.Object.DestroyImmediate(secondHolder);
                }

                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }

                PlayerPrefs.DeleteKey(preferenceKey + ".provider");
                foreach (string provider in new[] { "codex", "grok", "claude", "antigravity" })
                {
                    PlayerPrefs.DeleteKey(preferenceKey + ".model." + provider);
                }

                PlayerPrefs.Save();
                DeleteAgentHostFolder(folder);
            }

            yield return null;
            Assert.That(Directory.Exists(folder), Is.False, "테스트 폴더가 남음");
        }

        /// <summary>
        /// 패널의 단추로 진짜 호스트 exe를 켜고 끄는지, 켜진 동안 기다리는 일의 수를 보이는지 검증
        /// 환경 변수 GAME_RUNTIME_MCP_HOST_EXE에 exe 경로가 있을 때만 실행
        /// </summary>
        [UnityTest]
        public IEnumerator AgentPanelStartsAndStopsTheRealHost()
        {
            string hostPath = RequireProgram(HostExeVariable);
            string folder = NewAgentHostFolder();
            string settingsPath = Path.Combine(folder, "agent settings.json");
            // 모르는 종류의 일은 AI 프로그램을 켜지 않고 exe가 바로 닫음
            File.WriteAllText(
                settingsPath,
                "{\"providers\":{\"codex\":{\"command\":" +
                JsonText(Path.Combine(folder, "codex-never-started.cmd")) +
                ",\"model\":\"test-model\"}},\"kinds\":{\"turn\":{\"timeoutSeconds\":20}}}",
                new UTF8Encoding(false));
            var services = new GameObject("AgentPanelRealServices");
            services.SetActive(false);
            GameObject holder = null;
            try
            {
                var bridge = services.AddComponent<GameRuntimeMcpBridge>();
                bridge.SessionFileName = $"agent-panel-test-{Guid.NewGuid():N}.json";
                bridge.PreferredPort = 19885;
                var queue = services.AddComponent<GameRuntimeAgentQueue>();
                var host = services.AddComponent<GameRuntimeAgentHost>();
                host.StartOnEnable = false;
                host.HostExecutablePath = hostPath;
                host.SettingsFilePath = settingsPath;
                host.StateFolderPath = Path.Combine(folder, "state");
                services.SetActive(true);

                GameRuntimeAgentPanel panel = NewAgentPanel(out holder);
                panel.RememberSelection = false;
                panel.ExpandedOnStart = true;
                holder.SetActive(true);
                var root = PanelRoot(panel);
                var stateLabel = root.Q<Label>("agent-state");
                var startButton = root.Q<Button>("agent-start");
                var stopButton = root.Q<Button>("agent-stop");
                yield return WaitUntil(() => startButton.worldBound.width > 1f, "패널 배치");
                Assert.That(stateLabel.text, Is.EqualTo("Off"));

                Click(startButton);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "단추로 켜짐");
                int firstId = host.HostProcessId;
                Assert.That(IsProcessAlive(firstId), Is.True);
                Assert.That(stateLabel.text, Is.EqualTo("Ready"));
                Assert.That(startButton.text, Is.EqualTo("Restart"));
                Assert.That(stopButton.enabledSelf, Is.True);

                // 기다리는 일이 있는 동안에는 건수를 보이고, exe가 닫으면 실패를 보임
                var replyList = new List<GameRuntimeAgentQueue.AgentReply>();
                Assert.That(queue.TryEnqueue("no-such-kind", "닫힐 일", replyList.Add, out _, out string error), Is.True, error);
                yield return null;
                Assert.That(stateLabel.text, Is.EqualTo("Working (1)"));
                yield return WaitUntil(() => replyList.Count == 1, "exe가 닫은 일");
                yield return null;
                Assert.That(stateLabel.text, Is.EqualTo("Ready"));
                Assert.That(root.Q<Label>("agent-last-title").text, Is.EqualTo("Last request failed"));
                StringAssert.StartsWith("kind_unknown", root.Q<Label>("agent-last-detail").text);

                Click(startButton);
                Assert.That(IsProcessAlive(firstId), Is.False);
                yield return WaitUntil(
                    () => host.State == GameRuntimeAgentHost.HostState.Running,
                    "단추로 다시 켜짐");
                int secondId = host.HostProcessId;
                Assert.That(secondId, Is.Not.EqualTo(firstId));
                StringAssert.Contains(secondId.ToString(), root.Q<Label>("agent-state-detail").text);

                Click(stopButton);
                Assert.That(host.State, Is.EqualTo(GameRuntimeAgentHost.HostState.Off));
                Assert.That(IsProcessAlive(secondId), Is.False);
                Assert.That(stateLabel.text, Is.EqualTo("Off"));
                Assert.That(stopButton.enabledSelf, Is.False);
            }
            finally
            {
                if (holder != null)
                {
                    UnityEngine.Object.DestroyImmediate(holder);
                }

                // 띄운 exe가 폴더를 잡고 있으므로 구성 요소를 바로 없애 exe를 끝낸 뒤에 지운다.
                if (services != null)
                {
                    UnityEngine.Object.DestroyImmediate(services);
                }

                DeleteAgentHostFolder(folder);
            }

            yield return null;
            Assert.That(Directory.Exists(folder), Is.False, "테스트 폴더가 남음");
        }
#endif

        private static string RequireProgram(string variable)
        {
            if (Application.platform != RuntimePlatform.WindowsEditor &&
                Application.platform != RuntimePlatform.WindowsPlayer)
            {
                Assert.Ignore("호스트 exe는 Windows용이라 건너뜀");
            }

            string path = Environment.GetEnvironmentVariable(variable);
            if (string.IsNullOrEmpty(path) ||
                !File.Exists(path))
            {
                Assert.Ignore($"환경 변수 {variable}에 빌드한 프로그램 경로가 없어 건너뜀");
            }

            return Path.GetFullPath(path);
        }

        // 경로에 빈칸을 넣어 명령줄의 따옴표 처리도 함께 본다.
        private static string NewAgentHostFolder()
        {
            string folder = Path.Combine(Path.GetTempPath(), $"grmh unity {Guid.NewGuid():N}");
            Directory.CreateDirectory(folder);
            return folder;
        }

        // 띄운 프로그램이 끝난 직후에는 폴더가 잠깐 잡혀 있을 수 있어 되풀이한다.
        private static void DeleteAgentHostFolder(string folder)
        {
            for (int attempt = 0; attempt < 100 && Directory.Exists(folder); attempt++)
            {
                try
                {
                    Directory.Delete(folder, true);
                }
                catch (IOException)
                {
                    System.Threading.Thread.Sleep(50);
                }
                catch (UnauthorizedAccessException)
                {
                    System.Threading.Thread.Sleep(50);
                }
            }
        }

        private static string JsonText(string value)
        {
            return "\"" + value.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
        }

        private static bool IsProcessAlive(int processId)
        {
            try
            {
                using (var process = System.Diagnostics.Process.GetProcessById(processId))
                {
                    return !process.HasExited;
                }
            }
            catch (ArgumentException)
            {
                return false;
            }
            catch (InvalidOperationException)
            {
                return false;
            }
        }

        private static int CountProcesses(string programPath)
        {
            System.Diagnostics.Process[] processArray =
                System.Diagnostics.Process.GetProcessesByName(Path.GetFileNameWithoutExtension(programPath));
            int count = processArray.Length;
            for (int index = 0; index < processArray.Length; index++)
            {
                processArray[index].Dispose();
            }

            return count;
        }

        private static IEnumerator WaitUntil(
            Func<bool> ready,
            string what,
            float seconds = 30f)
        {
            float deadline = Time.realtimeSinceStartup + seconds;
            while (!ready())
            {
                Assert.That(
                    Time.realtimeSinceStartup,
                    Is.LessThan(deadline),
                    $"기다리다 시간이 다 됨: {what}");
                yield return null;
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

                // https 세션이면 호스트처럼 세션 파일의 지문으로 서버를 확인함
                if (!string.IsNullOrEmpty(descriptor.tlsCertificateSha256))
                {
                    request.certificateHandler =
                        new PinnedCertificate(descriptor.tlsCertificateSha256);
                }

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
