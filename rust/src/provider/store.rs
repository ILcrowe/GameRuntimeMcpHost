//! 세션이 파일에 남기는 것과 답을 다루는 작은 도구.
//!
//! 대화 기록(JSONL, 덧붙이기만 한다), AI 프로그램의 대화 ID를 적어 두는 파일, 게임이 준 기한에서
//! 남은 시간 계산, 답 글에서 JSON 한 덩이 꺼내기. 파일의 모양은 Python 세션이 쓰던 것과 같다.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::provider::Failure;
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::{self, PyStr};

/// 기한에서 미리 떼어 두는 시간(초). 답을 게임에 돌려보낼 틈이다.
const DEADLINE_MARGIN_SECONDS: f64 = 0.5;
/// 대화 기록에서 메모리에 들고 있는 끝부분의 최소 개수.
const MIN_TAIL_CAPACITY: usize = 8;
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

fn unix_seconds() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

fn unix_ms() -> u64 {
    (unix_seconds() * 1000.0) as u64
}

/// AI 프로그램에 줄 수 있는 시간(초). 게임이 준 기한(`deadline_unix_ms`, 0이면 없음)이 있으면
/// 남은 시간과 `maximum_seconds` 가운데 짧은 쪽이다. 기한이 이미 지났으면 시간 넘김이다.
pub fn remaining_request_timeout(deadline_unix_ms: u64, maximum_seconds: f64) -> Result<f64, Failure> {
    if deadline_unix_ms == 0 {
        return Ok(maximum_seconds);
    }
    let remaining = deadline_unix_ms as f64 / 1000.0 - unix_seconds() - DEADLINE_MARGIN_SECONDS;
    if remaining <= 0.0 {
        return Err(Failure::Timeout("Game request deadline elapsed before provider work could finish.".to_string()));
    }
    Ok(maximum_seconds.min(remaining))
}

fn make_parent(path: &Path) -> Result<(), Failure> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent).map_err(|error| Failure::os(&error)),
        _ => Ok(()),
    }
}

/// 한 번 열어 두고 한 줄씩 덧붙이는 대화 기록. AI 프로그램이 달라도 모양이 같다.
pub struct ConversationStream {
    file: Option<File>,
    tail: VecDeque<Dict>,
    capacity: usize,
}

impl ConversationStream {
    pub fn open(path: &Path, tail_capacity: usize) -> Result<Self, Failure> {
        make_parent(path)?;
        let file = OpenOptions::new().append(true).create(true).open(path).map_err(|error| Failure::os(&error))?;
        let capacity = tail_capacity.max(MIN_TAIL_CAPACITY);
        Ok(ConversationStream { file: Some(file), tail: VecDeque::with_capacity(capacity), capacity })
    }

    pub fn append(&mut self, event_type: &str, provider: &str, session_id: &str, payload: Dict) -> Result<(), Failure> {
        let file = self.file.as_mut().ok_or_else(|| Failure::Value("I/O operation on closed file.".to_string()))?;
        let mut record = Dict::new();
        record.set("atUnixMs", Val::int(unix_ms()));
        record.set("type", Val::str(event_type));
        record.set("provider", Val::str(provider));
        record.set("providerSessionId", Val::str(session_id));
        record.set("payload", Val::Dict(payload));
        // Python의 텍스트 모드 파일처럼 줄 끝은 `\r\n`이다.
        let mut line = pyjson::dumps(&Val::Dict(record.clone()), pyjson::LINE).as_bytes().to_vec();
        line.extend_from_slice(b"\r\n");
        file.write_all(&line).and_then(|_| file.flush()).map_err(|error| Failure::os(&error))?;
        if self.tail.len() == self.capacity {
            self.tail.pop_front();
        }
        self.tail.push_back(record);
        Ok(())
    }

    /// 가장 최근 기록 `count`개(적어도 하나)를 오래된 것부터 돌려준다. 지금은 테스트만 부른다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tail(&self, count: usize) -> Vec<Dict> {
        let take = self.tail.len().min(count).max(1);
        self.tail.iter().skip(self.tail.len().saturating_sub(take)).cloned().collect()
    }

    pub fn close(&mut self) {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
    }
}

/// AI 프로그램마다 이어 갈 대화 ID를 적어 두는 작은 파일. 저장 범위 폴더에 함께 둔다.
pub struct SessionIds {
    path: PathBuf,
}

impl SessionIds {
    pub fn new(path: &Path) -> Result<Self, Failure> {
        make_parent(path)?;
        Ok(SessionIds { path: path.to_path_buf() })
    }

    /// 파일을 읽어 JSON 객체로 돌려준다. 없거나 읽을 수 없거나 객체가 아니면 `None`이다.
    fn load(&self) -> Option<Dict> {
        let bytes = std::fs::read(&self.path).ok()?;
        let text = pystr::decode_utf8(bytes.strip_prefix(UTF8_BOM).unwrap_or(&bytes)).ok()?;
        match pyjson::loads(&text) {
            Ok(Val::Dict(data)) => Some(data),
            _ => None,
        }
    }

    /// 적어 둔 대화 ID. 없으면 빈 글이다.
    pub fn read_id(&self, provider: &str) -> String {
        let Some(data) = self.load() else { return String::new() };
        match data.get(provider).and_then(Val::as_dict).and_then(|entry| entry.get("sessionId")) {
            Some(value) if value.truthy() => value.py_str().strip().to_string_lossy(),
            _ => String::new(),
        }
    }

    /// 대화 ID를 적는다. 다른 AI 프로그램의 칸은 그대로 둔다. 임시 파일에 쓴 뒤 바꿔치기한다.
    pub fn write_id(&self, provider: &str, session_id: &str) -> Result<(), Failure> {
        let mut data = self.load().unwrap_or_default();
        let mut entry = Dict::new();
        entry.set("sessionId", Val::str(session_id));
        entry.set("updatedAtUnixMs", Val::int(unix_ms()));
        data.set(provider, Val::Dict(entry));

        let mut temp = self.path.clone().into_os_string();
        temp.push(".tmp");
        let mut text = Vec::new();
        write_indented(&Val::Dict(data), 0, &mut text);
        std::fs::write(&temp, text)
            .and_then(|_| std::fs::rename(&temp, &self.path))
            .map_err(|error| Failure::os(&error))
    }
}

/// `json.dumps(value, ensure_ascii=False, indent=2)`를 Python의 텍스트 모드로 쓴 모양(줄 끝 `\r\n`).
fn write_indented(value: &Val, depth: usize, out: &mut Vec<u8>) {
    fn line_break(depth: usize, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\r\n");
        out.resize(out.len() + depth * 2, b' ');
    }
    match value {
        Val::Dict(fields) if !fields.is_empty() => {
            out.push(b'{');
            for (position, (key, field)) in fields.iter().enumerate() {
                if position > 0 {
                    out.push(b',');
                }
                line_break(depth + 1, out);
                out.extend_from_slice(pyjson::dumps(&Val::Str(key.clone()), pyjson::LINE).as_bytes());
                out.extend_from_slice(b": ");
                write_indented(field, depth + 1, out);
            }
            line_break(depth, out);
            out.push(b'}');
        }
        Val::List(items) if !items.is_empty() => {
            out.push(b'[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(b',');
                }
                line_break(depth + 1, out);
                write_indented(item, depth + 1, out);
            }
            line_break(depth, out);
            out.push(b']');
        }
        other => out.extend_from_slice(pyjson::dumps(other, pyjson::LINE).as_bytes()),
    }
}

/// 답 글에서 가장 바깥 JSON 객체를 꺼낸다. 첫 `{`부터 마지막 `}`까지를 읽는다.
pub fn extract_json_object(text: &PyStr) -> Result<Dict, Failure> {
    let value = text.strip();
    let bytes = value.as_bytes();
    let start = bytes.iter().position(|byte| *byte == b'{');
    let end = bytes.iter().rposition(|byte| *byte == b'}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err(Failure::Value("agent response does not contain a JSON object".to_string()));
    };
    if end < start {
        return Err(Failure::Value("agent response does not contain a JSON object".to_string()));
    }
    match pyjson::loads(&PyStr::from_inner(bytes[start..=end].to_vec())) {
        Ok(Val::Dict(parsed)) => Ok(parsed),
        Ok(_) => Err(Failure::Value("agent response JSON must be an object".to_string())),
        Err(error) => Err(Failure::Value(error.message.to_string_lossy())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testkit::TempFolder;

    fn dict(json: &str) -> Dict {
        match pyjson::loads(&PyStr::from(json)).unwrap() {
            Val::Dict(value) => value,
            other => panic!("not an object: {other:?}"),
        }
    }

    fn text(value: &Dict) -> String {
        pyjson::dumps(&Val::Dict(value.clone()), pyjson::LINE).to_string_lossy()
    }

    // tests/test_agent_sessions.py: test_provider_descriptor_round_trip
    #[test]
    fn session_ids_round_trip() {
        let folder = TempFolder::new("ids");
        let ids = SessionIds::new(Path::new(&folder.file("nested/session.json"))).unwrap();
        assert_eq!(ids.read_id("codex"), "");
        ids.write_id("codex", "thread-1").unwrap();
        ids.write_id("grok", "session-2").unwrap();
        assert_eq!(ids.read_id("codex"), "thread-1");
        assert_eq!(ids.read_id("grok"), "session-2");
        assert_eq!(ids.read_id("other"), "");
        assert!(!Path::new(&folder.file("nested/session.json.tmp")).exists());
    }

    #[test]
    fn session_ids_file_has_the_python_shape() {
        let folder = TempFolder::new("ids shape");
        let file = folder.file("session.json");
        let ids = SessionIds::new(Path::new(&file)).unwrap();
        ids.write_id("codex", "스레드 \"1\"").unwrap();
        let written = String::from_utf8(std::fs::read(&file).unwrap()).unwrap();
        let stamp = dict(&written).get("codex").and_then(Val::as_dict).and_then(|entry| entry.get("updatedAtUnixMs")).unwrap().py_str();
        assert_eq!(
            written,
            format!(
                "{{\r\n  \"codex\": {{\r\n    \"sessionId\": \"스레드 \\\"1\\\"\",\r\n    \"updatedAtUnixMs\": {}\r\n  }}\r\n}}",
                stamp.to_string_lossy()
            )
        );
        assert!(stamp.to_string_lossy().parse::<u64>().unwrap() > 1_700_000_000_000);
    }

    #[test]
    fn session_ids_keep_other_fields_and_read_what_python_wrote() {
        let folder = TempFolder::new("ids keep");
        // BOM이 붙은 파일, 다른 칸, 빈 목록과 빈 객체.
        let file = folder.write(
            "session.json",
            "\u{feff}{\n  \"grok\": {\n    \"sessionId\": \"  s-9  \",\n    \"updatedAtUnixMs\": 5\n  },\n  \"notes\": [1, {\"a\": []}, {}],\n  \"codex\": {\"sessionId\": 42}\n}",
        );
        let ids = SessionIds::new(Path::new(&file)).unwrap();
        assert_eq!(ids.read_id("grok"), "s-9");
        assert_eq!(ids.read_id("codex"), "42");
        assert_eq!(ids.read_id("notes"), "");
        ids.write_id("codex", "t-1").unwrap();
        let written = String::from_utf8(std::fs::read(&file).unwrap()).unwrap();
        assert!(!written.starts_with('\u{feff}'));
        let lines: Vec<&str> = written.split("\r\n").collect();
        assert_eq!(
            lines[..15],
            [
                "{",
                "  \"grok\": {",
                "    \"sessionId\": \"  s-9  \",",
                "    \"updatedAtUnixMs\": 5",
                "  },",
                "  \"notes\": [",
                "    1,",
                "    {",
                "      \"a\": []",
                "    },",
                "    {}",
                "  ],",
                "  \"codex\": {",
                "    \"sessionId\": \"t-1\",",
                lines[14],
            ]
        );
        assert!(lines[14].starts_with("    \"updatedAtUnixMs\": "));
        assert_eq!(lines[15..], ["  }", "}"]);
    }

    #[test]
    fn broken_session_ids_file_reads_as_empty_and_is_replaced() {
        let folder = TempFolder::new("ids broken");
        for broken in ["", "not json", "[1, 2]", "{\"codex\": \"text\"}", "{\"codex\": {\"sessionId\": null}}"] {
            let file = folder.write("session.json", broken);
            let ids = SessionIds::new(Path::new(&file)).unwrap();
            assert_eq!(ids.read_id("codex"), "", "{broken}");
        }
        let file = folder.file("session.json");
        std::fs::write(&file, b"\xff\xfe not utf-8").unwrap();
        let ids = SessionIds::new(Path::new(&file)).unwrap();
        assert_eq!(ids.read_id("codex"), "");
        ids.write_id("codex", "fresh").unwrap();
        assert_eq!(ids.read_id("codex"), "fresh");
    }

    #[test]
    fn conversation_stream_appends_lines_and_keeps_a_tail() {
        let folder = TempFolder::new("stream");
        let file = folder.file("deep/conversation.jsonl");
        let mut stream = ConversationStream::open(Path::new(&file), 2).unwrap();
        assert!(stream.tail(32).is_empty());
        for number in 0..10u64 {
            let mut payload = Dict::new();
            payload.set("n", Val::int(number));
            payload.set("text", Val::str("한글 \"따옴표\""));
            stream.append("turn", "codex", "thread-1", payload).unwrap();
        }
        // 끝부분은 적어도 8개를 들고 있다.
        let numbers = |records: Vec<Dict>| -> Vec<String> {
            records.iter().map(|record| text(record.get("payload").and_then(Val::as_dict).unwrap())).collect()
        };
        assert_eq!(stream.tail(32).len(), 8);
        assert_eq!(numbers(stream.tail(2)), ["{\"n\":8,\"text\":\"한글 \\\"따옴표\\\"\"}", "{\"n\":9,\"text\":\"한글 \\\"따옴표\\\"\"}"]);
        assert_eq!(stream.tail(0).len(), 1);
        stream.close();
        stream.close();
        assert!(matches!(stream.append("turn", "codex", "thread-1", Dict::new()), Err(Failure::Value(_))));

        // 다시 열면 뒤에 이어 쓴다.
        let mut stream = ConversationStream::open(Path::new(&file), 128).unwrap();
        stream.append("resume", "grok", "", Dict::new()).unwrap();
        drop(stream);
        let written = String::from_utf8(std::fs::read(&file).unwrap()).unwrap();
        assert!(written.ends_with("\r\n"));
        let lines: Vec<&str> = written.trim_end().split("\r\n").collect();
        assert_eq!(lines.len(), 11);
        let first = dict(lines[0]);
        assert_eq!(
            first.iter().map(|(key, _)| key.to_string_lossy()).collect::<Vec<_>>(),
            ["atUnixMs", "type", "provider", "providerSessionId", "payload"]
        );
        let stamp = first.get("atUnixMs").unwrap().py_str().to_string_lossy();
        assert_eq!(
            lines[0],
            format!("{{\"atUnixMs\":{stamp},\"type\":\"turn\",\"provider\":\"codex\",\"providerSessionId\":\"thread-1\",\"payload\":{{\"n\":0,\"text\":\"한글 \\\"따옴표\\\"\"}}}}")
        );
        assert!(lines[10].ends_with(",\"type\":\"resume\",\"provider\":\"grok\",\"providerSessionId\":\"\",\"payload\":{}}"));
    }

    #[test]
    fn remaining_time_follows_the_game_deadline() {
        assert_eq!(remaining_request_timeout(0, 30.0).unwrap(), 30.0);
        let now = unix_ms();
        assert_eq!(remaining_request_timeout(now + 600_000, 30.0).unwrap(), 30.0);
        let remaining = remaining_request_timeout(now + 5_000, 30.0).unwrap();
        assert!(remaining > 3.5 && remaining <= 4.5, "{remaining}");
        for deadline in [now + 400, now, now - 5_000, 1] {
            let failure = remaining_request_timeout(deadline, 30.0).unwrap_err();
            assert!(failure.is_timeout());
            assert_eq!(failure.message(), "Game request deadline elapsed before provider work could finish.");
        }
    }

    #[test]
    fn json_object_is_taken_out_of_the_reply_text() {
        let taken = extract_json_object(&PyStr::from("  답입니다:\n```json\n{\"a\": {\"b\": [1, 2]}, \"글\": \"}\"}\n```\n")).unwrap();
        assert_eq!(text(&taken), "{\"a\":{\"b\":[1,2]},\"글\":\"}\"}");
        assert_eq!(text(&extract_json_object(&PyStr::from("{}")).unwrap()), "{}");
        for missing in ["", "   ", "no braces", "} before {", "only {", "only }"] {
            let failure = extract_json_object(&PyStr::from(missing)).unwrap_err();
            assert!(
                matches!(&failure, Failure::Value(message) if message == "agent response does not contain a JSON object"),
                "{missing}: {failure:?}"
            );
        }
        let failure = extract_json_object(&PyStr::from("[{\"a\": 1}, {\"b\": 2}]")).unwrap_err();
        assert!(failure.message().starts_with("Extra data: line 1 column 9"), "{failure:?}");
        // 괄호는 있지만 JSON이 아니면 Python `json.loads`의 문장이 그대로 나온다.
        let failure = extract_json_object(&PyStr::from("{a} and {b}")).unwrap_err();
        assert_eq!(failure.message(), "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)");
    }
}
