//! Codex를 한 번 띄워 두고 같은 대화에 턴을 이어 보내는 세션.
//!
//! Python `game_runtime_codex_session.py`를 옮긴 것이다. `codex app-server` 하나에 본 대화 하나를 두고,
//! 보조 일(곁가지 대화)은 다른 대화에서 돌려 본 대화를 더럽히지 않는다. 프롬프트와 출력 스키마를 만들고
//! 답이 게임 규칙에 맞는지 보는 일은 부르는 쪽 몫이다.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::provider::rpc::{RpcClient, WaitCheck};
use crate::provider::store::{extract_json_object, ConversationStream, SessionIds};
use crate::provider::{process, Failure};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

const PROVIDER: &str = "codex";
const RPC_NAME: &str = "codex-app-server";
/// 턴 하나가 끝나기를 기다리는 시간(초)의 기본값과 최솟값.
const DEFAULT_TURN_SECONDS: u64 = 105;
const MIN_TURN_SECONDS: u64 = 10;
/// 대화 기록에서 메모리에 들고 있는 끝부분의 개수.
const CONVERSATION_TAIL: usize = 128;

/// 요청 종류별로 답을 기다리는 시간(초).
#[derive(Clone, Copy)]
struct Waits {
    /// 첫 인사와 설정 읽기.
    handshake: f64,
    /// 대화 열기·잇기·가지치기, 기록 넣기, 턴 시작.
    thread: f64,
    /// 턴 중단과 구독 끊기. 실패해도 원래 결과를 가리지 않는 뒷정리다.
    cleanup: f64,
}

const WAITS: Waits = Waits { handshake: 20.0, thread: 30.0, cleanup: 5.0 };

/// 쓰는 중인 본 대화의 글을 받는 함수. 지금까지의 글 전체가 온다. 추론 과정은 오지 않는다.
pub type TextObserver = Box<dyn FnMut(&PyStr)>;
/// 턴을 기다리는 동안 불리는 확인 함수. 오류를 돌려주면 턴을 중단하고 그 오류를 낸다.
pub type RequestCheck = Box<dyn FnMut() -> Result<(), Failure>>;

pub struct CodexOptions {
    /// 턴 하나가 끝나기를 기다리는 시간(초). 10보다 작으면 10이다.
    pub timeout_seconds: u64,
    /// Codex 실행 파일. 없으면 PATH에서 `codex.cmd`, `codex` 순서로 찾는다.
    pub command: Option<String>,
    pub client_name: String,
    pub client_title: String,
    pub base_instructions: Option<String>,
    /// 대화를 열 때 `config`에 넣을 값. `model_reasoning_effort`와 MCP 서버 끄기는 세션이 덮어쓴다.
    pub thread_config: Dict,
    /// Codex에 설정된 다른 MCP 서버·플러그인·앱을 모두 끄고 띄운다.
    pub disable_mcp_servers: bool,
    /// 한 번 쓰고 버리는 곁가지 대화의 이름. 요청마다 새 대화를 열고 끝나면 구독을 끊는다.
    pub stateless_utility_channels: Vec<String>,
    /// 역할 기록을 넣어 새 대화를 만드는 기능(`generate_seeded`)을 켠다.
    pub enable_role_history: bool,
}

impl Default for CodexOptions {
    fn default() -> Self {
        CodexOptions {
            timeout_seconds: DEFAULT_TURN_SECONDS,
            command: None,
            client_name: "game-runtime-agent".to_string(),
            client_title: "Game Runtime External Agent".to_string(),
            base_instructions: None,
            thread_config: Dict::new(),
            disable_mcp_servers: false,
            stateless_utility_channels: Vec::new(),
            enable_role_history: false,
        }
    }
}

pub struct CodexSession {
    workspace: PathBuf,
    workspace_text: String,
    timeout_seconds: f64,
    waits: Waits,
    command: String,
    options: CodexOptions,
    stateless_channels: HashSet<String>,
    disabled_mcp_server_names: Vec<String>,
    rpc: Option<RpcClient>,
    thread_id: String,
    last_requested_model: String,
    last_confirmed_model: String,
    last_completed_turn_id: String,
    utility_thread_ids: HashMap<String, String>,
    /// 첫 인사를 나눈 Codex가 몇 번째로 띄운 것인지. 그 뒤에 바닥이 스스로 다시 띄운 Codex와 가린다.
    greeted_launch: u64,
    pub on_primary_text: Option<TextObserver>,
    pub request_wait_check: Option<RequestCheck>,
    descriptor: SessionIds,
    memory_stream: ConversationStream,
}

pub(super) fn dict<const N: usize>(pairs: [(&str, Val); N]) -> Dict {
    let mut fields = Dict::new();
    for (key, value) in pairs {
        fields.set(key, value);
    }
    fields
}

/// `{**first, **rest}`.
fn merged(mut first: Dict, rest: &Dict) -> Dict {
    for (key, value) in rest.iter() {
        first.insert(key.clone(), value.clone());
    }
    first
}

/// `str((response.get(outer) or {}).get(inner) or "")`.
pub(super) fn nested_text(response: &Dict, outer: &str, inner: &str) -> PyStr {
    nested(response, outer).and_then(|fields| fields.get(inner)).filter(|value| value.truthy()).map_or_else(PyStr::new, Val::py_str)
}

/// `response.get(key) or {}`에서 객체인 것만.
pub(super) fn nested<'a>(response: &'a Dict, key: &str) -> Option<&'a Dict> {
    response.get(key).and_then(Val::as_dict)
}

pub(super) fn os_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(super) fn make_folder(path: &Path) -> Result<(), Failure> {
    std::fs::create_dir_all(path).map_err(|error| Failure::os(&error))
}

fn not_started() -> Failure {
    Failure::Runtime("Codex app-server is not started".to_string())
}

/// Python이 `except (RpcError, TimeoutError, RuntimeError)`로 잡던 종류.
fn caught(failure: &Failure) -> bool {
    matches!(failure, Failure::Rpc { .. } | Failure::Timeout(_) | Failure::Runtime(_))
}

/// 뒷정리 요청의 결과. 잡던 종류의 실패는 버리고 그 밖의 실패만 돌려준다.
fn cleanup(outcome: Result<Dict, Failure>) -> Result<(), Failure> {
    match outcome {
        Err(failure) if !caught(&failure) => Err(failure),
        _ => Ok(()),
    }
}

fn call(rpc: &mut Option<RpcClient>, method: &str, params: Dict, timeout: f64) -> Result<Dict, Failure> {
    rpc.as_mut().ok_or_else(not_started)?.request(method, Some(Val::Dict(params)), timeout, None, None)
}

/// MCP 서버 이름으로 받는 글자: 영문·숫자·`_`·`-`. 명령줄 인자에 그대로 들어가기 때문이다.
fn is_simple_identifier(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// `(channel or "utility").strip().lower() or "utility"`.
fn utility_key(channel: &str) -> String {
    let key = PyStr::from(if channel.is_empty() { "utility" } else { channel }).strip().lower().to_string_lossy();
    if key.is_empty() {
        "utility".to_string()
    } else {
        key
    }
}

fn find_codex(path: Option<&OsStr>, pathext: Option<&str>) -> Option<String> {
    process::find_program("codex.cmd", path, pathext).or_else(|| process::find_program("codex", path, pathext))
}

/// 턴 하나의 글을 모은다. 다른 대화, 다른 턴, 추론 과정의 알림은 버린다.
struct TurnText<'a> {
    thread_id: &'a str,
    turn_id: String,
    parts: Vec<PyStr>,
    /// 턴 번호가 정해지기 전에 온 알림. `turn/start`의 답보다 알림이 먼저 올 수 있다.
    early: Vec<Dict>,
    observer: Option<&'a mut TextObserver>,
}

impl TurnText<'_> {
    fn on_message(&mut self, message: &Dict) {
        let method = message.get("method").filter(|value| value.truthy()).map_or_else(PyStr::new, Val::py_str);
        let empty = Dict::new();
        let params = nested(message, "params").unwrap_or(&empty);
        let differs = |key: &str, expected: &str| {
            params.get(key).is_some_and(|value| value.truthy() && !pyjson::equal(value, &Val::str(expected)))
        };
        if differs("threadId", self.thread_id) {
            return;
        }
        let is_delta = method.eq_str("item/agentMessage/delta");
        if !is_delta && !method.eq_str("item/completed") {
            return;
        }
        if self.turn_id.is_empty() {
            // 취소된 앞 턴의 글이 섞이지 않게, 턴 번호를 안 뒤에 가려 쓴다.
            self.early.push(message.clone());
            return;
        }
        if differs("turnId", &self.turn_id) {
            return;
        }
        if is_delta {
            match params.get("delta") {
                Some(delta) if delta.truthy() => self.parts.push(delta.py_str()),
                _ => return,
            }
        } else {
            let item = nested(params, "item").unwrap_or(&empty);
            let is_agent_message = item.get("type").is_some_and(|kind| pyjson::equal(kind, &Val::str("agentMessage")));
            match item.get("text") {
                Some(text) if is_agent_message && text.truthy() => self.parts = vec![text.py_str()],
                _ => return,
            }
        }
        let text = self.text();
        if let Some(observer) = self.observer.as_mut() {
            observer(&text);
        }
    }

    fn text(&self) -> PyStr {
        let mut joined = PyStr::new();
        for part in &self.parts {
            joined.push_py(part);
        }
        joined
    }
}

impl CodexSession {
    pub fn new(state_root: &Path, options: CodexOptions) -> Result<Self, Failure> {
        let state_root = std::path::absolute(state_root).map_err(|error| Failure::os(&error))?;
        make_folder(&state_root)?;
        let workspace = state_root.join("codex-workspace");
        make_folder(&workspace)?;
        let command = match options.command.clone().filter(|command| !command.is_empty()) {
            Some(command) => command,
            None => find_codex(std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                .ok_or_else(|| Failure::Os("Codex CLI was not found. Verify `codex --version`.".to_string()))?,
        };
        let stateless_channels =
            options.stateless_utility_channels.iter().map(|channel| PyStr::from(channel.as_str()).strip().lower().to_string_lossy()).collect();
        let descriptor = SessionIds::new(&state_root.join("provider_sessions.json"))?;
        let memory_stream = ConversationStream::open(&state_root.join("memory-stream").join("conversation.jsonl"), CONVERSATION_TAIL)?;
        Ok(CodexSession {
            workspace_text: os_text(&workspace),
            workspace,
            timeout_seconds: options.timeout_seconds.max(MIN_TURN_SECONDS) as f64,
            waits: WAITS,
            command,
            options,
            stateless_channels,
            disabled_mcp_server_names: Vec::new(),
            rpc: None,
            thread_id: String::new(),
            last_requested_model: String::new(),
            last_confirmed_model: String::new(),
            last_completed_turn_id: String::new(),
            utility_thread_ids: HashMap::new(),
            greeted_launch: 0,
            on_primary_text: None,
            request_wait_check: None,
            descriptor,
            memory_stream,
        })
    }

    /// 턴 하나가 끝나기를 기다리는 시간(초)을 바꾼다. 게임이 준 기한이 더 짧을 때 쓴다.
    pub fn set_timeout_seconds(&mut self, seconds: f64) {
        self.timeout_seconds = seconds;
    }

    /// 본 대화의 ID. 아직 열지 않았으면 빈 글이다.
    pub fn session_id(&self) -> &str {
        &self.thread_id
    }

    /// 마지막 요청이 고른 모델.
    pub fn last_requested_model(&self) -> &str {
        &self.last_requested_model
    }

    /// 마지막 요청에서 Codex가 실제로 썼다고 알린 모델. 알리지 않았으면 빈 글이다.
    pub fn last_confirmed_model(&self) -> &str {
        &self.last_confirmed_model
    }

    /// 본 대화에서 마지막으로 끝난 턴. 가지치기의 기준점으로 쓴다.
    pub fn last_completed_turn_id(&self) -> &str {
        &self.last_completed_turn_id
    }

    /// 대화를 열거나 이을 때 쓰는 인자. 승인 없음과 읽기 전용은 설정으로 풀 수 없다.
    fn common_thread_params(&self, model: &str, reasoning_effort: &str) -> Dict {
        let mut config = self.options.thread_config.clone();
        for name in &self.disabled_mcp_server_names {
            config.set(&format!("mcp_servers.{name}.enabled"), Val::Bool(false));
        }
        config.set("model_reasoning_effort", Val::str(reasoning_effort));
        let mut params = dict([
            ("model", Val::str(model)),
            ("cwd", Val::str(&self.workspace_text)),
            ("approvalPolicy", Val::str("never")),
            ("sandbox", Val::str("read-only")),
            ("config", Val::Dict(config)),
        ]);
        if let Some(instructions) = &self.options.base_instructions {
            params.set("baseInstructions", Val::str(instructions));
        }
        params
    }

    fn close_rpc(&mut self) {
        if let Some(mut rpc) = self.rpc.take() {
            rpc.close();
        }
    }

    /// Codex를 띄우고 첫 인사를 나눈다.
    fn launch(&mut self, command: &[String]) -> Result<(), Failure> {
        let client = RpcClient::new(command.to_vec(), Some(self.workspace.clone()), Vec::new(), false, RPC_NAME)?;
        let rpc = self.rpc.insert(client);
        rpc.start()?;
        let mut params = dict([(
            "clientInfo",
            Val::Dict(dict([
                ("name", Val::str(&self.options.client_name)),
                ("title", Val::str(&self.options.client_title)),
                ("version", Val::str("0.1.0")),
            ])),
        )]);
        if self.options.enable_role_history {
            params.set("capabilities", Val::Dict(dict([("experimentalApi", Val::Bool(true))])));
        }
        rpc.request("initialize", Some(Val::Dict(params)), self.waits.handshake, None, None)?;
        rpc.notify("initialized", Some(Val::Dict(Dict::new())))?;
        self.greeted_launch = rpc.launch_count();
        Ok(())
    }

    /// Codex가 떠 있고 본 대화가 열려 있게 한다. 저장된 대화가 있으면 그것을 잇는다.
    ///
    /// Python과 다른 곳: 떠 있는 Codex가 첫 인사를 나눈 그 Codex일 때만 그대로 쓴다. Codex가 죽은 뒤
    /// 뒷정리 요청이 인사 없이 다시 띄운 Codex에는 턴을 보내지 않고, 닫고 처음부터 다시 연다.
    pub fn start(&mut self, model: &str, reasoning_effort: &str) -> Result<(), Failure> {
        let greeted = self.greeted_launch;
        if !self.thread_id.is_empty() && self.rpc.as_mut().is_some_and(|rpc| rpc.is_running() && rpc.launch_count() == greeted) {
            return Ok(());
        }
        self.close_rpc();
        self.thread_id.clear();
        self.utility_thread_ids.clear();
        let mut command: Vec<String> = [self.command.as_str(), "app-server", "--listen", "stdio://"].map(String::from).to_vec();
        if self.options.disable_mcp_servers {
            command.extend(["-c", "features.plugins=false", "-c", "features.apps=false"].map(String::from));
        }
        self.launch(&command)?;
        self.disabled_mcp_server_names.clear();
        if self.options.disable_mcp_servers {
            let params = dict([("cwd", Val::str(&self.workspace_text)), ("includeLayers", Val::Bool(false))]);
            let configuration = call(&mut self.rpc, "config/read", params, self.waits.handshake)?;
            let servers = nested(&configuration, "config").and_then(|config| config.get("mcp_servers")).filter(|servers| servers.truthy());
            self.disabled_mcp_server_names = match servers {
                None => Vec::new(),
                Some(Val::Dict(servers)) => servers.iter().map(|(name, _)| name.to_string_lossy()).collect(),
                Some(_) => return Err(Failure::Runtime("Codex MCP configuration could not be isolated".to_string())),
            };
            if self.disabled_mcp_server_names.iter().any(|name| !is_simple_identifier(name)) {
                return Err(Failure::Runtime("Codex MCP isolation requires simple server identifiers".to_string()));
            }
            // 대화마다 끄는 것만으로는 app-server가 프로세스 단위로 들고 있는 MCP 상태·도구 목록이 남는다.
            // 그래서 이름을 읽은 뒤 끈 인자를 붙여 다시 띄운다.
            if !self.disabled_mcp_server_names.is_empty() {
                self.close_rpc();
                for name in &self.disabled_mcp_server_names {
                    command.push("-c".to_string());
                    command.push(format!("mcp_servers.{name}.enabled=false"));
                }
                self.launch(&command)?;
            }
        }

        let common = self.common_thread_params(model, reasoning_effort);
        let stored = self.descriptor.read_id(PROVIDER);
        if !stored.is_empty() {
            match self.resume(&stored, &common) {
                Ok(()) => self.thread_id = stored,
                Err(failure) => {
                    // 잇지 못했다고 저장된 이야기를 새 대화로 바꾸지 않는다. 실패를 그대로 알리고,
                    // 다음에 같은 ID로 다시 잇게 둔다.
                    if caught(&failure) {
                        self.thread_id.clear();
                        self.close_rpc();
                    }
                    return Err(failure);
                }
            }
        }
        if self.thread_id.is_empty() {
            let response = call(&mut self.rpc, "thread/start", common, self.waits.thread)?;
            self.thread_id = nested_text(&response, "thread", "id").strip().to_string_lossy();
            if self.thread_id.is_empty() {
                return Err(Failure::Runtime("Codex app-server did not return a thread id".to_string()));
            }
        }
        self.descriptor.write_id(PROVIDER, &self.thread_id)
    }

    fn resume(&mut self, stored: &str, common: &Dict) -> Result<(), Failure> {
        let params = merged(dict([("threadId", Val::str(stored))]), common);
        let response = call(&mut self.rpc, "thread/resume", params, self.waits.thread)?;
        let resumed = nested_text(&response, "thread", "id");
        if !resumed.is_empty() && !resumed.eq_str(stored) {
            return Err(Failure::Runtime("Codex resumed a different thread; stored session was preserved".to_string()));
        }
        Ok(())
    }

    /// 곁가지 대화의 ID. 이름 붙은 대화는 한 번 열어 다시 쓰고, 한 번 쓰고 버리는 대화는 매번 새로 연다.
    fn get_utility_thread(&mut self, channel: &str, model: &str, reasoning_effort: &str) -> Result<String, Failure> {
        self.start(model, reasoning_effort)?;
        let key = utility_key(channel);
        let stateless = self.stateless_channels.contains(&key);
        if !stateless {
            if let Some(existing) = self.utility_thread_ids.get(&key).filter(|existing| !existing.is_empty()) {
                return Ok(existing.clone());
            }
        }
        let mut params = self.common_thread_params(model, reasoning_effort);
        if stateless {
            params.set("ephemeral", Val::Bool(true));
        }
        let response = call(&mut self.rpc, "thread/start", params, self.waits.thread)?;
        let thread_id = nested_text(&response, "thread", "id").strip().to_string_lossy();
        if thread_id.is_empty() {
            return Err(Failure::Runtime("Codex app-server did not return a utility thread id".to_string()));
        }
        if !stateless {
            self.utility_thread_ids.insert(key, thread_id.clone());
        }
        Ok(thread_id)
    }

    /// 대화 하나에 턴을 보내고 답(JSON 객체)을 받는다. `channel`이 비어 있으면 본 대화의 턴이다.
    #[allow(clippy::too_many_arguments)]
    fn generate_on_thread(
        &mut self,
        thread_id: &str,
        prompt: &str,
        output_schema: &Dict,
        model: &str,
        reasoning_effort: &str,
        event_type: &str,
        channel: &str,
    ) -> Result<Dict, Failure> {
        let rpc = self.rpc.as_mut().ok_or_else(not_started)?;
        let mut collected = TurnText {
            thread_id,
            turn_id: String::new(),
            parts: Vec::new(),
            early: Vec::new(),
            observer: if channel.is_empty() { self.on_primary_text.as_mut() } else { None },
        };
        if let Some(check) = self.request_wait_check.as_mut() {
            check()?;
        }
        let mut params = dict([
            ("threadId", Val::str(thread_id)),
            ("input", Val::List(vec![Val::Dict(dict([("type", Val::str("text")), ("text", Val::str(prompt))]))])),
            ("model", Val::str(model)),
            ("effort", Val::str(reasoning_effort)),
            ("approvalPolicy", Val::str("never")),
            ("sandboxPolicy", Val::Dict(dict([("type", Val::str("readOnly")), ("networkAccess", Val::Bool(false))]))),
        ]);
        // 답 형식을 정하지 않은 일에는 칸을 보내지 않는다. 빈 객체를 보내면 Codex가 턴을 거절한다
        // (`schema must be a JSON Schema of 'type: "object"'`).
        if !output_schema.is_empty() {
            params.set("outputSchema", Val::Dict(output_schema.clone()));
        }
        let response = rpc.request(
            "turn/start",
            Some(Val::Dict(params)),
            self.waits.thread,
            Some(&mut |message: &Dict| collected.on_message(message)),
            None,
        )?;
        let turn_id = nested_text(&response, "turn", "id").to_string_lossy();
        if let Some(Val::Str(model)) = nested(&response, "turn").and_then(|turn| turn.get("model")) {
            self.last_confirmed_model = model.to_string_lossy();
        }
        if turn_id.is_empty() {
            return Err(Failure::Runtime("Codex turn/start did not return a turn id".to_string()));
        }
        collected.turn_id = turn_id.clone();
        for message in std::mem::take(&mut collected.early) {
            collected.on_message(&message);
        }

        let waited = {
            let check: Option<WaitCheck> = match self.request_wait_check.as_mut() {
                Some(check) => Some(&mut **check),
                None => None,
            };
            rpc.wait_for_notification(
                &mut |message: &Dict| {
                    message.get("method").is_some_and(|method| pyjson::equal(method, &Val::str("turn/completed")))
                        && nested(message, "params").is_some_and(|params| nested_text(params, "turn", "id").eq_str(&turn_id))
                },
                self.timeout_seconds,
                Some(&mut |message: &Dict| collected.on_message(message)),
                check,
            )
        };
        let completed = match waited {
            Ok(completed) => completed,
            Err(failure) => {
                if caught(&failure) {
                    let params = dict([("threadId", Val::str(thread_id)), ("turnId", Val::str(&turn_id))]);
                    cleanup(rpc.request("turn/interrupt", Some(Val::Dict(params)), self.waits.cleanup, None, None))?;
                }
                return Err(failure);
            }
        };

        let empty = Dict::new();
        let turn = nested(&completed, "params").and_then(|params| nested(params, "turn")).unwrap_or(&empty);
        if let Some(Val::Str(model)) = turn.get("model") {
            self.last_confirmed_model = model.to_string_lossy();
        }
        let status = turn.get("status").filter(|status| status.truthy()).map_or_else(String::new, |status| status.py_str().to_string_lossy());
        if status != "completed" {
            let detail = match turn.get("error").filter(|error| error.truthy()) {
                Some(Val::Dict(error)) => error.get("message").cloned(),
                other => other.cloned(),
            };
            let mut message = format!("Codex turn ended with status {}", if status.is_empty() { "unknown" } else { &status });
            if let Some(detail) = detail.filter(|detail| detail.truthy()) {
                message.push_str(": ");
                message.push_str(&detail.py_str().to_string_lossy());
            }
            return Err(Failure::Runtime(message));
        }

        let result = extract_json_object(&collected.text().strip())?;
        if channel.is_empty() {
            self.last_completed_turn_id = turn_id.clone();
        }
        let mut payload = dict([("user", Val::str(prompt)), ("assistant", Val::Dict(result.clone())), ("turnId", Val::str(&turn_id))]);
        if !channel.is_empty() {
            payload.set("channel", Val::str(channel));
        }
        self.memory_stream.append(event_type, PROVIDER, thread_id, payload)?;
        Ok(result)
    }

    /// 본 대화에 턴 하나를 보낸다.
    pub fn generate(&mut self, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.last_requested_model = model.to_string();
        self.last_confirmed_model.clear();
        self.start(model, reasoning_effort)?;
        let thread_id = self.thread_id.clone();
        self.generate_on_thread(&thread_id, prompt, output_schema, model, reasoning_effort, "turn", "")
    }

    /// 부르는 쪽이 고른 역할 기록만 넣은 새 대화에서 턴을 보낸다. 앞 대화의 프롬프트는 따라오지 않는다.
    ///
    /// 전체 기록과 고르는 기준은 부르는 쪽이 갖는다. 새 대화는 답이 제대로 나온 뒤에만 본 대화가 된다.
    /// 기록 넣기나 턴이 실패하면 앞의 본 대화와 기준점이 그대로 남는다.
    pub fn generate_seeded(
        &mut self,
        prompt: &str,
        history: &[Val],
        output_schema: &Dict,
        model: &str,
        reasoning_effort: &str,
    ) -> Result<Dict, Failure> {
        if !self.options.enable_role_history {
            return Err(Failure::Runtime("Role history requires explicit session opt-in".to_string()));
        }
        let mut items = Vec::new();
        for message in history {
            let fields = message.as_dict();
            let role = fields.and_then(|fields| fields.get("role"));
            let content = fields.and_then(|fields| fields.get("content"));
            let (Some(Val::Str(role)), Some(Val::Str(content))) = (role, content) else {
                return Err(Failure::Value("History must contain nonempty user/assistant text only".to_string()));
            };
            let is_user = role.eq_str("user");
            if !(is_user || role.eq_str("assistant")) || content.strip().is_empty() {
                return Err(Failure::Value("History must contain nonempty user/assistant text only".to_string()));
            }
            items.push(Val::Dict(dict([
                ("type", Val::str("message")),
                ("role", Val::Str(role.clone())),
                (
                    "content",
                    Val::List(vec![Val::Dict(dict([
                        ("type", Val::str(if is_user { "input_text" } else { "output_text" })),
                        ("text", Val::Str(content.clone())),
                    ]))]),
                ),
            ])));
        }
        self.start(model, reasoning_effort)?;
        self.last_requested_model = model.to_string();
        self.last_confirmed_model.clear();
        let previous_id = self.thread_id.clone();
        let previous_turn = self.last_completed_turn_id.clone();
        let params = self.common_thread_params(model, reasoning_effort);
        let response = call(&mut self.rpc, "thread/start", params, self.waits.thread)?;
        let candidate = nested_text(&response, "thread", "id").strip().to_string_lossy();
        if candidate.is_empty() || candidate == previous_id {
            return Err(Failure::Runtime("Codex role history requires a new thread".to_string()));
        }

        let outcome = self.seed_and_generate(&candidate, items, history, &previous_id, prompt, output_schema, model, reasoning_effort);
        if outcome.is_err() {
            self.thread_id = previous_id.clone();
            self.last_completed_turn_id = previous_turn;
        }
        // 구독을 끊어도 저장된 대화는 남고 가지치기도 된다. 지우는 것이 아니다.
        let released = if outcome.is_ok() { &previous_id } else { &candidate };
        cleanup(call(&mut self.rpc, "thread/unsubscribe", dict([("threadId", Val::str(released))]), self.waits.cleanup))?;
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn seed_and_generate(
        &mut self,
        candidate: &str,
        items: Vec<Val>,
        history: &[Val],
        previous_id: &str,
        prompt: &str,
        output_schema: &Dict,
        model: &str,
        reasoning_effort: &str,
    ) -> Result<Dict, Failure> {
        if !items.is_empty() {
            let params = dict([("threadId", Val::str(candidate)), ("items", Val::List(items))]);
            call(&mut self.rpc, "thread/inject_items", params, self.waits.thread)?;
        }
        let payload = dict([("messages", Val::List(history.to_vec())), ("previousThreadId", Val::str(previous_id))]);
        self.memory_stream.append("history-seed", PROVIDER, candidate, payload)?;
        let result = self.generate_on_thread(candidate, prompt, output_schema, model, reasoning_effort, "turn", "")?;
        self.descriptor.write_id(PROVIDER, candidate)?;
        self.thread_id = candidate.to_string();
        Ok(result)
    }

    /// 저장해 둔 대화의 어느 턴까지를 새 대화로 떠 본 대화로 삼는다. 그 뒤의 턴은 원래 대화에 그대로 남는다.
    pub fn fork_primary_through(
        &mut self,
        source_thread_id: &str,
        last_turn_id: &str,
        model: &str,
        reasoning_effort: &str,
    ) -> Result<String, Failure> {
        if source_thread_id.is_empty() || last_turn_id.is_empty() {
            return Err(Failure::Value("A saved thread and completed turn are required".to_string()));
        }
        self.start(model, reasoning_effort)?;
        let params = merged(
            dict([("threadId", Val::str(source_thread_id)), ("lastTurnId", Val::str(last_turn_id)), ("excludeTurns", Val::Bool(true))]),
            &self.common_thread_params(model, reasoning_effort),
        );
        let response = call(&mut self.rpc, "thread/fork", params, self.waits.thread)?;
        let fork_id = nested_text(&response, "thread", "id").to_string_lossy();
        if fork_id.is_empty() || fork_id == source_thread_id {
            return Err(Failure::Runtime("Codex checkpoint fork did not return a new thread".to_string()));
        }
        self.descriptor.write_id(PROVIDER, &fork_id)?;
        self.thread_id = fork_id.clone();
        self.last_completed_turn_id = last_turn_id.to_string();
        self.utility_thread_ids.clear();
        Ok(fork_id)
    }

    /// 곁가지 대화에 턴 하나를 보낸다. 본 대화와 그 기준점은 바뀌지 않는다.
    pub fn generate_utility(
        &mut self,
        channel: &str,
        prompt: &str,
        output_schema: &Dict,
        model: &str,
        reasoning_effort: &str,
    ) -> Result<Dict, Failure> {
        self.last_requested_model = model.to_string();
        self.last_confirmed_model.clear();
        let thread_id = self.get_utility_thread(channel, model, reasoning_effort)?;
        let outcome = self.generate_on_thread(&thread_id, prompt, output_schema, model, reasoning_effort, "utility-turn", channel);
        if self.stateless_channels.contains(&utility_key(channel)) && self.rpc.is_some() {
            // 시간이 넘었거나 답이 틀렸어도 구독은 끊는다. 주고받은 것은 대화 기록에 남고
            // 이야기의 기준점에는 들어가지 않는다.
            cleanup(call(&mut self.rpc, "thread/unsubscribe", dict([("threadId", Val::str(&thread_id))]), self.waits.cleanup))?;
        }
        outcome
    }

    pub fn close(&mut self) {
        self.utility_thread_ids.clear();
        self.memory_stream.close();
        self.close_rpc();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::provider::testkit::{fake_agent, TempFolder};

    const HELLO: &str = "expect \"method\":\"initialize\"\nsend {\"id\":{id},\"result\":{}}\nexpect \"method\":\"initialized\"\n";
    const END: &str = "wait-eof\n";

    fn quote(text: &str) -> String {
        pyjson::dumps(&Val::str(text), pyjson::LINE).to_string_lossy()
    }

    /// 요청 하나를 받고 답한다. `matching`은 받은 줄에 들어 있어야 하는 조각이다.
    fn reply(method: &str, matching: &str, result: &str) -> String {
        let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
        format!("expect \"method\":\"{method}\"{condition}\nsend {{\"id\":{{id}},\"result\":{result}}}\n")
    }

    fn refuse(method: &str, message: &str) -> String {
        format!("expect \"method\":\"{method}\"\nsend {{\"id\":{{id}},\"error\":{{\"code\":-32000,\"message\":\"{message}\"}}}}\n")
    }

    fn thread(id: &str) -> String {
        reply("thread/start", "", &format!("{{\"thread\":{{\"id\":\"{id}\"}}}}"))
    }

    fn ephemeral_thread(id: &str) -> String {
        reply("thread/start", "\"ephemeral\":true", &format!("{{\"thread\":{{\"id\":\"{id}\"}}}}"))
    }

    fn resume(id: &str, answered: &str) -> String {
        reply("thread/resume", &format!("\"threadId\":\"{id}\""), &format!("{{\"thread\":{{\"id\":\"{answered}\"}}}}"))
    }

    fn unsubscribe(id: &str) -> String {
        reply("thread/unsubscribe", &format!("\"threadId\":\"{id}\""), "{}")
    }

    fn turn_start(thread: &str, turn: &str) -> String {
        reply("turn/start", &format!("\"threadId\":\"{thread}\""), &format!("{{\"turn\":{{\"id\":\"{turn}\"}}}}"))
    }

    fn agent_message(text: &str) -> String {
        format!("send {{\"method\":\"item/completed\",\"params\":{{\"item\":{{\"type\":\"agentMessage\",\"text\":{}}}}}}}\n", quote(text))
    }

    fn turn_completed(turn: &str) -> String {
        format!("send {{\"method\":\"turn/completed\",\"params\":{{\"turn\":{{\"id\":\"{turn}\",\"status\":\"completed\"}}}}}}\n")
    }

    fn delta(thread: &str, turn: &str, text: &str) -> String {
        format!(
            "send {{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"{thread}\",\"turnId\":\"{turn}\",\"delta\":{}}}}}\n",
            quote(text)
        )
    }

    fn answer_text(number: u32) -> String {
        format!("{{\"answer\":\"response {number}\"}}")
    }

    /// 턴 하나: 시작을 받고, 답 글과 끝 알림을 보낸다. 답은 `response N`이다.
    fn turn(thread: &str, number: u32) -> String {
        let id = format!("turn-{number}");
        turn_start(thread, &id) + &agent_message(&answer_text(number)) + &turn_completed(&id)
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

    /// 가짜 Codex 하나와 세션이 쓸 폴더. 가짜는 `codex.cmd`로 감싸 띄운다(진짜 Codex도 `.cmd`다).
    struct Stage {
        folder: TempFolder,
        command: String,
    }

    impl Stage {
        fn new(label: &str, script: &str) -> Self {
            let folder = TempFolder::new(label);
            let script = folder.write("script.txt", script);
            let shim = format!("@\"{}\" \"{}\" --log \"{}\" %*\r\n", fake_agent(), script, folder.file("received.log"));
            let command = folder.write("codex.cmd", &shim);
            Stage { folder, command }
        }

        fn state(&self) -> PathBuf {
            PathBuf::from(self.folder.file("state"))
        }

        fn session(&self, options: CodexOptions) -> CodexSession {
            CodexSession::new(&self.state(), CodexOptions { command: Some(self.command.clone()), ..options }).unwrap()
        }

        /// 다시 켠 것처럼, 대화 ID가 이미 저장된 상태로 만든다.
        fn store_id(&self, id: &str) {
            SessionIds::new(&self.state().join("provider_sessions.json")).unwrap().write_id(PROVIDER, id).unwrap();
        }

        fn stored_id(&self) -> String {
            SessionIds::new(&self.state().join("provider_sessions.json")).unwrap().read_id(PROVIDER)
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.folder.file("received.log")).unwrap_or_default().lines().map(str::to_string).collect()
        }

        /// 가짜 Codex가 받은 요청과 알림을 받은 순서대로: (이름, 인자).
        fn calls(&self) -> Vec<(String, Dict)> {
            let mut calls = Vec::new();
            for line in self.log().iter().filter(|line| line.starts_with('{')) {
                let Ok(Val::Dict(message)) = pyjson::loads(&PyStr::from(line.as_str())) else { panic!("not JSON: {line}") };
                if message.get("method").is_some() {
                    calls.push((field(&message, "method"), nested(&message, "params").cloned().unwrap_or_default()));
                }
            }
            calls
        }

        fn params(&self, method: &str) -> Vec<Dict> {
            self.calls().into_iter().filter(|(name, _)| name == method).map(|(_, params)| params).collect()
        }

        fn thread_ids(&self, method: &str) -> Vec<String> {
            self.params(method).iter().map(|params| field(params, "threadId")).collect()
        }

        /// 띄울 때마다 가짜 Codex가 받은 명령줄 인자.
        fn launches(&self) -> Vec<String> {
            self.log().into_iter().filter(|line| line.starts_with("args ")).collect()
        }

        fn memory(&self) -> Vec<Dict> {
            let file = self.state().join("memory-stream").join("conversation.jsonl");
            let records = std::fs::read_to_string(file).unwrap();
            records
                .lines()
                .map(|line| match pyjson::loads(&PyStr::from(line)).unwrap() {
                    Val::Dict(record) => record,
                    other => panic!("not an object: {other:?}"),
                })
                .collect()
        }
    }

    fn history(messages: &[(&str, &str)]) -> Vec<Val> {
        messages.iter().map(|(role, content)| Val::Dict(dict([("role", Val::str(role)), ("content", Val::str(content))]))).collect()
    }

    fn watch(session: &mut CodexSession) -> Rc<RefCell<Vec<String>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        session.on_primary_text = Some(Box::new(move |text: &PyStr| sink.borrow_mut().push(text.to_string_lossy())));
        seen
    }

    // tests/test_codex_session.py: test_closed_game_request_interrupts_exact_turn_and_does_not_commit_memory
    #[test]
    fn closed_game_request_interrupts_exact_turn_and_does_not_commit_memory() {
        let script = HELLO.to_string()
            + &thread("conversation-thread")
            + &turn_start("conversation-thread", "turn-1")
            + &reply("turn/interrupt", "\"threadId\":\"conversation-thread\" && \"turnId\":\"turn-1\"", "{}")
            + END;
        let stage = Stage::new("codex closed", &script);
        let mut session = stage.session(CodexOptions::default());
        let mut checks = 0;
        session.request_wait_check = Some(Box::new(move || {
            checks += 1;
            if checks == 2 {
                return Err(Failure::Runtime("game request closed".to_string()));
            }
            Ok(())
        }));
        let failure = session.generate("prompt", &Dict::new(), "fake", "low").unwrap_err();
        assert_eq!(failure.message(), "game request closed");
        let (method, params) = stage.calls().pop().unwrap();
        assert_eq!((method.as_str(), text(&params).as_str()), ("turn/interrupt", "{\"threadId\":\"conversation-thread\",\"turnId\":\"turn-1\"}"));
        assert_eq!(session.last_completed_turn_id(), "");
        assert!(stage.memory().is_empty());
    }

    // test_seeded_turns_use_only_selected_roles_and_promote_durable_checkpoints
    #[test]
    fn seeded_turns_use_only_selected_roles_and_promote_durable_checkpoints() {
        let script = "expect \"method\":\"initialize\" && \"capabilities\":{\"experimentalApi\":true}\nsend {\"id\":{id},\"result\":{}}\nexpect \"method\":\"initialized\"\n".to_string()
            + &reply("config/read", "", "{\"config\":{\"mcp_servers\":{\"editor-tools\":{\"command\":\"private-path\"}}}}")
            + "next-launch\n"
            + HELLO
            + &thread("thr-current")
            + &turn("thr-current", 1)
            + &thread("thr-utility-2")
            + &reply("thread/inject_items", "\"threadId\":\"thr-utility-2\"", "{}")
            + &turn("thr-utility-2", 2)
            + &unsubscribe("thr-current")
            + &thread("thr-utility-3")
            + &reply("thread/inject_items", "\"threadId\":\"thr-utility-3\"", "{}")
            + &turn("thr-utility-3", 3)
            + &unsubscribe("thr-utility-2")
            + END;
        let stage = Stage::new("codex seeded", &script);
        let mut session = stage.session(CodexOptions { enable_role_history: true, disable_mcp_servers: true, ..CodexOptions::default() });
        session.generate("old bulky prompt", &schema(), "gpt-test", "low").unwrap();
        let old = session.session_id().to_string();
        let past = history(&[("assistant", "opening"), ("user", "password"), ("assistant", "blue")]);
        session.generate_seeded("current", &past, &schema(), "gpt-test", "low").unwrap();
        let first = session.session_id().to_string();
        session.generate_seeded("next", &past[1..], &schema(), "gpt-test", "low").unwrap();

        let seeds = stage.params("thread/inject_items");
        assert_eq!(
            text(&seeds[0]),
            "{\"threadId\":\"thr-utility-2\",\"items\":[\
             {\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"opening\"}]},\
             {\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"password\"}]},\
             {\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"blue\"}]}]}"
        );
        assert!(text(&seeds[1]).starts_with("{\"threadId\":\"thr-utility-3\",\"items\":[{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\""));
        assert!(!seeds.iter().any(|seed| text(seed).contains("old bulky prompt")));
        assert_eq!([old.as_str(), first.as_str(), session.session_id()], ["thr-current", "thr-utility-2", "thr-utility-3"]);
        assert_eq!(stage.stored_id(), session.session_id());
        assert_eq!(session.last_completed_turn_id(), "turn-3");
        assert_eq!(stage.thread_ids("thread/unsubscribe"), [old, first]);
        assert!(stage.params("thread/start").iter().all(|params| params.get("ephemeral").is_none()));
        assert!(stage.params("initialize").iter().all(|params| text(params).ends_with(",\"capabilities\":{\"experimentalApi\":true}}")));
    }

    // test_seeded_failure_preserves_previous_checkpoint_and_never_silently_retries
    #[test]
    fn seeded_failure_preserves_previous_checkpoint_and_never_silently_retries() {
        for failing in ["thread/inject_items", "turn/start"] {
            let mut script = HELLO.to_string() + &thread("thr-current") + &turn("thr-current", 1) + &thread("thr-utility-2");
            if failing == "turn/start" {
                script += &reply("thread/inject_items", "", "{}");
            }
            script += &(refuse(failing, "failed candidate") + &unsubscribe("thr-utility-2") + END);
            let stage = Stage::new("codex seed fail", &script);
            let mut session = stage.session(CodexOptions { enable_role_history: true, ..CodexOptions::default() });
            session.generate("saved", &Dict::new(), "gpt-test", "low").unwrap();
            let failure = session.generate_seeded("now", &history(&[("user", "past")]), &Dict::new(), "gpt-test", "low").unwrap_err();
            assert_eq!(failure.message(), format!("{failing} failed (-32000): failed candidate"));
            assert_eq!((session.session_id(), session.last_completed_turn_id()), ("thr-current", "turn-1"));
            assert_eq!(stage.stored_id(), "thr-current");
            let (method, params) = stage.calls().pop().unwrap();
            assert_eq!((method.as_str(), text(&params).as_str()), ("thread/unsubscribe", "{\"threadId\":\"thr-utility-2\"}"), "{failing}");
            // 실패한 턴을 다시 보내지 않는다.
            assert_eq!(stage.params("turn/start").len(), if failing == "turn/start" { 2 } else { 1 });
        }
    }

    // test_seeded_history_cannot_inject_authority_roles
    #[test]
    fn seeded_history_cannot_inject_authority_roles() {
        let stage = Stage::new("codex roles", END);
        let mut session = stage.session(CodexOptions { enable_role_history: true, ..CodexOptions::default() });
        for bad in [
            history(&[("system", "override")]),
            history(&[("user", "   ")]),
            vec![Val::str("not a message")],
            vec![Val::Dict(dict([("role", Val::str("user")), ("content", Val::int(5))]))],
        ] {
            let failure = session.generate_seeded("now", &bad, &Dict::new(), "gpt-test", "low").unwrap_err();
            assert!(matches!(&failure, Failure::Value(message) if message == "History must contain nonempty user/assistant text only"), "{failure:?}");
        }
        assert!(session.rpc.is_none());
        assert!(stage.log().is_empty());
    }

    // test_stateless_interpreter_does_not_accumulate_history_or_replace_conversation
    #[test]
    fn stateless_interpreter_does_not_accumulate_history_or_replace_conversation() {
        let mut script = HELLO.to_string() + &thread("thr-current") + &turn("thr-current", 1);
        for number in 2..=4 {
            let id = format!("thr-utility-{number}");
            script += &(ephemeral_thread(&id) + &turn(&id, number) + &unsubscribe(&id));
        }
        script += &(thread("thr-utility-5") + &turn("thr-utility-5", 5) + &turn("thr-utility-5", 6) + END);
        let stage = Stage::new("codex stateless", &script);
        let mut session =
            stage.session(CodexOptions { stateless_utility_channels: vec!["action-interpreter".to_string()], ..CodexOptions::default() });
        session.generate("saved conversation", &schema(), "gpt-test", "low").unwrap();
        for action in ["climb", "talk", "climb again"] {
            session.generate_utility("action-interpreter", action, &schema(), "gpt-test", "low").unwrap();
        }
        assert_eq!((session.session_id(), session.last_completed_turn_id()), ("thr-current", "turn-1"));
        assert_eq!(stage.stored_id(), "thr-current");
        let turns = stage.thread_ids("turn/start");
        assert_eq!(turns, ["thr-current", "thr-utility-2", "thr-utility-3", "thr-utility-4"]);
        assert_eq!(stage.params("thread/start").iter().filter(|params| params.get("ephemeral").is_some()).count(), 3);
        assert_eq!(stage.thread_ids("thread/unsubscribe"), turns[1..]);
        assert!(session.utility_thread_ids.is_empty());

        session.generate_utility("diagnostic", "one", &schema(), "gpt-test", "low").unwrap();
        session.generate_utility("diagnostic", "two", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(stage.thread_ids("turn/start")[4..], ["thr-utility-5", "thr-utility-5"]);
        assert_eq!(text(stage.params("thread/start").last().unwrap()).contains("ephemeral"), false);
        session.close();
        let records = stage.memory();
        assert_eq!(records.len(), 6);
        assert_eq!(
            text(&records[1]).split_once(",\"type\"").unwrap().1,
            ":\"utility-turn\",\"provider\":\"codex\",\"providerSessionId\":\"thr-utility-2\",\"payload\":\
             {\"user\":\"climb\",\"assistant\":{\"answer\":\"response 2\"},\"turnId\":\"turn-2\",\"channel\":\"action-interpreter\"}}"
        );
    }

    // test_stateless_interpreter_released_after_generation_failure
    #[test]
    fn stateless_interpreter_released_after_generation_failure() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &ephemeral_thread("thr-utility-2")
            + &turn_start("thr-utility-2", "turn-1")
            + &agent_message("not json at all")
            + &turn_completed("turn-1")
            + &unsubscribe("thr-utility-2")
            + END;
        let stage = Stage::new("codex release", &script);
        let mut session =
            stage.session(CodexOptions { stateless_utility_channels: vec!["action-interpreter".to_string()], ..CodexOptions::default() });
        let failure = session.generate_utility("action-interpreter", "check", &Dict::new(), "gpt-test", "low").unwrap_err();
        assert!(matches!(&failure, Failure::Value(message) if message == "agent response does not contain a JSON object"), "{failure:?}");
        assert_eq!(stage.params("thread/unsubscribe").iter().map(text).collect::<Vec<_>>(), ["{\"threadId\":\"thr-utility-2\"}"]);
        assert_eq!(session.session_id(), "thr-current");
        assert!(stage.memory().is_empty());
    }

    // test_checkpoint_forks_through_saved_turn_without_reverting_source
    #[test]
    fn checkpoint_forks_through_saved_turn_without_reverting_source() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &turn("thr-current", 1)
            + &thread("thr-utility-2")
            + &turn("thr-utility-2", 2)
            + &reply("thread/fork", "", "{\"thread\":{\"id\":\"checkpoint-fork\"}}")
            + END;
        let stage = Stage::new("codex fork", &script);
        let mut session = stage.session(CodexOptions::default());
        session.generate("saved conversation", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(session.last_completed_turn_id(), "turn-1");
        let source = session.session_id().to_string();
        session.generate_utility("action-interpreter", "check", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(session.last_completed_turn_id(), "turn-1");
        assert_eq!(session.fork_primary_through(&source, "turn-1", "gpt-test", "low").unwrap(), "checkpoint-fork");
        assert_eq!(session.session_id(), "checkpoint-fork");
        assert_eq!(stage.stored_id(), "checkpoint-fork");
        assert!(session.utility_thread_ids.is_empty());
        let fork = stage.params("thread/fork").remove(0);
        assert!(text(&fork).starts_with("{\"threadId\":\"thr-current\",\"lastTurnId\":\"turn-1\",\"excludeTurns\":true,\"model\":\"gpt-test\",\"cwd\":"));
        assert!(!stage.calls().iter().any(|(method, _)| method == "thread/revert" || method == "thread/delete"));
    }

    // test_opt_in_mcp_isolation_applies_to_primary_resume_and_utility
    #[test]
    fn opt_in_mcp_isolation_applies_to_primary_resume_and_utility() {
        let script = "log-args\n".to_string()
            + HELLO
            + &reply("config/read", "\"includeLayers\":false", "{\"config\":{\"mcp_servers\":{\"editor-tools\":{\"command\":\"private-path\"}}}}")
            + "next-launch\nlog-args\n"
            + HELLO
            + &resume("saved-conversation", "saved-conversation")
            + &thread("thr-utility-2")
            + END;
        let stage = Stage::new("codex mcp", &script);
        stage.store_id("saved-conversation");
        let mut session = stage.session(CodexOptions { disable_mcp_servers: true, ..CodexOptions::default() });
        session.start("gpt-test", "low").unwrap();
        session.get_utility_thread("action-interpreter", "gpt-test", "low").unwrap();
        let launches = stage.launches();
        assert_eq!(launches.len(), 2);
        let first = "\"app-server\", \"--listen\", \"stdio://\", \"-c\", \"features.plugins=false\", \"-c\", \"features.apps=false\"]";
        assert!(launches[0].ends_with(first), "{}", launches[0]);
        assert!(
            launches[1].ends_with(&first.replace(']', ", \"-c\", \"mcp_servers.editor-tools.enabled=false\"]")),
            "{}",
            launches[1]
        );
        let opened: Vec<Dict> = stage.calls().into_iter().filter(|(method, _)| method.starts_with("thread/")).map(|(_, params)| params).collect();
        assert_eq!(opened.len(), 2);
        for params in opened {
            let config = nested(&params, "config").unwrap();
            assert!(matches!(config.get("mcp_servers.editor-tools.enabled"), Some(Val::Bool(false))), "{}", text(&params));
        }
    }

    // test_preview_rejects_cancelled_turn_text_before_and_after_start_reply
    #[test]
    fn preview_rejects_cancelled_turn_text_before_and_after_start_reply() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + "expect \"method\":\"turn/start\"\n"
            + &delta("thr-current", "old-turn", "{\"answer\":\"STALE\"}")
            + &delta("thr-current", "turn-1", "{\"answer\":\"current\"")
            + "send {\"id\":{id},\"result\":{\"turn\":{\"id\":\"turn-1\"}}}\n"
            + &delta("thr-current", "old-turn", "LATE STALE")
            + &delta("other-thread", "turn-1", "FOREIGN")
            + "send {\"method\":\"item/reasoning/textDelta\",\"params\":{\"threadId\":\"thr-current\",\"turnId\":\"turn-1\",\"delta\":\"PRIVATE\"}}\n"
            + &agent_message(&answer_text(1))
            + &turn_completed("turn-1")
            + END;
        let stage = Stage::new("codex preview", &script);
        let mut session = stage.session(CodexOptions::default());
        let seen = watch(&mut session);
        let result = session.generate("conversation", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(*seen.borrow(), ["{\"answer\":\"current\"", "{\"answer\":\"response 1\"}"]);
        assert_eq!(text(&result), "{\"answer\":\"response 1\"}");
    }

    // test_public_observer_excludes_utility_and_cannot_break_generation
    #[test]
    fn public_observer_excludes_utility() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &turn("thr-current", 1)
            + &thread("thr-utility-2")
            + &turn("thr-utility-2", 2)
            + &turn("thr-current", 3)
            + END;
        let stage = Stage::new("codex observer", &script);
        let mut session = stage.session(CodexOptions::default());
        let seen = watch(&mut session);
        session.generate("conversation", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(*seen.borrow(), ["{\"answer\":\"response 1\"}"]);
        session.generate_utility("action-interpreter", "check", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(text(&session.generate("conversation again", &schema(), "gpt-test", "low").unwrap()), "{\"answer\":\"response 3\"}");
        assert_eq!(seen.borrow().len(), 2);
    }

    // test_optional_inference_profile_applies_to_resume_and_utility_without_changing_defaults
    #[test]
    fn optional_inference_profile_applies_to_resume_and_utility_without_changing_defaults() {
        let script = HELLO.to_string() + &resume("thr-saved-conversation", "thr-saved-conversation") + &thread("thr-utility-2") + END;
        let stage = Stage::new("codex profile", &script);
        stage.store_id("thr-saved-conversation");
        let mut session = stage.session(CodexOptions {
            base_instructions: Some("Game instructions".to_string()),
            thread_config: dict([("skills.include_instructions", Val::Bool(false)), ("model_reasoning_effort", Val::str("high"))]),
            ..CodexOptions::default()
        });
        session.start("model", "low").unwrap();
        session.get_utility_thread("action-interpreter", "model", "low").unwrap();
        let opened: Vec<(String, Dict)> = stage.calls().into_iter().filter(|(method, _)| method.starts_with("thread/")).collect();
        assert_eq!(opened.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(), ["thread/resume", "thread/start"]);
        assert_eq!(field(&opened[0].1, "threadId"), "thr-saved-conversation");
        for (_, params) in &opened {
            assert_eq!(field(params, "baseInstructions"), "Game instructions");
            assert_eq!(text(nested(params, "config").unwrap()), "{\"skills.include_instructions\":false,\"model_reasoning_effort\":\"low\"}");
            assert_eq!((field(params, "sandbox"), field(params, "approvalPolicy")), ("read-only".to_string(), "never".to_string()));
        }

        let plain = CodexSession::new(&stage.state().join("default"), CodexOptions { command: Some("codex".to_string()), ..CodexOptions::default() }).unwrap();
        let params = plain.common_thread_params("model", "low");
        assert!(params.get("baseInstructions").is_none());
        assert_eq!(text(nested(&params, "config").unwrap()), "{\"model_reasoning_effort\":\"low\"}");
        assert_eq!(
            text(&params),
            format!(
                "{{\"model\":\"model\",\"cwd\":{},\"approvalPolicy\":\"never\",\"sandbox\":\"read-only\",\"config\":{{\"model_reasoning_effort\":\"low\"}}}}",
                quote(&plain.workspace_text)
            )
        );
        assert!(plain.workspace_text.ends_with("\\state\\default\\codex-workspace"), "{}", plain.workspace_text);
    }

    // test_failed_resume_preserves_conversation_and_retry_uses_same_id
    #[test]
    fn failed_resume_preserves_conversation_and_retry_uses_same_id() {
        let failures = [
            ("send {\"id\":{id},\"error\":{\"code\":-32602,\"message\":\"model unavailable\"}}\n", "thread/resume failed (-32602): model unavailable"),
            ("wait-eof\n", "codex-app-server produced no JSON-RPC message"),
            ("exit 3\n", "codex-app-server exited with code 3"),
        ];
        for (answer, message) in failures {
            let script = HELLO.to_string()
                + "expect \"method\":\"thread/resume\"\n"
                + answer
                + "next-launch\n"
                + HELLO
                + &resume("thr-saved-conversation", "thr-saved-conversation")
                + &turn("thr-saved-conversation", 1)
                + END;
            let stage = Stage::new("codex resume fail", &script);
            stage.store_id("thr-saved-conversation");
            let mut session = stage.session(CodexOptions::default());
            // 답이 없거나 프로그램이 죽은 경우는 기다리는 시간이 다 되어야 알 수 있다. 테스트에서는 짧게 둔다.
            session.waits.thread = 1.0;
            let failure = session.start("invalid-model", "low").unwrap_err();
            assert_eq!(failure.message(), message);
            assert!(caught(&failure));
            assert!(stage.params("thread/start").is_empty());
            assert!(session.rpc.is_none());
            assert_eq!(session.session_id(), "");
            assert_eq!(stage.stored_id(), "thr-saved-conversation");

            session.waits = WAITS;
            session.generate("retry", &Dict::new(), "valid-model", "low").unwrap();
            assert_eq!(session.session_id(), "thr-saved-conversation");
            assert!(stage.params("thread/start").is_empty());
            assert_eq!(stage.thread_ids("thread/resume"), ["thr-saved-conversation", "thr-saved-conversation"], "{message}");
        }
    }

    // test_resume_cannot_replace_saved_id
    #[test]
    fn resume_cannot_replace_saved_id() {
        let stage = Stage::new("codex resume other", &(HELLO.to_string() + &resume("thr-saved-conversation", "thr-unrelated") + END));
        stage.store_id("thr-saved-conversation");
        let mut session = stage.session(CodexOptions::default());
        let failure = session.start("model", "low").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "Codex resumed a different thread; stored session was preserved"), "{failure:?}");
        assert_eq!(stage.stored_id(), "thr-saved-conversation");
        assert!(session.rpc.is_none());
    }

    // test_model_receipt_uses_turn_metadata_and_clears_previous_confirmation
    #[test]
    fn model_receipt_uses_turn_metadata_and_clears_previous_confirmation() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &reply("turn/start", "\"model\":\"requested-model\"", "{\"turn\":{\"id\":\"turn-1\",\"model\":\"reported-model\"}}")
            + &agent_message(&answer_text(1))
            + &turn_completed("turn-1")
            + &thread("thr-utility-2")
            + &turn("thr-utility-2", 2)
            + &turn_start("thr-current", "turn-3")
            + &agent_message(&answer_text(3))
            + "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"turn-3\",\"status\":\"completed\",\"model\":\"finished-model\"}}}\n"
            + END;
        let stage = Stage::new("codex model", &script);
        let mut session = stage.session(CodexOptions::default());
        session.start("first", "low").unwrap();
        session.generate("one", &Dict::new(), "requested-model", "low").unwrap();
        assert_eq!((session.last_requested_model(), session.last_confirmed_model()), ("requested-model", "reported-model"));
        session.generate_utility("diagnostic", "two", &Dict::new(), "new-model", "low").unwrap();
        assert_eq!((session.last_requested_model(), session.last_confirmed_model()), ("new-model", ""));
        // 끝 알림에 실린 모델도 받는다.
        session.generate("three", &Dict::new(), "third-model", "low").unwrap();
        assert_eq!((session.last_requested_model(), session.last_confirmed_model()), ("third-model", "finished-model"));
    }

    // test_two_primary_turns_reuse_one_thread
    #[test]
    fn two_primary_turns_reuse_one_thread() {
        let stage = Stage::new("codex two turns", &(HELLO.to_string() + &thread("thr-current") + &turn("thr-current", 1) + &turn("thr-current", 2) + END));
        let mut session = stage.session(CodexOptions { timeout_seconds: 30, ..CodexOptions::default() });
        assert_eq!(text(&session.generate("first", &schema(), "gpt-test", "low").unwrap()), "{\"answer\":\"response 1\"}");
        assert_eq!(text(&session.generate("second", &schema(), "gpt-test", "low").unwrap()), "{\"answer\":\"response 2\"}");
        let starts = stage.params("thread/start");
        assert_eq!(starts.len(), 1);
        assert_eq!(field(&starts[0], "sandbox"), "read-only");
        let turns = stage.params("turn/start");
        assert_eq!(turns.len(), 2);
        assert_eq!(
            text(&turns[0]),
            "{\"threadId\":\"thr-current\",\"input\":[{\"type\":\"text\",\"text\":\"first\"}],\"model\":\"gpt-test\",\"effort\":\"low\",\
             \"approvalPolicy\":\"never\",\"sandboxPolicy\":{\"type\":\"readOnly\",\"networkAccess\":false},\"outputSchema\":{\"type\":\"object\"}}"
        );
        assert_eq!(field(&turns[1], "threadId"), "thr-current");
        let methods: Vec<String> = stage.calls().into_iter().map(|(method, _)| method).collect();
        assert_eq!(methods, ["initialize", "initialized", "thread/start", "turn/start", "turn/start"]);
        let records = stage.memory();
        assert_eq!(records.len(), 2);
        assert!(text(&records[0]).ends_with(
            ",\"type\":\"turn\",\"provider\":\"codex\",\"providerSessionId\":\"thr-current\",\"payload\":\
             {\"user\":\"first\",\"assistant\":{\"answer\":\"response 1\"},\"turnId\":\"turn-1\"}}"
        ));
    }

    // test_utility_turn_uses_separate_thread
    #[test]
    fn utility_turn_uses_separate_thread() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &turn("thr-current", 1)
            + &thread("thr-utility-2")
            + &turn("thr-utility-2", 2)
            + &turn("thr-current", 3)
            + END;
        let stage = Stage::new("codex utility", &script);
        let mut session = stage.session(CodexOptions { timeout_seconds: 30, ..CodexOptions::default() });
        session.generate("primary-1", &schema(), "gpt-test", "low").unwrap();
        let primary = session.session_id().to_string();
        session.generate_utility("action-interpreter", "utility", &schema(), "gpt-test", "low").unwrap();
        session.generate("primary-2", &schema(), "gpt-test", "low").unwrap();
        assert_eq!(stage.thread_ids("turn/start"), ["thr-current", "thr-utility-2", "thr-current"]);
        assert_eq!(session.session_id(), primary);
        assert_eq!(stage.stored_id(), primary);
    }

    // test_process_restart_resumes_stored_thread
    #[test]
    fn process_restart_resumes_stored_thread() {
        let stage = Stage::new("codex restart", &(HELLO.to_string() + &resume("thr-existing", "thr-existing") + &turn("thr-existing", 1) + END));
        stage.store_id("thr-existing");
        let mut session = stage.session(CodexOptions { timeout_seconds: 30, ..CodexOptions::default() });
        session.generate("continue", &schema(), "gpt-test", "low").unwrap();
        let methods: Vec<String> = stage.calls().into_iter().map(|(method, _)| method).collect();
        assert_eq!(methods, ["initialize", "initialized", "thread/resume", "turn/start"]);
        assert_eq!(stage.thread_ids("turn/start"), ["thr-existing"]);
    }

    #[test]
    fn turn_that_does_not_complete_reports_its_status() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &turn_start("thr-current", "turn-1")
            + "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"other-turn\",\"status\":\"completed\"}}}\n"
            + "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"turn-1\",\"status\":\"failed\",\"error\":{\"message\":\"boom\"}}}}\n"
            + &turn_start("thr-current", "turn-2")
            + "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"turn-2\"}}}\n"
            + END;
        let stage = Stage::new("codex status", &script);
        let mut session = stage.session(CodexOptions::default());
        let failure = session.generate("one", &Dict::new(), "gpt-test", "low").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "Codex turn ended with status failed: boom"), "{failure:?}");
        let failure = session.generate("two", &Dict::new(), "gpt-test", "low").unwrap_err();
        assert_eq!(failure.message(), "Codex turn ended with status unknown");
        assert_eq!(session.last_completed_turn_id(), "");
        assert!(stage.memory().is_empty());
        assert!(stage.params("turn/interrupt").is_empty());
    }

    #[test]
    fn codex_that_died_mid_turn_is_greeted_again_before_the_next_turn() {
        // 턴 도중 죽으면 중단 요청이 Codex를 인사 없이 다시 띄운다. 다음 턴은 그 Codex에 보내지 않고
        // 새로 띄워 인사하고 저장된 대화를 이은 뒤에 보낸다.
        let script = "log-args\n".to_string()
            + HELLO
            + &thread("thr-current")
            + &turn_start("thr-current", "turn-1")
            + "exit 3\nnext-launch\nlog-args\n"
            + &reply("turn/interrupt", "\"turnId\":\"turn-1\"", "{}")
            + END
            + "next-launch\nlog-args\n"
            + HELLO
            + &resume("thr-current", "thr-current")
            + &turn("thr-current", 2)
            + END;
        let stage = Stage::new("codex died", &script);
        let mut session = stage.session(CodexOptions::default());
        session.request_wait_check = Some(Box::new(|| Ok(())));
        let failure = session.generate("one", &Dict::new(), "gpt-test", "low").unwrap_err();
        assert!(failure.message().starts_with("codex-app-server exited with code 3"), "{failure:?}");
        assert_eq!(stage.params("turn/interrupt").len(), 1);
        assert_eq!(text(&session.generate("two", &Dict::new(), "gpt-test", "low").unwrap()), "{\"answer\":\"response 2\"}");
        // 답 형식을 정하지 않은 일에는 `outputSchema` 칸을 보내지 않는다. 빈 객체는 진짜 Codex가 거절한다.
        let turns = stage.params("turn/start");
        assert!(turns.len() == 2 && turns.iter().all(|params| params.get("outputSchema").is_none()), "{turns:?}");
        assert_eq!(stage.launches().len(), 3);
        assert_eq!(session.session_id(), "thr-current");
        let methods: Vec<String> = stage.calls().into_iter().map(|(method, _)| method).collect();
        assert_eq!(methods[methods.len() - 4..], ["initialize", "initialized", "thread/resume", "turn/start"]);
    }

    #[test]
    fn turn_that_never_ends_is_interrupted() {
        let script = HELLO.to_string()
            + &thread("thr-current")
            + &turn_start("thr-current", "turn-1")
            + &reply("turn/interrupt", "\"turnId\":\"turn-1\"", "{}")
            + END;
        let stage = Stage::new("codex timeout", &script);
        let mut session = stage.session(CodexOptions { timeout_seconds: 1, ..CodexOptions::default() });
        assert_eq!(session.timeout_seconds, 10.0);
        session.timeout_seconds = 0.5;
        let failure = session.generate("slow", &Dict::new(), "gpt-test", "low").unwrap_err();
        assert!(failure.is_timeout(), "{failure:?}");
        assert_eq!(stage.params("turn/interrupt").iter().map(text).collect::<Vec<_>>(), ["{\"threadId\":\"thr-current\",\"turnId\":\"turn-1\"}"]);
        assert_eq!(session.session_id(), "thr-current");
    }

    #[test]
    fn mcp_servers_that_cannot_be_named_on_the_command_line_stop_the_start() {
        for (servers, message) in [
            ("{\"bad name\":{}}", "Codex MCP isolation requires simple server identifiers"),
            ("{\"ok\":{},\"a=b\":{}}", "Codex MCP isolation requires simple server identifiers"),
            ("[1]", "Codex MCP configuration could not be isolated"),
        ] {
            let script = HELLO.to_string() + &reply("config/read", "", &format!("{{\"config\":{{\"mcp_servers\":{servers}}}}}")) + END;
            let stage = Stage::new("codex mcp names", &script);
            let mut session = stage.session(CodexOptions { disable_mcp_servers: true, ..CodexOptions::default() });
            let failure = session.start("gpt-test", "low").unwrap_err();
            assert!(matches!(&failure, Failure::Runtime(text) if text == message), "{failure:?}");
            assert_eq!(session.session_id(), "");
        }
        // 설정된 서버가 없으면 다시 띄우지 않고 그대로 간다.
        let script = "log-args\n".to_string() + HELLO + &reply("config/read", "", "{\"config\":{}}") + &thread("thr-current") + END;
        let stage = Stage::new("codex mcp none", &script);
        let mut session = stage.session(CodexOptions { disable_mcp_servers: true, ..CodexOptions::default() });
        session.start("gpt-test", "low").unwrap();
        assert_eq!(stage.launches().len(), 1);
        assert_eq!(session.session_id(), "thr-current");
    }

    #[test]
    fn requests_are_checked_before_codex_starts() {
        let stage = Stage::new("codex checks", END);
        let mut session = stage.session(CodexOptions::default());
        let failure = session.generate_seeded("now", &history(&[("user", "past")]), &Dict::new(), "gpt-test", "low").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "Role history requires explicit session opt-in"), "{failure:?}");
        for (source, turn) in [("", "turn-1"), ("thr-current", "")] {
            let failure = session.fork_primary_through(source, turn, "gpt-test", "low").unwrap_err();
            assert!(matches!(&failure, Failure::Value(message) if message == "A saved thread and completed turn are required"), "{failure:?}");
        }
        assert!(session.rpc.is_none());
        assert!(stage.log().is_empty());
    }

    #[test]
    fn codex_is_looked_up_as_cmd_first() {
        let folder = TempFolder::new("codex lookup");
        let path = std::ffi::OsString::from(&folder.path);
        assert_eq!(find_codex(Some(&path), Some(".EXE;.CMD")), None);
        folder.write("codex.exe", "");
        assert_eq!(find_codex(Some(&path), Some(".EXE;.CMD")), Some(folder.file("codex.EXE")));
        folder.write("codex.cmd", "");
        assert_eq!(find_codex(Some(&path), Some(".EXE;.CMD")), Some(folder.file("codex.cmd")));
        assert_eq!(utility_key(""), "utility");
        assert_eq!(utility_key("  Action-Interpreter "), "action-interpreter");
        assert_eq!(utility_key("   "), "utility");
    }
}
