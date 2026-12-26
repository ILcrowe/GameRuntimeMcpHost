//! Python `urllib.parse`·`ipaddress`(3.12)의 주소 해석.
//!
//! Runtime endpoint가 loopback인지 가리는 판정과 요청 주소를 나누는 방식이 Python Host와 같아야
//! 같은 Descriptor에서 같은 곳으로 같은 요청이 간다. 그래서 표준 규격이 아니라 Python의 동작을 따른다.

use crate::pycompat::errors::PyError;
use crate::pycompat::pystr::{self, PyStr};

fn text(codes: &[u32]) -> PyStr {
    PyStr::from_chars(codes.iter().copied())
}

fn codes(source: &str) -> Vec<u32> {
    source.chars().map(|character| character as u32).collect()
}

fn find(haystack: &[u32], needle: char) -> Option<usize> {
    haystack.iter().position(|code| *code == needle as u32)
}

fn is_ascii_digit(code: u32) -> bool {
    ('0' as u32..='9' as u32).contains(&code)
}

fn is_ascii_alpha(code: u32) -> bool {
    char::from_u32(code).is_some_and(|character| character.is_ascii_alphabetic())
}

fn is_hex_digit(code: u32) -> bool {
    char::from_u32(code).is_some_and(|character| character.is_ascii_hexdigit())
}

/// `urlsplit`의 결과.
#[derive(Debug, Default)]
pub struct Split {
    pub scheme: Vec<u32>,
    pub netloc: Vec<u32>,
    pub path: Vec<u32>,
    pub query: Vec<u32>,
    pub fragment: Vec<u32>,
}

/// `urllib.parse.urlsplit(url, scheme)`.
pub fn urlsplit(url: &[u32], default_scheme: &[u32]) -> Result<Split, PyError> {
    let unsafe_byte = |code: &u32| matches!(*code, 0x09 | 0x0A | 0x0D);
    // 앞쪽의 제어 문자와 빈칸을 떼고, 탭과 줄바꿈은 어디에 있든 지운다.
    let mut url: Vec<u32> = url.iter().copied().skip_while(|code| *code <= 0x20).filter(|code| !unsafe_byte(code)).collect();
    let trimmed_start = default_scheme.iter().position(|code| *code > 0x20).unwrap_or(default_scheme.len());
    let trimmed_end = default_scheme.iter().rposition(|code| *code > 0x20).map_or(trimmed_start, |index| index + 1);
    let mut scheme: Vec<u32> =
        default_scheme[trimmed_start..trimmed_end].iter().copied().filter(|code| !unsafe_byte(code)).collect();

    if let Some(colon) = find(&url, ':') {
        let scheme_character = |code: &u32| {
            char::from_u32(*code).is_some_and(|character| character.is_ascii_alphanumeric() || "+-.".contains(character))
        };
        if colon > 0 && is_ascii_alpha(url[0]) && url[..colon].iter().all(scheme_character) {
            scheme = text(&url[..colon]).lower().to_vec();
            url.drain(..=colon);
        }
    }

    let mut netloc = Vec::new();
    if url.starts_with(&['/' as u32, '/' as u32]) {
        let end = (2..url.len()).find(|index| "/?#".contains(char::from_u32(url[*index]).unwrap_or(' '))).unwrap_or(url.len());
        netloc = url[2..end].to_vec();
        url.drain(..end);
        let open = find(&netloc, '[');
        if open.is_some() != find(&netloc, ']').is_some() {
            return Err(PyError::value("Invalid IPv6 URL"));
        }
        if let Some(open) = open {
            let after = &netloc[open + 1..];
            check_bracketed_host(&after[..find(after, ']').unwrap_or(after.len())])?;
        }
    }
    let mut fragment = Vec::new();
    if let Some(hash) = find(&url, '#') {
        fragment = url[hash + 1..].to_vec();
        url.truncate(hash);
    }
    let mut query = Vec::new();
    if let Some(mark) = find(&url, '?') {
        query = url[mark + 1..].to_vec();
        url.truncate(mark);
    }
    check_netloc(&netloc)?;
    Ok(Split { scheme, netloc, path: url, query, fragment })
}

/// `urllib.parse._check_bracketed_host`.
fn check_bracketed_host(host: &[u32]) -> Result<(), PyError> {
    if host.first() == Some(&('v' as u32)) {
        // `\Av[a-fA-F0-9]+\..+\Z`
        let digits = host[1..].iter().take_while(|code| is_hex_digit(**code)).count();
        let valid = digits >= 1 && host.get(1 + digits) == Some(&('.' as u32)) && host.len() > digits + 2;
        return if valid { Ok(()) } else { Err(PyError::value("IPvFuture address is invalid")) };
    }
    match ip_address(host)? {
        Ip::V4(_) => Err(PyError::value("An IPv4 address cannot be in brackets")),
        Ip::V6 { .. } => Ok(()),
    }
}

/// `urllib.parse._checknetloc`: 정규화하면 구분 문자가 나오는 문자를 호스트 자리에서 거절한다.
fn check_netloc(netloc: &[u32]) -> Result<(), PyError> {
    if netloc.iter().any(|code| pystr::nfkc_has_url_delimiter(*code)) {
        let mut message = PyStr::from("netloc '");
        message.push_py(&text(netloc));
        message.push_str("' contains invalid characters under NFKC normalization");
        return Err(PyError::value(message));
    }
    Ok(())
}

/// `SplitResult.hostname`.
pub fn hostname(netloc: &[u32]) -> Option<PyStr> {
    let host_info = match netloc.iter().rposition(|code| *code == '@' as u32) {
        Some(at) => &netloc[at + 1..],
        None => netloc,
    };
    let host = match find(host_info, '[') {
        Some(open) => {
            let bracketed = &host_info[open + 1..];
            &bracketed[..find(bracketed, ']').unwrap_or(bracketed.len())]
        }
        None => &host_info[..find(host_info, ':').unwrap_or(host_info.len())],
    };
    if host.is_empty() {
        return None;
    }
    // IPv6 구역 이름은 소문자로 바꾸지 않는다.
    let percent = find(host, '%').unwrap_or(host.len());
    let mut out = text(&host[..percent]).lower();
    out.push_py(&text(&host[percent..]));
    Some(out)
}

/// `ipaddress.ip_address`의 결과.
#[derive(Debug, PartialEq)]
pub enum Ip {
    V4(u32),
    V6 { value: u128, scoped: bool },
}

impl Ip {
    /// `is_loopback`(3.12): IPv4는 127.0.0.0/8, IPv6는 `::1`뿐이다.
    pub fn is_loopback(&self) -> bool {
        match self {
            Ip::V4(value) => value >> 24 == 127,
            Ip::V6 { value, .. } => *value == 1,
        }
    }
}

/// `ipaddress.ip_address(text)`. Python의 엄격한 표기만 받는다.
pub fn ip_address(address: &[u32]) -> Result<Ip, PyError> {
    if let Some(value) = parse_ipv4(address) {
        return Ok(Ip::V4(value));
    }
    if let Some((value, scoped)) = parse_ipv6(address) {
        return Ok(Ip::V6 { value, scoped });
    }
    let mut message = pystr::repr(&text(address));
    message.push_str(" does not appear to be an IPv4 or IPv6 address");
    Err(PyError::value(message))
}

fn parse_ipv4(address: &[u32]) -> Option<u32> {
    if address.is_empty() || find(address, '/').is_some() {
        return None;
    }
    let octets: Vec<&[u32]> = address.split(|code| *code == '.' as u32).collect();
    if octets.len() != 4 {
        return None;
    }
    let mut value = 0u32;
    for octet in octets {
        let plain = !octet.is_empty() && octet.len() <= 3 && octet.iter().all(|code| is_ascii_digit(*code));
        if !plain || (octet.len() > 1 && octet[0] == '0' as u32) {
            return None;
        }
        let number = octet.iter().fold(0u32, |sum, code| sum * 10 + (code - '0' as u32));
        if number > 255 {
            return None;
        }
        value = value << 8 | number;
    }
    Some(value)
}

fn parse_ipv6(address: &[u32]) -> Option<(u128, bool)> {
    const HEXTETS: usize = 8;
    if find(address, '/').is_some() {
        return None;
    }
    let (address, scoped) = match find(address, '%') {
        Some(percent) => {
            let scope = &address[percent + 1..];
            if scope.is_empty() || find(scope, '%').is_some() {
                return None;
            }
            (&address[..percent], true)
        }
        None => (address, false),
    };
    if address.is_empty() {
        return None;
    }
    let mut parts: Vec<Vec<u32>> = address.split(|code| *code == ':' as u32).map(<[u32]>::to_vec).collect();
    if parts.len() < 3 {
        return None;
    }
    if parts.last().is_some_and(|last| find(last, '.').is_some()) {
        let embedded = parse_ipv4(&parts.pop()?)?;
        parts.push(codes(&format!("{:x}", embedded >> 16)));
        parts.push(codes(&format!("{:x}", embedded & 0xFFFF)));
    }
    if parts.len() > HEXTETS + 1 {
        return None;
    }
    let mut skip = None;
    for index in 1..parts.len() - 1 {
        if parts[index].is_empty() {
            if skip.is_some() {
                return None;
            }
            skip = Some(index);
        }
    }
    let (high, low, skipped) = match skip {
        Some(index) => {
            let mut high = index;
            let mut low = parts.len() - index - 1;
            if parts[0].is_empty() {
                high -= 1;
                if high > 0 {
                    return None;
                }
            }
            if parts[parts.len() - 1].is_empty() {
                low -= 1;
                if low > 0 {
                    return None;
                }
            }
            if high + low > HEXTETS - 1 {
                return None;
            }
            (high, low, HEXTETS - (high + low))
        }
        None => {
            if parts.len() != HEXTETS {
                return None;
            }
            (parts.len(), 0, 0)
        }
    };
    let hextet = |part: &[u32]| -> Option<u128> {
        if part.is_empty() || part.len() > 4 || !part.iter().all(|code| is_hex_digit(*code)) {
            return None;
        }
        u128::from_str_radix(&text(part).to_string_lossy(), 16).ok()
    };
    let mut value = 0u128;
    for part in &parts[..high] {
        value = value << 16 | hextet(part)?;
    }
    value = value.checked_shl(16 * skipped as u32).unwrap_or(0);
    for part in &parts[parts.len() - low..] {
        value = value << 16 | hextet(part)?;
    }
    Some((value, scoped))
}

/// Python Host가 Descriptor를 읽을 때 하는 endpoint 검사.
pub fn check_endpoint(endpoint: &PyStr) -> Result<(), PyError> {
    let split = urlsplit(&endpoint.to_vec(), &[])?;
    let loopback = match hostname(&split.netloc) {
        Some(host) => ip_address(&host.to_vec())?.is_loopback(),
        None => false,
    };
    if !loopback {
        return Err(PyError::value("Runtime endpoint must use a numeric loopback address."));
    }
    Ok(())
}

/// `urllib.request.Request(url)`이 주소에서 뽑는 값.
#[derive(Debug)]
pub struct Target {
    /// `Request.full_url`. 요청을 보낼 때는 쓰지 않고, 정답 표 대조 테스트가 Python의 값과 견준다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub full_url: PyStr,
    /// `Request.type`.
    pub scheme: PyStr,
    /// `Request.host`가 되기 전의 글자(`%` 풀이 전). `//`로 시작하지 않으면 없다.
    pub host: Option<PyStr>,
    /// `Request.selector`.
    pub selector: PyStr,
}

/// `urllib.parse.unwrap`.
fn unwrap(url: &PyStr) -> Vec<u32> {
    let mut url = url.strip().to_vec();
    if url.first() == Some(&('<' as u32)) && url.last() == Some(&('>' as u32)) {
        url = text(&url[1..url.len() - 1]).strip().to_vec();
    }
    if url.starts_with(&codes("URL:")) {
        url = text(&url[4..]).strip().to_vec();
    }
    url
}

/// `urllib.request.Request(url)`의 주소 해석. 실패하면 Python과 같은 ValueError다.
pub fn request_target(url: &PyStr) -> Result<Target, PyError> {
    let unwrapped = unwrap(url);
    let (base, fragment) = match unwrapped.iter().rposition(|code| *code == '#' as u32) {
        Some(hash) => (&unwrapped[..hash], Some(&unwrapped[hash + 1..])),
        None => (&unwrapped[..], None),
    };
    let mut full_url = text(base);
    if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) {
        full_url.push('#' as u32);
        full_url.push_py(&text(fragment));
    }
    // `([^/:]+):(.*)`
    let colon = match base.iter().position(|code| *code == '/' as u32 || *code == ':' as u32) {
        Some(index) if index > 0 && base[index] == ':' as u32 => index,
        _ => {
            let mut message = PyStr::from("unknown url type: ");
            message.push_py(&pystr::repr(&full_url));
            return Err(PyError::value(message));
        }
    };
    let scheme = text(&base[..colon]).lower();
    let rest = &base[colon + 1..];
    // `//([^/#?]*)(.*)`
    let (host, selector) = if rest.starts_with(&['/' as u32, '/' as u32]) {
        let end = (2..rest.len()).find(|index| "/#?".contains(char::from_u32(rest[*index]).unwrap_or(' '))).unwrap_or(rest.len());
        let mut path = rest[end..].to_vec();
        if path.first().is_some_and(|code| *code != '/' as u32) {
            path.insert(0, '/' as u32);
        }
        (Some(text(&rest[2..end])), text(&path))
    } else {
        (None, text(rest))
    };
    // `request_host()`가 전체 주소를 한 번 더 해석한다.
    urlsplit(&full_url.to_vec(), &[])?;
    Ok(Target { full_url, scheme, host, selector })
}

/// `urlparse(url)` 뒤 `urlunparse`로 다시 이은 글자와 scheme. Redirect 처리가 쓴다.
pub fn reassemble(url: &[u32]) -> Result<(Vec<u32>, Vec<u32>), PyError> {
    const USES_PARAMS: [&str; 16] = [
        "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu", "sip", "sips", "mms",
        "sftp", "tel",
    ];
    const USES_NETLOC: [&str; 27] = [
        "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https", "shttp", "snews",
        "prospero", "rtsp", "rtsps", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs", "git", "git+ssh", "ws", "wss",
        "itms-services",
    ];
    let split = urlsplit(url, &[])?;
    let scheme_text = text(&split.scheme);
    let listed = |list: &[&str]| list.iter().any(|name| scheme_text.eq_str(name));
    let mut path = split.path.clone();
    let mut params: Vec<u32> = Vec::new();
    if listed(&USES_PARAMS) {
        // `_splitparams`: 마지막 `/` 뒤의 첫 `;`에서 나눈다.
        let from = path.iter().rposition(|code| *code == '/' as u32).unwrap_or(0);
        if let Some(semicolon) = (from..path.len()).find(|index| path[*index] == ';' as u32) {
            params = path[semicolon + 1..].to_vec();
            path.truncate(semicolon);
        }
    }
    if path.is_empty() && !split.netloc.is_empty() {
        path.push('/' as u32);
    }
    let mut out = path;
    if !params.is_empty() {
        out.push(';' as u32);
        out.extend_from_slice(&params);
    }
    let double_slash = out.starts_with(&['/' as u32, '/' as u32]);
    if !split.netloc.is_empty() || (!split.scheme.is_empty() && listed(&USES_NETLOC) && !double_slash) {
        if out.first().is_some_and(|code| *code != '/' as u32) {
            out.insert(0, '/' as u32);
        }
        out = [&codes("//"), &split.netloc[..], &out[..]].concat();
    }
    if !split.scheme.is_empty() {
        out = [&split.scheme[..], &codes(":"), &out[..]].concat();
    }
    if !split.query.is_empty() {
        out.push('?' as u32);
        out.extend_from_slice(&split.query);
    }
    if !split.fragment.is_empty() {
        out.push('#' as u32);
        out.extend_from_slice(&split.fragment);
    }
    Ok((out, split.scheme))
}

/// `quote(text, encoding="iso-8859-1", safe=string.punctuation)`. 응답 헤더에서 온 글자라 모두 한 바이트다.
pub fn quote_latin1(source: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    for code in source {
        if (0x21..=0x7E).contains(code) {
            out.push(*code);
        } else {
            out.extend(codes(&format!("%{:02X}", code & 0xFF)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pycompat::vectors::{field, rows as vectors, show};

    #[test]
    fn checks_endpoints_like_python() {
        let check = |endpoint: &str| check_endpoint(&PyStr::from(endpoint)).map_err(|error| error.message.to_string_lossy());
        assert_eq!(check("http://127.0.0.1:8080"), Ok(()));
        assert_eq!(check("http://[::1]:8080/x"), Ok(()));
        assert_eq!(check("http://localhost:8080"), Err("'localhost' does not appear to be an IPv4 or IPv6 address".to_string()));
        assert_eq!(check("http://10.0.0.1"), Err("Runtime endpoint must use a numeric loopback address.".to_string()));
        let mut wrong = Vec::new();
        for row in vectors("endpoint") {
            let endpoint = field(row[0]).unwrap();
            let got = match check_endpoint(&endpoint) {
                Ok(()) => PyStr::from("ok"),
                Err(error) => error.message,
            };
            if got != field(row[1]).unwrap() {
                wrong.push(format!("{} gave {} but should be {}", show(&endpoint), show(&got), show(&field(row[1]).unwrap())));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }

    #[test]
    fn reads_request_urls_like_python() {
        let mut wrong = Vec::new();
        for row in vectors("request") {
            let url = field(row[0]).unwrap();
            let got = match request_target(&url) {
                Ok(target) => vec![Some(target.scheme), target.host, Some(target.selector), Some(target.full_url)],
                Err(error) => vec![Some(PyStr::from("!")), Some(error.message)],
            };
            let expected: Vec<Option<PyStr>> = row[1..].iter().map(|value| field(value)).collect();
            if got != expected {
                wrong.push(format!("{}: {:?} should be {:?}", show(&url), got, expected));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }

    #[test]
    fn rebuilds_redirect_urls_like_python() {
        let mut wrong = Vec::new();
        for row in vectors("redirect") {
            let url = field(row[0]).unwrap();
            let got = match reassemble(&url.to_vec()) {
                Ok((rebuilt, scheme)) => vec![text(&scheme), text(&quote_latin1(&rebuilt))],
                Err(error) => vec![PyStr::from("!"), error.message],
            };
            let expected: Vec<PyStr> = row[1..].iter().map(|value| field(value).unwrap()).collect();
            if got != expected {
                wrong.push(format!("{}: {:?} should be {:?}", show(&url), got, expected));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }
}
