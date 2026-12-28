//! 게임의 답에 든 PNG를 MCP 그림으로 덧붙인다. Python Host에는 없는 기능이다.
//!
//! 그림이 오는 길은 둘이다.
//! - 답 안에 들어 있다: `result.mimeType`이 `image/png`이고 `result.base64`가 있다.
//! - 파일로 저장했다: Manifest의 `resultImagePath`가 가리킨 `result`의 칸에 PNG 파일 경로가 있다.
//!   드라이브 문자로 시작하는 경로만 읽는다.
//!   게임은 보통 프레임 끝에 파일을 쓰므로 파일이 다 쓰일 때까지 잠깐 기다린다.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::pycompat::pyjson::{Dict, Val};
use crate::pycompat::pystr::PyStr;

/// 그림 하나의 base64 길이 상한. 4 MiB.
pub const MAX_BASE64_LEN: usize = 4 * 1024 * 1024;
/// 파일로 받는 PNG의 크기 상한. base64로 바꾸면 위 상한과 같다.
pub const MAX_PNG_BYTES: u64 = (MAX_BASE64_LEN / 4 * 3) as u64;
/// 게임이 파일을 다 쓰기를 기다리는 시간.
pub const FILE_WAIT: Duration = Duration::from_secs(3);
/// 파일을 다시 확인하는 간격.
const POLL: Duration = Duration::from_millis(50);

pub(crate) const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
/// PNG의 마지막 조각(IEND). 파일이 끝까지 쓰였는지 이것으로 본다.
pub(crate) const PNG_END: [u8; 12] = [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 답에서 찾은 그림.
pub struct Found {
    /// 글로 돌려줄 답. base64로 온 그림은 여기서 뺀다.
    pub shown: Val,
    /// base64로 된 PNG. 붙이지 못했으면 그 이유.
    pub image: Result<String, String>,
}

/// 성공한 답에서 그림을 찾는다. 그림을 알리는 표시가 없으면 `None`이고 답은 지금까지와 같이 나간다.
pub fn find(reply: &Dict, path_field: Option<&PyStr>, wait: Duration) -> Option<Found> {
    let result = reply.get("result")?.as_dict()?;

    let is_png = matches!(result.get("mimeType"), Some(Val::Str(kind)) if kind.eq_str("image/png"));
    if is_png {
        if let Some(Val::Str(encoded)) = result.get("base64") {
            let mut kept = Dict::new();
            for (key, value) in result.iter() {
                if !key.eq_str("base64") {
                    kept.insert(key.clone(), value.clone());
                }
            }
            let mut shown = reply.clone();
            shown.set("result", Val::Dict(kept));
            return Some(Found { shown: Val::Dict(shown), image: check_inline(encoded) });
        }
    }

    let field = path_field?;
    match result.get_py(field) {
        Some(Val::Str(path)) if !path.is_empty() => {
            Some(Found { shown: Val::Dict(reply.clone()), image: read_png(path, wait) })
        }
        _ => None,
    }
}

fn check_inline(encoded: &PyStr) -> Result<String, String> {
    let Some(text) = encoded.as_str() else {
        return Err("base64 is not valid text".to_string());
    };
    if text.len() > MAX_BASE64_LEN {
        return Err(format!("image is larger than {MAX_BASE64_LEN} base64 characters"));
    }
    let Some(raw) = decode(text) else {
        return Err("base64 is not valid".to_string());
    };
    if !raw.starts_with(&PNG_SIGNATURE) {
        return Err("data is not a PNG".to_string());
    }
    Ok(text.to_string())
}

/// PNG 파일을 읽어 base64로 돌려준다. 파일이 아직 없거나 덜 쓰였으면 `wait` 동안 다시 본다.
fn read_png(path: &PyStr, wait: Duration) -> Result<String, String> {
    let Some(text) = path.as_str() else {
        return Err("image path is not valid text".to_string());
    };
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err("image path is not absolute".to_string());
    }
    if !starts_with_drive(path) {
        return Err("image path must start with a drive letter".to_string());
    }
    if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("png")) {
        return Err("image path does not end with .png".to_string());
    }

    let deadline = Instant::now() + wait;
    loop {
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.is_file() {
                if meta.len() > MAX_PNG_BYTES {
                    return Err(format!("PNG file is larger than {MAX_PNG_BYTES} bytes"));
                }
                if let Ok(bytes) = std::fs::read(path) {
                    if bytes.len() as u64 > MAX_PNG_BYTES {
                        return Err(format!("PNG file is larger than {MAX_PNG_BYTES} bytes"));
                    }
                    if bytes.starts_with(&PNG_SIGNATURE) && bytes.ends_with(&PNG_END) {
                        return Ok(encode(&bytes));
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("PNG file was not ready in time".to_string());
        }
        std::thread::sleep(POLL);
    }
}

/// 드라이브 문자로 시작하는 경로인지 본다. 네트워크 공유(`\\server\share`)와 장치(`\\.\`) 경로는 읽지 않는다.
#[cfg(windows)]
fn starts_with_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(prefix)) => matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        _ => false,
    }
}

#[cfg(not(windows))]
fn starts_with_drive(_path: &Path) -> bool {
    true
}

/// 표준 base64(채움 글자 `=` 포함)로 바꾼다.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize]);
        out.push(ALPHABET[(((first & 0x03) << 4) | (second >> 4)) as usize]);
        out.push(if chunk.len() > 1 { ALPHABET[(((second & 0x0F) << 2) | (third >> 6)) as usize] } else { b'=' });
        out.push(if chunk.len() > 2 { ALPHABET[(third & 0x3F) as usize] } else { b'=' });
    }
    String::from_utf8(out).expect("base64 is ASCII")
}

/// 표준 base64를 푼다. 길이가 4의 배수가 아니거나 다른 글자가 섞여 있으면 `None`이다.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let groups = bytes.len() / 4;
    let mut out = Vec::with_capacity(groups * 3);
    for (index, group) in bytes.chunks(4).enumerate() {
        let padding = if index + 1 == groups { group.iter().rev().take_while(|&&letter| letter == b'=').count() } else { 0 };
        if padding > 2 {
            return None;
        }
        let mut bits: u32 = 0;
        for (position, &letter) in group.iter().enumerate() {
            let value = if position >= 4 - padding { 0 } else { sextet(letter)? };
            bits = (bits << 6) | value;
        }
        out.push((bits >> 16) as u8);
        if padding < 2 {
            out.push((bits >> 8) as u8);
        }
        if padding < 1 {
            out.push(bits as u8);
        }
    }
    Some(out)
}

fn sextet(letter: u8) -> Option<u32> {
    match letter {
        b'A'..=b'Z' => Some(u32::from(letter - b'A')),
        b'a'..=b'z' => Some(u32::from(letter - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(letter - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_base64() {
        // RFC 4648의 시험 값.
        for (plain, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(encode(plain.as_bytes()), encoded);
            assert_eq!(decode(encoded).as_deref(), Some(plain.as_bytes()));
        }
        assert_eq!(encode(&[0xFB, 0xFF, 0xFE]), "+//+");
        assert_eq!(decode("+//+"), Some(vec![0xFB, 0xFF, 0xFE]));
        for broken in ["Zg=", "Zg", "Z===", "Zm9v\n", "Zg==Zm9v", "Zm-v", "===="] {
            assert_eq!(decode(broken), None, "{broken}");
        }
    }

    #[test]
    fn refuses_paths_it_should_not_read() {
        let none = Duration::ZERO;
        let read = |path: &str| read_png(&PyStr::from(path), none).unwrap_err();
        assert_eq!(read("shot.png"), "image path is not absolute");
        // 네트워크 공유와 장치 경로는 파일이 있는지 보기도 전에 거절한다.
        #[cfg(windows)]
        for remote in [r"\\server\share\shot.png", r"\\?\UNC\server\share\shot.png", r"\\.\pipe\shot.png"] {
            assert_eq!(read(remote), "image path must start with a drive letter", "{remote}");
        }
        let folder = std::env::temp_dir();
        let text = folder.join(format!("game-runtime-mcp-host-image-{}.txt", std::process::id()));
        assert_eq!(read(text.to_str().unwrap()), "image path does not end with .png");
        let missing = folder.join(format!("game-runtime-mcp-host-image-{}-missing.png", std::process::id()));
        assert_eq!(read(missing.to_str().unwrap()), "PNG file was not ready in time");

        // 덜 쓰인 파일은 그림으로 보지 않는다.
        let partial = folder.join(format!("game-runtime-mcp-host-image-{}-partial.png", std::process::id()));
        std::fs::write(&partial, PNG_SIGNATURE).unwrap();
        assert_eq!(read(partial.to_str().unwrap()), "PNG file was not ready in time");
        std::fs::remove_file(partial).unwrap();
    }

    #[test]
    fn keeps_the_size_limits_in_step() {
        assert_eq!(MAX_BASE64_LEN, 4_194_304);
        assert_eq!(MAX_PNG_BYTES, 3_145_728);
        assert_eq!(encode(&vec![0u8; MAX_PNG_BYTES as usize]).len(), MAX_BASE64_LEN);
    }
}
