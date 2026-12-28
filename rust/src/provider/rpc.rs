//! 켜 둔 프로그램 하나와 stdin·stdout으로 주고받는 줄 단위 JSON-RPC.
//!
//! 한 줄에 메시지 하나다. stdout과 stderr는 스레드가 따로 읽는다. AI 프로그램이 묻는 승인은 모두 거절한다.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::provider::{process, Failure};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

/// 오류에 붙이려고 남겨 두는 stderr 줄 수.
const STDERR_TAIL_LINES: usize = 40;
/// 오류 문장에 붙이는 stderr 끝부분의 글자 수.
const STDERR_DETAIL_CHARS: usize = 1200;
/// 확인 함수가 있을 때 한 번에 기다리는 시간(초). 이 간격으로 닫혔는지 다시 묻는다.
const CHECKED_WAIT_SECONDS: f64 = 0.25;
/// 끝내라고 한 뒤 프로그램이 끝나기를 기다리는 시간.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
const SERVER_REQUEST_NOT_SERVICED: u64 = 32601;

/// 알림을 받는 함수.
pub type Handler<'a> = &'a mut dyn FnMut(&Dict);
/// 기다리는 동안 불리는 확인 함수. 오류를 돌려주면 기다림을 그만두고 그 오류를 그대로 낸다.
pub type WaitCheck<'a> = &'a mut dyn FnMut() -> Result<(), Failure>;

type Tail = Arc<Mutex<VecDeque<String>>>;

enum Pipe {
    Closed,
    Process { child: Child, stdin: Option<ChildStdin> },
    /// 프로그램 없이, 쓴 것을 모아 두기만 한다.
    #[cfg(test)]
    Capture(Vec<Dict>),
}

pub struct RpcClient {
    command: Vec<String>,
    cwd: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// 메시지마다 `"jsonrpc":"2.0"`을 넣는가. Codex는 넣지 않고 ACP(Grok)는 넣는다.
    include_jsonrpc: bool,
    name: String,
    pipe: Pipe,
    sender: Sender<Dict>,
    messages: Receiver<Dict>,
    stderr_tail: Tail,
    request_id: u64,
    closed: bool,
    /// 프로그램을 띄운 횟수.
    launches: u64,
}

impl RpcClient {
    pub fn new(
        command: Vec<String>,
        cwd: Option<PathBuf>,
        env: Vec<(String, String)>,
        include_jsonrpc: bool,
        name: &str,
    ) -> Result<Self, Failure> {
        process::check(&command)?;
        let (sender, messages) = channel();
        Ok(RpcClient {
            command,
            cwd,
            env,
            include_jsonrpc,
            name: name.to_string(),
            pipe: Pipe::Closed,
            sender,
            messages,
            stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            request_id: 0,
            closed: false,
            launches: 0,
        })
    }

    /// 프로그램이 끝났으면 종료 코드. Python처럼 부호 없는 수로 본다.
    fn exit_code(&mut self) -> Option<u32> {
        match &mut self.pipe {
            Pipe::Process { child, .. } => child.try_wait().ok().flatten().map(|status| status.code().unwrap_or(-1) as u32),
            _ => None,
        }
    }

    pub fn is_running(&mut self) -> bool {
        match &mut self.pipe {
            Pipe::Closed => false,
            Pipe::Process { child, .. } => matches!(child.try_wait(), Ok(None)),
            #[cfg(test)]
            Pipe::Capture(_) => true,
        }
    }

    /// 프로그램을 띄운 횟수. 요청을 보낼 때 프로그램이 없으면 스스로 다시 띄우므로,
    /// 부르는 쪽은 이 수로 자기가 인사한 그 프로그램인지 가린다.
    pub fn launch_count(&self) -> u64 {
        self.launches
    }

    pub fn stderr_tail(&self) -> String {
        let tail = self.stderr_tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        tail.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
    }

    pub fn start(&mut self) -> Result<(), Failure> {
        if self.is_running() {
            return Ok(());
        }
        let mut child = process::spawn(&self.command, self.cwd.as_deref(), &self.env)?;
        let stdin = child.stdin.take();
        if let Some(stdout) = child.stdout.take() {
            let (sender, tail) = (self.sender.clone(), self.stderr_tail.clone());
            spawn_reader(&format!("{}-stdout", self.name), move || read_stdout(stdout, sender, tail));
        }
        if let Some(stderr) = child.stderr.take() {
            let tail = self.stderr_tail.clone();
            spawn_reader(&format!("{}-stderr", self.name), move || read_stderr(stderr, tail));
        }
        self.pipe = Pipe::Process { child, stdin };
        self.closed = false;
        self.launches += 1;
        Ok(())
    }

    /// stdin을 닫고 프로그램을 끝낸다. 여러 번 불러도 된다.
    pub fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let Pipe::Process { mut child, stdin } = std::mem::replace(&mut self.pipe, Pipe::Closed) {
            drop(stdin);
            let _ = child.kill();
            let deadline = Instant::now() + CLOSE_WAIT;
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    pub fn notify(&mut self, method: &str, params: Option<Val>) -> Result<(), Failure> {
        let mut payload = Dict::new();
        payload.set("method", Val::str(method));
        if self.include_jsonrpc {
            payload.set("jsonrpc", Val::str("2.0"));
        }
        if let Some(params) = params {
            payload.set("params", params);
        }
        self.write(payload)
    }

    /// 요청을 보내고 그 답을 기다린다. 답이 객체가 아니면 `{"value": 답}`으로 돌려준다.
    /// 기다리는 동안 온 알림은 `handler`가 받고, 프로그램이 묻는 승인은 거절한다.
    pub fn request(
        &mut self,
        method: &str,
        params: Option<Val>,
        timeout: f64,
        mut handler: Option<Handler>,
        mut wait_check: Option<WaitCheck>,
    ) -> Result<Dict, Failure> {
        if let Some(check) = wait_check.as_mut() {
            check()?;
        }
        if !self.is_running() {
            self.start()?;
        }
        self.request_id += 1;
        let request_id = Val::int(self.request_id);
        let mut payload = Dict::new();
        payload.set("id", request_id.clone());
        payload.set("method", Val::str(method));
        if self.include_jsonrpc {
            payload.set("jsonrpc", Val::str("2.0"));
        }
        if let Some(params) = params {
            payload.set("params", params);
        }
        self.write(payload)?;

        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.1));
        loop {
            if let Some(check) = wait_check.as_mut() {
                check()?;
            }
            let remaining = deadline.saturating_duration_since(Instant::now()).as_secs_f64();
            if remaining <= 0.0 {
                return Err(Failure::Timeout(format!("{} {method} timed out", self.name)));
            }
            let checked = wait_check.is_some();
            let message = match self.next_message(if checked { remaining.min(CHECKED_WAIT_SECONDS) } else { remaining }) {
                Ok(message) => message,
                Err(failure) if checked && failure.is_timeout() => continue,
                Err(failure) => return Err(failure),
            };
            let is_reply = message.get("id").is_some_and(|id| pyjson::equal(id, &request_id))
                && (message.get("result").is_some() || message.get("error").is_some());
            if !is_reply {
                self.handle_unsolicited(&message, reborrow(&mut handler))?;
                continue;
            }
            if let Some(error) = message.get("error").filter(|error| !error.is_null()) {
                return Err(rpc_failure(method, error));
            }
            return Ok(match message.get("result") {
                Some(Val::Dict(result)) => result.clone(),
                other => {
                    let mut wrapped = Dict::new();
                    wrapped.set("value", other.cloned().unwrap_or(Val::Null));
                    wrapped
                }
            });
        }
    }

    /// `predicate`가 참인 메시지가 올 때까지 기다려 그 메시지를 돌려준다.
    pub fn wait_for_notification(
        &mut self,
        predicate: &mut dyn FnMut(&Dict) -> bool,
        timeout: f64,
        mut handler: Option<Handler>,
        mut wait_check: Option<WaitCheck>,
    ) -> Result<Dict, Failure> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.1));
        loop {
            if let Some(check) = wait_check.as_mut() {
                check()?;
            }
            let remaining = deadline.saturating_duration_since(Instant::now()).as_secs_f64();
            if remaining <= 0.0 {
                return Err(Failure::Timeout(format!("{} notification wait timed out", self.name)));
            }
            let checked = wait_check.is_some();
            let message = match self.next_message(if checked { remaining.min(CHECKED_WAIT_SECONDS) } else { remaining }) {
                Ok(message) => message,
                Err(failure) if checked && failure.is_timeout() => continue,
                Err(failure) => return Err(failure),
            };
            if predicate(&message) {
                if let Some(handler) = handler.as_mut() {
                    handler(&message);
                }
                return Ok(message);
            }
            self.handle_unsolicited(&message, reborrow(&mut handler))?;
        }
    }

    fn exited(&self, code: u32) -> Failure {
        let detail = self.stderr_tail();
        let mut message = format!("{} exited with code {code}", self.name);
        if !detail.is_empty() {
            let skip = detail.chars().count().saturating_sub(STDERR_DETAIL_CHARS);
            message.push_str(": ");
            message.extend(detail.chars().skip(skip));
        }
        Failure::Runtime(message)
    }

    fn next_message(&mut self, timeout: f64) -> Result<Dict, Failure> {
        if let Ok(message) = self.messages.try_recv() {
            return Ok(message);
        }
        if let Some(code) = self.exit_code() {
            return Err(self.exited(code));
        }
        match self.messages.recv_timeout(Duration::from_secs_f64(timeout.max(0.01))) {
            Ok(message) => Ok(message),
            Err(_) => Err(match self.exit_code() {
                Some(code) => self.exited(code),
                None => Failure::Timeout(format!("{} produced no JSON-RPC message", self.name)),
            }),
        }
    }

    /// 요청의 답이 아닌 메시지를 처리한다. 프로그램이 보낸 요청(`method`와 `id`가 함께 있다)에는
    /// 곧바로 답한다. 이 프로그램들은 서술만 하는 일꾼이라 셸·파일·사용자 입력 승인에 막히면 안 된다.
    fn handle_unsolicited(&mut self, message: &Dict, handler: Option<Handler>) -> Result<(), Failure> {
        let (Some(method), Some(id)) = (message.get("method"), message.get("id")) else {
            if let Some(handler) = handler {
                handler(message);
            }
            return Ok(());
        };
        let method = if method.truthy() { method.py_str().to_string_lossy() } else { String::new() };
        let mut response = Dict::new();
        response.set("id", id.clone());
        if self.include_jsonrpc {
            response.set("jsonrpc", Val::str("2.0"));
        }
        if method == "session/request_permission" {
            let mut result = Dict::new();
            result.set("outcome", Val::Dict(permission_outcome(message.get("params"))));
            response.set("result", Val::Dict(result));
        } else if method.ends_with("requestApproval") {
            let mut result = Dict::new();
            result.set("decision", Val::str("decline"));
            response.set("result", Val::Dict(result));
        } else if method == "item/tool/requestUserInput" {
            let mut result = Dict::new();
            result.set("answers", Val::Dict(Dict::new()));
            response.set("result", Val::Dict(result));
        } else {
            let mut error = Dict::new();
            error.set("code", Val::negative_int(SERVER_REQUEST_NOT_SERVICED));
            error.set("message", Val::str("Game runtime external agent does not service this request"));
            response.set("error", Val::Dict(error));
        }
        self.write(response)
    }

    fn write(&mut self, payload: Dict) -> Result<(), Failure> {
        let unavailable = Failure::Runtime(format!("{} stdin is unavailable", self.name));
        match &mut self.pipe {
            Pipe::Closed => Err(unavailable),
            #[cfg(test)]
            Pipe::Capture(writes) => {
                writes.push(payload);
                Ok(())
            }
            Pipe::Process { child, stdin } => {
                let Some(stdin) = stdin.as_mut().filter(|_| matches!(child.try_wait(), Ok(None))) else {
                    return Err(unavailable);
                };
                // Python의 텍스트 모드 파이프처럼 줄 끝은 `\r\n`이다.
                let mut line = pyjson::dumps(&Val::Dict(payload), pyjson::LINE).to_string_lossy();
                line.push_str("\r\n");
                stdin
                    .write_all(line.as_bytes())
                    .and_then(|_| stdin.flush())
                    .map_err(|error| Failure::os(&error))
            }
        }
    }
}

impl Drop for RpcClient {
    fn drop(&mut self) {
        self.close();
    }
}

/// 알림을 받는 함수를 한 번 더 빌려 준다. 기다리는 동안 여러 번 넘겨야 해서 필요하다.
fn reborrow<'s>(handler: &'s mut Option<Handler<'_>>) -> Option<&'s mut (dyn FnMut(&Dict) + 's)> {
    match handler {
        Some(handler) => Some(&mut **handler),
        None => None,
    }
}

/// `session/request_permission`의 답. 거절 선택지가 있으면 그것을 고르고 없으면 취소한다.
fn permission_outcome(params: Option<&Val>) -> Dict {
    let options = match params.and_then(Val::as_dict).and_then(|params| params.get("options")) {
        Some(Val::List(options)) => options.as_slice(),
        _ => &[],
    };
    let reject_id = options
        .iter()
        .filter_map(Val::as_dict)
        .find(|option| {
            option.get("kind").is_some_and(|kind| kind.truthy() && kind.py_str().starts_with("reject"))
        })
        .and_then(|option| option.get("optionId"))
        .filter(|option_id| option_id.truthy());
    let mut outcome = Dict::new();
    match reject_id {
        Some(option_id) => {
            outcome.set("outcome", Val::str("selected"));
            outcome.set("optionId", Val::Str(option_id.py_str()));
        }
        None => outcome.set("outcome", Val::str("cancelled")),
    }
    outcome
}

/// `RpcError`의 문장.
fn rpc_failure(method: &str, error: &Val) -> Failure {
    let message = match error {
        Val::Dict(fields) => {
            let code = fields.get("code").map_or(PyStr::from("rpc_error"), Val::py_str);
            let text = fields.get("message").map_or_else(|| pyjson::dumps(error, pyjson::TEXT), Val::py_str);
            format!("{method} failed ({}): {}", code.to_string_lossy(), text.to_string_lossy())
        }
        other => format!("{method} failed: {}", other.py_str().to_string_lossy()),
    };
    Failure::Rpc { method: method.to_string(), error: error.clone(), message }
}

fn spawn_reader(name: &str, work: impl FnOnce() + Send + 'static) {
    // 읽는 스레드는 파이프가 닫히면 스스로 끝난다. 만들지 못하면 읽지 못할 뿐이고 요청은 시간 넘김으로 끝난다.
    let _ = std::thread::Builder::new().name(name.to_string()).spawn(work);
}

fn push_tail(tail: &Tail, line: String) {
    let mut tail = tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if tail.len() == STDERR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line);
}

fn read_lines(source: impl Read, mut each: impl FnMut(String) -> bool) {
    let mut reader = BufReader::new(source);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        // 잘못된 UTF-8은 U+FFFD로 바꾼다(`errors="replace"`).
        if !each(String::from_utf8_lossy(&bytes).into_owned()) {
            return;
        }
    }
}

fn read_stdout(stdout: impl Read, sender: Sender<Dict>, tail: Tail) {
    read_lines(stdout, |line| {
        let text = PyStr::from(line).strip();
        if text.is_empty() {
            return true;
        }
        match pyjson::loads(&text) {
            Ok(Val::Dict(message)) => sender.send(message).is_ok(),
            Ok(_) => true,
            Err(_) => {
                push_tail(&tail, format!("[stdout] {}", text.to_string_lossy()));
                true
            }
        }
    });
}

fn read_stderr(stderr: impl Read, tail: Tail) {
    read_lines(stderr, |line| {
        let text = line.trim_end();
        if !text.is_empty() {
            push_tail(&tail, text.to_string());
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testkit::{fake_agent, TempFolder};

    fn capturing() -> RpcClient {
        let mut client = RpcClient::new(vec!["fake".to_string()], None, Vec::new(), true, "test-rpc").unwrap();
        client.pipe = Pipe::Capture(Vec::new());
        client
    }

    fn writes(client: &RpcClient) -> &[Dict] {
        match &client.pipe {
            Pipe::Capture(writes) => writes,
            _ => panic!("not a capturing client"),
        }
    }

    fn message(json: &str) -> Dict {
        match pyjson::loads(&PyStr::from(json)).unwrap() {
            Val::Dict(message) => message,
            other => panic!("not an object: {other:?}"),
        }
    }

    fn text(message: &Dict) -> String {
        pyjson::dumps(&Val::Dict(message.clone()), pyjson::LINE).to_string_lossy()
    }

    fn cancel_on(call: usize) -> impl FnMut() -> Result<(), Failure> {
        let mut calls = 0;
        move || {
            calls += 1;
            if calls == call {
                return Err(Failure::Runtime("game cancelled".to_string()));
            }
            Ok(())
        }
    }

    /// 가짜 AI 프로그램을 대본으로 띄운 세션. 받은 줄은 `log`에 남는다.
    struct Played {
        client: RpcClient,
        folder: TempFolder,
    }

    impl Played {
        fn new(script: &str, include_jsonrpc: bool) -> Self {
            let folder = TempFolder::new("rpc");
            let script = folder.write("script.txt", script);
            let command = vec![fake_agent(), script, "--log".to_string(), folder.file("received.log")];
            let client = RpcClient::new(command, None, Vec::new(), include_jsonrpc, "fake").unwrap();
            Played { client, folder }
        }

        fn received(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.folder.file("received.log")).unwrap_or_default();
            text.lines().map(str::to_string).collect()
        }
    }

    // tests/test_agent_sessions.py: test_notification_wait_checks_cancellation_and_keeps_reply_and_deadline
    #[test]
    fn notification_wait_checks_cancellation_and_keeps_reply_and_deadline() {
        let mut client = capturing();
        let started = Instant::now();
        let mut check = cancel_on(2);
        let failure = client.wait_for_notification(&mut |_| false, 30.0, None, Some(&mut check)).unwrap_err();
        assert_eq!(failure.message(), "game cancelled");
        assert!(started.elapsed() < Duration::from_secs(2));

        client.sender.send(message("{\"method\":\"done\"}")).unwrap();
        let mut pass = || Ok(());
        let done = client
            .wait_for_notification(&mut |m| m.get("method").is_some_and(|v| v.py_str().eq_str("done")), 1.0, None, Some(&mut pass))
            .unwrap();
        assert_eq!(text(&done), "{\"method\":\"done\"}");
        let failure = client.wait_for_notification(&mut |_| false, 0.1, None, Some(&mut pass)).unwrap_err();
        assert_eq!(failure.message(), "test-rpc notification wait timed out");
        assert!(failure.is_timeout());
    }

    // test_silent_provider_can_be_cancelled_without_waiting_for_deadline
    #[test]
    fn silent_provider_can_be_cancelled_without_waiting_for_deadline() {
        let mut client = capturing();
        let started = Instant::now();
        let mut check = cancel_on(3);
        let failure = client
            .request("session/prompt", Some(Val::Dict(Dict::new())), 30.0, None, Some(&mut check))
            .unwrap_err();
        assert_eq!(failure.message(), "game cancelled");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(writes(&client).len(), 1);
        assert_eq!(text(&writes(&client)[0]), "{\"id\":1,\"method\":\"session/prompt\",\"jsonrpc\":\"2.0\",\"params\":{}}");
    }

    // test_checked_wait_keeps_normal_reply_and_deadline
    #[test]
    fn checked_wait_keeps_normal_reply_and_deadline() {
        let mut client = capturing();
        client.sender.send(message("{\"id\":1,\"result\":{\"ok\":true}}")).unwrap();
        let mut pass = || Ok(());
        let result = client.request("test", None, 30.0, None, Some(&mut pass)).unwrap();
        assert_eq!(text(&result), "{\"ok\":true}");
        let failure = client.request("test", None, 0.1, None, Some(&mut pass)).unwrap_err();
        assert_eq!(failure.message(), "test-rpc test timed out");
        // 확인 함수가 없으면 메시지가 없다는 시간 넘김이 그대로 나온다.
        let failure = client.request("test", None, 0.1, None, None).unwrap_err();
        assert_eq!(failure.message(), "test-rpc produced no JSON-RPC message");
    }

    // test_acp_permission_request_is_rejected, 그리고 승인 요청 표의 나머지 줄
    #[test]
    fn server_requests_are_refused() {
        let mut client = capturing();
        for (request, response) in [
            (
                "{\"jsonrpc\":\"2.0\",\"id\":44,\"method\":\"session/request_permission\",\"params\":{\"options\":[{\"optionId\":\"allow\",\"kind\":\"allow_once\"},{\"optionId\":\"reject\",\"kind\":\"reject_once\"}]}}",
                "{\"id\":44,\"jsonrpc\":\"2.0\",\"result\":{\"outcome\":{\"outcome\":\"selected\",\"optionId\":\"reject\"}}}",
            ),
            (
                "{\"id\":45,\"method\":\"session/request_permission\",\"params\":{\"options\":[{\"optionId\":\"allow\",\"kind\":\"allow_once\"}]}}",
                "{\"id\":45,\"jsonrpc\":\"2.0\",\"result\":{\"outcome\":{\"outcome\":\"cancelled\"}}}",
            ),
            (
                "{\"id\":46,\"method\":\"session/request_permission\"}",
                "{\"id\":46,\"jsonrpc\":\"2.0\",\"result\":{\"outcome\":{\"outcome\":\"cancelled\"}}}",
            ),
            (
                "{\"id\":\"a\",\"method\":\"item/commandExecution/requestApproval\",\"params\":{}}",
                "{\"id\":\"a\",\"jsonrpc\":\"2.0\",\"result\":{\"decision\":\"decline\"}}",
            ),
            (
                "{\"id\":48,\"method\":\"item/tool/requestUserInput\"}",
                "{\"id\":48,\"jsonrpc\":\"2.0\",\"result\":{\"answers\":{}}}",
            ),
            (
                "{\"id\":49,\"method\":\"fs/write_text_file\"}",
                "{\"id\":49,\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32601,\"message\":\"Game runtime external agent does not service this request\"}}",
            ),
        ] {
            let before = writes(&client).len();
            let mut seen = 0;
            client.handle_unsolicited(&message(request), Some(&mut |_| seen += 1)).unwrap();
            assert_eq!(seen, 0, "{request}");
            assert_eq!(writes(&client).len(), before + 1);
            assert_eq!(text(&writes(&client)[before]), response);
        }
        // 알림은 답하지 않고 받는 쪽에 넘긴다.
        let before = writes(&client).len();
        let mut seen = Vec::new();
        client.handle_unsolicited(&message("{\"method\":\"note\"}"), Some(&mut |m| seen.push(text(m)))).unwrap();
        assert_eq!(seen, ["{\"method\":\"note\"}"]);
        assert_eq!(writes(&client).len(), before);
    }

    #[test]
    fn rpc_error_reads_like_python() {
        let failure = rpc_failure("turn/start", &Val::Dict(message("{\"code\":-32000,\"message\":\"한도\"}")));
        assert_eq!(failure.message(), "turn/start failed (-32000): 한도");
        let failure = rpc_failure("turn/start", &Val::Dict(message("{\"detail\":\"없음\"}")));
        assert_eq!(failure.message(), "turn/start failed (rpc_error): {\"detail\": \"없음\"}");
        let failure = rpc_failure("turn/start", &Val::str("bad"));
        assert_eq!(failure.message(), "turn/start failed: bad");
    }

    #[test]
    fn requests_replies_and_notifications_round_trip() {
        for include_jsonrpc in [false, true] {
            let mut played = Played::new(
                "expect \"method\":\"initialize\" && \"params\":{\"name\":\"한글\"}\n\
                 send {\"method\":\"early\"}\n\
                 send not json at all\n\
                 send [1,2]\n\
                 send {\"id\":99,\"result\":{}}\n\
                 send {\"id\":{id},\"result\":{\"ready\":true}}\n\
                 expect \"method\":\"initialized\"\n\
                 expect \"method\":\"count\"\n\
                 send {\"id\":{id},\"result\":7}\n\
                 expect \"method\":\"fail\"\n\
                 send {\"id\":{id},\"error\":{\"code\":-32000,\"message\":\"no\"}}\n\
                 expect \"method\":\"ask\"\n\
                 send {\"id\":\"srv-1\",\"method\":\"item/fileChange/requestApproval\",\"params\":{}}\n\
                 expect \"id\":\"srv-1\" && \"decision\":\"decline\"\n\
                 send {\"id\":{id},\"result\":{}}\n\
                 send {\"method\":\"turn/completed\",\"params\":{\"n\":1}}\n\
                 wait-eof\n",
                include_jsonrpc,
            );
            let mut params = Dict::new();
            params.set("name", Val::str("한글"));
            let mut seen = Vec::new();
            let result = played
                .client
                .request("initialize", Some(Val::Dict(params)), 10.0, Some(&mut |m| seen.push(text(m))), None)
                .unwrap();
            assert_eq!(text(&result), "{\"ready\":true}");
            // 요청의 답이 아닌 것(알림, 다른 id의 답)은 받는 쪽에 넘어간다. JSON이 아닌 줄과 객체가 아닌 줄은 버린다.
            assert_eq!(seen, ["{\"method\":\"early\"}", "{\"id\":99,\"result\":{}}"]);
            assert_eq!(played.client.stderr_tail(), "[stdout] not json at all");

            played.client.notify("initialized", None).unwrap();
            assert_eq!(text(&played.client.request("count", None, 10.0, None, None).unwrap()), "{\"value\":7}");
            let failure = played.client.request("fail", None, 10.0, None, None).unwrap_err();
            assert!(matches!(&failure, Failure::Rpc { method, .. } if method == "fail"), "{failure:?}");
            assert_eq!(failure.message(), "fail failed (-32000): no");
            assert_eq!(text(&played.client.request("ask", None, 10.0, None, None).unwrap()), "{}");
            let done = played
                .client
                .wait_for_notification(&mut |m| m.get("method").is_some_and(|v| v.py_str().eq_str("turn/completed")), 10.0, None, None)
                .unwrap();
            assert_eq!(text(&done), "{\"method\":\"turn/completed\",\"params\":{\"n\":1}}");
            assert!(played.client.is_running());
            played.client.close();
            assert!(!played.client.is_running());

            let version = if include_jsonrpc { ",\"jsonrpc\":\"2.0\"" } else { "" };
            assert_eq!(
                played.received(),
                [
                    format!("{{\"id\":1,\"method\":\"initialize\"{version},\"params\":{{\"name\":\"한글\"}}}}"),
                    format!("{{\"method\":\"initialized\"{version}}}"),
                    format!("{{\"id\":2,\"method\":\"count\"{version}}}"),
                    format!("{{\"id\":3,\"method\":\"fail\"{version}}}"),
                    format!("{{\"id\":4,\"method\":\"ask\"{version}}}"),
                    format!("{{\"id\":\"srv-1\"{version},\"result\":{{\"decision\":\"decline\"}}}}"),
                ]
            );
        }
    }

    #[test]
    fn exit_is_reported_with_code_and_stderr_tail() {
        let mut script = String::from("expect \"method\":\"go\"\n");
        for number in 1..=45 {
            script.push_str(&format!("stderr line {number}\n"));
        }
        script.push_str("sleep 200\nexit 3\n");
        let mut played = Played::new(&script, false);
        // 확인 함수가 있으면 0.25초마다 프로그램이 끝났는지 본다. 없으면 시간이 다 될 때까지 기다린다.
        let mut pass = || Ok(());
        let failure = played.client.request("go", None, 10.0, None, Some(&mut pass)).unwrap_err();
        let Failure::Runtime(message) = &failure else { panic!("{failure:?}") };
        assert!(message.starts_with("fake exited with code 3: line 6\nline 7\n"), "{message}");
        assert!(message.ends_with("line 44\nline 45"), "{message}");
        assert_eq!(played.client.stderr_tail().lines().count(), STDERR_TAIL_LINES);
        assert!(!played.client.is_running());
        // 끝난 프로그램에는 쓰지 못한다.
        let failure = played.client.notify("after", None).unwrap_err();
        assert_eq!(failure.message(), "fake stdin is unavailable");
    }

    #[test]
    fn unexpected_request_ends_the_fake_and_is_reported() {
        let mut played = Played::new("expect \"method\":\"hello\"\nsend {\"id\":{id},\"result\":{}}\n", false);
        let mut pass = || Ok(());
        let failure = played.client.request("other", None, 10.0, None, Some(&mut pass)).unwrap_err();
        assert!(failure.message().starts_with("fake exited with code 97"), "{failure:?}");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !played.client.stderr_tail().contains("unexpected line") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            played.client.stderr_tail().starts_with("fake-agent: unexpected line (wanted \"method\":\"hello\")"),
            "{}",
            played.client.stderr_tail()
        );
    }

    #[test]
    fn silent_program_times_out_and_close_ends_it() {
        let mut played = Played::new("wait-eof\n", false);
        let started = Instant::now();
        let failure = played.client.request("quiet", None, 0.3, None, None).unwrap_err();
        assert_eq!(failure.message(), "fake produced no JSON-RPC message");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(played.client.is_running());
        played.client.close();
        played.client.close();
        assert!(!played.client.is_running());
        assert_eq!(played.client.notify("after", None).unwrap_err().message(), "fake stdin is unavailable");
    }

    #[test]
    fn command_that_cannot_run_is_refused_when_the_session_is_made() {
        let command = vec!["C:\\tools\\grok.cmd".to_string(), "-p".to_string(), "a\nb".to_string()];
        assert!(matches!(RpcClient::new(command, None, Vec::new(), true, "grok"), Err(Failure::Value(_))));
        assert!(matches!(RpcClient::new(Vec::new(), None, Vec::new(), true, "grok"), Err(Failure::Value(_))));
    }

    #[test]
    fn program_behind_a_cmd_wrapper_talks_the_same_way() {
        let folder = TempFolder::new("rpc cmd");
        let script = folder.write("script.txt", "expect \"method\":\"ping\"\nsend {\"id\":{id},\"result\":{\"via\":\"cmd\"}}\nwait-eof\n");
        let shim = folder.write("agent.cmd", &format!("@\"{}\" %*\r\n", fake_agent()));
        let mut client = RpcClient::new(vec![shim, script], None, Vec::new(), true, "wrapped").unwrap();
        assert_eq!(text(&client.request("ping", None, 10.0, None, None).unwrap()), "{\"via\":\"cmd\"}");
        // stdin을 닫으면 가짜 프로그램이 스스로 끝난다(감싸개를 끝내도 그 아래 프로그램은 남기 때문이다).
        if let Pipe::Process { stdin, .. } = &mut client.pipe {
            drop(stdin.take());
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while client.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!client.is_running());
    }
}
