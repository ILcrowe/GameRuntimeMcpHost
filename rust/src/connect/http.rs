//! Runtime Adapter로 보내는 HTTP 요청 한 번.
//!
//! Python Host는 `urllib.request`와 `http.client`(3.12)로 요청을 보낸다. 같은 Descriptor에서 같은 바이트가
//! 나가고 같은 응답에서 같은 결과·같은 오류 문장이 나오도록, 그 두 모듈이 하는 일을 같은 순서로 한다.
//! 검사는 Python과 같은 순서로 모두 마친 뒤에 연결하고, 연결 대상은 숫자 loopback 주소만 받는다.
//! https endpoint는 연결한 뒤 TLS를 맺고 인증서 지문을 확인한 다음에 요청을 보낸다(`tls.rs`).
//! 응답은 Python Host와 같은 상한까지만 읽는다.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use crate::pycompat::errors::PyError;
use crate::pycompat::pyjson::{self, PyInt, Val};
use crate::pycompat::pystr::{self, PyStr};
use crate::connect::tls::TlsStream;
use crate::connect::url::{self, Ip};
use crate::pycompat::winapi;

pub const USER_AGENT: &str = concat!("game-runtime-mcp-host/", env!("CARGO_PKG_VERSION"));
/// 소켓 연산 하나마다의 제한 시간. Python Host의 `timeout_seconds`와 같다.
pub const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_LINE: usize = 65536;
const MAX_HEADERS: usize = 100;
/// 호출 하나에서 Runtime으로부터 꺼내는 바이트의 상한. 상태 줄·헤더·조각 틀도 센다.
/// Python Host의 `MAX_RESPONSE_BYTES`와 같다.
pub const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// 연결하지 않고 거절하는 endpoint에 내는 문장. Python Host와 같은 글자다.
pub const SCHEME_MESSAGE: &str = "Runtime endpoint must use the http or https scheme.";
pub const HOST_MESSAGE: &str =
    "Runtime endpoint host must be a plain numeric loopback address (no user info, percent escapes or IPv6 zone).";
pub const PORT_MESSAGE: &str = "Runtime endpoint port must be a number from 0 to 65535 written in plain digits.";
pub const PIN_MESSAGE: &str =
    "Runtime session tlsCertificateSha256 must be 64 hexadecimal characters when the endpoint uses https.";

/// 소켓 연산의 실패. `message`는 Python의 `str(OSError)`와 같다.
pub struct SocketError {
    pub message: PyStr,
    /// 요청을 한 바이트도 보내기 전에 거절됐다(연결 거부, TLS 연결 실패, 인증서 지문 불일치).
    pub refused: bool,
}

/// 연결 하나. 테스트는 이것을 가짜로 바꿔 나간 바이트를 본다.
pub trait Transport {
    fn connect(&mut self, address: SocketAddr) -> Result<(), SocketError>;
    /// 맺은 연결 위에서 TLS를 맺고, 상대 인증서(DER)의 SHA-256이 `pin`과 같은지 확인한다.
    /// 성공한 뒤의 `send`·`receive`는 TLS 위에서 오간다.
    fn secure(&mut self, pin: &[u8; 32]) -> Result<(), SocketError>;
    fn send(&mut self, data: &[u8]) -> Result<(), SocketError>;
    /// 받은 바이트 수. 0이면 상대가 닫았다.
    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, SocketError>;
}

/// 실제 TCP 연결. https endpoint에서는 `secure` 뒤로 TLS 연결이 된다.
#[derive(Default)]
pub struct TcpTransport {
    stream: Option<TcpStream>,
    secured: Option<TlsStream>,
}

fn not_connected() -> SocketError {
    SocketError { message: PyStr::from("not connected"), refused: false }
}

fn socket_error(error: &std::io::Error) -> SocketError {
    use std::io::ErrorKind;
    if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
        return SocketError { message: PyStr::from("timed out"), refused: false };
    }
    match error.raw_os_error() {
        Some(code) => SocketError { message: winapi::win_error(code as u32), refused: code == 10061 },
        None => SocketError { message: PyStr::from(error.to_string()), refused: false },
    }
}

impl Transport for TcpTransport {
    fn connect(&mut self, address: SocketAddr) -> Result<(), SocketError> {
        // 같은 호출 안에서 다시 연결할 때 앞선 연결(TLS 포함)이 남지 않게 먼저 놓는다.
        self.secured = None;
        self.stream = None;
        let stream = TcpStream::connect_timeout(&address, TIMEOUT).map_err(|error| socket_error(&error))?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(|error| socket_error(&error))?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(|error| socket_error(&error))?;
        // Python처럼 헤더와 본문을 모으지 않고 바로 보낸다.
        let _ = stream.set_nodelay(true);
        self.stream = Some(stream);
        Ok(())
    }

    fn secure(&mut self, pin: &[u8; 32]) -> Result<(), SocketError> {
        // 실패하면 소켓은 닫힌 채로 끝난다.
        let stream = self.stream.take().ok_or_else(not_connected)?;
        self.secured = Some(TlsStream::connect(stream, pin)?);
        Ok(())
    }

    fn send(&mut self, data: &[u8]) -> Result<(), SocketError> {
        if let Some(secured) = self.secured.as_mut() {
            return secured.send(data);
        }
        match self.stream.as_mut() {
            Some(stream) => stream.write_all(data).map_err(|error| socket_error(&error)),
            None => Err(not_connected()),
        }
    }

    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, SocketError> {
        if let Some(secured) = self.secured.as_mut() {
            return secured.receive(buffer);
        }
        match self.stream.as_mut() {
            Some(stream) => stream.read(buffer).map_err(|error| socket_error(&error)),
            None => Err(not_connected()),
        }
    }
}

/// 넣은 순서를 지키는 헤더 묶음. 같은 이름을 다시 넣으면 값만 바뀐다(Python `dict`).
#[derive(Clone, Default)]
struct Headers(Vec<(PyStr, PyStr)>);

impl Headers {
    fn set(&mut self, name: PyStr, value: PyStr) {
        match self.0.iter_mut().find(|entry| entry.0 == name) {
            Some(entry) => entry.1 = value,
            None => self.0.push((name, value)),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|entry| entry.0.eq_str(name))
    }
}

/// 연결하기 전에 정해지는 것: 어디로, 무엇을 보내는가.
pub struct Plan {
    /// `HTTPConnection.host`.
    pub host: PyStr,
    /// `HTTPConnection.port`. Python의 `int()`가 읽은 값이라 범위를 벗어날 수 있다.
    pub port: PyInt,
    port_is_plain: bool,
    /// https endpoint에서 상대 인증서(DER)의 SHA-256이 같아야 하는 값. http에서는 없다.
    pub pin: Option<[u8; 32]>,
    /// 순서대로 보내는 바이트 덩어리.
    pub sends: Vec<Vec<u8>>,
}

impl Plan {
    /// 연결할 주소(`_LoopbackConnection.connect`). 숫자 loopback 주소와 숫자로만 적은 0~65535 포트만 받는다.
    /// 이름 풀이는 하지 않는다.
    pub fn address(&self) -> Result<SocketAddr, PyError> {
        let address = match url::ip_address(&self.host.to_vec()) {
            Ok(Ip::V4(value)) if value >> 24 == 127 => std::net::IpAddr::V4(Ipv4Addr::from(value)),
            Ok(Ip::V6 { value: 1, scoped: false }) => std::net::IpAddr::V6(Ipv6Addr::from(1u128)),
            _ => return Err(PyError::value(HOST_MESSAGE)),
        };
        match self.port.to_u64() {
            Some(port) if self.port_is_plain && port <= 65535 => Ok(SocketAddr::new(address, port as u16)),
            _ => Err(PyError::value(PORT_MESSAGE)),
        }
    }
}

fn invalid_url(subject: &PyStr) -> Option<PyError> {
    // `[\x00-\x20\x7f]`
    let found = subject.chars().find(|code| *code <= 0x20 || *code == 0x7F)?;
    let mut message = PyStr::from("URL can't contain control characters. ");
    message.push_py(&pystr::repr(subject));
    message.push_str(" (found at least ");
    message.push_py(&pystr::repr(&PyStr::from_chars([found])));
    message.push_str(")");
    Some(PyError::other(message))
}

/// Session Descriptor의 `tlsCertificateSha256`을 읽는다. 16진수 64자리 문자열일 때만 값이 있다(`[0-9A-Fa-f]{64}`).
fn pin_bytes(value: Option<&Val>) -> Option<[u8; 32]> {
    let Some(Val::Str(text)) = value else { return None };
    let codes = text.to_vec();
    if codes.len() != 64 {
        return None;
    }
    let mut pin = [0u8; 32];
    for (slot, pair) in pin.iter_mut().zip(codes.chunks(2)) {
        let high = char::from_u32(pair[0])?.to_digit(16)?;
        let low = char::from_u32(pair[1])?.to_digit(16)?;
        *slot = (high * 16 + low) as u8;
    }
    Some(pin)
}

/// `HTTPConnection._get_hostport`: (host, port, 포트가 숫자로만 적혔는가).
/// `default_port`는 포트를 적지 않았을 때의 값이다(http 80, https 443).
fn host_and_port(host: &PyStr, default_port: u64) -> Result<(PyStr, PyInt, bool), PyError> {
    let codes = host.to_vec();
    let colon = codes.iter().rposition(|code| *code == ':' as u32);
    let bracket = codes.iter().rposition(|code| *code == ']' as u32);
    let (mut name, port, plain) = match colon {
        Some(colon) if bracket.is_none_or(|bracket| colon > bracket) => {
            let port_text = PyStr::from_chars(codes[colon + 1..].iter().copied());
            let name = codes[..colon].to_vec();
            match pyjson::int_from_str(&port_text) {
                Ok(port) => {
                    let plain = port_text.chars().all(|code| ('0' as u32..='9' as u32).contains(&code));
                    (name, port, plain)
                }
                Err(_) if port_text.is_empty() => (name, PyInt::from_u64(default_port), true),
                Err(_) => {
                    let mut message = PyStr::from("nonnumeric port: '");
                    message.push_py(&port_text);
                    message.push_str("'");
                    return Err(PyError::other(message));
                }
            }
        }
        _ => (codes, PyInt::from_u64(default_port), true),
    };
    if name.len() >= 2 && name[0] == '[' as u32 && name[name.len() - 1] == ']' as u32 {
        name = name[1..name.len() - 1].to_vec();
    }
    Ok((PyStr::from_chars(name), port, plain))
}

/// `HTTPConnection.putheader`가 만드는 한 줄.
fn header_line(name: &PyStr, value: &PyStr) -> Result<Vec<u8>, PyError> {
    let name = pystr::encode_narrow(name, "ascii", 128).map_err(PyError::value)?;
    // `[^:\s][^:\r\n]*`
    let whitespace = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C);
    let legal = name.first().is_some_and(|first| *first != b':' && !whitespace(*first))
        && name[1..].iter().all(|byte| !matches!(*byte, b':' | b'\r' | b'\n'));
    if !legal {
        return Err(PyError::value(format!("Invalid header name {}", pystr::repr_bytes(&name))));
    }
    let value = pystr::encode_narrow(value, "latin-1", 256).map_err(PyError::value)?;
    // `\n(?![ \t])|\r(?![ \t\n])`
    let illegal = value.iter().enumerate().any(|(index, byte)| {
        let next = value.get(index + 1);
        match byte {
            b'\n' => !matches!(next, Some(b' ' | b'\t')),
            b'\r' => !matches!(next, Some(b' ' | b'\t' | b'\n')),
            _ => false,
        }
    });
    if illegal {
        return Err(PyError::value(format!("Invalid header value {}", pystr::repr_bytes(&value))));
    }
    Ok([&name[..], b": ", &value[..]].concat())
}

/// 요청을 만든다. 실패는 Python Host가 연결하기 전에 내는 것과 같은 오류다.
/// `pin`은 Session Descriptor의 `tlsCertificateSha256` 값 그대로이고, https endpoint에서만 본다.
pub fn plan(endpoint: &PyStr, token_header: &PyStr, token: &PyStr, pin: Option<&Val>, body: &[u8]) -> Result<Plan, PyError> {
    // urllib.request.Request(...)
    let target = url::request_target(endpoint)?;
    let mut request_headers = Headers::default();
    request_headers.set(pystr::capitalize(&PyStr::from("Content-Type")), PyStr::from("application/json"));
    request_headers.set(pystr::capitalize(token_header), token.clone());

    // OpenerDirector.open: 처리기는 http와 https뿐이고, 다른 주소 종류는 모두 `unknown_open`이 거절한다.
    let secure = target.scheme.eq_str("https");
    if !secure && !target.scheme.eq_str("http") {
        return Err(PyError::value(SCHEME_MESSAGE));
    }

    // AbstractHTTPHandler.do_request_
    let host = match &target.host {
        Some(host) if !host.is_empty() => host.clone(),
        _ => return Err(PyError::url(&PyStr::from("no host given"), false)),
    };
    let mut unredirected = Headers::default();
    let has = |unredirected: &Headers, name: &str| request_headers.has(name) || unredirected.has(name);
    if !has(&unredirected, "Content-length") && !has(&unredirected, "Transfer-encoding") {
        unredirected.set(PyStr::from("Content-length"), PyStr::from(body.len().to_string()));
    }
    if !has(&unredirected, "Host") {
        unredirected.set(PyStr::from("Host"), host.clone());
    }
    if !has(&unredirected, "User-agent") {
        unredirected.set(PyStr::from("User-agent"), PyStr::from(USER_AGENT));
    }
    let chunked_requested = has(&unredirected, "Transfer-encoding");

    // _RuntimeHandler.http_open·https_open: `%` 표기를 풀기 전의 host에서 확인한다.
    if host.contains_char('%') {
        return Err(PyError::value(HOST_MESSAGE));
    }
    // https_open: 지문이 없는 https는 상대를 확인할 방법이 없으므로 연결하지 않는다. http에서는 지문 칸을 보지 않는다.
    let pin = match secure {
        true => Some(pin_bytes(pin).ok_or_else(|| PyError::value(PIN_MESSAGE))?),
        false => None,
    };

    // AbstractHTTPHandler.do_open
    let (connect_host, port, port_is_plain) = host_and_port(&host, if secure { 443 } else { 80 })?;
    if let Some(error) = invalid_url(&connect_host) {
        return Err(error);
    }
    let mut headers = unredirected;
    for (name, value) in &request_headers.0 {
        if !headers.0.iter().any(|entry| &entry.0 == name) {
            headers.set(name.clone(), value.clone());
        }
    }
    headers.set(PyStr::from("Connection"), PyStr::from("close"));
    let mut titled = Headers::default();
    for (name, value) in headers.0 {
        titled.set(pystr::title(&name), value);
    }

    // HTTPConnection._send_request
    let named = |wanted: &str| titled.0.iter().any(|entry| entry.0.lower().eq_str(wanted));
    let selector = if target.selector.is_empty() { PyStr::from("/") } else { target.selector.clone() };
    if let Some(error) = invalid_url(&selector) {
        return Err(error);
    }
    let mut request_line = PyStr::from("POST ");
    request_line.push_py(&selector);
    request_line.push_str(" HTTP/1.1");
    let mut lines = vec![pystr::encode_narrow(&request_line, "ascii", 128).map_err(PyError::value)?];
    if !named("accept-encoding") {
        lines.push(header_line(&PyStr::from("Accept-Encoding"), &PyStr::from("identity"))?);
    }
    let mut encode_chunked = chunked_requested;
    if named("content-length") {
        encode_chunked = false;
    } else if !named("transfer-encoding") {
        encode_chunked = false;
        lines.push(header_line(&PyStr::from("Content-Length"), &PyStr::from(body.len().to_string()))?);
    }
    for (name, value) in &titled.0 {
        lines.push(header_line(name, value)?);
    }

    // HTTPConnection._send_output: 헤더 한 번, 본문 한 번(조각 전송이면 끝 표시 한 번 더).
    let mut head = lines.join(&b"\r\n"[..]);
    head.extend_from_slice(b"\r\n\r\n");
    let mut sends = vec![head];
    if !body.is_empty() {
        if encode_chunked {
            sends.push([format!("{:X}\r\n", body.len()).as_bytes(), body, b"\r\n"].concat());
        } else {
            sends.push(body.to_vec());
        }
    }
    if encode_chunked {
        sends.push(b"0\r\n\r\n".to_vec());
    }
    Ok(Plan { host: connect_host, port, port_is_plain, pin, sends })
}

/// `_ResponseTooLarge`: 응답이 상한을 넘었다. `OSError` 계열이라 Tool 결과의 오류로 나간다.
fn too_large(limit: u64) -> PyError {
    PyError::os(format!("Runtime response is larger than {limit} bytes."))
}

/// 응답을 읽는 쪽. Python의 `socket.makefile("rb")`처럼 모아 두고 줄·바이트 단위로 내준다.
/// Python Host의 `_BoundedReader`처럼 내준 바이트를 세고, 상한을 넘으면 오류를 낸다.
struct Reader<'a> {
    transport: &'a mut dyn Transport,
    buffer: Vec<u8>,
    position: usize,
    ended: bool,
    limit: u64,
    /// 상한까지 더 내줄 수 있는 바이트 수.
    left: u64,
}

impl Reader<'_> {
    fn fill(&mut self) -> Result<bool, PyError> {
        if self.ended {
            return Ok(false);
        }
        if self.position > 0 {
            self.buffer.drain(..self.position);
            self.position = 0;
        }
        let mut chunk = [0u8; 8192];
        let count = self.transport.receive(&mut chunk).map_err(|error| PyError::os(error.message))?;
        if count == 0 {
            self.ended = true;
            return Ok(false);
        }
        self.buffer.extend_from_slice(&chunk[..count]);
        Ok(true)
    }

    /// 내준 바이트를 센다. 상한을 넘으면 오류다.
    fn spend(&mut self, count: usize) -> Result<(), PyError> {
        match self.left.checked_sub(count as u64) {
            Some(left) => {
                self.left = left;
                Ok(())
            }
            None => Err(too_large(self.limit)),
        }
    }

    /// `readline(limit)`: 줄바꿈까지, 많아도 `limit` 바이트.
    fn line(&mut self, limit: usize) -> Result<Vec<u8>, PyError> {
        let mut scanned = 0;
        let count = loop {
            let available = &self.buffer[self.position..];
            let window = &available[..available.len().min(limit)];
            if let Some(newline) = window[scanned..].iter().position(|byte| *byte == b'\n') {
                break scanned + newline + 1;
            }
            if window.len() == limit {
                break limit;
            }
            scanned = window.len();
            if !self.fill()? {
                break self.buffer.len() - self.position;
            }
        };
        let line = self.buffer[self.position..self.position + count].to_vec();
        self.position += count;
        self.spend(count)?;
        Ok(line)
    }

    /// `read(size)`: `size` 바이트 또는 끝까지(`None`).
    /// 남은 양보다 한 바이트만 더 읽으면 넘었는지 알 수 있으므로, 응답이 적어 둔 크기만큼의 자리를 한 번에 잡지 않는다.
    fn read(&mut self, size: Option<u64>) -> Result<Vec<u8>, PyError> {
        let beyond = self.left.saturating_add(1);
        let wanted = size.map_or(beyond, |size| size.min(beyond));
        let mut out: Vec<u8> = Vec::new();
        while (out.len() as u64) < wanted {
            if self.position == self.buffer.len() && !self.fill()? {
                break;
            }
            let room = usize::try_from(wanted - out.len() as u64).unwrap_or(usize::MAX);
            let count = (self.buffer.len() - self.position).min(room);
            out.extend_from_slice(&self.buffer[self.position..self.position + count]);
            self.position += count;
        }
        self.spend(out.len())?;
        Ok(out)
    }
}

fn line_too_long(what: &str) -> PyError {
    PyError::other(format!("got more than {MAX_LINE} bytes when reading {what}"))
}

/// `str.split(None, limit)`.
fn split_whitespace(text: &[u32], limit: usize) -> Vec<Vec<u32>> {
    let mut parts = Vec::new();
    let mut at = 0;
    while parts.len() < limit {
        while at < text.len() && pystr::is_space(text[at]) {
            at += 1;
        }
        if at == text.len() {
            break;
        }
        let start = at;
        while at < text.len() && !pystr::is_space(text[at]) {
            at += 1;
        }
        parts.push(text[start..at].to_vec());
    }
    while at < text.len() && pystr::is_space(text[at]) {
        at += 1;
    }
    if at < text.len() {
        parts.push(text[at..].to_vec());
    }
    parts
}

/// `HTTPResponse._read_status`: (version, status, reason).
fn read_status(reader: &mut Reader) -> Result<(PyStr, u64, PyStr), PyError> {
    let raw = reader.line(MAX_LINE + 1)?;
    if raw.len() > MAX_LINE {
        return Err(line_too_long("status line"));
    }
    if raw.is_empty() {
        return Err(PyError::os("Remote end closed connection without response"));
    }
    let line = PyStr::from_latin1(&raw);
    let bad_status = || PyError::other(line.clone());
    let codes = line.to_vec();
    let mut parts = split_whitespace(&codes, 2);
    if parts.len() != 3 {
        parts = split_whitespace(&codes, 1);
        if parts.len() != 2 {
            return Err(bad_status());
        }
        parts.push(Vec::new());
    }
    let version = PyStr::from_chars(parts[0].iter().copied());
    if !version.starts_with("HTTP/") {
        return Err(bad_status());
    }
    let status = match pyjson::int_from_str(&PyStr::from_chars(parts[1].iter().copied())) {
        Ok(status) if !status.is_negative() => status.to_u64().filter(|status| (100..=999).contains(status)),
        _ => None,
    };
    match status {
        Some(status) => Ok((version, status, PyStr::from_chars(parts[2].iter().copied()))),
        None => Err(bad_status()),
    }
}

/// `http.client._read_headers`.
fn read_header_lines(reader: &mut Reader) -> Result<Vec<u8>, PyError> {
    let mut all = Vec::new();
    let mut count = 0;
    loop {
        let line = reader.line(MAX_LINE + 1)?;
        if line.len() > MAX_LINE {
            return Err(line_too_long("header line"));
        }
        count += 1;
        if count > MAX_HEADERS {
            return Err(PyError::other(format!("got more than {MAX_HEADERS} headers")));
        }
        let done = matches!(&line[..], b"\r\n" | b"\n" | b"");
        all.extend_from_slice(&line);
        if done {
            return Ok(all);
        }
    }
}

/// `email.parser`가 헤더 덩어리에서 뽑는 (이름, 값) 목록.
fn parse_headers(raw: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    // 줄은 `\r\n`, `\r`, `\n`에서 끊긴다.
    let mut lines: Vec<&[u8]> = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < raw.len() {
        let byte = raw[at];
        at += 1;
        if byte == b'\r' && raw.get(at) == Some(&b'\n') {
            at += 1;
        }
        if byte == b'\r' || byte == b'\n' {
            lines.push(&raw[start..at]);
            start = at;
        }
    }
    if start < raw.len() {
        lines.push(&raw[start..]);
    }
    // `^(From |[\041-\071\073-\176]*:|[\t ])`에 맞지 않는 줄에서 헤더가 끝난다.
    let looks_like_header = |line: &&[u8]| {
        let name = line.iter().take_while(|byte| matches!(**byte, 0x21..=0x39 | 0x3B..=0x7E)).count();
        line.starts_with(b"From ") || line.get(name) == Some(&b':') || matches!(line[0], b' ' | b'\t')
    };
    let lines: Vec<&[u8]> = lines.into_iter().take_while(looks_like_header).collect();

    let mut headers: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut current: Option<(Vec<u8>, Vec<u8>)> = None;
    let finish = |current: &mut Option<(Vec<u8>, Vec<u8>)>, headers: &mut Vec<(Vec<u8>, Vec<u8>)>| {
        if let Some((name, mut value)) = current.take() {
            while matches!(value.last(), Some(b'\r' | b'\n')) {
                value.pop();
            }
            headers.push((name, value));
        }
    };
    for (number, line) in lines.iter().enumerate() {
        if matches!(line[0], b' ' | b'\t') {
            // 이어지는 줄. 붙을 헤더가 없으면 버린다.
            if let Some((_, value)) = current.as_mut() {
                value.extend_from_slice(line);
            }
            continue;
        }
        finish(&mut current, &mut headers);
        if line.starts_with(b"From ") {
            if number != 0 && number == lines.len() - 1 {
                return headers;
            }
            continue;
        }
        let colon = line.iter().position(|byte| *byte == b':').unwrap_or(0);
        if colon == 0 {
            continue;
        }
        let value_start = line[colon + 1..].iter().position(|byte| !matches!(*byte, b' ' | b'\t'));
        let value = value_start.map_or(Vec::new(), |offset| line[colon + 1 + offset..].to_vec());
        current = Some((line[..colon].to_vec(), value));
    }
    finish(&mut current, &mut headers);
    headers
}

fn header<'a>(headers: &'a [(Vec<u8>, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    headers.iter().find(|entry| entry.0.eq_ignore_ascii_case(name.as_bytes())).map(|entry| &entry.1[..])
}

fn incomplete(read: usize) -> PyError {
    PyError::other(format!("IncompleteRead({read} bytes read)"))
}

/// `HTTPResponse._read_chunked`.
fn read_chunked(reader: &mut Reader) -> Result<Vec<u8>, PyError> {
    let mut body: Vec<u8> = Vec::new();
    let mut first = true;
    loop {
        if !first && reader.read(Some(2))?.len() < 2 {
            // 조각 끝의 CRLF.
            return Err(incomplete(body.len()));
        }
        first = false;
        let mut line = reader.line(MAX_LINE + 1)?;
        if line.len() > MAX_LINE {
            return Err(line_too_long("chunk size"));
        }
        if let Some(extension) = line.iter().position(|byte| *byte == b';') {
            line.truncate(extension);
        }
        let Ok((negative, size)) = pyjson::int_from_hex_bytes(&line) else {
            return Err(incomplete(body.len()));
        };
        if size == Some(0) {
            // 꼬리 헤더는 읽고 버린다.
            loop {
                let trailer = reader.line(MAX_LINE + 1)?;
                if trailer.len() > MAX_LINE {
                    return Err(line_too_long("trailer line"));
                }
                if matches!(&trailer[..], b"\r\n" | b"\n" | b"") {
                    return Ok(body);
                }
            }
        }
        if negative {
            match size {
                // `read(-1)`은 끝까지 읽는다.
                Some(1) => body.extend_from_slice(&reader.read(None)?),
                Some(size) if size <= 1 << 63 => return Err(PyError::value("read length must be non-negative or -1")),
                _ => return Err(PyError::other("cannot fit 'int' into an index-sized integer")),
            }
            continue;
        }
        // 적힌 크기가 아무리 커도 상한까지만 읽는다. 그보다 먼저 끝나면 조각이 모자란 것이다.
        let chunk = reader.read(size)?;
        if size.is_none_or(|size| (chunk.len() as u64) < size) {
            return Err(incomplete(body.len()));
        }
        body.extend_from_slice(&chunk);
    }
}

/// 2xx가 아닌 응답이 되는 오류. Redirect는 따라가지 않는다.
fn http_failure(code: u64, reason: &PyStr, headers: &[(Vec<u8>, Vec<u8>)]) -> PyError {
    let code = code as u32;
    if matches!(code, 301 | 302 | 303 | 307 | 308) {
        if let Some(location) = header(headers, "location").or_else(|| header(headers, "uri")) {
            let location = PyStr::from_latin1(location);
            let (rebuilt, scheme) = match url::reassemble(&location.to_vec()) {
                Ok(parts) => parts,
                Err(error) => return error,
            };
            let scheme = PyStr::from_chars(scheme);
            if !["http", "https", "ftp", ""].iter().any(|allowed| scheme.eq_str(allowed)) {
                let mut message = reason.clone();
                message.push_str(" - Redirection to url '");
                message.push_py(&location);
                message.push_str("' is not allowed");
                return PyError::http(code, &message);
            }
            // `urljoin`이 새 주소를 한 번 더 해석한다.
            let quoted = url::quote_latin1(&rebuilt);
            if !quoted.is_empty() {
                if let Err(error) = url::urlsplit(&quoted, &[]) {
                    return error;
                }
            }
            return PyError::http(code, &PyStr::from("Runtime redirects are not allowed."));
        }
    }
    PyError::http(code, reason)
}

/// 연결해서 보내고 응답 본문을 읽는다. 응답에서 꺼내는 바이트는 모두 합쳐 `limit`까지다.
pub fn exchange(plan: &Plan, transport: &mut dyn Transport, limit: u64) -> Result<Vec<u8>, PyError> {
    let address = plan.address()?;
    // 연결과 전송의 실패는 `URLError`로 감싸인다.
    let wrapped = |error: SocketError| PyError::url(&error.message, error.refused);
    transport.connect(address).map_err(wrapped)?;
    if let Some(pin) = &plan.pin {
        // _PinnedConnection.connect: TLS가 맺어지고 지문이 맞기 전에는 아무것도 보내지 않는다.
        transport.secure(pin).map_err(wrapped)?;
    }
    for data in &plan.sends {
        transport.send(data).map_err(wrapped)?;
    }

    // HTTPResponse.begin
    let mut reader = Reader { transport, buffer: Vec::new(), position: 0, ended: false, limit, left: limit };
    let (version, status, reason) = loop {
        let (version, status, reason) = read_status(&mut reader)?;
        if status != 100 {
            break (version, status, reason);
        }
        read_header_lines(&mut reader)?;
    };
    let reason = reason.strip();
    if !(version.eq_str("HTTP/1.0") || version.eq_str("HTTP/0.9") || version.starts_with("HTTP/1.")) {
        return Err(PyError::other(version));
    }
    let headers = parse_headers(&read_header_lines(&mut reader)?);
    let chunked = header(&headers, "transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case(b"chunked"));
    let mut length: Option<PyInt> = None;
    if let Some(value) = header(&headers, "content-length").filter(|value| !value.is_empty() && !chunked) {
        length = pyjson::int_from_str(&PyStr::from_latin1(value)).ok().filter(|length| !length.is_negative());
    }
    if status == 204 || status == 304 || (100..200).contains(&status) {
        length = Some(PyInt::from_u64(0));
    }

    // HTTPErrorProcessor
    if !(200..300).contains(&status) {
        return Err(http_failure(status, &reason, &headers));
    }

    // _BoundedResponse.read
    if chunked {
        return read_chunked(&mut reader);
    }
    match length {
        None => reader.read(None),
        Some(length) => {
            // 적어 둔 길이가 상한보다 크면 본문을 읽으러 가지 않는다.
            let wanted = match length.to_u64() {
                Some(wanted) if wanted <= limit => wanted,
                _ => return Err(too_large(limit)),
            };
            let body = reader.read(Some(wanted))?;
            if (body.len() as u64) < wanted {
                let missing = wanted - body.len() as u64;
                return Err(PyError::other(format!("IncompleteRead({} bytes read, {missing} more expected)", body.len())));
            }
            Ok(body)
        }
    }
}

/// 명령 하나를 보내고 Runtime의 응답(JSON)을 돌려준다. `limit`은 응답에서 읽는 바이트의 상한이다.
pub fn call(
    endpoint: &PyStr,
    token_header: &PyStr,
    token: &PyStr,
    pin: Option<&Val>,
    body: &[u8],
    transport: &mut dyn Transport,
    limit: u64,
) -> Result<Val, PyError> {
    let plan = plan(endpoint, token_header, token, pin, body)?;
    let reply = exchange(&plan, transport, limit)?;
    let text = pystr::decode_utf8(&reply).map_err(PyError::value)?;
    pyjson::loads(&text)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// 보낸 것을 적어 두고 정해 둔 응답을 돌려주는 가짜 연결.
    #[derive(Default)]
    pub struct FakeTransport {
        pub connected: Option<SocketAddr>,
        /// `secure`가 받은 지문. TLS는 맺지 않는다.
        pub secured: Option<[u8; 32]>,
        pub sent: Vec<Vec<u8>>,
        pub reply: Vec<u8>,
        pub position: usize,
    }

    impl Transport for FakeTransport {
        fn connect(&mut self, address: SocketAddr) -> Result<(), SocketError> {
            self.connected = Some(address);
            Ok(())
        }

        fn secure(&mut self, pin: &[u8; 32]) -> Result<(), SocketError> {
            self.secured = Some(*pin);
            Ok(())
        }

        fn send(&mut self, data: &[u8]) -> Result<(), SocketError> {
            self.sent.push(data.to_vec());
            Ok(())
        }

        fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, SocketError> {
            // 일부러 조금씩 내준다.
            let count = buffer.len().min(self.reply.len() - self.position).min(7);
            buffer[..count].copy_from_slice(&self.reply[self.position..self.position + count]);
            self.position += count;
            Ok(count)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeTransport;
    use super::*;

    fn run(endpoint: &str, header_name: &str, reply: &[u8]) -> (FakeTransport, Result<Val, PyError>) {
        run_pinned(endpoint, header_name, None, reply)
    }

    fn run_pinned(endpoint: &str, header_name: &str, pin: Option<&Val>, reply: &[u8]) -> (FakeTransport, Result<Val, PyError>) {
        let mut transport = FakeTransport { reply: reply.to_vec(), ..Default::default() };
        let result = call(
            &PyStr::from(endpoint),
            &PyStr::from(header_name),
            &PyStr::from("secret"),
            pin,
            b"{\"protocol\":1}",
            &mut transport,
            MAX_RESPONSE_BYTES,
        );
        (transport, result)
    }

    #[test]
    fn sends_what_urllib_sends() {
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
        let (transport, result) = run("http://127.0.0.1:8123/rpc", "X-Game-Runtime-Token", reply);
        assert_eq!(pyjson::dumps(&result.unwrap(), pyjson::BODY).to_string_lossy(), "{\"ok\":true}");
        assert_eq!(transport.connected.unwrap().to_string(), "127.0.0.1:8123");
        let expected = format!(
            "POST /rpc HTTP/1.1\r\nAccept-Encoding: identity\r\nContent-Length: 14\r\nHost: 127.0.0.1:8123\r\n\
             User-Agent: {USER_AGENT}\r\nContent-Type: application/json\r\nX-Game-Runtime-Token: secret\r\n\
             Connection: close\r\n\r\n"
        );
        assert_eq!(String::from_utf8_lossy(&transport.sent[0]), expected);
        assert_eq!(transport.sent[1], b"{\"protocol\":1}");
        assert_eq!(transport.sent.len(), 2);
    }

    #[test]
    fn refuses_endpoints_without_connecting() {
        let message = |endpoint: &str| {
            let (transport, result) = run(endpoint, "X-Token", b"");
            assert!(transport.connected.is_none(), "{endpoint} connected");
            result.unwrap_err().message.to_string_lossy()
        };
        for endpoint in ["ftp://127.0.0.1/rpc", "file://127.0.0.1/C:/secret.json", "data://127.0.0.1/x", "gopher://127.0.0.1/rpc"] {
            assert_eq!(message(endpoint), SCHEME_MESSAGE, "{endpoint}");
        }
        // 지문이 없는 https는 연결하지 않는다.
        assert_eq!(message("https://127.0.0.1/rpc"), PIN_MESSAGE);
        assert_eq!(message("http://user@127.0.0.1/rpc"), HOST_MESSAGE);
        assert_eq!(message("http://[::1%eth0]/rpc"), HOST_MESSAGE);
        assert_eq!(message("http://127.0.0.1:%38%30/rpc"), HOST_MESSAGE);
        assert_eq!(message("http://127.0.0.1:99999/rpc"), PORT_MESSAGE);
        assert_eq!(message("http://127.0.0.1:8_0/rpc"), PORT_MESSAGE);
        assert_eq!(message("http://127.0.0.1:abc/rpc"), "nonnumeric port: 'abc'");
    }

    #[test]
    fn pins_https_endpoints_before_sending() {
        let reply = b"HTTP/1.1 200 OK\r\n\r\n[1]";
        let outcome = |result: Result<Val, PyError>| result.map(|_| ()).map_err(|error| error.message.to_string_lossy());

        // 대소문자를 가리지 않는 16진수 64자리. 포트를 적지 않으면 443이다.
        let (transport, result) = run_pinned("https://127.0.0.1/rpc", "X-Token", Some(&Val::str(&"aB".repeat(32))), reply);
        assert_eq!(outcome(result), Ok(()));
        assert_eq!(transport.connected.unwrap().to_string(), "127.0.0.1:443");
        assert_eq!(transport.secured, Some([0xAB; 32]));
        assert_eq!(transport.sent.len(), 2);

        // http에서는 지문 칸을 보지 않고 TLS도 맺지 않는다.
        let (transport, result) = run_pinned("http://127.0.0.1/rpc", "X-Token", Some(&Val::int(7)), reply);
        assert_eq!(outcome(result), Ok(()));
        assert_eq!(transport.connected.unwrap().to_string(), "127.0.0.1:80");
        assert_eq!(transport.secured, None);

        // 모양이 다른 지문은 연결하기 전에 거절한다.
        let odd = [
            Val::Null,
            Val::int(7),
            Val::str(""),
            Val::str(&"ab".repeat(31)),
            Val::str(&"ab".repeat(33)),
            Val::str(&format!("{}g", "a".repeat(63))),
            Val::str(&format!("{}\n", "a".repeat(64))),
            Val::str(&format!("{}\u{0661}", "a".repeat(63))),
        ];
        for pin in &odd {
            let (transport, result) = run_pinned("https://127.0.0.1:8123/rpc", "X-Token", Some(pin), reply);
            assert_eq!(outcome(result), Err(PIN_MESSAGE.to_string()), "{pin:?}");
            assert!(transport.connected.is_none(), "{pin:?} connected");
        }

        // 주소 검사는 http와 같고, 지문 칸 검사보다 `%` 검사가 먼저다.
        let (_, result) = run_pinned("https://[::1%25eth0]/rpc", "X-Token", None, reply);
        assert_eq!(outcome(result), Err(HOST_MESSAGE.to_string()));
    }

    /// 한 건을 돌려 (결과, 가짜 연결에서 가져간 바이트 수)를 낸다.
    fn bounded(reply: &[u8], limit: u64) -> (String, usize) {
        let mut transport = FakeTransport { reply: reply.to_vec(), ..Default::default() };
        let plan = plan(&PyStr::from("http://127.0.0.1:1/rpc"), &PyStr::from("X-Token"), &PyStr::from("secret"), None, b"{}").unwrap();
        let outcome = match exchange(&plan, &mut transport, limit) {
            Ok(body) => format!("{} bytes", body.len()),
            Err(error) => format!("{:?}: {}", error.class, error.message.to_string_lossy()),
        };
        (outcome, transport.position)
    }

    #[test]
    fn stops_reading_at_the_response_limit() {
        assert_eq!(MAX_RESPONSE_BYTES, 67_108_864);
        let too_large = |limit: u64| format!("Os: Runtime response is larger than {limit} bytes.");
        let body = vec![b'x'; 5000];

        // 상태 줄과 헤더도 센다: 응답 전체가 상한과 같으면 읽고, 한 바이트 모자라면 거절한다.
        let sized = [&b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n"[..], &body[..]].concat();
        let total = sized.len() as u64;
        assert_eq!(bounded(&sized, total).0, "5000 bytes");
        assert_eq!(bounded(&sized, total - 1).0, too_large(total - 1));

        // 길이를 적지 않은 본문, 조각 전송, 끝없이 이어지는 `100 Continue`도 상한을 넘긴 데서 멈춘다.
        // 본문은 한 바이트, 줄은 그 줄 하나까지만 더 읽는다(가짜 연결은 한 번에 7바이트까지 내준다).
        let unbounded = [&b"HTTP/1.1 200 OK\r\n\r\n"[..], &body[..]].concat();
        let chunked = [&b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1388\r\n"[..], &body[..], b"\r\n0\r\n\r\n"].concat();
        let continues = b"HTTP/1.1 100 Continue\r\n\r\n".repeat(400);
        for (reply, slack) in [(&unbounded, 8), (&chunked, 8), (&continues, 32)] {
            let (outcome, pulled) = bounded(reply, 300);
            assert_eq!(outcome, too_large(300));
            assert!(pulled <= 300 + slack, "pulled {pulled}");
        }
        assert_eq!(bounded(&unbounded, unbounded.len() as u64).0, "5000 bytes");
        assert_eq!(bounded(&chunked, chunked.len() as u64).0, "5000 bytes");

        // 적어 둔 길이가 상한을 넘으면 본문을 읽으러 가지 않는다. 남은 양이 아니라 상한과 견준다.
        for length in ["301", "99999999999999999999"] {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            let (outcome, pulled) = bounded(&[head.as_bytes(), &body[..]].concat(), 300);
            assert_eq!(outcome, too_large(300));
            assert!(pulled <= head.len() + 8, "pulled {pulled} of a {} byte head", head.len());
        }
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 300\r\n\r\nabc";
        assert_eq!(bounded(short, 300).0, "Other: IncompleteRead(3 bytes read, 297 more expected)");

        // 아주 큰 조각 크기는 그만큼의 자리를 잡지 않는다. 본문이 먼저 끝나면 모자란 조각이다.
        let huge = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffffff\r\nabc";
        assert_eq!(bounded(huge, 300).0, "Other: IncompleteRead(0 bytes read)");

        // 2xx가 아니면 본문을 읽지 않으므로 상태 오류가 먼저다.
        let denied = b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 99999999999999999999\r\n\r\n";
        assert_eq!(bounded(denied, 300).0, "Http { code: 401 }: HTTP Error 401: Unauthorized");
    }

    #[test]
    fn reads_replies_like_http_client() {
        let outcome = |reply: &[u8]| match run("http://127.0.0.1:1/rpc", "X-Token", reply).1 {
            Ok(value) => pyjson::dumps(&value, pyjson::BODY).to_string_lossy(),
            Err(error) => format!("{:?}: {}", error.class, error.message.to_string_lossy()),
        };
        assert_eq!(outcome(b"HTTP/1.1 200 OK\r\n\r\n[1]"), "[1]");
        assert_eq!(outcome(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n[1,\r\n2\r\n2]\r\n0\r\n\r\n"), "[1,2]");
        assert_eq!(outcome(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n\r\n7"), "7");
        assert_eq!(outcome(b""), "Os: Remote end closed connection without response");
        assert_eq!(outcome(b"HTTP/1.1 401 Unauthorized\r\n\r\n"), "Http { code: 401 }: HTTP Error 401: Unauthorized");
        assert_eq!(
            outcome(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/x\r\n\r\n"),
            "Http { code: 302 }: HTTP Error 302: Runtime redirects are not allowed."
        );
        assert_eq!(outcome(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n[1]"), "Other: IncompleteRead(3 bytes read, 2 more expected)");
        assert_eq!(outcome(b"HTTP/2 200 OK\r\n\r\n"), "Other: HTTP/2");
        assert_eq!(outcome(b"garbage\r\n"), "Other: garbage\r\n");
    }
}
