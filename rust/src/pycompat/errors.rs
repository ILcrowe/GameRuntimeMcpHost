//! Python Host가 내는 예외를, 어디서 잡히는지에 따라 나눈 것.

use crate::pycompat::pystr::PyStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// `ValueError` 계열(JSON 오류, 인코딩 오류, 잘못된 endpoint 등).
    Value,
    /// `OSError` 계열(파일, 소켓).
    Os,
    /// `urllib.error.URLError`. `refused`는 요청을 한 바이트도 보내기 전에 거절된 경우다
    /// (연결 거부, TLS 연결 실패, 인증서 지문 불일치).
    Url { refused: bool },
    /// `urllib.error.HTTPError`.
    Http { code: u32 },
    /// 그 밖의 예외(`KeyError`, `AttributeError`, `TypeError`, `http.client.HTTPException` 등).
    Other,
}

#[derive(Clone, Debug)]
pub struct PyError {
    pub class: Class,
    /// `str(exception)`.
    pub message: PyStr,
}

impl PyError {
    fn new(class: Class, message: impl Into<PyStr>) -> Self {
        PyError { class, message: message.into() }
    }

    pub fn value(message: impl Into<PyStr>) -> Self {
        PyError::new(Class::Value, message)
    }

    pub fn os(message: impl Into<PyStr>) -> Self {
        PyError::new(Class::Os, message)
    }

    pub fn url(reason: &PyStr, refused: bool) -> Self {
        let mut message = PyStr::from("<urlopen error ");
        message.push_py(reason);
        message.push_str(">");
        PyError::new(Class::Url { refused }, message)
    }

    pub fn http(code: u32, reason: &PyStr) -> Self {
        let mut message = PyStr::from(format!("HTTP Error {code}: "));
        message.push_py(reason);
        PyError::new(Class::Http { code }, message)
    }

    pub fn other(message: impl Into<PyStr>) -> Self {
        PyError::new(Class::Other, message)
    }

    /// `except (OSError, urllib.error.URLError, ValueError)`에 잡히는가.
    /// 잡히면 Tool 결과(`isError`)로 돌려주고, 아니면 id가 null인 -32603으로 나간다.
    pub fn is_bridge_error(&self) -> bool {
        self.class != Class::Other
    }

    /// Runtime이 명령을 실행하지 않고 거절한 실패인가(연결 거부, TLS 연결 실패, 인증서 지문 불일치, HTTP 401).
    pub fn rejected_before_execution(&self) -> bool {
        matches!(self.class, Class::Http { code: 401 } | Class::Url { refused: true })
    }
}
