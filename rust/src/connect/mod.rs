//! 게임에 붙는 부분. Session Descriptor를 읽고 찾고, 그 Session의 Runtime Adapter와 같은 PC 안에서 연결한다.

pub(crate) mod http;
pub(crate) mod runtime;
pub(crate) mod tls;
pub(crate) mod url;
