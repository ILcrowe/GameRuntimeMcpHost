using System;
using UnityEngine;
using UnityEngine.UIElements;
using HostState = lLCroweTool.GameRuntimeMcpHost.GameRuntimeAgentHost.HostState;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// 게임 안에서 AI 프로그램과 모델을 고르고 호스트 exe를 켜고 끄는 견본 화면
    /// UIDocument와 같은 게임 오브젝트에 두고, 화면 구조는 GameRuntimeAgentPanel.uxml에서 읽음
    /// 고른 값은 대기 목록(GameRuntimeAgentQueue)의 DefaultProvider와 DefaultModel에 적어, 옵션을 적지 않은 일에 붙게 함
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(UIDocument))]
    public sealed class GameRuntimeAgentPanel : MonoBehaviour
    {
        /// <summary>
        /// 화면에서 패널을 놓는 구석입니다.
        /// </summary>
        public enum Corner
        {
            TopRight = 0,
            TopLeft = 1,
            BottomRight = 2,
            BottomLeft = 3
        }

        /// <summary>
        /// 고르는 단추의 차례와 같은 AI 프로그램 이름입니다. 첫 칸의 빈 이름은 설정 파일을 따르는 것입니다.
        /// </summary>
        private static readonly string[] ProviderNames = { "", "codex", "grok", "claude", "antigravity" };
        private static readonly string[] ProviderLabels = { "Default", "Codex", "Grok", "Claude", "Antigravity" };
        private static readonly string[] CornerClasses =
        {
            "agent-root--top-right",
            "agent-root--top-left",
            "agent-root--bottom-right",
            "agent-root--bottom-left"
        };

        private const int FollowSettings = 0;
        private const string HiddenClass = "agent-hidden";
        private const string RootHiddenClass = "agent-root--hidden";
        private const string SelectedClass = "agent-choice--selected";
        private const string ProblemNoteClass = "agent-note--problem";
        private const string ProblemLabelClass = "agent-group__label--problem";
        private const string ProblemInputClass = "agent-input--problem";
        private const string ProblemChipClass = "agent-chip--problem";
        private const string QuietStateClass = "agent-status__state--quiet";
        private const string ProblemStateClass = "agent-status__state--problem";
        private const string ReadyMarkClass = "agent-mark--ready";
        private const string StartingMarkClass = "agent-mark--starting";
        private const string BusyMarkClass = "agent-mark--busy";
        private const string ProblemMarkClass = "agent-mark--problem";

        [Serializable]
        private sealed class ReplyMeta
        {
            public string provider = string.Empty;
            public string model = string.Empty;
            public string confirmedModel = string.Empty;
        }

        [Tooltip("상태를 보이고 켜고 끌 호스트입니다. 비우면 씬에서 켜져 있는 GameRuntimeAgentHost를 찾아 씁니다.")]
        [SerializeField] private GameRuntimeAgentHost host;
        [Tooltip("켜면 펼친 모습으로 시작합니다. 끄면 구석의 작은 단추로 시작하고, 누르면 펼쳐집니다.")]
        [SerializeField] private bool expandedOnStart = false;
        [SerializeField] private Corner corner = Corner.TopRight;
        [Tooltip("고른 AI 프로그램과 모델을 PlayerPrefs에 적어 다음 실행에도 씁니다.")]
        [SerializeField] private bool rememberSelection = true;
        [Tooltip("PlayerPrefs에 적을 때 이름 앞에 붙이는 글입니다.")]
        [SerializeField] private string preferenceKey = "GameRuntimeAgentPanel";

        private readonly Button[] providerButtons = new Button[ProviderNames.Length];
        private readonly string[] modelOverrides = new string[ProviderNames.Length];

        private VisualElement root;
        private Button chip;
        private VisualElement chipMark;
        private Label chipLabel;
        private VisualElement card;
        private Button collapseButton;
        private VisualElement stateMark;
        private Label stateLabel;
        private Label stateDetail;
        private Label hostLine;
        private Label providerNote;
        private TextField modelField;
        private Label modelNote;
        private VisualElement lastGroup;
        private Label lastTitle;
        private Label lastDetail;
        private Button startButton;
        private Button stopButton;

        private GameRuntimeAgentHost boundHost;
        private GameRuntimeAgentQueue boundQueue;
        private GameRuntimeAgentSettingsFile.Summary settings;
        private int selectedIndex = FollowSettings;
        private int shownPendingCount = -1;
        private bool expanded;
        private bool visible = true;
        private bool modelTextInvalid;
        private bool hasLastReply;
        private bool lastReplyFailed;
        private bool hostProblem;

        /// <summary>
        /// 패널이 펼쳐져 있는지 나타냅니다. false면 구석의 작은 단추만 보입니다.
        /// </summary>
        public bool IsExpanded
        {
            get => expanded;
            set
            {
                expanded = value;
                RefreshVisibility();
            }
        }

        /// <summary>
        /// 패널을 화면에 보일지 정합니다. false면 작은 단추까지 모두 숨기고 포인터도 막지 않습니다.
        /// </summary>
        public bool IsVisible
        {
            get => visible;
            set
            {
                visible = value;
                RefreshVisibility();
            }
        }

        /// <summary>
        /// 켜질 때 펼친 모습으로 시작할지 정합니다. 켜지기 전에 바꿉니다.
        /// </summary>
        public bool ExpandedOnStart
        {
            get => expandedOnStart;
            set => expandedOnStart = value;
        }

        /// <summary>
        /// 고른 AI 프로그램과 모델을 PlayerPrefs에 적어 다음 실행에도 쓸지 정합니다. 켜지기 전에 바꿉니다.
        /// </summary>
        public bool RememberSelection
        {
            get => rememberSelection;
            set => rememberSelection = value;
        }

        /// <summary>
        /// PlayerPrefs에 적을 때 이름 앞에 붙이는 글입니다. 켜지기 전에 바꿉니다.
        /// </summary>
        public string PreferenceKey
        {
            get => preferenceKey;
            set => preferenceKey = string.IsNullOrEmpty(value) ? "GameRuntimeAgentPanel" : value;
        }

        /// <summary>
        /// 지금 고른 AI 프로그램 이름입니다. 설정 파일을 따르는 중이면 빈 문자열입니다.
        /// </summary>
        public string SelectedProvider => ProviderNames[selectedIndex];

        /// <summary>
        /// 패널이 보고 있는 호스트입니다. 없으면 null입니다.
        /// </summary>
        public GameRuntimeAgentHost Host => boundHost;

        private void OnEnable()
        {
            root = GetComponent<UIDocument>().rootVisualElement;
            if (root == null || !CacheElements())
            {
                Debug.LogWarning(
                    "[GameRuntimeAgentPanel] UIDocument에 GameRuntimeAgentPanel.uxml이 없어 화면을 만들지 못했습니다.",
                    this);
                root = null;
                return;
            }

            for (int index = 0; index < modelOverrides.Length; index++)
            {
                modelOverrides[index] = string.Empty;
            }

            chip.RegisterCallback<ClickEvent>(OnChipClicked);
            collapseButton.RegisterCallback<ClickEvent>(OnCollapseClicked);
            startButton.RegisterCallback<ClickEvent>(OnStartClicked);
            stopButton.RegisterCallback<ClickEvent>(OnStopClicked);
            modelField.RegisterCallback<InputEvent>(OnModelTyped);
            modelField.RegisterValueChangedCallback(OnModelCommitted);
            for (int index = 0; index < providerButtons.Length; index++)
            {
                providerButtons[index].RegisterCallback<ClickEvent>(OnProviderClicked);
            }

            card.RegisterCallback<PointerDownEvent>(OnCardPressed);
            card.RegisterCallback<PointerUpEvent>(OnCardReleased);
            card.RegisterCallback<PointerCancelEvent>(OnCardPressCancelled);

            for (int index = 0; index < CornerClasses.Length; index++)
            {
                root.EnableInClassList(CornerClasses[index], index == (int)corner);
            }

            expanded = expandedOnStart;
            hasLastReply = false;
            lastReplyFailed = false;
            shownPendingCount = -1;
            LoadPreference();
            Rebind();
            RefreshAll();
        }

        private void OnDisable()
        {
            Unbind();
            if (root == null)
            {
                return;
            }

            chip.UnregisterCallback<ClickEvent>(OnChipClicked);
            collapseButton.UnregisterCallback<ClickEvent>(OnCollapseClicked);
            startButton.UnregisterCallback<ClickEvent>(OnStartClicked);
            stopButton.UnregisterCallback<ClickEvent>(OnStopClicked);
            modelField.UnregisterCallback<InputEvent>(OnModelTyped);
            modelField.UnregisterValueChangedCallback(OnModelCommitted);
            for (int index = 0; index < providerButtons.Length; index++)
            {
                providerButtons[index].UnregisterCallback<ClickEvent>(OnProviderClicked);
            }

            card.UnregisterCallback<PointerDownEvent>(OnCardPressed);
            card.UnregisterCallback<PointerUpEvent>(OnCardReleased);
            card.UnregisterCallback<PointerCancelEvent>(OnCardPressCancelled);
            root = null;
        }

        private void Update()
        {
            if (root == null)
            {
                return;
            }

            // 호스트와 대기 목록은 이 패널보다 늦게 켜지거나 바뀔 수 있음
            if (ResolveHost() != boundHost || ResolveQueue() != boundQueue)
            {
                Rebind();
                RefreshAll();
                return;
            }

            int pendingCount = boundQueue != null ? boundQueue.PendingCount : 0;
            if (pendingCount != shownPendingCount)
            {
                RefreshState();
            }
        }

        /// <summary>
        /// 그 화면 좌표의 포인터 입력을 이 패널이 가져가는지 봅니다. 게임이 월드 클릭을 처리하기 전에 물어, true면 월드 입력을 건너뜁니다.
        /// 보이는 판이나 작은 단추 위에 있을 때, 그리고 그 위에서 누르기 시작한 포인터를 아직 떼지 않았을 때 true입니다.
        /// </summary>
        /// <param name="screenPosition">화면 좌표입니다. 왼쪽 아래가 (0, 0)인 Input.mousePosition과 같은 기준입니다.</param>
        public bool BlocksPointer(Vector2 screenPosition)
        {
            if (root == null || root.panel == null || !visible)
            {
                return false;
            }

            if (HoldsPointer())
            {
                return true;
            }

            Vector2 panelPosition = RuntimePanelUtils.ScreenToPanel(
                root.panel,
                new Vector2(screenPosition.x, Screen.height - screenPosition.y));
            VisualElement shown = expanded ? card : chip;
            return shown.worldBound.Contains(panelPosition);
        }

        // 이 패널 위에서 누르기 시작한 포인터는 뗄 때까지 패널의 요소가 붙잡고 있음
        private bool HoldsPointer()
        {
            IPanel panel = root.panel;
            for (int pointerId = 0; pointerId < PointerId.maxPointers; pointerId++)
            {
                if (panel.GetCapturingElement(pointerId) is VisualElement capturing &&
                    root.Contains(capturing))
                {
                    return true;
                }
            }

            return false;
        }

        private bool CacheElements()
        {
            GetQueryElement(root, out chip, "agent-chip");
            GetQueryElement(root, out chipMark, "agent-chip-mark");
            GetQueryElement(root, out chipLabel, "agent-chip-label");
            GetQueryElement(root, out card, "agent-card");
            GetQueryElement(root, out collapseButton, "agent-collapse");
            GetQueryElement(root, out stateMark, "agent-state-mark");
            GetQueryElement(root, out stateLabel, "agent-state");
            GetQueryElement(root, out stateDetail, "agent-state-detail");
            GetQueryElement(root, out hostLine, "agent-host-line");
            GetQueryElement(root, out providerNote, "agent-provider-note");
            GetQueryElement(root, out modelField, "agent-model");
            GetQueryElement(root, out modelNote, "agent-model-note");
            GetQueryElement(root, out lastGroup, "agent-last");
            GetQueryElement(root, out lastTitle, "agent-last-title");
            GetQueryElement(root, out lastDetail, "agent-last-detail");
            GetQueryElement(root, out startButton, "agent-start");
            GetQueryElement(root, out stopButton, "agent-stop");
            GetQueryElement(root, out providerButtons[0], "agent-provider-default");
            for (int index = 1; index < providerButtons.Length; index++)
            {
                GetQueryElement(root, out providerButtons[index], "agent-provider-" + ProviderNames[index]);
            }

            bool complete =
                chip != null && chipMark != null && chipLabel != null && card != null &&
                collapseButton != null && stateMark != null && stateLabel != null &&
                stateDetail != null && hostLine != null && providerNote != null &&
                modelField != null && modelNote != null && lastGroup != null &&
                lastTitle != null && lastDetail != null && startButton != null && stopButton != null;
            for (int index = 0; index < providerButtons.Length; index++)
            {
                complete &= providerButtons[index] != null;
            }

            return complete;
        }

        private static void GetQueryElement<T>(VisualElement parent, out T element, string elementName)
            where T : VisualElement
        {
            element = parent?.Q<T>(elementName);
        }

        // ---------------------------------------------------------------- 호스트와 대기 목록

        private GameRuntimeAgentHost ResolveHost()
        {
            return host != null && host.isActiveAndEnabled ? host : GameRuntimeAgentHost.Instance;
        }

        private GameRuntimeAgentQueue ResolveQueue()
        {
            GameRuntimeAgentHost resolved = ResolveHost();
            GameRuntimeAgentQueue queue = resolved != null ? resolved.GetComponent<GameRuntimeAgentQueue>() : null;
            return queue != null && queue.IsOpen ? queue : GameRuntimeAgentQueue.Instance;
        }

        private void Rebind()
        {
            Unbind();
            boundHost = ResolveHost();
            boundQueue = ResolveQueue();

            if (boundHost != null)
            {
                boundHost.StateChanged += OnHostStateChanged;
            }

            if (boundQueue != null)
            {
                boundQueue.RequestClosed += OnRequestClosed;
            }

            ReadSettings();
            AdoptQueueDefaults();
            ApplySelection();
        }

        private void Unbind()
        {
            if (boundHost != null)
            {
                boundHost.StateChanged -= OnHostStateChanged;
                boundHost = null;
            }

            if (boundQueue != null)
            {
                boundQueue.RequestClosed -= OnRequestClosed;
                boundQueue = null;
            }
        }

        private void ReadSettings()
        {
            settings = null;
            if (boundHost != null)
            {
                GameRuntimeAgentSettingsFile.TryRead(boundHost.ResolvedSettingsFilePath, out settings, out _);
            }

            // 설정 파일에서 빠진 AI 프로그램을 고른 채로 두지 않음
            if (selectedIndex != FollowSettings && !IsListed(selectedIndex))
            {
                selectedIndex = FollowSettings;
            }
        }

        // 저장해 둔 선택이 없으면 대기 목록의 인스펙터 값을 처음 선택으로 삼음
        private void AdoptQueueDefaults()
        {
            if (boundQueue == null || selectedIndex != FollowSettings || HasPreference())
            {
                return;
            }

            int index = Array.IndexOf(ProviderNames, boundQueue.DefaultProvider);
            if (index <= FollowSettings || !IsListed(index))
            {
                return;
            }

            selectedIndex = index;
            if (GameRuntimeAgentQueue.IsModelText(boundQueue.DefaultModel))
            {
                modelOverrides[index] = boundQueue.DefaultModel;
            }
        }

        private bool IsListed(int index)
        {
            return index == FollowSettings || settings == null || settings.Has(ProviderNames[index]);
        }

        private void ApplySelection()
        {
            if (boundQueue == null)
            {
                return;
            }

            boundQueue.DefaultProvider = ProviderNames[selectedIndex];
            boundQueue.DefaultModel = selectedIndex == FollowSettings ? string.Empty : modelOverrides[selectedIndex];
        }

        private void OnHostStateChanged(GameRuntimeAgentHost changed)
        {
            if (changed.State == HostState.Starting)
            {
                // 켜기 전에 설정 파일을 고쳤을 수 있어 다시 읽음
                ReadSettings();
                ApplySelection();
                RefreshSelection();
            }

            RefreshState();
        }

        private void OnRequestClosed(GameRuntimeAgentQueue.AgentReply reply)
        {
            // 패널이나 대기 목록이 꺼지면서 닫힌 일은 결과로 치지 않음
            if (reply.Code == GameRuntimeAgentQueue.ClosedCode)
            {
                return;
            }

            hasLastReply = true;
            lastReplyFailed = !reply.Success;
            lastTitle.text = reply.Success ? "Last answer" : "Last request failed";
            lastTitle.EnableInClassList(ProblemLabelClass, !reply.Success);
            lastDetail.text = reply.Success ? DescribeAnswer(reply) : DescribeFailure(reply);
            lastGroup.EnableInClassList(HiddenClass, false);
            RefreshState();
        }

        private static string DescribeAnswer(GameRuntimeAgentQueue.AgentReply reply)
        {
            if (reply.Meta.Length > 0)
            {
                try
                {
                    ReplyMeta meta = JsonUtility.FromJson<ReplyMeta>(reply.Meta);
                    if (meta != null && !string.IsNullOrEmpty(meta.provider))
                    {
                        string model = !string.IsNullOrEmpty(meta.confirmedModel) ? meta.confirmedModel : meta.model;
                        string name = LabelOf(meta.provider);
                        return string.IsNullOrEmpty(model) ? $"Answered by {name}." : $"Answered by {name} with {model}.";
                    }
                }
                catch (ArgumentException)
                {
                    // 덧붙임이 JSON 객체가 아니면 누가 답했는지는 적지 않음
                }
            }

            return "Answered.";
        }

        private static string DescribeFailure(GameRuntimeAgentQueue.AgentReply reply)
        {
            if (reply.Code == GameRuntimeAgentQueue.DeadlineCode)
            {
                return "deadline_exceeded: no answer arrived in time.";
            }

            return string.IsNullOrEmpty(reply.Message) ? reply.Code : $"{reply.Code}: {reply.Message}";
        }

        private static string LabelOf(string provider)
        {
            int index = Array.IndexOf(ProviderNames, provider);
            return index > FollowSettings ? ProviderLabels[index] : provider;
        }

        // ---------------------------------------------------------------- 입력

        private void OnChipClicked(ClickEvent clickEvent)
        {
            IsExpanded = true;
        }

        private void OnCollapseClicked(ClickEvent clickEvent)
        {
            IsExpanded = false;
        }

        private void OnStartClicked(ClickEvent clickEvent)
        {
            // 켜는 중에는 단추가 꺼져 있어 거듭 눌러도 한 번만 켬
            if (boundHost != null && boundHost.State != HostState.Starting)
            {
                boundHost.Restart();
            }
        }

        private void OnStopClicked(ClickEvent clickEvent)
        {
            if (boundHost != null)
            {
                boundHost.StopHostProcess();
            }
        }

        private void OnProviderClicked(ClickEvent clickEvent)
        {
            int index = Array.IndexOf(providerButtons, clickEvent.currentTarget as Button);
            if (index < 0 || !IsListed(index) || boundQueue == null)
            {
                return;
            }

            selectedIndex = index;
            ApplySelection();
            SavePreference();
            RefreshSelection();
        }

        private void OnModelTyped(InputEvent inputEvent)
        {
            // 치는 동안에는 쓸 수 있는 글인지만 바로 보이고, 적용은 Enter나 다른 곳을 누를 때 함
            string typed = inputEvent.newData?.Trim() ?? string.Empty;
            bool invalid = typed.Length > 0 && !GameRuntimeAgentQueue.IsModelText(typed);
            if (invalid != modelTextInvalid)
            {
                modelTextInvalid = invalid;
                RefreshModelNote();
            }
        }

        private void OnModelCommitted(ChangeEvent<string> changeEvent)
        {
            if (selectedIndex == FollowSettings)
            {
                return;
            }

            string committed = changeEvent.newValue?.Trim() ?? string.Empty;
            modelTextInvalid = committed.Length > 0 && !GameRuntimeAgentQueue.IsModelText(committed);
            if (!modelTextInvalid)
            {
                modelOverrides[selectedIndex] = committed;
                ApplySelection();
                SavePreference();
            }

            RefreshModelNote();
        }

        // 단추와 입력 칸은 누른 포인터를 스스로 붙잡아 밖에서 떼도 알게 됨. 판의 빈 자리는 판이 붙잡음
        private void OnCardPressed(PointerDownEvent pointerEvent)
        {
            for (var element = pointerEvent.target as VisualElement;
                 element != null && element != card;
                 element = element.parent)
            {
                if (element is Button || element is TextField)
                {
                    return;
                }
            }

            card.CapturePointer(pointerEvent.pointerId);
        }

        private void OnCardReleased(PointerUpEvent pointerEvent)
        {
            ReleaseCard(pointerEvent.pointerId);
        }

        private void OnCardPressCancelled(PointerCancelEvent pointerEvent)
        {
            ReleaseCard(pointerEvent.pointerId);
        }

        private void ReleaseCard(int pointerId)
        {
            if (card.HasPointerCapture(pointerId))
            {
                card.ReleasePointer(pointerId);
            }
        }

        // ---------------------------------------------------------------- 저장해 둔 선택

        private bool HasPreference()
        {
            return rememberSelection && PlayerPrefs.HasKey(preferenceKey + ".provider");
        }

        private void LoadPreference()
        {
            selectedIndex = FollowSettings;
            if (!rememberSelection)
            {
                return;
            }

            for (int index = 1; index < ProviderNames.Length; index++)
            {
                string saved = PlayerPrefs.GetString(preferenceKey + ".model." + ProviderNames[index], string.Empty);
                modelOverrides[index] = GameRuntimeAgentQueue.IsModelText(saved) ? saved : string.Empty;
            }

            int savedIndex = Array.IndexOf(ProviderNames, PlayerPrefs.GetString(preferenceKey + ".provider", string.Empty));
            selectedIndex = savedIndex > FollowSettings ? savedIndex : FollowSettings;
        }

        private void SavePreference()
        {
            if (!rememberSelection)
            {
                return;
            }

            PlayerPrefs.SetString(preferenceKey + ".provider", ProviderNames[selectedIndex]);
            if (selectedIndex != FollowSettings)
            {
                PlayerPrefs.SetString(
                    preferenceKey + ".model." + ProviderNames[selectedIndex],
                    modelOverrides[selectedIndex]);
            }

            PlayerPrefs.Save();
        }

        // ---------------------------------------------------------------- 보이기

        private void RefreshAll()
        {
            RefreshVisibility();
            RefreshSelection();
            RefreshState();
            lastGroup.EnableInClassList(HiddenClass, !hasLastReply);
        }

        private void RefreshVisibility()
        {
            if (root == null)
            {
                return;
            }

            root.EnableInClassList(RootHiddenClass, !visible);
            chip.EnableInClassList(HiddenClass, expanded);
            card.EnableInClassList(HiddenClass, !expanded);
        }

        private void RefreshSelection()
        {
            bool hasQueue = boundQueue != null;
            bool anyUnlisted = false;

            for (int index = 0; index < providerButtons.Length; index++)
            {
                bool listed = IsListed(index);
                anyUnlisted |= !listed;
                providerButtons[index].SetEnabled(hasQueue && listed);
                providerButtons[index].EnableInClassList(SelectedClass, hasQueue && index == selectedIndex);
            }

            string note;
            if (!hasQueue)
            {
                note = "No request queue is running in this scene.";
            }
            else if (selectedIndex == FollowSettings)
            {
                note = settings != null && settings.DefaultProvider.Length > 0
                    ? $"Requests follow the settings file. Its default is {LabelOf(settings.DefaultProvider)}."
                    : "Requests follow the settings file.";
            }
            else
            {
                note = $"Requests without their own options go to {ProviderLabels[selectedIndex]}.";
            }

            if (hasQueue && anyUnlisted)
            {
                note += " Greyed-out providers are not in the settings file.";
            }

            providerNote.text = note;
            providerNote.EnableInClassList(ProblemNoteClass, !hasQueue);

            // 입력 칸의 글을 적용된 값으로 되돌리므로 치던 글의 오류 표시도 함께 거둠
            modelTextInvalid = false;
            bool canSetModel = hasQueue && selectedIndex != FollowSettings;
            modelField.SetEnabled(canSetModel);
            modelField.SetValueWithoutNotify(canSetModel ? modelOverrides[selectedIndex] : string.Empty);
            modelField.textEdition.placeholder = canSetModel ? SettingsModel() : string.Empty;
            RefreshModelNote();
        }

        private string SettingsModel()
        {
            return settings != null && selectedIndex != FollowSettings
                ? settings.ModelOf(ProviderNames[selectedIndex])
                : string.Empty;
        }

        private void RefreshModelNote()
        {
            string note;
            if (boundQueue == null || selectedIndex == FollowSettings)
            {
                note = "Choose a provider to set its model.";
            }
            else if (modelTextInvalid)
            {
                note = "Not applied. Use letters, digits and . _ - : only, 64 at most.";
            }
            else
            {
                string chosen = modelOverrides[selectedIndex];
                string fromSettings = SettingsModel();
                if (chosen.Length > 0)
                {
                    note = fromSettings.Length > 0 && fromSettings != chosen
                        ? $"Using {chosen} instead of {fromSettings}."
                        : $"Using {chosen}.";
                }
                else
                {
                    note = fromSettings.Length > 0
                        ? $"Empty uses the settings file model, {fromSettings}. Press Enter to apply a new one."
                        : "Empty lets the provider pick its model. Press Enter to apply a new one.";
                }
            }

            modelNote.text = note;
            modelNote.EnableInClassList(ProblemNoteClass, modelTextInvalid);
            modelField.EnableInClassList(ProblemInputClass, modelTextInvalid);
        }

        private void RefreshState()
        {
            shownPendingCount = boundQueue != null ? boundQueue.PendingCount : 0;

            string stateText;
            string detail = string.Empty;
            string lastLine = string.Empty;
            string markClass = string.Empty;
            string startText = "Start";
            bool quiet = false;
            bool canStart = false;
            bool canStop = false;
            hostProblem = false;

            if (boundHost == null)
            {
                stateText = "No host";
                detail = "Add GameRuntimeAgentHost next to the bridge to start the host from here.";
                quiet = true;
            }
            else
            {
                switch (boundHost.State)
                {
                    case HostState.Starting:
                        stateText = "Starting";
                        detail = boundHost.StateReason == GameRuntimeAgentHost.WaitingForAttachReason
                            ? "Connecting to the game."
                            : "Waiting for the game bridge.";
                        markClass = StartingMarkClass;
                        startText = "Starting";
                        canStop = true;
                        break;

                    case HostState.Running:
                        if (shownPendingCount > 0)
                        {
                            stateText = $"Working ({shownPendingCount})";
                            markClass = BusyMarkClass;
                        }
                        else
                        {
                            stateText = "Ready";
                            markClass = ReadyMarkClass;
                            quiet = true;
                        }

                        // 상태가 바뀔 때 아래 단추들이 밀리지 않도록 이 줄은 늘 채워 둠
                        detail = $"Host process {boundHost.HostProcessId}.";
                        startText = "Restart";
                        canStart = true;
                        canStop = true;
                        break;

                    case HostState.Ended:
                        canStart = DescribeEnded(out stateText, out detail);
                        lastLine = boundHost.LastHostMessage ?? string.Empty;
                        if (hostProblem)
                        {
                            markClass = ProblemMarkClass;
                        }
                        else
                        {
                            quiet = true;
                        }

                        break;

                    default:
                        stateText = "Off";
                        detail = "The host is not running.";
                        quiet = true;
                        canStart = true;
                        break;
                }
            }

            stateLabel.text = stateText;
            stateLabel.EnableInClassList(QuietStateClass, quiet);
            stateLabel.EnableInClassList(ProblemStateClass, hostProblem);
            SetMark(stateMark, markClass);
            SetNote(stateDetail, detail);
            SetNote(hostLine, hostProblem ? lastLine : string.Empty);

            startButton.text = startText;
            startButton.SetEnabled(canStart);
            stopButton.SetEnabled(canStop);

            // 접은 단추는 곁눈으로 보는 것이라, 끝남과 실패만 색과 모양을 바꿈
            bool chipProblem = hostProblem || lastReplyFailed;
            chipLabel.text = lastReplyFailed && !hostProblem ? "AI  Request failed" : "AI  " + stateText;
            chip.EnableInClassList(ProblemChipClass, chipProblem);
            SetMark(chipMark, chipProblem ? ProblemMarkClass : markClass);
        }

        // 끝난 까닭을 글로 옮김. 다시 켤 수 있으면 true
        private bool DescribeEnded(out string stateText, out string detail)
        {
            hostProblem = true;
            stateText = "Not started";

            switch (boundHost.StateReason)
            {
                case GameRuntimeAgentHost.HostMissingReason:
                    detail = $"Host executable not found: {boundHost.ResolvedHostExecutablePath}";
                    return true;

                case GameRuntimeAgentHost.SettingsMissingReason:
                    detail = $"Settings file not found: {boundHost.ResolvedSettingsFilePath}";
                    return true;

                case GameRuntimeAgentHost.PlatformUnsupportedReason:
                    stateText = "Unavailable";
                    detail = "The host runs on Windows only.";
                    return false;

                case GameRuntimeAgentHost.ExitedReason:
                    stateText = "Stopped";
                    hostProblem = boundHost.ExitCode != 0;
                    detail = hostProblem
                        ? $"The host exited with code {boundHost.ExitCode}."
                        : "The host exited.";
                    return true;

                default:
                    detail = "The host could not be started.";
                    return true;
            }
        }

        private static void SetMark(VisualElement mark, string markClass)
        {
            mark.EnableInClassList(ReadyMarkClass, markClass == ReadyMarkClass);
            mark.EnableInClassList(StartingMarkClass, markClass == StartingMarkClass);
            mark.EnableInClassList(BusyMarkClass, markClass == BusyMarkClass);
            mark.EnableInClassList(ProblemMarkClass, markClass == ProblemMarkClass);
        }

        private static void SetNote(Label label, string text)
        {
            label.text = text;
            label.EnableInClassList(HiddenClass, text.Length == 0);
        }
    }
}
