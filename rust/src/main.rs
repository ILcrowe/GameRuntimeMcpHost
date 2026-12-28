//! Game Runtime MCP Host. 단일 실행 파일.
//!
//! 0.6.0까지 저장소에 있던 Python Host(`src/game_runtime_mcp_host.py`, `v0.6.0` 태그)와 같은 답을 내게 만들었다.
//! 소스 곳곳의 "Python Host와 같다"는 주석은 그 구현을 가리킨다.
//!
//! stdin으로 MCP 메시지를 한 줄씩 받아 stdout으로 한 줄씩 답한다. 진단은 stderr로만 낸다.
//! 첫 인자가 `agent`면 MCP 대신 게임이 맡긴 일을 AI 프로그램에 나른다(`agent/`).

#[cfg(not(windows))]
compile_error!("game-runtime-mcp-host is built for Windows only.");

mod agent;
mod args;
mod connect;
mod manifest;
mod mcp;
mod provider;
mod pycompat;

use std::io::{Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

use args::{Given, Stop};
use connect::http::TcpTransport;
use connect::runtime::{self, Client, DiscoveringClient, RuntimeClient, Selection};
use mcp::McpHost;
use pycompat::errors::PyError;
use pycompat::pystr::PyStr;
use pycompat::{pyjson, pypath};

/// 깊게 겹친 JSON을 읽고 쓸 수 있는 스택 크기.
const STACK_BYTES: usize = 64 << 20;

fn main() {
    let worker = std::thread::Builder::new().stack_size(STACK_BYTES).spawn(run);
    let code = worker.ok().and_then(|handle| handle.join().ok()).unwrap_or(1);
    std::process::exit(code);
}

/// stdout에 쓰는 글자. Python의 텍스트 모드 stdout처럼 줄 끝은 `\r\n`이다.
fn print_out(text: &str) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.replace('\n', "\r\n").as_bytes())?;
    stdout.flush()
}

fn run() -> i32 {
    let given = args::process_arguments();
    // 첫 인자가 `agent`일 때만 일을 나르는 방식으로 돈다. 그 밖에는 전과 같다.
    if given.first().is_some_and(|first| first.eq_str("agent")) {
        return agent::run(&given[1..]);
    }
    let arguments = match args::parse(&given, &args::process_environment) {
        Ok(arguments) => arguments,
        Err(Stop::Help) => {
            let _ = print_out(&format!("{}\n{}\n", args::USAGE, args::HELP_TEXT));
            return 0;
        }
        Err(Stop::Usage(problem)) => {
            eprintln!("{}\ngame-runtime-mcp-host: error: {problem}", args::USAGE);
            return 2;
        }
    };
    let mut host = match start(&arguments) {
        Ok(host) => host,
        Err(error) => {
            eprintln!("game-runtime-mcp-host: could not start: {}", error.message.to_string_lossy());
            return 1;
        }
    };
    match serve(&mut host) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("game-runtime-mcp-host: stopped: {error}");
            1
        }
    }
}

/// Python Host의 `main()`이 메시지를 받기 전에 하는 일.
fn start(arguments: &args::Args) -> Result<McpHost, PyError> {
    let not_a_path = || {
        PyError::other("argument should be a str or an os.PathLike object where __fspath__ returns a str, not 'list'")
    };
    let client = match arguments.session_file.text_or_none() {
        Some(session_file) => Client::Fixed(RuntimeClient::new(pypath::resolve(session_file))?),
        None => {
            let root = pypath::home(&args::process_environment)?.joined(&["AppData", "LocalLow"]);
            let session_name = match &arguments.session_name {
                Given::Text(name) => Some(name.clone()),
                // Python은 이 값을 호출 때 경로로 바꾸다가 실패한다.
                Given::EmptyList | Given::Missing => None,
            };
            let selection = Selection {
                product: arguments.session_product.text_or_none().cloned(),
                instance: arguments.session_instance.text_or_none().cloned(),
                role: arguments.session_role.text_or_none().cloned(),
            };
            Client::Discovering(DiscoveringClient::new(root, session_name, selection))
        }
    };
    let tools_file = match &arguments.tools_file {
        Given::Text(tools_file) => pypath::resolve(tools_file),
        Given::EmptyList | Given::Missing => return Err(not_a_path()),
    };
    McpHost::new(client, &runtime::load_json(&tools_file)?)
}

/// stdin이 끝날 때까지 한 줄에 메시지 하나씩 처리한다.
fn serve(host: &mut McpHost) -> std::io::Result<()> {
    let mut stdin = std::io::stdin().lock();
    let mut lines = LineSplitter::default();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let count = match stdin.read(&mut chunk) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // 상대가 파이프를 닫은 것은 입력의 끝이다.
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
            Err(error) => return Err(error),
        };
        if count == 0 {
            if let Some(line) = lines.finish() {
                answer(host, &line)?;
            }
            return Ok(());
        }
        lines.push(&chunk[..count]);
        while let Some(line) = lines.next_line() {
            answer(host, &line)?;
        }
    }
}

/// stdin 바이트를 Python의 텍스트 모드처럼 줄로 나눈다. `\n`, `\r\n`, 홑 `\r`이 모두 줄 끝이고
/// 내주는 줄의 끝은 `\n` 하나로 바뀐다. 입력 끝의 `\r`은 다음 바이트를 봐야 줄 끝인지 알 수 있다.
#[derive(Default)]
struct LineSplitter {
    pending: Vec<u8>,
    /// `pending`에서 줄 끝을 찾기 시작할 자리.
    scanned: usize,
}

impl LineSplitter {
    fn push(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
    }

    fn next_line(&mut self) -> Option<Vec<u8>> {
        while self.scanned < self.pending.len() {
            let at = self.scanned;
            let consumed = match self.pending[at] {
                b'\n' => at + 1,
                b'\r' => match self.pending.get(at + 1) {
                    Some(b'\n') => at + 2,
                    Some(_) => at + 1,
                    None => return None,
                },
                _ => {
                    self.scanned += 1;
                    continue;
                }
            };
            let mut line: Vec<u8> = self.pending.drain(..consumed).take(at).collect();
            line.push(b'\n');
            self.scanned = 0;
            return Some(line);
        }
        None
    }

    /// 입력이 끝났을 때 남은 줄.
    fn finish(&mut self) -> Option<Vec<u8>> {
        let mut line = std::mem::take(&mut self.pending);
        self.scanned = 0;
        if line.is_empty() {
            return None;
        }
        if line.last() == Some(&b'\r') {
            line.pop();
            line.push(b'\n');
        }
        Some(line)
    }
}

/// 줄 하나를 처리하고, 응답이 있으면 쓴다.
fn answer(host: &mut McpHost, line: &[u8]) -> std::io::Result<()> {
    let line = PyStr::from_utf8_surrogateescape(line);
    if line.is_blank() {
        return Ok(());
    }
    let handled = catch_unwind(AssertUnwindSafe(|| {
        let request = pyjson::loads(&line)?;
        host.handle(&request, &mut TcpTransport::default())
    }));
    let output = match handled {
        Ok(Ok(Some(output))) => output,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(error)) => mcp::internal_error(error.message),
        Err(_) => mcp::internal_error(PyStr::from("internal error")),
    };
    let mut text = pyjson::dumps(&output, pyjson::LINE);
    text.push_str("\r\n");
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

#[cfg(test)]
mod tests {
    use super::LineSplitter;

    fn split(chunks: &[&[u8]]) -> Vec<String> {
        let mut lines = LineSplitter::default();
        let mut out = Vec::new();
        for chunk in chunks {
            lines.push(chunk);
            while let Some(line) = lines.next_line() {
                out.push(String::from_utf8_lossy(&line).into_owned());
            }
        }
        out.extend(lines.finish().map(|line| String::from_utf8_lossy(&line).into_owned()));
        out
    }

    #[test]
    fn splits_lines_like_python_text_mode() {
        assert_eq!(split(&[b"a\nb\r\nc\rd"]), ["a\n", "b\n", "c\n", "d"]);
        assert_eq!(split(&[b"a\r", b"\nb"]), ["a\n", "b"]);
        assert_eq!(split(&[b"a\r", b"b\r"]), ["a\n", "b\n"]);
        assert_eq!(split(&[b"a", b"b", b"\n"]), ["ab\n"]);
        assert_eq!(split(&[b"\r\r\n\n"]), ["\n", "\n", "\n"]);
        assert_eq!(split(&[b""]), Vec::<String>::new());
        assert_eq!(split(&[b"\r"]), ["\n"]);
    }

    #[test]
    fn holds_a_trailing_carriage_return() {
        let mut lines = LineSplitter::default();
        lines.push(b"a\r");
        assert!(lines.next_line().is_none());
        lines.push(b"b");
        assert_eq!(lines.next_line().unwrap(), b"a\n");
        assert!(lines.next_line().is_none());
        assert_eq!(lines.finish().unwrap(), b"b");
    }
}
