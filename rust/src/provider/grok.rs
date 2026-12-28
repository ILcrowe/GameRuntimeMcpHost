//! Grok을 한 번 띄워 두고(`grok agent stdio`, ACP) 같은 대화에 턴을 이어 보내는 세션.
//!
//! Python `game_runtime_grok_acp_session.py`를 옮긴 것이다. Grok 하나에 본 대화 하나를 두고, 보조 일은
//! 다른 대화에서 돌린다. 저장 범위가 바뀌면 Grok을 끄지 않고 대화만 바꾼다.
//!
//! 요청을 보내기 전에 세 가지를 지킨다. 사용자 동의가 없으면 설정·로그인·Grok에 손대지 않는다.
//! 전용 실행 설정을 점검해 동의에 묶기 전에는 Grok을 켜지 않는다. Grok이 남긴 대화 폴더에서 그 설정이
//! 실제로 적용된 것이 확인되지 않으면 요청을 보내지 않고, 보낸 뒤에도 확인되지 않으면 답을 버린다.
//! 로그인(`authenticate`)은 이 세션이 대신 요청하지 않는다.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::provider::codex::{dict, make_folder, nested, os_text, RequestCheck};
use crate::provider::grok_profile::{self, Consent, Decision, Inventory, NativeEvidence};
use crate::provider::rpc::{Handler, RpcClient};
use crate::provider::store::{extract_json_object, remaining_request_timeout, ConversationStream, SessionIds};
use crate::provider::{process, Failure};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

const PROVIDER: &str = "grok";
const RPC_NAME: &str = "grok-acp";
/// 턴 하나가 끝나기를 기다리는 시간(초)의 기본값과 최솟값.
const DEFAULT_TURN_SECONDS: u64 = 150;
const MIN_TURN_SECONDS: u64 = 10;
/// 턴이 아닌 요청(첫 인사, 대화 열기·잇기, 모델·추론량 바꾸기)을 기다리는 시간(초).
const SETUP_SECONDS: f64 = 30.0;
/// 켜기 전 점검(`grok inspect --json`)을 기다리는 시간.
const INSPECT_TIMEOUT: Duration = Duration::from_secs(20);
/// 대화 기록에서 메모리에 들고 있는 끝부분의 개수.
const CONVERSATION_TAIL: usize = 128;

/// 지금의 동의를 알려 주는 함수: (답, 허락한 범위). 요청을 보내기 전과 답을 기다리는 동안 되풀이해 부른다.
pub type ConsentSource = Box<dyn FnMut() -> (Decision, String)>;

pub struct GrokOptions {
    /// 턴 하나가 끝나기를 기다리는 시간(초). 10보다 작으면 10이다.
    pub timeout_seconds: u64,
    /// Grok 실행 파일. 없으면 PATH에서 `grok.cmd`, `grok` 순서로 찾는다.
    pub command: Option<String>,
    /// 비워 두면 Grok이 고른 모델로 돈다.
    pub model: Option<String>,
    /// 비워 두면 추론량을 건드리지 않는다. `default`는 Grok이 그 모델의 기본이라고 알린 값이다.
    pub reasoning_effort: Option<String>,
    pub system_prompt: String,
    /// 로그인이 들어 있는 Grok 홈. 없으면 환경 변수 `GAME_RUNTIME_GROK_SOURCE_HOME`, `GROK_HOME`,
    /// 사용자 폴더의 `.grok` 순서로 고른다. 고르기만 하고 안의 설정·로그인 파일은 읽거나 쓰지 않는다.
    pub source_grok_home: Option<PathBuf>,
    /// Grok 작업 폴더를 둘 곳. 여러 저장 범위가 Grok 하나를 함께 쓸 때 범위 폴더 밖에 둔다. 없으면 상태 폴더다.
    pub transport_root: Option<PathBuf>,
    /// 시작할 때의 동의. 없으면 상태 폴더에 대해 아직 답하지 않은 것으로 둔다.
    pub consent: Option<Consent>,
    pub consent_source: Option<ConsentSource>,
}

impl Default for GrokOptions {
    fn default() -> Self {
        GrokOptions {
            timeout_seconds: DEFAULT_TURN_SECONDS,
            command: None,
            model: None,
            reasoning_effort: None,
            system_prompt: grok_profile::DEFAULT_SYSTEM_PROMPT.to_string(),
            source_grok_home: None,
            transport_root: None,
            consent: None,
            consent_source: None,
        }
    }
}

pub struct GrokSession {
    state_root: PathBuf,
    state_root_text: String,
    workspace: PathBuf,
    workspace_text: String,
    runtime_grok_home: PathBuf,
    consent: Consent,
    consent_source: Option<ConsentSource>,
    timeout_seconds: f64,
    command: String,
    model: String,
    reasoning_effort: String,
    system_prompt: String,
    descriptor: SessionIds,
    memory_stream: ConversationStream,
    grok_session_id: String,
    utility_session_ids: HashMap<String, String>,
    rpc: Option<RpcClient>,
    loaded_session_ids: HashSet<String>,
    /// 대화마다 Grok이 알린 모델 고르기 칸. 알리지 않은 대화는 들어 있지 않다.
    session_model_options: HashMap<String, Dict>,
    last_requested_model: String,
    last_confirmed_model: String,
    last_confirmed_reasoning_effort: String,
    /// 게임이 준 기한(Unix ms). 0이면 없다. 요청마다 남은 시간만큼만 기다린다.
    pub request_deadline_unix_ms: u64,
    /// 턴을 기다리는 동안 불리는 확인 함수. 오류를 돌려주면 턴을 멈추라고 알리고 Grok을 끈다.
    pub request_wait_check: Option<RequestCheck>,
    runtime_profile: Dict,
    profile_path: PathBuf,
    private_user_home: PathBuf,
    runtime_inventory: Option<Inventory>,
    native_profile_evidence: HashMap<String, NativeEvidence>,
}

fn not_started() -> Failure {
    Failure::Runtime("Grok ACP is not started".to_string())
}

fn os_failure(error: std::io::Error) -> Failure {
    Failure::os(&error)
}

fn find_grok(path: Option<&OsStr>, pathext: Option<&str>) -> Option<String> {
    process::find_program("grok.cmd", path, pathext).or_else(|| process::find_program("grok", path, pathext))
}

/// 로그인이 들어 있는 Grok 홈을 고른다.
fn source_home(configured: Option<&Path>) -> Result<PathBuf, Failure> {
    let from_env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let chosen = match configured {
        Some(path) => path.to_path_buf(),
        None => match from_env("GAME_RUNTIME_GROK_SOURCE_HOME").or_else(|| from_env("GROK_HOME")) {
            Some(path) => path,
            None => from_env("USERPROFILE")
                .map(|home| home.join(".grok"))
                .ok_or_else(|| Failure::Runtime("Could not determine home directory.".to_string()))?,
        },
    };
    Ok(grok_profile::resolved(&chosen))
}

/// `str(first or second or "").strip()`.
fn first_text(first: &str, second: &str) -> String {
    PyStr::from(if first.is_empty() { second } else { first }).strip().to_string_lossy()
}

fn or_null(value: Option<&Val>) -> &Val {
    value.unwrap_or(&Val::Null)
}

fn is_text(value: Option<&Val>, expected: &str) -> bool {
    value.is_some_and(|value| pyjson::equal(value, &Val::str(expected)))
}

/// 모델 고르기 칸에 적힌 지금 모델. 글이 아니면 빈 글이다.
fn current_model(option: Option<&Dict>) -> String {
    let current = option.and_then(|option| option.get("currentValue"));
    let current = match current {
        Some(Val::Dict(fields)) => fields.get("value"),
        other => other,
    };
    match current {
        Some(Val::Str(model)) => model.to_string_lossy(),
        _ => String::new(),
    }
}

/// 게임이 적어 둔 동의를 다시 읽어 맞춘다.
fn refresh(consent: &mut Consent, source: &mut Option<ConsentSource>) {
    if let Some(source) = source.as_mut() {
        let (decision, scope) = source();
        consent.update(decision, &scope);
    }
}

/// 폴더를 통째로 복사한다(`shutil.copytree`).
fn copy_tree(source: &Path, destination: &Path) -> Result<(), Failure> {
    std::fs::create_dir(destination).map_err(os_failure)?;
    for entry in std::fs::read_dir(source).map_err(os_failure)? {
        let entry = entry.map_err(os_failure)?;
        let (from, to) = (entry.path(), destination.join(entry.file_name()));
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(os_failure)?;
        }
    }
    Ok(())
}

impl GrokSession {
    pub fn new(state_root: &Path, options: GrokOptions) -> Result<Self, Failure> {
        let state_root = grok_profile::resolved(state_root);
        make_folder(&state_root)?;
        let workspace = match &options.transport_root {
            Some(root) => grok_profile::resolved(root).join("grok-workspace"),
            None => state_root.join("grok-workspace"),
        };
        make_folder(&workspace)?;
        let runtime_grok_home = source_home(options.source_grok_home.as_deref())?;
        let command = match options.command.filter(|command| !command.is_empty()) {
            Some(command) => command,
            None => find_grok(std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                .ok_or_else(|| Failure::Os("Grok Build CLI was not found. Verify `grok version`.".to_string()))?,
        };
        let stripped = PyStr::from(options.system_prompt.as_str()).strip().to_string_lossy();
        let system_prompt = if stripped.is_empty() { grok_profile::DEFAULT_SYSTEM_PROMPT.to_string() } else { stripped };
        let descriptor = SessionIds::new(&state_root.join("provider_sessions.json"))?;
        let memory_stream = ConversationStream::open(&state_root.join("memory-stream").join("external-gm.jsonl"), CONVERSATION_TAIL)?;
        let state_root_text = os_text(&state_root);
        Ok(GrokSession {
            consent: options.consent.unwrap_or_else(|| Consent::new(Decision::Pending, &state_root_text)),
            consent_source: options.consent_source,
            state_root,
            state_root_text,
            workspace_text: os_text(&workspace),
            runtime_grok_home,
            timeout_seconds: options.timeout_seconds.max(MIN_TURN_SECONDS) as f64,
            command,
            model: options.model.unwrap_or_default(),
            reasoning_effort: options.reasoning_effort.unwrap_or_default(),
            runtime_profile: grok_profile::story_runtime_profile(&system_prompt),
            system_prompt,
            grok_session_id: descriptor.read_id(PROVIDER),
            descriptor,
            memory_stream,
            utility_session_ids: HashMap::new(),
            rpc: None,
            loaded_session_ids: HashSet::new(),
            session_model_options: HashMap::new(),
            last_requested_model: String::new(),
            last_confirmed_model: String::new(),
            last_confirmed_reasoning_effort: String::new(),
            request_deadline_unix_ms: 0,
            request_wait_check: None,
            profile_path: workspace.join(grok_profile::PROFILE_FILE),
            private_user_home: workspace.join(grok_profile::PRIVATE_USER_HOME),
            workspace,
            runtime_inventory: None,
            native_profile_evidence: HashMap::new(),
        })
    }

    /// 턴 하나가 끝나기를 기다리는 시간(초)을 바꾼다.
    pub fn set_timeout_seconds(&mut self, seconds: f64) {
        self.timeout_seconds = seconds;
    }

    /// 본 대화의 ID. 아직 열지 않았으면 빈 글이다.
    pub fn session_id(&self) -> &str {
        &self.grok_session_id
    }

    /// 마지막 요청이 고른 모델. 고르지 않았으면 빈 글이다.
    pub fn last_requested_model(&self) -> &str {
        &self.last_requested_model
    }

    /// 마지막 요청에서 Grok이 쓰고 있다고 알린 모델. 알리지 않았으면 빈 글이다.
    pub fn last_confirmed_model(&self) -> &str {
        &self.last_confirmed_model
    }

    /// 마지막 요청에서 Grok이 적용했다고 확인해 준 추론량. 고르지 않았으면 빈 글이다.
    pub fn last_confirmed_reasoning_effort(&self) -> &str {
        &self.last_confirmed_reasoning_effort
    }

    /// 켜기 전 점검에서 본 것. 아직 점검하지 않았으면 `None`이다. 지금은 테스트만 읽는다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn runtime_inventory(&self) -> Option<&Inventory> {
        self.runtime_inventory.as_ref()
    }

    /// 대화 폴더에서 마지막으로 확인한 것. 지금은 테스트만 읽는다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn native_evidence(&self, session_id: &str) -> Option<&NativeEvidence> {
        self.native_profile_evidence.get(session_id)
    }

    fn require_setup(&mut self, expected_scope: Option<&str>) -> Result<(), Failure> {
        refresh(&mut self.consent, &mut self.consent_source);
        self.consent.require_setup(Some(expected_scope.unwrap_or(&self.state_root_text)))
    }

    fn require_start(&mut self, expected_scope: Option<&str>) -> Result<(), Failure> {
        refresh(&mut self.consent, &mut self.consent_source);
        self.consent.require_start(Some(expected_scope.unwrap_or(&self.state_root_text)))
    }

    fn runtime_environment(&mut self) -> Result<Vec<(String, String)>, Failure> {
        self.require_setup(None)?;
        Ok(grok_profile::story_runtime_environment(&self.runtime_grok_home, &self.private_user_home))
    }

    fn request_timeout(&self, maximum: f64) -> Result<f64, Failure> {
        remaining_request_timeout(self.request_deadline_unix_ms, maximum)
    }

    /// 전용 실행 설정 파일을 두고 `grok inspect --json`으로 끼어드는 것이 없는지 본 뒤, 그 설정의 검증값을
    /// 동의에 묶는다. 동의가 없으면 아무것도 만들지 않는다. 작업 폴더에 다른 파일이 있거나 설정 파일이
    /// 바뀌어 있으면 점검도 돌리지 않는다.
    fn prepare_runtime_profile(&mut self) -> Result<(), Failure> {
        self.require_setup(None)?;
        if !self.runtime_grok_home.is_dir() || !self.workspace.is_dir() {
            return Err(Failure::Value("기존 Grok 인증 폴더와 게임 전용 작업 폴더가 필요합니다.".to_string()));
        }
        for entry in std::fs::read_dir(&self.workspace).map_err(os_failure)? {
            let entry = entry.map_err(os_failure)?;
            let name = entry.file_name();
            let allowed = name == OsStr::new(grok_profile::PROFILE_FILE) || name == OsStr::new(grok_profile::PRIVATE_USER_HOME);
            if !allowed || entry.file_type().map_or(true, |kind| kind.is_symlink()) {
                return Err(Failure::Value("Grok 작업 폴더에는 전용 실행 설정 외의 파일을 넣을 수 없습니다.".to_string()));
            }
        }
        if !self.private_user_home.is_dir() {
            std::fs::create_dir(&self.private_user_home).map_err(os_failure)?;
        }
        let text = grok_profile::profile_text(&self.runtime_profile);
        match std::fs::read(&self.profile_path) {
            Ok(bytes) => {
                // Python의 텍스트 모드처럼 줄 끝을 `\n`으로 바꿔 견준다.
                let found = String::from_utf8(bytes).ok().map(|found| found.replace("\r\n", "\n").replace('\r', "\n"));
                if found.as_deref() != Some(text.as_str()) {
                    return Err(Failure::Value("Grok 전용 에이전트 설정이 변경됐습니다. 새 연결 전에 확인하세요.".to_string()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::write(&self.profile_path, text.replace('\n', "\r\n")).map_err(os_failure)?;
            }
            Err(error) => return Err(os_failure(error)),
        }

        let command: Vec<String> = [self.command.as_str(), "--no-auto-update", "--cwd", self.workspace_text.as_str(), "inspect", "--json"]
            .iter()
            .map(|part| part.to_string())
            .collect();
        let env = self.runtime_environment()?;
        let finished = process::run_to_end(&command, Some(&self.workspace), &env, INSPECT_TIMEOUT, "Grok inspect")?;
        if finished.code != Some(0) {
            return Err(Failure::Runtime("Grok 전용 실행 설정 점검에 실패했습니다. 진단 원문은 내보내지 않았습니다.".to_string()));
        }
        let listed = String::from_utf8(finished.stdout)
            .ok()
            .and_then(|text| pyjson::loads(&PyStr::from(text)).ok())
            .ok_or_else(|| Failure::Runtime("Grok 점검 결과를 해석하지 못했습니다.".to_string()))?;
        let inventory = grok_profile::verify_story_runtime_inventory(&listed)?;
        self.consent.bind_runtime_profile(&self.state_root, &grok_profile::sha256_hex(&text)?)?;
        self.runtime_inventory = Some(inventory);
        Ok(())
    }

    /// Grok이 남긴 이 대화의 폴더에서, 전용 실행 설정이 실제로 적용됐는지 본다.
    fn verify_native(&mut self, session_id: &str, require_tools: bool) -> Result<(), Failure> {
        if !grok_profile::is_plain_session_id(session_id) {
            return Err(Failure::Runtime("Grok 대화 ID를 확인할 수 없습니다.".to_string()));
        }
        let folder = grok_profile::native_session_folder(&self.runtime_grok_home, &self.workspace_text, session_id);
        let evidence = grok_profile::verify_native_profile(&folder, &self.system_prompt, &self.runtime_profile, require_tools)?;
        self.native_profile_evidence.insert(session_id.to_string(), evidence);
        Ok(())
    }

    /// Grok에 요청 하나를 보낸다. 보내기 전과 기다리는 동안 동의를 다시 본다. `session/prompt`는 보내기 전에
    /// 대화 폴더를 확인하고, 답이 온 뒤에는 모델에 도구 없이 갔는지까지 확인한다.
    /// `game_check`가 참이면 기다리는 동안 `request_wait_check`도 부른다.
    fn rpc_request(&mut self, method: &str, params: Dict, timeout: f64, handler: Option<Handler>, game_check: bool) -> Result<Dict, Failure> {
        if method == "authenticate" {
            return Err(Failure::Os("이 전송기는 인증을 자동으로 요청하지 않습니다.".to_string()));
        }
        self.require_start(None)?;
        let prompt_session = (method == "session/prompt").then(|| match params.get("sessionId") {
            Some(Val::Str(session_id)) => session_id.to_string_lossy(),
            _ => String::new(),
        });
        if let Some(session_id) = &prompt_session {
            self.verify_native(session_id, false)?;
        }
        let result = {
            let GrokSession { rpc, consent, consent_source, request_wait_check, state_root_text, .. } = self;
            let mut check = || -> Result<(), Failure> {
                refresh(consent, consent_source);
                consent.require_start(Some(state_root_text.as_str()))?;
                match request_wait_check.as_mut() {
                    Some(game) if game_check => game(),
                    _ => Ok(()),
                }
            };
            rpc.as_mut().ok_or_else(not_started)?.request(method, Some(Val::Dict(params)), timeout, handler, Some(&mut check))?
        };
        if let Some(session_id) = &prompt_session {
            self.verify_native(session_id, true)?;
        }
        Ok(result)
    }

    fn close_rpc(&mut self) {
        if let Some(mut rpc) = self.rpc.take() {
            rpc.close();
        }
    }

    /// 앞선 구현이 범위 폴더 안에 두던 대화를 지금의 Grok 홈으로 옮겨 둔다. 고른 대화 하나만 복사하고,
    /// 이미 와 있으면 덮어쓰지 않는다.
    fn migrate_saved_session(&mut self, scope_root: &Path, session_id: &str) -> Result<(), Failure> {
        if !grok_profile::is_plain_session_id(session_id) {
            return Err(Failure::Runtime("Invalid saved Grok session ID.".to_string()));
        }
        let destination = grok_profile::native_session_folder(&self.runtime_grok_home, &self.workspace_text, session_id);
        if destination.exists() {
            return Ok(());
        }
        let mut copies = Vec::new();
        if let Ok(entries) = std::fs::read_dir(scope_root.join("grok-runtime-home").join("sessions")) {
            for entry in entries.flatten() {
                let candidate = entry.path().join(session_id);
                if candidate.is_dir() {
                    copies.push(candidate);
                }
            }
        }
        if copies.len() > 1 {
            return Err(Failure::Runtime("Multiple legacy copies of the saved Grok session exist.".to_string()));
        }
        if let Some(source) = copies.first() {
            if let Some(parent) = destination.parent() {
                make_folder(parent)?;
            }
            copy_tree(source, &destination)?;
        }
        Ok(())
    }

    fn session_params(&self, session_id: Option<&str>) -> Dict {
        let mut params = Dict::new();
        if let Some(session_id) = session_id {
            params.set("sessionId", Val::str(session_id));
        }
        params.set("cwd", Val::str(&self.workspace_text));
        params.set("mcpServers", Val::List(Vec::new()));
        params.set("_meta", Val::Dict(dict([("agentProfile", Val::Dict(self.runtime_profile.clone()))])));
        params
    }

    /// 저장된 대화를 Grok에 다시 올린다.
    fn load_session(&mut self, session_id: &str) -> Result<(), Failure> {
        let params = self.session_params(Some(session_id));
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let loaded = self.rpc_request("session/load", params, timeout, None, false)?;
        self.capture_model_options(session_id, &loaded);
        self.verify_native(session_id, false)
    }

    fn new_session(&mut self) -> Result<String, Failure> {
        let params = self.session_params(None);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let result = self.rpc_request("session/new", params, timeout, None, false)?;
        let session_id = match result.get("sessionId") {
            Some(session_id) if session_id.truthy() => session_id.py_str().to_string_lossy(),
            _ => String::new(),
        };
        if session_id.is_empty() {
            return Err(Failure::Runtime("Grok returned no session ID.".to_string()));
        }
        self.verify_native(&session_id, false)?;
        self.capture_model_options(&session_id, &result);
        Ok(session_id)
    }

    /// Grok을 띄우고 본 대화를 준비한다. 이미 떠 있으면 아무것도 하지 않는다.
    pub fn start(&mut self) -> Result<(), Failure> {
        // 허락한 범위가 바뀌어 묶음이 풀렸으면, 떠 있어도 점검부터 다시 한다.
        if self.rpc.as_mut().is_some_and(RpcClient::is_running) && !self.consent.runtime_profile_digest().is_empty() {
            return Ok(());
        }
        self.prepare_runtime_profile()?;
        self.require_start(None)?;
        self.close_rpc();
        self.utility_session_ids.clear();
        self.loaded_session_ids.clear();
        self.session_model_options.clear();
        let profile_path = os_text(&self.profile_path);
        let mut command: Vec<String> =
            [self.command.as_str(), "--no-auto-update", "--disable-web-search", "agent", "--no-leader", "--agent-profile", profile_path.as_str()]
                .iter()
                .map(|part| part.to_string())
                .collect();
        if !self.model.is_empty() {
            command.extend(["--model".to_string(), self.model.clone()]);
        }
        command.push("stdio".to_string());
        let env = self.runtime_environment()?;
        self.rpc = Some(RpcClient::new(command, Some(self.workspace.clone()), env, true, RPC_NAME)?);
        let greeted = self.greet();
        if greeted.is_err() {
            self.close_rpc();
        }
        greeted
    }

    fn greet(&mut self) -> Result<(), Failure> {
        self.rpc.as_mut().ok_or_else(not_started)?.start()?;
        let start_hints = dict([("nonInteractive", Val::Bool(true)), ("skipGitStatus", Val::Bool(true)), ("skipProjectLayout", Val::Bool(true))]);
        let no_files = dict([("readTextFile", Val::Bool(false)), ("writeTextFile", Val::Bool(false))]);
        let params = dict([
            ("protocolVersion", Val::int(1)),
            ("clientCapabilities", Val::Dict(dict([("fs", Val::Dict(no_files)), ("terminal", Val::Bool(false))]))),
            (
                "_meta",
                Val::Dict(dict([
                    ("clientType", Val::str("storyllm-master")),
                    ("clientVersion", Val::str("1")),
                    ("startupHints", Val::Dict(start_hints)),
                    ("systemPromptOverride", Val::str(&self.system_prompt)),
                ])),
            ),
        ]);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        // Grok이 로그인 방법을 알려 와도 로그인을 요청하지 않는다.
        let init = self.rpc_request("initialize", params, timeout, None, false)?;
        if self.grok_session_id.is_empty() {
            self.grok_session_id = self.new_session()?;
            self.descriptor.write_id(PROVIDER, &self.grok_session_id)?;
        } else {
            let (session_id, state_root) = (self.grok_session_id.clone(), self.state_root.clone());
            self.migrate_saved_session(&state_root, &session_id)?;
            // 저장된 이야기를 말없이 빈 대화로 바꾸지 않는다.
            if !nested(&init, "agentCapabilities").and_then(|capabilities| capabilities.get("loadSession")).is_some_and(Val::truthy) {
                return Err(Failure::Runtime("Grok cannot restore the saved story session.".to_string()));
            }
            self.load_session(&session_id)?;
        }
        self.loaded_session_ids.insert(self.grok_session_id.clone());
        Ok(())
    }

    /// Grok을 끄지 않고 다른 저장 범위의 대화로 바꾼다. 그 범위에 저장된 대화가 있으면 잇고 없으면 새로 연다.
    pub fn switch_scope(&mut self, scope_root: &Path) -> Result<(), Failure> {
        let root = grok_profile::resolved(scope_root);
        if grok_profile::same_folder(&root, &self.state_root) {
            return Ok(());
        }
        let root_text = os_text(&root);
        self.require_setup(Some(&root_text))?;
        self.start()?;
        self.require_start(Some(&root_text))?;
        let descriptor = SessionIds::new(&root.join("provider_sessions.json"))?;
        let mut session_id = descriptor.read_id(PROVIDER);
        if !session_id.is_empty() && !self.loaded_session_ids.contains(&session_id) {
            self.migrate_saved_session(&root, &session_id)?;
            self.load_session(&session_id)?;
        }
        if session_id.is_empty() {
            session_id = self.new_session()?;
            descriptor.write_id(PROVIDER, &session_id)?;
        }
        let stream = ConversationStream::open(&root.join("memory-stream").join("external-gm.jsonl"), CONVERSATION_TAIL)?;
        self.memory_stream.close();
        self.memory_stream = stream;
        self.state_root = root;
        self.state_root_text = root_text;
        self.descriptor = descriptor;
        self.grok_session_id = session_id.clone();
        self.loaded_session_ids.insert(session_id);
        self.utility_session_ids.clear();
        Ok(())
    }

    /// Grok이 답에 실어 보낸 모델 고르기 칸을 기억해 둔다.
    fn capture_model_options(&mut self, session_id: &str, result: &Dict) {
        let Some(options) = result.get("configOptions") else {
            if let Some(Val::Dict(legacy)) = result.get("models") {
                let option = dict([
                    ("id", Val::str("model")),
                    ("currentValue", or_null(legacy.get("currentModelId")).clone()),
                    ("transport", Val::str("session/set_model")),
                ]);
                self.session_model_options.insert(session_id.to_string(), option);
            } else if let Some(previous) = self.session_model_options.get_mut(session_id) {
                // 답에 칸이 없다고 고르는 기능이 사라진 것은 아니다. 칸은 두고, 낡았을 수 있는 값만 지운다.
                previous.set("currentValue", Val::Null);
            }
            return;
        };
        let found = match options {
            Val::List(options) => {
                options.iter().filter_map(Val::as_dict).find(|option| is_text(option.get("id"), "model") || is_text(option.get("category"), "model"))
            }
            _ => None,
        };
        match found {
            Some(option) => self.session_model_options.insert(session_id.to_string(), option.clone()),
            None => self.session_model_options.remove(session_id),
        };
    }

    /// 이 대화의 모델을 바꾼다. 모델 이름은 여기서 가리지 않고 Grok이 판정하게 넘긴다.
    fn apply_model(&mut self, session_id: &str, model: &str) -> Result<(), Failure> {
        let requested = first_text(model, &self.model);
        self.last_requested_model = requested.clone();
        let option = self.session_model_options.get(session_id).cloned();
        self.last_confirmed_model = current_model(option.as_ref());
        if requested.is_empty() || requested == self.last_confirmed_model {
            return Ok(());
        }
        // 기억해 둔 모델은 이번에 바꿔 달라는 요청의 확인이 아니다.
        self.last_confirmed_model.clear();
        let Some(option) = option.filter(|option| !option.is_empty()) else {
            return Err(Failure::Runtime(
                "Grok does not advertise in-session model selection. Update Grok Build or select provider default; the saved conversation was preserved."
                    .to_string(),
            ));
        };
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        if is_text(option.get("transport"), "session/set_model") {
            let params = dict([("sessionId", Val::str(session_id)), ("modelId", Val::str(&requested))]);
            let result = self.rpc_request("session/set_model", params, timeout, None, false)?;
            let answered = nested(&result, "_meta").and_then(|meta| nested(meta, "model"));
            if let Some(error) = answered.and_then(|answered| answered.get("Err")).filter(|error| error.truthy()) {
                return Err(Failure::Runtime(format!("Grok model change failed: {}", error.py_str().to_string_lossy())));
            }
            let mut updated = option;
            updated.set("currentValue", or_null(answered.and_then(|answered| answered.get("Ok"))).clone());
            self.session_model_options.insert(session_id.to_string(), updated);
        } else {
            let config_id = match option.get("id") {
                Some(id) if id.truthy() => id.clone(),
                _ => Val::str("model"),
            };
            let params = dict([
                ("sessionId", Val::str(session_id)),
                ("configId", config_id),
                ("value", Val::Dict(dict([("value", Val::str(&requested))]))),
            ]);
            let result = self.rpc_request("session/set_config_option", params, timeout, None, false)?;
            self.capture_model_options(session_id, &result);
        }
        self.last_confirmed_model = current_model(self.session_model_options.get(session_id));
        if !self.last_confirmed_model.is_empty() && self.last_confirmed_model != requested {
            return Err(Failure::Runtime(format!("Grok model mismatch: requested {requested}, reported {}.", self.last_confirmed_model)));
        }
        Ok(())
    }

    /// 이 대화의 지금 모델과 그 모델에 대해 Grok이 알린 것(`_meta`)을 읽는다.
    fn read_model_settings(&mut self, session_id: &str) -> Result<(Val, Dict), Failure> {
        let params = dict([("sessionId", Val::str(session_id)), ("cwd", Val::str(&self.workspace_text)), ("mcpServers", Val::List(Vec::new()))]);
        let timeout = self.request_timeout(SETUP_SECONDS)?;
        let loaded = self.rpc_request("session/load", params, timeout, None, false)?;
        let models = nested(&loaded, "models");
        let current = or_null(models.and_then(|models| models.get("currentModelId"))).clone();
        let available = match models.and_then(|models| models.get("availableModels")) {
            Some(Val::List(available)) => available.as_slice(),
            _ => &[],
        };
        let meta = available
            .iter()
            .filter_map(Val::as_dict)
            .find(|model| pyjson::equal(or_null(model.get("modelId")), &current))
            .and_then(|model| nested(model, "_meta"))
            .cloned()
            .unwrap_or_default();
        Ok((current, meta))
    }

    /// 이 대화의 추론량을 바꾸고, Grok이 그렇게 바뀌었다고 다시 알려 줄 때만 적용된 것으로 본다.
    fn apply_reasoning_effort(&mut self, session_id: &str, effort: &str) -> Result<(), Failure> {
        self.last_confirmed_reasoning_effort.clear();
        let requested = first_text(effort, &self.reasoning_effort);
        if requested.is_empty() {
            return Ok(());
        }
        let (current, meta) = self.read_model_settings(session_id)?;
        let efforts: Vec<&Dict> = match meta.get("reasoningEfforts") {
            Some(Val::List(efforts)) => efforts.iter().filter_map(Val::as_dict).collect(),
            _ => Vec::new(),
        };
        let requested = if requested == "default" {
            efforts
                .iter()
                .find(|effort| matches!(effort.get("default"), Some(Val::Bool(true))))
                .map_or_else(|| Val::str(""), |effort| or_null(effort.get("value")).clone())
        } else {
            Val::str(&requested)
        };
        let supported = efforts.iter().any(|effort| pyjson::equal(or_null(effort.get("value")), &requested));
        if !current.truthy() || !meta.get("supportsReasoningEffort").is_some_and(Val::truthy) || !supported {
            return Err(Failure::Runtime("Grok does not advertise the requested reasoning effort for this session.".to_string()));
        }
        if !pyjson::equal(or_null(meta.get("reasoningEffort")), &requested) {
            let params = dict([
                ("sessionId", Val::str(session_id)),
                ("modelId", current.clone()),
                ("_meta", Val::Dict(dict([("reasoningEffort", requested.clone())]))),
            ]);
            let timeout = self.request_timeout(SETUP_SECONDS)?;
            let result = self.rpc_request("session/set_model", params, timeout, None, false)?;
            let error = nested(&result, "_meta").and_then(|meta| nested(meta, "model")).and_then(|answered| answered.get("Err"));
            if let Some(error) = error.filter(|error| error.truthy()) {
                return Err(Failure::Runtime(format!("Grok reasoning effort change failed: {}", error.py_str().to_string_lossy())));
            }
            let (confirmed_model, meta) = self.read_model_settings(session_id)?;
            if !pyjson::equal(&confirmed_model, &current) || !pyjson::equal(or_null(meta.get("reasoningEffort")), &requested) {
                return Err(Failure::Runtime("Grok did not confirm the requested model and reasoning effort.".to_string()));
            }
        }
        self.last_confirmed_reasoning_effort = requested.py_str().to_string_lossy();
        Ok(())
    }

    /// 프롬프트 하나를 보내고 답 글에서 JSON 객체를 꺼낸다.
    fn prompt_turn(&mut self, session_id: &str, prompt: &str, output_schema: &Dict) -> Result<Dict, Failure> {
        let mut text = PyStr::from(prompt);
        text.push_str("\nReturn only a JSON object matching this schema:\n");
        text.push_py(&pyjson::dumps(&Val::Dict(output_schema.clone()), pyjson::TEXT));
        let params = dict([
            ("sessionId", Val::str(session_id)),
            // 문맥은 게임이 이미 골라 줄였다. 긴 입력을 파일로 떠넘기는 Grok의 기본 동작은, 파일을 읽고 쓸 수
            // 없는 이 연결에서는 가운데를 잃을 수 있다.
            ("_meta", Val::Dict(dict([("verbatim", Val::Bool(true))]))),
            ("prompt", Val::List(vec![Val::Dict(dict([("type", Val::str("text")), ("text", Val::Str(text))]))])),
        ]);
        let timeout = self.request_timeout(self.timeout_seconds)?;
        let mut chunks = PyStr::new();
        let result = {
            let mut receive = |message: &Dict| {
                let Some(params) = nested(message, "params") else { return };
                if !is_text(message.get("method"), "session/update") || !is_text(params.get("sessionId"), session_id) {
                    return;
                }
                let Some(update) = nested(params, "update") else { return };
                if !is_text(update.get("sessionUpdate"), "agent_message_chunk") {
                    return;
                }
                if let Some(Val::Str(chunk)) = nested(update, "content").and_then(|content| content.get("text")) {
                    chunks.push_py(chunk);
                }
            };
            self.rpc_request("session/prompt", params, timeout, Some(&mut receive), true)?
        };
        if !is_text(result.get("stopReason"), "end_turn") {
            let reason = or_null(result.get("stopReason")).py_str().to_string_lossy();
            return Err(Failure::Runtime(format!("Grok did not complete its response: {reason}")));
        }
        extract_json_object(&chunks)
    }

    fn generate_on(&mut self, prompt: &str, output_schema: &Dict, channel: &str, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.require_setup(None)?;
        self.last_requested_model = first_text(model, &self.model);
        self.last_confirmed_model.clear();
        self.last_confirmed_reasoning_effort.clear();
        self.start()?;
        self.require_start(None)?;
        if !channel.is_empty() && !self.utility_session_ids.contains_key(channel) {
            let session_id = self.new_session()?;
            self.utility_session_ids.insert(channel.to_string(), session_id);
        }
        let session_id = match self.utility_session_ids.get(channel) {
            Some(session_id) if !channel.is_empty() => session_id.clone(),
            _ => self.grok_session_id.clone(),
        };
        self.apply_model(&session_id, model)?;
        self.apply_reasoning_effort(&session_id, reasoning_effort)?;

        let started = Instant::now();
        let generated = match self.prompt_turn(&session_id, prompt, output_schema) {
            Ok(generated) => generated,
            Err(failure) => {
                // 턴이 아직 돌고 있을 수 있다. 다음 요청을 받기 전에 멈추라고 알린다.
                // 알리지 못해도 원래 실패를 그대로 돌려준다.
                if let Some(rpc) = self.rpc.as_mut() {
                    let _ = rpc.notify("session/cancel", Some(Val::Dict(dict([("sessionId", Val::str(&session_id))]))));
                }
                // 동의를 거둔 것이면 새 요청만 막고, 켜 둔 Grok과 대화 기록은 둔다.
                if !matches!(failure, Failure::Denied { .. }) {
                    self.close_rpc();
                }
                return Err(failure);
            }
        };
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
        self.generate_on(prompt, output_schema, "", model, reasoning_effort)
    }

    /// 보조 일을 그 이름(`channel`)의 다른 대화에서 돌린다. 대화는 Grok이 떠 있는 동안만 이어진다.
    pub fn generate_utility(&mut self, channel: &str, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.generate_on(prompt, output_schema, if channel.is_empty() { "utility" } else { channel }, model, reasoning_effort)
    }

    pub fn close(&mut self) {
        self.close_rpc();
        self.utility_session_ids.clear();
        self.memory_stream.close();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::provider::grok_profile::tests::{inventory_text, write_native};
    use crate::provider::grok_profile::{
        native_session_folder, resolved, story_runtime_profile, CONSENT_CANCELLED, CONSENT_DENIED, CONSENT_REQUIRED, DEFAULT_SYSTEM_PROMPT,
    };
    use crate::provider::testkit::{fake_agent, TempFolder};

    const CAN_LOAD: &str = "{\"agentCapabilities\":{\"loadSession\":true}}";
    const END: &str = "wait-eof\n";
    const ANSWER: &str = "{\"answer\":\"ok\"}";
    const SET_OK: &str = "{\"_meta\":{\"model\":{\"Ok\":\"grok-4.7\"}}}";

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

    fn in_session(id: &str) -> String {
        format!("\"sessionId\":\"{id}\"")
    }

    fn new_session(id: &str) -> String {
        reply("session/new", "", &format!("{{\"sessionId\":\"{id}\"}}"))
    }

    fn load(id: &str, result: &str) -> String {
        reply("session/load", &in_session(id), result)
    }

    fn chunk(id: &str, text: &str) -> String {
        format!(
            "send {{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"{id}\",\"update\":{{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"text\":{}}}}}}}}}\n",
            quote(text)
        )
    }

    /// 프롬프트 하나: 받고, 답 글을 조각으로 보내고, 끝났다고 답한다.
    fn prompt(id: &str) -> String {
        format!("expect \"method\":\"session/prompt\" && {}\n", in_session(id)) + &chunk(id, ANSWER) + "send {\"id\":{id},\"result\":{\"stopReason\":\"end_turn\"}}\n"
    }

    /// `session/load`의 답: 지금 모델과 그 모델의 추론량.
    fn models(effort: &str) -> String {
        format!(
            "{{\"models\":{{\"currentModelId\":\"grok-4.7\",\"availableModels\":[{{\"modelId\":\"grok-4.7\",\"_meta\":{{\"supportsReasoningEffort\":true,\
             \"reasoningEffort\":\"{effort}\",\"reasoningEfforts\":[{{\"value\":\"low\"}},{{\"value\":\"high\",\"default\":true}}]}}}}]}}}}"
        )
    }

    fn set_effort(id: &str, effort: &str) -> String {
        reply("session/set_model", &format!("{} && \"reasoningEffort\":\"{effort}\"", in_session(id)), SET_OK)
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

    fn reason_of(result: Result<impl std::fmt::Debug, Failure>) -> &'static str {
        match result {
            Err(Failure::Denied { reason, .. }) => reason,
            other => panic!("not denied: {other:?}"),
        }
    }

    fn unix_ms() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
    }

    /// 가짜 Grok 하나와 세션이 쓸 폴더. 가짜는 `grok.cmd`로 감싸 띄운다(진짜 Grok도 `.cmd`다).
    /// 켜기 전 점검(`… inspect --json`)과 켜 두는 실행(`… agent … stdio`)은 서로 다른 대본을 따른다.
    struct Stage {
        folder: TempFolder,
        command: String,
    }

    impl Stage {
        fn new(label: &str, script: &str) -> Self {
            Stage::with_inspect(label, script, &format!("log-args\nsend {}\n", inventory_text()))
        }

        fn with_inspect(label: &str, script: &str, inspect: &str) -> Self {
            let folder = TempFolder::new(label);
            std::fs::create_dir_all(folder.file("home")).unwrap();
            let script = folder.write("script.txt", script);
            let inspect = folder.write("inspect.txt", inspect);
            let shim = format!(
                "@echo off\r\nif \"%~4\"==\"inspect\" goto inspect\r\n\"{fake}\" \"{script}\" --log \"{received}\" %*\r\nexit /b %errorlevel%\r\n\
                 :inspect\r\n\"{fake}\" \"{inspect}\" --log \"{inspected}\" %*\r\nexit /b %errorlevel%\r\n",
                fake = fake_agent(),
                received = folder.file("received.log"),
                inspected = folder.file("inspect.log"),
            );
            let command = folder.write("grok.cmd", &shim);
            Stage { folder, command }
        }

        /// 대본을 바꿔 쓴다. 세션을 만든 뒤에야 알 수 있는 경로를 대본에 넣을 때 쓴다.
        fn rewrite(&self, script: &str) {
            self.folder.write("script.txt", script);
        }

        fn state(&self) -> PathBuf {
            PathBuf::from(self.folder.file("state"))
        }

        fn home(&self) -> PathBuf {
            PathBuf::from(self.folder.file("home"))
        }

        fn approved(&self) -> Consent {
            Consent::new(Decision::Approved, &os_text(&resolved(&self.state())))
        }

        /// 가짜 Grok과 임시 Grok 홈을 쓰는 세션. 동의를 따로 주지 않으면 상태 폴더에 대해 허락한 것으로 둔다.
        fn session(&self, options: GrokOptions) -> GrokSession {
            let consent = options.consent.clone().unwrap_or_else(|| self.approved());
            let options = GrokOptions { command: Some(self.command.clone()), source_grok_home: Some(self.home()), consent: Some(consent), ..options };
            GrokSession::new(&self.state(), options).unwrap()
        }

        fn native_folder(&self, session: &GrokSession, id: &str) -> PathBuf {
            native_session_folder(&resolved(&self.home()), &session.workspace_text, id)
        }

        /// Grok이 이 대화를 전용 실행 설정으로 돌린 것처럼 대화 폴더를 만들어 둔다.
        /// `tools`가 `None`이면 아직 모델을 부르지 않은 대화다(도구 정의 기록이 없다).
        fn native(&self, session: &GrokSession, id: &str, tools: Option<&str>) {
            write_native(&self.native_folder(session, id), tools, DEFAULT_SYSTEM_PROMPT, &story_runtime_profile(DEFAULT_SYSTEM_PROMPT));
        }

        fn log(&self, name: &str) -> Vec<String> {
            std::fs::read_to_string(self.folder.file(name)).unwrap_or_default().lines().map(str::to_string).collect()
        }

        /// 가짜 Grok이 받은 요청과 알림을 받은 순서대로: (이름, 인자).
        fn calls(&self) -> Vec<(String, Dict)> {
            let mut calls = Vec::new();
            for line in self.log("received.log").iter().filter(|line| line.starts_with('{')) {
                let Ok(Val::Dict(message)) = pyjson::loads(&PyStr::from(line.as_str())) else { panic!("not JSON: {line}") };
                if message.get("method").is_some() {
                    assert!(is_text(message.get("jsonrpc"), "2.0"), "{line}");
                    calls.push((field(&message, "method"), nested(&message, "params").cloned().unwrap_or_default()));
                }
            }
            calls
        }

        fn params(&self, method: &str) -> Vec<Dict> {
            self.calls().into_iter().filter(|(name, _)| name == method).map(|(_, params)| params).collect()
        }

        fn count(&self, method: &str) -> usize {
            self.params(method).len()
        }

        /// 가짜 Grok이 `method`를 `count`번 받을 때까지 잠깐 기다린다. 끈 뒤에도 가짜는 받아 둔 줄을 마저 읽는다.
        fn wait_for(&self, method: &str, count: usize) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.count(method) < count && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(self.count(method), count, "{method}: {:?}", self.log("received.log"));
        }

        /// 켜 두는 실행으로 띄운 횟수만큼, 받은 명령줄 인자.
        fn launches(&self) -> Vec<String> {
            self.log("received.log").into_iter().filter(|line| line.starts_with("args ")).collect()
        }

        /// 켜기 전 점검을 돌린 횟수만큼, 받은 명령줄 인자.
        fn inspections(&self) -> Vec<String> {
            self.log("inspect.log").into_iter().filter(|line| line.starts_with("args ")).collect()
        }

        fn memory(&self, scope: &Path) -> Vec<Dict> {
            let records = std::fs::read_to_string(scope.join("memory-stream").join("external-gm.jsonl")).unwrap();
            records
                .lines()
                .map(|line| match pyjson::loads(&PyStr::from(line)).unwrap() {
                    Val::Dict(record) => record,
                    other => panic!("not an object: {other:?}"),
                })
                .collect()
        }
    }

    /// 세션을 만들고, 대본이 돌려줄 대화들의 폴더를 미리 만들어 둔다.
    fn staged(stage: &Stage, options: GrokOptions, sessions: &[&str]) -> GrokSession {
        let session = stage.session(options);
        for id in sessions {
            stage.native(&session, id, Some("[]"));
        }
        session
    }

    // tests/test_grok_acp_session.py: test_effort_applies_per_channel_and_requires_confirmation (ignored=False)
    #[test]
    fn effort_applies_per_channel() {
        let script = hello(CAN_LOAD)
            + &new_session("s1")
            // one: 본 대화의 추론량을 high에서 low로 바꾸고 다시 읽어 확인한다.
            + &load("s1", &models("high")) + &set_effort("s1", "low") + &load("s1", &models("low")) + &prompt("s1")
            // two: 보조 대화는 따로 바꾼다.
            + &new_session("s2")
            + &load("s2", &models("high")) + &set_effort("s2", "low") + &load("s2", &models("low")) + &prompt("s2")
            // three: 이미 low라 바꾸지 않는다.
            + &load("s1", &models("low")) + &prompt("s1")
            // restore default: Grok이 기본이라고 알린 high로 돌린다.
            + &load("s1", &models("low")) + &set_effort("s1", "high") + &load("s1", &models("high")) + &prompt("s1")
            + END;
        let stage = Stage::new("grok effort", &script);
        let mut session = staged(&stage, GrokOptions { reasoning_effort: Some("low".to_string()), ..GrokOptions::default() }, &["s1", "s2"]);
        session.start().unwrap();
        assert_eq!(session.session_id(), "s1");
        assert_eq!(text(&session.generate("one", &Dict::new(), "", "").unwrap()), ANSWER);
        session.generate_utility("action-interpreter", "two", &Dict::new(), "", "").unwrap();
        session.generate("three", &Dict::new(), "", "").unwrap();
        assert_eq!(session.session_id(), "s1");
        assert_eq!(session.last_confirmed_reasoning_effort(), "low");
        let changes = stage.params("session/set_model");
        assert_eq!(changes.iter().map(|change| field(change, "sessionId")).collect::<Vec<_>>(), ["s1", "s2"]);
        assert_eq!(text(&changes[0]), "{\"sessionId\":\"s1\",\"modelId\":\"grok-4.7\",\"_meta\":{\"reasoningEffort\":\"low\"}}");

        session.generate("restore default", &Dict::new(), "", "default").unwrap();
        assert_eq!(session.last_confirmed_reasoning_effort(), "high");
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.launches().len(), 1);
        // 추론량을 읽는 요청은 전용 실행 설정을 다시 싣지 않는다.
        assert_eq!(text(&stage.params("session/load")[0]), format!("{{\"sessionId\":\"s1\",\"cwd\":{},\"mcpServers\":[]}}", quote(&session.workspace_text)));
        session.close();
    }

    // tests/test_grok_acp_session.py: test_effort_applies_per_channel_and_requires_confirmation (ignored=True)
    #[test]
    fn effort_that_grok_does_not_confirm_is_not_claimed() {
        let script = hello(CAN_LOAD) + &new_session("s1") + &load("s1", &models("high")) + &set_effort("s1", "low") + &load("s1", &models("high")) + END;
        let stage = Stage::new("grok effort ignored", &script);
        let mut session = staged(&stage, GrokOptions { reasoning_effort: Some("low".to_string()), ..GrokOptions::default() }, &["s1"]);
        let failure = session.generate("one", &Dict::new(), "", "").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "Grok did not confirm the requested model and reasoning effort."), "{failure:?}");
        assert_eq!(stage.count("session/prompt"), 0);
        assert_eq!(session.last_confirmed_reasoning_effort(), "");
        // 프롬프트를 보내기 전의 실패는 Grok을 끄지 않는다.
        assert!(session.rpc.is_some());
        session.close();
    }

    #[test]
    fn effort_that_grok_does_not_list_is_refused() {
        let script = hello(CAN_LOAD) + &new_session("s1") + &load("s1", &models("high")) + &load("s1", "{}") + END;
        let stage = Stage::new("grok effort unknown", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        for _ in 0..2 {
            let failure = session.generate("one", &Dict::new(), "", "max").unwrap_err();
            assert_eq!(failure.message(), "Grok does not advertise the requested reasoning effort for this session.");
        }
        assert_eq!(stage.count("session/set_model") + stage.count("session/prompt"), 0);
        session.close();
    }

    // tests/test_grok_acp_session.py: test_game_closed_wait_cancels_and_discards_transport
    #[test]
    fn game_closed_wait_cancels_and_discards_transport() {
        let script = hello(CAN_LOAD)
            + &new_session("s1")
            + "expect \"method\":\"session/prompt\"\nexpect \"method\":\"session/cancel\"\nwait-eof\nnext-launch\n"
            + &hello(CAN_LOAD)
            + &load("s1", "{}")
            + &prompt("s1")
            + END;
        let stage = Stage::new("grok game closed", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.start().unwrap();
        // 보내기 전과 첫 기다림은 지나가고, 그다음 확인에서 게임이 일을 닫았다고 알린다.
        let mut checks = 0;
        session.request_wait_check = Some(Box::new(move || {
            checks += 1;
            if checks < 3 {
                Ok(())
            } else {
                Err(Failure::Runtime("game cancelled".to_string()))
            }
        }));
        let failure = session.generate("one", &Dict::new(), "", "").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "game cancelled"), "{failure:?}");
        assert!(session.rpc.is_none());
        stage.wait_for("session/cancel", 1);
        assert_eq!(text(&stage.params("session/cancel")[0]), "{\"sessionId\":\"s1\"}");

        // 다음 요청은 Grok을 다시 띄워 저장된 대화를 잇는다.
        session.request_wait_check = None;
        assert_eq!(text(&session.generate("next", &Dict::new(), "", "").unwrap()), ANSWER);
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.launches().len(), 2);
        assert_eq!(stage.count("session/new"), 1);
        // 멈춘 턴은 기록에 남지 않는다.
        assert_eq!(stage.memory(&stage.state()).iter().map(|record| field(nested(record, "payload").unwrap(), "user")).collect::<Vec<_>>(), ["next"]);
        session.close();
    }

    // tests/test_grok_acp_session.py: test_provider_wait_uses_remaining_game_deadline_and_skips_expired_prompt
    #[test]
    fn expired_game_deadline_does_not_issue_another_prompt() {
        let stage = Stage::new("grok deadline expired", &(hello(CAN_LOAD) + &new_session("s1") + &prompt("s1") + END));
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.request_deadline_unix_ms = unix_ms() + 60_000;
        session.generate("one", &Dict::new(), "", "").unwrap();
        session.request_deadline_unix_ms = 1;
        let failure = session.generate("expired", &Dict::new(), "", "").unwrap_err();
        assert!(matches!(&failure, Failure::Timeout(message) if message.contains("deadline elapsed")), "{failure:?}");
        stage.wait_for("session/cancel", 1);
        assert_eq!(stage.count("session/prompt"), 1, "Expired work must not issue another prompt.");
        session.close();
    }

    // tests/test_grok_acp_session.py: test_provider_wait_uses_remaining_game_deadline_and_skips_expired_prompt
    #[test]
    fn provider_wait_uses_the_remaining_game_deadline() {
        let script = hello(CAN_LOAD) + &new_session("s1") + "expect \"method\":\"session/prompt\"\nsleep 2500\n" + END;
        let stage = Stage::new("grok deadline short", &script);
        // 턴 제한은 150초다. 게임 기한이 1.5초 남았으면 그만큼만 기다린다.
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.start().unwrap();
        session.request_deadline_unix_ms = unix_ms() + 1_500;
        let started = Instant::now();
        let failure = session.generate("one", &Dict::new(), "", "").unwrap_err();
        assert!(matches!(&failure, Failure::Timeout(message) if message == "grok-acp session/prompt timed out"), "{failure:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert!(session.rpc.is_none());
        session.close();
    }

    // tests/test_grok_acp_session.py: test_model_change_keeps_story_and_forwards_unknown_id
    #[test]
    fn model_change_keeps_story_and_forwards_unknown_id() {
        let script = hello(CAN_LOAD)
            + &reply("session/new", "", "{\"sessionId\":\"s1\",\"configOptions\":[{\"id\":\"model\",\"currentValue\":\"old\"}]}")
            + &reply("session/set_config_option", "", "{\"configOptions\":[{\"id\":\"model\",\"currentValue\":\"unlisted-new-model\"}]}")
            + &prompt("s1")
            + &prompt("s1")
            + END;
        let stage = Stage::new("grok model option", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.generate("one", &schema(), "unlisted-new-model", "").unwrap();
        session.generate("two", &schema(), "unlisted-new-model", "").unwrap();
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.launches().len(), 1);
        let changes = stage.params("session/set_config_option");
        assert_eq!(changes.len(), 1);
        assert_eq!(text(&changes[0]), "{\"sessionId\":\"s1\",\"configId\":\"model\",\"value\":{\"value\":\"unlisted-new-model\"}}");
        assert_eq!(session.last_requested_model(), "unlisted-new-model");
        assert_eq!(session.last_confirmed_model(), "unlisted-new-model");
        // 프롬프트는 게임이 준 글 뒤에 스키마를 붙여 그대로 간다.
        let sent = &stage.params("session/prompt")[0];
        assert_eq!(
            text(sent),
            "{\"sessionId\":\"s1\",\"_meta\":{\"verbatim\":true},\"prompt\":[{\"type\":\"text\",\"text\":\"one\\nReturn only a JSON object matching this schema:\\n{\\\"type\\\": \\\"object\\\"}\"}]}"
        );
        session.close();
    }

    // tests/test_grok_acp_session.py: test_missing_model_confirmation_retains_selector_without_claiming_applied_model
    #[test]
    fn missing_model_confirmation_retains_selector_without_claiming_applied_model() {
        let script = hello(CAN_LOAD)
            + &reply("session/new", "", "{\"sessionId\":\"s1\",\"configOptions\":[{\"category\":\"model\",\"id\":\"model-picker\",\"currentValue\":{\"value\":\"old\"}}]}")
            + &reply("session/set_config_option", "\"value\":{\"value\":\"custom-id\"}", "{}")
            + &prompt("s1")
            + &reply("session/set_config_option", "\"value\":{\"value\":\"another-id\"}", "{}")
            + &prompt("s1")
            + END;
        let stage = Stage::new("grok model unconfirmed", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.generate("one", &Dict::new(), "custom-id", "").unwrap();
        assert_eq!(session.last_requested_model(), "custom-id");
        assert_eq!(session.last_confirmed_model(), "");
        session.generate("two", &Dict::new(), "another-id", "").unwrap();
        assert_eq!(session.last_confirmed_model(), "");
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.launches().len(), 1);
        // 고르기 칸의 이름은 Grok이 알린 것을 쓴다.
        assert_eq!(stage.params("session/set_config_option").iter().map(|change| field(change, "configId")).collect::<Vec<_>>(), ["model-picker"; 2]);
        session.close();
    }

    // tests/test_grok_acp_session.py: test_legacy_model_contract_keeps_session_and_forwards_unlisted_id
    #[test]
    fn legacy_model_contract_keeps_session_and_forwards_unlisted_id() {
        let script = hello(CAN_LOAD)
            + &reply("session/new", "", "{\"sessionId\":\"s1\",\"models\":{\"currentModelId\":\"grok-4.7\",\"availableModels\":[]}}")
            + &reply("session/set_model", "\"modelId\":\"future-model\"", "{\"_meta\":{\"model\":{\"Ok\":\"future-model\"}}}")
            + &prompt("s1")
            + &prompt("s1")
            + "expect \"method\":\"session/set_model\" && \"modelId\":\"invalid-id\"\nsend {\"id\":{id},\"error\":{\"code\":-32602,\"message\":\"Invalid params\"}}\n"
            + &prompt("s1")
            + END;
        let stage = Stage::new("grok model legacy", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.generate("one", &Dict::new(), "future-model", "").unwrap();
        session.generate("two", &Dict::new(), "future-model", "").unwrap();
        assert_eq!(session.last_confirmed_model(), "future-model");
        assert_eq!(stage.params("session/set_model").iter().map(text).collect::<Vec<_>>(), ["{\"sessionId\":\"s1\",\"modelId\":\"future-model\"}"]);

        let failure = session.generate("bad", &Dict::new(), "invalid-id", "").unwrap_err();
        assert!(matches!(&failure, Failure::Rpc { message, .. } if message == "session/set_model failed (-32602): Invalid params"), "{failure:?}");
        assert_eq!(session.last_confirmed_model(), "");
        assert_eq!(session.session_id(), "s1");
        // 거절된 모델은 기억한 값을 바꾸지 않으므로, 앞서 쓰던 모델로는 다시 묻지 않고 돌아간다.
        session.generate("restored", &Dict::new(), "future-model", "").unwrap();
        assert_eq!(session.last_confirmed_model(), "future-model");
        assert_eq!(stage.count("session/set_model"), 2);
        assert_eq!(stage.launches().len(), 1);
        session.close();
    }

    #[test]
    fn model_change_that_grok_reports_differently_or_refuses_fails() {
        let script = hello(CAN_LOAD)
            + &reply("session/new", "", "{\"sessionId\":\"s1\",\"models\":{\"currentModelId\":\"grok-4.7\"}}")
            + &reply("session/set_model", "", "{\"_meta\":{\"model\":{\"Ok\":\"grok-other\"}}}")
            + &reply("session/set_model", "", "{\"_meta\":{\"model\":{\"Err\":\"quota\"}}}")
            + END;
        let stage = Stage::new("grok model mismatch", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        assert_eq!(message_of(session.generate("one", &Dict::new(), "wanted", "")), "Grok model mismatch: requested wanted, reported grok-other.");
        assert_eq!(message_of(session.generate("two", &Dict::new(), "wanted", "")), "Grok model change failed: quota");
        assert_eq!(stage.count("session/prompt"), 0);
        session.close();
    }

    // tests/test_grok_acp_session.py: test_unsupported_selection_does_not_send_prompt_or_replace_story
    #[test]
    fn unsupported_selection_does_not_send_prompt_or_replace_story() {
        let stage = Stage::new("grok model unsupported", &(hello(CAN_LOAD) + &new_session("s1") + &prompt("s1") + END));
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.start().unwrap();
        let failure = session.generate("one", &Dict::new(), "unlisted", "").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message.starts_with("Grok does not advertise in-session model selection.")), "{failure:?}");
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.count("session/prompt"), 0);
        session.generate("default", &Dict::new(), "", "").unwrap();
        assert_eq!(stage.launches().len(), 1);
        session.close();
    }

    // tests/test_grok_acp_session.py: test_legacy_conversation_is_copied_without_overwriting_shared_history
    #[test]
    fn legacy_conversation_is_copied_without_overwriting_shared_history() {
        let folder = TempFolder::new("grok legacy copy");
        let root = PathBuf::from(&folder.path);
        let old = root.join("story").join("grok-runtime-home").join("sessions").join("old-workspace").join("saved-id");
        std::fs::create_dir_all(old.join("nested")).unwrap();
        std::fs::write(old.join("chat_history.jsonl"), "old story").unwrap();
        std::fs::write(old.join("nested").join("part.txt"), "deep").unwrap();
        let options = GrokOptions {
            command: Some("fake".to_string()),
            source_grok_home: Some(root.clone()),
            transport_root: Some(root.join("connection")),
            ..GrokOptions::default()
        };
        let mut session = GrokSession::new(&root.join("story"), options).unwrap();
        assert!(session.workspace.ends_with("connection\\grok-workspace"));
        // 작업 폴더를 범위 밖에 두면 범위 폴더 안에는 작업 폴더를 만들지 않는다.
        assert!(!root.join("story").join("grok-workspace").exists());

        let story = root.join("story");
        session.migrate_saved_session(&story, "saved-id").unwrap();
        let copy = native_session_folder(&resolved(&root), &session.workspace_text, "saved-id");
        assert_eq!(std::fs::read_to_string(copy.join("chat_history.jsonl")).unwrap(), "old story");
        assert_eq!(std::fs::read_to_string(copy.join("nested").join("part.txt")).unwrap(), "deep");
        assert_eq!(std::fs::read_dir(root.join("sessions")).unwrap().count(), 1);

        std::fs::write(copy.join("chat_history.jsonl"), "newer story").unwrap();
        session.migrate_saved_session(&story, "saved-id").unwrap();
        assert_eq!(std::fs::read_to_string(copy.join("chat_history.jsonl")).unwrap(), "newer story");
        assert_eq!(std::fs::read_to_string(old.join("chat_history.jsonl")).unwrap(), "old story");

        // 옛 복사본이 둘이면 어느 것이 이어 갈 이야기인지 알 수 없다. 옛 것이 없으면 옮길 것이 없을 뿐이다.
        let twin = root.join("story").join("grok-runtime-home").join("sessions").join("other-workspace").join("twin-id");
        std::fs::create_dir_all(&twin).unwrap();
        std::fs::create_dir_all(old.parent().unwrap().join("twin-id")).unwrap();
        assert_eq!(message_of(session.migrate_saved_session(&story, "twin-id")), "Multiple legacy copies of the saved Grok session exist.");
        session.migrate_saved_session(&story, "never-saved").unwrap();
        for bad in ["", "..", "a/b", "a\\b"] {
            assert_eq!(message_of(session.migrate_saved_session(&story, bad)), "Invalid saved Grok session ID.", "{bad}");
        }
        session.close();
    }

    // tests/test_grok_acp_session.py: test_process_and_story_survive_multiple_turns_and_utility
    #[test]
    fn process_and_story_survive_multiple_turns_and_utility() {
        let script = hello(CAN_LOAD)
            + &new_session("s1")
            + &prompt("s1")
            + &new_session("s2")
            + &prompt("s2")
            + &prompt("s1")
            + &new_session("s3")
            + &prompt("s3")
            + "wait-eof\nnext-launch\n"
            + &hello(CAN_LOAD)
            + &load("s1", "{}")
            + END;
        let stage = Stage::new("grok story", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1", "s2", "s3"]);
        session.generate("one", &schema(), "", "").unwrap();
        assert_eq!(session.session_id(), "s1");
        session.generate_utility("diagnostic", "ping", &schema(), "", "").unwrap();
        session.generate("two", &schema(), "", "").unwrap();
        assert_eq!(stage.params("session/prompt").iter().map(|sent| field(sent, "sessionId")).collect::<Vec<_>>(), ["s1", "s2", "s1"]);

        // 다른 저장 범위로 바꿔도 Grok은 그대로다. 대화만 바뀐다.
        let other = stage.state().join("story-b");
        session.switch_scope(&other).unwrap();
        assert_eq!(session.session_id(), "s3");
        session.generate("elsewhere", &schema(), "", "").unwrap();
        session.switch_scope(&stage.state()).unwrap();
        assert_eq!(session.session_id(), "s1");
        // 이미 올려 둔 대화로 돌아올 때는 다시 올리지 않는다.
        assert_eq!(stage.count("session/load"), 0);
        assert_eq!(stage.launches().len(), 1);
        assert_eq!(SessionIds::new(&other.join("provider_sessions.json")).unwrap().read_id(PROVIDER), "s3");

        let records = stage.memory(&stage.state());
        assert_eq!(records.iter().map(|record| field(record, "type")).collect::<Vec<_>>(), ["turn", "utility-turn", "turn"]);
        assert_eq!(records.iter().map(|record| field(record, "providerSessionId")).collect::<Vec<_>>(), ["s1", "s2", "s1"]);
        assert!(records.iter().all(|record| is_text(record.get("provider"), "grok")));
        let utility = nested(&records[1], "payload").unwrap();
        assert_eq!((field(utility, "user"), field(utility, "channel"), text(nested(utility, "assistant").unwrap())), ("ping".to_string(), "diagnostic".to_string(), ANSWER.to_string()));
        assert!(matches!(utility.get("elapsedSeconds"), Some(Val::Float(_))));
        assert_eq!(field(nested(&records[0], "payload").unwrap(), "channel"), "");
        assert_eq!(stage.memory(&other).iter().map(|record| field(record, "providerSessionId")).collect::<Vec<_>>(), ["s3"]);
        session.close();

        // 다시 켜면 저장된 대화를 잇는다. 새 대화를 만들지 않는다.
        let mut restored = stage.session(GrokOptions::default());
        restored.start().unwrap();
        assert_eq!(restored.session_id(), "s1");
        assert_eq!(stage.count("session/load"), 1);
        assert_eq!(stage.count("session/new"), 3);
        assert_eq!(stage.launches().len(), 2);
        restored.close();
    }

    #[test]
    fn saved_story_is_not_replaced_when_grok_cannot_load_or_returns_no_id() {
        let stage = Stage::new("grok cannot load", &(hello("{}") + "wait-eof\nnext-launch\n" + &hello("{}") + &reply("session/new", "", "{}") + END));
        SessionIds::new(&stage.state().join("provider_sessions.json")).unwrap().write_id(PROVIDER, "saved").unwrap();
        let mut session = staged(&stage, GrokOptions::default(), &["saved"]);
        assert_eq!(message_of(session.start()), "Grok cannot restore the saved story session.");
        assert!(session.rpc.is_none());
        assert_eq!(session.session_id(), "saved");
        assert_eq!(stage.count("session/new") + stage.count("session/load"), 0);
        session.close();

        std::fs::remove_file(stage.state().join("provider_sessions.json")).unwrap();
        let mut fresh = stage.session(GrokOptions::default());
        assert_eq!(message_of(fresh.start()), "Grok returned no session ID.");
        assert_eq!(fresh.session_id(), "");
        fresh.close();
    }

    // tests/test_grok_acp_session.py: test_advertised_oauth_never_starts_automatic_authentication
    #[test]
    fn advertised_oauth_never_starts_automatic_authentication() {
        let greeting = "{\"authMethods\":[{\"id\":\"grok.com\"}],\"agentCapabilities\":{\"loadSession\":true}}";
        let stage = Stage::new("grok oauth", &(hello(greeting) + &new_session("s1") + END));
        let mut session = staged(&stage, GrokOptions { model: Some("grok-4.7".to_string()), ..GrokOptions::default() }, &["s1"]);
        session.start().unwrap();
        assert!(matches!(session.rpc_request("authenticate", Dict::new(), 1.0, None, false), Err(Failure::Os(_))));
        assert_eq!(stage.calls().iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(), ["initialize", "session/new"]);

        // 띄운 명령과 첫 인사, 새 대화의 모양.
        let launch = &stage.launches()[0];
        let expected_tail = format!(
            "\"--no-auto-update\", \"--disable-web-search\", \"agent\", \"--no-leader\", \"--agent-profile\", {}, \"--model\", \"grok-4.7\", \"stdio\"]",
            quote(&os_text(&session.profile_path))
        );
        assert!(launch.ends_with(&expected_tail), "{launch}");
        let greeting = &stage.params("initialize")[0];
        assert_eq!(
            text(greeting),
            format!(
                "{{\"protocolVersion\":1,\"clientCapabilities\":{{\"fs\":{{\"readTextFile\":false,\"writeTextFile\":false}},\"terminal\":false}},\
                 \"_meta\":{{\"clientType\":\"storyllm-master\",\"clientVersion\":\"1\",\"startupHints\":{{\"nonInteractive\":true,\"skipGitStatus\":true,\
                 \"skipProjectLayout\":true}},\"systemPromptOverride\":{}}}}}",
                quote(DEFAULT_SYSTEM_PROMPT)
            )
        );
        let opened = &stage.params("session/new")[0];
        assert_eq!(field(opened, "cwd"), session.workspace_text);
        assert_eq!(text(nested(nested(opened, "_meta").unwrap(), "agentProfile").unwrap()), text(&story_runtime_profile(DEFAULT_SYSTEM_PROMPT)));
        assert_eq!(SessionIds::new(&stage.state().join("provider_sessions.json")).unwrap().read_id(PROVIDER), "s1");
        session.close();
    }

    // tests/test_grok_runtime_profile.py: test_denied_pending_and_cancelled_cannot_touch_profile_or_start_process
    #[test]
    fn denied_pending_and_cancelled_cannot_touch_profile_or_start_process() {
        let stage = Stage::new("grok no consent", END);
        let state = os_text(&resolved(&stage.state()));
        for (decision, expected) in
            [(Decision::Pending, CONSENT_REQUIRED), (Decision::Denied, CONSENT_DENIED), (Decision::Cancelled, CONSENT_CANCELLED)]
        {
            let mut session = stage.session(GrokOptions { consent: Some(Consent::new(decision, &state)), ..GrokOptions::default() });
            assert_eq!(reason_of(session.start()), expected);
            assert_eq!(reason_of(session.generate("one", &Dict::new(), "", "")), expected);
            assert_eq!(reason_of(session.switch_scope(&stage.state().join("other"))), expected);
            assert!(!session.profile_path.exists());
            assert!(!session.private_user_home.exists());
            session.close();
        }
        // 동의를 주지 않고 만든 세션은 아직 답하지 않은 것이다.
        let options = GrokOptions { command: Some(stage.command.clone()), source_grok_home: Some(stage.home()), ..GrokOptions::default() };
        let mut unanswered = GrokSession::new(&stage.state(), options).unwrap();
        assert_eq!(reason_of(unanswered.start()), CONSENT_REQUIRED);
        // 다른 폴더에 대한 허락은 이 상태 폴더에 통하지 않는다.
        let elsewhere = Consent::new(Decision::Approved, &stage.folder.file("another-game"));
        let mut mismatched = stage.session(GrokOptions { consent: Some(elsewhere), ..GrokOptions::default() });
        assert_eq!(reason_of(mismatched.start()), grok_profile::CONSENT_SCOPE_MISMATCH);
        assert!(stage.inspections().is_empty());
        assert!(stage.launches().is_empty());
        assert!(!stage.home().join("sessions").exists());
    }

    // tests/test_grok_runtime_profile.py: test_workspace_files_rejected_before_native_launch
    #[test]
    fn workspace_files_rejected_before_native_launch() {
        let stage = Stage::new("grok workspace", END);
        let mut session = stage.session(GrokOptions::default());
        std::fs::write(session.workspace.join("private-source.cs"), "private").unwrap();
        let failure = session.start().unwrap_err();
        assert!(matches!(&failure, Failure::Value(message) if message == "Grok 작업 폴더에는 전용 실행 설정 외의 파일을 넣을 수 없습니다."), "{failure:?}");
        std::fs::remove_file(session.workspace.join("private-source.cs")).unwrap();

        // 로그인이 들어 있는 Grok 홈이 없으면 만들지 않고 멈춘다.
        std::fs::remove_dir(stage.home()).unwrap();
        let failure = session.start().unwrap_err();
        assert!(matches!(&failure, Failure::Value(message) if message == "기존 Grok 인증 폴더와 게임 전용 작업 폴더가 필요합니다."), "{failure:?}");
        assert!(!stage.home().exists());
        assert!(stage.inspections().is_empty());
        assert!(stage.launches().is_empty());
        session.close();
    }

    #[test]
    fn changed_profile_file_is_not_launched() {
        let stage = Stage::new("grok profile changed", &(hello(CAN_LOAD) + &new_session("s1") + "wait-eof\nnext-launch\n" + &hello(CAN_LOAD) + &load("s1", "{}") + END));
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        session.start().unwrap();
        // 파일은 Python이 쓰던 모양 그대로다(줄 끝 `\r\n`). 묶인 검증값은 `\n`으로 적은 글의 SHA-256이다.
        let expected = grok_profile::profile_text(&story_runtime_profile(DEFAULT_SYSTEM_PROMPT));
        assert_eq!(std::fs::read_to_string(&session.profile_path).unwrap(), expected.replace('\n', "\r\n"));
        assert_eq!(session.consent.runtime_profile_digest(), grok_profile::sha256_hex(&expected).unwrap());
        assert_eq!(session.runtime_inventory().map(|inventory| inventory.discovered_skills), Some(1));
        assert!(session.private_user_home.is_dir());
        let inspection = &stage.inspections()[0];
        assert!(inspection.ends_with(&format!("\"--no-auto-update\", \"--cwd\", {}, \"inspect\", \"--json\"]", quote(&session.workspace_text))), "{inspection}");
        session.close();

        // 같은 파일이 그대로 있으면 다시 켤 수 있다.
        let mut again = stage.session(GrokOptions::default());
        again.start().unwrap();
        again.close();
        assert_eq!(stage.launches().len(), 2);

        // 누가 설정 파일을 고쳐 두었으면 점검도 돌리지 않는다.
        let tampered = std::fs::read_to_string(&again.profile_path).unwrap().replace("discoverSkills: false", "discoverSkills: true");
        std::fs::write(&again.profile_path, tampered).unwrap();
        let mut refused = stage.session(GrokOptions::default());
        let failure = refused.start().unwrap_err();
        assert!(matches!(&failure, Failure::Value(message) if message == "Grok 전용 에이전트 설정이 변경됐습니다. 새 연결 전에 확인하세요."), "{failure:?}");
        assert_eq!(refused.consent.runtime_profile_digest(), "");
        assert_eq!(stage.inspections().len(), 2);
        assert_eq!(stage.launches().len(), 2);
    }

    #[test]
    fn failed_inspection_does_not_launch() {
        let hooked = inventory_text().replace("\"hooks\":[]", "\"hooks\":[{\"name\":\"on-start\"}]");
        let cases = [
            ("exit 3\n".to_string(), "Grok 전용 실행 설정 점검에 실패했습니다. 진단 원문은 내보내지 않았습니다."),
            ("send not json\n".to_string(), "Grok 점검 결과를 해석하지 못했습니다."),
            (format!("send {hooked}\n"), "Grok 실행 제한 실패: hooks=1"),
            (format!("send {}\nexit 1\n", inventory_text()), "Grok 전용 실행 설정 점검에 실패했습니다. 진단 원문은 내보내지 않았습니다."),
        ];
        for (number, (inspect, expected)) in cases.iter().enumerate() {
            let stage = Stage::with_inspect(&format!("grok inspect {number}"), END, inspect);
            let mut session = stage.session(GrokOptions::default());
            let failure = session.start().unwrap_err();
            assert!(matches!(&failure, Failure::Runtime(message) if message == expected), "{failure:?}");
            assert_eq!(session.consent.runtime_profile_digest(), "");
            assert!(stage.launches().is_empty());
            session.close();
        }
    }

    // tests/test_grok_runtime_profile.py: test_prompt_response_cannot_be_returned_without_sampled_tool_evidence (persist_tools=False)
    #[test]
    fn prompt_response_is_dropped_without_sampled_tool_evidence() {
        let stage = Stage::new("grok no tool evidence", &(hello(CAN_LOAD) + &new_session("s1") + &prompt("s1") + "expect \"method\":\"session/cancel\"\n" + END));
        let mut session = stage.session(GrokOptions::default());
        stage.native(&session, "s1", None);
        let failure = session.generate("one", &Dict::new(), "", "").unwrap_err();
        assert!(matches!(&failure, Failure::Runtime(message) if message == "Grok의 실제 대화 실행 설정을 확인하지 못했습니다. 요청을 중단했습니다."), "{failure:?}");
        stage.wait_for("session/cancel", 1);
        assert_eq!(stage.count("session/prompt"), 1);
        assert!(session.rpc.is_none());
        assert!(stage.memory(&stage.state()).is_empty());
        session.close();
    }

    // tests/test_grok_runtime_profile.py: test_prompt_response_cannot_be_returned_without_sampled_tool_evidence (persist_tools=True)
    #[test]
    fn prompt_response_is_returned_with_sampled_tool_evidence() {
        let stage = Stage::new("grok tool evidence", END);
        let mut session = stage.session(GrokOptions::default());
        stage.native(&session, "s1", None);
        // 진짜 Grok처럼, 모델을 부를 때에야 보낸 도구 정의를 적는다.
        let tool_file = stage.native_folder(&session, "s1").join("tool_definitions.json");
        stage.rewrite(
            &(hello(CAN_LOAD)
                + &new_session("s1")
                + "expect \"method\":\"session/prompt\"\n"
                + &format!("write {} => []\n", tool_file.display())
                + &chunk("other", "{\"answer\":\"다른 대화\"}")
                + &chunk("s1", "{\"answer\":")
                + &chunk("s1", "\"ok\"}")
                + "send {\"id\":{id},\"result\":{\"stopReason\":\"end_turn\"}}\n"
                + END),
        );
        session.start().unwrap();
        assert_eq!(session.native_evidence("s1"), Some(&NativeEvidence { tool_definition_count: None, sampled_tool_definitions_verified: false }));
        assert_eq!(text(&session.generate("one", &Dict::new(), "", "").unwrap()), ANSWER);
        assert_eq!(session.native_evidence("s1"), Some(&NativeEvidence { tool_definition_count: Some(0), sampled_tool_definitions_verified: true }));
        session.close();
    }

    #[test]
    fn response_that_grok_did_not_finish_or_ran_with_tools_is_dropped() {
        let script = hello(CAN_LOAD)
            + &new_session("s1")
            + "expect \"method\":\"session/prompt\"\nsend {\"id\":{id},\"result\":{\"stopReason\":\"max_tokens\"}}\nwait-eof\nnext-launch\n"
            + &hello(CAN_LOAD)
            + &load("s1", "{}")
            + END;
        let stage = Stage::new("grok unfinished", &script);
        let mut session = staged(&stage, GrokOptions::default(), &["s1"]);
        assert_eq!(message_of(session.generate("one", &Dict::new(), "", "")), "Grok did not complete its response: max_tokens");
        assert!(session.rpc.is_none());

        // 대화 폴더에 도구 정의가 보이면 프롬프트를 보내지 않는다.
        stage.native(&session, "s1", Some("[{\"name\":\"read_file\"}]"));
        assert_eq!(message_of(session.generate("two", &Dict::new(), "", "")), "Grok의 실제 도구·지시 제한이 적용되지 않았습니다. 모델 요청을 차단했습니다.");
        assert_eq!(stage.count("session/prompt"), 1);
        assert!(stage.memory(&stage.state()).is_empty());
        session.close();
    }

    #[test]
    fn consent_withdrawn_during_a_turn_blocks_the_answer_but_keeps_grok() {
        let script = hello(CAN_LOAD) + &new_session("s1") + "expect \"method\":\"session/prompt\"\nexpect \"method\":\"session/cancel\"\n" + &prompt("s1") + END;
        let stage = Stage::new("grok consent withdrawn", &script);
        let state = os_text(&resolved(&stage.state()));
        let decision = Rc::new(Cell::new(Decision::Approved));
        let (read, scope) = (decision.clone(), state.clone());
        let options = GrokOptions {
            consent: Some(Consent::new(Decision::Pending, "")),
            consent_source: Some(Box::new(move || (read.get(), scope.clone()))),
            ..GrokOptions::default()
        };
        let mut session = staged(&stage, options, &["s1"]);
        session.start().unwrap();

        // 답을 기다리는 동안 사용자가 동의를 거둔다.
        let (withdraw, mut checks) = (decision.clone(), 0);
        session.request_wait_check = Some(Box::new(move || {
            checks += 1;
            if checks == 2 {
                withdraw.set(Decision::Cancelled);
            }
            Ok(())
        }));
        assert_eq!(reason_of(session.generate("one", &Dict::new(), "", "")), CONSENT_CANCELLED);
        stage.wait_for("session/cancel", 1);
        // 새 요청만 막는다. Grok과 저장된 대화는 그대로다.
        assert!(session.rpc.as_mut().is_some_and(RpcClient::is_running));
        assert_eq!(reason_of(session.generate("blocked", &Dict::new(), "", "")), CONSENT_CANCELLED);
        assert_eq!(stage.count("session/prompt"), 1);

        // 다시 허락하면 같은 Grok, 같은 대화로 이어 간다.
        decision.set(Decision::Approved);
        session.request_wait_check = None;
        assert_eq!(text(&session.generate("again", &Dict::new(), "", "").unwrap()), ANSWER);
        assert_eq!(session.session_id(), "s1");
        assert_eq!(stage.launches().len(), 1);
        assert_eq!(stage.inspections().len(), 1);
        session.close();
    }

    #[test]
    fn approval_for_another_scope_is_checked_again_before_grok_is_used() {
        let script = hello(CAN_LOAD) + &new_session("s1") + &prompt("s1") + "wait-eof\nnext-launch\n" + &hello(CAN_LOAD) + &load("s1", "{}") + &prompt("s1") + END;
        let stage = Stage::new("grok consent rescoped", &script);
        let scope = Rc::new(Cell::new(0));
        let scopes = [os_text(&resolved(&stage.state())), os_text(&resolved(Path::new(&stage.folder.path))), stage.folder.file("another-game")];
        let (read, texts) = (scope.clone(), scopes.clone());
        let options = GrokOptions {
            consent: Some(Consent::new(Decision::Pending, "")),
            consent_source: Some(Box::new(move || (Decision::Approved, texts[read.get()].clone()))),
            ..GrokOptions::default()
        };
        let mut session = staged(&stage, options, &["s1"]);
        session.generate("one", &Dict::new(), "", "").unwrap();

        // 허락한 범위가 바뀌면(여기서는 더 넓은 폴더) 앞서 묶은 확인을 버리고 점검부터 다시 한다.
        scope.set(1);
        session.generate("two", &Dict::new(), "", "").unwrap();
        assert_eq!(stage.inspections().len(), 2);
        assert_eq!(stage.launches().len(), 2);
        assert_eq!(session.session_id(), "s1");

        // 이 상태 폴더를 품지 않는 범위로 바뀌면 보내지 않는다.
        scope.set(2);
        assert_eq!(reason_of(session.generate("three", &Dict::new(), "", "")), grok_profile::CONSENT_SCOPE_MISMATCH);
        assert_eq!(stage.count("session/prompt"), 2);
        session.close();
    }
}
