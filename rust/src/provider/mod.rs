//! AI 프로그램(Codex·Grok)과 말하는 코드.
//!
//! 0.6.0까지 Python으로 있던 세션 바닥(`src/game_runtime_agent_session.py`)을 옮긴 것이다.
//! 주고받는 메시지의 뜻, 파일의 모양과 자리, 거절하는 조건, 오류 문장을 그 구현과 같게 둔다.

pub(crate) mod codex;
pub(crate) mod grok;
pub(crate) mod grok_profile;
pub(crate) mod process;
pub(crate) mod rpc;
pub(crate) mod store;
#[cfg(test)]
pub(crate) mod testkit;

use crate::pycompat::pyjson::Val;

/// Python 세션이 던지던 예외를 종류로 나눈 것. 문장은 `str(exception)`과 같다.
#[derive(Clone, Debug)]
pub enum Failure {
    /// `TimeoutError`.
    Timeout(String),
    /// `RuntimeError`.
    Runtime(String),
    /// `ValueError`.
    Value(String),
    /// `OSError`(프로그램을 띄우지 못함, 파이프에 쓰지 못함).
    Os(String),
    /// `RpcError`. AI 프로그램이 JSON-RPC 오류로 답했다. 문장은 `message`에 있고 `method`와 `error`는 지금은 읽는 곳이 없다.
    #[allow(dead_code)]
    Rpc { method: String, error: Val, message: String },
    /// 사용자 동의가 없어 설정·로그인·AI 프로그램에 손대기 전에 거절했다(Python `GrokConsentDenied`).
    /// `reason`은 `consent_required` 같은 까닭의 이름이다.
    Denied { reason: &'static str, message: String },
}

impl Failure {
    pub fn message(&self) -> &str {
        match self {
            Failure::Timeout(message)
            | Failure::Runtime(message)
            | Failure::Value(message)
            | Failure::Os(message)
            | Failure::Rpc { message, .. }
            | Failure::Denied { message, .. } => message,
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Failure::Timeout(_))
    }

    /// 운영체제가 거절한 일. Windows 오류 번호가 있으면 Python의 `[WinError n] 설명` 모양으로 적는다.
    pub fn os(error: &std::io::Error) -> Failure {
        Failure::Os(match error.raw_os_error() {
            Some(code) => crate::pycompat::winapi::win_error(code as u32).to_string_lossy(),
            None => error.to_string(),
        })
    }
}
