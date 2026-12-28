//! Session Descriptor를 읽고 찾고, 그 Session의 Runtime Adapter로 명령을 보낸다.
//!
//! Python Host의 `load_json`, `RuntimeClient`, `DiscoveringRuntimeClient`, `discover_session_file`과 같은 순서로 일한다.

use crate::pycompat::errors::PyError;
use crate::connect::http::{self, Transport};
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pypath::{self, PyPath};
use crate::pycompat::pystr::{self, PyStr};
use crate::connect::url;

/// `open(path, encoding="utf-8-sig").read()`: BOM 하나를 떼고, 줄 끝을 `\n`으로 바꾼다.
fn decode_text(bytes: &[u8]) -> Result<PyStr, PyError> {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let body = if bytes.len() < 3 && BOM.starts_with(bytes) {
        // BOM의 앞부분만 있는 파일은 빈 글로 읽힌다.
        &[][..]
    } else {
        bytes.strip_prefix(BOM).unwrap_or(bytes)
    };
    let text = pystr::decode_utf8(body).map_err(PyError::value)?;
    let mut translated = Vec::with_capacity(text.as_bytes().len());
    let mut bytes = text.as_bytes().iter().peekable();
    while let Some(byte) = bytes.next() {
        if *byte == b'\r' {
            if bytes.peek() == Some(&&b'\n') {
                bytes.next();
            }
            translated.push(b'\n');
        } else {
            translated.push(*byte);
        }
    }
    Ok(PyStr::from_inner(translated))
}

/// `load_json(path)`: JSON 객체가 든 파일을 읽는다.
pub fn load_json(path: &PyPath) -> Result<Val, PyError> {
    let value = pyjson::loads(&decode_text(&pypath::read_file(path)?)?)?;
    if value.as_dict().is_none() {
        let mut message = PyStr::from("Expected a JSON object: ");
        message.push_py(path.as_str());
        return Err(PyError::value(message));
    }
    Ok(value)
}

fn text_or(session: &Dict, key: &str, default: &str) -> PyStr {
    session.get(key).map_or_else(|| PyStr::from(default), Val::py_str)
}

fn required(session: &Dict, key: &str) -> Result<PyStr, PyError> {
    // 없으면 KeyError이고, 그 문장은 키의 repr이다.
    session.get(key).map(Val::py_str).ok_or_else(|| PyError::other(format!("'{key}'")))
}

/// Descriptor 하나에 붙은 Runtime 연결 정보.
pub struct RuntimeClient {
    pub session_file: PyPath,
    /// 마지막으로 읽었을 때의 수정 시각.
    pub session_mtime: Option<u64>,
    endpoint: PyStr,
    token: PyStr,
    token_header: PyStr,
    /// Descriptor의 `tlsCertificateSha256` 값 그대로. https endpoint에서만 쓰고, 모양 검사는 요청을 만들 때 한다.
    tls_pin: Option<Val>,
}

impl RuntimeClient {
    pub fn new(session_file: PyPath) -> Result<RuntimeClient, PyError> {
        let mut client = RuntimeClient {
            session_file,
            session_mtime: None,
            endpoint: PyStr::new(),
            token: PyStr::new(),
            token_header: PyStr::new(),
            tls_pin: None,
        };
        client.reload()?;
        Ok(client)
    }

    /// `_reload_session`. Python처럼 읽은 만큼 차례로 바꾼다.
    fn reload(&mut self) -> Result<(), PyError> {
        let loaded = load_json(&self.session_file)?;
        let Some(session) = loaded.as_dict() else { return Ok(()) };
        self.apply(session)?;
        self.session_mtime = Some(pypath::modified(&self.session_file)?);
        Ok(())
    }

    fn apply(&mut self, session: &Dict) -> Result<(), PyError> {
        let endpoint = required(session, "endpoint")?;
        url::check_endpoint(&endpoint)?;
        let slash = '/' as u32;
        let mut base = endpoint.to_vec();
        while base.last() == Some(&slash) {
            base.pop();
        }
        base.push(slash);
        base.extend(text_or(session, "rpcPath", "/rpc").chars().skip_while(|code| *code == slash));
        self.endpoint = PyStr::from_chars(base);
        self.token = required(session, "token")?;
        self.token_header = text_or(session, "tokenHeader", "X-Game-Runtime-Token");
        self.tls_pin = session.get("tlsCertificateSha256").cloned();
        Ok(())
    }

    /// `call`: Descriptor가 바뀌었으면 다시 읽고, 명령 하나를 보낸다.
    pub fn call(&mut self, command: &PyStr, payload: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        if Some(pypath::modified(&self.session_file)?) != self.session_mtime {
            self.reload()?;
        }
        self.send(command, payload, transport, http::MAX_RESPONSE_BYTES)
    }

    /// Descriptor를 다시 읽지 않고, 처음 읽은 연결 정보로만 보낸다.
    /// Descriptor가 다른 Session의 것으로 바뀌어도 그쪽으로 따라가지 않는다.
    pub fn call_as_loaded(&self, command: &PyStr, payload: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        self.send(command, payload, transport, http::MAX_RESPONSE_BYTES)
    }

    fn send(&self, command: &PyStr, payload: &Val, transport: &mut dyn Transport, limit: u64) -> Result<Val, PyError> {
        let mut request = Dict::new();
        request.set("protocol", Val::int(1));
        request.set("command", Val::Str(command.clone()));
        request.set("payload", payload.clone());
        let body = pyjson::dumps(&Val::Dict(request), pyjson::BODY);
        http::call(&self.endpoint, &self.token_header, &self.token, self.tls_pin.as_ref(), body.as_bytes(), transport, limit)
    }
}

/// `_session_search_patterns`.
fn search_patterns(session_name: &PyStr) -> Vec<PyStr> {
    let name = PyPath::new(session_name).name();
    let mut patterns = vec![name.clone()];
    if name.chars().any(|code| "*?[]".chars().any(|special| special as u32 == code)) {
        return patterns;
    }
    let (stem, suffix) = pypath::stem_of_name(&name);
    let mut suffixed = stem;
    suffixed.push_str("-*");
    suffixed.push_py(&suffix);
    if suffixed != name {
        patterns.push(suffixed);
    }
    patterns
}

/// 찾을 때 거르는 조건.
#[derive(Clone, Default)]
pub struct Selection {
    pub product: Option<PyStr>,
    pub instance: Option<PyStr>,
    pub role: Option<PyStr>,
}

impl Selection {
    /// `_descriptor_matches`.
    fn matches(&self, path: &PyPath, session: &Dict) -> bool {
        if self.product.as_ref().is_some_and(|product| text_or(session, "product", "") != *product) {
            return false;
        }
        if let Some(instance) = &self.instance {
            let (file_stem, _) = pypath::stem_of_name(&path.name());
            let mut expected_suffix = PyStr::from("-");
            expected_suffix.push_py(instance);
            let stem_matches = file_stem.as_bytes().ends_with(expected_suffix.as_bytes());
            if text_or(session, "instanceId", "") != *instance && !stem_matches {
                return false;
            }
        }
        !self.role.as_ref().is_some_and(|role| text_or(session, "role", "") != *role)
    }

    /// `_matching_descriptors`: 읽을 수 있고 조건에 맞는 것만 찾은 순서대로 남긴다.
    fn matching(&self, found: Vec<PyPath>) -> Result<Vec<PyPath>, PyError> {
        let mut candidates = Vec::new();
        let mut seen: Vec<PyStr> = Vec::new();
        for path in found {
            let identity = pypath::identity(&path);
            if seen.contains(&identity) {
                continue;
            }
            seen.push(identity);
            let session = match load_json(&path) {
                Ok(session) => session,
                Err(error) if error.is_bridge_error() => continue,
                Err(error) => return Err(error),
            };
            if session.as_dict().is_some_and(|session| self.matches(&path, session)) {
                candidates.push(path);
            }
        }
        Ok(candidates)
    }

    fn describe(&self) -> PyStr {
        let mut filters: Vec<PyStr> = Vec::new();
        for (label, value) in [("product=", &self.product), ("instance=", &self.instance), ("role=", &self.role)] {
            if let Some(value) = value {
                let mut filter = PyStr::from(label);
                filter.push_py(&pystr::repr(value));
                filters.push(filter);
            }
        }
        let mut out = PyStr::new();
        for (index, filter) in filters.iter().enumerate() {
            out.push_str(if index == 0 { " (" } else { ", " });
            out.push_py(filter);
        }
        if !filters.is_empty() {
            out.push_str(")");
        }
        out
    }
}

/// `discover_session_file`: 두 단계 아래를 먼저 보고, 없을 때만 전체를 훑는다.
pub fn discover_session_file(root: &PyPath, session_name: &PyStr, selection: &Selection) -> Result<PyPath, PyError> {
    let patterns = search_patterns(session_name);
    let mut found = Vec::new();
    for pattern in &patterns {
        let mut nested = PyStr::from("*/*/");
        nested.push_py(pattern);
        found.extend(pypath::glob(root, &nested)?);
    }
    let mut candidates = selection.matching(found)?;
    if candidates.is_empty() {
        let mut found = Vec::new();
        for pattern in &patterns {
            found.extend(pypath::rglob(root, pattern)?);
        }
        candidates = selection.matching(found)?;
    }
    if candidates.is_empty() {
        let mut message = PyStr::from("No runtime session matching '");
        message.push_py(session_name);
        message.push_str("'");
        message.push_py(&selection.describe());
        message.push_str(" was found under ");
        message.push_py(root.as_str());
        message.push_str(".");
        return Err(PyError::os(message));
    }
    // `max(candidates, key=mtime)`: 같은 시각이면 먼저 찾은 것.
    let mut newest: Option<(u64, PyPath)> = None;
    for candidate in candidates {
        let modified = pypath::modified(&candidate)?;
        if newest.as_ref().is_none_or(|(best, _)| modified > *best) {
            newest = Some((modified, candidate));
        }
    }
    newest.map(|(_, path)| path).ok_or_else(|| PyError::other("no candidate"))
}

/// Session Descriptor를 한 번 찾아 기억하고, 바뀌거나 호출이 실패하면 다시 찾는다.
pub struct DiscoveringClient {
    root: PyPath,
    /// `None`이면 Python에서 `Path(session_name)`이 TypeError를 내는 값이다.
    session_name: Option<PyStr>,
    selection: Selection,
    client: Option<RuntimeClient>,
    /// 기억해도 되는 Descriptor의 수정 시각. `None`이면 이번 호출에만 쓴다.
    selected_mtime: Option<u64>,
}

impl DiscoveringClient {
    pub fn new(root: PyPath, session_name: Option<PyStr>, selection: Selection) -> DiscoveringClient {
        DiscoveringClient { root, session_name, selection, client: None, selected_mtime: None }
    }

    fn forget(&mut self) {
        self.client = None;
        self.selected_mtime = None;
    }

    /// `_discover`.
    fn discover(&mut self) -> Result<(), PyError> {
        let Some(session_name) = &self.session_name else {
            return Err(PyError::other(
                "argument should be a str or an os.PathLike object where __fspath__ returns a str, not 'list'",
            ));
        };
        let session_file = discover_session_file(&self.root, session_name, &self.selection)?;
        // 탐색이 읽은 뒤에 파일이 다시 쓰였을 수 있다. 다시 읽어 조건을 확인하고,
        // 그 확인 전부터 RuntimeClient가 읽은 뒤까지 수정 시각이 그대로일 때만 기억한다.
        let mtime_before = pypath::modified(&session_file).ok();
        let confirmed = match load_json(&session_file) {
            Ok(session) => session.as_dict().is_some_and(|session| self.selection.matches(&session_file, session)),
            Err(error) if error.is_bridge_error() => false,
            Err(error) => return Err(error),
        };
        let client = RuntimeClient::new(session_file)?;
        self.selected_mtime = if confirmed && mtime_before == client.session_mtime { client.session_mtime } else { None };
        self.client = Some(client);
        Ok(())
    }

    /// `_call_discovered`: 방금 찾은 Session으로 보낸다. 실패하면 기억을 지운다.
    fn call_discovered(&mut self, command: &PyStr, payload: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        let Some(client) = self.client.as_mut() else { return Err(PyError::other("no session")) };
        let result = client.call(command, payload, transport);
        if result.is_err() {
            self.forget();
        }
        result
    }

    pub fn call(&mut self, command: &PyStr, payload: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        let unchanged = self
            .client
            .as_ref()
            .is_some_and(|client| pypath::modified(&client.session_file).is_ok_and(|now| Some(now) == self.selected_mtime));
        if !unchanged {
            // Descriptor가 사라졌거나 다시 쓰였으면 선택 규칙을 처음부터 다시 적용한다.
            self.forget();
        }
        let Some(mut remembered) = self.client.take() else {
            self.discover()?;
            return self.call_discovered(command, payload, transport);
        };
        let rejection = match remembered.call(command, payload, transport) {
            Ok(result) => {
                self.client = Some(remembered);
                return Ok(result);
            }
            Err(error) => error,
        };
        self.forget();
        if !rejection.rejected_before_execution() {
            // 명령이 실행됐을 수 있는 실패는 다시 보내지 않는다.
            return Err(rejection);
        }
        // 기억한 Session이 명령을 실행하지 않고 거절했다.
        // 같은 호출 안에서 다시 찾고, 다른 Session이 잡히면 한 번만 다시 보낸다.
        self.discover()?;
        let same = self.client.as_ref().is_some_and(|client| {
            client.session_file == remembered.session_file && client.session_mtime == remembered.session_mtime
        });
        if same {
            self.forget();
            return Err(rejection);
        }
        self.call_discovered(command, payload, transport)
    }
}

/// Host가 쓰는 두 가지 연결 방식.
pub enum Client {
    Fixed(RuntimeClient),
    Discovering(DiscoveringClient),
}

impl Client {
    pub fn call(&mut self, command: &PyStr, payload: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        match self {
            Client::Fixed(client) => client.call(command, payload, transport),
            Client::Discovering(client) => client.call(command, payload, transport),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::http::testing::FakeTransport;

    fn latin1(text: &PyStr) -> Vec<u8> {
        text.chars().map(|code| code as u8).collect()
    }

    fn text_of<'a>(value: &'a Dict, key: &str) -> &'a PyStr {
        match value.get(key) {
            Some(Val::Str(text)) => text,
            other => panic!("{key} is {other:?}"),
        }
    }

    /// 표의 `reply`: 글자 하나가 바이트 하나이고, `[[글자, 반복 수], ...]` 꼴이면 이어 붙인다.
    fn reply_bytes(value: &Val) -> Vec<u8> {
        match value {
            Val::Str(text) => latin1(text),
            Val::List(parts) => parts
                .iter()
                .flat_map(|part| match part {
                    Val::List(pair) => match (&pair[0], &pair[1]) {
                        (Val::Str(text), Val::Int(count)) => latin1(text).repeat(count.to_u64().unwrap() as usize),
                        other => panic!("reply part is {other:?}"),
                    },
                    other => panic!("reply part is {other:?}"),
                })
                .collect(),
            other => panic!("reply is {other:?}"),
        }
    }

    /// 표는 기본 User-Agent 값을 `{UA}`로 적어 둔다.
    fn with_user_agent(mut send: Vec<u8>) -> Vec<u8> {
        let mark = b"User-Agent: {UA}\r\n";
        if let Some(at) = send.windows(mark.len()).position(|window| window == mark) {
            send.splice(at..at + mark.len(), format!("User-Agent: {}\r\n", http::USER_AGENT).into_bytes());
        }
        send
    }

    #[test]
    fn reads_files_like_python() {
        let text = |bytes: &[u8]| decode_text(bytes).map(|text| text.to_string_lossy()).map_err(|error| error.message.to_string_lossy());
        assert_eq!(text(b"\xEF\xBB\xBF{}\r\n"), Ok("{}\n".to_string()));
        assert_eq!(text(b"a\rb\r\nc\n\r"), Ok("a\nb\nc\n\n".to_string()));
        assert_eq!(text(b"\xEF\xBB"), Ok(String::new()));
        assert_eq!(text(b"\xEF\xBB\xBF\xEF\xBB\xBF"), Ok("\u{feff}".to_string()));
        assert_eq!(text(b"\xEF\xBB\xBFa\xFF"), Err("'utf-8' codec can't decode byte 0xff in position 1: invalid start byte".to_string()));
        assert_eq!(text(b"\xEF\xBBa"), Err("'utf-8' codec can't decode bytes in position 0-1: invalid continuation byte".to_string()));
    }

    #[test]
    fn builds_search_patterns_like_python() {
        let patterns = |name: &str| search_patterns(&PyStr::from(name)).iter().map(PyStr::to_string_lossy).collect::<Vec<_>>();
        assert_eq!(patterns("s.json"), ["s.json", "s-*.json"]);
        assert_eq!(patterns("dir/a.b.json"), ["a.b.json", "a.b-*.json"]);
        assert_eq!(patterns("s*.json"), ["s*.json"]);
        assert_eq!(patterns(""), ["", "-*"]);
        assert_eq!(patterns(".hidden"), [".hidden", ".hidden-*"]);
    }

    /// 0.6.0의 Python Host `RuntimeClient`를 가짜 소켓으로 돌려 적은 표. 0.6.0에서 굳혔고 만드는 도구는 저장소에 없다.
    const CALLS: &str = include_str!("../../testdata/python312_calls.jsonl");

    #[test]
    fn calls_like_the_python_host() {
        let mut wrong = Vec::new();
        let mut checked = 0;
        for line in CALLS.lines().filter(|line| !line.starts_with('#')) {
            let case = pyjson::loads(&PyStr::from(line)).unwrap();
            let case = case.as_dict().unwrap();
            let python = case.get("python").and_then(Val::as_dict).unwrap();
            let outcome = |kind: &str, text: &PyStr| format!("{kind}: {}", pystr::repr(text).to_string_lossy());
            let expected = outcome(&text_of(python, "kind").to_string_lossy(), text_of(python, "text"));
            let expected_sends: Vec<Vec<u8>> = match python.get("sends") {
                Some(Val::List(sends)) => sends.iter().map(|send| with_user_agent(latin1(&send.py_str()))).collect(),
                _ => Vec::new(),
            };
            let expected_target = python.get("target").filter(|target| !target.is_null()).map(|target| target.py_str().to_string_lossy());
            // TLS를 맺으려 한 건에만 있는 칸: 그때 넘어간 지문(소문자 16진수).
            let expected_pin = python.get("pin").map(|pin| pin.py_str().to_string_lossy());
            // 이 건에서만 쓰는 응답 상한. 없으면 기본값이다.
            let limit = match case.get("limit") {
                Some(Val::Int(limit)) => limit.to_u64().unwrap(),
                None => http::MAX_RESPONSE_BYTES,
                other => panic!("limit is {other:?}"),
            };

            let mut client = RuntimeClient {
                session_file: PyPath::new(&PyStr::from("unused")),
                session_mtime: None,
                endpoint: PyStr::new(),
                token: PyStr::new(),
                token_header: PyStr::new(),
                tls_pin: None,
            };
            let mut transport = FakeTransport { reply: reply_bytes(case.get("reply").unwrap()), ..Default::default() };
            let session = case.get("session").and_then(Val::as_dict).unwrap();
            let result = client
                .apply(session)
                .and_then(|()| client.send(text_of(case, "command"), case.get("payload").unwrap(), &mut transport, limit));
            let got = match &result {
                Ok(value) => outcome("ok", &pyjson::dumps(value, pyjson::TEXT)),
                Err(error) if error.rejected_before_execution() => outcome("rejected", &error.message),
                Err(error) if error.is_bridge_error() => outcome("bridge", &error.message),
                Err(error) => outcome("other", &error.message),
            };
            let got_target = transport.connected.map(|address| address.to_string());
            let got_pin = transport.secured.map(|pin| pin.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
            checked += 1;
            if got != expected || transport.sent != expected_sends || got_target != expected_target || got_pin != expected_pin {
                wrong.push(format!(
                    "{}\n  got      {got} to {got_target:?} pin {got_pin:?} sends {:?}\n  expected {expected} to {expected_target:?} pin {expected_pin:?} sends {:?}",
                    line.chars().take(400).collect::<String>(),
                    transport.sent.iter().map(|send| pystr::repr_bytes(send)).collect::<Vec<_>>(),
                    expected_sends.iter().map(|send| pystr::repr_bytes(send)).collect::<Vec<_>>(),
                ));
            }
        }
        assert!(checked > 2000, "only {checked} cases");
        assert!(wrong.is_empty(), "{} of {checked} wrong, first:\n{}", wrong.len(), wrong[..wrong.len().min(40)].join("\n"));
    }
}
