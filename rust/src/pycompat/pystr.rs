//! Python `str`과 같은 값을 담는 문자열과, Python이 문자열을 글자로 옮기는 규칙.
//!
//! Python Host는 짝 없는 서러게이트가 든 문자열도 그대로 다룬다(stdin의 잘못된 바이트,
//! JSON의 `\ud800`). Rust `String`은 그런 값을 담지 못하므로 코드 포인트를 직접 다룬다.

use crate::pycompat::unicode_table::{
    CASED, CASED_PROPERTY, CASE_IGNORABLE, DECIMAL_ZEROS, EXTRA_CASES, LOWER_MULTI, LOWER_RUNS, NFKC_URL_DELIMITERS,
    NOT_PRINTABLE, SIMPLE_LOWER, TITLE_MULTI, TITLE_RUNS, UPPER_MULTI, UPPER_RUNS,
};

/// 코드 포인트 열. 안쪽은 코드 포인트마다 UTF-8 규칙으로 적은 바이트이고,
/// 서러게이트(U+D800..U+DFFF)도 3바이트로 적는다. 바이트 순서 비교가 코드 포인트 순서와 같다.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct PyStr(Vec<u8>);

impl From<&str> for PyStr {
    fn from(text: &str) -> Self {
        PyStr(text.as_bytes().to_vec())
    }
}

impl From<String> for PyStr {
    fn from(text: String) -> Self {
        PyStr(text.into_bytes())
    }
}

impl std::fmt::Debug for PyStr {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}", self.to_string_lossy())
    }
}

pub struct Chars<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Iterator for Chars<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        let bytes = self.bytes;
        let first = *bytes.get(self.at)? as u32;
        let (code, length) = if first < 0x80 {
            (first, 1)
        } else if first < 0xE0 {
            ((first & 0x1F) << 6 | (bytes[self.at + 1] as u32 & 0x3F), 2)
        } else if first < 0xF0 {
            (
                (first & 0x0F) << 12
                    | (bytes[self.at + 1] as u32 & 0x3F) << 6
                    | (bytes[self.at + 2] as u32 & 0x3F),
                3,
            )
        } else {
            (
                (first & 0x07) << 18
                    | (bytes[self.at + 1] as u32 & 0x3F) << 12
                    | (bytes[self.at + 2] as u32 & 0x3F) << 6
                    | (bytes[self.at + 3] as u32 & 0x3F),
                4,
            )
        };
        self.at += length;
        Some(code)
    }
}

impl PyStr {
    pub fn new() -> Self {
        PyStr(Vec::new())
    }

    /// 안쪽 바이트를 그대로 넘겨받는다. 이 형식을 지킨 바이트여야 한다.
    pub fn from_inner(bytes: Vec<u8>) -> Self {
        PyStr(bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 코드 포인트 수. Python의 `len(str)`.
    pub fn len(&self) -> usize {
        self.0.iter().filter(|byte| (**byte & 0xC0) != 0x80).count()
    }

    pub fn chars(&self) -> Chars<'_> {
        Chars { bytes: &self.0, at: 0 }
    }

    pub fn push(&mut self, code: u32) {
        if code < 0x80 {
            self.0.push(code as u8);
        } else if code < 0x800 {
            self.0.push(0xC0 | (code >> 6) as u8);
            self.0.push(0x80 | (code & 0x3F) as u8);
        } else if code < 0x10000 {
            self.0.push(0xE0 | (code >> 12) as u8);
            self.0.push(0x80 | ((code >> 6) & 0x3F) as u8);
            self.0.push(0x80 | (code & 0x3F) as u8);
        } else {
            self.0.push(0xF0 | (code >> 18) as u8);
            self.0.push(0x80 | ((code >> 12) & 0x3F) as u8);
            self.0.push(0x80 | ((code >> 6) & 0x3F) as u8);
            self.0.push(0x80 | (code & 0x3F) as u8);
        }
    }

    pub fn push_str(&mut self, text: &str) {
        self.0.extend_from_slice(text.as_bytes());
    }

    pub fn push_py(&mut self, other: &PyStr) {
        self.0.extend_from_slice(&other.0);
    }

    pub fn push_raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// 서러게이트가 없으면 `&str`로 본다.
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }

    pub fn eq_str(&self, text: &str) -> bool {
        self.0 == text.as_bytes()
    }

    pub fn is_ascii(&self) -> bool {
        self.0.is_ascii()
    }

    pub fn from_chars(codes: impl IntoIterator<Item = u32>) -> Self {
        let mut text = PyStr::new();
        for code in codes {
            text.push(code);
        }
        text
    }

    pub fn to_vec(&self) -> Vec<u32> {
        self.chars().collect()
    }

    /// 사람이 볼 글자로 바꾼다. 서러게이트는 U+FFFD로 바뀐다.
    pub fn to_string_lossy(&self) -> String {
        self.chars()
            .map(|code| char::from_u32(code).unwrap_or('\u{FFFD}'))
            .collect()
    }

    /// UTF-8 바이트를 읽는다. 잘못된 바이트는 Python의 `surrogateescape`처럼 U+DC80..U+DCFF로 둔다.
    pub fn from_utf8_surrogateescape(mut bytes: &[u8]) -> Self {
        let mut text = PyStr(Vec::with_capacity(bytes.len()));
        loop {
            match std::str::from_utf8(bytes) {
                Ok(valid) => {
                    text.push_str(valid);
                    return text;
                }
                Err(error) => {
                    let (valid, rest) = bytes.split_at(error.valid_up_to());
                    text.0.extend_from_slice(valid);
                    let bad = error.error_len().unwrap_or(rest.len());
                    for byte in &rest[..bad] {
                        text.push(0xDC00 + *byte as u32);
                    }
                    bytes = &rest[bad..];
                }
            }
        }
    }

    pub fn from_latin1(bytes: &[u8]) -> Self {
        PyStr::from_chars(bytes.iter().map(|byte| *byte as u32))
    }

    /// Windows 경로 글자(UTF-16)에서 만든다. 짝 없는 서러게이트는 그대로 둔다.
    pub fn from_wide(units: &[u16]) -> Self {
        let mut text = PyStr::new();
        let mut index = 0;
        while index < units.len() {
            let unit = units[index] as u32;
            if (0xD800..0xDC00).contains(&unit) && index + 1 < units.len() {
                let low = units[index + 1] as u32;
                if (0xDC00..0xE000).contains(&low) {
                    text.push(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00));
                    index += 2;
                    continue;
                }
            }
            text.push(unit);
            index += 1;
        }
        text
    }

    pub fn to_wide(&self) -> Vec<u16> {
        let mut units = Vec::with_capacity(self.0.len());
        for code in self.chars() {
            if code >= 0x10000 {
                let offset = code - 0x10000;
                units.push(0xD800 + (offset >> 10) as u16);
                units.push(0xDC00 + (offset & 0x3FF) as u16);
            } else {
                units.push(code as u16);
            }
        }
        units
    }

    /// Python의 `str.strip()`.
    pub fn strip(&self) -> PyStr {
        let codes = self.to_vec();
        let start = codes.iter().position(|code| !is_space(*code)).unwrap_or(codes.len());
        let end = codes.iter().rposition(|code| !is_space(*code)).map_or(start, |index| index + 1);
        PyStr::from_chars(codes[start..end].iter().copied())
    }

    /// `not str.strip()`.
    pub fn is_blank(&self) -> bool {
        self.chars().all(is_space)
    }

    /// Python의 `str.lower()`.
    pub fn lower(&self) -> PyStr {
        if self.is_ascii() {
            return PyStr(self.0.to_ascii_lowercase());
        }
        let codes = self.to_vec();
        let mut text = PyStr::new();
        for index in 0..codes.len() {
            push_lower(&mut text, &codes, index);
        }
        text
    }

    /// Python의 `str.upper()`.
    pub fn upper(&self) -> PyStr {
        if self.is_ascii() {
            return PyStr(self.0.to_ascii_uppercase());
        }
        let mut text = PyStr::new();
        for code in self.chars() {
            push_full(&mut text, &UPPER_RUNS, &UPPER_MULTI, code);
        }
        text
    }

    /// 코드 포인트 단위로 자른다. Python의 `text[start:end]`.
    pub fn slice(&self, start: usize, end: usize) -> PyStr {
        PyStr::from_chars(self.chars().skip(start).take(end.saturating_sub(start)))
    }

    pub fn starts_with(&self, prefix: &str) -> bool {
        self.0.starts_with(prefix.as_bytes())
    }

    pub fn contains_char(&self, character: char) -> bool {
        self.chars().any(|code| code == character as u32)
    }
}

/// Python `str.isspace()`가 참인 코드 포인트.
pub fn is_space(code: u32) -> bool {
    matches!(
        code,
        0x09..=0x0D | 0x1C..=0x20 | 0x85 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000
    )
}

/// Python `str.isprintable()`.
pub fn is_printable(code: u32) -> bool {
    !in_ranges(&NOT_PRINTABLE, code)
}

/// Python의 `repr(str)`.
pub fn repr(text: &PyStr) -> PyStr {
    let mut has_single = false;
    let mut has_double = false;
    for code in text.chars() {
        has_single |= code == '\'' as u32;
        has_double |= code == '"' as u32;
    }
    let quote = if has_single && !has_double { '"' } else { '\'' } as u32;
    let mut out = PyStr::new();
    out.push(quote);
    for code in text.chars() {
        if code == quote || code == '\\' as u32 {
            out.push('\\' as u32);
            out.push(code);
        } else if code == '\t' as u32 {
            out.push_str("\\t");
        } else if code == '\n' as u32 {
            out.push_str("\\n");
        } else if code == '\r' as u32 {
            out.push_str("\\r");
        } else if code < 0x20 || code == 0x7F {
            out.push_str(&format!("\\x{code:02x}"));
        } else if code < 0x7F || is_printable(code) {
            out.push(code);
        } else if code <= 0xFF {
            out.push_str(&format!("\\x{code:02x}"));
        } else if code <= 0xFFFF {
            out.push_str(&format!("\\u{code:04x}"));
        } else {
            out.push_str(&format!("\\U{code:08x}"));
        }
    }
    out.push(quote);
    out
}

/// Python의 `repr(bytes)`.
pub fn repr_bytes(bytes: &[u8]) -> String {
    let has_single = bytes.contains(&b'\'');
    let has_double = bytes.contains(&b'"');
    let quote = if has_single && !has_double { b'"' } else { b'\'' };
    let mut out = String::from("b");
    out.push(quote as char);
    for byte in bytes {
        match *byte {
            byte if byte == quote || byte == b'\\' => {
                out.push('\\');
                out.push(byte as char);
            }
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            byte if !(0x20..0x7F).contains(&byte) => out.push_str(&format!("\\x{byte:02x}")),
            byte => out.push(byte as char),
        }
    }
    out.push(quote as char);
    out
}

/// 엄격한 UTF-8로 읽는다. 실패하면 Python의 `UnicodeDecodeError` 문장을 돌려준다.
pub fn decode_utf8(bytes: &[u8]) -> Result<PyStr, String> {
    match utf8_error(bytes) {
        None => Ok(PyStr(bytes.to_vec())),
        Some((start, end, reason)) => Err(if end - start == 1 {
            format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
                bytes[start]
            )
        } else {
            format!(
                "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
                end - 1
            )
        }),
    }
}

/// CPython의 UTF-8 디코더가 처음 실패하는 구간과 이유.
fn utf8_error(bytes: &[u8]) -> Option<(usize, usize, &'static str)> {
    const START: &str = "invalid start byte";
    const CONTINUATION: &str = "invalid continuation byte";
    const END: &str = "unexpected end of data";
    let continuation = |byte: u8| (byte & 0xC0) == 0x80;
    let total = bytes.len();
    let mut at = 0;
    while at < total {
        let first = bytes[at];
        let left = total - at;
        if first < 0x80 {
            at += 1;
        } else if first < 0xC2 {
            return Some((at, at + 1, START));
        } else if first < 0xE0 {
            if left < 2 {
                return Some((at, total, END));
            }
            if !continuation(bytes[at + 1]) {
                return Some((at, at + 1, CONTINUATION));
            }
            at += 2;
        } else if first < 0xF0 {
            if left < 2 {
                return Some((at, total, END));
            }
            let second = bytes[at + 1];
            let bad_second = !continuation(second)
                || if second < 0xA0 { first == 0xE0 } else { first == 0xED };
            if bad_second {
                return Some((at, at + 1, CONTINUATION));
            }
            if left < 3 {
                return Some((at, total, END));
            }
            if !continuation(bytes[at + 2]) {
                return Some((at, at + 2, CONTINUATION));
            }
            at += 3;
        } else if first < 0xF5 {
            if left < 2 {
                return Some((at, total, END));
            }
            let second = bytes[at + 1];
            let bad_second = !continuation(second)
                || if second < 0x90 { first == 0xF0 } else { first == 0xF4 };
            if bad_second {
                return Some((at, at + 1, CONTINUATION));
            }
            if left < 3 {
                return Some((at, total, END));
            }
            if !continuation(bytes[at + 2]) {
                return Some((at, at + 2, CONTINUATION));
            }
            if left < 4 {
                return Some((at, total, END));
            }
            if !continuation(bytes[at + 3]) {
                return Some((at, at + 3, CONTINUATION));
            }
            at += 4;
        } else {
            return Some((at, at + 1, START));
        }
    }
    None
}

/// `str.encode(codec)`. `limit`보다 작은 코드 포인트만 적을 수 있다(ascii 128, latin-1 256).
/// 실패하면 Python의 `UnicodeEncodeError` 문장을 돌려준다.
pub fn encode_narrow(text: &PyStr, codec: &str, limit: u32) -> Result<Vec<u8>, String> {
    let codes = text.to_vec();
    match codes.iter().position(|code| *code >= limit) {
        None => Ok(codes.iter().map(|code| *code as u8).collect()),
        Some(start) => {
            let mut end = start;
            while end < codes.len() && codes[end] >= limit {
                end += 1;
            }
            Err(if end - start == 1 {
                let code = codes[start];
                let shown = if code <= 0xFF {
                    format!("\\x{code:02x}")
                } else if code <= 0xFFFF {
                    format!("\\u{code:04x}")
                } else {
                    format!("\\U{code:08x}")
                };
                format!(
                    "'{codec}' codec can't encode character '{shown}' in position {start}: ordinal not in range({limit})"
                )
            } else {
                format!(
                    "'{codec}' codec can't encode characters in position {start}-{}: ordinal not in range({limit})",
                    end - 1
                )
            })
        }
    }
}

/// 유니코드의 Cased 속성. `str.title()`이 낱말의 경계를 정할 때 쓴다.
fn in_ranges(ranges: &[(u32, u32)], code: u32) -> bool {
    ranges
        .binary_search_by(|(low, high)| {
            if code < *low {
                std::cmp::Ordering::Greater
            } else if code > *high {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// 십진 숫자의 값. `int()`는 ASCII 밖의 십진 숫자도 받는다.
pub fn decimal_digit(code: u32) -> Option<u32> {
    let index = DECIMAL_ZEROS.partition_point(|zero| *zero <= code);
    let zero = *DECIMAL_ZEROS.get(index.checked_sub(1)?)?;
    (code - zero < 10).then_some(code - zero)
}

/// NFKC로 정규화하면 URL 구분 문자(`/ ? # @ :`)가 나오는 문자인가.
pub fn nfkc_has_url_delimiter(code: u32) -> bool {
    NFKC_URL_DELIMITERS.binary_search(&code).is_ok()
}

/// 문자 하나를 문자 하나로 옮기는 소문자 대응. `re.IGNORECASE`가 쓴다.
pub fn simple_lower(code: u32) -> u32 {
    let index = SIMPLE_LOWER.partition_point(|(first, _, _, _)| *first <= code);
    match index.checked_sub(1).map(|at| SIMPLE_LOWER[at]) {
        Some((first, last, step, delta)) if code <= last && (code - first) % step == 0 => {
            (code as i64 + delta as i64) as u32
        }
        _ => code,
    }
}

/// 대문자나 소문자 대응이 있는 문자인가(`_sre.unicode_iscased`).
pub fn has_simple_case(code: u32) -> bool {
    in_ranges(&CASED, code)
}

/// 대소문자를 무시할 때 이 소문자와 같이 맞는 다른 소문자들.
pub fn extra_cases(code: u32) -> &'static [u32] {
    match EXTRA_CASES.binary_search_by_key(&code, |(key, _)| *key) {
        Ok(index) => EXTRA_CASES[index].1,
        Err(_) => &[],
    }
}

/// 대소문자 표에서 문자 하나가 옮겨 가는 값을 붙인다. 표에 없으면 그대로다.
fn push_full(out: &mut PyStr, runs: &[(u32, u32, u32, i32)], multi: &[(u32, &[u32])], code: u32) {
    if let Ok(index) = multi.binary_search_by_key(&code, |(key, _)| *key) {
        multi[index].1.iter().for_each(|mapped| out.push(*mapped));
        return;
    }
    let index = runs.partition_point(|(first, _, _, _)| *first <= code);
    match index.checked_sub(1).map(|at| runs[at]) {
        Some((first, last, step, delta)) if code <= last && (code - first) % step == 0 => {
            out.push((code as i64 + delta as i64) as u32);
        }
        _ => out.push(code),
    }
}

/// `str.upper()`가 이 문자를 옮긴 값의 첫 글자. `re`가 대소문자를 무시할 때 쓰는 대문자 대응이다.
pub fn upper_first(code: u32) -> u32 {
    let mut mapped = PyStr::new();
    push_full(&mut mapped, &UPPER_RUNS, &UPPER_MULTI, code);
    mapped.chars().next().unwrap_or(code)
}

/// `codes[index]`의 소문자. 낱말 끝의 Σ는 ς가 된다(Python의 `lower_ucs4`).
fn push_lower(out: &mut PyStr, codes: &[u32], index: usize) {
    let code = codes[index];
    if code != 0x3A3 {
        return push_full(out, &LOWER_RUNS, &LOWER_MULTI, code);
    }
    let cased = |code: &u32| in_ranges(&CASED_PROPERTY, *code);
    let skipped = |code: &&u32| !in_ranges(&CASE_IGNORABLE, **code);
    let after_cased = codes[..index].iter().rev().find(skipped).is_some_and(cased);
    let before_cased = codes[index + 1..].iter().find(skipped).is_some_and(cased);
    out.push(if after_cased && !before_cased { 0x3C2 } else { 0x3C3 });
}

/// Python의 `str.capitalize()`. 첫 글자는 제목 글자, 나머지는 소문자.
pub fn capitalize(text: &PyStr) -> PyStr {
    let codes = text.to_vec();
    let mut out = PyStr::new();
    for index in 0..codes.len() {
        if index == 0 {
            push_full(&mut out, &TITLE_RUNS, &TITLE_MULTI, codes[0]);
        } else {
            push_lower(&mut out, &codes, index);
        }
    }
    out
}

/// Python의 `str.title()`. 대소문자가 있는 글자 뒤에서는 소문자, 그 밖에서는 제목 글자.
pub fn title(text: &PyStr) -> PyStr {
    let codes = text.to_vec();
    let mut out = PyStr::new();
    let mut previous_is_cased = false;
    for index in 0..codes.len() {
        if previous_is_cased {
            push_lower(&mut out, &codes, index);
        } else {
            push_full(&mut out, &TITLE_RUNS, &TITLE_MULTI, codes[index]);
        }
        previous_is_cased = in_ranges(&CASED_PROPERTY, codes[index]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> PyStr {
        PyStr::from(value)
    }

    #[test]
    fn keeps_lone_surrogates() {
        let mut value = PyStr::new();
        value.push(0xD83D);
        value.push(0xDC80);
        value.push('가' as u32);
        assert_eq!(value.to_vec(), vec![0xD83D, 0xDC80, 0xAC00]);
        assert_eq!(value.len(), 3);
        assert!(value.as_str().is_none());
        assert_eq!(PyStr::from_wide(&value.to_wide()).to_vec(), vec![0x1F480, 0xAC00]);
    }

    #[test]
    fn escapes_invalid_bytes_like_surrogateescape() {
        let value = PyStr::from_utf8_surrogateescape(b"a\xff\xed\xa0\x80\xe2\x82\xf0\x9f\x98z\xc3");
        assert_eq!(
            value.to_vec(),
            vec![0x61, 0xDCFF, 0xDCED, 0xDCA0, 0xDC80, 0xDCE2, 0xDC82, 0xDCF0, 0xDC9F, 0xDC98, 0x7A, 0xDCC3]
        );
    }

    #[test]
    fn repr_matches_python() {
        assert_eq!(repr(&text("abc")).as_str(), Some("'abc'"));
        assert_eq!(repr(&text("it's")).as_str(), Some("\"it's\""));
        assert_eq!(repr(&text("it's \"x\"")).as_str(), Some("'it\\'s \"x\"'"));
        assert_eq!(repr(&text("a\tb\n\\")).as_str(), Some("'a\\tb\\n\\\\'"));
        assert_eq!(repr(&text("\u{7f}\u{a0}\u{e9}\u{200b}한")).as_str(), Some("'\\x7f\\xa0é\\u200b한'"));
        assert_eq!(repr(&text("\u{1F600}\u{E0001}")).as_str(), Some("'😀\\U000e0001'"));
        assert_eq!(repr_bytes(b"a\nb\xe9'"), "b\"a\\nb\\xe9'\"");
    }

    #[test]
    fn utf8_errors_match_python() {
        let message = |bytes: &[u8]| decode_utf8(bytes).unwrap_err();
        assert_eq!(message(b"ab\xff"), "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
        assert_eq!(message(b"\xe2\x28\xa1"), "'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte");
        assert_eq!(message(b"\xed\xa0\x80"), "'utf-8' codec can't decode byte 0xed in position 0: invalid continuation byte");
        assert_eq!(message(b"x\xed\x95"), "'utf-8' codec can't decode bytes in position 1-2: unexpected end of data");
        assert_eq!(message(b"\xf0\x9f\x98\""), "'utf-8' codec can't decode bytes in position 0-2: invalid continuation byte");
        assert_eq!(message(b"\xf4\x90\x80\x80"), "'utf-8' codec can't decode byte 0xf4 in position 0: invalid continuation byte");
        assert_eq!(message(b"\xc0\xaf"), "'utf-8' codec can't decode byte 0xc0 in position 0: invalid start byte");
        assert!(decode_utf8("한글 😀".as_bytes()).is_ok());
    }

    #[test]
    fn narrow_encoding_errors_match_python() {
        assert_eq!(
            encode_narrow(&text("/한글"), "ascii", 128).unwrap_err(),
            "'ascii' codec can't encode characters in position 1-2: ordinal not in range(128)"
        );
        assert_eq!(
            encode_narrow(&text("ab€d"), "latin-1", 256).unwrap_err(),
            "'latin-1' codec can't encode character '\\u20ac' in position 2: ordinal not in range(256)"
        );
        assert_eq!(encode_narrow(&text("café"), "latin-1", 256).unwrap(), b"caf\xe9");
    }

    #[test]
    fn changes_case_like_python() {
        use crate::pycompat::vectors::{field, rows, show};
        let mut wrong = Vec::new();
        for row in rows("case") {
            let source = field(row[0]).unwrap();
            let got = [source.lower(), source.upper(), capitalize(&source), title(&source)];
            for (index, name) in ["lower", "upper", "capitalize", "title"].iter().enumerate() {
                let expected = field(row[index + 1]).unwrap();
                if got[index] != expected {
                    wrong.push(format!("{name}({}) = {}, expected {}", show(&source), show(&got[index]), show(&expected)));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first:\n{}", wrong.len(), wrong[..wrong.len().min(12)].join("\n"));
    }

    #[test]
    fn header_name_casing_matches_python() {
        let cased = |value: &str| title(&capitalize(&text(value))).to_string_lossy();
        assert_eq!(cased("X-API-KEY"), "X-Api-Key");
        assert_eq!(cased("x_custom_token"), "X_Custom_Token");
        assert_eq!(cased("X-1a-b2c"), "X-1A-B2C");
        assert_eq!(cased(" lead"), " Lead");
        assert_eq!(cased("content-type"), "Content-Type");
    }

    #[test]
    fn strip_uses_python_whitespace() {
        assert!(text("\u{a0}\u{2028}\t\u{1c} \u{3000}").is_blank());
        assert!(!text("\u{200b}").is_blank());
        assert!(!text("\u{feff}").is_blank());
        assert_eq!(text(" \u{a0}a b\n").strip().as_str(), Some("a b"));
    }

    #[test]
    fn unicode_tables_match_python() {
        assert_eq!(decimal_digit('7' as u32), Some(7));
        assert_eq!(decimal_digit(0x0663), Some(3));
        assert_eq!(decimal_digit(0xFF19), Some(9));
        assert_eq!(decimal_digit('a' as u32), None);
        assert_eq!(decimal_digit(0xB2), None);
        assert!(nfkc_has_url_delimiter(0x2100));
        assert!(nfkc_has_url_delimiter(0xFF0F));
        assert!(!nfkc_has_url_delimiter(0xE9));
        assert_eq!(simple_lower('A' as u32), 'a' as u32);
        assert_eq!(simple_lower(0x100), 0x101);
        assert_eq!(simple_lower(0x101), 0x101);
        assert_eq!(simple_lower(0x130), 'i' as u32);
        assert_eq!(simple_lower(0x1E9E), 0xDF);
        assert_eq!(simple_lower(0x10400), 0x10428);
        assert!(has_simple_case('z' as u32));
        assert!(has_simple_case(0xDF));
        assert!(!has_simple_case(0xAC00));
        assert!(!has_simple_case('1' as u32));
        assert!(extra_cases('s' as u32).contains(&0x17F));
        assert!(extra_cases('a' as u32).is_empty());
    }

    #[test]
    fn lower_handles_final_sigma() {
        assert_eq!(text("ΟΔΟΣ ΑΣ").lower().as_str(), Some("οδος ας"));
        assert_eq!(text("LocalHost").lower().as_str(), Some("localhost"));
        assert_eq!(text("가나다라").slice(1, 3).as_str(), Some("나다"));
    }
}
