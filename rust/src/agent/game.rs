//! 게임의 대기 목록과 주고받는 네 가지 명령.
//!
//! 보내는 길은 다른 모든 호출과 같은 `RuntimeClient`다. 토큰, loopback, 응답 크기 상한이 그대로 걸린다.
//! 연결 정보는 시작할 때 읽은 것만 쓴다. 세션 파일이 다른 세션의 것으로 바뀌어도 그쪽으로 따라가지 않는다.

use crate::connect::http::TcpTransport;
use crate::connect::runtime::RuntimeClient;
use crate::pycompat::pyjson::{Dict, Val};
use crate::pycompat::pystr::PyStr;

const PENDING: &str = "runtime.agent.pending";
const SUBMIT: &str = "runtime.agent.submit";
const FAIL: &str = "runtime.agent.fail";
const PROGRESS: &str = "runtime.agent.progress";

/// 게임이 이미 닫은 일에 답했을 때 돌려주는 코드.
pub const REQUEST_NOT_FOUND: &str = "request_not_found";

/// 게임이 맡긴 일 하나.
pub struct Request {
    pub id: String,
    pub kind: String,
    pub content: String,
    pub scope: String,
    /// 이때까지 답해야 한다(유닉스 밀리초). 0이면 기한이 없다.
    pub deadline_unix_ms: u64,
    /// 게임이 보낸 옵션 그대로(JSON 객체를 적은 글).
    pub options: Val,
}

pub enum GameError {
    /// 게임에 닿지 못했거나 답을 읽지 못했다.
    Unreachable(String),
    /// 게임이 명령을 받고 거절했다.
    Refused { code: String, message: String },
}

impl GameError {
    pub fn is_closed_request(&self) -> bool {
        matches!(self, GameError::Refused { code, .. } if code == REQUEST_NOT_FOUND)
    }

    pub fn describe(&self) -> String {
        match self {
            GameError::Unreachable(message) => format!("unreachable: {message}"),
            GameError::Refused { code, message } => format!("{code}: {message}"),
        }
    }
}

fn text(fields: &Dict, key: &str) -> String {
    match fields.get(key) {
        Some(Val::Str(text)) => text.to_string_lossy(),
        _ => String::new(),
    }
}

fn payload<const N: usize>(pairs: [(&str, Val); N]) -> Val {
    let mut fields = Dict::new();
    for (key, value) in pairs {
        fields.set(key, value);
    }
    Val::Dict(fields)
}

pub struct Game {
    client: RuntimeClient,
}

impl Game {
    pub fn new(client: RuntimeClient) -> Game {
        Game { client }
    }

    /// 명령 하나를 보내고 `result`를 돌려준다.
    fn call(&self, command: &str, payload: &Val) -> Result<Val, GameError> {
        let reply = self
            .client
            .call_as_loaded(&PyStr::from(command), payload, &mut TcpTransport::default())
            .map_err(|error| GameError::Unreachable(error.message.to_string_lossy()))?;
        let envelope = reply.as_dict().ok_or_else(|| GameError::Unreachable("the game answered with something that is not an object".to_string()))?;
        if envelope.get("ok").is_some_and(Val::truthy) {
            return Ok(envelope.get("result").cloned().unwrap_or(Val::Null));
        }
        let error = envelope.get("error").and_then(Val::as_dict);
        Err(GameError::Refused {
            code: error.map_or_else(String::new, |error| text(error, "code")),
            message: error.map_or_else(String::new, |error| text(error, "message")),
        })
    }

    /// 기다리는 일을 오래된 것부터 `limit`개까지 가져온다.
    pub fn pending(&self, limit: u64) -> Result<Vec<Request>, GameError> {
        let result = self.call(PENDING, &payload([("limit", Val::int(limit))]))?;
        let Some(Val::List(items)) = result.as_dict().and_then(|result| result.get("requests")) else {
            return Err(GameError::Unreachable("the game answered without a request list".to_string()));
        };
        let requests = items.iter().filter_map(Val::as_dict).map(|item| Request {
            id: text(item, "requestId"),
            kind: text(item, "kind"),
            content: text(item, "content"),
            scope: text(item, "scope"),
            deadline_unix_ms: match item.get("deadlineUnixMs") {
                Some(Val::Int(deadline)) => deadline.to_u64().unwrap_or(0),
                _ => 0,
            },
            options: item.get("options").cloned().unwrap_or(Val::Null),
        });
        Ok(requests.filter(|request| !request.id.is_empty()).collect())
    }

    /// 아직 열려 있는 일의 ID만 가볍게 묻는다.
    pub fn open_ids(&self) -> Result<Vec<String>, GameError> {
        let result = self.call(PENDING, &payload([("idsOnly", Val::Bool(true))]))?;
        let Some(Val::List(ids)) = result.as_dict().and_then(|result| result.get("requestIds")) else {
            return Err(GameError::Unreachable("the game answered without a request ID list".to_string()));
        };
        Ok(ids.iter().filter_map(|id| if let Val::Str(id) = id { Some(id.to_string_lossy()) } else { None }).collect())
    }

    /// 쓰는 중인 글을 알린다.
    pub fn progress(&self, id: &str, text: &PyStr) -> Result<(), GameError> {
        self.call(PROGRESS, &payload([("requestId", Val::str(id)), ("text", Val::Str(text.clone()))])).map(|_| ())
    }

    /// 답을 넣는다. `result`와 `meta`는 JSON을 적은 글이다.
    pub fn submit(&self, id: &str, result: &PyStr, meta: &PyStr) -> Result<(), GameError> {
        let fields = payload([("requestId", Val::str(id)), ("result", Val::Str(result.clone())), ("meta", Val::Str(meta.clone()))]);
        self.call(SUBMIT, &fields).map(|_| ())
    }

    /// 실패로 닫는다.
    pub fn fail(&self, id: &str, code: &str, message: &str) -> Result<(), GameError> {
        self.call(FAIL, &payload([("requestId", Val::str(id)), ("code", Val::str(code)), ("message", Val::str(message))])).map(|_| ())
    }
}
