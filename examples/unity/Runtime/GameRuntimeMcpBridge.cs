using System;
using System.Collections;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using UnityEngine;
using UnityEngine.Profiling;
using UnityEngine.SceneManagement;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// GameRuntimeMcpHost와 실행 중인 Unity Player를 연결하는 로컬 RPC 브리지입니다.
    /// 세션·인증·메인 스레드 디스패치·명령 등록·범용 진단을 한 컴포넌트에서 관리합니다.
    /// </summary>
    [DefaultExecutionOrder(-1000)]
    [DisallowMultipleComponent]
    public sealed partial class GameRuntimeMcpBridge : MonoBehaviour
    {
        /// <summary>
        /// 등록된 런타임 명령을 Unity 메인 스레드에서 실행하는 대리자입니다.
        /// </summary>
        public delegate RuntimeCommandResult RuntimeCommandHandler(string requestJson);

        /// <summary>
        /// 답을 나중에 보내는 런타임 명령의 대리자입니다. Unity 메인 스레드에서 불립니다.
        /// 받은 <see cref="RuntimeReply"/>로 같은 프레임이나 이후 프레임에 답을 한 번 보냅니다.
        /// </summary>
        public delegate void RuntimeDeferredCommandHandler(
            string requestJson,
            RuntimeReply reply);

        /// <summary>
        /// 나중에 답하는 명령이 답을 보내는 창구입니다. 요청 한 건에 하나씩 만들어집니다.
        /// </summary>
        public sealed class RuntimeReply
        {
            private readonly GameRuntimeMcpBridge bridge;
            internal bool Open = true;

            internal RuntimeReply(GameRuntimeMcpBridge bridge)
            {
                this.bridge = bridge;
            }

            /// <summary>
            /// 아직 답을 보낼 수 있는지 여부입니다. 답을 보냈거나 기한이 지났거나 브리지가 멈추면 false입니다.
            /// </summary>
            public bool IsOpen => Open;

            /// <summary>
            /// 답을 보냅니다. Unity 메인 스레드에서 한 번만 보낼 수 있고, 보냈으면 true를 돌려줍니다.
            /// </summary>
            public bool Send(RuntimeCommandResult result)
            {
                return bridge.CompleteDeferred(this, result);
            }
        }

        /// <summary>
        /// 런타임 명령의 성공 데이터 또는 실패 정보를 보관합니다.
        /// </summary>
        public sealed class RuntimeCommandResult
        {
            /// <summary>
            /// 명령 성공 여부입니다.
            /// </summary>
            public bool Success;

            /// <summary>
            /// 성공·실패를 식별하는 짧은 코드입니다.
            /// </summary>
            public string Code;

            /// <summary>
            /// 호출자가 확인할 수 있는 설명입니다.
            /// </summary>
            public string Message;

            internal string DataJson;

            /// <summary>
            /// 데이터가 없는 성공 결과를 만듭니다.
            /// </summary>
            public static RuntimeCommandResult Ok()
            {
                return Ok(null);
            }

            /// <summary>
            /// 지정한 데이터를 포함하는 성공 결과를 만듭니다.
            /// </summary>
            public static RuntimeCommandResult Ok(object data)
            {
                return new RuntimeCommandResult
                {
                    Success = true,
                    Code = "OK",
                    Message = string.Empty,
                    DataJson = SerializeJsonValue(data)
                };
            }

            /// <summary>
            /// 이미 JSON으로 직렬화한 데이터를 그대로 담는 성공 결과를 만듭니다.
            /// </summary>
            public static RuntimeCommandResult OkJson(string dataJson)
            {
                return new RuntimeCommandResult
                {
                    Success = true,
                    Code = "OK",
                    Message = string.Empty,
                    DataJson = string.IsNullOrWhiteSpace(dataJson)
                        ? "null"
                        : dataJson
                };
            }

            /// <summary>
            /// 지정한 코드와 설명을 포함하는 실패 결과를 만듭니다.
            /// </summary>
            public static RuntimeCommandResult Fail(string code, string message)
            {
                return new RuntimeCommandResult
                {
                    Success = false,
                    Code = string.IsNullOrWhiteSpace(code)
                        ? "COMMAND_FAILED"
                        : code,
                    Message = message ?? string.Empty,
                    DataJson = "null"
                };
            }
        }

        /// <summary>
        /// 명령 이름과 실행 대리자를 한 쌍으로 묶습니다.
        /// </summary>
        public readonly struct CommandBinding
        {
            /// <summary>
            /// Unity 런타임 내부 RPC 명령 이름입니다.
            /// </summary>
            public readonly string Command;

            /// <summary>
            /// 명령 실행 대리자입니다.
            /// </summary>
            public readonly RuntimeCommandHandler Handler;

            /// <summary>
            /// 답을 나중에 보내는 명령의 실행 대리자입니다. Handler와 둘 중 하나만 있습니다.
            /// </summary>
            public readonly RuntimeDeferredCommandHandler DeferredHandler;

            /// <summary>
            /// 명령 바인딩을 만듭니다.
            /// </summary>
            public CommandBinding(string command, RuntimeCommandHandler handler)
            {
                Command = command;
                Handler = handler;
                DeferredHandler = null;
            }

            /// <summary>
            /// 답을 나중에 보내는 명령 바인딩을 만듭니다.
            /// </summary>
            public CommandBinding(
                string command,
                RuntimeDeferredCommandHandler deferredHandler)
            {
                Command = command;
                Handler = null;
                DeferredHandler = deferredHandler;
            }

            internal CommandBinding(
                string command,
                RuntimeCommandHandler handler,
                RuntimeDeferredCommandHandler deferredHandler)
            {
                Command = command;
                Handler = handler;
                DeferredHandler = deferredHandler;
            }
        }

        /// <summary>
        /// 요청 한 건이 지나가는 시점을 받아 보는 관측자입니다.
        /// 호출 시간 재기 같은 게임 쪽 계측에 씁니다. 관측자가 던진 예외는 요청 처리에 영향을 주지 않습니다.
        /// </summary>
        public interface IRequestObserver
        {
            /// <summary>
            /// 요청을 받은 직후 듣는 스레드에서 불립니다. 0이 아닌 값을 돌려주면 이후 시점에 그 값이 전달됩니다.
            /// https로 들을 때(UseHttps)는 request가 null입니다.
            /// </summary>
            long OnAccepted(HttpListenerRequest request);

            /// <summary>
            /// 본문을 읽어 메인 스레드 대기 줄에 넣기 직전 작업 스레드에서 불립니다.
            /// </summary>
            void OnEnqueued(long ticket, string requestJson);

            /// <summary>
            /// 메인 스레드가 요청을 꺼내 실행하기 직전에 불립니다.
            /// </summary>
            void OnDispatchStarted(long ticket);

            /// <summary>
            /// 메인 스레드 실행이 끝난 직후에 불립니다.
            /// </summary>
            void OnDispatchCompleted(long ticket);

            /// <summary>
            /// HTTP 응답을 쓴 직후 작업 스레드에서 불립니다.
            /// </summary>
            void OnResponseWritten(long ticket);
        }

        /// <summary>
        /// 연결된 Player의 현재 상태입니다.
        /// </summary>
        [Serializable]
        public sealed class RuntimeStatusResult
        {
            public string product;
            public string unityVersion;
            public int processId;
            public int frameCount;
            public string sceneName;
            public bool isPaused;
            public bool developmentBuild;
        }

        /// <summary>
        /// 현재 실행 중인 빌드를 식별하는 정보입니다.
        /// </summary>
        [Serializable]
        public sealed class BuildInfoResult
        {
            public string product;
            public string version;
            public string unityVersion;
            public string buildId;
            public bool developmentBuild;
            public string platform;
            public string scriptingBackend;
            public string sourceRevision;
            public int processId;
        }

        /// <summary>
        /// 런타임 로그 한 건입니다.
        /// </summary>
        [Serializable]
        public sealed class LogEntryResult
        {
            public long sequence;
            public string timestampUtc;
            public string level;
            public string message;
            public string stackTrace;
        }

        /// <summary>
        /// 제한된 증분 로그 조회 결과입니다.
        /// </summary>
        [Serializable]
        public sealed class LogReadResult
        {
            public LogEntryResult[] entries;
            public long oldestSequence;
            public long newestSequence;
            public long nextSequence;
            public bool truncated;
            public bool hasMore;
            public bool cursorReset;
        }

        /// <summary>
        /// 현재 프레임과 메모리의 단일 성능 스냅샷입니다.
        /// </summary>
        [Serializable]
        public sealed class MetricsSnapshotResult
        {
            public int frameCount;
            public float unscaledDeltaTimeMs;
            public float smoothDeltaTimeMs;
            public float approximateFps;
            public long managedMemoryBytes;
            public long totalAllocatedMemoryBytes;
            public long totalReservedMemoryBytes;
            public long monoHeapBytes;
            public long monoUsedBytes;
            public int systemMemoryMb;
            public int graphicsMemoryMb;
        }

        /// <summary>
        /// 화면 캡처 결과입니다. 그림은 파일로 저장하지 않고 base64 PNG로 답에 싣습니다.
        /// </summary>
        [Serializable]
        public sealed class ScreenshotResult
        {
            public string mimeType;
            public string base64;
            public int width;
            public int height;
            public int frameCount;
        }

        [Serializable]
        private class SessionDescriptor
        {
            public int protocolVersion = ProtocolVersion;
            public string endpoint;
            public string token;
            public string tokenHeader = TokenHeader;
            public string rpcPath = DefaultRpcPath;
            public string product;
            public int processId;
        }

        // https로 들을 때의 세션 기술자. 호스트는 이 지문과 같은 인증서를 내는 서버에만 토큰을 보낸다.
        [Serializable]
        private sealed class SecureSessionDescriptor : SessionDescriptor
        {
            public string tlsCertificateSha256;
        }

        [Serializable]
        private sealed class RequestHeader
        {
            public int protocol;
            public string command;
        }

        [Serializable]
        private sealed class DiagnosticsRequest
        {
            public DiagnosticsPayload payload;
        }

        [Serializable]
        private sealed class DiagnosticsPayload
        {
            public long sinceSequence;
            public string level;
            public string contains;
            public int limit;
            public bool includeStackTrace;
        }

        private sealed class RegisteredCommand
        {
            public UnityEngine.Object Owner;
            public RuntimeCommandHandler Handler;
            public RuntimeDeferredCommandHandler DeferredHandler;
        }

        // 답을 나중에 보내기로 한 요청 한 건.
        private sealed class DeferredEntry
        {
            public RuntimeReply Reply;
            public PendingRequest Pending;
            public string Command;
            public float Deadline;
        }

        private sealed class LogRecord
        {
            public long Sequence;
            public string TimestampUtc;
            public string Level;
            public string Message;
            public string StackTrace;
        }

        // StartBridge 한 번이 만든 Listener와 그 요청들. 늦게 도는 작업 스레드가 다음 세션을 건드리지 못하게 묶는다.
        private sealed class ListenerRun
        {
            public Doorway Doorway;
            public string Token;
            public string TokenHeaderName;
            public int Capacity;
            public SemaphoreSlim Admission;
            public CancellationTokenSource StopSource;
            public ManualResetEventSlim WorkersIdle;
            public readonly object Gate = new object();
            public readonly HashSet<HttpWork> WorkSet = new HashSet<HttpWork>();
            public volatile bool Stopping;
        }

        // 동시에 받는 요청 한 건. 아래 bool 칸은 Run.Gate 안에서만 바꾼다.
        private sealed class HttpWork
        {
            public ListenerRun Run;
            public Exchange Exchange;
            public long Ticket;
            public bool Started;
            public bool HttpFinished;
            public bool DispatchFinished = true;
            public bool SlotReturned;
        }

        private sealed class PendingRequest
        {
            public string RequestJson;
            public ListenerRun Run;
            public HttpWork Work;
            public long Ticket;

            public readonly TaskCompletionSource<HttpReply> Completion =
                new TaskCompletionSource<HttpReply>(
                    TaskCreationOptions.RunContinuationsAsynchronously);

            // 0: 대기, 1: 실행 중, 2: 시작 전 취소, 3: 완료
            private int state;

            public bool TryBegin()
            {
                return Interlocked.CompareExchange(ref state, 1, 0) == 0;
            }

            public bool TryAbandon()
            {
                return Interlocked.CompareExchange(ref state, 2, 0) == 0;
            }

            public void Complete(HttpReply reply)
            {
                Completion.TrySetResult(reply);
                Volatile.Write(ref state, 3);
            }
        }

        private readonly struct HttpReply
        {
            public readonly int StatusCode;
            public readonly string Body;

            public HttpReply(int statusCode, string body)
            {
                StatusCode = statusCode;
                Body = body;
            }

            // 답을 나중에 보내기로 한 요청의 표시. HTTP 답으로 나가지 않는다.
            public static readonly HttpReply Deferred = new HttpReply(0, null);

            public bool IsDeferred => StatusCode == 0;
        }

        private const int ProtocolVersion = 1;
        private const int DefaultPort = 18765;

        // https로 들을 때, 받았지만 아직 처리에 들어가지 않은 연결을 이만큼까지 둔다.
        private const int MinimumPendingConnections = 8;
        private const int MaximumLogCapacity = 4096;
        private const int MaximumLogReadCount = 200;
        private const int DefaultLogReadCount = 50;

        /// <summary>
        /// 화면 캡처 PNG의 기본 크기 상한입니다. 호스트가 그림 하나로 받는 크기(base64 4 MiB)와 같습니다.
        /// </summary>
        public const int DefaultScreenshotBytes = 3 * 1024 * 1024;

        private const string DefaultSessionFileName = "game-runtime-mcp-session.json";
        private const string DefaultRpcPath = "/rpc";
        private const string TokenHeader = "X-Game-Runtime-Token";

        private const string RuntimeStatusCommand = "runtime.status";
        private const string RuntimeBuildInfoCommand = "runtime.build_info";
        private const string RuntimeLogsReadCommand = "runtime.logs.read";
        private const string RuntimeMetricsSnapshotCommand = "runtime.metrics.snapshot";
        private const string RuntimeCaptureScreenshotCommand = "runtime.capture_screenshot";

        /// <summary>
        /// 현재 활성화된 런타임 브리지입니다.
        /// </summary>
        public static GameRuntimeMcpBridge Instance { get; private set; }

        [Header("런타임 MCP")]
        [SerializeField] private bool runtimeMcpEnabled = true;
        [SerializeField] private bool persistAcrossScenes = true;
        [SerializeField] private string sessionProductName = "UnityGameRuntime";
        [SerializeField] private string sessionFileName = DefaultSessionFileName;
        [SerializeField, Min(1)] private int preferredPort = DefaultPort;
        [SerializeField, Min(1)] private int portSearchCount = 10;
        [SerializeField] private string rpcPath = DefaultRpcPath;
        [SerializeField] private string tokenHeaderName = TokenHeader;
        [SerializeField] private bool useHttps;

        [Header("요청 제한")]
        [SerializeField, Min(1024)] private int maxRequestBytes = 65536;
        [SerializeField, Min(1)] private int requestTimeoutSeconds = 10;
        [SerializeField, Min(1)] private int maxRequestsPerFrame = 8;
        [SerializeField, Min(1)] private int maxConcurrentRequests = 1;
        [SerializeField] private bool processRequestsInUpdate = true;

        [Header("범용 진단")]
        [SerializeField] private bool enableDiagnostics = true;
        [SerializeField, Min(16)] private int logCapacity = 512;
        [SerializeField, Min(128)] private int maxLogMessageCharacters = 2048;
        [SerializeField, Min(128)] private int maxStackTraceCharacters = 4096;
        [SerializeField] private string sourceRevision = string.Empty;

        private readonly ConcurrentQueue<PendingRequest> requestQueue =
            new ConcurrentQueue<PendingRequest>();

        private readonly ConcurrentQueue<string> warningQueue =
            new ConcurrentQueue<string>();

        private readonly Dictionary<string, RegisteredCommand> commandMap =
            new Dictionary<string, RegisteredCommand>(StringComparer.Ordinal);

        // 답을 나중에 보내기로 한 요청들. 메인 스레드에서만 만진다.
        private readonly List<DeferredEntry> deferredList =
            new List<DeferredEntry>();

        private readonly object logGate = new object();
        private readonly Queue<LogRecord> logQueue = new Queue<LogRecord>();

        private Doorway doorway;
        private Thread listenerThread;

        // https로 시작하는 동안 인증서를 만드는 작업. 끝나면 Update가 듣기를 연다.
        private Task<SessionIdentity> identityTask;
        private ListenerRun activeRun;
        private volatile IRequestObserver requestObserver;
        private string sessionToken = string.Empty;
        private string sessionPath = string.Empty;
        private bool started;
        internal event Action SessionStopped;

        private bool unityStartInvoked;
        private bool previousRunInBackground;
        private bool logSubscribed;
        private int activePort;
        private int mainThreadId;
        private long latestLogSequence;

        /// <summary>
        /// 로컬 HTTP Listener가 실행 중인지 여부입니다.
        /// </summary>
        public bool IsListenerRunning =>
            doorway != null &&
            doorway.IsListening;

        /// <summary>
        /// 현재 선택된 로컬 포트입니다.
        /// </summary>
        public int ActivePort => activePort;

        /// <summary>
        /// 현재 세션 기술자 파일 경로입니다.
        /// </summary>
        public string SessionPath => sessionPath;

        /// <summary>
        /// 세션 자동 탐색에 사용하는 제품 이름입니다.
        /// </summary>
        public string SessionProductName
        {
            get => sessionProductName;
            set => sessionProductName = value;
        }

        /// <summary>
        /// Application.persistentDataPath에 기록할 세션 파일 이름입니다.
        /// </summary>
        public string SessionFileName
        {
            get => sessionFileName;
            set => sessionFileName = value;
        }

        /// <summary>
        /// Listener가 우선 시도할 포트입니다.
        /// </summary>
        public int PreferredPort
        {
            get => preferredPort;
            set => preferredPort = value;
        }

        /// <summary>
        /// 우선 포트가 사용 중일 때 이어서 시도할 포트 개수입니다. StartBridge 전에 정합니다.
        /// </summary>
        public int PortSearchCount
        {
            get => portSearchCount;
            set => portSearchCount = value;
        }

        /// <summary>
        /// 세션 토큰을 싣는 HTTP 헤더 이름입니다. 세션 파일의 tokenHeader에 기록됩니다. StartBridge 전에 정합니다.
        /// </summary>
        public string TokenHeaderName
        {
            get => tokenHeaderName;
            set => tokenHeaderName = value;
        }

        /// <summary>
        /// 켜면 https(TLS 1.2)로 듣고 세션 파일에 인증서 지문(tlsCertificateSha256)을 적습니다. StartBridge 전에 정합니다.
        /// 인증서는 시작할 때마다 새로 만들고 개인 키는 파일로 쓰지 않습니다.
        /// 만드는 데 몇 초 걸리므로 그동안은 세션 파일이 없고 IsListenerRunning이 false입니다.
        /// </summary>
        public bool UseHttps
        {
            get => useHttps;
            set => useHttps = value;
        }

        /// <summary>
        /// 요청 본문 크기 상한(바이트)입니다.
        /// </summary>
        public int MaxRequestBytes
        {
            get => maxRequestBytes;
            set => maxRequestBytes = value;
        }

        /// <summary>
        /// 메인 스레드 처리를 기다리는 시간(초)입니다.
        /// </summary>
        public int RequestTimeoutSeconds
        {
            get => requestTimeoutSeconds;
            set => requestTimeoutSeconds = value;
        }

        /// <summary>
        /// 한 번의 처리에서 실행할 요청 수 상한입니다.
        /// </summary>
        public int MaxRequestsPerFrame
        {
            get => maxRequestsPerFrame;
            set => maxRequestsPerFrame = value;
        }

        /// <summary>
        /// 동시에 받아 둘 수 있는 요청 수입니다. 1이면 한 번에 하나씩 받습니다. StartBridge 전에 정합니다.
        /// </summary>
        public int MaxConcurrentRequests
        {
            get => maxConcurrentRequests;
            set => maxConcurrentRequests = value;
        }

        /// <summary>
        /// 브리지의 Update가 요청을 처리할지 여부입니다. 끄면 게임이 원하는 시점에 ProcessPendingRequests를 부릅니다.
        /// </summary>
        public bool ProcessRequestsInUpdate
        {
            get => processRequestsInUpdate;
            set => processRequestsInUpdate = value;
        }

        /// <summary>
        /// 요청이 지나가는 시점을 받아 볼 관측자입니다. 없으면 null입니다.
        /// </summary>
        public IRequestObserver RequestObserver
        {
            get => requestObserver;
            set => requestObserver = value;
        }

        /// <summary>
        /// 범용 진단 명령 활성화 여부입니다.
        /// </summary>
        public bool EnableDiagnostics
        {
            get => enableDiagnostics;
            set
            {
                enableDiagnostics = value;

                if (!Application.isPlaying || !started)
                {
                    return;
                }

                if (enableDiagnostics)
                {
                    SubscribeLogs();
                }
                else
                {
                    UnsubscribeLogs();
                }
            }
        }

        private void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Destroy(this);
                return;
            }

            Instance = this;
            mainThreadId = Thread.CurrentThread.ManagedThreadId;

            if (persistAcrossScenes)
            {
                DontDestroyOnLoad(gameObject);
            }
        }

        private void OnEnable()
        {
            if (unityStartInvoked &&
                Application.isPlaying &&
                runtimeMcpEnabled)
            {
                StartBridge();
            }
        }

        private void Start()
        {
            unityStartInvoked = true;

            if (runtimeMcpEnabled)
            {
                StartBridge();
            }
        }

        private void Update()
        {
            while (warningQueue.TryDequeue(out string warning))
            {
                Debug.LogWarning($"[GameRuntimeMcpBridge] {warning}", this);
            }

            if (identityTask != null && identityTask.IsCompleted)
            {
                FinishSecureStart();
            }

            if (processRequestsInUpdate)
            {
                ProcessPendingRequests();
            }

            CloseExpiredDeferred();
        }

        /// <summary>
        /// 대기 중인 요청을 메인 스레드에서 실행하고 실행한 건수를 돌려줍니다.
        /// ProcessRequestsInUpdate를 끈 게임이 자기 Update의 원하는 자리에서 부릅니다.
        /// </summary>
        public int ProcessPendingRequests()
        {
            if (Thread.CurrentThread.ManagedThreadId != mainThreadId)
            {
                return 0;
            }

            int processedCount = 0;
            int requestBudget = Mathf.Max(1, maxRequestsPerFrame);
            while (requestBudget-- > 0 &&
                   requestQueue.TryDequeue(out PendingRequest pending))
            {
                if (!pending.TryBegin())
                {
                    continue;
                }

                ObserveDispatch(pending.Ticket, false);

                HttpReply reply;
                try
                {
                    reply = Dispatch(pending.RequestJson, pending);
                }
                catch (Exception exception)
                {
                    reply = ErrorReply(
                        200,
                        "dispatch_failed",
                        exception.Message);
                }

                if (reply.IsDeferred)
                {
                    // 답은 명령이 나중에 보낸다. 요청 자리도 그때 돌려준다.
                    processedCount++;
                    continue;
                }

                ObserveDispatch(pending.Ticket, true);
                pending.Complete(reply);
                FinishDispatch(pending);
                processedCount++;
            }

            return processedCount;
        }

        private void OnDisable()
        {
            if (Instance == this)
            {
                StopBridge();
            }
        }

        private void OnDestroy()
        {
            if (Instance != this)
            {
                return;
            }

            StopBridge();
            commandMap.Clear();
            Instance = null;
        }

        private void OnApplicationQuit()
        {
            StopBridge();
        }

        /// <summary>
        /// 명령 이름과 실행 대리자를 바인딩합니다.
        /// </summary>
        public static CommandBinding Bind(
            string command,
            RuntimeCommandHandler handler)
        {
            return new CommandBinding(command, handler);
        }

        /// <summary>
        /// 답을 나중에 보내는 명령을 바인딩합니다.
        /// 프레임 끝을 기다려야 하는 화면 캡처처럼 요청을 받은 자리에서 답을 만들 수 없는 명령에 씁니다.
        /// 요청 제한 시간보다 1초 이른 기한까지 답이 없으면 브리지가 deferred_timeout으로 닫습니다.
        /// </summary>
        public static CommandBinding BindDeferred(
            string command,
            RuntimeDeferredCommandHandler handler)
        {
            return new CommandBinding(command, handler);
        }

        /// <summary>
        /// 한 소유자의 명령 묶음을 검증한 뒤 원자적으로 등록합니다.
        /// </summary>
        public bool RegisterAll(
            UnityEngine.Object owner,
            out string error,
            params CommandBinding[] bindingList)
        {
            error = string.Empty;

            if (Thread.CurrentThread.ManagedThreadId != mainThreadId)
            {
                error = "명령 등록은 Unity 메인 스레드에서만 가능합니다.";
                return false;
            }

            if (owner == null)
            {
                error = "명령 소유자가 필요합니다.";
                return false;
            }

            if (bindingList == null || bindingList.Length == 0)
            {
                error = "등록할 명령이 없습니다.";
                return false;
            }

            var normalizedList = new CommandBinding[bindingList.Length];
            var nameSet = new HashSet<string>(StringComparer.Ordinal);

            for (int index = 0; index < bindingList.Length; index++)
            {
                CommandBinding binding = bindingList[index];
                string command = binding.Command?.Trim() ?? string.Empty;

                if (string.IsNullOrEmpty(command))
                {
                    error = $"[{index}] 명령 이름이 비어 있습니다.";
                    return false;
                }

                if (binding.Handler == null &&
                    binding.DeferredHandler == null)
                {
                    error = $"명령 '{command}'의 실행 대리자가 없습니다.";
                    return false;
                }

                if (IsSystemCommand(command) &&
                    command != RuntimeStatusCommand)
                {
                    error = $"명령 '{command}'은 브리지 기본 명령입니다.";
                    return false;
                }

                if (!nameSet.Add(command))
                {
                    error = $"등록 요청 안에 명령 '{command}'이 중복되어 있습니다.";
                    return false;
                }

                if (commandMap.TryGetValue(
                        command,
                        out RegisteredCommand existing) &&
                    (existing.Owner != owner ||
                     existing.Handler != binding.Handler ||
                     existing.DeferredHandler != binding.DeferredHandler))
                {
                    error = $"명령 '{command}'은 이미 다른 소유자가 등록했습니다.";
                    return false;
                }

                normalizedList[index] =
                    new CommandBinding(
                        command,
                        binding.Handler,
                        binding.DeferredHandler);
            }

            for (int index = 0; index < normalizedList.Length; index++)
            {
                CommandBinding binding = normalizedList[index];

                if (commandMap.ContainsKey(binding.Command))
                {
                    continue;
                }

                commandMap.Add(
                    binding.Command,
                    new RegisteredCommand
                    {
                        Owner = owner,
                        Handler = binding.Handler,
                        DeferredHandler = binding.DeferredHandler
                    });
            }

            return true;
        }

        /// <summary>
        /// 지정한 소유자가 등록한 모든 명령을 제거합니다.
        /// </summary>
        public int UnregisterAll(UnityEngine.Object owner)
        {
            if (Thread.CurrentThread.ManagedThreadId != mainThreadId ||
                owner == null)
            {
                return 0;
            }

            var removeList = new List<string>();

            foreach (KeyValuePair<string, RegisteredCommand> pair in commandMap)
            {
                if (pair.Value.Owner == owner)
                {
                    removeList.Add(pair.Key);
                }
            }

            for (int index = 0; index < removeList.Count; index++)
            {
                commandMap.Remove(removeList[index]);
            }

            return removeList.Count;
        }

        /// <summary>
        /// 지금 화면을 PNG로 잡아 돌려줍니다. 파일을 만들지 않습니다.
        /// 프레임이 다 그려진 뒤에 읽으므로 결과는 이번 프레임 끝에 옵니다. 읽지 못했으면 png가 null입니다.
        /// PNG가 maxBytes를 넘으면 넘지 않을 때까지 가로세로를 반씩 줄이고, 돌려주는 너비·높이는 줄인 뒤의 값입니다.
        /// 화면을 그리지 않는 실행(배치 모드 등)에서는 결과가 오지 않을 수 있습니다.
        /// 시작하지 못했으면 false를 돌려주고 done은 불리지 않습니다.
        /// </summary>
        public bool CaptureScreenPng(
            Action<byte[], int, int> done,
            int maxBytes = DefaultScreenshotBytes)
        {
            if (done == null ||
                !isActiveAndEnabled ||
                Thread.CurrentThread.ManagedThreadId != mainThreadId)
            {
                return false;
            }

            StartCoroutine(CaptureScreenRoutine(done, maxBytes));
            return true;
        }

        /// <summary>
        /// Listener를 시작하고 새 세션 기술자를 게시합니다.
        /// UseHttps가 켜져 있으면 인증서를 만든 뒤에 듣기 시작하므로, true는 시작했다는 뜻이고 세션 파일은 조금 뒤에 생깁니다.
        /// </summary>
        public bool StartBridge()
        {
            if (started)
            {
                return IsListenerRunning || identityTask != null;
            }

            if (!Application.isPlaying)
            {
                return false;
            }

            previousRunInBackground = Application.runInBackground;
            Application.runInBackground = true;
            sessionToken = Guid.NewGuid().ToString("N");
            started = true;

            ResetLogBuffer();
            SubscribeLogs();

            if (useHttps)
            {
                // 키를 만드는 데 몇 초 걸려 메인 스레드 밖에서 한다.
                identityTask = Task.Run(SessionIdentity.Create);
                return true;
            }

            return OpenListener(null);
        }

        private void FinishSecureStart()
        {
            Task<SessionIdentity> task = identityTask;
            identityTask = null;

            if (task.Status != TaskStatus.RanToCompletion)
            {
                string reason =
                    task.Exception?.GetBaseException().Message ??
                    "취소되었습니다.";

                StopBridge();
                Debug.LogWarning(
                    $"[GameRuntimeMcpBridge] https 인증서를 만들지 못했습니다: {reason}",
                    this);
                return;
            }

            OpenListener(task.Result);
        }

        // 쓰이지 않게 된 인증서 작업을 치운다. 아직 만드는 중이면 끝난 뒤에 치운다.
        private static void DiscardIdentity(Task<SessionIdentity> task)
        {
            task.ContinueWith(
                finished =>
                {
                    if (finished.Status == TaskStatus.RanToCompletion)
                    {
                        finished.Result.Dispose();
                    }
                    else
                    {
                        // 실패를 읽어 두어 관찰되지 않은 예외로 남지 않게 한다.
                        _ = finished.Exception;
                    }
                },
                TaskContinuationOptions.ExecuteSynchronously);
        }

        // identity가 있으면 https로, 없으면 http로 듣는다.
        private bool OpenListener(SessionIdentity identity)
        {
            if (!TryStartListener(
                    identity,
                    out string endpoint,
                    out string failure))
            {
                identity?.Dispose();
                StopBridge();
                Debug.LogWarning(
                    $"[GameRuntimeMcpBridge] {failure}",
                    this);
                return false;
            }

            try
            {
                WriteSessionDescriptor(endpoint, identity?.Fingerprint);
            }
            catch (Exception exception)
            {
                StopBridge();
                Debug.LogWarning(
                    $"[GameRuntimeMcpBridge] 세션 파일 기록 실패: {exception.Message}",
                    this);
                return false;
            }

            int capacity = Mathf.Max(1, maxConcurrentRequests);
            var run = new ListenerRun
            {
                Doorway = doorway,
                Token = sessionToken,
                TokenHeaderName = GetTokenHeaderName(),
                Capacity = capacity,
                Admission = new SemaphoreSlim(capacity, capacity),
                StopSource = new CancellationTokenSource(),
                WorkersIdle = new ManualResetEventSlim(true)
            };
            activeRun = run;

            listenerThread = new Thread(() => ListenLoop(run))
            {
                IsBackground = true,
                Name = "GameRuntimeMcpListener"
            };
            listenerThread.Start();

            Debug.Log(
                $"[GameRuntimeMcpBridge] 준비 완료. 세션 파일: {sessionPath}",
                this);
            return true;
        }

        /// <summary>
        /// Listener를 종료하고 현재 세션 기술자를 정리합니다.
        /// </summary>
        public void StopBridge()
        {
            if (!started)
            {
                return;
            }

            UnsubscribeLogs();

            if (identityTask != null)
            {
                DiscardIdentity(identityTask);
                identityTask = null;
            }

            ListenerRun run = activeRun;
            activeRun = null;
            HttpWork[] workArray = new HttpWork[0];

            if (run != null)
            {
                // 같은 Gate가 대기 줄 넣기를 막으므로, 이 뒤로는 늦은 요청이 줄에 들어오지 못한다.
                lock (run.Gate)
                {
                    run.Stopping = true;
                    AbandonQueuedRequests();
                    AbandonDeferredRequests();

                    workArray = new HttpWork[run.WorkSet.Count];
                    run.WorkSet.CopyTo(workArray);

                    for (int index = 0; index < workArray.Length; index++)
                    {
                        // 아직 시작하지 않은 작업은 자리를 지금 돌려주고, 나중에 돌면 아무것도 하지 않고 끝난다.
                        if (workArray[index].Started)
                        {
                            continue;
                        }

                        workArray[index].HttpFinished = true;
                        ReturnSlot(workArray[index]);
                    }
                }

                try
                {
                    run.StopSource.Cancel();
                }
                catch (ObjectDisposedException)
                {
                }
            }
            else
            {
                AbandonQueuedRequests();
                AbandonDeferredRequests();
            }

            try
            {
                doorway?.Stop();
            }
            catch (ObjectDisposedException)
            {
            }
            catch (HttpListenerException)
            {
            }

            for (int index = 0; index < workArray.Length; index++)
            {
                CloseExchange(workArray[index].Exchange, true);
            }

            Thread stoppedThread = listenerThread;
            if (stoppedThread != null &&
                stoppedThread.IsAlive)
            {
                stoppedThread.Join(500);
            }

            listenerThread = null;

            try
            {
                doorway?.Close();
            }
            catch (ObjectDisposedException)
            {
            }

            doorway = null;

            if (run != null)
            {
                // 작업 스레드가 모두 끝난 것을 확인했을 때만 정리한다. 남아 있으면 그 스레드가 쓰도록 둔다.
                bool workersStopped = run.WorkersIdle.Wait(500);
                if (workersStopped &&
                    (stoppedThread == null || !stoppedThread.IsAlive))
                {
                    run.Admission.Dispose();
                    run.StopSource.Dispose();
                    run.WorkersIdle.Dispose();
                }
            }

            DeleteOwnSessionDescriptor();
            Application.runInBackground = previousRunInBackground;
            sessionToken = string.Empty;
            activePort = 0;
            started = false;
            SessionStopped?.Invoke();
        }

        /// <summary>
        /// 브리지를 멈추고 이 컴포넌트가 붙은 GameObject를 없앱니다.
        /// 호출 직후부터 Instance가 이 브리지를 가리키지 않으므로, 같은 프레임에 새 브리지를 만들어도 섞이지 않습니다.
        /// 브리지 오브젝트를 코드로 만든 게임이 자신이 사라질 때 부릅니다.
        /// </summary>
        public void Shutdown()
        {
            StopBridge();
            commandMap.Clear();

            if (Instance == this)
            {
                Instance = null;
            }

            Destroy(gameObject);
        }

        private void AbandonQueuedRequests()
        {
            while (requestQueue.TryDequeue(out PendingRequest pending))
            {
                if (!pending.TryAbandon())
                {
                    continue;
                }

                pending.Complete(
                    ErrorReply(
                        503,
                        "runtime_stopping",
                        "Unity 런타임이 종료 중입니다."));

                if (pending.Work != null)
                {
                    pending.Work.DispatchFinished = true;
                    ReturnSlot(pending.Work);
                }
            }
        }

        private bool TryStartListener(
            SessionIdentity identity,
            out string endpoint,
            out string failure)
        {
            endpoint = string.Empty;
            failure = string.Empty;
            Exception lastException = null;

            int firstPort = Mathf.Clamp(preferredPort, 1, 65535);
            int attemptCount = Mathf.Max(1, portSearchCount);

            for (int offset = 0;
                 offset < attemptCount && firstPort + offset <= 65535;
                 offset++)
            {
                int port = firstPort + offset;

                if (identity != null)
                {
                    var secureCandidate =
                        new TcpListener(IPAddress.Loopback, port);

                    try
                    {
                        secureCandidate.Start();
                        doorway = new SecureDoorway(
                            secureCandidate,
                            identity,
                            () => Math.Max(1024, maxRequestBytes),
                            Math.Max(1, requestTimeoutSeconds) * 1000,
                            Math.Max(
                                MinimumPendingConnections,
                                Mathf.Max(1, maxConcurrentRequests) * 2));
                        activePort = port;
                        endpoint = $"https://127.0.0.1:{port}/";
                        return true;
                    }
                    catch (Exception exception)
                    {
                        lastException = exception;

                        try
                        {
                            secureCandidate.Stop();
                        }
                        catch (Exception)
                        {
                        }
                    }

                    continue;
                }

                var candidate = new HttpListener();
                candidate.Prefixes.Add($"http://127.0.0.1:{port}/");

                try
                {
                    candidate.Start();
                    doorway = new PlainDoorway(candidate);
                    activePort = port;
                    endpoint = $"http://127.0.0.1:{port}/";
                    return true;
                }
                catch (Exception exception)
                {
                    lastException = exception;
                    candidate.Close();
                }
            }

            failure =
                $"사용 가능한 로컬 포트를 찾지 못했습니다: {lastException?.Message}";
            return false;
        }

        private void WriteSessionDescriptor(
            string endpoint,
            string certificateFingerprint)
        {
            string safeFileName = Path.GetFileName(sessionFileName);
            if (string.IsNullOrWhiteSpace(safeFileName))
            {
                safeFileName = DefaultSessionFileName;
            }

            sessionPath = Path.Combine(
                Application.persistentDataPath,
                safeFileName);

            string temporaryPath =
                sessionPath + "." + Guid.NewGuid().ToString("N") + ".tmp";

            // http 세션 파일은 지문 칸 없이 예전 모양 그대로 쓴다.
            SessionDescriptor descriptor =
                certificateFingerprint == null
                    ? new SessionDescriptor()
                    : new SecureSessionDescriptor
                    {
                        tlsCertificateSha256 = certificateFingerprint
                    };

            descriptor.endpoint = endpoint;
            descriptor.token = sessionToken;
            descriptor.tokenHeader = GetTokenHeaderName();
            descriptor.rpcPath = NormalizePath(rpcPath);
            descriptor.product = GetSessionProductName();
            descriptor.processId = System.Diagnostics.Process
                .GetCurrentProcess()
                .Id;

            string json = JsonUtility.ToJson(descriptor, true);

            try
            {
                File.WriteAllText(
                    temporaryPath,
                    json,
                    new UTF8Encoding(false));

                if (File.Exists(sessionPath))
                {
                    try
                    {
                        File.Replace(temporaryPath, sessionPath, null);
                        return;
                    }
                    catch (PlatformNotSupportedException)
                    {
                        File.Delete(sessionPath);
                    }
                    catch (IOException)
                    {
                        File.Delete(sessionPath);
                    }
                }

                File.Move(temporaryPath, sessionPath);
            }
            finally
            {
                if (File.Exists(temporaryPath))
                {
                    File.Delete(temporaryPath);
                }
            }
        }

        private void DeleteOwnSessionDescriptor()
        {
            try
            {
                if (string.IsNullOrEmpty(sessionPath) ||
                    !File.Exists(sessionPath))
                {
                    return;
                }

                SessionDescriptor descriptor =
                    JsonUtility.FromJson<SessionDescriptor>(
                        File.ReadAllText(sessionPath, Encoding.UTF8));

                if (descriptor != null &&
                    descriptor.token == sessionToken)
                {
                    File.Delete(sessionPath);
                }
            }
            catch (IOException)
            {
            }
            catch (UnauthorizedAccessException)
            {
            }
            finally
            {
                sessionPath = string.Empty;
            }
        }

        private void ListenLoop(ListenerRun run)
        {
            if (run.Capacity > 1)
            {
                ListenConcurrently(run);
                return;
            }

            // 한 번에 하나씩: 듣는 스레드가 받은 요청을 끝까지 처리한 뒤 다음 요청을 받는다.
            while (!run.Stopping &&
                   run.Doorway.IsListening)
            {
                Exchange exchange = null;

                try
                {
                    exchange = run.Doorway.Accept();
                    HandleHttp(
                        run,
                        exchange,
                        null,
                        ObserveAccepted(exchange.ListenerRequest));
                }
                catch (HttpListenerException)
                {
                    if (!run.Stopping)
                    {
                        warningQueue.Enqueue(
                            "로컬 Listener가 예기치 않게 중단되었습니다.");
                    }
                }
                catch (ObjectDisposedException)
                {
                    return;
                }
                catch (Exception exception)
                {
                    if (!run.Stopping)
                    {
                        warningQueue.Enqueue(
                            $"Listener 오류: {exception.Message}");
                    }
                }
                finally
                {
                    // 답을 보내지 못한 연결은 끊는다.
                    if (exchange != null)
                    {
                        CloseExchange(
                            exchange,
                            run.Stopping || !exchange.Replied);
                    }
                }
            }
        }

        private void ListenConcurrently(ListenerRun run)
        {
            while (!run.Stopping &&
                   run.Doorway.IsListening)
            {
                bool slotHeld = false;
                bool registered = false;
                bool scheduled = false;
                Exchange exchange = null;
                HttpWork work = null;

                try
                {
                    // 자리가 날 때까지 받지 않는다. 가득 찼다고 HTTP 오류를 지어내지 않는다.
                    run.Admission.Wait(run.StopSource.Token);
                    slotHeld = true;

                    if (run.Stopping)
                    {
                        return;
                    }

                    exchange = run.Doorway.Accept();
                    work = new HttpWork
                    {
                        Run = run,
                        Exchange = exchange,
                        Ticket = ObserveAccepted(exchange.ListenerRequest)
                    };

                    lock (run.Gate)
                    {
                        if (run.Stopping)
                        {
                            return;
                        }

                        run.WorkSet.Add(work);
                        run.WorkersIdle.Reset();
                        registered = true;

                        // 이제 자리는 작업의 것이다. HTTP와 메인 스레드 실행이 모두 끝나야 돌아온다.
                        slotHeld = false;
                    }

                    scheduled = ThreadPool.QueueUserWorkItem(
                        ProcessHttpWork,
                        work);

                    if (!scheduled)
                    {
                        throw new InvalidOperationException(
                            "요청 작업을 예약하지 못했습니다.");
                    }
                }
                catch (OperationCanceledException) when (run.Stopping)
                {
                    return;
                }
                catch (HttpListenerException) when (run.Stopping)
                {
                    return;
                }
                catch (ObjectDisposedException) when (run.Stopping)
                {
                    return;
                }
                catch (Exception exception)
                {
                    if (!run.Stopping)
                    {
                        warningQueue.Enqueue(
                            $"Listener 오류: {exception.Message}");
                    }
                }
                finally
                {
                    if (!scheduled)
                    {
                        CloseExchange(exchange, true);

                        if (registered)
                        {
                            FinishHttp(work);
                        }
                    }

                    if (slotHeld)
                    {
                        run.Admission.Release();
                    }
                }
            }
        }

        private void ProcessHttpWork(object state)
        {
            var work = (HttpWork)state;
            ListenerRun run = work.Run;

            try
            {
                lock (run.Gate)
                {
                    if (run.Stopping || work.SlotReturned)
                    {
                        return;
                    }

                    work.Started = true;
                }

                HandleHttp(run, work.Exchange, work, work.Ticket);
            }
            catch (OperationCanceledException) when (run.Stopping)
            {
            }
            catch (Exception exception)
            {
                if (!run.Stopping)
                {
                    warningQueue.Enqueue(
                        $"Listener 오류: {exception.Message}");
                }
            }
            finally
            {
                CloseExchange(work.Exchange, run.Stopping);
                FinishHttp(work);
            }
        }

        private void FinishHttp(HttpWork work)
        {
            lock (work.Run.Gate)
            {
                work.HttpFinished = true;
                ReturnSlot(work);
            }
        }

        // 나중에 답하는 명령을 부른다. 답은 CompleteDeferred가 보낸다.
        private HttpReply BeginDeferred(
            RuntimeDeferredCommandHandler handler,
            string command,
            string requestJson,
            PendingRequest pending)
        {
            var reply = new RuntimeReply(this);
            var entry = new DeferredEntry
            {
                Reply = reply,
                Pending = pending,
                Command = command,
                // HTTP 쪽 제한 시간보다 먼저 닫아야 호출한 쪽이 이유를 받는다.
                Deadline =
                    Time.realtimeSinceStartup +
                    Mathf.Max(0.5f, requestTimeoutSeconds - 1f)
            };

            deferredList.Add(entry);

            try
            {
                handler(requestJson, reply);
            }
            catch (Exception exception)
            {
                if (reply.Open)
                {
                    // 답하기 전에 던졌으면 평소 명령 실패와 같이 닫는다.
                    deferredList.Remove(entry);
                    reply.Open = false;
                    throw;
                }

                warningQueue.Enqueue(
                    $"명령 '{command}'이 답을 보낸 뒤 예외를 던졌습니다: {exception.Message}");
            }

            return HttpReply.Deferred;
        }

        private bool CompleteDeferred(
            RuntimeReply reply,
            RuntimeCommandResult result)
        {
            if (reply == null || !reply.Open)
            {
                return false;
            }

            if (Thread.CurrentThread.ManagedThreadId != mainThreadId)
            {
                warningQueue.Enqueue(
                    "나중에 답하는 명령의 답은 Unity 메인 스레드에서 보내야 합니다.");
                return false;
            }

            DeferredEntry entry = null;
            for (int index = 0; index < deferredList.Count; index++)
            {
                if (deferredList[index].Reply == reply)
                {
                    entry = deferredList[index];
                    deferredList.RemoveAt(index);
                    break;
                }
            }

            reply.Open = false;

            if (entry == null)
            {
                return false;
            }

            HttpReply httpReply = ResultReply(
                result ??
                RuntimeCommandResult.Fail(
                    "null_result",
                    $"명령 '{entry.Command}'이 결과를 반환하지 않았습니다."));

            ObserveDispatch(entry.Pending.Ticket, true);
            entry.Pending.Complete(httpReply);
            FinishDispatch(entry.Pending);
            return true;
        }

        private void CloseExpiredDeferred()
        {
            if (deferredList.Count == 0)
            {
                return;
            }

            float now = Time.realtimeSinceStartup;
            for (int index = deferredList.Count - 1; index >= 0; index--)
            {
                DeferredEntry entry = deferredList[index];
                if (now < entry.Deadline)
                {
                    continue;
                }

                CompleteDeferred(
                    entry.Reply,
                    RuntimeCommandResult.Fail(
                        "deferred_timeout",
                        $"명령 '{entry.Command}'이 기한 안에 답하지 않았습니다."));
            }
        }

        // 정지할 때 부른다. Run이 있으면 Run.Gate 안에서 부른다.
        private void AbandonDeferredRequests()
        {
            for (int index = 0; index < deferredList.Count; index++)
            {
                DeferredEntry entry = deferredList[index];
                entry.Reply.Open = false;

                entry.Pending.Complete(
                    ErrorReply(
                        503,
                        "runtime_stopping",
                        "Unity 런타임이 종료 중입니다."));

                if (entry.Pending.Work != null)
                {
                    entry.Pending.Work.DispatchFinished = true;
                    ReturnSlot(entry.Pending.Work);
                }
            }

            deferredList.Clear();
        }

        private void FinishDispatch(PendingRequest pending)
        {
            HttpWork work = pending.Work;
            if (work == null)
            {
                return;
            }

            lock (work.Run.Gate)
            {
                work.DispatchFinished = true;
                ReturnSlot(work);
            }
        }

        // Run.Gate 안에서 부른다. 응답이 시간 초과로 먼저 끝나도 메인 스레드가 실행 중인 요청의 자리는 돌려주지 않는다.
        private static void ReturnSlot(HttpWork work)
        {
            if (work.SlotReturned ||
                !work.HttpFinished ||
                !work.DispatchFinished)
            {
                return;
            }

            work.SlotReturned = true;
            ListenerRun run = work.Run;
            run.WorkSet.Remove(work);

            try
            {
                run.Admission.Release();

                if (run.WorkSet.Count == 0)
                {
                    run.WorkersIdle.Set();
                }
            }
            catch (ObjectDisposedException)
            {
            }
        }

        private static void CloseExchange(
            Exchange exchange,
            bool abort)
        {
            if (exchange == null)
            {
                return;
            }

            try
            {
                exchange.Close(abort);
            }
            catch (Exception)
            {
            }
        }

        private long ObserveAccepted(HttpListenerRequest request)
        {
            IRequestObserver observer = requestObserver;
            if (observer == null)
            {
                return 0;
            }

            try
            {
                return observer.OnAccepted(request);
            }
            catch (Exception)
            {
                return 0;
            }
        }

        private void ObserveEnqueued(long ticket, string requestJson)
        {
            IRequestObserver observer = requestObserver;
            if (observer == null || ticket == 0)
            {
                return;
            }

            try
            {
                observer.OnEnqueued(ticket, requestJson);
            }
            catch (Exception)
            {
            }
        }

        private void ObserveDispatch(long ticket, bool completed)
        {
            IRequestObserver observer = requestObserver;
            if (observer == null || ticket == 0)
            {
                return;
            }

            try
            {
                if (completed)
                {
                    observer.OnDispatchCompleted(ticket);
                }
                else
                {
                    observer.OnDispatchStarted(ticket);
                }
            }
            catch (Exception)
            {
            }
        }

        private void Reply(
            ListenerRun run,
            HttpWork work,
            Exchange exchange,
            long ticket,
            HttpReply reply)
        {
            // 동시 처리에서는 정지가 시작되면 연결을 끊는 쪽이 맡는다.
            if (work != null && run.Stopping)
            {
                return;
            }

            exchange.Write(
                reply.StatusCode,
                Encoding.UTF8.GetBytes(reply.Body));

            IRequestObserver observer = requestObserver;
            if (observer == null || ticket == 0)
            {
                return;
            }

            try
            {
                observer.OnResponseWritten(ticket);
            }
            catch (Exception)
            {
            }
        }

        private void HandleHttp(
            ListenerRun run,
            Exchange exchange,
            HttpWork work,
            long ticket)
        {
            string path = NormalizePath(rpcPath);
            IPAddress remoteAddress = exchange.RemoteAddress;

            if (remoteAddress != null &&
                !IPAddress.IsLoopback(remoteAddress))
            {
                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        403,
                        "loopback_only",
                        "로컬 요청만 허용합니다."));
                return;
            }

            if (exchange.Malformed)
            {
                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        400,
                        "bad_request",
                        "HTTP 요청을 읽지 못했습니다."));
                return;
            }

            if (!string.Equals(
                    exchange.Method,
                    "POST",
                    StringComparison.OrdinalIgnoreCase) ||
                exchange.Path == null ||
                !string.Equals(
                    exchange.Path,
                    path,
                    StringComparison.Ordinal))
            {
                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        404,
                        "not_found",
                        $"POST {path}를 사용해야 합니다."));
                return;
            }

            if (string.IsNullOrEmpty(run.Token) ||
                !string.Equals(
                    exchange.Header(run.TokenHeaderName),
                    run.Token,
                    StringComparison.Ordinal))
            {
                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        401,
                        "unauthorized",
                        "세션 토큰이 올바르지 않습니다."));
                return;
            }

            int bodyLimit = Math.Max(1024, maxRequestBytes);
            if (!exchange.TryReadBody(bodyLimit, out string requestJson))
            {
                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        413,
                        "request_too_large",
                        $"요청 본문이 {bodyLimit}바이트 제한을 넘었습니다."));
                return;
            }

            var pending = new PendingRequest
            {
                RequestJson = requestJson,
                Run = run,
                Work = work,
                Ticket = ticket
            };

            ObserveEnqueued(ticket, requestJson);

            lock (run.Gate)
            {
                // 정지와 같은 Gate를 쓰므로 정지 뒤에는 줄에 넣지 못한다.
                if (run.Stopping)
                {
                    return;
                }

                if (work != null)
                {
                    work.DispatchFinished = false;
                }

                requestQueue.Enqueue(pending);
            }

            int timeoutMilliseconds = (int)Math.Min(
                int.MaxValue,
                Math.Max(1, requestTimeoutSeconds) * 1000L);

            bool completed = work == null
                ? pending.Completion.Task.Wait(timeoutMilliseconds)
                : pending.Completion.Task.Wait(
                    timeoutMilliseconds,
                    run.StopSource.Token);

            if (!completed)
            {
                bool notStarted = pending.TryAbandon();

                if (notStarted)
                {
                    // 실행되지 않을 요청이므로 자리를 붙잡지 않는다.
                    FinishDispatch(pending);
                }

                Reply(
                    run,
                    work,
                    exchange,
                    ticket,
                    ErrorReply(
                        504,
                        notStarted
                            ? "main_thread_timeout_not_started"
                            : "main_thread_timeout_unknown",
                        notStarted
                            ? "메인 스레드가 요청 실행을 시작하지 못했습니다."
                            : "요청 실행 여부를 확인할 수 없습니다."));
                return;
            }

            Reply(
                run,
                work,
                exchange,
                ticket,
                pending.Completion.Task.Result);
        }

        private HttpReply Dispatch(
            string requestJson,
            PendingRequest pending)
        {
            RequestHeader request;

            try
            {
                request =
                    JsonUtility.FromJson<RequestHeader>(requestJson);
            }
            catch (ArgumentException exception)
            {
                return ErrorReply(
                    200,
                    "invalid_json",
                    exception.Message);
            }

            if (request == null ||
                string.IsNullOrWhiteSpace(request.command))
            {
                return ErrorReply(
                    200,
                    "invalid_request",
                    "command가 필요합니다.");
            }

            if (request.protocol != ProtocolVersion)
            {
                return ErrorReply(
                    200,
                    "unsupported_protocol",
                    $"지원 프로토콜은 {ProtocolVersion}입니다.");
            }

            try
            {
                switch (request.command)
                {
                    case RuntimeStatusCommand:
                        // 게임이 runtime.status를 등록했으면 그 답을 쓴다.
                        if (!commandMap.ContainsKey(RuntimeStatusCommand))
                        {
                            return ResultReply(ReadRuntimeStatus());
                        }

                        break;

                    case RuntimeBuildInfoCommand:
                        return enableDiagnostics
                            ? ResultReply(
                                RuntimeCommandResult.Ok(
                                    ReadBuildInfo()))
                            : DiagnosticsDisabledReply();

                    case RuntimeLogsReadCommand:
                        return enableDiagnostics
                            ? ResultReply(
                                RuntimeCommandResult.Ok(
                                    ReadLogs(requestJson)))
                            : DiagnosticsDisabledReply();

                    case RuntimeMetricsSnapshotCommand:
                        return enableDiagnostics
                            ? ResultReply(
                                RuntimeCommandResult.Ok(
                                    ReadMetricsSnapshot()))
                            : DiagnosticsDisabledReply();

                    case RuntimeCaptureScreenshotCommand:
                        return enableDiagnostics
                            ? BeginDeferred(
                                CaptureScreenshotDeferred,
                                request.command,
                                requestJson,
                                pending)
                            : DiagnosticsDisabledReply();
                }

                if (!commandMap.TryGetValue(
                        request.command,
                        out RegisteredCommand registered))
                {
                    return ErrorReply(
                        200,
                        "unknown_command",
                        $"등록되지 않은 명령입니다: {request.command}");
                }

                if (registered.DeferredHandler != null)
                {
                    return BeginDeferred(
                        registered.DeferredHandler,
                        request.command,
                        requestJson,
                        pending);
                }

                RuntimeCommandResult result =
                    registered.Handler(requestJson);

                return ResultReply(
                    result ??
                    RuntimeCommandResult.Fail(
                        "null_result",
                        $"명령 '{request.command}'이 결과를 반환하지 않았습니다."));
            }
            catch (Exception exception)
            {
                return ErrorReply(
                    200,
                    "handler_failed",
                    exception.Message);
            }
        }

        private RuntimeCommandResult ReadRuntimeStatus()
        {
            Scene scene = SceneManager.GetActiveScene();

            return RuntimeCommandResult.Ok(
                new RuntimeStatusResult
                {
                    product = GetSessionProductName(),
                    unityVersion = Application.unityVersion,
                    processId = System.Diagnostics.Process
                        .GetCurrentProcess()
                        .Id,
                    frameCount = Time.frameCount,
                    sceneName = scene.IsValid()
                        ? scene.name
                        : string.Empty,
                    isPaused = Time.timeScale == 0f,
                    developmentBuild = Debug.isDebugBuild
                });
        }

        private static HttpReply DiagnosticsDisabledReply()
        {
            return ErrorReply(
                200,
                "diagnostics_disabled",
                "범용 런타임 진단이 비활성화되어 있습니다.");
        }

        private BuildInfoResult ReadBuildInfo()
        {
            return new BuildInfoResult
            {
                product = GetSessionProductName(),
                version = Application.version,
                unityVersion = Application.unityVersion,
                buildId = Application.buildGUID,
                developmentBuild = Debug.isDebugBuild,
                platform = Application.platform.ToString(),
                scriptingBackend = GetScriptingBackend(),
                sourceRevision = sourceRevision ?? string.Empty,
                processId = System.Diagnostics.Process
                    .GetCurrentProcess()
                    .Id
            };
        }

        private LogReadResult ReadLogs(string requestJson)
        {
            DiagnosticsPayload payload = ReadDiagnosticsPayload(requestJson);

            int limit = payload.limit <= 0
                ? DefaultLogReadCount
                : Mathf.Clamp(
                    payload.limit,
                    1,
                    MaximumLogReadCount);

            long requestedSinceSequence =
                Math.Max(0L, payload.sinceSequence);

            string level =
                payload.level?.Trim() ?? string.Empty;

            string contains =
                payload.contains ?? string.Empty;

            lock (logGate)
            {
                bool cursorReset =
                    requestedSinceSequence > latestLogSequence;

                long sinceSequence =
                    cursorReset ? 0L : requestedSinceSequence;

                bool hasRecords = logQueue.Count > 0;

                long oldestSequence = hasRecords
                    ? logQueue.Peek().Sequence
                    : 0L;

                bool truncated =
                    hasRecords &&
                    sinceSequence < oldestSequence - 1;

                long nextSequence = truncated
                    ? oldestSequence - 1
                    : sinceSequence;

                bool hasMore = false;

                var entryList = new List<LogEntryResult>(
                    Math.Min(limit, logQueue.Count));

                foreach (LogRecord record in logQueue)
                {
                    if (record.Sequence <= sinceSequence)
                    {
                        continue;
                    }

                    if (entryList.Count >= limit)
                    {
                        hasMore = true;
                        break;
                    }

                    nextSequence = record.Sequence;

                    if (!string.IsNullOrEmpty(level) &&
                        !string.Equals(
                            record.Level,
                            level,
                            StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }

                    if (!string.IsNullOrEmpty(contains) &&
                        record.Message.IndexOf(
                            contains,
                            StringComparison.OrdinalIgnoreCase) < 0)
                    {
                        continue;
                    }

                    entryList.Add(
                        new LogEntryResult
                        {
                            sequence = record.Sequence,
                            timestampUtc = record.TimestampUtc,
                            level = record.Level,
                            message = record.Message,
                            stackTrace = payload.includeStackTrace
                                ? record.StackTrace
                                : string.Empty
                        });
                }

                return new LogReadResult
                {
                    entries = entryList.ToArray(),
                    oldestSequence = oldestSequence,
                    newestSequence = latestLogSequence,
                    nextSequence = nextSequence,
                    truncated = truncated,
                    hasMore = hasMore,
                    cursorReset = cursorReset
                };
            }
        }

        private MetricsSnapshotResult ReadMetricsSnapshot()
        {
            float smoothDeltaTime = Time.smoothDeltaTime;

            return new MetricsSnapshotResult
            {
                frameCount = Time.frameCount,
                unscaledDeltaTimeMs =
                    Time.unscaledDeltaTime * 1000f,
                smoothDeltaTimeMs =
                    smoothDeltaTime * 1000f,
                approximateFps =
                    smoothDeltaTime > 0f
                        ? 1f / smoothDeltaTime
                        : 0f,
                managedMemoryBytes =
                    GC.GetTotalMemory(false),
                totalAllocatedMemoryBytes =
                    Profiler.GetTotalAllocatedMemoryLong(),
                totalReservedMemoryBytes =
                    Profiler.GetTotalReservedMemoryLong(),
                monoHeapBytes =
                    Profiler.GetMonoHeapSizeLong(),
                monoUsedBytes =
                    Profiler.GetMonoUsedSizeLong(),
                systemMemoryMb =
                    SystemInfo.systemMemorySize,
                graphicsMemoryMb =
                    SystemInfo.graphicsMemorySize
            };
        }

        private void CaptureScreenshotDeferred(
            string requestJson,
            RuntimeReply reply)
        {
            bool queued = CaptureScreenPng(
                (png, width, height) =>
                {
                    if (png == null)
                    {
                        reply.Send(
                            RuntimeCommandResult.Fail(
                                "screenshot_failed",
                                "화면을 읽지 못했습니다."));
                        return;
                    }

                    reply.Send(
                        RuntimeCommandResult.Ok(
                            new ScreenshotResult
                            {
                                mimeType = "image/png",
                                base64 = Convert.ToBase64String(png),
                                width = width,
                                height = height,
                                frameCount = Time.frameCount
                            }));
                });

            if (!queued)
            {
                reply.Send(
                    RuntimeCommandResult.Fail(
                        "screenshot_failed",
                        "화면 캡처를 시작하지 못했습니다."));
            }
        }

        private IEnumerator CaptureScreenRoutine(
            Action<byte[], int, int> done,
            int maxBytes)
        {
            // 프레임이 다 그려진 뒤에 읽어야 화면에 보이는 그림이 잡힌다.
            yield return new WaitForEndOfFrame();

            byte[] png = null;
            int width = 0;
            int height = 0;
            Texture2D texture = null;

            try
            {
                texture = new Texture2D(
                    Screen.width,
                    Screen.height,
                    TextureFormat.RGB24,
                    false);

                texture.ReadPixels(
                    new Rect(0, 0, texture.width, texture.height),
                    0,
                    0,
                    false);

                png = EncodeWithinLimit(
                    texture,
                    maxBytes,
                    out width,
                    out height);
            }
            catch (Exception exception)
            {
                png = null;
                warningQueue.Enqueue(
                    $"화면을 읽지 못했습니다: {exception.Message}");
            }
            finally
            {
                if (texture != null)
                {
                    Destroy(texture);
                }
            }

            done(png, width, height);
        }

        // PNG로 바꾼다. maxBytes를 넘으면 가로세로를 반씩 줄여 다시 바꾸고, 끝내 넘으면 null을 돌려준다.
        private static byte[] EncodeWithinLimit(
            Texture2D texture,
            int maxBytes,
            out int width,
            out int height)
        {
            width = texture.width;
            height = texture.height;

            byte[] png = texture.EncodeToPNG();
            if (png == null || png.Length <= maxBytes)
            {
                return png;
            }

            Color32[] pixelArray = texture.GetPixels32();
            Texture2D smaller = null;

            try
            {
                while (png != null &&
                       png.Length > maxBytes &&
                       width > 1 &&
                       height > 1)
                {
                    pixelArray = HalveImage(
                        pixelArray,
                        width,
                        height);

                    width /= 2;
                    height /= 2;

                    if (smaller != null)
                    {
                        Destroy(smaller);
                    }

                    smaller = new Texture2D(
                        width,
                        height,
                        TextureFormat.RGB24,
                        false);

                    smaller.SetPixels32(pixelArray);
                    png = smaller.EncodeToPNG();
                }
            }
            finally
            {
                if (smaller != null)
                {
                    Destroy(smaller);
                }
            }

            return png != null && png.Length <= maxBytes
                ? png
                : null;
        }

        // 2x2 픽셀을 평균해 가로세로를 반으로 줄인다. 홀수 줄의 마지막 픽셀은 버린다.
        private static Color32[] HalveImage(
            Color32[] source,
            int width,
            int height)
        {
            int halfWidth = width / 2;
            int halfHeight = height / 2;
            var result = new Color32[halfWidth * halfHeight];

            for (int y = 0; y < halfHeight; y++)
            {
                int top = y * 2 * width;
                int bottom = top + width;
                int target = y * halfWidth;

                for (int x = 0; x < halfWidth; x++)
                {
                    int left = x * 2;
                    Color32 a = source[top + left];
                    Color32 b = source[top + left + 1];
                    Color32 c = source[bottom + left];
                    Color32 d = source[bottom + left + 1];

                    result[target + x] = new Color32(
                        (byte)((a.r + b.r + c.r + d.r + 2) >> 2),
                        (byte)((a.g + b.g + c.g + d.g + 2) >> 2),
                        (byte)((a.b + b.b + c.b + d.b + 2) >> 2),
                        255);
                }
            }

            return result;
        }

        private static DiagnosticsPayload ReadDiagnosticsPayload(
            string requestJson)
        {
            try
            {
                DiagnosticsRequest request =
                    JsonUtility.FromJson<DiagnosticsRequest>(
                        requestJson);

                return request?.payload ??
                       new DiagnosticsPayload();
            }
            catch (ArgumentException)
            {
                return new DiagnosticsPayload();
            }
        }

        private void SubscribeLogs()
        {
            if (!enableDiagnostics || logSubscribed)
            {
                return;
            }

            Application.logMessageReceivedThreaded +=
                OnLogMessageReceived;

            logSubscribed = true;
        }

        private void UnsubscribeLogs()
        {
            if (!logSubscribed)
            {
                return;
            }

            Application.logMessageReceivedThreaded -=
                OnLogMessageReceived;

            logSubscribed = false;
        }

        private void ResetLogBuffer()
        {
            lock (logGate)
            {
                logQueue.Clear();
                latestLogSequence = 0L;
            }
        }

        private void OnLogMessageReceived(
            string condition,
            string stackTrace,
            LogType type)
        {
            int capacity =
                Mathf.Clamp(
                    logCapacity,
                    16,
                    MaximumLogCapacity);

            var record = new LogRecord
            {
                TimestampUtc =
                    DateTime.UtcNow.ToString("O"),
                Level =
                    type.ToString().ToLowerInvariant(),
                Message =
                    Bound(
                        condition,
                        Math.Max(
                            128,
                            maxLogMessageCharacters)),
                StackTrace =
                    Bound(
                        stackTrace,
                        Math.Max(
                            128,
                            maxStackTraceCharacters))
            };

            lock (logGate)
            {
                record.Sequence = ++latestLogSequence;
                logQueue.Enqueue(record);

                while (logQueue.Count > capacity)
                {
                    logQueue.Dequeue();
                }
            }
        }

        private string GetSessionProductName()
        {
            return string.IsNullOrWhiteSpace(sessionProductName)
                ? Application.productName
                : sessionProductName.Trim();
        }

        private string GetTokenHeaderName()
        {
            return string.IsNullOrWhiteSpace(tokenHeaderName)
                ? TokenHeader
                : tokenHeaderName.Trim();
        }

        private static bool IsSystemCommand(string command)
        {
            return command == RuntimeStatusCommand ||
                   command == RuntimeBuildInfoCommand ||
                   command == RuntimeLogsReadCommand ||
                   command == RuntimeMetricsSnapshotCommand ||
                   command == RuntimeCaptureScreenshotCommand;
        }

        private static string NormalizePath(string value)
        {
            string path = string.IsNullOrWhiteSpace(value)
                ? DefaultRpcPath
                : value.Trim();

            return path.StartsWith("/", StringComparison.Ordinal)
                ? path
                : "/" + path;
        }

        private static string GetScriptingBackend()
        {
#if ENABLE_IL2CPP
            return "IL2CPP";
#elif ENABLE_MONO
            return "Mono";
#else
            return "Unknown";
#endif
        }

        private static string Bound(
            string value,
            int maximumCharacters)
        {
            value = value ?? string.Empty;

            if (value.Length <= maximumCharacters)
            {
                return value;
            }

            return value.Substring(0, maximumCharacters) +
                   "... (잘림)";
        }

        private static HttpReply ResultReply(
            RuntimeCommandResult result)
        {
            if (result == null)
            {
                return ErrorReply(
                    200,
                    "null_result",
                    "명령 결과가 없습니다.");
            }

            if (!result.Success)
            {
                return ErrorReply(
                    200,
                    result.Code,
                    result.Message);
            }

            string dataJson =
                string.IsNullOrWhiteSpace(result.DataJson)
                    ? "null"
                    : result.DataJson;

            return new HttpReply(
                200,
                $"{{\"ok\":true,\"result\":{dataJson}}}");
        }

        private static HttpReply ErrorReply(
            int statusCode,
            string code,
            string message)
        {
            return new HttpReply(
                statusCode,
                "{\"ok\":false,\"error\":{" +
                $"\"code\":\"{EscapeJsonString(code)}\"," +
                $"\"message\":\"{EscapeJsonString(message)}\"" +
                "}}");
        }

        private static string SerializeJsonValue(object value)
        {
            if (value == null)
            {
                return "null";
            }

            if (value is string text)
            {
                return $"\"{EscapeJsonString(text)}\"";
            }

            if (value is bool boolean)
            {
                return boolean ? "true" : "false";
            }

            if (value is char character)
            {
                return $"\"{EscapeJsonString(character.ToString())}\"";
            }

            Type type = value.GetType();
            if (type.IsEnum)
            {
                return $"\"{EscapeJsonString(value.ToString())}\"";
            }

            if (type.IsPrimitive || value is decimal)
            {
                return Convert.ToString(
                           value,
                           CultureInfo.InvariantCulture) ??
                       "null";
            }

            return JsonUtility.ToJson(value);
        }

        private static string EscapeJsonString(string value)
        {
            if (string.IsNullOrEmpty(value))
            {
                return string.Empty;
            }

            var builder =
                new StringBuilder(value.Length + 8);

            foreach (char character in value)
            {
                switch (character)
                {
                    case '"':
                        builder.Append("\\\"");
                        break;

                    case '\\':
                        builder.Append("\\\\");
                        break;

                    case '\b':
                        builder.Append("\\b");
                        break;

                    case '\f':
                        builder.Append("\\f");
                        break;

                    case '\n':
                        builder.Append("\\n");
                        break;

                    case '\r':
                        builder.Append("\\r");
                        break;

                    case '\t':
                        builder.Append("\\t");
                        break;

                    default:
                        if (char.IsControl(character))
                        {
                            builder.Append("\\u");
                            builder.Append(
                                ((int)character)
                                .ToString("x4"));
                        }
                        else
                        {
                            builder.Append(character);
                        }

                        break;
                }
            }

            return builder.ToString();
        }
    }
}
