//! 굳힌 답 검사용 가짜 게임.
//!
//! 소켓을 직접 다뤄 실행 파일이 보낸 바이트를 그대로 적고, 정해 둔 바이트를 그대로 돌려준다.
//! 깨진 답, 끊긴 답, 답하지 않는 답도 만들 수 있다. 0.6.0 뒤에 저장소에서 뺀 파이썬 검사 도구의 가짜 게임을 옮긴 것이다
//! (TLS로 듣는 부분은 쓰는 사례가 없어 옮기지 않았다).

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::AsRawSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// 요청을 받은 뒤 할 일.
#[derive(Clone)]
pub enum Reply {
    /// 이 바이트를 보내고, 상대가 닫기를 기다렸다가 닫는다. 비어 있으면 아무것도 보내지 않는다.
    Bytes(Arc<Vec<u8>>),
    /// 이 바이트만 보내고, 놓아줄 때까지 연결을 붙잡고 있는다.
    Stall(Arc<Vec<u8>>),
    /// 이 바이트만 보내고 연결을 강제로 끊는다(RST).
    Reset(Arc<Vec<u8>>),
}

/// 받은 요청 하나.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// 머리가 다 오기 전에 연결이 닫혔다. 그때까지 받은 바이트다.
    Incomplete(Vec<u8>),
    Whole { line: Vec<u8>, headers: Vec<(Vec<u8>, Vec<u8>)>, body: Vec<u8> },
}

struct Shared {
    requests: Mutex<Vec<Request>>,
    reply: Mutex<Reply>,
    held: Mutex<Vec<TcpStream>>,
}

struct Listening {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// 정해 둔 주소에서 듣는 가짜 게임 하나.
pub struct FakeGame {
    pub name: String,
    address: SocketAddr,
    shared: Arc<Shared>,
    listening: Option<Listening>,
}

impl FakeGame {
    /// 포트가 0이면 빈 포트를 골라 듣는다.
    pub fn start(name: &str, address: SocketAddr) -> io::Result<FakeGame> {
        let mut game = FakeGame {
            name: name.to_string(),
            address,
            shared: Arc::new(Shared {
                requests: Mutex::new(Vec::new()),
                reply: Mutex::new(Reply::Bytes(Arc::new(Vec::new()))),
                held: Mutex::new(Vec::new()),
            }),
            listening: None,
        };
        game.listen()?;
        Ok(game)
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    fn listen(&mut self) -> io::Result<()> {
        let listener = TcpListener::bind(self.address)?;
        self.address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, shared) = (stop.clone(), self.shared.clone());
        let thread = std::thread::spawn(move || {
            for connection in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(connection) = connection else { break };
                let shared = shared.clone();
                std::thread::spawn(move || serve(connection, &shared));
            }
        });
        self.listening = Some(Listening { stop, thread });
        Ok(())
    }

    /// 듣기를 멈춘다. 돌아온 뒤에는 이 포트로 오는 연결이 거부된다.
    pub fn pause(&mut self) {
        if let Some(listening) = self.listening.take() {
            listening.stop.store(true, Ordering::SeqCst);
            // 받기를 기다리는 스레드를 깨운다. 이 연결은 처리하지 않고 버려진다.
            let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(5));
            let _ = listening.thread.join();
        }
    }

    /// 같은 포트로 다시 듣는다.
    pub fn resume(&mut self) {
        if self.listening.is_none() {
            self.listen().unwrap_or_else(|error| panic!("fake game {} cannot listen again on {}: {error}", self.name, self.address));
        }
    }

    /// 붙잡고 있던 연결을 놓는다.
    pub fn release(&self) {
        self.shared.held.lock().unwrap().clear();
    }

    /// 기록과 답을 처음 상태로 돌리고 다시 듣는다. 처음 답은 "아무것도 보내지 않고 닫는다"다.
    pub fn reset(&mut self) {
        self.release();
        self.shared.requests.lock().unwrap().clear();
        self.set_reply(Reply::Bytes(Arc::new(Vec::new())));
        self.resume();
    }

    pub fn set_reply(&self, reply: Reply) {
        *self.shared.reply.lock().unwrap() = reply;
    }

    /// 지금까지 받은 요청 수.
    pub fn seen(&self) -> usize {
        self.shared.requests.lock().unwrap().len()
    }

    /// `seen`번째 뒤로 받은 요청.
    pub fn since(&self, seen: usize) -> Vec<Request> {
        self.shared.requests.lock().unwrap()[seen..].to_vec()
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        self.pause();
        self.release();
    }
}

/// 지금 이 포트에서 듣는 프로그램이 없는지 본다. 여기로 가는 연결은 거부돼야 한다.
pub fn require_closed_port(port: u16) {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    if let Err(error) = TcpListener::bind(address) {
        panic!("port {port} must be free for the refused-connection cases: {error}");
    }
}

fn serve(mut connection: TcpStream, shared: &Shared) {
    let patience = Some(Duration::from_secs(20));
    let _ = connection.set_read_timeout(patience);
    let _ = connection.set_write_timeout(patience);
    // 읽다가 오류가 난 연결은 요청으로 적지 않는다.
    let Ok(request) = read_request(&mut connection) else { return };
    shared.requests.lock().unwrap().push(request);
    let reply = shared.reply.lock().unwrap().clone();
    match reply {
        Reply::Stall(prefix) => {
            if connection.write_all(&prefix).is_ok() {
                shared.held.lock().unwrap().push(connection);
            }
        }
        Reply::Reset(prefix) => {
            if connection.write_all(&prefix).is_ok() {
                abort(connection);
            }
        }
        Reply::Bytes(data) => {
            if !data.is_empty() {
                // 큰 답을 실행 파일이 다 읽기 전에 끊지 않도록 크기만큼 더 기다린다.
                let _ = connection.set_write_timeout(Some(Duration::from_secs(20 + data.len() as u64 / 200_000)));
                if connection.write_all(&data).is_err() {
                    return;
                }
            }
            finish(connection);
        }
    }
}

/// 보낸 쪽만 닫고 상대가 닫기를 기다린다. 실행 파일이 답을 다 읽기 전에 끊기지 않게 한다.
fn finish(mut connection: TcpStream) {
    if connection.shutdown(Shutdown::Write).is_ok() {
        let _ = connection.set_read_timeout(Some(Duration::from_secs(5)));
        let mut sink = [0u8; 65536];
        while matches!(connection.read(&mut sink), Ok(count) if count > 0) {}
    }
}

#[link(name = "ws2_32")]
extern "system" {
    fn setsockopt(socket: usize, level: i32, name: i32, value: *const u8, length: i32) -> i32;
}

/// 닫을 때 남은 것을 버리고 RST를 보내게 한 뒤 닫는다.
fn abort(connection: TcpStream) {
    const SOL_SOCKET: i32 = 0xffff;
    const SO_LINGER: i32 = 0x0080;
    // struct linger { u_short l_onoff; u_short l_linger; } = 켬, 0초.
    let linger: [u16; 2] = [1, 0];
    // SAFETY: 살아 있는 소켓 손잡이와, 호출 동안 살아 있는 4바이트 값을 넘긴다.
    unsafe {
        setsockopt(connection.as_raw_socket() as usize, SOL_SOCKET, SO_LINGER, linger.as_ptr().cast(), 4);
    }
    drop(connection);
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn read_request(connection: &mut TcpStream) -> io::Result<Request> {
    let mut data = Vec::new();
    let mut chunk = vec![0u8; 65536];
    let head_end = loop {
        if let Some(at) = find(&data, b"\r\n\r\n") {
            break at;
        }
        let count = connection.read(&mut chunk)?;
        if count == 0 {
            return Ok(Request::Incomplete(data));
        }
        data.extend_from_slice(&chunk[..count]);
    };
    let mut body = data.split_off(head_end + 4);
    data.truncate(head_end);
    let mut lines = split_lines(&data).into_iter();
    let line = lines.next().unwrap_or_default();
    let mut headers = Vec::new();
    let mut length = 0usize;
    for header in lines {
        let (name, value) = match header.iter().position(|byte| *byte == b':') {
            Some(colon) => (header[..colon].to_vec(), strip(&header[colon + 1..]).to_vec()),
            None => (header, Vec::new()),
        };
        if name.eq_ignore_ascii_case(b"content-length") && !value.is_empty() && value.iter().all(u8::is_ascii_digit) {
            length = std::str::from_utf8(&value).ok().and_then(|text| text.parse().ok()).unwrap_or(0);
        }
        headers.push((name, value));
    }
    while body.len() < length {
        let count = connection.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..count]);
    }
    Ok(Request::Whole { line, headers, body })
}

/// 양 끝의 공백을 뗀다. 파이썬 `bytes.strip()`이 떼는 여섯 바이트와 같다.
fn strip(value: &[u8]) -> &[u8] {
    let blank = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = value.iter().position(|byte| !blank(byte)).unwrap_or(value.len());
    let end = value.iter().rposition(|byte| !blank(byte)).map_or(start, |at| at + 1);
    &value[start..end]
}

/// `\r\n`으로 나눈 줄들.
fn split_lines(head: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut rest = head;
    while let Some(at) = find(rest, b"\r\n") {
        lines.push(rest[..at].to_vec());
        rest = &rest[at + 2..];
    }
    lines.push(rest.to_vec());
    lines
}
