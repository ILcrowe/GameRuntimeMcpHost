using System;
using System.Collections.Generic;
using System.Text;
using UnityEngine;
using Result = lLCroweTool.GameRuntimeMcpHost.GameRuntimeMcpBridge.RuntimeCommandResult;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// 게임이 AI에게 맡길 일을 쌓아 두고, 밖에서 물어 가져가 답을 넣게 하는 선택적 명령 등록기
    /// 브리지와 같은 게임 오브젝트에 배치
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(GameRuntimeMcpBridge))]
    public sealed class GameRuntimeAgentQueue : MonoBehaviour
    {
        /// <summary>
        /// 답을 기다리는 일을 묻는 명령 이름입니다.
        /// </summary>
        public const string PendingCommand = "runtime.agent.pending";

        /// <summary>
        /// 맡은 일의 답을 넣는 명령 이름입니다.
        /// </summary>
        public const string SubmitCommand = "runtime.agent.submit";

        /// <summary>
        /// 맡은 일을 해내지 못했다고 알리는 명령 이름입니다.
        /// </summary>
        public const string FailCommand = "runtime.agent.fail";

        /// <summary>
        /// 맡은 일의 답을 쓰는 중인 글을 알리는 명령 이름입니다.
        /// </summary>
        public const string ProgressCommand = "runtime.agent.progress";

        /// <summary>
        /// 이 구성 요소가 꺼지면서 답 없이 닫힌 일에 붙는 코드입니다.
        /// </summary>
        public const string ClosedCode = "agent_queue_closed";

        /// <summary>
        /// 기한 안에 답이 오지 않아 대기 목록이 스스로 닫은 일에 붙는 코드입니다.
        /// </summary>
        public const string DeadlineCode = "deadline_exceeded";

        private const int MaxKindLength = 64;
        private const int MaxModelLength = 64;
        private const int MaxScopeLength = 260;
        private const int MaxOptionsLength = 200000;
        private const int MaxProgressLength = 200000;
        private const int MaxMetaLength = 20000;
        private const int DefaultPendingLimit = 8;
        private const int MaxPendingLimit = 64;

        /// <summary>
        /// 맡길 일 한 건에 실을 값입니다. Kind와 Content만 채워도 됩니다.
        /// </summary>
        public struct AgentRequest
        {
            /// <summary>
            /// 일의 종류를 가르는 짧은 이름입니다. 게임이 정합니다.
            /// </summary>
            public string Kind;

            /// <summary>
            /// AI가 읽을 내용입니다. 게임이 정한 문자열 그대로 전달됩니다.
            /// </summary>
            public string Content;

            /// <summary>
            /// 대화와 기록을 나눠 둘 저장 범위입니다. 비워 두면 나누지 않습니다.
            /// </summary>
            public string Scope;

            /// <summary>
            /// 답을 기다릴 시간(초)입니다. 지나면 DeadlineCode로 닫힙니다. 0이면 기한이 없습니다.
            /// </summary>
            public float TimeoutSeconds;

            /// <summary>
            /// 이 일에만 적용할 옵션을 적은 JSON 글입니다. 대기 목록은 내용을 읽지 않습니다.
            /// </summary>
            public string Options;

            /// <summary>
            /// 답을 쓰는 중인 글이 올 때마다 메인 스레드에서 불립니다. 글은 지금까지 쓴 전체입니다.
            /// </summary>
            public Action<string> OnProgress;
        }

        /// <summary>
        /// 맡긴 일 한 건이 닫힐 때 게임이 받는 결과입니다.
        /// </summary>
        public readonly struct AgentReply
        {
            /// <summary>
            /// 일을 맡길 때 받은 식별자입니다.
            /// </summary>
            public readonly string RequestId;

            /// <summary>
            /// 답이 들어왔으면 true, 실패 보고나 닫힘이면 false입니다.
            /// </summary>
            public readonly bool Success;

            /// <summary>
            /// 들어온 답입니다. 실패하면 빈 문자열입니다.
            /// </summary>
            public readonly string Result;

            /// <summary>
            /// 성공하면 "OK", 실패하면 밖에서 보낸 코드나 닫힘 코드입니다.
            /// </summary>
            public readonly string Code;

            /// <summary>
            /// 실패 설명입니다.
            /// </summary>
            public readonly string Message;

            /// <summary>
            /// 답에 덧붙여 온 JSON 글입니다. 없으면 빈 문자열입니다.
            /// </summary>
            public readonly string Meta;

            internal AgentReply(
                string requestId,
                bool success,
                string result,
                string code,
                string message,
                string meta = null)
            {
                RequestId = requestId;
                Success = success;
                Result = result ?? string.Empty;
                Code = code ?? string.Empty;
                Message = message ?? string.Empty;
                Meta = meta ?? string.Empty;
            }
        }

        private sealed class Entry
        {
            public string RequestId;
            public string Kind;
            public string Content;
            public string Scope;
            public string Options;
            public long DeadlineUnixMs;
            public double Deadline;
            public Action<AgentReply> OnReply;
            public Action<string> OnProgress;
        }

        [Serializable]
        private sealed class Envelope
        {
            public Payload payload = new Payload();
        }

        [Serializable]
        private sealed class Payload
        {
            public int limit = 0;
            public bool idsOnly = false;
            public string requestId = string.Empty;
            public string result = string.Empty;
            public string meta = string.Empty;
            public string code = string.Empty;
            public string message = string.Empty;
            public string text = string.Empty;
        }

        [Serializable]
        private sealed class PendingItem
        {
            public string requestId = string.Empty;
            public string kind = string.Empty;
            public string content = string.Empty;
            public string scope = string.Empty;
            public long deadlineUnixMs = 0;
            public string options = string.Empty;
        }

        [Serializable]
        private sealed class PendingReply
        {
            public PendingItem[] requests = Array.Empty<PendingItem>();
            public int remaining = 0;
        }

        [Serializable]
        private sealed class IdsReply
        {
            public string[] requestIds = Array.Empty<string>();
        }

        [Serializable]
        private sealed class AcceptedReply
        {
            public bool accepted = true;
            public int remaining = 0;
        }

        [SerializeField, Min(1)] private int maxPendingRequests = 64;
        [SerializeField, Min(1)] private int maxContentLength = 200000;
        [SerializeField, Min(1)] private int maxReplyContentLength = 400000;

        [Header("옵션을 적지 않은 일에 붙일 값")]
        [Tooltip("옵션을 적지 않은 일에 쓸 AI 프로그램 이름입니다(codex, grok, claude, antigravity). 비우면 설정 파일이 정한 대로 돕니다.")]
        [SerializeField] private string defaultProvider = "";
        [Tooltip("옵션을 적지 않은 일에 쓸 모델 이름입니다. 비우면 설정 파일이 정한 모델로 돕니다.")]
        [SerializeField] private string defaultModel = "";

        private readonly List<Entry> entryList = new List<Entry>();
        private GameRuntimeMcpBridge bridge;
        private double nearestDeadline = double.PositiveInfinity;

        /// <summary>
        /// 명령을 등록해 일을 받을 수 있는 구성 요소입니다. 없으면 null입니다.
        /// </summary>
        public static GameRuntimeAgentQueue Instance { get; private set; }

        /// <summary>
        /// 명령이 등록되어 일을 맡길 수 있는 상태인지 나타냅니다.
        /// </summary>
        public bool IsOpen => bridge != null;

        /// <summary>
        /// 답을 기다리는 일의 수입니다.
        /// </summary>
        public int PendingCount => entryList.Count;

        /// <summary>
        /// 동시에 기다릴 수 있는 일의 최대 수입니다.
        /// </summary>
        public int MaxPendingRequests
        {
            get => maxPendingRequests;
            set => maxPendingRequests = Mathf.Max(1, value);
        }

        /// <summary>
        /// 일 한 건의 내용이 가질 수 있는 최대 글자 수입니다.
        /// </summary>
        public int MaxContentLength
        {
            get => maxContentLength;
            set => maxContentLength = Mathf.Max(1, value);
        }

        /// <summary>
        /// 묻는 명령 한 번의 답에 담는 내용 글자 수의 상한입니다. 가장 오래된 한 건은 상한과 관계없이 담습니다.
        /// </summary>
        public int MaxReplyContentLength
        {
            get => maxReplyContentLength;
            set => maxReplyContentLength = Mathf.Max(1, value);
        }

        /// <summary>
        /// 옵션을 적지 않은 일에 쓸 AI 프로그램 이름입니다. 비우면 설정 파일이 정한 대로 돕니다.
        /// 바꾼 뒤에 쌓는 일부터 적용됩니다. 옵션을 직접 적은 일에는 손대지 않습니다.
        /// </summary>
        public string DefaultProvider
        {
            get => defaultProvider;
            set => defaultProvider = value?.Trim() ?? string.Empty;
        }

        /// <summary>
        /// 옵션을 적지 않은 일에 쓸 모델 이름입니다. 비우면 설정 파일이 정한 모델로 돕니다.
        /// 바꾼 뒤에 쌓는 일부터 적용됩니다. 옵션을 직접 적은 일에는 손대지 않습니다.
        /// </summary>
        public string DefaultModel
        {
            get => defaultModel;
            set => defaultModel = value?.Trim() ?? string.Empty;
        }

        /// <summary>
        /// 맡긴 일이 닫힐 때마다 메인 스레드에서 불립니다. 답, 실패 보고, 기한 지남, 닫힘이 모두 옵니다. Cancel로 거둔 일은 오지 않습니다.
        /// 그 일의 onReply가 먼저 불리고 이것이 뒤에 불립니다. 화면에 마지막 결과를 보이는 데 씁니다.
        /// </summary>
        public event Action<AgentReply> RequestClosed;

        /// <summary>
        /// AI 프로그램과 모델만 담은 옵션 글을 만듭니다. 둘 다 비었으면 빈 문자열입니다.
        /// 다른 옵션과 함께 보내려면 게임이 만든 JSON 객체에 "provider"와 "model"을 직접 넣습니다.
        /// </summary>
        public static string BuildOptions(string provider, string model)
        {
            provider = provider?.Trim() ?? string.Empty;
            model = model?.Trim() ?? string.Empty;

            if (provider.Length == 0 && model.Length == 0)
            {
                return string.Empty;
            }

            var builder = new StringBuilder("{");
            if (provider.Length > 0)
            {
                builder.Append("\"provider\":");
                AppendJsonText(builder, provider);
            }

            if (model.Length > 0)
            {
                if (provider.Length > 0)
                {
                    builder.Append(',');
                }

                builder.Append("\"model\":");
                AppendJsonText(builder, model);
            }

            return builder.Append('}').ToString();
        }

        /// <summary>
        /// 모델 이름으로 쓸 수 있는 글인지 봅니다. 영문·숫자·'.'·'_'·'-'·':'만으로 된 1~64자입니다. exe가 받는 규칙과 같습니다.
        /// </summary>
        public static bool IsModelText(string text)
        {
            if (string.IsNullOrEmpty(text) || text.Length > MaxModelLength)
            {
                return false;
            }

            for (int index = 0; index < text.Length; index++)
            {
                char character = text[index];
                bool allowed =
                    (character >= 'a' && character <= 'z') ||
                    (character >= 'A' && character <= 'Z') ||
                    (character >= '0' && character <= '9') ||
                    character == '.' || character == '_' || character == '-' || character == ':';
                if (!allowed)
                {
                    return false;
                }
            }

            return true;
        }

        private void OnEnable()
        {
            bridge = GetComponent<GameRuntimeMcpBridge>();
            if (bridge != GameRuntimeMcpBridge.Instance)
            {
                bridge = null;
                return;
            }

            if (!bridge.RegisterAll(this, out string error,
                    GameRuntimeMcpBridge.Bind(PendingCommand, ReadPending),
                    GameRuntimeMcpBridge.Bind(SubmitCommand, Submit),
                    GameRuntimeMcpBridge.Bind(FailCommand, ReportFailure),
                    GameRuntimeMcpBridge.Bind(ProgressCommand, ReportProgress)))
            {
                bridge = null;
                Debug.LogWarning($"[GameRuntimeAgentQueue] {error}", this);
                return;
            }

            Instance = this;
        }

        private void OnDisable()
        {
            if (bridge != null)
            {
                bridge.UnregisterAll(this);
                bridge = null;
            }

            if (Instance == this)
            {
                Instance = null;
            }

            CloseAll();
        }

        private void Update()
        {
            double now = Time.realtimeSinceStartupAsDouble;
            if (now >= nearestDeadline)
            {
                CloseExpired(now);
            }
        }

        /// <summary>
        /// AI에게 맡길 일 한 건을 쌓습니다. Unity 메인 스레드에서 부릅니다.
        /// 맡긴 일은 답, 실패 보고, 닫힘 가운데 하나로 한 번만 onReply에 돌아옵니다. Cancel로 거둔 일은 돌아오지 않습니다.
        /// </summary>
        /// <param name="kind">일의 종류를 가르는 짧은 이름입니다. 게임이 정합니다.</param>
        /// <param name="content">AI가 읽을 내용입니다. 평문이든 JSON 글이든 게임이 정한 문자열 그대로 전달됩니다.</param>
        /// <param name="onReply">일이 닫힐 때 메인 스레드에서 불립니다.</param>
        /// <param name="requestId">쌓인 일의 식별자입니다.</param>
        /// <param name="error">쌓지 못한 까닭입니다.</param>
        public bool TryEnqueue(
            string kind,
            string content,
            Action<AgentReply> onReply,
            out string requestId,
            out string error)
        {
            return TryEnqueue(
                new AgentRequest { Kind = kind, Content = content },
                onReply,
                out requestId,
                out error);
        }

        /// <summary>
        /// 저장 범위, 기한, 옵션, 쓰는 중인 글 받기를 함께 정해 일 한 건을 쌓습니다. Unity 메인 스레드에서 부릅니다.
        /// 맡긴 일은 답, 실패 보고, 기한 지남, 닫힘 가운데 하나로 한 번만 onReply에 돌아옵니다. Cancel로 거둔 일은 돌아오지 않습니다.
        /// </summary>
        /// <param name="request">맡길 일입니다. Kind와 Content는 꼭 채웁니다.</param>
        /// <param name="onReply">일이 닫힐 때 메인 스레드에서 불립니다.</param>
        /// <param name="requestId">쌓인 일의 식별자입니다.</param>
        /// <param name="error">쌓지 못한 까닭입니다.</param>
        public bool TryEnqueue(
            AgentRequest request,
            Action<AgentReply> onReply,
            out string requestId,
            out string error)
        {
            requestId = string.Empty;
            error = string.Empty;
            string kind = request.Kind;
            string content = request.Content;
            string scope = request.Scope ?? string.Empty;
            string options = request.Options ?? string.Empty;
            if (options.Length == 0)
            {
                // 게임이 옵션을 적지 않은 일에만 고른 AI 프로그램과 모델을 붙임
                options = BuildOptions(defaultProvider, defaultModel);
            }

            float timeoutSeconds = request.TimeoutSeconds;
            string normalizedKind = kind?.Trim() ?? string.Empty;

            if (!IsOpen)
            {
                error = "맡길 일 명령이 등록되지 않았습니다. 브리지와 이 구성 요소가 켜져 있는지 확인하세요.";
                return false;
            }

            if (normalizedKind.Length == 0 || normalizedKind.Length > MaxKindLength)
            {
                error = $"kind는 1~{MaxKindLength}자여야 합니다.";
                return false;
            }

            if (string.IsNullOrEmpty(content) || content.Length > maxContentLength)
            {
                error = $"content는 1~{maxContentLength}자여야 합니다.";
                return false;
            }

            if (scope.Length > MaxScopeLength)
            {
                error = $"scope는 {MaxScopeLength}자 이하여야 합니다.";
                return false;
            }

            if (options.Length > MaxOptionsLength)
            {
                error = $"options는 {MaxOptionsLength}자 이하여야 합니다.";
                return false;
            }

            if (float.IsNaN(timeoutSeconds) || float.IsInfinity(timeoutSeconds) || timeoutSeconds < 0f)
            {
                error = "timeoutSeconds는 0 이상의 수여야 합니다. 0은 기한 없음입니다.";
                return false;
            }

            if (onReply == null)
            {
                error = "답을 받을 onReply가 필요합니다.";
                return false;
            }

            if (entryList.Count >= maxPendingRequests)
            {
                error = $"답을 기다리는 일이 {maxPendingRequests}건으로 가득 찼습니다.";
                return false;
            }

            double deadline = 0d;
            long deadlineUnixMs = 0L;

            if (timeoutSeconds > 0f)
            {
                deadline = Time.realtimeSinceStartupAsDouble + timeoutSeconds;
                deadlineUnixMs =
                    DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() +
                    (long)Math.Ceiling(timeoutSeconds * 1000d);
                nearestDeadline = Math.Min(nearestDeadline, deadline);
            }

            requestId = Guid.NewGuid().ToString("N");
            entryList.Add(new Entry
            {
                RequestId = requestId,
                Kind = normalizedKind,
                Content = content,
                Scope = scope,
                Options = options,
                DeadlineUnixMs = deadlineUnixMs,
                Deadline = deadline,
                OnReply = onReply,
                OnProgress = request.OnProgress
            });
            return true;
        }

        /// <summary>
        /// 맡긴 일을 답 없이 거둡니다. 거둔 뒤에 들어온 답은 request_not_found로 거절됩니다.
        /// </summary>
        public bool Cancel(string requestId)
        {
            int index = FindIndex(requestId);
            if (index < 0)
            {
                return false;
            }

            entryList.RemoveAt(index);
            return true;
        }

        private Result ReadPending(string requestJson)
        {
            Payload payload = ReadPayload(requestJson);
            if (payload == null)
            {
                return Result.Fail("invalid_request", "요청을 읽지 못했습니다.");
            }

            if (payload.idsOnly)
            {
                // 아직 열려 있는 일인지만 가볍게 확인하는 길
                var idList = new string[entryList.Count];
                for (int index = 0; index < idList.Length; index++)
                {
                    idList[index] = entryList[index].RequestId;
                }

                return Result.Ok(new IdsReply { requestIds = idList });
            }

            int limit = payload.limit > 0
                ? Mathf.Min(payload.limit, MaxPendingLimit)
                : DefaultPendingLimit;
            var itemList = new List<PendingItem>();
            int contentLength = 0;

            // 오래된 일부터, 답이 지나치게 커지지 않는 만큼만
            for (int index = 0; index < entryList.Count && itemList.Count < limit; index++)
            {
                Entry entry = entryList[index];
                int entryLength = entry.Content.Length + entry.Options.Length;
                if (itemList.Count > 0 &&
                    contentLength + entryLength > maxReplyContentLength)
                {
                    break;
                }

                contentLength += entryLength;
                itemList.Add(new PendingItem
                {
                    requestId = entry.RequestId,
                    kind = entry.Kind,
                    content = entry.Content,
                    scope = entry.Scope,
                    deadlineUnixMs = entry.DeadlineUnixMs,
                    options = entry.Options
                });
            }

            return Result.Ok(new PendingReply
            {
                requests = itemList.ToArray(),
                remaining = entryList.Count - itemList.Count
            });
        }

        private Result Submit(string requestJson)
        {
            Payload payload = ReadPayload(requestJson);
            if (payload == null || string.IsNullOrEmpty(payload.requestId))
            {
                return Result.Fail("invalid_request", "requestId가 필요합니다.");
            }

            if (string.IsNullOrEmpty(payload.result))
            {
                return Result.Fail("invalid_request", "result는 비어 있지 않은 문자열이어야 합니다.");
            }

            string meta = payload.meta ?? string.Empty;
            if (meta.Length > MaxMetaLength)
            {
                return Result.Fail("invalid_request", $"meta는 {MaxMetaLength}자 이하여야 합니다.");
            }

            return Close(new AgentReply(
                payload.requestId, true, payload.result, "OK", string.Empty, meta));
        }

        private Result ReportProgress(string requestJson)
        {
            Payload payload = ReadPayload(requestJson);
            if (payload == null || string.IsNullOrEmpty(payload.requestId))
            {
                return Result.Fail("invalid_request", "requestId가 필요합니다.");
            }

            string text = payload.text ?? string.Empty;
            if (text.Length > MaxProgressLength)
            {
                return Result.Fail("invalid_request", $"text는 {MaxProgressLength}자 이하여야 합니다.");
            }

            int index = FindIndex(payload.requestId);
            if (index < 0)
            {
                return Result.Fail(
                    "request_not_found",
                    "기다리는 일이 아닙니다. 이미 닫혔거나 게임이 거둔 일입니다.");
            }

            Action<string> onProgress = entryList[index].OnProgress;
            if (onProgress != null)
            {
                try
                {
                    onProgress(text);
                }
                catch (Exception exception)
                {
                    Debug.LogException(exception, this);
                    return Result.Fail(
                        "progress_handler_failed",
                        $"게임이 쓰는 중인 글을 처리하다 예외가 났습니다. {exception.GetType().Name}");
                }
            }

            return Result.Ok(new AcceptedReply
            {
                accepted = true,
                remaining = entryList.Count
            });
        }

        private Result ReportFailure(string requestJson)
        {
            Payload payload = ReadPayload(requestJson);
            if (payload == null || string.IsNullOrEmpty(payload.requestId))
            {
                return Result.Fail("invalid_request", "requestId가 필요합니다.");
            }

            if (string.IsNullOrWhiteSpace(payload.code))
            {
                return Result.Fail("invalid_request", "code가 필요합니다.");
            }

            return Close(new AgentReply(
                payload.requestId, false, string.Empty, payload.code.Trim(), payload.message));
        }

        private Result Close(AgentReply reply)
        {
            int index = FindIndex(reply.RequestId);
            if (index < 0)
            {
                return Result.Fail(
                    "request_not_found",
                    "기다리는 일이 아닙니다. 이미 닫혔거나 게임이 거둔 일입니다.");
            }

            Entry entry = entryList[index];
            entryList.RemoveAt(index);

            try
            {
                entry.OnReply(reply);
            }
            catch (Exception exception)
            {
                Debug.LogException(exception, this);
                NotifyClosed(reply);
                return Result.Fail(
                    "reply_handler_failed",
                    $"게임이 결과를 처리하다 예외가 났습니다. {exception.GetType().Name}");
            }

            NotifyClosed(reply);
            return Result.Ok(new AcceptedReply
            {
                accepted = true,
                remaining = entryList.Count
            });
        }

        private void CloseExpired(double now)
        {
            nearestDeadline = double.PositiveInfinity;
            List<Entry> expiredList = null;

            for (int index = 0; index < entryList.Count; index++)
            {
                Entry entry = entryList[index];
                if (entry.Deadline <= 0d)
                {
                    continue;
                }

                if (entry.Deadline > now)
                {
                    nearestDeadline = Math.Min(nearestDeadline, entry.Deadline);
                    continue;
                }

                if (expiredList == null)
                {
                    expiredList = new List<Entry>();
                }

                expiredList.Add(entry);
                entryList.RemoveAt(index);
                index--;
            }

            if (expiredList == null)
            {
                return;
            }

            // 바깥 프로그램이 죽어 있어도 맡긴 쪽이 결과를 받도록 대기 목록이 닫음
            for (int index = 0; index < expiredList.Count; index++)
            {
                Entry entry = expiredList[index];
                var reply = new AgentReply(
                    entry.RequestId,
                    false,
                    string.Empty,
                    DeadlineCode,
                    "기한 안에 답이 오지 않았습니다.");

                try
                {
                    entry.OnReply(reply);
                }
                catch (Exception exception)
                {
                    Debug.LogException(exception, this);
                }

                NotifyClosed(reply);
            }
        }

        private void CloseAll()
        {
            nearestDeadline = double.PositiveInfinity;

            if (entryList.Count == 0)
            {
                return;
            }

            Entry[] closedList = entryList.ToArray();
            entryList.Clear();

            for (int index = 0; index < closedList.Length; index++)
            {
                Entry entry = closedList[index];
                var reply = new AgentReply(
                    entry.RequestId,
                    false,
                    string.Empty,
                    ClosedCode,
                    "답을 받기 전에 맡길 일 구성 요소가 꺼졌습니다.");

                try
                {
                    entry.OnReply(reply);
                }
                catch (Exception exception)
                {
                    Debug.LogException(exception, this);
                }

                NotifyClosed(reply);
            }
        }

        private void NotifyClosed(AgentReply reply)
        {
            Action<AgentReply> handler = RequestClosed;
            if (handler == null)
            {
                return;
            }

            try
            {
                handler(reply);
            }
            catch (Exception exception)
            {
                Debug.LogException(exception, this);
            }
        }

        private static void AppendJsonText(StringBuilder builder, string text)
        {
            builder.Append('"');
            for (int index = 0; index < text.Length; index++)
            {
                char character = text[index];
                if (character == '"' || character == '\\')
                {
                    builder.Append('\\').Append(character);
                }
                else if (character < ' ')
                {
                    builder.Append("\\u").Append(((int)character).ToString("x4"));
                }
                else
                {
                    builder.Append(character);
                }
            }

            builder.Append('"');
        }

        private int FindIndex(string requestId)
        {
            if (string.IsNullOrEmpty(requestId))
            {
                return -1;
            }

            for (int index = 0; index < entryList.Count; index++)
            {
                if (string.Equals(
                        entryList[index].RequestId,
                        requestId,
                        StringComparison.Ordinal))
                {
                    return index;
                }
            }

            return -1;
        }

        private static Payload ReadPayload(string requestJson)
        {
            try
            {
                Envelope envelope = JsonUtility.FromJson<Envelope>(requestJson);
                return envelope?.payload ?? new Payload();
            }
            catch (ArgumentException)
            {
                return null;
            }
        }
    }
}
