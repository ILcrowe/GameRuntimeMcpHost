using System;
using System.Collections.Concurrent;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using UnityEngine;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// 플레이가 시작될 때 호스트 exe를 agent 방식으로 켜고, 끝날 때 끄는 선택적 구성 요소
    /// 브리지와 같은 게임 오브젝트에 배치
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(GameRuntimeAgentQueue))]
    public sealed class GameRuntimeAgentHost : MonoBehaviour
    {
        /// <summary>
        /// exe가 어떤 상태인지 나타냅니다.
        /// </summary>
        public enum HostState
        {
            /// <summary>
            /// 켜지 않았거나 이 구성 요소가 껐습니다.
            /// </summary>
            Off = 0,

            /// <summary>
            /// 브리지의 세션을 기다리거나, exe를 띄우고 게임에 붙기를 기다립니다.
            /// </summary>
            Starting = 1,

            /// <summary>
            /// exe가 게임에 붙어 맡긴 일을 나릅니다.
            /// </summary>
            Running = 2,

            /// <summary>
            /// 켜지 못했거나 exe가 스스로 끝났습니다. 까닭은 StateReason에 있습니다.
            /// </summary>
            Ended = 3,
        }

        /// <summary>
        /// 켜는 중: 브리지가 세션을 열기를 기다립니다.
        /// </summary>
        public const string WaitingForSessionReason = "waiting_for_session";

        /// <summary>
        /// 켜는 중: exe를 띄웠고 게임에 붙기를 기다립니다.
        /// </summary>
        public const string WaitingForAttachReason = "waiting_for_attach";

        /// <summary>
        /// 끝남: exe 경로에 파일이 없습니다.
        /// </summary>
        public const string HostMissingReason = "host_missing";

        /// <summary>
        /// 끝남: 설정 파일이 없습니다.
        /// </summary>
        public const string SettingsMissingReason = "settings_missing";

        /// <summary>
        /// 끝남: exe를 띄우지 못했습니다. 운영체제가 알린 까닭은 LastHostMessage에 있습니다.
        /// </summary>
        public const string StartFailedReason = "start_failed";

        /// <summary>
        /// 끝남: exe가 스스로 끝났습니다. 종료 코드는 ExitCode, 마지막 줄은 LastHostMessage에 있습니다.
        /// </summary>
        public const string ExitedReason = "exited";

        /// <summary>
        /// 끝남: 이 플랫폼에서는 exe를 켤 수 없습니다. exe는 Windows용입니다.
        /// </summary>
        public const string PlatformUnsupportedReason = "platform_unsupported";

        /// <summary>
        /// 종료 코드가 아직 없을 때의 값입니다.
        /// </summary>
        public const int NoExitCode = -1;

        private const string AttachedLine = "agent: attached";
        private const string DefaultStateFolderName = "game-runtime-agent";
        private const float SessionCheckSeconds = 0.2f;
        private const int ReaderJoinMilliseconds = 200;
        private const int KillWaitMilliseconds = 2000;

        [Header("에이전트 호스트")]
        [SerializeField] private bool startOnEnable = true;
        [Tooltip("호스트 exe의 경로입니다. 상대 경로는 편집기에서는 프로젝트 폴더, 빌드에서는 게임 실행 파일 폴더를 기준으로 읽습니다.")]
        [SerializeField] private string hostExecutablePath = "game-runtime-mcp-host.exe";
        [Tooltip("agent 설정 파일(JSON)의 경로입니다. 상대 경로의 기준은 exe 경로와 같습니다.")]
        [SerializeField] private string settingsFilePath = "agent-settings.json";
        [Tooltip("대화 기록과 AI 프로그램의 작업 폴더를 두는 곳입니다. 비우면 persistentDataPath 아래 game-runtime-agent를 씁니다. 상대 경로는 persistentDataPath를 기준으로 읽습니다.")]
        [SerializeField] private string stateFolderPath = "";
        [Tooltip("끌 때 exe가 스스로 끝나기를 기다리는 시간입니다. 지나면 끝냅니다.")]
        [SerializeField, Min(0f)] private float stopWaitSeconds = 3f;

        [Header("상태 (실행 중 표시, 고쳐도 반영되지 않음)")]
        [SerializeField] private HostState state = HostState.Off;
        [SerializeField] private string stateReason = "";
        [SerializeField] private int exitCode = NoExitCode;
        [SerializeField] private string lastHostMessage = "";

        private HostProcess process;
        private string launchedSessionPath = string.Empty;
        private float nextSessionCheck;

        /// <summary>
        /// 지금 켜져 있는 구성 요소입니다. 없으면 null입니다.
        /// </summary>
        public static GameRuntimeAgentHost Instance { get; private set; }

        /// <summary>
        /// 상태나 까닭이 바뀔 때 메인 스레드에서 불립니다.
        /// </summary>
        public event Action<GameRuntimeAgentHost> StateChanged;

        /// <summary>
        /// exe의 지금 상태입니다.
        /// </summary>
        public HostState State => state;

        /// <summary>
        /// 지금 상태의 까닭입니다. 이 클래스의 Reason 상수 가운데 하나이거나 빈 글입니다.
        /// </summary>
        public string StateReason => stateReason;

        /// <summary>
        /// exe가 스스로 끝났을 때의 종료 코드입니다. 없으면 NoExitCode입니다.
        /// 0 게임 세션이 끝남, 1 시작하지 못함(설정·세션), 2 인자가 틀림, 3 같은 상태 폴더로 이미 도는 중.
        /// </summary>
        public int ExitCode => exitCode;

        /// <summary>
        /// exe가 마지막으로 알린 한 줄입니다. 요청 내용은 들어 있지 않습니다.
        /// </summary>
        public string LastHostMessage => lastHostMessage;

        /// <summary>
        /// 떠 있는 exe의 프로세스 번호입니다. 없으면 0입니다.
        /// </summary>
        public int HostProcessId => process != null ? process.ProcessId : 0;

        /// <summary>
        /// 구성 요소가 켜질 때 exe도 켤지 정합니다. 끄면 Restart를 부를 때 켭니다.
        /// </summary>
        public bool StartOnEnable
        {
            get => startOnEnable;
            set => startOnEnable = value;
        }

        /// <summary>
        /// 호스트 exe의 경로입니다. 다음에 켤 때부터 적용됩니다.
        /// </summary>
        public string HostExecutablePath
        {
            get => hostExecutablePath;
            set => hostExecutablePath = value ?? string.Empty;
        }

        /// <summary>
        /// agent 설정 파일의 경로입니다. 다음에 켤 때부터 적용됩니다.
        /// </summary>
        public string SettingsFilePath
        {
            get => settingsFilePath;
            set => settingsFilePath = value ?? string.Empty;
        }

        /// <summary>
        /// 대화 기록과 AI 프로그램의 작업 폴더를 두는 곳입니다. 다음에 켤 때부터 적용됩니다.
        /// </summary>
        public string StateFolderPath
        {
            get => stateFolderPath;
            set => stateFolderPath = value ?? string.Empty;
        }

        /// <summary>
        /// 끌 때 exe가 스스로 끝나기를 기다리는 시간(초)입니다.
        /// </summary>
        public float StopWaitSeconds
        {
            get => stopWaitSeconds;
            set => stopWaitSeconds = Mathf.Max(0f, value);
        }

        /// <summary>
        /// 상대 경로의 기준 폴더입니다. 편집기에서는 프로젝트 폴더, 빌드에서는 게임 실행 파일 폴더입니다.
        /// </summary>
        public static string BaseFolder =>
            Path.GetDirectoryName(Path.GetFullPath(Application.dataPath));

        /// <summary>
        /// 실제로 쓰는 exe 경로입니다.
        /// </summary>
        public string ResolvedHostExecutablePath =>
            ResolvePath(hostExecutablePath, BaseFolder);

        /// <summary>
        /// 실제로 쓰는 설정 파일 경로입니다.
        /// </summary>
        public string ResolvedSettingsFilePath =>
            ResolvePath(settingsFilePath, BaseFolder);

        /// <summary>
        /// 실제로 쓰는 상태 폴더 경로입니다.
        /// </summary>
        public string ResolvedStateFolderPath =>
            string.IsNullOrWhiteSpace(stateFolderPath)
                ? Path.Combine(Application.persistentDataPath, DefaultStateFolderName)
                : ResolvePath(stateFolderPath, Application.persistentDataPath);

        private void OnEnable()
        {
            if (!Application.isPlaying)
            {
                return;
            }

            if (Instance != null && Instance != this)
            {
                Debug.LogWarning(
                    "[GameRuntimeAgentHost] 이미 켜진 구성 요소가 있어 이 구성 요소는 exe를 켜지 않습니다.",
                    this);
                return;
            }

            Instance = this;
            if (startOnEnable)
            {
                Begin();
            }
        }

        private void OnDisable()
        {
            if (Instance != this)
            {
                return;
            }

            StopHost();
            SetState(HostState.Off, string.Empty);
            Instance = null;
        }

        private void Update()
        {
            if (Instance != this)
            {
                return;
            }

            if (process == null)
            {
                if (state == HostState.Starting &&
                    Time.unscaledTime >= nextSessionCheck)
                {
                    nextSessionCheck = Time.unscaledTime + SessionCheckSeconds;
                    TryLaunch();
                }

                return;
            }

            DrainHostLines();
            if (!process.HasExited(out int code))
            {
                return;
            }

            // 끝난 뒤에 남은 줄까지 읽어야 마지막 줄이 끝난 까닭을 담는다.
            process.JoinReader(ReaderJoinMilliseconds);
            DrainHostLines();
            process.Dispose();
            process = null;
            exitCode = code;
            SetState(HostState.Ended, ExitedReason);
        }

        /// <summary>
        /// exe를 끄고 다시 켭니다. 꺼져 있거나 끝난 상태에서도 켭니다. Unity 메인 스레드에서 부릅니다.
        /// 이 구성 요소는 exe를 스스로 다시 켜지 않으므로, 끝난 뒤에 다시 켤지는 게임이 정해 이것을 부릅니다.
        /// </summary>
        /// <returns>켜기 시작했으면 true입니다. 구성 요소가 꺼져 있거나 플레이 중이 아니면 false입니다.</returns>
        public bool Restart()
        {
            if (!Application.isPlaying ||
                !isActiveAndEnabled ||
                Instance != this)
            {
                return false;
            }

            StopHost();
            Begin();
            return true;
        }

        /// <summary>
        /// exe를 끕니다. 구성 요소는 켜진 채로 두고 상태만 꺼짐이 됩니다. 다시 켜려면 Restart를 부릅니다.
        /// </summary>
        public void StopHostProcess()
        {
            if (Instance != this)
            {
                return;
            }

            StopHost();
            SetState(HostState.Off, string.Empty);
        }

        private void Begin()
        {
            exitCode = NoExitCode;
            lastHostMessage = string.Empty;
            launchedSessionPath = string.Empty;
            nextSessionCheck = 0f;
            SetState(HostState.Starting, WaitingForSessionReason);
        }

        private void TryLaunch()
        {
            // 대기 목록과 같은 브리지에 붙는다. 이 오브젝트의 브리지가 쓰이는 브리지가 아니면 기다린다.
            GameRuntimeMcpBridge bridge = GetComponent<GameRuntimeMcpBridge>();
            if (bridge == null ||
                bridge != GameRuntimeMcpBridge.Instance ||
                !bridge.IsListenerRunning ||
                string.IsNullOrEmpty(bridge.SessionPath) ||
                !File.Exists(bridge.SessionPath))
            {
                return;
            }

            if (!HostProcess.Supported)
            {
                SetState(HostState.Ended, PlatformUnsupportedReason);
                return;
            }

            string executablePath = ResolvedHostExecutablePath;
            if (!File.Exists(executablePath))
            {
                SetState(HostState.Ended, HostMissingReason);
                return;
            }

            string settingsPath = ResolvedSettingsFilePath;
            if (!File.Exists(settingsPath))
            {
                SetState(HostState.Ended, SettingsMissingReason);
                return;
            }

            string stateFolder = ResolvedStateFolderPath;
            string commandLine = BuildCommandLine(
                executablePath,
                bridge.SessionPath,
                settingsPath,
                stateFolder);
            string error;
            try
            {
                Directory.CreateDirectory(stateFolder);
                process = HostProcess.Start(executablePath, commandLine, stateFolder, out error);
            }
            catch (Exception exception)
            {
                process = null;
                error = exception.Message;
            }

            if (process == null)
            {
                lastHostMessage = error ?? string.Empty;
                SetState(HostState.Ended, StartFailedReason);
                return;
            }

            launchedSessionPath = bridge.SessionPath;
            SetState(HostState.Starting, WaitingForAttachReason);
        }

        private void DrainHostLines()
        {
            while (process.TryReadLine(out string line))
            {
                if (line.Length == 0)
                {
                    continue;
                }

                lastHostMessage = line;
                if (state == HostState.Starting &&
                    string.Equals(line, AttachedLine, StringComparison.Ordinal))
                {
                    SetState(HostState.Running, string.Empty);
                }
            }
        }

        private void StopHost()
        {
            if (process == null)
            {
                return;
            }

            if (!process.HasExited(out _))
            {
                // exe는 세션 파일이 사라지면 스스로 끝난다. 세션이 아직 열려 있으면 기다려도 끝나지 않으므로 바로 끝낸다.
                bool sessionClosed =
                    string.IsNullOrEmpty(launchedSessionPath) ||
                    !File.Exists(launchedSessionPath);
                int waitMilliseconds = Mathf.RoundToInt(Mathf.Max(0f, stopWaitSeconds) * 1000f);
                if (!sessionClosed ||
                    !process.WaitForExit(waitMilliseconds))
                {
                    process.Kill(KillWaitMilliseconds);
                }
            }

            process.Dispose();
            process = null;
            launchedSessionPath = string.Empty;
        }

        private void SetState(HostState nextState, string nextReason)
        {
            if (state == nextState &&
                string.Equals(stateReason, nextReason, StringComparison.Ordinal))
            {
                return;
            }

            state = nextState;
            stateReason = nextReason;
            StateChanged?.Invoke(this);
        }

        /// <summary>
        /// 경로를 절대 경로로 바꿉니다. 상대 경로는 기준 폴더에서 읽습니다.
        /// </summary>
        public static string ResolvePath(string path, string baseFolder)
        {
            string trimmed = (path ?? string.Empty).Trim();
            if (trimmed.Length == 0)
            {
                return string.Empty;
            }

            return Path.IsPathRooted(trimmed)
                ? Path.GetFullPath(trimmed)
                : Path.GetFullPath(Path.Combine(baseFolder ?? string.Empty, trimmed));
        }

        /// <summary>
        /// exe에 넘기는 명령줄입니다. 인자는 agent, --session-file, --agent-file, --state-root 넷입니다.
        /// </summary>
        public static string BuildCommandLine(
            string executablePath,
            string sessionFilePath,
            string settingsFilePath,
            string stateFolderPath)
        {
            var builder = new StringBuilder();
            builder.Append(QuoteArgument(executablePath));
            builder.Append(" agent --session-file ");
            builder.Append(QuoteArgument(sessionFilePath));
            builder.Append(" --agent-file ");
            builder.Append(QuoteArgument(settingsFilePath));
            builder.Append(" --state-root ");
            builder.Append(QuoteArgument(stateFolderPath));
            return builder.ToString();
        }

        // Windows 프로그램이 명령줄을 인자로 나누는 규칙에 맞춰 인자 하나를 감싼다.
        // 따옴표 앞의 역슬래시는 두 배로, 따옴표는 역슬래시를 붙여 적는다.
        private static string QuoteArgument(string value)
        {
            value = value ?? string.Empty;
            var builder = new StringBuilder(value.Length + 2);
            builder.Append('"');
            int backslashCount = 0;
            for (int index = 0; index < value.Length; index++)
            {
                char character = value[index];
                if (character == '\\')
                {
                    backslashCount++;
                    continue;
                }

                if (character == '"')
                {
                    builder.Append('\\', backslashCount * 2 + 1);
                }
                else
                {
                    builder.Append('\\', backslashCount);
                }

                builder.Append(character);
                backslashCount = 0;
            }

            builder.Append('\\', backslashCount * 2);
            builder.Append('"');
            return builder.ToString();
        }

        /// <summary>
        /// 창 없이 띄운 exe 하나입니다. IL2CPP에서도 돌도록 System.Diagnostics.Process를 쓰지 않고 Windows 함수를 직접 부릅니다.
        /// exe에는 빈 입력, 버리는 출력, 이 구성 요소가 읽는 알림 통로 셋만 물려줍니다. 게임이 연 다른 손잡이는 물려주지 않습니다.
        /// </summary>
        private sealed class HostProcess : IDisposable
        {
            private readonly ConcurrentQueue<string> lineQueue = new ConcurrentQueue<string>();

            public int ProcessId { get; private set; }

#if UNITY_EDITOR_WIN || UNITY_STANDALONE_WIN
            public static readonly bool Supported = true;

            private const int MaxQueuedLines = 256;
            private const int MaxLineCharacters = 2000;
            private const int ReadIdleMilliseconds = 20;

            private IntPtr processHandle;
            private IntPtr readHandle;
            private Thread readerThread;
            private volatile bool stopReading;

            private const uint GenericRead = 0x80000000;
            private const uint GenericWrite = 0x40000000;
            private const uint FileShareReadWrite = 0x00000003;
            private const uint OpenExisting = 3;
            private const uint HandleFlagInherit = 0x00000001;
            private const uint CreateNoWindow = 0x08000000;
            private const uint ExtendedStartupInfoPresent = 0x00080000;
            private const int StartfUseStdHandles = 0x00000100;
            private const int ProcThreadAttributeHandleList = 0x00020002;
            private const uint WaitObject0 = 0;
            private const uint Infinite = 0xFFFFFFFF;
            private static readonly IntPtr InvalidHandle = new IntPtr(-1);

            [StructLayout(LayoutKind.Sequential)]
            private struct SecurityAttributes
            {
                public int nLength;
                public IntPtr lpSecurityDescriptor;
                public int bInheritHandle;
            }

            [StructLayout(LayoutKind.Sequential)]
            private struct StartupInfo
            {
                public int cb;
                public IntPtr lpReserved;
                public IntPtr lpDesktop;
                public IntPtr lpTitle;
                public int dwX;
                public int dwY;
                public int dwXSize;
                public int dwYSize;
                public int dwXCountChars;
                public int dwYCountChars;
                public int dwFillAttribute;
                public int dwFlags;
                public short wShowWindow;
                public short cbReserved2;
                public IntPtr lpReserved2;
                public IntPtr hStdInput;
                public IntPtr hStdOutput;
                public IntPtr hStdError;
            }

            [StructLayout(LayoutKind.Sequential)]
            private struct StartupInfoEx
            {
                public StartupInfo StartupInfo;
                public IntPtr lpAttributeList;
            }

            [StructLayout(LayoutKind.Sequential)]
            private struct ProcessInformation
            {
                public IntPtr hProcess;
                public IntPtr hThread;
                public int dwProcessId;
                public int dwThreadId;
            }

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool CreatePipe(
                out IntPtr readPipe,
                out IntPtr writePipe,
                ref SecurityAttributes pipeAttributes,
                int size);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);

            [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
            private static extern IntPtr CreateFileW(
                [MarshalAs(UnmanagedType.LPWStr)] string fileName,
                uint desiredAccess,
                uint shareMode,
                ref SecurityAttributes securityAttributes,
                uint creationDisposition,
                uint flagsAndAttributes,
                IntPtr templateFile);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool InitializeProcThreadAttributeList(
                IntPtr attributeList,
                int attributeCount,
                int flags,
                ref IntPtr size);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool UpdateProcThreadAttribute(
                IntPtr attributeList,
                uint flags,
                IntPtr attribute,
                IntPtr value,
                IntPtr size,
                IntPtr previousValue,
                IntPtr returnSize);

            [DllImport("kernel32.dll")]
            private static extern void DeleteProcThreadAttributeList(IntPtr attributeList);

            [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool CreateProcessW(
                [MarshalAs(UnmanagedType.LPWStr)] string applicationName,
                IntPtr commandLine,
                IntPtr processAttributes,
                IntPtr threadAttributes,
                [MarshalAs(UnmanagedType.Bool)] bool inheritHandles,
                uint creationFlags,
                IntPtr environment,
                [MarshalAs(UnmanagedType.LPWStr)] string currentDirectory,
                ref StartupInfoEx startupInfo,
                out ProcessInformation processInformation);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool ReadFile(
                IntPtr file,
                [Out] byte[] buffer,
                int bytesToRead,
                out int bytesRead,
                IntPtr overlapped);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool PeekNamedPipe(
                IntPtr pipe,
                IntPtr buffer,
                int bufferSize,
                IntPtr bytesRead,
                out int totalBytesAvailable,
                IntPtr bytesLeftThisMessage);

            [DllImport("kernel32.dll", SetLastError = true)]
            private static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool GetExitCodeProcess(IntPtr process, out uint exitCode);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool TerminateProcess(IntPtr process, uint exitCode);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            private static extern bool CloseHandle(IntPtr handle);

            /// <summary>
            /// exe를 띄웁니다. 못 띄우면 null을 돌려주고 까닭을 error에 적습니다.
            /// </summary>
            public static HostProcess Start(
                string executablePath,
                string commandLine,
                string workingFolder,
                out string error)
            {
                error = string.Empty;
                var inheritable = new SecurityAttributes
                {
                    nLength = Marshal.SizeOf(typeof(SecurityAttributes)),
                    lpSecurityDescriptor = IntPtr.Zero,
                    bInheritHandle = 1,
                };

                IntPtr nullHandle = InvalidHandle;
                IntPtr readPipe = IntPtr.Zero;
                IntPtr writePipe = IntPtr.Zero;
                IntPtr attributeList = IntPtr.Zero;
                IntPtr handleArray = IntPtr.Zero;
                IntPtr commandLinePointer = IntPtr.Zero;
                bool attributeListReady = false;
                try
                {
                    nullHandle = CreateFileW(
                        "NUL",
                        GenericRead | GenericWrite,
                        FileShareReadWrite,
                        ref inheritable,
                        OpenExisting,
                        0,
                        IntPtr.Zero);
                    if (nullHandle == InvalidHandle)
                    {
                        error = Failure("CreateFile(NUL)");
                        return null;
                    }

                    if (!CreatePipe(out readPipe, out writePipe, ref inheritable, 0))
                    {
                        readPipe = IntPtr.Zero;
                        writePipe = IntPtr.Zero;
                        error = Failure("CreatePipe");
                        return null;
                    }

                    // 읽는 쪽은 이 프로세스만 쓴다.
                    if (!SetHandleInformation(readPipe, HandleFlagInherit, 0))
                    {
                        error = Failure("SetHandleInformation");
                        return null;
                    }

                    IntPtr listSize = IntPtr.Zero;
                    InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref listSize);
                    if (listSize == IntPtr.Zero)
                    {
                        error = Failure("InitializeProcThreadAttributeList");
                        return null;
                    }

                    attributeList = Marshal.AllocHGlobal(listSize);
                    if (!InitializeProcThreadAttributeList(attributeList, 1, 0, ref listSize))
                    {
                        error = Failure("InitializeProcThreadAttributeList");
                        return null;
                    }

                    attributeListReady = true;
                    handleArray = Marshal.AllocHGlobal(IntPtr.Size * 2);
                    Marshal.WriteIntPtr(handleArray, 0, nullHandle);
                    Marshal.WriteIntPtr(handleArray, IntPtr.Size, writePipe);
                    if (!UpdateProcThreadAttribute(
                            attributeList,
                            0,
                            new IntPtr(ProcThreadAttributeHandleList),
                            handleArray,
                            new IntPtr(IntPtr.Size * 2),
                            IntPtr.Zero,
                            IntPtr.Zero))
                    {
                        error = Failure("UpdateProcThreadAttribute");
                        return null;
                    }

                    var startupInfo = new StartupInfoEx();
                    startupInfo.StartupInfo.cb = Marshal.SizeOf(typeof(StartupInfoEx));
                    startupInfo.StartupInfo.dwFlags = StartfUseStdHandles;
                    startupInfo.StartupInfo.hStdInput = nullHandle;
                    startupInfo.StartupInfo.hStdOutput = nullHandle;
                    startupInfo.StartupInfo.hStdError = writePipe;
                    startupInfo.lpAttributeList = attributeList;

                    // CreateProcessW는 명령줄 버퍼를 고칠 수 있으므로 고칠 수 있는 메모리에 복사해 넘긴다.
                    commandLinePointer = Marshal.StringToHGlobalUni(commandLine);
                    if (!CreateProcessW(
                            executablePath,
                            commandLinePointer,
                            IntPtr.Zero,
                            IntPtr.Zero,
                            true,
                            CreateNoWindow | ExtendedStartupInfoPresent,
                            IntPtr.Zero,
                            workingFolder,
                            ref startupInfo,
                            out ProcessInformation information))
                    {
                        error = Failure("CreateProcess");
                        return null;
                    }

                    CloseHandle(information.hThread);
                    var started = new HostProcess
                    {
                        processHandle = information.hProcess,
                        readHandle = readPipe,
                        ProcessId = information.dwProcessId,
                    };
                    readPipe = IntPtr.Zero;
                    started.readerThread = new Thread(started.ReadLines)
                    {
                        IsBackground = true,
                        Name = "GameRuntimeAgentHost stderr",
                    };
                    started.readerThread.Start();
                    return started;
                }
                finally
                {
                    if (commandLinePointer != IntPtr.Zero)
                    {
                        Marshal.FreeHGlobal(commandLinePointer);
                    }

                    if (attributeListReady)
                    {
                        DeleteProcThreadAttributeList(attributeList);
                    }

                    if (attributeList != IntPtr.Zero)
                    {
                        Marshal.FreeHGlobal(attributeList);
                    }

                    if (handleArray != IntPtr.Zero)
                    {
                        Marshal.FreeHGlobal(handleArray);
                    }

                    // 쓰는 쪽과 빈 입출력은 exe가 물려받았다. 이 프로세스의 사본은 닫아야 exe가 끝날 때 읽기가 끝난다.
                    if (writePipe != IntPtr.Zero)
                    {
                        CloseHandle(writePipe);
                    }

                    if (readPipe != IntPtr.Zero)
                    {
                        CloseHandle(readPipe);
                    }

                    if (nullHandle != InvalidHandle)
                    {
                        CloseHandle(nullHandle);
                    }
                }
            }

            private static string Failure(string step)
            {
                int code = Marshal.GetLastWin32Error();
                return $"{step} failed: {new System.ComponentModel.Win32Exception(code).Message} ({code})";
            }

            // 알림 통로를 읽는다. 읽을 것이 있을 때만 읽으므로 멈추라는 표시를 늦지 않게 본다.
            // exe와 exe가 띄운 프로그램이 모두 통로를 놓으면 스스로 끝난다.
            private void ReadLines()
            {
                var buffer = new byte[4096];
                var characters = new char[4096];
                Decoder decoder = Encoding.UTF8.GetDecoder();
                var line = new StringBuilder();
                try
                {
                    while (!stopReading)
                    {
                        if (!PeekNamedPipe(
                                readHandle,
                                IntPtr.Zero,
                                0,
                                IntPtr.Zero,
                                out int available,
                                IntPtr.Zero))
                        {
                            break;
                        }

                        if (available <= 0)
                        {
                            Thread.Sleep(ReadIdleMilliseconds);
                            continue;
                        }

                        int wanted = Math.Min(available, buffer.Length);
                        if (!ReadFile(readHandle, buffer, wanted, out int count, IntPtr.Zero) ||
                            count <= 0)
                        {
                            break;
                        }

                        int characterCount = decoder.GetChars(buffer, 0, count, characters, 0);
                        for (int index = 0; index < characterCount; index++)
                        {
                            char character = characters[index];
                            if (character == '\n')
                            {
                                Enqueue(line);
                                continue;
                            }

                            if (character != '\r' &&
                                line.Length < MaxLineCharacters)
                            {
                                line.Append(character);
                            }
                        }
                    }

                    if (line.Length > 0)
                    {
                        Enqueue(line);
                    }
                }
                finally
                {
                    CloseHandle(readHandle);
                }
            }

            private void Enqueue(StringBuilder line)
            {
                lineQueue.Enqueue(line.ToString());
                line.Length = 0;
                while (lineQueue.Count > MaxQueuedLines)
                {
                    lineQueue.TryDequeue(out _);
                }
            }

            public bool HasExited(out int exitCode)
            {
                exitCode = NoExitCode;
                if (processHandle == IntPtr.Zero)
                {
                    return true;
                }

                if (WaitForSingleObject(processHandle, 0) != WaitObject0)
                {
                    return false;
                }

                if (GetExitCodeProcess(processHandle, out uint code))
                {
                    exitCode = unchecked((int)code);
                }

                return true;
            }

            public bool WaitForExit(int milliseconds)
            {
                return processHandle == IntPtr.Zero ||
                       WaitForSingleObject(processHandle, (uint)Math.Max(0, milliseconds)) == WaitObject0;
            }

            public void Kill(int waitMilliseconds)
            {
                if (processHandle == IntPtr.Zero)
                {
                    return;
                }

                TerminateProcess(processHandle, 1);
                WaitForSingleObject(processHandle, (uint)Math.Max(0, waitMilliseconds));
            }

            public void JoinReader(int milliseconds)
            {
                Thread thread = readerThread;
                if (thread != null &&
                    thread.IsAlive)
                {
                    thread.Join(Math.Max(0, milliseconds));
                }
            }

            public void Dispose()
            {
                // exe가 띄운 프로그램이 알림 통로를 쥔 채 남아 있어도 읽는 스레드는 여기서 끝난다.
                stopReading = true;

                if (processHandle != IntPtr.Zero)
                {
                    CloseHandle(processHandle);
                    processHandle = IntPtr.Zero;
                }
            }
#else
            public static readonly bool Supported = false;

            public static HostProcess Start(
                string executablePath,
                string commandLine,
                string workingFolder,
                out string error)
            {
                error = "The host executable runs on Windows only.";
                return null;
            }

            public bool HasExited(out int exitCode)
            {
                exitCode = NoExitCode;
                return true;
            }

            public bool WaitForExit(int milliseconds)
            {
                return true;
            }

            public void Kill(int waitMilliseconds)
            {
            }

            public void JoinReader(int milliseconds)
            {
            }

            public void Dispose()
            {
            }
#endif

            public bool TryReadLine(out string line)
            {
                return lineQueue.TryDequeue(out line);
            }
        }
    }
}
