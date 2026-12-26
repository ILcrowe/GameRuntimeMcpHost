//! Python Host와 같은 값을 내기 위한 바탕. Python의 문자열·JSON·경로 규칙과 예외 구분, 단위 테스트의 정답 표.

pub(crate) mod errors;
pub(crate) mod pyjson;
pub(crate) mod pypath;
pub(crate) mod pystr;
pub(crate) mod unicode_table;
#[cfg(test)]
pub(crate) mod vectors;
pub(crate) mod winapi;
