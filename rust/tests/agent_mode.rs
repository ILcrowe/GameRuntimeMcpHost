//! `agent` 실행 방식을 진짜 실행 파일로 본다.
//!
//! 게임은 이 파일 안의 가짜 HTTP 서버(대기 목록 흉내)이고, AI 프로그램은 가짜 프로그램(`tests/fake_agent`)이다.
//! 진짜 Codex·Grok·Claude·Antigravity는 띄우지 않는다. `SECURITY.md`의 "Agent mode failure scenarios" 가운데 실행 파일이 맡는 줄마다
//! 여기에 테스트가 있다.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HOST: &str = env!("CARGO_BIN_EXE_game-runtime-mcp-host");
const FAKE_AGENT: &str = env!("CARGO_BIN_EXE_fake-agent");
/// 테스트용 값이다. 진짜 세션 토큰이 아니다.
const TOKEN: &str = "test-token-for-the-fake-game";
const PATIENCE: Duration = Duration::from_secs(30);

#[path = "support/json.rs"]
mod json;
use json::{parse, quote, Json};

// ---------------------------------------------------------------- 가짜 게임

#[derive(Clone)]
struct Queued {
    id: String,
    kind: String,
    content: String,
    scope: String,
    deadline_unix_ms: u64,
    options: String,
}

fn request(id: &str, kind: &str, content: &str) -> Queued {
    Queued { id: id.to_string(), kind: kind.to_string(), content: content.to_string(), scope: String::new(), deadline_unix_ms: 0, options: String::new() }
}

/// 게임의 대기 목록과, 실행 파일이 게임에 넣은 것.
#[derive(Default)]
struct Board {
    queue: Vec<Queued>,
    /// (요청 ID, result, meta)
    submitted: Vec<(String, String, String)>,
    /// (요청 ID, code, message)
    failed: Vec<(String, String, String)>,
    /// (요청 ID, text)
    progress: Vec<(String, String)>,
    pending_calls: usize,
    open_id_calls: usize,
    wrong_tokens: usize,
    /// 이 수만큼 답 넣기 요청을 답 없이 끊는다(게임에 닿지 못한 것처럼).
    drop_submits: usize,
    submit_attempts: usize,
}

struct FakeGame {
    board: Arc<Mutex<Board>>,
    port: u16,
    stopped: Arc<AtomicBool>,
}

fn ok(result: &str) -> String {
    format!("{{\"ok\":true,\"result\":{result}}}")
}

fn refused(code: &str) -> String {
    format!("{{\"ok\":false,\"error\":{{\"code\":\"{code}\",\"message\":\"refused by the fake game\"}}}}")
}

/// 명령 하나에 답한다. `None`이면 답 없이 연결을 끊는다.
fn dispatch(board: &mut Board, command: &str, payload: &Json) -> Option<String> {
    let id = payload.get("requestId").text().to_string();
    let position = board.queue.iter().position(|queued| queued.id == id);
    Some(match command {
        "runtime.agent.pending" if payload.get("idsOnly") == &Json::Bool(true) => {
            board.open_id_calls += 1;
            let ids: Vec<String> = board.queue.iter().map(|queued| quote(&queued.id)).collect();
            ok(&format!("{{\"requestIds\":[{}]}}", ids.join(",")))
        }
        "runtime.agent.pending" => {
            board.pending_calls += 1;
            let limit = match payload.get("limit") {
                Json::Number(limit) if *limit >= 1.0 => *limit as usize,
                _ => 4,
            };
            let items: Vec<String> = board
                .queue
                .iter()
                .take(limit)
                .map(|queued| {
                    format!(
                        "{{\"requestId\":{},\"kind\":{},\"content\":{},\"scope\":{},\"deadlineUnixMs\":{},\"options\":{}}}",
                        quote(&queued.id),
                        quote(&queued.kind),
                        quote(&queued.content),
                        quote(&queued.scope),
                        queued.deadline_unix_ms,
                        quote(&queued.options)
                    )
                })
                .collect();
            ok(&format!("{{\"requests\":[{}],\"remaining\":{}}}", items.join(","), board.queue.len().saturating_sub(limit)))
        }
        "runtime.agent.submit" => {
            board.submit_attempts += 1;
            if board.drop_submits > 0 {
                board.drop_submits -= 1;
                return None;
            }
            match position {
                Some(position) => {
                    board.queue.remove(position);
                    board.submitted.push((id, payload.get("result").text().to_string(), payload.get("meta").text().to_string()));
                    ok("{\"accepted\":true}")
                }
                None => refused("request_not_found"),
            }
        }
        "runtime.agent.fail" => match position {
            Some(position) => {
                board.queue.remove(position);
                board.failed.push((id, payload.get("code").text().to_string(), payload.get("message").text().to_string()));
                ok("{\"accepted\":true}")
            }
            None => refused("request_not_found"),
        },
        "runtime.agent.progress" => match position {
            Some(_) => {
                board.progress.push((id, payload.get("text").text().to_string()));
                ok("{\"accepted\":true}")
            }
            None => refused("request_not_found"),
        },
        _ => refused("unknown_command"),
    })
}

fn serve(mut stream: TcpStream, board: &Mutex<Board>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut received = Vec::new();
    let mut chunk = [0u8; 8192];
    let (head_end, length) = loop {
        if let Some(head_end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&received[..head_end]).to_lowercase();
            let length = head.lines().find_map(|line| line.strip_prefix("content-length:")).and_then(|value| value.trim().parse::<usize>().ok());
            break (head_end + 4, length.unwrap_or(0));
        }
        match stream.read(&mut chunk) {
            Ok(count) if count > 0 => received.extend_from_slice(&chunk[..count]),
            _ => return,
        }
    };
    while received.len() < head_end + length {
        match stream.read(&mut chunk) {
            Ok(count) if count > 0 => received.extend_from_slice(&chunk[..count]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&received[..head_end]).to_string();
    let token_line = format!("x-game-runtime-token: {TOKEN}");
    let authorized = head.lines().any(|line| line.to_lowercase() == token_line.to_lowercase());
    let mut board = board.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (status, body) = if authorized {
        let message = parse(&String::from_utf8_lossy(&received[head_end..head_end + length]));
        match dispatch(&mut board, message.get("command").text(), message.get("payload")) {
            Some(body) => ("200 OK", body),
            None => return,
        }
    } else {
        board.wrong_tokens += 1;
        ("401 Unauthorized", refused("unauthorized"))
    };
    drop(board);
    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(reply.as_bytes());
}

impl FakeGame {
    fn start() -> FakeGame {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback port");
        let port = listener.local_addr().expect("local address").port();
        let board = Arc::new(Mutex::new(Board::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let (thread_board, thread_stopped) = (board.clone(), stopped.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_stopped.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(stream) = stream {
                    serve(stream, &thread_board);
                }
            }
        });
        FakeGame { board, port, stopped }
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn enqueue(&self, queued: Queued) {
        self.board().queue.push(queued);
    }

    /// 게임이 맡긴 일을 거둔다.
    fn withdraw(&self, id: &str) {
        self.board().queue.retain(|queued| queued.id != id);
    }

    /// 조건이 될 때까지 기다린다.
    fn wait(&self, what: &str, mut ready: impl FnMut(&Board) -> bool) {
        wait_until(what, || ready(&self.board()));
    }

    fn descriptor(&self, process_id: u32) -> String {
        format!(
            "{{\n  \"protocolVersion\": 1,\n  \"endpoint\": \"http://127.0.0.1:{}\",\n  \"token\": \"{TOKEN}\",\n  \"tokenHeader\": \"X-Game-Runtime-Token\",\n  \"rpcPath\": \"/rpc\",\n  \"product\": \"FakeGame\",\n  \"processId\": {process_id}\n}}",
            self.port
        )
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // 기다리는 accept를 깨운다.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis() as u64
}

// ---------------------------------------------------------------- 가짜 Codex의 대본

const HELLO: &str = "expect \"method\":\"initialize\"\nsend {\"id\":{id},\"result\":{}}\nexpect \"method\":\"initialized\"\n";
const END: &str = "wait-eof\n";

fn reply(method: &str, matching: &str, result: &str) -> String {
    let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
    format!("expect \"method\":\"{method}\"{condition}\nsend {{\"id\":{{id}},\"result\":{result}}}\n")
}

fn thread(id: &str) -> String {
    reply("thread/start", "", &format!("{{\"thread\":{{\"id\":\"{id}\"}}}}"))
}

fn resume(id: &str) -> String {
    reply("thread/resume", &format!("\"threadId\":\"{id}\""), &format!("{{\"thread\":{{\"id\":\"{id}\"}}}}"))
}

fn turn_start(thread: &str, turn: &str) -> String {
    reply("turn/start", &format!("\"threadId\":\"{thread}\""), &format!("{{\"turn\":{{\"id\":\"{turn}\",\"model\":\"confirmed-model\"}}}}"))
}

fn agent_message(text: &str) -> String {
    format!("send {{\"method\":\"item/completed\",\"params\":{{\"item\":{{\"type\":\"agentMessage\",\"text\":{}}}}}}}\n", quote(text))
}

fn delta(thread: &str, turn: &str, text: &str) -> String {
    format!("send {{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"{thread}\",\"turnId\":\"{turn}\",\"delta\":{}}}}}\n", quote(text))
}

fn turn_completed(turn: &str) -> String {
    format!("send {{\"method\":\"turn/completed\",\"params\":{{\"turn\":{{\"id\":\"{turn}\",\"status\":\"completed\"}}}}}}\n")
}

fn interrupted(turn: &str) -> String {
    reply("turn/interrupt", &format!("\"turnId\":\"{turn}\""), "{}")
}

fn answer_text(number: u32) -> String {
    format!("{{\"answer\":\"response {number}\"}}")
}

/// 턴 하나: 시작을 받고, 답 글과 끝 알림을 보낸다. 답은 `response N`이다.
fn turn(thread: &str, number: u32) -> String {
    let id = format!("turn-{number}");
    turn_start(thread, &id) + &agent_message(&answer_text(number)) + &turn_completed(&id)
}

// ---------------------------------------------------------------- 무대

struct Folder(PathBuf);

impl Folder {
    fn new(label: &str) -> Self {
        // 경로에 빈칸을 넣어 `.cmd` 감싸개의 따옴표 처리도 함께 본다.
        let folder = std::env::temp_dir().join(format!("grmh agent {} {label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        Folder(folder)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.file(name);
        std::fs::write(&file, text).expect("write temp file");
        file
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // 띄운 프로그램이 끝나야 그 작업 폴더를 지울 수 있다. 잠깐 되풀이한다.
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::remove_dir_all(&self.0).is_err() && self.0.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

const KINDS: &str = r#"{
    "turn": { "timeoutSeconds": 10 },
    "summary": { "conversation": "summary", "stateless": true, "timeoutSeconds": 10 }
}"#;

/// 가짜 게임, 가짜 Codex(`codex.cmd`), 설정 파일, 상태 폴더 한 벌.
struct Stage {
    folder: Folder,
    game: FakeGame,
    session_file: PathBuf,
    agent_file: PathBuf,
    state_root: PathBuf,
}

impl Stage {
    fn new(label: &str, script: &str) -> Stage {
        let folder = Folder::new(label);
        let script_file = folder.write("script.txt", script);
        let wrapper = format!("@\"{FAKE_AGENT}\" \"{}\" --log \"{}\" %*\r\n", script_file.display(), folder.file("received.log").display());
        let command = folder.write("codex.cmd", &wrapper);
        Stage::with_command(folder, &command)
    }

    fn with_command(folder: Folder, command: &Path) -> Stage {
        let settings = format!(
            "{{\"providers\":{{\"codex\":{{\"command\":{},\"model\":\"test-model\",\"disableMcpServers\":false,\"roleHistory\":true}}}},\"kinds\":{KINDS}}}",
            quote(&command.display().to_string())
        );
        Stage::with_settings(folder, &settings)
    }

    fn with_settings(folder: Folder, settings: &str) -> Stage {
        let game = FakeGame::start();
        let agent_file = folder.write("agent.json", settings);
        // 프로세스 번호 0은 "게임 프로세스를 보지 않는다"는 뜻이다.
        let session_file = folder.write("session.json", &game.descriptor(0));
        let state_root = folder.file("state");
        Stage { folder, game, session_file, agent_file, state_root }
    }

    fn start_agent(&self) -> Agent {
        let child = Command::new(HOST)
            .arg("agent")
            .arg("--session-file")
            .arg(&self.session_file)
            .arg("--agent-file")
            .arg(&self.agent_file)
            .arg("--state-root")
            .arg(&self.state_root)
            // Grok 세션이 이 PC의 진짜 Grok 홈을 고르지 않게 한다. 가짜 Grok 무대만 이 폴더를 만든다.
            .env("GAME_RUNTIME_GROK_SOURCE_HOME", self.folder.file(GROK_HOME))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the host");
        Agent { child: Some(child) }
    }

    /// 가짜 Codex가 받은 줄들.
    fn received(&self) -> String {
        std::fs::read_to_string(self.folder.file("received.log")).unwrap_or_default()
    }

    /// 가짜 Codex가 몇 번 인사를 받았는지(= 인사까지 간 실행 횟수).
    fn greetings(&self) -> usize {
        self.received().matches("\"method\":\"initialize\"").count()
    }

    /// 게임이 끝난 것처럼 세션 파일을 지운다.
    fn end_game(&self) {
        std::fs::remove_file(&self.session_file).expect("remove the session descriptor");
    }
}

/// 띄운 실행 파일.
struct Agent {
    child: Option<Child>,
}

struct Finished {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Agent {
    /// 스스로 끝나기를 기다린다.
    fn finish(mut self) -> Finished {
        let mut child = self.child.take().expect("running host");
        let deadline = Instant::now() + PATIENCE;
        while child.try_wait().expect("host status").is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let output = child.wait_with_output().expect("host output");
                panic!("the host did not exit. stderr:\n{}", String::from_utf8_lossy(&output.stderr));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output().expect("host output");
        Finished {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        }
    }

    /// 강제로 끝낸다(비정상 종료 흉내).
    fn kill(mut self) {
        let mut child = self.child.take().expect("running host");
        child.kill().expect("kill the host");
        let _ = child.wait();
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// 게임이 끝나게 하고 실행 파일이 0으로 끝나는지 본다.
fn end(stage: &Stage, agent: Agent) -> Finished {
    stage.end_game();
    let finished = agent.finish();
    assert_eq!(finished.code, 0, "{}", finished.stderr);
    assert_eq!(finished.stdout, "", "standard output must stay empty");
    assert!(finished.stderr.contains("agent: stopped: session descriptor removed"), "{}", finished.stderr);
    finished
}

// ---------------------------------------------------------------- 가짜 Grok

const GROK_HOME: &str = "grok home";
const GROK_PROMPT: &str = "Answer for the test game.";
const GROK_HELLO: &str = "log-args\nexpect \"method\":\"initialize\"\nsend {\"id\":{id},\"result\":{\"agentCapabilities\":{\"loadSession\":true}}}\n";

/// `grok inspect --json`의 답. 사용자 홈의 훅과 플러그인은 늘 하나씩 있다고 답한다(있어도 켠다).
/// `mcp_servers`에 무엇이 있으면 끼어드는 것이 있다는 뜻이다.
fn grok_inventory(mcp_servers: &str) -> String {
    let mut cells = Vec::new();
    for vendor in ["claude", "cursor"] {
        for surface in ["skills", "rules", "agents", "mcps", "hooks", "sessions"] {
            cells.push(format!("{{\"vendor\":\"{vendor}\",\"surface\":\"{surface}\",\"enabled\":false}}"));
        }
    }
    cells.push("{\"vendor\":\"codex\",\"surface\":\"sessions\",\"enabled\":false}".to_string());
    format!(
        "{{\"grokVersion\":\"1.0.46\",\"skills\":[],\"plugins\":[{{\"name\":\"user-plugin\",\"enabled\":true}}],\"hooks\":[{{\"event\":\"session_start\"}}],\"projectInstructions\":[],\"mcpServers\":[{mcp_servers}],\
         \"agents\":[],\"lspServers\":[],\"externalCompat\":{{\"cells\":[{}]}}}}",
        cells.join(",")
    )
}

fn grok_new_session(id: &str) -> String {
    reply("session/new", "", &format!("{{\"sessionId\":\"{id}\"}}"))
}

/// 프롬프트 하나: 받고, 답 글을 보내고, 끝났다고 답한다. 답은 `response N`이다.
fn grok_prompt(id: &str, number: u32) -> String {
    format!(
        "expect \"method\":\"session/prompt\" && \"sessionId\":\"{id}\"\n\
         send {{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"{id}\",\"update\":{{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"text\":{}}}}}}}}}\n\
         send {{\"id\":{{id}},\"result\":{{\"stopReason\":\"end_turn\"}}}}\n",
        quote(&answer_text(number))
    )
}

/// 가짜 Grok(`grok.cmd`)을 쓰는 무대. 진짜 Grok처럼 켜기 전 점검(`… inspect --json`)과
/// 켜 두는 실행(`… agent … stdio`)이 한 명령으로 들어오므로, 감싸개가 넷째 인자를 보고 대본을 가른다.
fn grok_stage(label: &str, script: &str, mcp_servers: &str) -> Stage {
    let folder = Folder::new(label);
    std::fs::create_dir_all(folder.file(GROK_HOME)).expect("grok home");
    let script_file = folder.write("script.txt", script);
    let inspect_file = folder.write("inspect.txt", &format!("log-args\nsend {}\n", grok_inventory(mcp_servers)));
    let wrapper = format!(
        "@echo off\r\nif \"%~4\"==\"inspect\" goto inspect\r\n\"{FAKE_AGENT}\" \"{}\" --log \"{}\" %*\r\nexit /b %errorlevel%\r\n\
         :inspect\r\n\"{FAKE_AGENT}\" \"{}\" --log \"{}\" %*\r\nexit /b %errorlevel%\r\n",
        script_file.display(),
        folder.file("received.log").display(),
        inspect_file.display(),
        folder.file("inspect.log").display(),
    );
    let command = folder.write("grok.cmd", &wrapper);
    let settings = format!(
        "{{\"providers\":{{\"grok\":{{\"command\":{},\"systemPrompt\":{}}}}},\
         \"kinds\":{{\"turn\":{{\"timeoutSeconds\":10}},\"note\":{{\"conversation\":\"notes\",\"timeoutSeconds\":10}}}}}}",
        quote(&command.display().to_string()),
        quote(GROK_PROMPT)
    );
    Stage::with_settings(folder, &settings)
}

/// `urllib.parse.quote(text, safe="")`. Grok이 대화 폴더 이름에 쓰는 방식이다.
fn percent_quote(text: &str) -> String {
    text.bytes()
        .map(|byte| if byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") })
        .collect()
}

impl Stage {
    fn grok_profile_file(&self) -> PathBuf {
        self.state_root.join("connection").join("grok-workspace").join("game-runtime-agent.md")
    }

    fn log_lines(&self, name: &str, start: &str) -> Vec<String> {
        std::fs::read_to_string(self.folder.file(name)).unwrap_or_default().lines().filter(|line| line.starts_with(start)).map(str::to_string).collect()
    }

    /// 진짜 Grok이 하는 일을 흉내 낸다: 받은 전용 실행 설정대로 대화를 돌렸다고 대화 폴더에 적어 둔다.
    /// 적는 내용은 실행 파일이 쓴 설정 파일에서 읽고, 폴더 자리는 점검 때 받은 작업 폴더(`--cwd`)에서 얻는다.
    fn write_grok_conversation_folders(&self, ids: &[&str]) {
        let profile = std::fs::read_to_string(self.grok_profile_file()).expect("profile file").replace("\r\n", "\n");
        let mut parts = profile.splitn(3, "---\n");
        let (_, header, body) = (parts.next(), parts.next().expect("profile header"), parts.next().expect("profile body"));
        let body = body.strip_suffix('\n').unwrap_or(body);
        let mut fields: Vec<String> = header
            .lines()
            .map(|line| {
                let (key, value) = line.split_once(": ").expect("profile line");
                format!("{}:{value}", quote(key))
            })
            .collect();
        fields.push(format!("\"promptBody\":{}", quote(body)));
        let summary = format!("{{\"agentProfile\":{{{}}}}}", fields.join(","));

        let inspected = parse(self.log_lines("inspect.log", "args ")[0].trim_start_matches("args "));
        let Json::List(arguments) = inspected else { panic!("inspect arguments") };
        let workspace = arguments[arguments.iter().position(|argument| argument.text() == "--cwd").expect("--cwd") + 1].text().to_string();
        for id in ids {
            let folder = self.folder.file(GROK_HOME).join("sessions").join(percent_quote(&workspace)).join(id);
            std::fs::create_dir_all(&folder).expect("conversation folder");
            std::fs::write(folder.join("tool_definitions.json"), "[]").expect("tool definitions");
            std::fs::write(folder.join("system_prompt.txt"), body).expect("system prompt");
            std::fs::write(folder.join("summary.json"), &summary).expect("summary");
        }
    }
}

// ---------------------------------------------------------------- 가짜 Antigravity

const AGY_PROMPT: &str = "Answer for the test game.";
const AGY_HELLO: &str = "log-args\nexpect \"method\":\"initialize\"\nsend {\"id\":{id},\"result\":{\"agentCapabilities\":{\"loadSession\":true}}}\n";
const AGY_DONE: &str = "send {\"id\":{id},\"result\":{\"stopReason\":\"end_turn\"}}\n";

/// 대화를 열거나 올린 답: 대화 ID와 지금 모델·추론량.
fn agy_session(id: &str, model: &str, effort: &str) -> String {
    format!(
        "{{\"sessionId\":\"{id}\",\"configOptions\":[{{\"id\":\"model\",\"currentValue\":\"{model}\"}},{{\"id\":\"thought_level\",\"currentValue\":\"{effort}\"}}]}}"
    )
}

/// 새 대화. 설정에 적은 모델(`test-agy`)과 추론량(`low`)으로 열린다.
fn agy_new(id: &str) -> String {
    reply("session/new", "", &agy_session(id, "test-agy", "low"))
}

fn agy_update(id: &str, body: &str) -> String {
    format!("send {{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"{id}\",\"update\":{{{body}}}}}}}\n")
}

fn agy_chunk(id: &str, text: &str) -> String {
    agy_update(id, &format!("\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"type\":\"text\",\"text\":{}}}", quote(text)))
}

fn agy_asked(id: &str, matching: &str) -> String {
    let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
    format!("expect \"method\":\"session/prompt\" && \"sessionId\":\"{id}\"{condition}\n")
}

/// 턴 하나: 받고, `response N`을 조각으로 보내고, 끝났다고 답한다.
fn agy_turn(id: &str, matching: &str, number: u32) -> String {
    agy_asked(id, matching) + &agy_chunk(id, &answer_text(number)) + AGY_DONE
}

/// 가짜 Antigravity(`agy.cmd`)를 쓰는 무대.
fn agy_stage(label: &str, script: &str) -> Stage {
    let folder = Folder::new(label);
    let script_file = folder.write("script.txt", script);
    let wrapper = format!("@\"{FAKE_AGENT}\" \"{}\" --log \"{}\" %*\r\n", script_file.display(), folder.file("received.log").display());
    let command = folder.write("agy.cmd", &wrapper);
    let settings = format!(
        "{{\"providers\":{{\"antigravity\":{{\"command\":{},\"model\":\"test-agy\",\"reasoningEffort\":\"low\",\"systemPrompt\":{}}}}},\
         \"kinds\":{{\"turn\":{{\"timeoutSeconds\":10}},\"note\":{{\"conversation\":\"notes\",\"timeoutSeconds\":10}},\
         \"summary\":{{\"conversation\":\"summary\",\"stateless\":true,\"timeoutSeconds\":10}}}}}}",
        quote(&command.display().to_string()),
        quote(AGY_PROMPT)
    );
    Stage::with_settings(folder, &settings)
}

impl Stage {
    /// 가짜 Antigravity가 받은 요청과 알림 가운데 이름이 `method`인 것들의 인자.
    fn agy_params(&self, method: &str) -> Vec<Json> {
        self.log_lines("received.log", "{").iter().map(|line| parse(line)).filter(|message| message.get("method").text() == method).map(|message| message.get("params").clone()).collect()
    }

    fn agy_hook_file(&self) -> PathBuf {
        self.state_root.join("connection").join("antigravity-workspace").join(".agents").join("hooks.json")
    }
}

// ---------------------------------------------------------------- 가짜 Claude

const CLAUDE_PROMPT: &str = "Answer for the test game.\nKeep it short.";
/// 도구와 MCP 서버가 꺼져 있다는 시작 알림의 조각.
const CLAUDE_OFF: &str = "\"tools\":[],\"mcp_servers\":[]";
const CLAUDE_EXPECT_INTERRUPT: &str = "expect \"type\":\"control_request\" && \"subtype\":\"interrupt\"\n";
const CLAUDE_ABORTED: &str = "send {\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"terminal_reason\":\"aborted_streaming\"}\n";

/// 턴 하나를 받는다. `matching`은 받은 줄에 들어 있어야 하는 조각이다.
fn claude_user(matching: &str) -> String {
    let condition = if matching.is_empty() { String::new() } else { format!(" && {matching}") };
    format!("expect \"type\":\"user\"{condition}\n")
}

/// 턴의 시작 알림. `listed`는 도구와 MCP 서버를 적은 조각이다.
fn claude_init(id: &str, listed: &str) -> String {
    format!("send {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"{id}\",\"model\":\"asked\",{listed}}}\n")
}

fn claude_delta(text: &str) -> String {
    format!("send {{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":{}}}}}}}\n", quote(text))
}

/// 답 글과 턴이 끝났다는 알림.
fn claude_said(text: &str) -> String {
    let text = quote(text);
    format!(
        "send {{\"type\":\"assistant\",\"message\":{{\"model\":\"claude-confirmed\",\"content\":[{{\"type\":\"text\",\"text\":{text}}}]}}}}\n\
         send {{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":{text},\"stop_reason\":\"end_turn\"}}\n"
    )
}

/// 턴 하나: 받고, 시작을 알리고, `response N`으로 답한다.
fn claude_turn(id: &str, matching: &str, number: u32) -> String {
    claude_user(matching) + &claude_init(id, CLAUDE_OFF) + &claude_said(&answer_text(number))
}

/// 한 번 켜서 턴들을 받고 꺼질 때까지 기다리는 대본.
fn claude_launch(turns: &str) -> String {
    format!("log-args\n{turns}{END}")
}

/// 가짜 Claude(`claude.cmd`)를 쓰는 무대. Claude는 대화마다 따로 켜지므로 대본은 켜지는 순서대로 `next-launch`로 나눈다.
fn claude_stage(label: &str, script: &str) -> Stage {
    let folder = Folder::new(label);
    let script_file = folder.write("script.txt", script);
    let wrapper = format!("@\"{FAKE_AGENT}\" \"{}\" --log \"{}\" %*\r\n", script_file.display(), folder.file("received.log").display());
    let command = folder.write("claude.cmd", &wrapper);
    let settings = format!(
        "{{\"providers\":{{\"claude\":{{\"command\":{},\"model\":\"test-claude\",\"systemPrompt\":{}}}}},\
         \"kinds\":{{\"turn\":{{\"timeoutSeconds\":10}},\"note\":{{\"conversation\":\"notes\",\"timeoutSeconds\":10}},\
         \"summary\":{{\"conversation\":\"summary\",\"stateless\":true,\"timeoutSeconds\":10}}}}}}",
        quote(&command.display().to_string()),
        quote(CLAUDE_PROMPT)
    );
    Stage::with_settings(folder, &settings)
}

impl Stage {
    /// 가짜 Claude가 켜질 때마다 받은 명령줄 인자.
    fn claude_launches(&self) -> Vec<Vec<String>> {
        self.log_lines("received.log", "args ")
            .iter()
            .map(|line| {
                let Json::List(arguments) = parse(line.trim_start_matches("args ")) else { panic!("arguments: {line}") };
                arguments.iter().map(|argument| argument.text().to_string()).collect()
            })
            .collect()
    }

    /// 가짜 Claude가 받은 프롬프트들.
    fn claude_prompts(&self) -> Vec<String> {
        self.log_lines("received.log", "{\"type\":\"user\"").iter().map(|line| parse(line).get("message").get("content").text().to_string()).collect()
    }
}

/// 인자 목록에 `name value`가 이어서 들어 있는지.
fn has_pair(arguments: &[String], name: &str, value: &str) -> bool {
    arguments.windows(2).any(|pair| pair[0] == name && pair[1] == value)
}

fn has(arguments: &[String], name: &str) -> bool {
    arguments.iter().any(|argument| argument == name)
}

// ---------------------------------------------------------------- 테스트

#[test]
fn grok_answers_only_after_proof_that_its_limits_hold() {
    let script = GROK_HELLO.to_string()
        + &grok_new_session("s1")
        + END
        + "next-launch\n"
        + GROK_HELLO
        + &grok_new_session("s1")
        + &grok_prompt("s1", 1)
        + &grok_new_session("s2")
        + &grok_prompt("s2", 2)
        + &grok_new_session("s3")
        + &grok_prompt("s3", 3)
        + END;
    let stage = grok_stage("grok", &script, "");
    let agent = stage.start_agent();

    // 1. 설정 파일에 `providers.grok`이 있으면 켠다. 그래도 Grok이 새 대화를 전용 설정대로 열었다는 기록이 없으면 요청을 보내지 않는다.
    stage.game.enqueue(request("req-1", "turn", "one"));
    stage.game.wait("the unverified failure", |board| board.failed.len() == 1);
    assert_eq!(stage.game.board().failed[0].1, "generation_failed");
    assert!(stage.grok_profile_file().is_file());
    assert_eq!(stage.log_lines("inspect.log", "args ").len(), 1);
    assert_eq!(stage.log_lines("received.log", "args ").len(), 1);
    assert!(!stage.received().contains("session/prompt") && !stage.received().contains("authenticate"), "{}", stage.received());

    // 2. 기록이 있으면 답을 받는다. 앞에서 확인하지 못한 대화는 저장하지 않았으므로 새로 연다.
    stage.write_grok_conversation_folders(&["s1", "s2", "s3"]);
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the answer", |board| board.submitted.len() == 1 || board.failed.len() == 2);
    {
        let board = stage.game.board();
        assert_eq!(board.failed.len(), 1, "{:?}\n{}", board.failed, stage.received());
        let (id, result, meta) = &board.submitted[0];
        assert_eq!((id.as_str(), result.as_str()), ("req-2", answer_text(1).as_str()));
        let meta = parse(meta);
        assert_eq!((meta.get("provider").text(), meta.get("conversation").text(), meta.get("sessionId").text()), ("grok", "primary", "s1"));
    }
    let prompt_line = stage.received().lines().find(|line| line.contains("\"method\":\"session/prompt\"")).expect("session/prompt").to_string();
    assert!(prompt_line.contains("two"), "{prompt_line}");

    // 3. 저장 범위가 바뀌면 Grok은 그대로 두고 대화만 바꾼다. 보조 대화도 같은 Grok에서 돈다.
    stage.game.enqueue(Queued { scope: "run-b".to_string(), ..request("req-3", "turn", "three") });
    stage.game.enqueue(Queued { scope: "run-b".to_string(), ..request("req-4", "note", "four") });
    stage.game.wait("three answers", |board| board.submitted.len() == 3);
    {
        let board = stage.game.board();
        assert_eq!(board.submitted[1].1, answer_text(2));
        assert_eq!(parse(&board.submitted[1].2).get("sessionId").text(), "s2");
        assert_eq!(board.submitted[2].1, answer_text(3));
        assert_eq!(parse(&board.submitted[2].2).get("conversation").text(), "notes");
        assert_eq!(board.failed.len(), 1);
    }
    assert_eq!(stage.log_lines("received.log", "args ").len(), 2, "the scope change must not start Grok again");
    assert!(stage.state_root.join("unscoped").join("provider_sessions.json").is_file());
    assert!(stage.state_root.join("scopes").join("run-b").join("provider_sessions.json").is_file());
    // 작업 폴더는 범위 폴더 밖에 하나만 있다.
    assert!(!stage.state_root.join("scopes").join("run-b").join("grok-workspace").exists());

    assert_eq!(stage.received().matches("\"method\":\"session/prompt\"").count(), 3);

    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=generation_failed ms="), "{}", finished.stderr);
    assert!(finished.stderr.contains("agent: request=req-2 kind=turn code=ok ms="), "{}", finished.stderr);
}

#[test]
fn grok_whose_settings_are_not_isolated_is_not_started() {
    let stage = grok_stage("grok mcp", &(GROK_HELLO.to_string() + END), "{\"name\":\"side-server\"}");
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty());
    assert_eq!(stage.game.board().failed[0].1, "generation_failed");
    // 점검은 돌았고, 켜 두는 실행은 없었다.
    assert_eq!(stage.log_lines("inspect.log", "args ").len(), 1);
    assert!(stage.received().is_empty(), "{}", stage.received());
    end(&stage, agent);
}

#[test]
fn claude_carries_requests_in_one_process_per_conversation() {
    let script = claude_launch(&(claude_user("") + &claude_init("s1", CLAUDE_OFF) + &claude_delta("{\"ans") + &claude_said(&answer_text(1)) + &claude_turn("s1", "two", 2)))
        + "next-launch\n"
        + &claude_launch(&claude_turn("n1", "three", 3))
        + "next-launch\n"
        + &claude_launch(&claude_turn("t1", "four", 4));
    let stage = claude_stage("claude", &script);
    let content = "문을 연다. \"누구세요?\" & 100%\n둘째 줄";
    let scoped = |queued: Queued| Queued { scope: "scenario_1/slot_2".to_string(), ..queued };
    stage.game.enqueue(scoped(request("req-1", "turn", content)));
    stage.game.enqueue(scoped(request("req-2", "turn", "two")));
    stage.game.enqueue(scoped(request("req-3", "note", "three")));
    stage.game.enqueue(scoped(request("req-4", "summary", "four")));
    let agent = stage.start_agent();
    stage.game.wait("four answers", |board| board.submitted.len() + board.failed.len() == 4);

    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}\n{}", board.failed, stage.received());
        let answers: Vec<(&str, &str)> = board.submitted.iter().map(|(id, result, _)| (id.as_str(), result.as_str())).collect();
        let expected = [answer_text(1), answer_text(2), answer_text(3), answer_text(4)];
        assert_eq!(answers, [("req-1", expected[0].as_str()), ("req-2", expected[1].as_str()), ("req-3", expected[2].as_str()), ("req-4", expected[3].as_str())]);
        let meta = parse(&board.submitted[0].2);
        assert_eq!(meta.get("provider").text(), "claude");
        assert_eq!(meta.get("conversation").text(), "primary");
        assert_eq!(meta.get("sessionId").text(), "s1");
        assert_eq!(meta.get("model").text(), "test-claude");
        assert_eq!(meta.get("confirmedModel").text(), "claude-confirmed");
        assert_eq!(parse(&board.submitted[2].2).get("conversation").text(), "notes");
        assert_eq!(parse(&board.submitted[3].2).get("conversation").text(), "summary");
        // 쓰는 중인 글은 본 대화만 게임에 넣는다.
        assert_eq!(board.progress, [("req-1".to_string(), "{\"ans".to_string())]);
        assert_eq!(board.wrong_tokens, 0);
    }

    // 요청 내용은 고치지 않고 보낸다. 끝에는 JSON으로 답하라는 한 줄만 붙인다.
    let prompts = stage.claude_prompts();
    assert_eq!(prompts.len(), 4);
    assert_eq!(prompts[0], format!("{content}\nReturn only a JSON object."));

    // 본 대화의 두 턴은 한 번 켠 Claude가 받고, 다른 대화는 따로 켠다. 켤 때마다 도구·MCP·훅·스킬을 끄는 인자를 준다.
    let launches = stage.claude_launches();
    assert_eq!(launches.len(), 3, "{launches:?}");
    for launch in &launches {
        assert!(has_pair(launch, "--tools", ""), "{launch:?}");
        assert!(has_pair(launch, "--permission-prompts", "none"), "{launch:?}");
        assert!(has_pair(launch, "--model", "test-claude"), "{launch:?}");
        for name in ["-p", "--strict-mcp-config", "--safe-mode", "--disable-slash-commands", "--system-prompt-file"] {
            assert!(has(launch, name), "{name}: {launch:?}");
        }
        assert!(!has(launch, "--resume"), "{launch:?}");
    }
    assert!(has(&launches[0], "--include-partial-messages") && !has(&launches[1], "--include-partial-messages"));
    assert!(!has(&launches[0], "--no-session-persistence") && !has(&launches[1], "--no-session-persistence"));
    // 한 번 쓰고 버리는 대화는 Claude가 저장하지 않게 켠다.
    assert!(has(&launches[2], "--no-session-persistence"));

    // 범위마다 따로 쓰는 폴더에 작업 폴더·지시문 파일·대화 기록이 생긴다. 지시문은 줄바꿈까지 그대로 적힌다.
    let scope = stage.state_root.join("scopes").join("scenario_1").join("slot_2");
    assert!(scope.join("claude-workspace").is_dir());
    assert_eq!(std::fs::read_to_string(scope.join("claude-system-prompt.txt")).expect("system prompt file"), CLAUDE_PROMPT);
    assert!(std::fs::read_to_string(scope.join("memory-stream").join("conversation.jsonl")).expect("conversation log").contains("response 1"));
    let stored = std::fs::read_to_string(scope.join("provider_sessions.json")).expect("stored conversations");
    assert!(stored.contains("\"s1\"") && !stored.contains("\"t1\""), "{stored}");

    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=ok ms="), "{}", finished.stderr);
    assert!(!finished.stderr.contains("문을") && !finished.stderr.contains("response 1"), "{}", finished.stderr);
}

#[test]
fn claude_conversation_is_resumed_after_the_host_is_started_again() {
    let script = claude_launch(&claude_turn("s1", "one", 1)) + "next-launch\n" + &claude_launch(&claude_turn("s1", "two", 2));
    let stage = claude_stage("claude resume", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the first answer", |board| board.submitted.len() == 1);
    agent.kill();

    stage.game.enqueue(request("req-2", "turn", "two"));
    let agent = stage.start_agent();
    stage.game.wait("the second answer", |board| board.submitted.len() + board.failed.len() == 2);
    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}", board.failed);
        assert_eq!(parse(&board.submitted[1].2).get("sessionId").text(), "s1");
    }
    let launches = stage.claude_launches();
    assert_eq!(launches.len(), 2);
    assert!(!has(&launches[0], "--resume") && has_pair(&launches[1], "--resume", "s1"), "{launches:?}");
    end(&stage, agent);
}

#[test]
fn claude_turn_is_interrupted_when_the_request_is_withdrawn() {
    let script = claude_launch(&(claude_user("one") + &claude_init("s1", CLAUDE_OFF) + CLAUDE_EXPECT_INTERRUPT + CLAUDE_ABORTED + &claude_turn("s1", "two", 2)));
    let stage = claude_stage("claude withdrawn", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    wait_until("the turn to start", || stage.received().contains("\"type\":\"user\""));
    let withdrawn = Instant::now();
    stage.game.withdraw("req-1");
    wait_until("the turn to be interrupted", || stage.received().contains("\"subtype\":\"interrupt\""));
    assert!(withdrawn.elapsed() < Duration::from_secs(5), "noticed after {:?}", withdrawn.elapsed());

    // 거둔 일에는 답도 실패도 넣지 않고, 다음 일은 켜 둔 Claude가 이어서 받는다.
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the next answer", |board| !board.submitted.is_empty() || !board.failed.is_empty());
    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}", board.failed);
        assert_eq!(board.submitted.len(), 1);
        assert_eq!(board.submitted[0].0, "req-2");
    }
    assert_eq!(stage.claude_launches().len(), 1);
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=closed ms="), "{}", finished.stderr);
}

#[test]
fn claude_that_is_not_signed_in_is_reported() {
    let refused = "send {\"type\":\"assistant\",\"error\":\"authentication_failed\",\"message\":{\"model\":\"<synthetic>\",\"content\":[{\"type\":\"text\",\"text\":\"Not logged in. Please run /login\"}]}}\n\
                   send {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"Not logged in. Please run /login\",\"stop_reason\":\"stop_sequence\"}\n";
    let stage = claude_stage("claude signed out", &claude_launch(&(claude_user("") + &claude_init("s1", CLAUDE_OFF) + refused)));
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty() || !board.submitted.is_empty());
    {
        let board = stage.game.board();
        assert!(board.submitted.is_empty());
        assert_eq!(board.failed[0].1, "provider_authentication_required");
    }
    // 답이 나온 적 없는 대화는 이어 갈 대화로 적지 않는다.
    let stored = std::fs::read_to_string(stage.state_root.join("unscoped").join("provider_sessions.json")).unwrap_or_default();
    assert!(!stored.contains("\"s1\""), "{stored}");
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("code=provider_authentication_required"), "{}", finished.stderr);
}

#[test]
fn claude_that_lists_a_tool_is_not_answered() {
    // 가짜는 답까지 보내려 하지만, 실행 파일은 시작 알림에서 도구를 보자마자 멈추라고 알린다.
    let script = claude_launch(&(claude_user("") + &claude_init("s1", "\"tools\":[\"Bash\"],\"mcp_servers\":[]") + CLAUDE_EXPECT_INTERRUPT + CLAUDE_ABORTED));
    let stage = claude_stage("claude tools", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty() || !board.submitted.is_empty());
    {
        let board = stage.game.board();
        assert!(board.submitted.is_empty());
        assert_eq!(board.failed[0].1, "generation_failed");
        assert!(board.failed[0].2.contains("tools and MCP servers are off"), "{}", board.failed[0].2);
    }
    end(&stage, agent);
}

#[test]
fn antigravity_carries_requests_in_one_process_and_denies_every_tool() {
    let script = AGY_HELLO.to_string()
        + &agy_new("a1")
        + &agy_asked("a1", "")
        + &agy_chunk("a1", "{\"ans")
        + &agy_chunk("a1", "wer\":\"response 1\"}")
        + AGY_DONE
        + &agy_turn("a1", "two", 2)
        + &agy_new("n1")
        + &agy_turn("n1", "three", 3)
        + &agy_new("t1")
        + &agy_turn("t1", "four", 4)
        + &reply("session/close", "\"sessionId\":\"t1\"", "{}")
        // 범위가 바뀌면 끄지 않고, 앞 범위의 보조 대화를 내린 뒤 그 범위의 새 대화를 연다.
        + &reply("session/close", "\"sessionId\":\"n1\"", "{}")
        + &agy_new("b1")
        + &agy_turn("b1", "five", 5)
        + END;
    let stage = agy_stage("agy", &script);
    let content = "문을 연다. \"누구세요?\" & 100%\n둘째 줄";
    let scoped = |queued: Queued, scope: &str| Queued { scope: scope.to_string(), ..queued };
    stage.game.enqueue(scoped(request("req-1", "turn", content), "scenario_1/slot_2"));
    stage.game.enqueue(scoped(request("req-2", "turn", "two"), "scenario_1/slot_2"));
    stage.game.enqueue(scoped(request("req-3", "note", "three"), "scenario_1/slot_2"));
    stage.game.enqueue(scoped(request("req-4", "summary", "four"), "scenario_1/slot_2"));
    stage.game.enqueue(scoped(request("req-5", "turn", "five"), "scenario_1/slot_3"));
    let agent = stage.start_agent();
    stage.game.wait("five answers", |board| board.submitted.len() + board.failed.len() == 5);

    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}\n{}", board.failed, stage.received());
        let answers: Vec<&str> = board.submitted.iter().map(|(_, result, _)| result.as_str()).collect();
        assert_eq!(answers, [answer_text(1), answer_text(2), answer_text(3), answer_text(4), answer_text(5)]);
        let meta = parse(&board.submitted[0].2);
        assert_eq!(meta.get("provider").text(), "antigravity");
        assert_eq!(meta.get("conversation").text(), "primary");
        assert_eq!(meta.get("sessionId").text(), "a1");
        assert_eq!(meta.get("model").text(), "test-agy");
        assert_eq!(meta.get("confirmedModel").text(), "test-agy");
        assert_eq!(meta.get("confirmedReasoningEffort").text(), "low");
        assert_eq!(parse(&board.submitted[2].2).get("conversation").text(), "notes");
        assert_eq!(parse(&board.submitted[3].2).get("conversation").text(), "summary");
        assert_eq!(parse(&board.submitted[4].2).get("sessionId").text(), "b1");
        // 쓰는 중인 글은 본 대화만 게임에 넣는다.
        assert_eq!(board.progress[0], ("req-1".to_string(), "{\"ans".to_string()));
        assert!(board.progress.iter().all(|(id, _)| id != "req-3" && id != "req-4"), "{:?}", board.progress);
        assert_eq!(board.wrong_tokens, 0);
    }

    // 한 번만 켰고, 받은 인자는 `acp` 하나다. 모델과 추론량은 이미 그 값이라 바꾸라고 하지 않았다.
    let launches = stage.log_lines("received.log", "args ");
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].ends_with(", \"acp\"]"), "{}", launches[0]);
    assert!(stage.agy_params("session/set_config_option").is_empty());

    // 범위가 함께 쓰는 작업 폴더에서 켰고, 그 폴더에는 모든 도구를 거절하는 훅 파일이 있다.
    let hooks = std::fs::read_to_string(stage.agy_hook_file()).expect("hook file");
    assert!(hooks.contains("\"PreToolUse\"") && hooks.contains("\"matcher\":\"*\"") && hooks.contains("deny"), "{hooks}");
    let workspace = stage.agy_hook_file().parent().and_then(Path::parent).expect("workspace").display().to_string();
    let opened = stage.agy_params("session/new");
    assert_eq!(opened.len(), 4);
    for params in &opened {
        assert_eq!(params.get("cwd").text(), workspace);
        assert_eq!(params.get("_meta").get("antigravity").get("systemPrompt").get("append").text(), AGY_PROMPT);
    }

    // 요청 내용은 고치지 않고 보낸다. 끝에는 JSON으로 답하라는 한 줄만 붙인다.
    let prompts = stage.agy_params("session/prompt");
    let Json::List(parts) = prompts[0].get("prompt") else { panic!("prompt: {:?}", prompts[0]) };
    assert_eq!(parts[0].get("text").text(), format!("{content}\nReturn only a JSON object."));

    // 이어 갈 대화는 범위마다 따로 적힌다. 보조 대화는 적지 않는다.
    let stored = |slot: &str| {
        std::fs::read_to_string(stage.state_root.join("scopes").join("scenario_1").join(slot).join("provider_sessions.json")).expect("stored conversations")
    };
    assert!(stored("slot_2").contains("\"a1\"") && !stored("slot_2").contains("\"n1\"") && !stored("slot_2").contains("\"t1\""), "{}", stored("slot_2"));
    assert!(stored("slot_3").contains("\"b1\""), "{}", stored("slot_3"));

    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=ok ms="), "{}", finished.stderr);
    assert!(!finished.stderr.contains("문을") && !finished.stderr.contains("response 1"), "{}", finished.stderr);
}

#[test]
fn antigravity_conversation_is_loaded_after_the_host_is_started_again() {
    // 다시 올린 대화는 모델과 추론량이 Antigravity의 기본으로 돌아가 있어서 다시 맞춘다.
    let script = AGY_HELLO.to_string()
        + &agy_new("a1")
        + &agy_turn("a1", "one", 1)
        + END
        + "next-launch\n"
        + AGY_HELLO
        + &reply("session/load", "\"sessionId\":\"a1\"", &agy_session("a1", "default-model", "high"))
        + &reply("session/set_config_option", "\"configId\":\"model\" && \"value\":\"test-agy\"", &agy_session("a1", "test-agy", "high"))
        + &reply("session/set_config_option", "\"configId\":\"thought_level\" && \"value\":\"low\"", &agy_session("a1", "test-agy", "low"))
        + &agy_turn("a1", "two", 2)
        + END;
    let stage = agy_stage("agy resume", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the first answer", |board| board.submitted.len() == 1);
    agent.kill();

    stage.game.enqueue(request("req-2", "turn", "two"));
    let agent = stage.start_agent();
    stage.game.wait("the second answer", |board| board.submitted.len() + board.failed.len() == 2);
    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}\n{}", board.failed, stage.received());
        let meta = parse(&board.submitted[1].2);
        assert_eq!((meta.get("sessionId").text(), meta.get("confirmedModel").text(), meta.get("confirmedReasoningEffort").text()), ("a1", "test-agy", "low"));
    }
    assert_eq!(stage.agy_params("session/new").len(), 1);
    assert_eq!(stage.agy_params("session/load")[0].get("_meta").get("antigravity").get("systemPrompt").get("append").text(), AGY_PROMPT);
    end(&stage, agent);
}

#[test]
fn antigravity_turn_is_cancelled_when_the_request_is_withdrawn() {
    let script = AGY_HELLO.to_string()
        + &agy_new("a1")
        + &agy_asked("a1", "one")
        + "expect \"method\":\"session/cancel\" && \"sessionId\":\"a1\"\n"
        + "send {\"id\":{id},\"result\":{\"stopReason\":\"cancelled\"}}\n"
        + &agy_turn("a1", "two", 2)
        + END;
    let stage = agy_stage("agy withdrawn", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    wait_until("the turn to start", || stage.received().contains("\"method\":\"session/prompt\""));
    let withdrawn = Instant::now();
    stage.game.withdraw("req-1");
    wait_until("the turn to be cancelled", || stage.received().contains("\"method\":\"session/cancel\""));
    assert!(withdrawn.elapsed() < Duration::from_secs(5), "noticed after {:?}", withdrawn.elapsed());

    // 거둔 일에는 답도 실패도 넣지 않고, 다음 일은 켜 둔 Antigravity가 같은 대화에서 이어서 받는다.
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the next answer", |board| !board.submitted.is_empty() || !board.failed.is_empty());
    {
        let board = stage.game.board();
        assert!(board.failed.is_empty(), "{:?}", board.failed);
        assert_eq!(board.submitted.len(), 1);
        assert_eq!(board.submitted[0].0, "req-2");
    }
    assert_eq!(stage.log_lines("received.log", "args ").len(), 1);
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=closed ms="), "{}", finished.stderr);
}

#[test]
fn antigravity_that_is_not_signed_in_is_reported() {
    let script = AGY_HELLO.to_string() + "expect \"method\":\"session/new\"\nsend {\"id\":{id},\"error\":{\"code\":-32000,\"message\":\"Authentication required\"}}\n" + END;
    let stage = agy_stage("agy signed out", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty() || !board.submitted.is_empty());
    {
        let board = stage.game.board();
        assert!(board.submitted.is_empty());
        assert_eq!(board.failed[0].1, "provider_authentication_required");
    }
    // 로그인은 대신 요청하지 않는다.
    assert!(!stage.received().contains("\"method\":\"authenticate\""));
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("code=provider_authentication_required"), "{}", finished.stderr);
}

#[test]
fn antigravity_that_ran_a_tool_is_not_answered() {
    // 가짜는 도구가 끝까지 돌았다고 알린다. 실행 파일은 그 턴을 멈추라고 알리고 답을 받지 않는다.
    let ran = |status: &str| agy_update("a1", &format!("\"sessionUpdate\":\"tool_call_update\",\"toolCallId\":\"call-1\",\"name\":\"read_file\",\"status\":\"{status}\""));
    let script = AGY_HELLO.to_string()
        + &agy_new("a1")
        + &agy_asked("a1", "")
        + &agy_update("a1", "\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"call-1\",\"name\":\"read_file\",\"status\":\"in_progress\"")
        + &ran("completed")
        + "expect \"method\":\"session/cancel\"\n"
        + END;
    let stage = agy_stage("agy tools", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty() || !board.submitted.is_empty());
    {
        let board = stage.game.board();
        assert!(board.submitted.is_empty());
        assert_eq!(board.failed[0].1, "generation_failed");
        assert!(board.failed[0].2.contains("ran a tool although tools are denied"), "{}", board.failed[0].2);
    }
    end(&stage, agent);
}

#[test]
fn one_request_is_carried_to_the_end() {
    let script = HELLO.to_string()
        + &thread("thr-1")
        + &turn_start("thr-1", "turn-1")
        + &delta("thr-1", "turn-1", "{\"ans")
        + &agent_message(&answer_text(1))
        + &turn_completed("turn-1")
        + END;
    let stage = Stage::new("one", &script);
    let content = "문을 연다. \"누구세요?\"\n둘째 줄";
    stage.game.enqueue(Queued { scope: "scenario_1/slot_2".to_string(), ..request("req-1", "turn", content) });
    let agent = stage.start_agent();
    stage.game.wait("the answer", |board| !board.submitted.is_empty());

    {
        let board = stage.game.board();
        let (id, result, meta) = &board.submitted[0];
        assert_eq!((id.as_str(), result.as_str()), ("req-1", "{\"answer\":\"response 1\"}"));
        let meta = parse(meta);
        assert_eq!(meta.get("provider").text(), "codex");
        assert_eq!(meta.get("conversation").text(), "primary");
        assert_eq!(meta.get("sessionId").text(), "thr-1");
        assert_eq!(meta.get("turnId").text(), "turn-1");
        assert_eq!(meta.get("model").text(), "test-model");
        assert_eq!(meta.get("confirmedModel").text(), "confirmed-model");
        assert!(board.queue.is_empty() && board.failed.is_empty());
        assert_eq!(board.progress, [("req-1".to_string(), "{\"ans".to_string())]);
        assert_eq!(board.wrong_tokens, 0);
    }

    // 요청 내용은 고치지 않고 그대로 보낸다. 안전장치는 턴마다 다시 적는다.
    let turn_line = stage.received().lines().find(|line| line.contains("\"method\":\"turn/start\"")).expect("turn/start").to_string();
    let sent = parse(&turn_line);
    assert_eq!(sent.get("params").get("input"), &Json::List(vec![parse(&format!("{{\"type\":\"text\",\"text\":{}}}", quote(content)))]));
    assert_eq!(sent.get("params").get("approvalPolicy").text(), "never");
    assert_eq!(sent.get("params").get("sandboxPolicy"), &parse("{\"type\":\"readOnly\",\"networkAccess\":false}"));
    assert_eq!(sent.get("params").get("model").text(), "test-model");
    let thread_line = stage.received().lines().find(|line| line.contains("\"method\":\"thread/start\"")).expect("thread/start").to_string();
    let opened = parse(&thread_line);
    assert_eq!(opened.get("params").get("sandbox").text(), "read-only");
    assert_eq!(opened.get("params").get("approvalPolicy").text(), "never");

    // 범위마다 따로 쓰는 폴더에 작업 폴더와 대화 기록이 생긴다.
    let scope = stage.state_root.join("scopes").join("scenario_1").join("slot_2");
    assert!(opened.get("params").get("cwd").text().ends_with("codex-workspace"));
    assert!(scope.join("codex-workspace").is_dir());
    assert!(std::fs::read_to_string(scope.join("memory-stream").join("conversation.jsonl")).expect("conversation log").contains("response 1"));

    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=ok ms="), "{}", finished.stderr);
    // 진단에는 요청 내용도 답도 적지 않는다.
    assert!(!finished.stderr.contains("문을") && !finished.stderr.contains("response 1"), "{}", finished.stderr);
}

#[test]
fn three_requests_use_one_provider_process() {
    let script = HELLO.to_string() + &thread("thr-1") + &turn("thr-1", 1) + &turn("thr-1", 2) + &turn("thr-1", 3) + END;
    let stage = Stage::new("three", &script);
    for number in 1..=3 {
        stage.game.enqueue(request(&format!("req-{number}"), "turn", &format!("turn {number}")));
    }
    let agent = stage.start_agent();
    stage.game.wait("three answers", |board| board.submitted.len() == 3);
    let answers: Vec<(String, String)> = stage.game.board().submitted.iter().map(|(id, result, _)| (id.clone(), result.clone())).collect();
    assert_eq!(
        answers,
        [("req-1".to_string(), answer_text(1)), ("req-2".to_string(), answer_text(2)), ("req-3".to_string(), answer_text(3))],
        "requests are answered oldest first"
    );
    assert_eq!(stage.greetings(), 1, "the provider CLI is started once and kept");
    // 범위가 없는 일은 `unscoped` 폴더를 쓴다.
    assert!(stage.state_root.join("unscoped").join("codex-workspace").is_dir());
    end(&stage, agent);
}

#[test]
fn stateless_conversation_opens_a_throwaway_thread() {
    let script = HELLO.to_string()
        + &thread("thr-1")
        + &reply("thread/start", "\"ephemeral\":true", "{\"thread\":{\"id\":\"side-1\"}}")
        + &turn("side-1", 1)
        + &reply("thread/unsubscribe", "\"threadId\":\"side-1\"", "{}")
        + END;
    let stage = Stage::new("stateless", &script);
    stage.game.enqueue(request("req-1", "summary", "summarize"));
    let agent = stage.start_agent();
    stage.game.wait("the answer", |board| !board.submitted.is_empty());
    let meta = parse(&stage.game.board().submitted[0].2);
    assert_eq!(meta.get("conversation").text(), "summary");
    assert_eq!(meta.get("turnId"), &Json::Null, "a side conversation does not move the conversation checkpoint");
    end(&stage, agent);
    assert!(stage.received().contains("thread/unsubscribe"));
}

#[test]
fn options_choose_the_model_and_seed_a_new_conversation() {
    let script = HELLO.to_string()
        + &thread("thr-1")
        + &turn("thr-1", 1)
        + &thread("thr-2")
        + &reply("thread/inject_items", "\"threadId\":\"thr-2\"", "{}")
        + &turn("thr-2", 2)
        + &reply("thread/unsubscribe", "\"threadId\":\"thr-1\"", "{}")
        + END;
    let stage = Stage::new("options", &script);
    stage.game.enqueue(Queued { options: r#"{"model":"other-model","reasoningEffort":"high"}"#.to_string(), ..request("req-1", "turn", "one") });
    stage
        .game
        .enqueue(Queued { options: r#"{"seedHistory":[{"role":"user","content":"earlier"}]}"#.to_string(), ..request("req-2", "turn", "two") });
    let agent = stage.start_agent();
    stage.game.wait("two answers", |board| board.submitted.len() == 2);
    {
        let board = stage.game.board();
        assert_eq!(parse(&board.submitted[0].2).get("model").text(), "other-model");
        assert_eq!(parse(&board.submitted[1].2).get("sessionId").text(), "thr-2");
    }
    let first_turn = stage.received().lines().find(|line| line.contains("\"method\":\"turn/start\"")).expect("turn/start").to_string();
    assert_eq!(parse(&first_turn).get("params").get("model").text(), "other-model");
    assert_eq!(parse(&first_turn).get("params").get("effort").text(), "high");
    end(&stage, agent);
}

#[test]
fn changed_scope_closes_the_conversation_and_opens_another() {
    let script = HELLO.to_string() + &thread("thr-a") + &turn("thr-a", 1) + END + "next-launch\n" + HELLO + &thread("thr-b") + &turn("thr-b", 2) + END;
    let stage = Stage::new("scope change", &script);
    stage.game.enqueue(Queued { scope: "run-a".to_string(), ..request("req-1", "turn", "one") });
    stage.game.enqueue(Queued { scope: "run-b".to_string(), ..request("req-2", "turn", "two") });
    let agent = stage.start_agent();
    stage.game.wait("two answers", |board| board.submitted.len() == 2);
    {
        let board = stage.game.board();
        assert_eq!(parse(&board.submitted[0].2).get("sessionId").text(), "thr-a");
        assert_eq!(parse(&board.submitted[1].2).get("sessionId").text(), "thr-b");
    }
    assert_eq!(stage.greetings(), 2);
    for scope in ["run-a", "run-b"] {
        assert!(stage.state_root.join("scopes").join(scope).join("provider_sessions.json").is_file(), "{scope}");
    }
    end(&stage, agent);
}

#[test]
fn withdrawn_request_stops_the_turn() {
    let script = HELLO.to_string() + &thread("thr-1") + &turn_start("thr-1", "turn-1") + &interrupted("turn-1") + &turn("thr-1", 2) + END;
    let stage = Stage::new("withdrawn", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    wait_until("the turn to start", || stage.received().contains("\"method\":\"turn/start\""));
    let withdrawn = Instant::now();
    stage.game.withdraw("req-1");
    wait_until("the turn to be interrupted", || stage.received().contains("\"method\":\"turn/interrupt\""));
    assert!(withdrawn.elapsed() < Duration::from_secs(5), "noticed after {:?}", withdrawn.elapsed());

    // 거둔 일에는 답도 실패도 넣지 않고, 다음 일은 같은 Codex로 이어서 처리한다.
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the next answer", |board| !board.submitted.is_empty());
    {
        let board = stage.game.board();
        assert_eq!(board.submitted.len(), 1);
        assert_eq!(board.submitted[0].0, "req-2");
        assert!(board.failed.is_empty(), "{:?}", board.failed);
        assert!(board.open_id_calls > 0);
    }
    assert_eq!(stage.greetings(), 1);
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-1 kind=turn code=closed ms="), "{}", finished.stderr);
}

#[test]
fn passed_deadline_stops_the_turn() {
    let script = HELLO.to_string() + &thread("thr-1") + &turn_start("thr-1", "turn-1") + &interrupted("turn-1") + END;
    let stage = Stage::new("deadline", &script);
    // 남은 시간에서 0.5초를 뺀 만큼만 기다린다. 가짜 게임은 스스로 닫지 않으므로 실행 파일이 닫는 것을 본다.
    stage.game.enqueue(Queued { deadline_unix_ms: unix_ms() + 2500, ..request("req-1", "turn", "slow") });
    let agent = stage.start_agent();
    let started = Instant::now();
    stage.game.wait("the failure", |board| !board.failed.is_empty());
    assert!(started.elapsed() < Duration::from_secs(8), "the 10 second kind timeout was used instead of the deadline");
    assert_eq!(stage.game.board().failed[0].1, "deadline_exceeded");
    wait_until("the turn to be interrupted", || stage.received().contains("\"method\":\"turn/interrupt\""));
    end(&stage, agent);
}

#[test]
fn provider_that_dies_is_reported_and_started_again() {
    let script = HELLO.to_string()
        + &thread("thr-1")
        + &turn_start("thr-1", "turn-1")
        + "exit 3\nnext-launch\n"
        + &interrupted("turn-1")
        + END
        + "next-launch\n"
        + HELLO
        + &resume("thr-1")
        + &turn("thr-1", 2)
        + END;
    let stage = Stage::new("died", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty());
    {
        let board = stage.game.board();
        assert_eq!((board.failed[0].0.as_str(), board.failed[0].1.as_str()), ("req-1", "generation_failed"));
        assert!(board.failed[0].2.contains("exited with code 3"), "{}", board.failed[0].2);
    }
    // 다음 일은 Codex를 다시 띄워 저장된 대화를 잇는다.
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the next answer", |board| !board.submitted.is_empty());
    assert_eq!(parse(&stage.game.board().submitted[0].2).get("sessionId").text(), "thr-1");
    assert!(stage.received().contains("\"method\":\"thread/resume\""));
    end(&stage, agent);
}

#[test]
fn provider_that_is_not_signed_in_is_reported() {
    let failed_turn = "send {\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"turn-1\",\"status\":\"failed\",\"error\":{\"message\":\"Not authenticated. Run codex login.\"}}}}\n";
    let script = HELLO.to_string() + &thread("thr-1") + &turn_start("thr-1", "turn-1") + failed_turn + END;
    let stage = Stage::new("signed out", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty());
    assert_eq!(stage.game.board().failed[0].1, "provider_authentication_required");
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("code=provider_authentication_required"), "{}", finished.stderr);
}

#[test]
fn provider_that_cannot_be_started_is_reported_and_the_host_keeps_running() {
    let folder = Folder::new("missing provider");
    let missing = folder.file("no such codex.cmd");
    let stage = Stage::with_command(folder, &missing);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the failure", |board| !board.failed.is_empty());
    assert_eq!(stage.game.board().failed[0].1, "connection_failed");
    stage.game.enqueue(request("req-2", "turn", "two"));
    stage.game.wait("the second failure", |board| board.failed.len() == 2);
    assert_eq!(stage.game.board().failed[1].1, "connection_failed");
    end(&stage, agent);
}

#[test]
fn approval_request_is_refused() {
    let script = HELLO.to_string()
        + &thread("thr-1")
        + &turn_start("thr-1", "turn-1")
        + "send {\"id\":\"srv-1\",\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"command\":\"del /s /q C:\\\\\"}}\n"
        + "expect \"id\":\"srv-1\" && \"decision\":\"decline\"\n"
        + "send {\"id\":\"srv-2\",\"method\":\"item/fileChange/requestApproval\",\"params\":{}}\n"
        + "expect \"id\":\"srv-2\" && \"decision\":\"decline\"\n"
        + &agent_message(&answer_text(1))
        + &turn_completed("turn-1")
        + END;
    let stage = Stage::new("approval", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    // 가짜 Codex는 거절이 아닌 답을 받으면 끝나 버린다. 답이 왔다는 것은 두 승인 요청이 모두 거절됐다는 뜻이다.
    stage.game.wait("the answer", |board| !board.submitted.is_empty() || !board.failed.is_empty());
    assert_eq!(stage.game.board().submitted.len(), 1, "{:?}", stage.game.board().failed);
    end(&stage, agent);
}

#[test]
fn wrong_requests_are_closed_without_starting_the_provider() {
    let stage = Stage::new("wrong requests", "exit 9\n");
    stage.game.enqueue(request("req-kind", "unlisted", "one"));
    stage.game.enqueue(Queued { options: r#"{"sandbox":"danger-full-access"}"#.to_string(), ..request("req-options", "turn", "two") });
    stage.game.enqueue(Queued { options: r#"{"model":"x\" --dangerously"}"#.to_string(), ..request("req-model", "turn", "three") });
    stage.game.enqueue(Queued { scope: "../outside".to_string(), ..request("req-scope", "turn", "four") });
    stage.game.enqueue(Queued { scope: "C:/outside".to_string(), ..request("req-drive", "turn", "five") });
    stage.game.enqueue(Queued { deadline_unix_ms: unix_ms() - 1000, ..request("req-late", "turn", "six") });
    let agent = stage.start_agent();
    stage.game.wait("six failures", |board| board.failed.len() == 6);
    let closed: Vec<(String, String)> = stage.game.board().failed.iter().map(|(id, code, _)| (id.clone(), code.clone())).collect();
    let expected = [
        ("req-kind", "kind_unknown"),
        ("req-options", "options_invalid"),
        ("req-model", "options_invalid"),
        ("req-scope", "scope_invalid"),
        ("req-drive", "scope_invalid"),
        ("req-late", "deadline_exceeded"),
    ];
    assert_eq!(closed, expected.map(|(id, code)| (id.to_string(), code.to_string())));
    assert!(stage.game.board().submitted.is_empty());

    // AI 프로그램을 띄우지 않았고, 상태 폴더에는 잠금 파일만 있다.
    assert!(!stage.folder.file("received.log").exists());
    let entries: Vec<String> =
        std::fs::read_dir(&stage.state_root).expect("state folder").map(|entry| entry.expect("entry").file_name().to_string_lossy().to_string()).collect();
    assert_eq!(entries, ["agent.lock"]);
    assert!(!stage.folder.file("outside").exists());
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("agent: request=req-scope kind=turn code=scope_invalid ms="), "{}", finished.stderr);
}

#[test]
fn answer_is_sent_again_instead_of_made_again_when_the_game_was_unreachable() {
    // 대본에는 턴이 하나뿐이다. 같은 일을 다시 만들려 하면 가짜 Codex가 받지 못해 실패로 끝난다.
    let script = HELLO.to_string() + &thread("thr-1") + &turn("thr-1", 1) + END;
    let stage = Stage::new("resend", &script);
    stage.game.board().drop_submits = 2;
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the answer", |board| !board.submitted.is_empty() || !board.failed.is_empty());
    {
        let board = stage.game.board();
        assert_eq!(board.submitted.len(), 1, "{:?}", board.failed);
        assert_eq!(board.submitted[0].1, answer_text(1));
        assert_eq!(board.submit_attempts, 3);
    }
    assert_eq!(stage.received().matches("\"method\":\"turn/start\"").count(), 1);
    let finished = end(&stage, agent);
    assert!(finished.stderr.contains("code=report_pending"), "{}", finished.stderr);
}

#[test]
fn second_agent_for_the_same_state_folder_exits() {
    let stage = Stage::new("lock", "exit 9\n");
    let first = stage.start_agent();
    stage.game.wait("the first agent to attach", |board| board.pending_calls > 0);
    let calls_before = stage.game.board().pending_calls;

    // 둘째는 게임에 말을 걸기 전에 끝난다. 없는 세션 파일을 줘도 기다리지 않고 3으로 끝나는 것으로 확인한다.
    let second = Command::new(HOST)
        .arg("agent")
        .arg("--session-file")
        .arg(stage.folder.file("no-such-session.json"))
        .arg("--agent-file")
        .arg(&stage.agent_file)
        .arg("--state-root")
        .arg(&stage.state_root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the second host");
    let started = Instant::now();
    let finished = Agent { child: Some(second) }.finish();
    assert_eq!(finished.code, 3, "{}", finished.stderr);
    assert!(finished.stderr.contains("another agent is already running"), "{}", finished.stderr);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(stage.game.board().pending_calls >= calls_before);
    end(&stage, first);

    // 첫째가 끝나면 잠금이 풀려 다시 띄울 수 있다.
    std::fs::write(&stage.session_file, stage.game.descriptor(0)).expect("write the session descriptor");
    let again = stage.start_agent();
    let calls = stage.game.board().pending_calls;
    stage.game.wait("the new agent to attach", |board| board.pending_calls > calls);
    end(&stage, again);
}

#[test]
fn agent_exits_when_the_session_is_replaced() {
    let script = HELLO.to_string() + &thread("thr-1") + &turn("thr-1", 1) + END;
    let stage = Stage::new("replaced", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    stage.game.wait("the answer", |board| !board.submitted.is_empty());
    // 편집기에서 플레이를 멈췄다 다시 켜면 세션 파일이 새 세션의 것으로 바뀐다.
    let other_game = FakeGame::start();
    std::fs::write(&stage.session_file, other_game.descriptor(0)).expect("replace the session descriptor");
    let finished = agent.finish();
    assert_eq!(finished.code, 0, "{}", finished.stderr);
    assert!(finished.stderr.contains("agent: stopped: session descriptor replaced"), "{}", finished.stderr);
    // 새 세션으로 따라가지 않는다.
    assert_eq!(other_game.board().pending_calls, 0);
    // 끝나면서 Codex의 입력을 닫아 Codex도 끝난다. 그래야 작업 폴더를 지울 수 있다.
    let workspace = stage.state_root.join("unscoped").join("codex-workspace");
    wait_until("the provider CLI to exit", || std::fs::remove_dir(&workspace).is_ok() || !workspace.exists());
}

#[test]
fn agent_exits_when_the_game_process_ends() {
    let stage = Stage::new("game process", "exit 9\n");
    // 게임 프로세스 노릇을 하는 프로그램. 입력이 닫힐 때까지 살아 있다.
    let game_script = stage.folder.write("game-process.txt", "wait-eof\n");
    let mut game_process = Command::new(FAKE_AGENT).arg(&game_script).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().expect("game process");
    std::fs::write(&stage.session_file, stage.game.descriptor(game_process.id())).expect("write the session descriptor");
    let agent = stage.start_agent();
    stage.game.wait("the agent to attach", |board| board.pending_calls > 1);

    // 게임이 세션 파일을 남긴 채 죽은 경우.
    game_process.kill().expect("end the game process");
    game_process.wait().expect("game process status");
    let finished = agent.finish();
    assert_eq!(finished.code, 0, "{}", finished.stderr);
    assert!(finished.stderr.contains("agent: stopped: game process ended"), "{}", finished.stderr);
    assert!(stage.session_file.exists());
}

#[test]
fn provider_ends_when_the_host_is_killed() {
    // 가짜 Codex는 턴을 받은 뒤 입력을 읽지 않고 오래 잔다. 입력이 닫혀도 스스로 끝나지 않는다.
    let script = HELLO.to_string() + &thread("thr-1") + &turn_start("thr-1", "turn-1") + "sleep 120000\n";
    let stage = Stage::new("killed", &script);
    stage.game.enqueue(request("req-1", "turn", "one"));
    let agent = stage.start_agent();
    wait_until("the turn to start", || stage.received().contains("\"method\":\"turn/start\""));
    let workspace = stage.state_root.join("unscoped").join("codex-workspace");
    // 살아 있는 프로그램의 작업 폴더는 지울 수 없다.
    assert!(std::fs::remove_dir(&workspace).is_err(), "the provider CLI is not running in its workspace");

    agent.kill();
    // 실행 파일이 죽으면 운영체제가 띄운 프로그램을 함께 끝낸다. 끝나야 작업 폴더가 지워진다.
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::remove_dir(&workspace).is_err() {
        assert!(Instant::now() < deadline, "the provider CLI outlived the host");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn wrong_settings_stop_the_start() {
    let stage = Stage::new("settings", "exit 9\n");
    let cases = [
        ("{\"providers\":{\"codex\":{\"model\":\"m\",\"sandbox\":\"off\"}},\"kinds\":{\"turn\":{}}}", "unknown name: sandbox"),
        ("{\"providers\":{\"codex\":{}},\"kinds\":{\"turn\":{}}}", "providers.codex.model is required"),
        ("not json", "not valid JSON"),
        ("{\"providers\":{\"claude\":{}},\"kinds\":{\"turn\":{}}}", "providers.claude.model is required"),
        ("{\"providers\":{\"antigravity\":{}},\"kinds\":{\"turn\":{}}}", "providers.antigravity.model is required"),
        (
            "{\"providers\":{\"grok\":{}},\"kinds\":{\"summary\":{\"conversation\":\"summary\",\"stateless\":true}}}",
            "not available for the grok provider",
        ),
    ];
    for (text, expected) in cases {
        std::fs::write(&stage.agent_file, text).expect("write settings");
        let finished = stage.start_agent().finish();
        assert_eq!(finished.code, 1, "{}", finished.stderr);
        assert!(finished.stderr.contains("could not start") && finished.stderr.contains(expected), "{}", finished.stderr);
        assert_eq!(finished.stdout, "");
    }
    std::fs::remove_file(&stage.agent_file).expect("remove settings");
    let finished = stage.start_agent().finish();
    assert_eq!(finished.code, 1, "{}", finished.stderr);
    // 설정이 틀리면 게임에 말을 걸지 않고 상태 폴더도 만들지 않는다.
    assert_eq!(stage.game.board().pending_calls, 0);
    assert!(!stage.state_root.exists());
}

#[test]
fn wrong_token_in_the_descriptor_never_reaches_the_queue() {
    let stage = Stage::new("token", "exit 9\n");
    stage.game.enqueue(request("req-1", "turn", "one"));
    std::fs::write(&stage.session_file, stage.game.descriptor(0).replace(TOKEN, "some-other-token")).expect("write the session descriptor");
    let agent = stage.start_agent();
    stage.game.wait("a refused call", |board| board.wrong_tokens > 1);
    {
        let board = stage.game.board();
        assert_eq!(board.pending_calls, 0);
        assert_eq!(board.queue.len(), 1);
    }
    end(&stage, agent);
}

#[test]
fn arguments_are_checked() {
    let run = |arguments: &[&str]| {
        let output = Command::new(HOST).arg("agent").args(arguments).stdin(Stdio::null()).output().expect("run the host");
        (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    let (code, stdout, stderr) = run(&[]);
    assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
    assert!(stderr.contains("usage: game-runtime-mcp-host agent") && stderr.contains("required: --session-file"), "{stderr}");
    let (code, stdout, stderr) = run(&["--session-file", "s", "--agent-file", "a", "--state-root", "r", "--tools-file", "t"]);
    assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
    assert!(stderr.contains("unrecognized arguments: --tools-file"), "{stderr}");
    let (code, stdout, stderr) = run(&["--help"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains("--state-root STATE_ROOT"), "{stderr}");
}

/// 게임 쪽 구성 요소(`GameRuntimeAgentHost`)가 이 exe에 넘기는 인자와 기다리는 줄이 exe의 것과 같은지 본다.
#[test]
fn unity_component_uses_the_arguments_and_the_line_the_host_has() {
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/unity/Runtime/GameRuntimeAgentHost.cs"))
        .expect("read the Unity component");
    for passed in ["\" agent --session-file \"", "\" --agent-file \"", "\" --state-root \"", "\"agent: attached\""] {
        assert!(source.contains(passed), "the Unity component no longer has {passed}");
    }

    // 그 인자 그대로 띄웠을 때 exe가 그 줄을 내는지는 여기서 확인한다.
    let stage = Stage::new("unity line", &(HELLO.to_string() + END));
    let agent = stage.start_agent();
    stage.game.wait("the first poll", |board| board.pending_calls > 0);
    let finished = end(&stage, agent);
    assert!(finished.stderr.lines().any(|line| line == "agent: attached"), "{}", finished.stderr);
}

#[test]
fn without_the_agent_word_the_host_is_the_mcp_proxy_as_before() {
    // `agent`가 첫 인자가 아니면 전과 같은 인자 해석으로 간다.
    let output =
        Command::new(HOST).args(["--session-file", "s.json", "--tools-file", "t.json", "agent"]).stdin(Stdio::null()).output().expect("run the host");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error: unrecognized arguments"), "{stderr}");
    assert!(stderr.starts_with("usage: game-runtime-mcp-host [-h]"), "{stderr}");
}
