//! 자료 파일(`data/frozen_cases.txt`)의 사례를 실행 파일에 그대로 다시 하고, 기록을 굳힌 답과 같은 글자로 만든다.
//!
//! `tests/parity/`의 `harness.py`와 `collect.py`를 옮긴 것이다. 자료 파일은 `tests/parity/dump_cases.py`가 쓴다.
//!
//! # 자료 파일의 모양
//!
//! 한 줄이 한 가지 일이고 칸은 탭으로 나뉜다. `#`로 시작하는 줄은 설명이다. 위에서 아래로 차례대로 한다.
//!
//! | 줄 | 뜻 |
//! |---|---|
//! | `port 이름 번호` | 가짜 게임이 듣는 포트. `dead`는 아무도 듣지 않아야 하는 포트다 |
//! | `boundary 사례 0또는1 이름들 바이트…` | 경계 사례의 답에 들어 있어야 하는 바이트와, 요청을 받아야 하는 가짜 게임(`-`는 없음). 1이면 실행되지 않아도 된다 |
//! | `reset` | 가짜 게임을 모두 처음 상태로 돌린다 |
//! | `reply 이름 bytes/stall/reset 바이트` | 그 가짜 게임이 다음부터 할 답 |
//! | `pause 이름`, `resume 이름` | 듣기를 멈춘다, 다시 듣는다 |
//! | `mkdir 경로`, `rm 경로`, `rmdir 경로` | 폴더 만들기, 파일 지우기, 폴더(또는 정션) 지우기 |
//! | `write 경로 순번또는- 바이트` | 파일 쓰기. 순번이 있으면 수정 시각을 그 순번으로 맞춘다 |
//! | `mtime 경로 순번` | 수정 시각만 맞춘다 |
//! | `junction 경로 가리키는경로` | 정션 만들기 |
//! | `host 번호 폴더 인자수 인자… 이름=값…` | 실행 파일 하나를 띄워 둔다 |
//! | `exchange 사례 번호 초 바이트` | 띄워 둔 실행 파일에 넣고, 나온 줄과 가짜 게임이 받은 요청을 기록한다 |
//! | `runexit 사례 full/exit 넣을바이트 폴더 인자수 인자… 이름=값…` | 띄워서 넣고 끝날 때까지 기다린다. `exit`면 종료 코드만 기록한다 |
//! | `close` | 띄워 둔 실행 파일을 모두 닫는다 |
//!
//! 경로는 작업 폴더 기준이고 `/`로 나눈다. `.`은 작업 폴더다.
//!
//! # 바이트를 적는 법
//!
//! 보이는 ASCII 글자는 그대로 적고 나머지는 아래처럼 적는다.
//!
//! | 표기 | 뜻 |
//! |---|---|
//! | `\\` | 역슬래시 |
//! | `\xNN` | 그 바이트 |
//! | `\e` | 빈 값 |
//! | `\*N{…}` | 괄호 안의 바이트를 N번 되풀이 |
//! | `\w`, `\W`, `\d` | 작업 폴더 경로(`\`로 나눔, `/`로 나눔, `\\`로 나눔) |
//! | `\p` | 저장소 폴더 경로 |

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::fake_game::{require_closed_port, FakeGame, Reply, Request};

/// 다른 실행 파일을 검사하려면 이 환경 변수에 경로를 준다. 없으면 방금 빌드한 것을 쓴다.
const EXE_ENV: &str = "GAME_RUNTIME_MCP_HOST_EXE";
/// 수정 시각을 고정해 실행할 때마다 같은 파일 상태를 보게 한다.
const BASE_MTIME_NS: u64 = 1_700_000_000_000_000_000;
/// 이보다 긴 기록은 굳혀 둔 답 파일에 길이와 SHA-256만 적혀 있다.
const LONG_RECORD: usize = 20000;
const PROXY_VARIABLES: [&str; 5] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "FTP_PROXY"];

// ---------------------------------------------------------------- 파이썬 값 모양의 기록

/// 기록 하나. 굳힌 답이 파이썬 `repr()` 글자라서 같은 모양으로 적는다.
#[derive(Clone, Debug)]
pub enum Py {
    Int(u64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<Py>),
    Pair(Box<(Py, Py)>),
    Dict(Vec<(String, Py)>),
}

impl Py {
    pub fn repr(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Py::Int(number) => out.push_str(&number.to_string()),
            // 이름과 `timeout`뿐이라 따옴표나 역슬래시가 들어가지 않는다.
            Py::Text(text) => {
                out.push('\'');
                out.push_str(text);
                out.push('\'');
            }
            Py::Bytes(bytes) => bytes_repr(bytes, out),
            Py::List(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Py::Pair(pair) => {
                out.push('(');
                pair.0.write(out);
                out.push_str(", ");
                pair.1.write(out);
                out.push(')');
            }
            Py::Dict(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    out.push('\'');
                    out.push_str(key);
                    out.push_str("': ");
                    value.write(out);
                }
                out.push('}');
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Py> {
        match self {
            Py::Dict(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    /// 실행 파일이 stdout에 쓴 바이트 전부.
    pub fn stdout(&self) -> Vec<u8> {
        match self.get("stdout") {
            Some(Py::Bytes(bytes)) => bytes.clone(),
            Some(Py::List(lines)) => lines.iter().flat_map(|line| if let Py::Bytes(bytes) = line { bytes.clone() } else { Vec::new() }).collect(),
            _ => Vec::new(),
        }
    }
}

/// 파이썬 `repr(bytes)`.
pub fn bytes_repr(bytes: &[u8], out: &mut String) {
    let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') { b'"' } else { b'\'' };
    out.reserve(bytes.len() + 3);
    out.push('b');
    out.push(quote as char);
    for &byte in bytes {
        match byte {
            _ if byte == quote || byte == b'\\' => {
                out.push('\\');
                out.push(byte as char);
            }
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            0x20..=0x7e => out.push(byte as char),
            _ => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.push_str("\\x");
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 15) as usize] as char);
            }
        }
    }
    out.push(quote as char);
}

/// 구현 이름이 들어가는 User-Agent 값만 가린 요청. 나머지는 바이트 그대로 견준다.
fn comparable(request: &Request) -> Py {
    match request {
        Request::Incomplete(data) => Py::Dict(vec![("incomplete".into(), Py::Bytes(data.clone()))]),
        Request::Whole { line, headers, body } => {
            let headers = headers
                .iter()
                .map(|(name, value)| {
                    let shown = if name.eq_ignore_ascii_case(b"user-agent") { b"<user-agent>".to_vec() } else { value.clone() };
                    Py::Pair(Box::new((Py::Bytes(name.clone()), Py::Bytes(shown))))
                })
                .collect();
            Py::Dict(vec![("line".into(), Py::Bytes(line.clone())), ("headers".into(), Py::List(headers)), ("body".into(), Py::Bytes(body.clone()))])
        }
    }
}

// ---------------------------------------------------------------- 굳힌 답과 견줄 글자

/// SHA-256을 16진 글자로.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74,
        0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d,
        0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e,
        0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5,
        0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut state: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (index, word) in block.chunks_exact(4).enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7) ^ w[index - 15].rotate_right(18) ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17) ^ w[index - 2].rotate_right(19) ^ (w[index - 2] >> 10);
            w[index] = w[index - 16].wrapping_add(s0).wrapping_add(w[index - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let first = h.wrapping_add(s1).wrapping_add(choose).wrapping_add(K[index]).wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// 작업 폴더 경로를 `<WORK>`로 바꾼다. 구분자가 `\`든 `/`든, 몇 겹이든 같은 경로로 보고 대소문자는 가리지 않는다.
fn replace_work(text: &str, parts: &[String]) -> String {
    let bytes = text.as_bytes();
    let matched_end = |start: usize| -> Option<usize> {
        let mut at = start;
        for (index, part) in parts.iter().enumerate() {
            let end = at + part.len();
            if end > bytes.len() || !bytes[at..end].eq_ignore_ascii_case(part.as_bytes()) {
                return None;
            }
            at = end;
            if index + 1 < parts.len() {
                let separators = bytes[at..].iter().take_while(|byte| matches!(byte, b'\\' | b'/')).count();
                if separators == 0 {
                    return None;
                }
                at += separators;
            }
        }
        Some(at)
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match matched_end(at) {
            Some(end) => {
                out.extend_from_slice(b"<WORK>");
                at = end;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).expect("only ASCII runs are replaced")
}

/// Windows가 지어 주는 오류 문장은 표시 언어에 따라 다르다. 번호까지만 남긴다.
fn replace_os_messages(text: &str) -> String {
    const MARK: &str = "[WinError ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let after = &rest[at + MARK.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || !after[digits..].starts_with("] ") {
            out.push_str(&rest[..at + MARK.len()]);
            rest = after;
            continue;
        }
        let kept = at + MARK.len() + digits + 2;
        out.push_str(&rest[..kept]);
        out.push_str("<OS message>");
        let tail = &rest[kept..];
        rest = &tail[tail.find(['>', '"', '\'', ':']).unwrap_or(tail.len())..];
    }
    out.push_str(rest);
    out
}

/// 기록의 `repr()` 글자를 굳힌 답과 견줄 글자로 바꾼다.
pub fn freeze(repr: &str, work_parts: &[String]) -> String {
    let text = replace_os_messages(&replace_work(repr, work_parts));
    let length = text.chars().count();
    if length > LONG_RECORD {
        return format!("<{length} characters, sha256 {}>", sha256_hex(text.as_bytes()));
    }
    text
}

// ---------------------------------------------------------------- 자료 읽기

struct Places {
    work: String,
    work_slashes: String,
    work_doubled: String,
    repo: String,
}

fn decode(text: &str, places: &Places) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        match bytes[at + 1] {
            b'\\' => {
                out.push(b'\\');
                at += 2;
            }
            b'x' => {
                out.push(u8::from_str_radix(&text[at + 2..at + 4], 16).expect("two hex digits"));
                at += 4;
            }
            b'e' => at += 2,
            b'*' => {
                let brace = at + text[at..].find('{').expect("a repeat has an opening brace");
                let end = brace + text[brace..].find('}').expect("a repeat has a closing brace");
                let count: usize = text[at + 2..brace].parse().expect("a repeat count");
                let unit = decode(&text[brace + 1..end], places);
                if unit.len() == 1 {
                    out.resize(out.len() + count, unit[0]);
                } else {
                    out.reserve(unit.len() * count);
                    for _ in 0..count {
                        out.extend_from_slice(&unit);
                    }
                }
                at = end + 1;
            }
            place => {
                let value = match place {
                    b'w' => &places.work,
                    b'W' => &places.work_slashes,
                    b'd' => &places.work_doubled,
                    b'p' => &places.repo,
                    other => panic!("unknown escape \\{} in the case data", other as char),
                };
                out.extend_from_slice(value.as_bytes());
                at += 2;
            }
        }
    }
    out
}

fn decode_text(text: &str, places: &Places) -> String {
    String::from_utf8(decode(text, places)).expect("names, arguments and variables in the case data are UTF-8")
}

// ---------------------------------------------------------------- 실행 파일 띄우기

fn executable() -> PathBuf {
    match std::env::var_os(EXE_ENV) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(env!("CARGO_BIN_EXE_game-runtime-mcp-host")),
    }
}

/// 실행 파일 설정용 환경 변수와 프록시 환경 변수를 지운 환경에서 띄울 명령.
pub fn command(args: &[String], folder: &Path, variables: &[(String, String)]) -> Command {
    let mut command = Command::new(executable());
    command.args(args).current_dir(folder);
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("GAME_RUNTIME_") || PROXY_VARIABLES.contains(&upper.as_str()) {
            command.env_remove(&name);
        }
    }
    for (name, value) in variables {
        command.env(name, value);
    }
    command
}

/// 끝날 때까지 기다려 종료 코드를 돌려준다. 그 안에 끝나지 않으면 None.
fn wait(child: &mut Child, patience: Duration) -> Option<u32> {
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait().expect("the host process can be waited for") {
            // 파이썬처럼 부호 없는 수로 적는다.
            Some(status) => return Some(status.code().unwrap_or(0) as u32),
            None if Instant::now() >= deadline => return None,
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// 띄워 둔 실행 파일 하나. 줄을 넣고 답 줄을 받는다.
pub struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Option<Vec<u8>>>,
    readers: Vec<JoinHandle<()>>,
    sequence: u32,
}

impl Host {
    pub fn start(mut command: Command) -> Host {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("the host executable starts");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let (sender, lines) = mpsc::channel();
        let out = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line) {
                    Ok(count) if count > 0 => {
                        if sender.send(Some(line)).is_err() {
                            return;
                        }
                    }
                    _ => {
                        let _ = sender.send(None);
                        return;
                    }
                }
            }
        });
        let err = std::thread::spawn(move || {
            let _ = stderr.read_to_end(&mut Vec::new());
        });
        Host { child, stdin, lines, readers: vec![out, err], sequence: 0 }
    }

    /// data를 넣고, 바로 뒤에 넣은 끝 표시의 답이 나오기 전까지 나온 줄을 돌려준다.
    ///
    /// 답이 없는 입력과 답이 여러 줄인 입력도 같은 방식으로 받는다. 실행 파일이 끝나면 `<<exit N>>`,
    /// 제한 시간 안에 끝 표시가 안 나오면 `<<timeout>>`을 덧붙인다.
    pub fn exchange(&mut self, data: &[u8], patience: Duration) -> Vec<Vec<u8>> {
        self.sequence += 1;
        let marker = format!("__end_{}__", self.sequence);
        let needle = format!("\"id\":\"{marker}\"");
        let mut input = data.to_vec();
        input.extend_from_slice(format!("{{\"jsonrpc\":\"2.0\",\"id\":\"{marker}\",\"method\":\"ping\"}}\n").as_bytes());
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.write_all(&input).and_then(|()| stdin.flush());
        }
        let mut collected = Vec::new();
        loop {
            match self.lines.recv_timeout(patience) {
                Err(RecvTimeoutError::Timeout) => {
                    collected.push(b"<<timeout>>".to_vec());
                    let _ = self.child.kill();
                    return collected;
                }
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    let code = wait(&mut self.child, Duration::from_secs(30)).expect("the host exits after closing stdout");
                    collected.push(format!("<<exit {code}>>").into_bytes());
                    return collected;
                }
                Ok(Some(line)) if contains(&line, needle.as_bytes()) => return collected,
                Ok(Some(line)) => collected.push(line),
            }
        }
    }

    pub fn close(mut self) {
        drop(self.stdin.take());
        if wait(&mut self.child, Duration::from_secs(30)).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // 테스트가 중간에 실패해도 실행 파일이 남지 않게 한다. 이미 끝났으면 아무 일도 없다.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 띄워서 stdin을 다 넣고 끝날 때까지 기다린다. (종료 코드, stdout)을 돌려준다.
fn run_to_exit(mut command: Command, input: Vec<u8>) -> (Py, Vec<u8>) {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("the host executable starts");
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let reader = std::thread::spawn(move || {
        let mut written = Vec::new();
        let _ = stdout.read_to_end(&mut written);
        written
    });
    let drain = std::thread::spawn(move || {
        let _ = stderr.read_to_end(&mut Vec::new());
    });
    let code = wait(&mut child, Duration::from_secs(60));
    if code.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = writer.join();
    let written = reader.join().unwrap_or_default();
    let _ = drain.join();
    match code {
        Some(code) => (Py::Int(code.into()), written),
        None => (Py::Text("timeout".into()), Vec::new()),
    }
}

// ---------------------------------------------------------------- 작업 폴더

pub struct WorkFolder {
    pub path: PathBuf,
}

impl WorkFolder {
    pub fn new() -> WorkFolder {
        let stamp = UNIX_EPOCH.elapsed().map_or(0, |elapsed| elapsed.as_nanos());
        let made = std::env::temp_dir().join(format!("grmh-parity-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&made).expect("the work folder can be made");
        // 실행 파일이 경로를 풀어서 적을 수 있다. 같은 모양이어야 오류 문장의 경로까지 견줄 수 있다.
        let resolved = fs::canonicalize(&made).expect("the work folder can be resolved");
        let text = resolved.to_str().and_then(|text| text.strip_prefix(r"\\?\")).unwrap_or_else(|| panic!("unexpected work folder path: {resolved:?}"));
        assert!(text.is_ascii(), "the work folder path must be ASCII to compare with the frozen answers; set TEMP to an ASCII path");
        WorkFolder { path: PathBuf::from(text) }
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        // 방금 끝난 프로세스가 폴더를 잠깐 잡고 있을 수 있어 몇 번 다시 해 본다.
        for _ in 0..30 {
            if fs::remove_dir_all(&self.path).is_ok() || !self.path.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn set_mtime(path: &Path, sequence: u64) {
    let stamp = UNIX_EPOCH + Duration::from_nanos(BASE_MTIME_NS + sequence * 1_000_000_000);
    let file = fs::OpenOptions::new().write(true).open(path).unwrap_or_else(|error| panic!("cannot open {path:?} to set its time: {error}"));
    file.set_times(fs::FileTimes::new().set_accessed(stamp).set_modified(stamp)).unwrap_or_else(|error| panic!("cannot set the time of {path:?}: {error}"));
}

// ---------------------------------------------------------------- 다시 하기

/// 경계 사례 하나에 실행 파일이 내야 하는 답.
pub struct Boundary {
    pub case: String,
    /// 환경에 따라 실행되지 않을 수 있는 사례.
    pub optional: bool,
    /// 요청을 받아야 하는 가짜 게임 이름. 비어 있으면 아무 데도 보내지 않아야 한다.
    pub requests: Vec<String>,
    /// stdout에 들어 있어야 하는 바이트.
    pub contains: Vec<Vec<u8>>,
}

pub struct Outcome {
    /// 사례 이름과 기록. 실행한 순서다.
    pub records: Vec<(String, Py)>,
    /// 사례 이름과 굳힌 답에 견줄 글자.
    pub frozen: Vec<(String, String)>,
    pub boundary: Vec<Boundary>,
}

pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the crate sits in the repository").to_path_buf()
}

struct Stage {
    work: PathBuf,
    places: Places,
    games: Vec<FakeGame>,
    hosts: HashMap<u32, Host>,
    records: Vec<(String, Py)>,
    names: HashSet<String>,
}

impl Stage {
    fn path(&self, field: &str) -> PathBuf {
        let relative = decode_text(field, &self.places);
        if relative == "." {
            return self.work.clone();
        }
        self.work.join(relative.replace('/', "\\"))
    }

    fn game(&mut self, name: &str) -> &mut FakeGame {
        self.games.iter_mut().find(|game| game.name == name).unwrap_or_else(|| panic!("the case data names an unknown fake game: {name}"))
    }

    fn reset_games(&mut self) {
        for game in &mut self.games {
            game.reset();
        }
    }

    fn close_hosts(&mut self) {
        for (_, host) in self.hosts.drain() {
            host.close();
        }
    }

    fn record(&mut self, case: &str, value: Py) {
        assert!(self.names.insert(case.to_string()), "duplicate case id: {case}");
        self.records.push((case.to_string(), value));
    }

    fn seen(&self) -> Vec<usize> {
        self.games.iter().map(FakeGame::seen).collect()
    }

    /// 그 뒤로 가짜 게임들이 받은 요청. 받은 것이 없는 게임은 적지 않는다.
    fn since(&self, before: &[usize]) -> Py {
        let mut received = Vec::new();
        for (game, seen) in self.games.iter().zip(before) {
            let fresh = game.since(*seen);
            if !fresh.is_empty() {
                received.push((game.name.clone(), Py::List(fresh.iter().map(comparable).collect())));
            }
        }
        Py::Dict(received)
    }

    /// `폴더 인자수 인자… 이름=값…` 칸들을 명령으로 바꾼다.
    fn launch(&self, fields: &[&str]) -> Command {
        let folder = self.path(fields[0]);
        let count: usize = fields[1].parse().expect("an argument count");
        let args: Vec<String> = fields[2..2 + count].iter().map(|field| decode_text(field, &self.places)).collect();
        let variables: Vec<(String, String)> = fields[2 + count..]
            .iter()
            .map(|field| {
                let (name, value) = field.split_once('=').expect("a variable is written as NAME=value");
                (name.to_string(), decode_text(value, &self.places))
            })
            .collect();
        command(&args, &folder, &variables)
    }

    fn step(&mut self, fields: &[&str]) {
        match fields[0] {
            "reset" => self.reset_games(),
            "reply" => {
                let data = Arc::new(decode(fields[3], &self.places));
                let reply = match fields[2] {
                    "bytes" => Reply::Bytes(data),
                    "stall" => Reply::Stall(data),
                    "reset" => Reply::Reset(data),
                    other => panic!("unknown reply kind in the case data: {other}"),
                };
                self.game(fields[1]).set_reply(reply);
            }
            "pause" => self.game(fields[1]).pause(),
            "resume" => self.game(fields[1]).resume(),
            "mkdir" => fs::create_dir_all(self.path(fields[1])).expect("mkdir"),
            "rm" => fs::remove_file(self.path(fields[1])).expect("rm"),
            "rmdir" => fs::remove_dir(self.path(fields[1])).expect("rmdir"),
            "write" => {
                let path = self.path(fields[1]);
                fs::write(&path, decode(fields[3], &self.places)).unwrap_or_else(|error| panic!("cannot write {path:?}: {error}"));
                if fields[2] != "-" {
                    set_mtime(&path, fields[2].parse().expect("a time sequence"));
                }
            }
            "mtime" => set_mtime(&self.path(fields[1]), fields[2].parse().expect("a time sequence")),
            "junction" => {
                let made = Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(self.path(fields[1])).arg(self.path(fields[2])).output().expect("cmd runs");
                assert!(made.status.success(), "the junction {} could not be made", fields[1]);
            }
            "host" => {
                let id: u32 = fields[1].parse().expect("a host number");
                self.hosts.insert(id, Host::start(self.launch(&fields[2..])));
            }
            "exchange" => {
                let id: u32 = fields[2].parse().expect("a host number");
                let patience = Duration::from_secs_f64(fields[3].parse().expect("seconds"));
                let data = decode(fields[4], &self.places);
                let before = self.seen();
                let lines = self.hosts.get_mut(&id).expect("the host was started").exchange(&data, patience);
                let value = Py::Dict(vec![("stdout".into(), Py::List(lines.into_iter().map(Py::Bytes).collect())), ("requests".into(), self.since(&before))]);
                self.record(fields[1], value);
            }
            "runexit" => {
                let input = decode(fields[3], &self.places);
                let before = self.seen();
                let (exit, written) = run_to_exit(self.launch(&fields[4..]), input);
                let value = match fields[2] {
                    "exit" => Py::Dict(vec![("exit".into(), exit)]),
                    _ => Py::Dict(vec![("exit".into(), exit), ("stdout".into(), Py::Bytes(written)), ("requests".into(), self.since(&before))]),
                };
                self.record(fields[1], value);
            }
            "close" => self.close_hosts(),
            other => panic!("unknown line in the case data: {other}"),
        }
    }

    /// 답이 오지 않을 때 12초 뒤에 내는 답. 세 가지를 동시에 기다린다.
    ///
    /// 세 실행 파일을 함께 기다리는 모양이라 자료 파일에 없고 여기에 적혀 있다(`cases_runtime.py`의 `group_slow`).
    fn slow(&mut self) {
        const ECHO: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"echo\",\"arguments\":{\"x\":1}}}\n";
        const MANIFEST: &str = "{\"serverName\": \"parity\", \"serverVersion\": \"1.2.3\", \"tools\": [{\"name\": \"echo\", \"description\": \"아무 인자나 받는 도구\", \"command\": \"echo.run\", \"inputSchema\": {\"type\": \"object\"}}]}";
        let stalls: [(&str, &str, &[u8]); 3] = [
            ("A", "no-response", b""),
            ("B", "headers-without-body", b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok"),
            ("C", "partial-header-line", b"HTTP/1.1 200 OK\r\nContent-Le"),
        ];
        self.reset_games();
        let mut hosts = Vec::new();
        for (name, _, prefix) in stalls {
            let game = self.game(name);
            game.set_reply(Reply::Stall(Arc::new(prefix.to_vec())));
            let port = game.port();
            let folder = self.work.join(format!("slow-{name}"));
            fs::create_dir_all(&folder).expect("the slow case folder can be made");
            let session = folder.join("session.json");
            let content = format!(
                "{{\"protocolVersion\": 1, \"endpoint\": \"http://127.0.0.1:{port}/\", \"token\": \"parity-token\", \"tokenHeader\": \"X-Game-Runtime-Token\", \"rpcPath\": \"/rpc\", \"product\": \"ParityGame\"}}"
            );
            fs::write(&session, content).expect("the session file can be written");
            set_mtime(&session, 1);
            let tools = folder.join("tools.json");
            fs::write(&tools, MANIFEST).expect("the tool manifest can be written");
            let args = ["--session-file".to_string(), session.to_str().expect("ASCII path").to_string(), "--tools-file".to_string(), tools.to_str().expect("ASCII path").to_string()];
            hosts.push(Host::start(command(&args, &self.work, &[])));
        }
        let answers: Vec<Vec<Vec<u8>>> = std::thread::scope(|scope| {
            let waits: Vec<_> = hosts.iter_mut().map(|host| scope.spawn(move || host.exchange(ECHO, Duration::from_secs(40)))).collect();
            waits.into_iter().map(|wait| wait.join().expect("the wait finishes")).collect()
        });
        for ((name, label, _), lines) in stalls.into_iter().zip(answers) {
            let count = self.game(name).seen() as u64;
            self.record(&format!("slow/{label}"), Py::Dict(vec![("stdout".into(), Py::List(lines.into_iter().map(Py::Bytes).collect())), ("requests".into(), Py::Int(count))]));
        }
        for host in hosts {
            host.close();
        }
        self.reset_games();
    }
}

/// 자료 파일의 사례를 모두 다시 하고 기록을 돌려준다. 1분쯤 걸린다.
pub fn run() -> Outcome {
    let repo = repository();
    let data_path = repo.join("rust").join("tests").join("data").join("frozen_cases.txt");
    let data = fs::read_to_string(&data_path).unwrap_or_else(|error| panic!("cannot read {data_path:?}: {error}"));
    let folder = WorkFolder::new();
    let work = folder.path.to_str().expect("ASCII path").to_string();
    let places = Places { work_slashes: work.replace('\\', "/"), work_doubled: work.replace('\\', "\\\\"), repo: repo.to_str().expect("the repository path is UTF-8").to_string(), work: work.clone() };

    let mut games = Vec::new();
    let mut boundary = Vec::new();
    let mut steps = Vec::new();
    for line in data.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "port" => {
                let port: u16 = fields[2].parse().expect("a port number");
                match fields[1] {
                    "dead" => require_closed_port(port),
                    name => {
                        let address = if name == "V6" { SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port)) } else { SocketAddr::from(([127, 0, 0, 1], port)) };
                        games.push(FakeGame::start(name, address).unwrap_or_else(|error| panic!("fake game {name} cannot listen on {address}: {error}")));
                    }
                }
            }
            "boundary" => boundary.push(Boundary {
                case: fields[1].to_string(),
                optional: fields[2] == "1",
                requests: if fields[3] == "-" { Vec::new() } else { fields[3].split(',').map(str::to_string).collect() },
                contains: fields[4..].iter().map(|field| decode(field, &places)).collect(),
            }),
            _ => steps.push(fields),
        }
    }

    let mut stage = Stage { work: folder.path.clone(), places, games, hosts: HashMap::new(), records: Vec::new(), names: HashSet::new() };
    for fields in &steps {
        stage.step(fields);
    }
    stage.close_hosts();
    stage.slow();

    let work_parts: Vec<String> = work.split('\\').map(str::to_string).collect();
    let frozen = stage.records.iter().map(|(case, value)| (case.clone(), freeze(&value.repr(), &work_parts))).collect();
    let records = std::mem::take(&mut stage.records);
    drop(stage);
    Outcome { records, frozen, boundary }
}
