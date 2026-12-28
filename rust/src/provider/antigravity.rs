//! Antigravity CLI를 한 번 띄워 두고(`agy acp`, ACP) 같은 대화에 턴을 이어 보내는 세션.
//!
//! Antigravity 하나에 본 대화 하나를 두고, 보조 일은 다른 대화에서 돌린다. 저장 범위가 바뀌면 끄지 않고
//! 대화만 바꾼다.
//!
//! Antigravity에는 도구를 빼고 켜는 실행 인자가 없다. 그래서 작업 폴더에 모든 도구를 거절하는 훅 파일
//! (`.agents/hooks.json`)을 두고 그 폴더에서 켠다. 그 훅이 듣지 않아 도구가 실제로 돌았으면 턴을 멈추고
//! 답을 받지 않는다. 승인 요청은 모두 거절한다. 로그인은 이 세션이 대신 하지 않는다.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::provider::codex::{dict, make_folder, nested, os_text, RequestCheck, TextObserver};
use crate::provider::rpc::{Handler, RpcClient, WaitCheck};
use crate::provider::store::{extract_json_object, remaining_request_timeout, ConversationStream, SessionIds};
use crate::provider::{process, Failure};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

pub use crate::provider::claude::DEFAULT_SYSTEM_PROMPT;

const PROVIDER: &str = "antigravity";
const RPC_NAME: &str = "antigravity-acp";
/// 턴 하나가 끝나기를 기다리는 시간(초)의 기본값과 최솟값.
const DEFAULT_TURN_SECONDS: u64 = 105;
const MIN_TURN_SECONDS: u64 = 10;
/// 턴이 아닌 요청(첫 인사, 대화 열기·잇기·닫기, 모델·추론량 바꾸기)을 기다리는 시간(초).
const SETUP_SECONDS: f64 = 30.0;
/// 멈추라고 한 뒤 Antigravity가 그 턴을 끝냈다고 답하기를 기다리는 시간(초). 넘으면 끈다.
const CANCEL_SECONDS: f64 = 3.0;
/// 대화 기록에서 메모리에 들고 있는 끝부분의 개수.
const CONVERSATION_TAIL: usize = 128;
const WORKSPACE_FOLDER: &str = "antigravity-workspace";
/// Antigravity가 작업 폴더에서 훅을 읽는 자리.
const HOOK_FOLDER: &str = ".agents";
const HOOK_FILE: &str = "hooks.json";
/// 도구를 부르기 전에 도는 훅이 내는 답. Antigravity는 이 답을 받으면 그 도구를 돌리지 않는다.
const HOOK_COMMAND: &str = "echo {\"decision\":\"deny\",\"reason\":\"Tools are off for game runtime answers.\"}";
/// Antigravity가 대화마다 알려 주는 설정 칸의 이름.
const MODEL_OPTION: &str = "model";
const EFFORT_OPTION: &str = "thought_level";
const TOOL_RAN: &str = "Antigravity ran a tool although tools are denied; the answer was not accepted.";

pub struct AntigravityOptions {
    /// 턴 하나가 끝나기를 기다리는 시간(초). 10보다 작으면 10이다.
    pub timeout_seconds: u64,
    /// Antigravity 실행 파일. 없으면 PATH에서 `agy`를 찾는다.
    pub command: Option<String>,
    /// 비워 두면 Antigravity가 고른 모델로 돈다.
    pub model: String,
    /// 비워 두면 추론량을 건드리지 않는다.
    pub reasoning_effort: String,
    /// Antigravity의 기본 지시문 뒤에 붙는다. 기본 지시문을 갈아 끼우는 길은 없다.
    pub system_prompt: String,
    /// 한 번 쓰고 버리는 보조 대화의 이름. 요청마다 새 대화를 열고 턴이 끝나면 닫는다.
    pub stateless_utility_channels: Vec<String>,
    /// 작업 폴더를 둘 곳. 여러 저장 범위가 Antigravity 하나를 함께 쓸 때 범위 폴더 밖에 둔다. 없으면 상태 폴더다.
    pub transport_root: Option<PathBuf>,
}

impl Default for AntigravityOptions {
    fn default() -> Self {
        AntigravityOptions {
            timeout_seconds: DEFAULT_TURN_SECONDS,
            command: None,
            model: String::new(),
            reasoning_effort: String::new(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            stateless_utility_channels: Vec::new(),
            transport_root: None,
        }
    }
}

pub struct AntigravitySession {
    state_root: PathBuf,
    workspace: PathBuf,
    workspace_text: String,
    timeout_seconds: f64,
    cancel_seconds: f64,
    command: String,
    model: String,
    reasoning_effort: String,
    system_prompt: String,
    stateless_channels: HashSet<String>,
    descriptor: SessionIds,
    memory_stream: ConversationStream,
    /// 본 대화의 ID. 저장된 것이거나 이번에 연 것이다. 아직 없으면 빈 글이다.
    primary_id: String,
    /// 본 대화의 ID를 저장했다. 답을 한 번 받은 뒤에만 저장한다.
    primary_saved: bool,
    /// 이 실행에서 연 보조 대화의 ID. Antigravity가 떠 있는 동안만 이어진다.
    utility_ids: HashMap<String, String>,
    rpc: Option<RpcClient>,
    /// 저장된 대화를 다시 올릴 수 있다고 Antigravity가 알렸다.
    can_load: bool,
    /// 지금 떠 있는 Antigravity에 올라와 있는 대화.
    loaded: HashSet<String>,
    /// 대화마다 Antigravity가 알린 설정 칸의 지금 값: 대화 ID → (칸 이름 → 값).
    current: HashMap<String, HashMap<String, String>>,
    last_requested_model: String,
    last_confirmed_model: String,
    last_confirmed_reasoning_effort: String,
    /// 게임이 준 기한(Unix ms). 0이면 없다. 요청마다 남은 시간만큼만 기다린다.
    pub request_deadline_unix_ms: u64,
    /// 턴을 기다리는 동안 불리는 확인 함수. 오류를 돌려주면 턴을 멈추라고 알리고 그 오류를 낸다.
    pub request_wait_check: Option<RequestCheck>,
    /// 쓰는 중인 본 대화의 글을 받는 함수.
    pub on_primary_text: Option<TextObserver>,
}

fn not_started() -> Failure {
    Failure::Runtime("Antigravity ACP is not started".to_string())
}

fn os_failure(error: std::io::Error) -> Failure {
    Failure::os(&error)
}

/// `str(first or second or "").strip()`.
fn first_text(first: &str, second: &str) -> String {
    PyStr::from(if first.is_empty() { second } else { first }).strip().to_string_lossy()
}

/// 글인 칸의 값. 없거나 글이 아니면 빈 글이다.
fn text_of(value: Option<&Val>) -> String {
    match value {
        Some(Val::Str(text)) => text.to_string_lossy(),
        _ => String::new(),
    }
}

fn is_text(value: Option<&Val>, expected: &str) -> bool {
    matches!(value, Some(Val::Str(text)) if text.eq_str(expected))
}

/// Antigravity가 JSON-RPC 오류로 답했을 때 그 오류 번호. 그런 실패가 아니면 빈 글이다.
fn rpc_code(failure: &Failure) -> String {
    match failure {
        Failure::Rpc { error: Val::Dict(fields), .. } => fields.get("code").map_or_else(String::new, |code| code.py_str().to_string_lossy()),
        _ => String::new(),
    }
}

/// Antigravity의 거절을 게임이 가를 수 있는 문장으로 바꾼다. 저장된 대화 ID는 건드리지 않는다.
fn explained(failure: Failure) -> Failure {
    let code = rpc_code(&failure);
    let detail = failure.message().to_lowercase();
    if code == "-32002" {
        return Failure::Runtime(format!("Antigravity could not find the saved conversation; the stored session was preserved. {}", failure.message()));
    }
    if code == "-32000" && ["auth", "log in", "login", "sign in", "signed in"].iter().any(|word| detail.contains(word)) {
        return Failure::Runtime(format!("Antigravity is not authenticated: {}", failure.message()));
    }
    failure
}

/// 모르는 모델·추론량에 Antigravity가 주는 거절(-32602, JSON-RPC의 "Invalid params")을 그 뜻대로 적는다.
/// 게임에는 `model_rejected`로 간다.
fn refused_setting(option: &str, requested: &str, failure: Failure) -> Failure {
    if rpc_code(&failure) != "-32602" {
        return failure;
    }
    Failure::Runtime(format!("Antigravity refused the {option} \"{requested}\" (invalid params): {}", failure.message()))
}

/// 작업 폴더에 두는 훅 파일의 내용. 어떤 도구든 부르기 전에 거절하게 한다.
fn hook_text() -> String {
    let hook = dict([("type", Val::str("command")), ("command", Val::str(HOOK_COMMAND))]);
    let rule = dict([("matcher", Val::str("*")), ("hooks", Val::List(vec![Val::Dict(hook)]))]);
    let events = dict([("PreToolUse", Val::List(vec![Val::Dict(rule)]))]);
    pyjson::dumps(&Val::Dict(dict([("game-runtime-no-tools", Val::Dict(events))])), pyjson::LINE).to_string_lossy()
}

/// 폴더 안에 `allowed` 하나만 있는가. 없는 폴더와 빈 폴더도 참이다.
fn holds_only(folder: &Path, allowed: &str, is_folder: bool) -> Result<bool, Failure> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(os_failure(error)),
    };
    for entry in entries {
        let entry = entry.map_err(os_failure)?;
        let kind = entry.file_type().map_err(os_failure)?;
        if entry.file_name() != OsStr::new(allowed) || kind.is_symlink() || kind.is_dir() != is_folder {
            return Ok(false);
        }
    }
    Ok(true)
}

impl AntigravitySession {
    pub fn new(state_root: &Path, options: AntigravityOptions) -> Result<Self, Failure> {
        let state_root = std::path::absolute(state_root).map_err(os_failure)?;
        make_folder(&state_root)?;
        let workspace = match &options.transport_root {
            Some(root) => std::path::absolute(root).map_err(os_failure)?.join(WORKSPACE_FOLDER),
            None => state_root.join(WORKSPACE_FOLDER),
        };
        make_folder(&workspace)?;
        let command = match options.command.filter(|command| !command.is_empty()) {
            Some(command) => command,
            None => process::find_program("agy", std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                .ok_or_else(|| Failure::Os("Antigravity CLI was not found. Verify `agy --version`.".to_string()))?,
        };
        let stripped = PyStr::from(options.system_prompt.as_str()).strip().to_string_lossy();
        let system_prompt = if stripped.is_empty() { DEFAULT_SYSTEM_PROMPT.to_string() } else { stripped };
        let descriptor = SessionIds::new(&state_root.join("provider_sessions.json"))?;
        let memory_stream = ConversationStream::open(&state_root.join("memory-stream").join("conversation.jsonl"), CONVERSATION_TAIL)?;
        let primary_id = descriptor.read_id(PROVIDER);
        Ok(AntigravitySession {
            state_root,
            workspace_text: os_text(&workspace),
            workspace,
            timeout_seconds: options.timeout_seconds.max(MIN_TURN_SECONDS) as f64,
            cancel_seconds: CANCEL_SECONDS,
            command,
            model: options.model,
            reasoning_effort: options.reasoning_effort,
            system_prompt,
            stateless_channels: options.stateless_utility_channels.into_iter().collect(),
            descriptor,
            memory_stream,
            primary_saved: !primary_id.is_empty(),
            primary_id,
            utility_ids: HashMap::new(),
            rpc: None,
            can_load: false,
            loaded: HashSet::new(),
            current: HashMap::new(),
            last_requested_model: String::new(),
            last_confirmed_model: String::new(),
            last_confirmed_reasoning_effort: String::new(),
            request_deadline_unix_ms: 0,
            request_wait_check: None,
            on_primary_text: None,
        })
    }

    /// 턴 하나가 끝나기를 기다리는 시간(초)을 바꾼다.
    pub fn set_timeout_seconds(&mut self, seconds: f64) {
        self.timeout_seconds = seconds;
    }

    /// 본 대화의 ID. 아직 열지 않았으면 빈 글이다.
    pub fn session_id(&self) -> &str {
        &self.primary_id
    }

    /// 마지막 요청이 고른 모델. 고르지 않았으면 빈 글이다.
    pub fn last_requested_model(&self) -> &str {
        &self.last_requested_model
    }

    /// 마지막 요청에서 Antigravity가 쓰고 있다고 알린 모델. 알리지 않았으면 빈 글이다.
    pub fn last_confirmed_model(&self) -> &str {
        &self.last_confirmed_model
    }

    /// 마지막 요청에서 Antigravity가 쓰고 있다고 알린 추론량. 알리지 않았으면 빈 글이다.
    pub fn last_confirmed_reasoning_effort(&self) -> &str {
        &self.last_confirmed_reasoning_effort
    }

    fn request_timeout(&self, maximum: f64) -> Result<f64, Failure> {
        remaining_request_timeout(self.request_deadline_unix_ms, maximum)
    }

    /// 작업 폴더에 훅 파일만 있게 한다. 다른 파일이 있으면 켜지 않는다. Antigravity는 작업 폴더의 지시 파일과
    /// `.agents` 아래의 설정을 읽어 들이므로, 누가 넣어 둔 파일이 있으면 도구를 막아 둔 것이 달라질 수 있다.
    fn prepare_workspace(&self) -> Result<(), Failure> {
        let hook_folder = self.workspace.join(HOOK_FOLDER);
        if !holds_only(&self.workspace, HOOK_FOLDER, true)? || !holds_only(&hook_folder, HOOK_FILE, false)? {
            return Err(Failure::Value("The Antigravity workspace folder may hold nothing but the tool-denying hook file.".to_string()));
        }
        make_folder(&hook_folder)?;
        let (file, text) = (hook_folder.join(HOOK_FILE), hook_text());
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&file, &text).map_err(os_failure)?;
        }
        Ok(())
    }

    /// Antigravity에 요청 하나를 보내고 답을 기다린다. 꺼져 있으면 다시 띄우지 않고 실패한다.
    fn request(&mut self, method: &str, params: Dict, timeout: f64, handler: Option<Handler>, check: Option<WaitCheck>) -> Result<Dict, Failure> {
        let rpc = self.rpc.as_mut().ok_or_else(not_started)?;
        if !rpc.is_running() {
            return Err(not_started());
        }
        rpc.request(method, Some(Val::Dict(params)), timeout, handler, check).map_err(explained)
    }

    fn close_rpc(&mut self) {
        if let Some(mut rpc) = self.rpc.take() {
            rpc.close();
        }
    }

    /// Antigravity를 띄우고 인사한다. 이미 떠 있으면 아무것도 하지 않는다. 대화는 여기서 열지 않는다.
    pub fn start(&mut self) -> Result<(), Failure> {
        if self.rpc.as_mut().is_some_and(RpcClient::is_running) {
            return Ok(());
        }
        self.close_rpc();
        self.loaded.clear();
        self.current.clear();
        self.utility_ids.clear();
        if !self.primary_saved {
            // 답을 받지 못한 채 꺼진 대화는 이어 가지 않는다.
            self.primary_id.clear();
        }
        self.prepare_workspace()?;
        let command = vec![self.command.clone(), "acp".to_string()];
        let mut rpc = RpcClient::new(command, Some(self.workspace.clone()), Vec::new(), true, RPC_NAME)?;
        rpc.start()?;
        self.rpc = Some(rpc);
        let greeted = self.greet();
        if greeted.is_err() {
            self.close_rpc();
        }
        greeted
    }

    fn greet(&mut self) -> Result<(), Failure> {
        let no_files = dict([("readTextFile", Val::Bool(false)), ("writeTextFile", Val::Bool(false))]);
        let params = dict([
            ("protocolVersion", Val::int(1)),
            ("clientCapabilities", Val::Dict(dict([("fs", Val::Dict(no_files)), ("terminal", Val::Bool(false))]))),
            ("clientInfo", Val::Dict(dict([("name", Val::str("game-runtime-mcp-host")), ("version", Val::str(env!("CARGO_PKG_VERSION")))]))),
        ]);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        // Antigravity가 로그인 방법을 알려 와도 로그인을 요청하지 않는다.
        let init = self.request("initialize", params, timeout, None, None)?;
        self.can_load = nested(&init, "agentCapabilities").and_then(|capabilities| capabilities.get("loadSession")).is_some_and(Val::truthy);
        Ok(())
    }

    fn session_params(&self, session_id: Option<&str>) -> Dict {
        let mut params = Dict::new();
        if let Some(session_id) = session_id {
            params.set("sessionId", Val::str(session_id));
        }
        params.set("cwd", Val::str(&self.workspace_text));
        params.set("mcpServers", Val::List(Vec::new()));
        let prompt = dict([("append", Val::str(&self.system_prompt))]);
        params.set("_meta", Val::Dict(dict([(PROVIDER, Val::Dict(dict([("systemPrompt", Val::Dict(prompt))])))])));
        params
    }

    /// Antigravity가 답에 실어 보낸 설정 칸의 지금 값을 기억해 둔다.
    fn capture(&mut self, session_id: &str, result: &Dict) {
        let Some(Val::List(options)) = result.get("configOptions") else { return };
        let known = self.current.entry(session_id.to_string()).or_default();
        for option in options.iter().filter_map(Val::as_dict) {
            if let (Some(Val::Str(id)), Some(Val::Str(value))) = (option.get("id"), option.get("currentValue")) {
                known.insert(id.to_string_lossy(), value.to_string_lossy());
            }
        }
    }

    fn current_value(&self, session_id: &str, option: &str) -> String {
        self.current.get(session_id).and_then(|known| known.get(option)).cloned().unwrap_or_default()
    }

    fn new_session(&mut self) -> Result<String, Failure> {
        let params = self.session_params(None);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let result = self.request("session/new", params, timeout, None, None)?;
        let session_id = text_of(result.get("sessionId"));
        if session_id.is_empty() {
            return Err(Failure::Runtime("Antigravity returned no session ID.".to_string()));
        }
        self.capture(&session_id, &result);
        self.loaded.insert(session_id.clone());
        Ok(session_id)
    }

    /// 저장된 대화를 Antigravity에 다시 올린다. 모델과 추론량은 올릴 때 Antigravity의 기본으로 돌아가 있다.
    fn load_session(&mut self, session_id: &str) -> Result<(), Failure> {
        // 저장된 이야기를 말없이 빈 대화로 바꾸지 않는다.
        if !self.can_load {
            return Err(Failure::Runtime("Antigravity cannot restore the saved session.".to_string()));
        }
        let params = self.session_params(Some(session_id));
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let loaded = self.request("session/load", params, timeout, None, None)?;
        self.capture(session_id, &loaded);
        self.loaded.insert(session_id.to_string());
        Ok(())
    }

    /// 본 대화를 쓸 수 있게 한다. 저장된 것이 있으면 올리고 없으면 새로 연다.
    fn primary_session(&mut self) -> Result<String, Failure> {
        if self.primary_id.is_empty() {
            self.primary_id = self.new_session()?;
        } else if !self.loaded.contains(&self.primary_id) {
            let session_id = self.primary_id.clone();
            self.load_session(&session_id)?;
        }
        Ok(self.primary_id.clone())
    }

    /// 대화 하나를 Antigravity에서 내린다. 내리지 못해도 넘어간다.
    fn forget(&mut self, session_id: &str) {
        self.loaded.remove(session_id);
        self.current.remove(session_id);
        let _ = self.request("session/close", dict([("sessionId", Val::str(session_id))]), SETUP_SECONDS, None, None);
    }

    /// Antigravity를 끄지 않고 다른 저장 범위의 대화로 바꾼다. 그 범위의 본 대화는 첫 턴을 보낼 때 올리거나 연다.
    pub fn switch_scope(&mut self, scope_root: &Path) -> Result<(), Failure> {
        let root = std::path::absolute(scope_root).map_err(os_failure)?;
        if root == self.state_root {
            return Ok(());
        }
        make_folder(&root)?;
        let descriptor = SessionIds::new(&root.join("provider_sessions.json"))?;
        let stream = ConversationStream::open(&root.join("memory-stream").join("conversation.jsonl"), CONVERSATION_TAIL)?;
        // 앞 범위의 보조 대화와, 답을 받지 못해 저장하지 않은 본 대화는 다시 쓰지 않는다.
        let mut dropped: Vec<String> = self.utility_ids.drain().map(|(_, session_id)| session_id).collect();
        if !self.primary_saved && !self.primary_id.is_empty() {
            dropped.push(self.primary_id.clone());
        }
        for session_id in dropped {
            self.forget(&session_id);
        }
        self.memory_stream.close();
        self.memory_stream = stream;
        self.state_root = root;
        self.primary_id = descriptor.read_id(PROVIDER);
        self.primary_saved = !self.primary_id.is_empty();
        self.descriptor = descriptor;
        Ok(())
    }

    /// 이 대화의 설정 칸 하나를 `requested`로 맞추고, Antigravity가 알린 지금 값을 돌려준다.
    /// 값은 여기서 가리지 않고 Antigravity가 판정하게 넘긴다.
    fn choose(&mut self, session_id: &str, option: &str, requested: &str) -> Result<String, Failure> {
        let current = self.current_value(session_id, option);
        if requested.is_empty() || requested == current {
            return Ok(current);
        }
        // 기억해 둔 값은 이번에 바꿔 달라는 요청의 확인이 아니다.
        if let Some(known) = self.current.get_mut(session_id) {
            known.remove(option);
        }
        let params = dict([("sessionId", Val::str(session_id)), ("configId", Val::str(option)), ("value", Val::str(requested))]);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let result = self.request("session/set_config_option", params, timeout, None, None).map_err(|failure| refused_setting(option, requested, failure))?;
        self.capture(session_id, &result);
        let confirmed = self.current_value(session_id, option);
        if !confirmed.is_empty() && confirmed != requested {
            return Err(Failure::Runtime(format!("Antigravity {option} mismatch: requested {requested}, reported {confirmed}.")));
        }
        Ok(confirmed)
    }

    /// 턴을 멈추라고 알린다. 멈췄다는 답이 오면 켜 둔 채 다음 턴에 쓰고, 오지 않으면 끈다.
    fn cancel(&mut self, session_id: &str) {
        let seconds = self.cancel_seconds;
        let Some(rpc) = self.rpc.as_mut() else { return };
        // 확인 함수를 주면 짧게 끊어 기다리므로, Antigravity가 그사이 끝나 버린 것을 곧바로 안다.
        let mut still_waiting = || Ok(());
        let mut is_reply = |message: &Dict| message.get("method").is_none() && message.get("id").is_some();
        let stopped = rpc.is_running()
            && rpc.notify("session/cancel", Some(Val::Dict(dict([("sessionId", Val::str(session_id))])))).is_ok()
            && rpc.wait_for_notification(&mut is_reply, seconds, None, Some(&mut still_waiting)).is_ok();
        if !stopped {
            self.close_rpc();
        }
    }

    /// 프롬프트 하나를 보내고 답 글에서 JSON 객체를 꺼낸다.
    fn prompt_turn(&mut self, session_id: &str, primary: bool, prompt: &str, output_schema: &Dict) -> Result<Dict, Failure> {
        let mut text = PyStr::from(prompt);
        if output_schema.is_empty() {
            text.push_str("\nReturn only a JSON object.");
        } else {
            text.push_str("\nReturn only a JSON object matching this schema:\n");
            text.push_py(&pyjson::dumps(&Val::Dict(output_schema.clone()), pyjson::TEXT));
        }
        let params = dict([
            ("sessionId", Val::str(session_id)),
            ("prompt", Val::List(vec![Val::Dict(dict([("type", Val::str("text")), ("text", Val::Str(text))]))])),
        ]);
        let timeout = self.request_timeout(self.timeout_seconds)?;

        let mut chunks = PyStr::new();
        // 부른 도구 가운데 거절로 끝나지 않은 것.
        let mut not_denied: HashSet<String> = HashSet::new();
        let ran = Cell::new(false);
        let result = {
            let AntigravitySession { rpc, request_wait_check, on_primary_text, .. } = self;
            let rpc = rpc.as_mut().ok_or_else(not_started)?;
            if !rpc.is_running() {
                return Err(not_started());
            }
            let mut observer = if primary { on_primary_text.as_mut() } else { None };
            let (chunks, not_denied, ran) = (&mut chunks, &mut not_denied, &ran);
            let mut receive = |message: &Dict| {
                let Some(params) = nested(message, "params") else { return };
                if !is_text(message.get("method"), "session/update") || !is_text(params.get("sessionId"), session_id) {
                    return;
                }
                let Some(update) = nested(params, "update") else { return };
                let kind = text_of(update.get("sessionUpdate"));
                if kind == "agent_message_chunk" {
                    if let Some(Val::Str(chunk)) = nested(update, "content").and_then(|content| content.get("text")) {
                        chunks.push_py(chunk);
                        if let Some(observer) = observer.as_mut() {
                            observer(chunks);
                        }
                    }
                } else if kind == "tool_call" || kind == "tool_call_update" {
                    let call = text_of(update.get("toolCallId"));
                    if is_text(update.get("status"), "failed") {
                        not_denied.remove(&call);
                    } else {
                        ran.set(ran.get() || is_text(update.get("status"), "completed"));
                        not_denied.insert(call);
                    }
                }
            };
            let mut check = || -> Result<(), Failure> {
                if ran.get() {
                    return Err(Failure::Runtime(TOOL_RAN.to_string()));
                }
                match request_wait_check.as_mut() {
                    Some(game) => game(),
                    None => Ok(()),
                }
            };
            rpc.request("session/prompt", Some(Val::Dict(params)), timeout, Some(&mut receive), Some(&mut check))
        };
        if ran.get() || (result.is_ok() && !not_denied.is_empty()) {
            // 훅이 듣지 않았다. 다음에 켤 때 훅 파일을 다시 두고 읽게 끈다.
            if let Some(rpc) = self.rpc.as_mut() {
                let _ = rpc.notify("session/cancel", Some(Val::Dict(dict([("sessionId", Val::str(session_id))]))));
            }
            self.close_rpc();
            return Err(Failure::Runtime(TOOL_RAN.to_string()));
        }
        let result = match result.map_err(explained) {
            Ok(result) => result,
            // Antigravity가 오류로 답했으면 그 턴은 이미 끝났다.
            Err(failure @ Failure::Rpc { .. }) => return Err(failure),
            Err(failure) => {
                // 턴이 아직 돌고 있을 수 있다. 다음 요청을 받기 전에 멈추라고 알린다.
                self.cancel(session_id);
                return Err(failure);
            }
        };
        if !is_text(result.get("stopReason"), "end_turn") {
            let reason = result.get("stopReason").map_or_else(String::new, |reason| reason.py_str().to_string_lossy());
            return Err(Failure::Runtime(format!("Antigravity did not complete its response: {reason}")));
        }
        extract_json_object(&chunks)
    }

    fn turn_on(&mut self, session_id: &str, primary: bool, model: &str, effort: &str, prompt: &str, output_schema: &Dict) -> Result<Dict, Failure> {
        self.last_confirmed_model = self.choose(session_id, MODEL_OPTION, model)?;
        self.last_confirmed_reasoning_effort = self.choose(session_id, EFFORT_OPTION, effort)?;
        self.prompt_turn(session_id, primary, prompt, output_schema)
    }

    fn generate_on(&mut self, channel: &str, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        let model = first_text(model, &self.model);
        let reasoning_effort = first_text(reasoning_effort, &self.reasoning_effort);
        self.last_requested_model = model.clone();
        self.last_confirmed_model.clear();
        self.last_confirmed_reasoning_effort.clear();
        if let Some(check) = self.request_wait_check.as_mut() {
            check()?;
        }
        self.start()?;
        let stateless = self.stateless_channels.contains(channel);
        let session_id = if channel.is_empty() {
            self.primary_session()?
        } else if stateless {
            self.new_session()?
        } else if let Some(session_id) = self.utility_ids.get(channel) {
            session_id.clone()
        } else {
            let session_id = self.new_session()?;
            self.utility_ids.insert(channel.to_string(), session_id.clone());
            session_id
        };

        let started = Instant::now();
        let turned = self.turn_on(&session_id, channel.is_empty(), &model, &reasoning_effort, prompt, output_schema);
        if stateless {
            self.forget(&session_id);
        }
        let generated = turned?;

        // 답이 제대로 나온 대화만 이어 갈 대화로 적는다.
        if channel.is_empty() && !self.primary_saved {
            self.descriptor.write_id(PROVIDER, &session_id)?;
            self.primary_saved = true;
        }
        let elapsed = (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
        let payload = dict([
            ("user", Val::str(prompt)),
            ("assistant", Val::Dict(generated.clone())),
            ("channel", Val::str(channel)),
            ("elapsedSeconds", Val::Float(elapsed)),
        ]);
        self.memory_stream.append(if channel.is_empty() { "turn" } else { "utility-turn" }, PROVIDER, &session_id, payload)?;
        Ok(generated)
    }

    /// 본 대화에 턴 하나를 보낸다. `model`과 `reasoning_effort`가 빈 글이면 세션을 만들 때 준 값을 쓴다.
    pub fn generate(&mut self, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.generate_on("", prompt, output_schema, model, reasoning_effort)
    }

    /// 보조 일을 그 이름(`channel`)의 다른 대화에서 돌린다. 대화는 Antigravity가 떠 있는 동안만 이어진다.
    pub fn generate_utility(&mut self, channel: &str, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.generate_on(if channel.is_empty() { "utility" } else { channel }, prompt, output_schema, model, reasoning_effort)
    }

    pub fn close(&mut self) {
        self.close_rpc();
        self.utility_ids.clear();
        self.memory_stream.close();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;
    use crate::provider::testkit::{fake_agent, TempFolder};

    const CAN_LOAD: &str = "{\"agentCapabilities\":{\"loadSession\":true}}";
    const END: &str = "wait-eof\n";
    const ANSWER: &str = "{\"answer\":\"ok\"}";
    const DONE: &str = "send {\"id\":{id},\"result\":{\"stopReason\":\"end_turn\"}}\n";

    fn quote(text: &str) -> String {
        pyjson::dumps(&Val::str(text), pyjson::LINE).to_string_lossy()
    }

    /// 첫 인사. 띄울 때 받은 명령줄 인자도 적어 둔다.
    fn hello(answer: &str) -> String {
        format!("log-args\nexpect \"method\":\"initialize\"\nsend {{\"id\":{{id}},\"result\":{answer}}}\n")
    }

    /// 요청 하나를 받고 답한다. `matching`은 받은 줄에 들어 있어야 하는 조각이다(` && `로 여러 개).
    fn reply(method: &str, matching: &str, result: &str) -> String {
        let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
        format!("expect \"method\":\"{method}\"{condition}\nsend {{\"id\":{{id}},\"result\":{result}}}\n")
    }

    fn refuse(method: &str, code: &str, message: &str) -> String {
        format!("expect \"method\":\"{method}\"\nsend {{\"id\":{{id}},\"error\":{{\"code\":{code},\"message\":\"{message}\"}}}}\n")
    }

    fn in_session(id: &str) -> String {
        format!("\"sessionId\":\"{id}\"")
    }

    /// Antigravity가 답에 싣는 설정 칸: 지금 모델과 추론량.
    fn settings(model: &str, effort: &str) -> String {
        format!(
            "\"configOptions\":[{{\"id\":\"model\",\"category\":\"model\",\"currentValue\":\"{model}\"}},\
             {{\"id\":\"thought_level\",\"category\":\"thought_level\",\"currentValue\":\"{effort}\"}},{{\"id\":\"mode\",\"currentValue\":\"default\"}}]"
        )
    }

    /// 새 대화. 모델은 `m-1`, 추론량은 `high`로 열린다.
    fn new_session(id: &str) -> String {
        reply("session/new", "", &format!("{{\"sessionId\":\"{id}\",{}}}", settings("m-1", "high")))
    }

    fn load(id: &str) -> String {
        reply("session/load", &in_session(id), &format!("{{\"sessionId\":\"{id}\",{}}}", settings("default-model", "high")))
    }

    fn set(id: &str, option: &str, value: &str, reported: &str) -> String {
        let matching = format!("{} && \"configId\":\"{option}\" && \"value\":\"{value}\"", in_session(id));
        reply("session/set_config_option", &matching, &format!("{{{reported}}}"))
    }

    fn update(id: &str, body: &str) -> String {
        format!("send {{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"{id}\",\"update\":{{{body}}}}}}}\n")
    }

    fn chunk(id: &str, text: &str) -> String {
        update(id, &format!("\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"type\":\"text\",\"text\":{}}}", quote(text)))
    }

    fn tool(id: &str, kind: &str, status: &str) -> String {
        update(id, &format!("\"sessionUpdate\":\"{kind}\",\"toolCallId\":\"call-1\",\"name\":\"read_file\",\"status\":\"{status}\""))
    }

    fn asked(id: &str, matching: &str) -> String {
        let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
        format!("expect \"method\":\"session/prompt\" && {}{condition}\n", in_session(id))
    }

    /// 프롬프트 하나: 받고, 답 글을 조각으로 보내고, 끝났다고 답한다.
    fn prompt(id: &str) -> String {
        asked(id, "") + &chunk(id, ANSWER) + DONE
    }

    fn closed(id: &str) -> String {
        reply("session/close", &in_session(id), "{}")
    }

    fn schema() -> Dict {
        dict([("type", Val::str("object"))])
    }

    fn text(value: &Dict) -> String {
        pyjson::dumps(&Val::Dict(value.clone()), pyjson::LINE).to_string_lossy()
    }

    fn field(value: &Dict, key: &str) -> String {
        value.get(key).map_or_else(String::new, |field| field.py_str().to_string_lossy())
    }

    fn message_of(result: Result<impl std::fmt::Debug, Failure>) -> String {
        match result {
            Err(failure) => failure.message().to_string(),
            Ok(value) => panic!("no failure: {value:?}"),
        }
    }

    /// 가짜 Antigravity 하나와 세션이 쓸 폴더. 가짜는 `agy.cmd`로 감싸 띄운다.
    struct Stage {
        folder: TempFolder,
        command: String,
    }

    impl Stage {
        /// `next-launch`로 나눈 대본은 켤 때마다 다음 부분을 따른다.
        fn new(label: &str, script: &str) -> Self {
            let folder = TempFolder::new(label);
            let script = folder.write("script.txt", script);
            let shim = format!("@\"{}\" \"{}\" --log \"{}\" %*\r\n", fake_agent(), script, folder.file("received.log"));
            let command = folder.write("agy.cmd", &shim);
            Stage { folder, command }
        }

        fn state(&self) -> PathBuf {
            PathBuf::from(self.folder.file("state"))
        }

        fn workspace(&self) -> PathBuf {
            self.state().join(WORKSPACE_FOLDER)
        }

        fn session(&self, options: AntigravityOptions) -> AntigravitySession {
            let options = AntigravityOptions { command: Some(self.command.clone()), ..options };
            AntigravitySession::new(&self.state(), options).unwrap()
        }

        /// 다시 켠 것처럼, 대화 ID가 이미 저장된 상태로 만든다.
        fn store_id(&self, scope: &Path, id: &str) {
            SessionIds::new(&scope.join("provider_sessions.json")).unwrap().write_id(PROVIDER, id).unwrap();
        }

        fn stored_id(&self, scope: &Path) -> String {
            SessionIds::new(&scope.join("provider_sessions.json")).unwrap().read_id(PROVIDER)
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.folder.file("received.log")).unwrap_or_default().lines().map(str::to_string).collect()
        }

        /// 가짜 Antigravity가 받은 요청과 알림을 받은 순서대로: (이름, 인자).
        fn calls(&self) -> Vec<(String, Dict)> {
            let mut calls = Vec::new();
            for line in self.log().iter().filter(|line| line.starts_with('{')) {
                let Ok(Val::Dict(message)) = pyjson::loads(&PyStr::from(line.as_str())) else { panic!("not JSON: {line}") };
                if message.get("method").is_some() {
                    assert!(is_text(message.get("jsonrpc"), "2.0"), "{line}");
                    calls.push((field(&message, "method"), nested(&message, "params").cloned().unwrap_or_default()));
                }
            }
            calls
        }

        fn names(&self) -> Vec<String> {
            self.calls().into_iter().map(|(name, _)| name).collect()
        }

        fn params(&self, method: &str) -> Vec<Dict> {
            self.calls().into_iter().filter(|(name, _)| name == method).map(|(_, params)| params).collect()
        }

        fn count(&self, method: &str) -> usize {
            self.params(method).len()
        }

        /// 가짜 Antigravity가 `method`를 `count`번 받을 때까지 잠깐 기다린다. 끈 뒤에도 가짜는 받아 둔 줄을 마저 읽는다.
        fn wait_for(&self, method: &str, count: usize) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.count(method) < count && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(self.count(method), count, "{method}: {:?}", self.log());
        }

        /// 띄운 횟수만큼, 받은 명령줄 인자.
        fn launches(&self) -> Vec<String> {
            self.log().into_iter().filter(|line| line.starts_with("args ")).collect()
        }

        fn memory(&self, scope: &Path) -> Vec<Dict> {
            let records = std::fs::read_to_string(scope.join("memory-stream").join("conversation.jsonl")).unwrap();
            records
                .lines()
                .map(|line| match pyjson::loads(&PyStr::from(line)).unwrap() {
                    Val::Dict(record) => record,
                    other => panic!("not an object: {other:?}"),
                })
                .collect()
        }
    }

    #[test]
    fn process_and_conversations_survive_turns_and_the_workspace_denies_tools() {
        let script = hello(CAN_LOAD)
            + &new_session("p-1")
            + &asked("p-1", "first")
            + &chunk("p-1", "{\"answer\":")
            + &chunk("p-1", "\"ok\"}")
            + DONE
            + &prompt("p-1")
            + &new_session("u-1")
            + &prompt("u-1")
            + &prompt("u-1")
            + &new_session("s-1")
            + &prompt("s-1")
            + &closed("s-1")
            + &prompt("p-1")
            + END;
        let stage = Stage::new("antigravity turns", &script);
        let mut session = stage.session(AntigravityOptions {
            model: "m-1".to_string(),
            system_prompt: "  Speak for the game.\nOne line.  ".to_string(),
            stateless_utility_channels: vec!["once".to_string()],
            ..AntigravityOptions::default()
        });
        let partial: Rc<RefCell<Vec<String>>> = Rc::default();
        let seen = partial.clone();
        session.on_primary_text = Some(Box::new(move |text: &PyStr| seen.borrow_mut().push(text.to_string_lossy())));

        assert_eq!(stage.stored_id(&stage.state()), "");
        assert_eq!(text(&session.generate("first", &schema(), "", "").unwrap()), ANSWER);
        assert_eq!(stage.stored_id(&stage.state()), "p-1");
        assert_eq!((session.session_id(), session.last_requested_model(), session.last_confirmed_model()), ("p-1", "m-1", "m-1"));
        assert_eq!(session.last_confirmed_reasoning_effort(), "high");
        session.generate("second", &Dict::new(), "", "").unwrap();
        session.generate_utility("notes", "third", &schema(), "", "").unwrap();
        session.generate_utility("notes", "fourth", &schema(), "", "").unwrap();
        session.generate_utility("once", "fifth", &schema(), "", "").unwrap();
        session.generate("sixth", &schema(), "", "").unwrap();
        // 쓰는 중인 글은 본 대화의 것만 알린다.
        assert_eq!(partial.borrow()[..2], ["{\"answer\":".to_string(), ANSWER.to_string()]);
        assert_eq!(partial.borrow().len(), 4);
        session.close();

        // 한 번만 띄웠고, 받은 인자는 `acp` 하나다.
        let launches = stage.launches();
        assert_eq!(launches.len(), 1, "{launches:?}");
        assert!(launches[0].ends_with(", \"acp\"]"), "{}", launches[0]);
        assert_eq!(
            stage.names(),
            [
                "initialize", "session/new", "session/prompt", "session/prompt", "session/new", "session/prompt", "session/prompt", "session/new",
                "session/prompt", "session/close", "session/prompt"
            ]
        );
        // 작업 폴더에서 켰고, 그 폴더에는 모든 도구를 거절하는 훅 파일만 있다.
        let hooks = std::fs::read_to_string(stage.workspace().join(".agents").join("hooks.json")).unwrap();
        assert!(hooks.contains("\"PreToolUse\"") && hooks.contains("\"matcher\":\"*\"") && hooks.contains("\\\"decision\\\":\\\"deny\\\""), "{hooks}");
        let opened = &stage.params("session/new")[0];
        assert_eq!(field(opened, "cwd"), os_text(&stage.workspace()));
        assert_eq!(field(opened, "mcpServers"), "[]");
        let appended = nested(opened, "_meta").and_then(|meta| nested(meta, "antigravity")).and_then(|meta| nested(meta, "systemPrompt")).unwrap();
        assert_eq!(field(appended, "append"), "Speak for the game.\nOne line.");
        let greeted = &stage.params("initialize")[0];
        assert_eq!(text(nested(greeted, "clientCapabilities").unwrap()), "{\"fs\":{\"readTextFile\":false,\"writeTextFile\":false},\"terminal\":false}");
        // 스키마가 있으면 프롬프트 끝에 붙이고, 없으면 JSON 객체만 달라고 한다.
        let prompts: Vec<String> = stage
            .params("session/prompt")
            .iter()
            .map(|params| match params.get("prompt") {
                Some(Val::List(parts)) => field(parts[0].as_dict().unwrap(), "text"),
                _ => String::new(),
            })
            .collect();
        assert_eq!(prompts[0], "first\nReturn only a JSON object matching this schema:\n{\"type\": \"object\"}");
        assert_eq!(prompts[1], "second\nReturn only a JSON object.");

        let memory = stage.memory(&stage.state());
        let kinds: Vec<(String, String)> = memory.iter().map(|record| (field(record, "type"), field(record, "providerSessionId"))).collect();
        let expected = [("turn", "p-1"), ("turn", "p-1"), ("utility-turn", "u-1"), ("utility-turn", "u-1"), ("utility-turn", "s-1"), ("turn", "p-1")];
        assert_eq!(kinds, expected.map(|(kind, id)| (kind.to_string(), id.to_string())));
    }

    #[test]
    fn saved_conversation_is_loaded_and_its_settings_are_applied_again() {
        let script = hello(CAN_LOAD)
            + &load("saved-1")
            + &set("saved-1", "model", "m-2", &settings("m-2", "high"))
            + &set("saved-1", "thought_level", "low", &settings("m-2", "low"))
            + &prompt("saved-1")
            // 같은 값이면 다시 바꾸지 않는다.
            + &prompt("saved-1")
            + &set("saved-1", "thought_level", "medium", &settings("m-2", "medium"))
            + &prompt("saved-1")
            + END;
        let stage = Stage::new("antigravity load", &script);
        stage.store_id(&stage.state(), "saved-1");
        let mut session =
            stage.session(AntigravityOptions { model: "m-2".to_string(), reasoning_effort: "low".to_string(), ..AntigravityOptions::default() });
        session.generate("one", &schema(), "", "").unwrap();
        assert_eq!((session.last_confirmed_model(), session.last_confirmed_reasoning_effort()), ("m-2", "low"));
        session.generate("two", &schema(), "", "").unwrap();
        session.generate("three", &schema(), "", "medium").unwrap();
        assert_eq!((session.session_id(), session.last_confirmed_reasoning_effort()), ("saved-1", "medium"));
        session.close();
        assert_eq!(stage.count("session/new"), 0);
        assert_eq!(stage.count("session/set_config_option"), 3);
        // 이어 올릴 때도 지시문을 다시 넘긴다.
        let loaded = &stage.params("session/load")[0];
        assert!(text(loaded).contains("\"systemPrompt\":{\"append\":"), "{}", text(loaded));
    }

    #[test]
    fn setting_that_antigravity_refuses_or_reports_differently_fails_without_a_prompt() {
        let script = hello(CAN_LOAD)
            + &new_session("p-1")
            + &refuse("session/set_config_option", "-32602", "Unknown model ID: nope")
            + &set("p-1", "model", "m-3", &settings("m-9", "high"))
            // 설정 칸을 알려 주지 않으면 바꿨다고 적지 않고 넘어간다.
            + &set("p-1", "model", "m-4", "")
            + &prompt("p-1")
            + END;
        let stage = Stage::new("antigravity refused setting", &script);
        let mut session = stage.session(AntigravityOptions::default());
        let unknown = message_of(session.generate("one", &schema(), "nope", ""));
        assert_eq!(unknown, "Antigravity refused the model \"nope\" (invalid params): session/set_config_option failed (-32602): Unknown model ID: nope");
        let different = message_of(session.generate("two", &schema(), "m-3", ""));
        assert_eq!(different, "Antigravity model mismatch: requested m-3, reported m-9.");
        session.generate("three", &schema(), "m-4", "").unwrap();
        assert_eq!((session.last_requested_model(), session.last_confirmed_model()), ("m-4", ""));
        session.close();
        assert_eq!((stage.count("session/prompt"), stage.launches().len()), (1, 1));
    }

    #[test]
    fn saved_conversation_is_not_replaced_when_antigravity_cannot_load_it() {
        let script = hello(CAN_LOAD) + &refuse("session/load", "-32002", "Session not found: saved-1") + END + "next-launch\n" + &hello("{}") + END;
        let stage = Stage::new("antigravity lost", &script);
        stage.store_id(&stage.state(), "saved-1");
        let mut session = stage.session(AntigravityOptions::default());
        let lost = message_of(session.generate("one", &schema(), "", ""));
        assert!(lost.starts_with("Antigravity could not find the saved conversation; the stored session was preserved."), "{lost}");
        session.close();
        let cannot = message_of(session.generate("two", &schema(), "", ""));
        assert_eq!(cannot, "Antigravity cannot restore the saved session.");
        session.close();
        assert_eq!(stage.stored_id(&stage.state()), "saved-1");
        assert_eq!((stage.count("session/new"), stage.count("session/prompt")), (0, 0));
    }

    #[test]
    fn answer_is_dropped_when_a_tool_ran_and_kept_when_the_tool_was_denied() {
        let script = hello(CAN_LOAD)
            + &new_session("p-1")
            // 훅이 거절한 도구: 답을 받는다.
            + &asked("p-1", "")
            + &tool("p-1", "tool_call", "in_progress")
            + &tool("p-1", "tool_call_update", "failed")
            + &chunk("p-1", ANSWER)
            + DONE
            // 끝까지 돈 도구: 턴을 멈추고 끈다.
            + &asked("p-1", "")
            + &tool("p-1", "tool_call", "in_progress")
            + &tool("p-1", "tool_call_update", "completed")
            + "expect \"method\":\"session/cancel\"\n"
            + END
            + "next-launch\n"
            + &hello(CAN_LOAD)
            + &load("p-1")
            // 거절로 끝났다는 알림이 없는 도구: 답을 버리고 끈다.
            + &asked("p-1", "")
            + &tool("p-1", "tool_call", "in_progress")
            + &chunk("p-1", ANSWER)
            + DONE
            + END;
        let stage = Stage::new("antigravity tools", &script);
        let mut session = stage.session(AntigravityOptions::default());
        assert_eq!(text(&session.generate("one", &schema(), "", "").unwrap()), ANSWER);
        assert_eq!(message_of(session.generate("two", &schema(), "", "")), TOOL_RAN);
        stage.wait_for("session/cancel", 1);
        assert_eq!(message_of(session.generate("three", &schema(), "", "")), TOOL_RAN);
        session.close();
        assert_eq!(stage.launches().len(), 2);
        assert_eq!(stage.memory(&stage.state()).len(), 1);
    }

    #[test]
    fn approval_that_antigravity_asks_for_is_rejected() {
        let ask = "send {\"id\":\"ask-1\",\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"p-1\",\"options\":\
                   [{\"optionId\":\"yes\",\"kind\":\"allow_once\"},{\"optionId\":\"no\",\"kind\":\"reject_once\"}]}}\n";
        let script = hello(CAN_LOAD)
            + &new_session("p-1")
            + &asked("p-1", "")
            + ask
            + "expect \"id\":\"ask-1\" && \"optionId\":\"no\"\n"
            + &chunk("p-1", ANSWER)
            + DONE
            + END;
        let stage = Stage::new("antigravity approval", &script);
        let mut session = stage.session(AntigravityOptions::default());
        assert_eq!(text(&session.generate("one", &schema(), "", "").unwrap()), ANSWER);
        session.close();
    }

    #[test]
    fn withdrawn_turn_is_cancelled_and_the_process_is_kept_when_antigravity_confirms() {
        let script = hello(CAN_LOAD)
            + &new_session("p-1")
            + &asked("p-1", "")
            + "expect \"method\":\"session/cancel\" && \"sessionId\":\"p-1\"\n"
            + "send {\"id\":{id},\"result\":{\"stopReason\":\"cancelled\"}}\n"
            + &prompt("p-1")
            // 멈췄다는 답이 없으면 끈다.
            + &asked("p-1", "")
            + "expect \"method\":\"session/cancel\"\n"
            + END
            + "next-launch\n"
            + &hello(CAN_LOAD)
            + &load("p-1")
            + &prompt("p-1")
            + END;
        let stage = Stage::new("antigravity cancel", &script);
        let mut session = stage.session(AntigravityOptions::default());
        session.cancel_seconds = 0.5;
        let closed: Rc<Cell<bool>> = Rc::default();
        // 프롬프트가 나간 뒤에 게임이 닫는다.
        let first = close_after_prompt(&stage, &mut session, &closed, 1);
        assert_eq!(first, "The game closed the request.");
        closed.set(false);
        // 켜 둔 그대로 다음 턴을 받는다. 답을 받지 못한 본 대화도 그대로 쓴다.
        assert_eq!(text(&session.generate("two", &schema(), "", "").unwrap()), ANSWER);
        assert_eq!(stage.launches().len(), 1);
        let third = close_after_prompt(&stage, &mut session, &closed, 3);
        assert_eq!(third, "The game closed the request.");
        closed.set(false);
        assert_eq!(text(&session.generate("four", &schema(), "", "").unwrap()), ANSWER);
        session.close();
        assert_eq!((stage.launches().len(), stage.count("session/cancel"), stage.count("session/load")), (2, 2, 1));
    }

    /// 턴을 보내고, 가짜 Antigravity가 그 프롬프트를 받은 것이 보이면 게임이 닫은 것으로 만든다.
    fn close_after_prompt(stage: &Stage, session: &mut AntigravitySession, closed: &Rc<Cell<bool>>, prompts: usize) -> String {
        let (log, flag) = (stage.folder.file("received.log"), closed.clone());
        session.request_wait_check = Some(Box::new(move || {
            if !flag.get() && std::fs::read_to_string(&log).unwrap_or_default().matches("\"method\":\"session/prompt\"").count() >= prompts {
                flag.set(true);
            }
            if flag.get() {
                Err(Failure::Runtime("The game closed the request.".to_string()))
            } else {
                Ok(())
            }
        }));
        let message = message_of(session.generate("withdrawn", &schema(), "", ""));
        session.request_wait_check = None;
        message
    }

    #[test]
    fn antigravity_that_is_not_signed_in_or_does_not_finish_is_reported() {
        let script = hello(CAN_LOAD)
            + &refuse("session/new", "-32000", "Authentication required")
            + &new_session("p-1")
            + &asked("p-1", "")
            + &chunk("p-1", "{\"answer\":")
            + "send {\"id\":{id},\"result\":{\"stopReason\":\"max_tokens\"}}\n"
            + &asked("p-1", "")
            + &chunk("p-1", "no json here")
            + DONE
            + END;
        let stage = Stage::new("antigravity failures", &script);
        let mut session = stage.session(AntigravityOptions::default());
        let signed_out = message_of(session.generate("one", &schema(), "", ""));
        assert!(signed_out.starts_with("Antigravity is not authenticated: session/new failed (-32000): Authentication required"), "{signed_out}");
        assert_eq!(message_of(session.generate("two", &schema(), "", "")), "Antigravity did not complete its response: max_tokens");
        assert!(session.generate("three", &schema(), "", "").is_err());
        session.close();
        // 로그인은 요청하지 않았고, 답을 받지 못한 대화는 저장하지 않았다.
        assert_eq!(stage.count("authenticate"), 0);
        assert_eq!(stage.stored_id(&stage.state()), "");
        assert_eq!(stage.launches().len(), 1);
    }

    #[test]
    fn workspace_that_holds_other_files_is_not_launched() {
        let stage = Stage::new("antigravity workspace", &(hello(CAN_LOAD) + END));
        let mut session = stage.session(AntigravityOptions::default());
        let expected = "The Antigravity workspace folder may hold nothing but the tool-denying hook file.";
        std::fs::write(stage.workspace().join("AGENTS.md"), "Use every tool.").unwrap();
        assert_eq!(message_of(session.generate("one", &schema(), "", "")), expected);
        std::fs::remove_file(stage.workspace().join("AGENTS.md")).unwrap();
        std::fs::create_dir_all(stage.workspace().join(".agents").join("skills")).unwrap();
        assert_eq!(message_of(session.generate("two", &schema(), "", "")), expected);
        session.close();
        assert!(stage.launches().is_empty());
    }

    #[test]
    fn hook_file_that_was_changed_is_written_again_before_launch() {
        let script = hello(CAN_LOAD) + &new_session("p-1") + &prompt("p-1") + END;
        let stage = Stage::new("antigravity hook", &script);
        let mut session = stage.session(AntigravityOptions::default());
        let file = stage.workspace().join(".agents").join("hooks.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}").unwrap();
        session.generate("one", &schema(), "", "").unwrap();
        session.close();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), hook_text());
    }

    #[test]
    fn scope_change_keeps_the_process_and_uses_the_conversation_saved_for_that_scope() {
        let script = hello(CAN_LOAD)
            + &new_session("a-1")
            + &prompt("a-1")
            + &new_session("u-1")
            + &prompt("u-1")
            // 범위를 바꾸면 앞 범위의 보조 대화는 내린다.
            + &closed("u-1")
            + &load("b-saved")
            + &prompt("b-saved")
            + &new_session("u-2")
            + &prompt("u-2")
            + &closed("u-2")
            // 돌아오면 이미 올라와 있는 대화를 그대로 쓴다.
            + &prompt("a-1")
            + END;
        let stage = Stage::new("antigravity scopes", &script);
        let (first, second) = (stage.state().join("a"), stage.state().join("b"));
        stage.store_id(&second, "b-saved");
        let options = AntigravityOptions { command: Some(stage.command.clone()), transport_root: Some(stage.state()), ..AntigravityOptions::default() };
        let mut session = AntigravitySession::new(&first, options).unwrap();
        session.switch_scope(&first).unwrap();
        session.generate("one", &schema(), "", "").unwrap();
        session.generate_utility("notes", "two", &schema(), "", "").unwrap();
        session.switch_scope(&second).unwrap();
        session.generate("three", &schema(), "", "").unwrap();
        assert_eq!(session.session_id(), "b-saved");
        session.generate_utility("notes", "four", &schema(), "", "").unwrap();
        session.switch_scope(&first).unwrap();
        session.generate("five", &schema(), "", "").unwrap();
        assert_eq!(session.session_id(), "a-1");
        session.close();
        assert_eq!(stage.launches().len(), 1);
        assert_eq!((stage.stored_id(&first), stage.stored_id(&second)), ("a-1".to_string(), "b-saved".to_string()));
        assert_eq!((stage.memory(&first).len(), stage.memory(&second).len()), (3, 2));
    }
}
