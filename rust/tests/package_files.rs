//! 게임에 넣는 견본(`examples/unity`)의 코드·명령 목록·문서가 서로 맞는지, 견본 명령 목록으로 실행 파일이 도는지 본다.
//!
//! - 파일끼리 견주는 검사는 파일만 읽는다.
//! - 실행 파일을 띄우는 검사는 가짜 게임(`support/fake_game.rs`)을 빈 포트에 세우고 견본 명령 목록을 준다.
//!   넣은 인자가 게임에 그대로 가는지, 틀린 인자는 게임에 가기 전에 막히는지 본다.
//! - 다른 실행 파일을 검사하려면 `GAME_RUNTIME_MCP_HOST_EXE`에 경로를 준다.

#[path = "support/fake_game.rs"]
#[allow(dead_code)]
mod fake_game;
#[path = "support/json.rs"]
#[allow(dead_code)]
mod json;
#[path = "support/replay.rs"]
#[allow(dead_code)]
mod replay;

use std::collections::HashSet;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fake_game::{FakeGame, Reply, Request};
use json::{parse, Json};
use replay::{Host, WorkFolder};

const PATIENCE: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------- 읽기

fn root() -> PathBuf {
    replay::repository()
}

fn unity() -> PathBuf {
    root().join("examples").join("unity")
}

/// 줄바꿈을 `\n`으로 맞춰 읽는다. 저장소를 받는 설정에 따라 `\r\n`일 수 있다.
fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("cannot read {path:?}: {error}")).replace("\r\n", "\n")
}

fn source(name: &str) -> String {
    read(&unity().join("Runtime").join(name))
}

fn items(value: &Json) -> &[Json] {
    match value {
        Json::List(items) => items,
        other => panic!("a list was expected, found {other:?}"),
    }
}

fn fields(value: &Json) -> &[(String, Json)] {
    match value {
        Json::Object(fields) => fields,
        other => panic!("an object was expected, found {other:?}"),
    }
}

/// 명령 목록 파일의 `tools`.
fn tools(manifest: &str) -> Vec<Json> {
    items(parse(&read(&unity().join(manifest))).get("tools")).to_vec()
}

fn tool<'a>(tools: &'a [Json], name: &str) -> &'a Json {
    tools.iter().find(|tool| tool.get("name").text() == name).unwrap_or_else(|| panic!("no tool is named {name}"))
}

/// 이름이 서로 다른 것이 몇 개인지.
fn distinct_names(tools: &[Json]) -> usize {
    tools.iter().map(|tool| tool.get("name").text()).collect::<HashSet<_>>().len()
}

/// 값이 같은지. 객체는 이름의 순서를 보지 않는다.
fn same(left: &Json, right: &Json) -> bool {
    match (left, right) {
        (Json::Object(left), Json::Object(right)) => {
            left.len() == right.len() && left.iter().all(|(name, value)| right.iter().find(|(other, _)| other == name).is_some_and(|(_, other)| same(value, other)))
        }
        (Json::List(left), Json::List(right)) => left.len() == right.len() && left.iter().zip(right).all(|(left, right)| same(left, right)),
        _ => left == right,
    }
}

// ---------------------------------------------------------------- 게임 명령 목록 (game-runtime.tools.json)

#[test]
fn game_manifest_lists_the_ten_commands_in_order() {
    let tools = tools("game-runtime.tools.json");
    let listed: Vec<(&str, &str)> = tools.iter().map(|tool| (tool.get("name").text(), tool.get("command").text())).collect();
    assert_eq!(
        listed,
        [
            ("runtime_status", "runtime.status"),
            ("runtime_build_info", "runtime.build_info"),
            ("runtime_logs_read", "runtime.logs.read"),
            ("runtime_metrics_snapshot", "runtime.metrics.snapshot"),
            ("runtime_capture_screenshot", "runtime.capture_screenshot"),
            ("get_game_state", "game.get_state"),
            ("get_surroundings", "game.get_surroundings"),
            ("player_move_to", "player.move_to"),
            ("player_interact", "player.interact"),
            ("send_in_game_chat", "chat.send"),
        ]
    );
    for tool in &tools {
        assert_eq!(tool.get("inputSchema").get("additionalProperties"), &Json::Bool(false), "{} accepts unknown inputs", tool.get("name").text());
    }
}

#[test]
fn game_manifest_requires_the_minimum_inputs() {
    let tools = tools("game-runtime.tools.json");
    let schema = |name: &str| tool(&tools, name).get("inputSchema").clone();

    assert!(same(schema("player_move_to").get("required"), &parse(r#"["targetX", "targetZ"]"#)));
    assert!(same(schema("send_in_game_chat").get("required"), &parse(r#"["message"]"#)));
    assert!(same(schema("player_interact").get("anyOf"), &parse(r#"[{"required": ["targetId"]}, {"required": ["targetName"]}]"#)));

    let logs = schema("runtime_logs_read").get("properties").clone();
    assert_eq!(logs.get("sinceSequence").get("minimum"), &Json::Number(0.0));
    assert_eq!(logs.get("limit").get("minimum"), &Json::Number(1.0));
    assert_eq!(logs.get("limit").get("maximum"), &Json::Number(200.0));
}

// ---------------------------------------------------------------- 견본 코드

#[test]
fn bridge_source_has_the_registry_and_diagnostics_surface() {
    let bridge = source("GameRuntimeMcpBridge.cs");
    for text in [
        "public sealed partial class GameRuntimeMcpBridge",
        "public bool UseHttps",
        "public bool RegisterAll(",
        "public int UnregisterAll(",
        r#"private const string RuntimeStatusCommand = "runtime.status";"#,
        r#"private const string RuntimeBuildInfoCommand = "runtime.build_info";"#,
        r#"private const string RuntimeLogsReadCommand = "runtime.logs.read";"#,
        r#"private const string RuntimeMetricsSnapshotCommand = "runtime.metrics.snapshot";"#,
        r#"private const string RuntimeCaptureScreenshotCommand = "runtime.capture_screenshot";"#,
        "Application.logMessageReceivedThreaded",
        "Profiler.GetTotalAllocatedMemoryLong",
        "public static CommandBinding BindDeferred(",
        "public bool CaptureScreenPng(",
        "deferred_timeout",
        "main_thread_timeout_not_started",
        "main_thread_timeout_unknown",
    ] {
        assert!(bridge.contains(text), "the bridge lacks {text:?}");
    }
    // https로 듣는 길: 플레이마다 만드는 인증서와 TLS 1.2. 세션 파일에는 지문만 적는다.
    let transport = source("GameRuntimeMcpBridgeTransport.cs");
    assert!(bridge.contains("new TcpListener(IPAddress.Loopback, port)"), "the https listener must bind to loopback");
    for text in ["public sealed partial class GameRuntimeMcpBridge", "SslProtocols.Tls12", "PersistKeyInCsp = false", "RSACertificateExtensions.CopyWithPrivateKey("] {
        assert!(transport.contains(text), "the transport lacks {text:?}");
    }
    // 개인 키와 인증서를 파일이나 인증서 저장소에 쓰지 않는다.
    for text in ["File.Write", "X509Store", ".Export(", "ExportParameters(true)", "IPAddress.Any"] {
        assert!(!transport.contains(text), "the transport must not have {text:?}");
    }
    for text in [
        "Thread.Abort",
        // 화면 캡처는 파일을 만들지 않는다.
        "ScreenCapture.CaptureScreenshot",
        "persistentDataPath, safeFolderName",
        "UnityRuntimeDiagnosticsProvider",
        "[SerializeField] private string sessionToken",
    ] {
        assert!(!bridge.contains(text), "the bridge must not have {text:?}");
    }
}

#[test]
fn game_handler_registers_as_owner_and_acts() {
    let handler = source("SampleGameRuntimeHandler.cs");
    for text in [
        r#""game.get_state""#,
        r#""game.get_surroundings""#,
        r#""player.move_to""#,
        r#""player.interact""#,
        r#""chat.send""#,
        "bridge.RegisterAll(",
        "bridge.UnregisterAll(this)",
        "Vector3.MoveTowards",
        "Physics.OverlapSphere",
        "IGameRuntimeMcpInteractable",
    ] {
        assert!(handler.contains(text), "the sample handler lacks {text:?}");
    }
    assert!(!handler.to_lowercase().contains("airport"));
}

#[test]
fn public_sample_types_have_korean_summaries() {
    let bridge = source("GameRuntimeMcpBridge.cs");
    let handler = source("SampleGameRuntimeHandler.cs");
    let interactable = source("SampleRuntimeMcpInteractable.cs");
    let play_mode = read(&unity().join("Tests").join("GameRuntimeMcpTests.cs"));
    for (name, text) in [
        ("GameRuntimeMcpBridge", &bridge),
        ("SampleGameRuntimeHandler", &handler),
        ("IGameRuntimeMcpInteractable", &interactable),
        ("SampleRuntimeMcpInteractable", &interactable),
        ("GameRuntimeMcpTests", &play_mode),
    ] {
        let index = text.find(name).unwrap_or_else(|| panic!("{name} is not in its source file"));
        // 이름이 처음 나오는 곳 앞의 600자 안에 요약 주석과 한글이 있어야 한다.
        let mut before: Vec<char> = text[..index].chars().rev().take(600).collect();
        before.reverse();
        let before: String = before.into_iter().collect();
        assert!(before.contains("/// <summary>"), "{name} has no summary comment");
        assert!(before.chars().any(|character| ('가'..='힣').contains(&character)), "the summary of {name} is not in Korean");
    }
}

#[test]
fn old_duplicate_samples_stay_removed() {
    for path in [
        root().join("examples").join("unity-gameplay"),
        unity().join("Runtime").join("UnityRuntimeMcpSampleBridge.cs"),
        unity().join("Runtime").join("UnityRuntimeDiagnosticsProvider.cs"),
        unity().join("unity-runtime-sample.tools.json"),
        root().join("tests").join("test_runtime_diagnostics_contract.py"),
        root().join("tests").join("test_unity_gameplay_sample_contract.py"),
    ] {
        assert!(!path.exists(), "{path:?} came back");
    }
}

#[test]
fn korean_readmes_title_the_ab_test_section_as_a_noun() {
    for path in [root().join("README.ko.md"), unity().join("README.ko.md")] {
        let text = read(&path);
        assert!(text.contains("## A/B 테스트"), "{path:?} has no \"## A/B 테스트\" heading");
        assert!(!text.contains("A/B 테스트하겠습니다"), "{path:?}");
    }
}

// ---------------------------------------------------------------- 입력 명령 목록 (runtime-input.tools.json)

#[test]
fn input_manifest_commands_exist_in_the_bridge() {
    let handler = source("GameRuntimeInputHandler.cs");
    let tools = tools("runtime-input.tools.json");
    assert_eq!(distinct_names(&tools), 5);
    for suffix in ["status", "mouse", "key", "text", "reset"] {
        let command = tool(&tools, &format!("runtime_input_{suffix}")).get("command").text();
        assert_eq!(command, format!("runtime.input.{suffix}"));
        assert!(handler.contains(&format!("\"{command}\"")), "the input handler does not know {command}");
    }
}

#[test]
fn input_text_panel_fallback_is_opt_in() {
    let tools = tools("runtime-input.tools.json");
    let schema = tool(&tools, "runtime_input_text").get("inputSchema");
    assert_eq!(schema.get("properties").get("uiToolkit").get("default"), &Json::Bool(false));
    assert!(!items(schema.get("required")).contains(&Json::Text("uiToolkit".to_string())));
}

// ---------------------------------------------------------------- 맡길 일 명령 목록 (runtime-agent.tools.json)

const AGENT_SUFFIXES: [&str; 4] = ["pending", "submit", "fail", "progress"];

#[test]
fn agent_manifest_commands_exist_in_the_bridge() {
    let queue = source("GameRuntimeAgentQueue.cs");
    let tools = tools("runtime-agent.tools.json");
    assert_eq!(distinct_names(&tools), AGENT_SUFFIXES.len());
    for suffix in AGENT_SUFFIXES {
        let command = tool(&tools, &format!("runtime_agent_{suffix}")).get("command").text();
        assert_eq!(command, format!("runtime.agent.{suffix}"));
        assert!(queue.contains(&format!("\"{command}\"")), "the agent queue does not know {command}");
    }
}

#[test]
fn agent_manifest_payload_names_are_the_fields_the_bridge_reads() {
    let queue = source("GameRuntimeAgentQueue.cs");
    for tool in tools("runtime-agent.tools.json") {
        for (name, schema) in fields(tool.get("inputSchema").get("properties")) {
            let kind = match schema.get("type").text() {
                "integer" => "int",
                "boolean" => "bool",
                "string" => "string",
                other => panic!("{}.{name} has type {other:?}, which the bridge has no field type for", tool.get("name").text()),
            };
            let field = format!("public {kind} {name} =");
            assert!(queue.contains(&field), "the agent queue has no field {field:?} for {}", tool.get("name").text());
        }
    }
}

// ---------------------------------------------------------------- 고르는 화면 (Runtime/UI)

const PANEL_FILES: [&str; 6] = [
    "GameRuntimeAgentPanel.cs",
    "GameRuntimeAgentPanel.uxml",
    "GameRuntimeAgentPanel.uss",
    "GameRuntimeAgentPanel.tss",
    "GameRuntimeAgentPanel.prefab",
    "GameRuntimeAgentPanelSettings.asset",
];

/// 실행 파일이 받는 AI 프로그램 이름. `rust/src/agent/settings.rs`의 상수와 같다.
const PROVIDERS: [&str; 4] = ["codex", "grok", "claude", "antigravity"];

#[test]
fn agent_panel_files_come_with_their_meta_files() {
    let folder = unity().join("Runtime").join("UI");
    for file in PANEL_FILES {
        assert!(folder.join(file).is_file(), "{file} is missing");
        // .meta가 없으면 프로젝트마다 다른 ID가 붙어 프리팹이 화면 구조와 설정을 잃는다.
        assert!(folder.join(format!("{file}.meta")).is_file(), "{file} has no .meta file");
    }
    assert!(read(&unity().join("package.json")).contains("\"com.unity.modules.uielements\""), "the package does not depend on UI Toolkit");
}

#[test]
fn agent_panel_code_asks_only_for_elements_the_layout_names() {
    let folder = unity().join("Runtime").join("UI");
    let panel = read(&folder.join("GameRuntimeAgentPanel.cs"));
    let layout = read(&folder.join("GameRuntimeAgentPanel.uxml"));
    let mut asked = 0;
    for line in panel.lines().filter(|line| line.contains("GetQueryElement(root,")) {
        let name = line.split('"').nth(1).unwrap_or_else(|| panic!("no element name in {line:?}"));
        if line.contains("\" +") {
            // 이름 앞부분만 적힌 줄: AI 프로그램 단추
            for provider in PROVIDERS {
                assert!(layout.contains(&format!("name=\"{name}{provider}\"")), "the layout has no element {name}{provider}");
                assert!(panel.contains(&format!("\"{provider}\"")), "the panel does not know the provider {provider}");
            }
        } else {
            assert!(layout.contains(&format!("name=\"{name}\"")), "the layout has no element {name}");
        }
        asked += 1;
    }
    assert!(asked >= 18, "only {asked} element lookups were found, so this check is reading the wrong lines");
    assert!(layout.contains("src=\"GameRuntimeAgentPanel.uss\""), "the layout does not load its style sheet");
}

#[test]
fn agent_queue_defaults_and_panel_surface_are_documented() {
    let queue = source("GameRuntimeAgentQueue.cs");
    let panel = read(&unity().join("Runtime").join("UI").join("GameRuntimeAgentPanel.cs"));
    let settings = source("GameRuntimeAgentSettingsFile.cs");
    for (text, member) in [
        (&queue, "public string DefaultProvider"),
        (&queue, "public string DefaultModel"),
        (&queue, "public event Action<AgentReply> RequestClosed"),
        (&queue, "public static string BuildOptions(string provider, string model)"),
        (&queue, "public static bool IsModelText(string text)"),
        (&panel, "public bool BlocksPointer(Vector2 screenPosition)"),
        (&panel, "public bool IsExpanded"),
        (&panel, "public bool IsVisible"),
        (&settings, "public static bool TryRead(string path, out Summary summary, out string error)"),
    ] {
        assert!(text.contains(member), "{member:?} is gone, and the documents still describe it");
    }
    for path in [unity().join("README.ko.md"), unity().join("README.md")] {
        let text = read(&path);
        for name in ["DefaultProvider", "DefaultModel", "RequestClosed", "BuildOptions", "IsModelText", "BlocksPointer", "IsExpanded", "IsVisible", "GameRuntimeAgentPanel.prefab", "GameRuntimeAgentSettingsFile"] {
            assert!(text.contains(name), "{path:?} does not mention {name}");
        }
    }
}

#[test]
fn readmes_list_every_play_mode_test() {
    let tests = read(&unity().join("Tests").join("GameRuntimeMcpTests.cs"));
    let lines: Vec<&str> = tests.lines().collect();
    let mut names = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !matches!(line.trim(), "[Test]" | "[UnityTest]") {
            continue;
        }
        let declaration = lines[index + 1].trim();
        let name = declaration.rsplit(' ').next().unwrap_or_default().trim_end_matches("()");
        assert!(declaration.starts_with("public ") && !name.is_empty(), "no test method after line {}", index + 1);
        names.push(name);
    }
    assert!(names.len() >= 17, "only {} tests were found", names.len());
    for path in [unity().join("README.ko.md"), unity().join("README.md")] {
        let text = read(&path);
        for name in &names {
            assert!(text.contains(&format!("GameRuntimeMcpTests.{name}\n")), "{path:?} does not list {name}");
        }
        assert_eq!(text.matches("\nGameRuntimeMcpTests.").count(), names.len(), "{path:?} lists a test that is gone");
    }
}

// ---------------------------------------------------------------- 실행 파일을 띄우는 검사

/// 가짜 게임 하나와, 견본 명령 목록을 받은 실행 파일 하나.
struct Bench {
    game: FakeGame,
    host: Option<Host>,
    prefix: &'static str,
    _work: WorkFolder,
}

impl Bench {
    fn start(manifest: &str, prefix: &'static str) -> Bench {
        let work = WorkFolder::new();
        let game = FakeGame::start("A", SocketAddr::from(([127, 0, 0, 1], 0))).expect("the fake game listens");
        let session = work.path.join("session.json");
        // 토큰은 테스트용 값이다.
        let descriptor = format!(
            r#"{{"protocolVersion": 1, "endpoint": "http://127.0.0.1:{}/", "token": "test-token", "tokenHeader": "X-Game-Runtime-Token", "rpcPath": "/rpc"}}"#,
            game.port()
        );
        fs::write(&session, descriptor).expect("the session file can be written");
        let text = |path: &Path| path.to_str().expect("the path is UTF-8").to_string();
        let args = ["--session-file".to_string(), text(&session), "--tools-file".to_string(), text(&unity().join(manifest))];
        let host = Host::start(replay::command(&args, &work.path, &[]));
        Bench { game, host: Some(host), prefix, _work: work }
    }

    /// 도구를 부르고 답 한 줄을 읽는다. `arguments`는 JSON 글이다.
    fn call(&mut self, suffix: &str, arguments: &str) -> Json {
        let line = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"{}{suffix}\",\"arguments\":{arguments}}}}}\n", self.prefix);
        let lines = self.host.as_mut().expect("the host is running").exchange(line.as_bytes(), PATIENCE);
        let lines: Vec<String> = lines.iter().map(|line| String::from_utf8_lossy(line).into_owned()).collect();
        assert_eq!(lines.len(), 1, "one answer line was expected: {lines:?}");
        parse(&lines[0])
    }

    /// 가짜 게임이 다음 요청에 돌려줄 본문.
    fn answer(&self, body: &str) {
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        self.game.set_reply(Reply::Bytes(Arc::new(reply.into_bytes())));
    }

    /// 가짜 게임이 받은 요청의 본문.
    fn bodies(&self) -> Vec<Json> {
        self.game
            .since(0)
            .iter()
            .map(|request| match request {
                Request::Whole { body, .. } => parse(std::str::from_utf8(body).expect("the request body is UTF-8")),
                Request::Incomplete(received) => panic!("a request arrived incomplete: {:?}", String::from_utf8_lossy(received)),
            })
            .collect()
    }

    /// 인자가 게임에 그대로 가고, 게임의 답이 그대로 돌아오는지.
    fn carries(&mut self, command_prefix: &str, suffix: &str, arguments: &str, result: &str) {
        let body = format!(r#"{{"ok": true, "result": {result}}}"#);
        self.game.reset();
        self.answer(&body);
        let reply = self.call(suffix, arguments);
        let answer = reply.get("result");
        assert_eq!(answer.get("isError"), &Json::Bool(false), "{suffix} {arguments}: {reply:?}");
        let text = items(answer.get("content"))[0].get("text").text();
        assert!(same(&parse(text), &parse(&body)), "{suffix} {arguments}: the answer was {text}");
        let sent = self.bodies();
        assert_eq!(sent.len(), 1, "{suffix} {arguments}: {sent:?}");
        assert_eq!(sent[0].get("command").text(), format!("{command_prefix}{suffix}"));
        assert!(same(sent[0].get("payload"), &parse(arguments)), "{suffix} {arguments}: the game received {:?}", sent[0].get("payload"));
    }

    /// 틀린 인자가 게임에 가기 전에 막히는지.
    fn refuses(&mut self, suffix: &str, arguments: &str) {
        let shown: String = arguments.chars().take(120).collect();
        let reply = self.call(suffix, arguments);
        assert_eq!(reply.get("error").get("code"), &Json::Number(-32602.0), "{suffix} {shown}: {reply:?}");
        assert_eq!(self.game.seen(), 0, "{suffix} {shown}: the game received a request");
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if let Some(host) = self.host.take() {
            host.close();
        }
    }
}

fn input_bench() -> Bench {
    Bench::start("runtime-input.tools.json", "runtime_input_")
}

fn agent_bench() -> Bench {
    Bench::start("runtime-agent.tools.json", "runtime_agent_")
}

#[test]
fn input_arguments_reach_the_game_unchanged() {
    let mut bench = input_bench();
    for (suffix, arguments) in [
        ("status", "{}"),
        ("mouse", r#"{"action":"click","x":0,"y":0}"#),
        ("mouse", r#"{"action":"drag","x":50.5,"y":1,"toX":0,"toY":0,"steps":60}"#),
        ("mouse", r#"{"action":"scroll","x":5,"y":9,"scrollY":-120}"#),
        ("mouse", r#"{"action":"scroll","x":5,"y":9,"scrollX":10,"scrollY":0}"#),
        ("key", r#"{"action":"press","key":"Space"}"#),
        ("text", r#"{"text":"테스트"}"#),
        ("text", r#"{"text":"한글","uiToolkit":true}"#),
        ("text", r#"{"text":"A","uiToolkit":false}"#),
        ("reset", "{}"),
    ] {
        bench.carries("runtime.input.", suffix, arguments, r#"{"busy": true}"#);
    }
}

#[test]
fn input_schema_blocks_malformed_input_before_the_game() {
    let mut bench = input_bench();
    let long_text = format!(r#"{{"text":"{}"}}"#, "가".repeat(257));
    for (suffix, arguments) in [
        ("status", r#"{"extra":true}"#),
        ("mouse", r#"{"action":"click","y":0}"#),
        ("mouse", r#"{"action":"invoke","x":0,"y":0}"#),
        ("mouse", r#"{"action":"drag","x":0,"y":1,"toX":0}"#),
        ("mouse", r#"{"action":"drag","x":0,"y":1,"toX":0,"toY":0,"steps":61}"#),
        ("mouse", r#"{"action":"down","x":-1,"y":0}"#),
        ("mouse", r#"{"action":"scroll","x":5,"y":9,"scrollX":0,"scrollY":0}"#),
        ("mouse", r#"{"action":"scroll","x":5,"y":9,"scrollY":10001}"#),
        ("key", r#"{"action":"press","key":""}"#),
        ("text", long_text.as_str()),
        ("text", r#"{"text":"A","uiToolkit":"true"}"#),
        ("text", r#"{"text":"A","uiToolkit":1}"#),
        ("reset", r#"{"command":"execute"}"#),
    ] {
        bench.refuses(suffix, arguments);
    }
}

#[test]
fn input_driver_failure_is_a_tool_error() {
    let mut bench = input_bench();
    bench.answer(r#"{"ok": false, "error": {"code": "input_unavailable"}}"#);
    let reply = bench.call("status", "{}");
    assert_eq!(reply.get("result").get("isError"), &Json::Bool(true), "{reply:?}");
}

#[test]
fn agent_arguments_reach_the_game_unchanged() {
    let mut bench = agent_bench();
    let pending = r#"{"requests": [{"requestId": "a1", "kind": "gm", "content": "한 줄"}], "remaining": 0}"#;
    let closed = r#"{"accepted": true, "remaining": 0}"#;
    let open = r#"{"accepted": true, "remaining": 1}"#;
    for (suffix, arguments, result) in [
        ("pending", "{}", pending),
        ("pending", r#"{"limit":64}"#, pending),
        ("pending", r#"{"idsOnly":true}"#, r#"{"requestIds": ["a1"]}"#),
        ("submit", r#"{"requestId":"a1","result":"{\"answer\":\"답\"}"}"#, closed),
        ("submit", r#"{"requestId":"a1","result":"답","meta":"{\"model\":\"m1\"}"}"#, closed),
        ("progress", r#"{"requestId":"a1","text":"쓰는 중"}"#, open),
        ("progress", r#"{"requestId":"a1","text":""}"#, open),
        ("fail", r#"{"requestId":"a1","code":"provider_failed"}"#, closed),
        ("fail", r#"{"requestId":"a1","code":"provider_failed","message":""}"#, closed),
    ] {
        bench.carries("runtime.agent.", suffix, arguments, result);
    }
}

#[test]
fn agent_schema_blocks_malformed_input_before_the_game() {
    let mut bench = agent_bench();
    let long_meta = format!(r#"{{"requestId":"a1","result":"답","meta":"{}"}}"#, "m".repeat(20001));
    let long_text = format!(r#"{{"requestId":"a1","text":"{}"}}"#, "a".repeat(200_001));
    let long_id = format!(r#"{{"requestId":"{}","result":"답"}}"#, "a".repeat(65));
    let long_message = format!(r#"{{"requestId":"a1","code":"x","message":"{}"}}"#, "가".repeat(2001));
    for (suffix, arguments) in [
        ("pending", r#"{"limit":0}"#),
        ("pending", r#"{"limit":65}"#),
        ("pending", r#"{"limit":"8"}"#),
        ("pending", r#"{"kind":"gm"}"#),
        ("pending", r#"{"idsOnly":"true"}"#),
        ("submit", r#"{"requestId":"a1","result":"답","meta":{"model":"m1"}}"#),
        ("submit", long_meta.as_str()),
        ("progress", r#"{"requestId":"a1"}"#),
        ("progress", r#"{"text":"글"}"#),
        ("progress", long_text.as_str()),
        ("progress", r#"{"requestId":"a1","text":"글","result":"답"}"#),
        ("submit", r#"{"requestId":"a1"}"#),
        ("submit", r#"{"result":"답"}"#),
        ("submit", r#"{"requestId":"","result":"답"}"#),
        ("submit", r#"{"requestId":"a1","result":""}"#),
        ("submit", r#"{"requestId":"a1","result":{"answer":"답"}}"#),
        ("submit", long_id.as_str()),
        ("fail", r#"{"requestId":"a1"}"#),
        ("fail", r#"{"requestId":"a1","code":""}"#),
        ("fail", long_message.as_str()),
        ("fail", r#"{"requestId":"a1","code":"x","result":"답"}"#),
    ] {
        bench.refuses(suffix, arguments);
    }
}

#[test]
fn agent_closed_request_is_a_tool_error() {
    let mut bench = agent_bench();
    bench.answer(r#"{"ok": false, "error": {"code": "request_not_found"}}"#);
    let reply = bench.call("submit", r#"{"requestId":"a1","result":"답"}"#);
    assert_eq!(reply.get("result").get("isError"), &Json::Bool(true), "{reply:?}");
}
