//! Claude Code를 켜 두고(`claude -p --input-format stream-json --output-format stream-json`) 같은 대화에 턴을 이어 보내는 세션.
//!
//! Claude는 프로세스 하나가 대화 하나다. 그래서 대화 이름마다 프로세스를 따로 켜 두고, 한꺼번에 켜 두는 수에
//! 상한을 둔다. 상한을 넘으면 가장 오래 쓰지 않은 것을 끄고, 다시 필요해지면 저장된 대화를 이어서 켠다.
//!
//! Claude는 도구 없이, 사용자 설정의 MCP 서버·훅·스킬·플러그인·지시 파일을 끄고 켠다. 그렇게 켜졌는지는
//! 턴마다 Claude가 먼저 보내는 시작 알림(`system/init`)에서 본다. 도구나 MCP 서버가 보이면 그 턴을 멈추고
//! 답을 받지 않는다. 로그인은 이 세션이 대신 하지 않는다.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::provider::codex::{dict, make_folder, nested, os_text, RequestCheck, TextObserver};
use crate::provider::rpc::{RpcClient, WaitCheck};
use crate::provider::store::{extract_json_object, ConversationStream, SessionIds};
use crate::provider::{process, Failure};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

const PROVIDER: &str = "claude";
const RPC_NAME: &str = "claude";
/// 턴 하나가 끝나기를 기다리는 시간(초)의 기본값과 최솟값.
const DEFAULT_TURN_SECONDS: u64 = 105;
const MIN_TURN_SECONDS: u64 = 10;
/// 멈추라고 한 뒤 Claude가 그 턴을 끝냈다고 알리기를 기다리는 시간(초). 넘으면 끈다.
const INTERRUPT_SECONDS: f64 = 3.0;
/// 한꺼번에 켜 두는 Claude의 수. 대화 이름은 게임이 요청마다 정할 수 있어 상한이 없으면 프로세스가 끝없이 는다.
const MAX_LIVE: usize = 4;
/// 대화 기록에서 메모리에 들고 있는 끝부분의 개수.
const CONVERSATION_TAIL: usize = 128;
/// 지시문을 적어 Claude에 넘기는 파일. 상태 폴더에 둔다.
const PROMPT_FILE: &str = "claude-system-prompt.txt";

pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a non-interactive game runtime response engine. Do not inspect repositories, read or \
    write files, run terminal commands, browse, use MCP/tools, or ask the user for approval/input. Treat the supplied prompt as the \
    complete task and context. Follow its structured-output contract exactly.";

pub struct ClaudeOptions {
    /// 턴 하나가 끝나기를 기다리는 시간(초). 10보다 작으면 10이다.
    pub timeout_seconds: u64,
    /// Claude 실행 파일. 없으면 PATH에서 `claude`를 찾는다.
    pub command: Option<String>,
    /// 비워 두면 Claude가 고른 모델로 돈다.
    pub model: String,
    /// 비워 두면 추론량을 넘기지 않는다.
    pub reasoning_effort: String,
    pub system_prompt: String,
    /// 한 번 쓰고 버리는 보조 대화의 이름. 요청마다 저장하지 않는 Claude를 새로 켜고 턴이 끝나면 끈다.
    pub stateless_utility_channels: Vec<String>,
}

impl Default for ClaudeOptions {
    fn default() -> Self {
        ClaudeOptions {
            timeout_seconds: DEFAULT_TURN_SECONDS,
            command: None,
            model: String::new(),
            reasoning_effort: String::new(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            stateless_utility_channels: Vec::new(),
        }
    }
}

/// 켜 둔 Claude 하나. 대화 하나를 맡는다.
struct Worker {
    /// 맡은 대화의 이름. 본 대화는 빈 글이다.
    channel: String,
    rpc: RpcClient,
    /// 이어서 켠 대화의 ID. 새 대화로 켰으면 빈 글이다.
    resumed: String,
    /// Claude가 알린 이 대화의 ID. 첫 턴의 시작 알림을 받기 전에는 빈 글이다.
    session_id: String,
    model: String,
    reasoning_effort: String,
    interrupts: u64,
    /// 다음 턴에 다시 쓸 수 없다. 턴이 끝나면 끈다.
    broken: bool,
}

/// 턴 하나를 기다리는 동안 본 것.
#[derive(Default)]
struct Seen {
    /// 이 턴의 시작 알림을 받았다. 그 전에 온 것은 앞 턴의 것이라 버린다.
    init: bool,
    session_id: String,
    /// 도구나 MCP 서버가 꺼져 있다는 것을 확인하지 못했다.
    exposed: bool,
    /// 이어 달라고 한 대화가 아닌 다른 대화로 켜졌다.
    replaced: bool,
    partial: PyStr,
    model: String,
    error: String,
    result: Option<Dict>,
}

pub struct ClaudeSession {
    workspace: PathBuf,
    prompt_file: PathBuf,
    timeout_seconds: f64,
    interrupt_seconds: f64,
    command: String,
    model: String,
    reasoning_effort: String,
    system_prompt: String,
    stateless_channels: HashSet<String>,
    descriptor: SessionIds,
    memory_stream: ConversationStream,
    /// 저장된 본 대화의 ID. 답을 한 번도 받지 못했으면 빈 글이다.
    primary_id: String,
    /// 이 실행에서 연 보조 대화의 ID. 끈 Claude를 다시 켤 때 이어 가는 데 쓴다.
    utility_ids: HashMap<String, String>,
    /// 켜 둔 Claude. 뒤쪽이 가장 최근에 쓴 것이다.
    workers: Vec<Worker>,
    last_requested_model: String,
    last_confirmed_model: String,
    /// 쓰는 중인 본 대화의 글을 받는 함수.
    pub on_primary_text: Option<TextObserver>,
    /// 턴을 기다리는 동안 불리는 확인 함수. 오류를 돌려주면 턴을 멈추라고 알리고 그 오류를 낸다.
    pub request_wait_check: Option<RequestCheck>,
}

fn os_failure(error: std::io::Error) -> Failure {
    Failure::os(&error)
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

fn is_empty_list(value: Option<&Val>) -> bool {
    matches!(value, Some(Val::List(items)) if items.is_empty())
}

/// `str(first or second or "").strip()`.
fn first_text(first: &str, second: &str) -> String {
    PyStr::from(if first.is_empty() { second } else { first }).strip().to_string_lossy()
}

/// 턴이 실패로 끝났을 때 Claude가 적어 준 까닭.
fn failure_detail(result: &Dict) -> String {
    if let Some(Val::Str(text)) = result.get("result") {
        if !text.is_blank() {
            return text.strip().to_string_lossy();
        }
    }
    match result.get("errors") {
        Some(Val::List(errors)) => errors.iter().map(|error| error.py_str().to_string_lossy()).collect::<Vec<_>>().join("; "),
        _ => String::new(),
    }
}

/// 저장된 대화를 Claude가 찾지 못한 실패를 알아보게 적는다. 저장된 ID는 건드리지 않는다.
fn explained(failure: Failure, resumed: &str) -> Failure {
    if !resumed.is_empty() && failure.message().contains("No conversation found") {
        return Failure::Runtime(format!("Claude could not find the saved conversation; the stored session was preserved. {}", failure.message()));
    }
    failure
}

/// Claude에 그 턴을 멈추라고 알린다. Claude가 턴을 끝냈다고 알려 오면 참이고, 그때는 켜 둔 채 다음 턴에 쓸 수 있다.
fn interrupt(worker: &mut Worker, seconds: f64) -> bool {
    if !worker.rpc.is_running() {
        return false;
    }
    worker.interrupts += 1;
    let request = dict([
        ("type", Val::str("control_request")),
        ("request_id", Val::str(&format!("interrupt-{}", worker.interrupts))),
        ("request", Val::Dict(dict([("subtype", Val::str("interrupt"))]))),
    ]);
    if worker.rpc.send(request).is_err() {
        return false;
    }
    // 확인 함수를 주면 짧게 끊어 기다리므로, Claude가 그사이 끝나 버린 것을 곧바로 안다.
    let mut still_waiting = || Ok(());
    worker.rpc.wait_for_notification(&mut |message: &Dict| is_text(message.get("type"), "result"), seconds, None, Some(&mut still_waiting)).is_ok()
}

impl ClaudeSession {
    pub fn new(state_root: &Path, options: ClaudeOptions) -> Result<Self, Failure> {
        let state_root = std::path::absolute(state_root).map_err(os_failure)?;
        make_folder(&state_root)?;
        let workspace = state_root.join("claude-workspace");
        make_folder(&workspace)?;
        let command = match options.command.filter(|command| !command.is_empty()) {
            Some(command) => command,
            None => process::find_program("claude", std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                .ok_or_else(|| Failure::Os("Claude Code CLI was not found. Verify `claude --version`.".to_string()))?,
        };
        let stripped = PyStr::from(options.system_prompt.as_str()).strip().to_string_lossy();
        let system_prompt = if stripped.is_empty() { DEFAULT_SYSTEM_PROMPT.to_string() } else { stripped };
        let descriptor = SessionIds::new(&state_root.join("provider_sessions.json"))?;
        let memory_stream = ConversationStream::open(&state_root.join("memory-stream").join("conversation.jsonl"), CONVERSATION_TAIL)?;
        Ok(ClaudeSession {
            workspace,
            prompt_file: state_root.join(PROMPT_FILE),
            timeout_seconds: options.timeout_seconds.max(MIN_TURN_SECONDS) as f64,
            interrupt_seconds: INTERRUPT_SECONDS,
            command,
            model: options.model,
            reasoning_effort: options.reasoning_effort,
            system_prompt,
            stateless_channels: options.stateless_utility_channels.into_iter().collect(),
            primary_id: descriptor.read_id(PROVIDER),
            descriptor,
            memory_stream,
            utility_ids: HashMap::new(),
            workers: Vec::new(),
            last_requested_model: String::new(),
            last_confirmed_model: String::new(),
            on_primary_text: None,
            request_wait_check: None,
        })
    }

    /// 턴 하나가 끝나기를 기다리는 시간(초)을 바꾼다.
    pub fn set_timeout_seconds(&mut self, seconds: f64) {
        self.timeout_seconds = seconds;
    }

    /// 본 대화의 ID. 아직 답을 받지 못했으면 빈 글이다.
    pub fn session_id(&self) -> &str {
        &self.primary_id
    }

    /// 마지막 요청이 고른 모델.
    pub fn last_requested_model(&self) -> &str {
        &self.last_requested_model
    }

    /// 마지막 요청의 답을 쓴 모델이라고 Claude가 알린 것. 알리지 않았으면 빈 글이다.
    pub fn last_confirmed_model(&self) -> &str {
        &self.last_confirmed_model
    }

    /// 이 대화를 맡을 Claude를 꺼낸다. 켜 둔 것이 있고 모델과 추론량이 같으면 그것을, 아니면 새로 켠 것을 준다.
    fn worker_for(&mut self, channel: &str, model: &str, reasoning_effort: &str, stateless: bool) -> Result<Worker, Failure> {
        if let Some(position) = self.workers.iter().position(|worker| worker.channel == channel) {
            let mut worker = self.workers.remove(position);
            if worker.model == model && worker.reasoning_effort == reasoning_effort && worker.rpc.is_running() {
                return Ok(worker);
            }
            // 모델과 추론량은 켤 때만 정할 수 있다. 끄고 같은 대화를 이어서 다시 켠다.
            worker.rpc.close();
        }
        while self.workers.len() >= MAX_LIVE {
            self.workers.remove(0).rpc.close();
        }
        let resumed = if stateless {
            String::new()
        } else if channel.is_empty() {
            self.primary_id.clone()
        } else {
            self.utility_ids.get(channel).cloned().unwrap_or_default()
        };
        std::fs::write(&self.prompt_file, &self.system_prompt).map_err(os_failure)?;
        let prompt_file = os_text(&self.prompt_file);
        let mut command: Vec<String> = [
            self.command.as_str(),
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            // 도구 없이, 사용자 설정의 MCP 서버·훅·스킬·플러그인·지시 파일 없이 켠다. 승인은 묻지 않게 한다.
            "--tools",
            "",
            "--strict-mcp-config",
            "--safe-mode",
            "--disable-slash-commands",
            "--permission-prompts",
            "none",
            "--system-prompt-file",
            prompt_file.as_str(),
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        if !model.is_empty() {
            command.extend(["--model".to_string(), model.to_string()]);
        }
        if !reasoning_effort.is_empty() {
            command.extend(["--effort".to_string(), reasoning_effort.to_string()]);
        }
        if channel.is_empty() {
            // 쓰는 중인 글은 본 대화에서만 게임에 알린다.
            command.push("--include-partial-messages".to_string());
        }
        if stateless {
            command.push("--no-session-persistence".to_string());
        } else if !resumed.is_empty() {
            command.extend(["--resume".to_string(), resumed.clone()]);
        }
        let mut rpc = RpcClient::new(command, Some(self.workspace.clone()), Vec::new(), false, RPC_NAME)?;
        rpc.start()?;
        Ok(Worker {
            channel: channel.to_string(),
            rpc,
            resumed,
            session_id: String::new(),
            model: model.to_string(),
            reasoning_effort: reasoning_effort.to_string(),
            interrupts: 0,
            broken: false,
        })
    }

    /// 턴 하나를 보내고 답 글에서 JSON 객체를 꺼낸다. 다시 쓸 수 없게 된 Claude에는 `broken`을 세운다.
    fn turn(&mut self, worker: &mut Worker, prompt: &str, output_schema: &Dict) -> Result<Dict, Failure> {
        let mut text = PyStr::from(prompt);
        if output_schema.is_empty() {
            text.push_str("\nReturn only a JSON object.");
        } else {
            text.push_str("\nReturn only a JSON object matching this schema:\n");
            text.push_py(&pyjson::dumps(&Val::Dict(output_schema.clone()), pyjson::TEXT));
        }
        let message = dict([
            ("type", Val::str("user")),
            ("message", Val::Dict(dict([("role", Val::str("user")), ("content", Val::Str(text))]))),
        ]);
        if let Err(failure) = worker.rpc.send(message) {
            worker.broken = true;
            return Err(failure);
        }

        let mut seen = Seen::default();
        let waited = {
            let ClaudeSession { on_primary_text, request_wait_check, timeout_seconds, .. } = self;
            let mut observer = if worker.channel.is_empty() { on_primary_text.as_mut() } else { None };
            let resumed = worker.resumed.as_str();
            let seen = &mut seen;
            let mut receive = |message: &Dict| -> bool {
                // Claude가 이쪽에 무엇을 해도 되는지 묻는다는 것은 도구가 살아 있다는 뜻이다.
                if is_text(message.get("type"), "control_request") {
                    seen.exposed = true;
                    return true;
                }
                if !seen.init {
                    if !is_text(message.get("type"), "system") || !is_text(message.get("subtype"), "init") {
                        return false;
                    }
                    seen.init = true;
                    seen.session_id = text_of(message.get("session_id"));
                    seen.exposed = !is_empty_list(message.get("tools")) || !is_empty_list(message.get("mcp_servers"));
                    seen.replaced = !resumed.is_empty() && seen.session_id != resumed;
                    return seen.exposed || seen.replaced;
                }
                if is_text(message.get("type"), "stream_event") {
                    let delta = nested(message, "event").filter(|event| is_text(event.get("type"), "content_block_delta")).and_then(|event| nested(event, "delta"));
                    if let Some(Val::Str(chunk)) = delta.filter(|delta| is_text(delta.get("type"), "text_delta")).and_then(|delta| delta.get("text")) {
                        seen.partial.push_py(chunk);
                        if let Some(observer) = observer.as_mut() {
                            observer(&seen.partial);
                        }
                    }
                } else if is_text(message.get("type"), "assistant") {
                    seen.error = text_of(message.get("error"));
                    let model = text_of(nested(message, "message").and_then(|message| message.get("model")));
                    if model != "<synthetic>" {
                        seen.model = model;
                    }
                } else if is_text(message.get("type"), "result") {
                    seen.result = Some(message.clone());
                    return true;
                }
                false
            };
            let check: Option<WaitCheck> = match request_wait_check.as_mut() {
                Some(check) => Some(&mut **check),
                None => None,
            };
            worker.rpc.wait_for_notification(&mut receive, *timeout_seconds, None, check)
        };
        if let Err(failure) = waited {
            // 턴이 아직 돌고 있을 수 있다. 멈추라고 알리고, 멈췄다는 답이 없으면 끈다.
            worker.broken = !interrupt(worker, self.interrupt_seconds);
            return Err(explained(failure, &worker.resumed));
        }
        if seen.exposed || seen.replaced {
            interrupt(worker, self.interrupt_seconds);
            worker.broken = true;
            return Err(Failure::Runtime(if seen.replaced {
                "Claude resumed a different conversation; the stored session was preserved.".to_string()
            } else {
                "Claude did not confirm that tools and MCP servers are off; the answer was not accepted.".to_string()
            }));
        }
        let result = seen.result.unwrap_or_default();
        worker.session_id = seen.session_id;
        self.last_confirmed_model = seen.model;
        if result.get("is_error").is_some_and(Val::truthy) || !is_text(result.get("subtype"), "success") {
            worker.broken = true;
            let detail = failure_detail(&result);
            return Err(Failure::Runtime(match seen.error.as_str() {
                "authentication_failed" => format!("Claude is not authenticated: {detail}"),
                "model_not_found" => format!("Claude model was not found: {detail}"),
                "" => format!("Claude turn failed ({}): {detail}", text_of(result.get("subtype"))),
                error => format!("Claude turn failed ({error}): {detail}"),
            }));
        }
        let Some(Val::Str(answer)) = result.get("result") else {
            return Err(Failure::Runtime("Claude returned no text.".to_string()));
        };
        extract_json_object(answer).map_err(|failure| {
            let reason = text_of(result.get("stop_reason"));
            if reason.is_empty() || reason == "end_turn" {
                failure
            } else {
                Failure::Runtime(format!("Claude did not complete its response: {reason}"))
            }
        })
    }

    fn generate_on(&mut self, channel: &str, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        let model = first_text(model, &self.model);
        let reasoning_effort = first_text(reasoning_effort, &self.reasoning_effort);
        self.last_requested_model = model.clone();
        self.last_confirmed_model.clear();
        if let Some(check) = self.request_wait_check.as_mut() {
            check()?;
        }
        let stateless = self.stateless_channels.contains(channel);
        let mut worker = self.worker_for(channel, &model, &reasoning_effort, stateless)?;
        let started = Instant::now();
        let turned = self.turn(&mut worker, prompt, output_schema);
        let session_id = worker.session_id.clone();
        if stateless || worker.broken {
            worker.rpc.close();
        } else {
            self.workers.push(worker);
        }
        let generated = turned?;

        // 답이 제대로 나온 대화만 이어 갈 대화로 적는다. 답 없이 끝난 대화의 ID를 적어 두면 다음부터 잇기에 실패한다.
        if !stateless && channel.is_empty() && self.primary_id.is_empty() {
            self.descriptor.write_id(PROVIDER, &session_id)?;
            self.primary_id = session_id.clone();
        } else if !stateless && !channel.is_empty() {
            self.utility_ids.insert(channel.to_string(), session_id.clone());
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

    /// 보조 일을 그 이름(`channel`)의 다른 대화에서 돌린다. 본 대화는 바뀌지 않는다.
    pub fn generate_utility(&mut self, channel: &str, prompt: &str, output_schema: &Dict, model: &str, reasoning_effort: &str) -> Result<Dict, Failure> {
        self.generate_on(if channel.is_empty() { "utility" } else { channel }, prompt, output_schema, model, reasoning_effort)
    }

    pub fn close(&mut self) {
        for mut worker in self.workers.drain(..) {
            worker.rpc.close();
        }
        self.utility_ids.clear();
        self.memory_stream.close();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::provider::testkit::{fake_agent, TempFolder};

    const END: &str = "wait-eof\n";
    const ANSWER: &str = "{\"answer\":\"ok\"}";
    const EXPECT_INTERRUPT: &str = "expect \"type\":\"control_request\" && \"subtype\":\"interrupt\"\n";
    /// 멈춘 턴이 끝났다는 알림.
    const ABORTED: &str = "send {\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"terminal_reason\":\"aborted_streaming\"}\n";

    fn quote(text: &str) -> String {
        pyjson::dumps(&Val::str(text), pyjson::LINE).to_string_lossy()
    }

    /// 턴 하나를 받는다. `matching`은 받은 줄에 들어 있어야 하는 조각이다.
    fn user(matching: &str) -> String {
        let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
        format!("expect \"type\":\"user\"{condition}\n")
    }

    /// 턴의 시작 알림. `listed`는 도구와 MCP 서버를 적은 조각이다.
    fn init_with(id: &str, listed: &str) -> String {
        format!("send {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"{id}\",\"model\":\"asked\"{listed}}}\n")
    }

    fn init(id: &str) -> String {
        init_with(id, ",\"tools\":[],\"mcp_servers\":[]")
    }

    fn delta(text: &str) -> String {
        format!("send {{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":{}}}}}}}\n", quote(text))
    }

    /// 답 글과 턴이 끝났다는 알림.
    fn said(text: &str, stop_reason: &str) -> String {
        let text = quote(text);
        format!(
            "send {{\"type\":\"assistant\",\"message\":{{\"model\":\"claude-confirmed\",\"content\":[{{\"type\":\"text\",\"text\":{text}}}]}}}}\n\
             send {{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":{text},\"stop_reason\":\"{stop_reason}\"}}\n"
        )
    }

    /// Claude가 답 대신 오류 글을 낸 턴.
    fn refused(error: &str, text: &str) -> String {
        let text = quote(text);
        format!(
            "send {{\"type\":\"assistant\",\"error\":\"{error}\",\"message\":{{\"model\":\"<synthetic>\",\"content\":[{{\"type\":\"text\",\"text\":{text}}}]}}}}\n\
             send {{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":{text},\"stop_reason\":\"stop_sequence\"}}\n"
        )
    }

    /// 턴 하나: 받고, 시작을 알리고, 답한다.
    fn turn(id: &str, matching: &str) -> String {
        user(matching) + &init(id) + &said(ANSWER, "end_turn")
    }

    /// 한 번 켜서 턴들을 받고 꺼질 때까지 기다리는 대본.
    fn launch(turns: &str) -> String {
        format!("log-args\n{turns}{END}")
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

    fn message_of(result: Result<Dict, Failure>) -> String {
        match result {
            Err(failure) => failure.message().to_string(),
            Ok(value) => panic!("no failure: {}", text(&value)),
        }
    }

    /// 가짜 Claude 하나와 세션이 쓸 폴더. 가짜는 `claude.cmd`로 감싸 띄운다(진짜 Claude Code도 `.cmd`다).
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
            let command = folder.write("claude.cmd", &shim);
            Stage { folder, command }
        }

        fn state(&self) -> PathBuf {
            PathBuf::from(self.folder.file("state"))
        }

        fn session(&self, options: ClaudeOptions) -> ClaudeSession {
            let options = ClaudeOptions { command: Some(self.command.clone()), model: "m-1".to_string(), ..options };
            ClaudeSession::new(&self.state(), options).unwrap()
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

        /// 가짜 Claude가 받은 줄들.
        fn received(&self) -> Vec<Dict> {
            let mut received = Vec::new();
            for line in self.log().iter().filter(|line| line.starts_with('{')) {
                let Ok(Val::Dict(message)) = pyjson::loads(&PyStr::from(line.as_str())) else { panic!("not JSON: {line}") };
                received.push(message);
            }
            received
        }

        /// 가짜 Claude가 받은 프롬프트들.
        fn prompts(&self) -> Vec<String> {
            self.received().iter().filter(|message| is_text(message.get("type"), "user")).map(|message| field(nested(message, "message").unwrap(), "content")).collect()
        }

        fn interrupts(&self) -> usize {
            self.received().iter().filter(|message| is_text(message.get("type"), "control_request")).count()
        }

        /// 켤 때마다 가짜 Claude가 받은 명령줄 인자.
        fn launches(&self) -> Vec<String> {
            self.log().into_iter().filter(|line| line.starts_with("args ")).collect()
        }

        fn memory(&self) -> Vec<Dict> {
            let records = std::fs::read_to_string(self.state().join("memory-stream").join("conversation.jsonl")).unwrap();
            records
                .lines()
                .map(|line| match pyjson::loads(&PyStr::from(line)).unwrap() {
                    Val::Dict(record) => record,
                    other => panic!("not an object: {other:?}"),
                })
                .collect()
        }
    }

    fn watch(session: &mut ClaudeSession) -> Rc<RefCell<Vec<String>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        session.on_primary_text = Some(Box::new(move |text: &PyStr| sink.borrow_mut().push(text.to_string_lossy())));
        seen
    }

    /// 기다리는 동안 계속 불리는 확인 함수. `fail_at`번째에 게임이 일을 닫은 것처럼 군다(0이면 닫지 않는다).
    fn checked(session: &mut ClaudeSession, fail_at: u32) {
        let mut checks = 0;
        session.request_wait_check = Some(Box::new(move || {
            checks += 1;
            if checks == fail_at {
                return Err(Failure::Runtime("game request closed".to_string()));
            }
            Ok(())
        }));
    }

    #[test]
    fn two_primary_turns_use_one_process_and_one_conversation() {
        let first = user("first") + &init("s-1") + &delta("{\"ans") + &delta("wer\":\"ok\"}") + &said(ANSWER, "end_turn");
        // 시작 알림보다 먼저 온 끝 알림은 앞 턴의 것이다. 이 턴의 답으로 받지 않는다.
        let stale = "send {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"{\\\"answer\\\":\\\"stale\\\"}\"}\n";
        let second = user("second") + stale + &init("s-1") + &said("{\"answer\":\"two\"}", "end_turn");
        let stage = Stage::new("claude two", &launch(&(first + &second)));
        let mut session = stage.session(ClaudeOptions { reasoning_effort: "low".to_string(), ..ClaudeOptions::default() });
        let seen = watch(&mut session);

        assert_eq!(text(&session.generate("first", &schema(), "", "").unwrap()), ANSWER);
        assert_eq!(stage.stored_id(), "s-1");
        assert_eq!((session.session_id(), session.last_requested_model(), session.last_confirmed_model()), ("s-1", "m-1", "claude-confirmed"));
        assert_eq!(*seen.borrow(), ["{\"ans", ANSWER]);
        assert_eq!(text(&session.generate("second", &schema(), "", "").unwrap()), "{\"answer\":\"two\"}");

        let launches = stage.launches();
        assert_eq!(launches.len(), 1, "{launches:?}");
        for part in [
            "\"-p\", \"--input-format\", \"stream-json\", \"--output-format\", \"stream-json\", \"--verbose\"",
            "\"--tools\", \"\", \"--strict-mcp-config\", \"--safe-mode\", \"--disable-slash-commands\", \"--permission-prompts\", \"none\"",
            "\"--system-prompt-file\", ",
            "\"--model\", \"m-1\", \"--effort\", \"low\", \"--include-partial-messages\"]",
        ] {
            assert!(launches[0].contains(part), "{part}: {}", launches[0]);
        }
        assert!(!launches[0].contains("--resume") && !launches[0].contains("--no-session-persistence"), "{}", launches[0]);
        assert_eq!(std::fs::read_to_string(stage.state().join(PROMPT_FILE)).unwrap(), DEFAULT_SYSTEM_PROMPT);
        assert_eq!(stage.prompts()[0], "first\nReturn only a JSON object matching this schema:\n{\"type\": \"object\"}");

        let memory = stage.memory();
        assert_eq!(memory.len(), 2);
        assert_eq!((field(&memory[1], "type"), field(&memory[1], "provider"), field(&memory[1], "providerSessionId")), ("turn".into(), "claude".into(), "s-1".into()));
        let payload = nested(&memory[1], "payload").unwrap();
        assert_eq!((field(payload, "user"), field(payload, "channel")), ("second".to_string(), String::new()));
        assert_eq!(text(nested(payload, "assistant").unwrap()), "{\"answer\":\"two\"}");
        session.close();
    }

    #[test]
    fn restart_resumes_the_stored_conversation() {
        let stage = Stage::new("claude resume", &launch(&turn("s-9", "")));
        stage.store_id("s-9");
        let mut session = stage.session(ClaudeOptions::default());
        assert_eq!(session.session_id(), "s-9");
        assert_eq!(text(&session.generate("again", &Dict::new(), "", "").unwrap()), ANSWER);
        assert!(stage.launches()[0].ends_with("\"--include-partial-messages\", \"--resume\", \"s-9\"]"), "{:?}", stage.launches());
        // 추론량을 정하지 않으면 넘기지 않는다. 답 형식이 없어도 JSON 객체로 답하라고 적는다.
        assert!(!stage.launches()[0].contains("--effort"));
        assert_eq!(stage.prompts(), ["again\nReturn only a JSON object."]);
        assert_eq!(stage.stored_id(), "s-9");
    }

    #[test]
    fn resume_cannot_replace_the_saved_id() {
        let stage = Stage::new("claude replaced", &launch(&(user("") + &init("s-other") + EXPECT_INTERRUPT + ABORTED)));
        stage.store_id("s-9");
        let mut session = stage.session(ClaudeOptions::default());
        let failure = message_of(session.generate("again", &schema(), "", ""));
        assert_eq!(failure, "Claude resumed a different conversation; the stored session was preserved.");
        assert_eq!((stage.stored_id().as_str(), session.session_id()), ("s-9", "s-9"));
        assert!(stage.memory().is_empty());
    }

    #[test]
    fn saved_conversation_that_claude_lost_is_reported_and_kept() {
        // 진짜 Claude는 이때 시작 알림 없이 오류만 내고 1로 끝난다.
        let script = user("")
            + "stderr No conversation found with session ID: s-9\n"
            + "send {\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"errors\":[\"No conversation found with session ID: s-9\"]}\n"
            + "exit 1\n";
        let stage = Stage::new("claude lost", &script);
        stage.store_id("s-9");
        let mut session = stage.session(ClaudeOptions::default());
        checked(&mut session, 0);
        let failure = message_of(session.generate("again", &schema(), "", ""));
        assert!(failure.starts_with("Claude could not find the saved conversation; the stored session was preserved. claude exited with code 1"), "{failure}");
        assert!(failure.contains("No conversation found with session ID: s-9"), "{failure}");
        // 새 대화로 말없이 바꾸지 않는다.
        assert_eq!(stage.stored_id(), "s-9");
    }

    #[test]
    fn side_conversation_runs_in_its_own_process() {
        let side = user("note one") + &init("u-1") + &delta("{\"ans") + &said(ANSWER, "end_turn") + &turn("u-1", "note two");
        let stage = Stage::new("claude side", &(launch(&turn("s-1", "")) + "next-launch\n" + &launch(&side)));
        let mut session = stage.session(ClaudeOptions::default());
        let seen = watch(&mut session);
        session.generate("main", &schema(), "", "").unwrap();
        seen.borrow_mut().clear();
        session.generate_utility("notes", "note one", &schema(), "", "").unwrap();
        session.generate_utility("notes", "note two", &schema(), "", "").unwrap();

        let launches = stage.launches();
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert!(!launches[1].contains("--include-partial-messages") && !launches[1].contains("--resume"), "{}", launches[1]);
        // 보조 대화의 글은 게임에 알리지 않고, 본 대화의 ID도 바꾸지 않는다.
        assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
        assert_eq!((stage.stored_id().as_str(), session.session_id()), ("s-1", "s-1"));
        let memory = stage.memory();
        let kinds: Vec<String> = memory.iter().map(|record| field(record, "type")).collect();
        assert_eq!(kinds, ["turn", "utility-turn", "utility-turn"]);
        assert_eq!(field(&memory[2], "providerSessionId"), "u-1");
        assert_eq!(field(nested(&memory[2], "payload").unwrap(), "channel"), "notes");
    }

    #[test]
    fn stateless_conversation_is_started_fresh_and_not_saved() {
        let stage = Stage::new("claude stateless", &(launch(&turn("x-1", "")) + "next-launch\n" + &launch(&turn("x-2", ""))));
        let mut session = stage.session(ClaudeOptions { stateless_utility_channels: vec!["summary".to_string()], ..ClaudeOptions::default() });
        session.generate_utility("summary", "one", &schema(), "", "").unwrap();
        session.generate_utility("summary", "two", &schema(), "", "").unwrap();
        let launches = stage.launches();
        assert_eq!(launches.len(), 2, "{launches:?}");
        for launched in &launches {
            assert!(launched.ends_with("\"--no-session-persistence\"]") && !launched.contains("--resume"), "{launched}");
        }
        assert_eq!(stage.stored_id(), "");
        assert!(session.workers.is_empty() && session.utility_ids.is_empty());
        assert_eq!(stage.memory().len(), 2);
    }

    #[test]
    fn changed_model_restarts_the_same_conversation() {
        let stage = Stage::new("claude model", &(launch(&turn("s-1", "")) + "next-launch\n" + &launch(&(turn("s-1", "") + &turn("s-1", "")))));
        let mut session = stage.session(ClaudeOptions::default());
        session.generate("one", &schema(), "", "").unwrap();
        session.generate("two", &schema(), "m-2", "high").unwrap();
        assert_eq!(session.last_requested_model(), "m-2");
        session.generate("three", &schema(), "m-2", "high").unwrap();
        let launches = stage.launches();
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert!(launches[1].ends_with("\"--model\", \"m-2\", \"--effort\", \"high\", \"--include-partial-messages\", \"--resume\", \"s-1\"]"), "{}", launches[1]);
    }

    #[test]
    fn answer_is_refused_unless_tools_and_mcp_servers_are_off() {
        let asks = "send {\"type\":\"control_request\",\"request_id\":\"r-1\",\"request\":{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\"}}\n".to_string();
        let cases = [
            ("tools", init_with("s-1", ",\"tools\":[\"Bash\"],\"mcp_servers\":[]")),
            ("mcp", init_with("s-1", ",\"tools\":[],\"mcp_servers\":[{\"name\":\"files\",\"status\":\"connected\"}]")),
            ("unlisted", init_with("s-1", ",\"mcp_servers\":[]")),
            ("asks", asks),
        ];
        for (label, started) in cases {
            // 가짜는 답까지 보내려 하지만, 세션은 시작 알림을 보자마자 멈추라고 알린다.
            let stage = Stage::new(&format!("claude exposed {label}"), &launch(&(user("") + &started + EXPECT_INTERRUPT + ABORTED)));
            let mut session = stage.session(ClaudeOptions::default());
            let failure = message_of(session.generate("go", &schema(), "", ""));
            assert_eq!(failure, "Claude did not confirm that tools and MCP servers are off; the answer was not accepted.", "{label}");
            assert_eq!(stage.interrupts(), 1, "{label}");
            assert!(session.workers.is_empty(), "{label}: the process is not reused");
            assert_eq!(stage.stored_id(), "", "{label}");
            assert!(stage.memory().is_empty(), "{label}");
        }
    }

    #[test]
    fn sign_in_and_model_problems_are_named() {
        let cases = [
            ("authentication_failed", "Not logged in. Please run /login", "Claude is not authenticated: Not logged in. Please run /login"),
            ("model_not_found", "There's an issue with the selected model (m-1).", "Claude model was not found: There's an issue with the selected model (m-1)."),
            ("rate_limit", "Usage limit reached", "Claude turn failed (rate_limit): Usage limit reached"),
        ];
        for (error, said, expected) in cases {
            let stage = Stage::new(&format!("claude {error}"), &launch(&(user("") + &init("s-1") + &refused(error, said))));
            let mut session = stage.session(ClaudeOptions::default());
            assert_eq!(message_of(session.generate("go", &schema(), "", "")), expected);
            // 답이 나온 적 없는 대화는 이어 갈 대화로 적지 않는다.
            assert_eq!((stage.stored_id().as_str(), session.session_id()), ("", ""));
            assert!(session.workers.is_empty());
        }
    }

    #[test]
    fn closed_game_request_interrupts_the_turn_and_keeps_claude() {
        let script = user("one") + &init("s-1") + &delta("{\"ans") + EXPECT_INTERRUPT + ABORTED + &turn("s-1", "two");
        let stage = Stage::new("claude closed", &launch(&script));
        let mut session = stage.session(ClaudeOptions::default());
        checked(&mut session, 3);
        assert_eq!(message_of(session.generate("one", &schema(), "", "")), "game request closed");
        assert_eq!(stage.interrupts(), 1);
        assert_eq!(stage.stored_id(), "");
        assert!(stage.memory().is_empty());

        // 멈춘 턴의 끝 알림까지 받았으므로 같은 Claude로 다음 턴을 보낸다.
        assert_eq!(text(&session.generate("two", &schema(), "", "").unwrap()), ANSWER);
        assert_eq!(stage.launches().len(), 1);
        assert_eq!(stage.stored_id(), "s-1");
    }

    #[test]
    fn turn_that_never_ends_is_stopped_and_claude_is_started_again() {
        // 가짜는 멈추라는 말을 받고도 답하지 않는다.
        let stuck = format!("log-args\n{}{}{EXPECT_INTERRUPT}{END}", user(""), init("s-1"));
        let stage = Stage::new("claude stuck", &(stuck + "next-launch\n" + &launch(&turn("s-2", ""))));
        let mut session = stage.session(ClaudeOptions::default());
        session.set_timeout_seconds(0.3);
        session.interrupt_seconds = 0.3;
        let failure = session.generate("one", &schema(), "", "").unwrap_err();
        assert!(failure.is_timeout(), "{}", failure.message());
        assert!(session.workers.is_empty());

        session.set_timeout_seconds(10.0);
        session.generate("two", &schema(), "", "").unwrap();
        let launches = stage.launches();
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert!(!launches[1].contains("--resume"), "{}", launches[1]);
        assert_eq!(stage.stored_id(), "s-2");
    }

    #[test]
    fn only_a_few_claude_processes_stay_on() {
        let mut script = launch(&turn("s-1", ""));
        for name in ["a", "b", "c", "d"] {
            script += &format!("next-launch\n{}", launch(&turn(&format!("u-{name}"), "")));
        }
        script += &format!("next-launch\n{}next-launch\n{}", launch(&turn("s-1", "")), launch(&turn("u-a", "")));
        let stage = Stage::new("claude few", &script);
        let mut session = stage.session(ClaudeOptions::default());
        session.generate("main", &schema(), "", "").unwrap();
        for name in ["a", "b", "c", "d"] {
            session.generate_utility(name, "side", &schema(), "", "").unwrap();
        }
        let live: Vec<&str> = session.workers.iter().map(|worker| worker.channel.as_str()).collect();
        assert_eq!(live, ["a", "b", "c", "d"], "the one unused longest was turned off");

        // 꺼 둔 대화가 다시 필요해지면 저장된 대화를 이어서 켠다.
        session.generate("main again", &schema(), "", "").unwrap();
        session.generate_utility("a", "side again", &schema(), "", "").unwrap();
        let launches = stage.launches();
        assert_eq!(launches.len(), 7, "{launches:?}");
        assert!(launches[5].ends_with("\"--resume\", \"s-1\"]"), "{}", launches[5]);
        assert!(launches[6].ends_with("\"--resume\", \"u-a\"]"), "{}", launches[6]);
        assert_eq!(session.workers.len(), MAX_LIVE);
    }

    #[test]
    fn answer_without_a_json_object_is_refused_and_claude_stays_on() {
        let script = user("one")
            + &init("s-1")
            + &said("plain words", "end_turn")
            + &user("two")
            + &init("s-1")
            + &said("{\"answer\":", "max_tokens")
            + &turn("s-1", "three");
        let stage = Stage::new("claude plain", &launch(&script));
        let mut session = stage.session(ClaudeOptions::default());
        assert_eq!(message_of(session.generate("one", &schema(), "", "")), "agent response does not contain a JSON object");
        assert_eq!(message_of(session.generate("two", &schema(), "", "")), "Claude did not complete its response: max_tokens");
        assert_eq!(stage.stored_id(), "");
        session.generate("three", &schema(), "", "").unwrap();
        assert_eq!(stage.launches().len(), 1);
        assert_eq!(stage.stored_id(), "s-1");
        assert_eq!(stage.memory().len(), 1);
    }

    #[test]
    fn request_is_checked_before_claude_starts() {
        let stage = Stage::new("claude early", &launch(""));
        let mut session = stage.session(ClaudeOptions::default());
        checked(&mut session, 1);
        assert_eq!(message_of(session.generate("go", &schema(), "", "")), "game request closed");
        assert!(stage.launches().is_empty());
    }

    #[test]
    fn empty_system_prompt_falls_back_to_the_default() {
        let stage = Stage::new("claude prompt", &launch(&turn("s-1", "")));
        let mut session = stage.session(ClaudeOptions { system_prompt: "  \n".to_string(), ..ClaudeOptions::default() });
        session.generate("go", &schema(), "", "").unwrap();
        assert_eq!(std::fs::read_to_string(stage.state().join(PROMPT_FILE)).unwrap(), DEFAULT_SYSTEM_PROMPT);

        let custom = Stage::new("claude custom prompt", &launch(&turn("s-1", "")));
        let mut session = custom.session(ClaudeOptions { system_prompt: "Answer for this game.\nSecond line.".to_string(), ..ClaudeOptions::default() });
        session.generate("go", &schema(), "", "").unwrap();
        assert_eq!(std::fs::read_to_string(custom.state().join(PROMPT_FILE)).unwrap(), "Answer for this game.\nSecond line.");
    }
}
