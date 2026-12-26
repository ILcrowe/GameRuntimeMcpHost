//! Python `pathlib`(3.12, Windows)의 경로 글자 규칙과 `glob`·`rglob`.
//!
//! Session Descriptor를 고르는 순서와 오류 문장에 경로 글자가 그대로 쓰이므로,
//! 경로를 나누고 잇는 방식과 폴더를 훑는 순서를 Python과 같게 맞춘다.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};

use crate::pycompat::errors::PyError;
use crate::pycompat::pystr::{self, PyStr};
use crate::pycompat::winapi::{self, EntryKind};

const SEP: u32 = '\\' as u32;
const ALT: u32 = '/' as u32;
const COLON: u32 = ':' as u32;

fn text(codes: &[u32]) -> PyStr {
    PyStr::from_chars(codes.iter().copied())
}

fn is_sep(code: u32) -> bool {
    code == SEP || code == ALT
}

/// `ntpath.splitroot`: (드라이브, 뿌리, 나머지).
fn splitroot(path: &[u32]) -> (&[u32], &[u32], &[u32]) {
    let at = |index: usize| path.get(index).copied();
    if at(0).is_some_and(is_sep) {
        if at(1).is_some_and(is_sep) {
            // UNC(\\server\share)나 장치(\\.\device, \\?\device) 경로.
            let unc: Vec<u32> = "\\\\?\\UNC\\".chars().map(|character| character as u32).collect();
            let prefix_matches = path.len() >= 8
                && path[..8].iter().zip(&unc).all(|(code, expected)| {
                    let code = if is_sep(*code) { SEP } else { *code };
                    char::from_u32(code).map(|character| character.to_ascii_uppercase() as u32) == Some(*expected)
                });
            let start = if prefix_matches { 8 } else { 2 };
            let find = |from: usize| (from..path.len()).find(|index| is_sep(path[*index]));
            let Some(first) = find(start.min(path.len())) else { return (path, &[], &[]) };
            let Some(second) = find(first + 1) else { return (path, &[], &[]) };
            (&path[..second], &path[second..second + 1], &path[second + 1..])
        } else {
            (&[], &path[..1], &path[1..])
        }
    } else if at(1) == Some(COLON) {
        if at(2).is_some_and(is_sep) {
            (&path[..2], &path[2..3], &path[3..])
        } else {
            (&path[..2], &[], &path[2..])
        }
    } else {
        (&[], &[], path)
    }
}

/// `ntpath.join(first, second)`.
fn join(first: &[u32], second: &[u32]) -> Vec<u32> {
    let lower = |codes: &[u32]| text(codes).lower();
    let (mut drive, mut root, rest) = {
        let (drive, root, rest) = splitroot(first);
        (drive.to_vec(), root.to_vec(), rest.to_vec())
    };
    let mut rest = rest;
    let (other_drive, other_root, other_rest) = splitroot(second);
    let mut replaced = false;
    if !other_root.is_empty() {
        if !other_drive.is_empty() || drive.is_empty() {
            drive = other_drive.to_vec();
        }
        root = other_root.to_vec();
        rest = other_rest.to_vec();
        replaced = true;
    } else if !other_drive.is_empty() && other_drive != drive.as_slice() {
        if lower(other_drive) != lower(&drive) {
            drive = other_drive.to_vec();
            root = other_root.to_vec();
            rest = other_rest.to_vec();
            replaced = true;
        } else {
            drive = other_drive.to_vec();
        }
    }
    if !replaced {
        if rest.last().is_some_and(|code| !is_sep(*code)) {
            rest.push(SEP);
        }
        rest.extend_from_slice(other_rest);
    }
    let mut out = drive.clone();
    let unc_without_root =
        !rest.is_empty() && root.is_empty() && drive.last().is_some_and(|code| *code != COLON && !is_sep(*code));
    if unc_without_root {
        out.push(SEP);
    } else {
        out.extend_from_slice(&root);
    }
    out.extend_from_slice(&rest);
    out
}

/// `pathlib.Path` 하나. 글자 표현은 Python의 `str(path)`와 같다.
#[derive(Clone, Debug)]
pub struct PyPath {
    drive: PyStr,
    root: PyStr,
    tail: Vec<PyStr>,
    text: PyStr,
}

impl PyPath {
    /// `Path(text)`.
    pub fn new(source: &PyStr) -> PyPath {
        let (drive, root, tail) = parse(&source.to_vec());
        PyPath::from_parts(drive, root, tail)
    }

    fn from_parts(drive: PyStr, root: PyStr, tail: Vec<PyStr>) -> PyPath {
        let formatted = format_parts(&drive, &root, &tail);
        let text = if formatted.is_empty() { PyStr::from(".") } else { formatted };
        PyPath { drive, root, tail, text }
    }

    /// `str(path)`.
    pub fn as_str(&self) -> &PyStr {
        &self.text
    }

    /// `path / first / second ...`. Python처럼 원래 글자들을 `ntpath.join`으로 이은 뒤 다시 나눈다.
    pub fn joined(&self, names: &[&str]) -> PyPath {
        // 빈 경로의 원래 글자는 "."이 아니라 빈 글자다.
        let mut raw = format_parts(&self.drive, &self.root, &self.tail).to_vec();
        for name in names {
            raw = join(&raw, &PyStr::from(*name).to_vec());
        }
        PyPath::new(&text(&raw))
    }

    /// `path.name`.
    pub fn name(&self) -> PyStr {
        self.tail.last().cloned().unwrap_or_default()
    }

    /// `path._make_child_relpath(name)`.
    pub fn child(&self, name: &PyStr) -> PyPath {
        let mut child_text = PyStr::new();
        if !self.tail.is_empty() {
            child_text.push_py(&self.text);
            child_text.push(SEP);
            child_text.push_py(name);
        } else if !self.text.eq_str(".") {
            child_text.push_py(&self.text);
            child_text.push_py(name);
        } else {
            child_text.push_py(name);
        }
        let mut tail = self.tail.clone();
        tail.push(name.clone());
        PyPath { drive: self.drive.clone(), root: self.root.clone(), tail, text: child_text }
    }

    /// 대소문자를 무시한 비교용 글자. Windows에서 `Path`끼리의 같음은 이 값으로 정한다.
    pub fn normcase(&self) -> PyStr {
        self.text.lower()
    }

    pub fn to_os_string(&self) -> OsString {
        OsString::from_wide(&self.text.to_wide())
    }
}

impl PartialEq for PyPath {
    fn eq(&self, other: &PyPath) -> bool {
        self.normcase() == other.normcase()
    }
}

/// `PurePath._parse_path`.
fn parse(source: &[u32]) -> (PyStr, PyStr, Vec<PyStr>) {
    if source.is_empty() {
        return (PyStr::new(), PyStr::new(), Vec::new());
    }
    let normalized: Vec<u32> = source.iter().map(|code| if *code == ALT { SEP } else { *code }).collect();
    let (drive, root, rest) = splitroot(&normalized);
    let mut root = root.to_vec();
    if root.is_empty() && drive.first() == Some(&SEP) && drive.last() != Some(&SEP) {
        let parts: Vec<&[u32]> = drive.split(|code| *code == SEP).collect();
        // `parts[2] not in '?.'`는 부분 글자 검사다.
        let special = |part: &[u32]| {
            matches!(part.iter().map(|code| char::from_u32(*code)).collect::<Option<String>>().as_deref(), Some("" | "?" | "." | "?."))
        };
        if (parts.len() == 4 && !special(parts[2])) || parts.len() == 6 {
            root = vec![SEP];
        }
    }
    let tail = rest
        .split(|code| *code == SEP)
        .filter(|part| !part.is_empty() && *part != ['.' as u32])
        .map(text)
        .collect();
    (text(drive), text(&root), tail)
}

/// `PurePath._format_parsed_parts`.
fn format_parts(drive: &PyStr, root: &PyStr, tail: &[PyStr]) -> PyStr {
    let mut out = PyStr::new();
    let mut parts: Vec<&PyStr> = tail.iter().collect();
    let dot = PyStr::from(".");
    if !drive.is_empty() || !root.is_empty() {
        out.push_py(drive);
        out.push_py(root);
    } else if tail.first().is_some_and(|first| !splitroot(&first.to_vec()).0.is_empty()) {
        parts.insert(0, &dot);
    }
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push(SEP);
        }
        out.push_py(part);
    }
    out
}

/// `path.suffix`. 이름 하나를 받아 마지막 점부터의 글자를 돌려준다.
fn suffix_of(name: &PyStr) -> PyStr {
    let codes = name.to_vec();
    match codes.iter().rposition(|code| *code == '.' as u32) {
        Some(dot) if dot > 0 && dot < codes.len() - 1 => text(&codes[dot..]),
        _ => PyStr::new(),
    }
}

/// `Path(name).suffix`. 이름을 경로로 다시 읽은 뒤의 확장자다.
pub fn suffix_of_name(name: &PyStr) -> PyStr {
    suffix_of(&PyPath::new(name).name())
}

/// 이름에서 확장자 길이만큼을 뗀 글자. Python Host의 `name[: -len(suffix)] if suffix else name`.
pub fn stem_of_name(name: &PyStr) -> (PyStr, PyStr) {
    let suffix = suffix_of_name(name);
    let length = name.len();
    (name.slice(0, length - suffix.len()), suffix)
}

/// `Path.home()`. 못 정하면 Python의 RuntimeError 문장을 돌려준다.
pub fn home(environment: &dyn Fn(&str) -> Option<PyStr>) -> Result<PyPath, PyError> {
    let tilde = PyStr::from("~");
    let user_home = match environment("USERPROFILE") {
        Some(profile) => profile,
        None => match environment("HOMEPATH") {
            None => tilde.clone(),
            Some(home_path) => {
                let drive = environment("HOMEDRIVE").unwrap_or_default();
                text(&join(&drive.to_vec(), &home_path.to_vec()))
            }
        },
    };
    if user_home.starts_with("~") {
        return Err(PyError::other("Could not determine home directory."));
    }
    Ok(PyPath::new(&user_home))
}

// 파일 상태 -----------------------------------------------------------------------------------

/// `[WinError N] 설명: '경로'`.
pub fn windows_error(code: u32, path: &PyStr) -> PyError {
    let mut message = winapi::win_error(code);
    message.push_str(": ");
    message.push_py(&pystr::repr(path));
    PyError::os(message)
}

fn os_code(error: &std::io::Error) -> u32 {
    error.raw_os_error().map_or(87, |code| code as u32)
}

/// 수정 시각(100ns 단위). 실패하면 Python의 `Path.stat()`과 같은 문장의 오류다.
pub fn modified(path: &PyPath) -> Result<u64, PyError> {
    use std::os::windows::fs::MetadataExt;
    match std::fs::metadata(path.to_os_string()) {
        Ok(metadata) => Ok(metadata.last_write_time()),
        Err(error) => Err(windows_error(os_code(&error), path.as_str())),
    }
}

/// `path.is_dir()`. 없는 경로는 거짓이고, 그 밖의 실패는 오류다.
fn is_dir(path: &PyPath) -> Result<bool, PyError> {
    match std::fs::metadata(path.to_os_string()) {
        Ok(metadata) => Ok(metadata.is_dir()),
        Err(error) => {
            let code = os_code(&error);
            // 없는 경로(ENOENT·ENOTDIR)와 pathlib이 따로 넘기는 Windows 오류.
            if matches!(code, 2 | 3 | 6 | 15 | 18 | 21 | 53 | 67 | 114 | 123 | 130 | 161 | 206 | 267 | 1921) {
                Ok(false)
            } else {
                Err(windows_error(code, path.as_str()))
            }
        }
    }
}

/// 파일을 다 읽는다. 실패하면 Python의 `open()`과 같은 문장의 오류다.
pub fn read_file(path: &PyPath) -> Result<Vec<u8>, PyError> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    // 파이썬의 open()처럼 읽기·쓰기 공유만 허용한다. Rust 기본값은 지우기 공유까지 허용해,
    // 다른 프로세스가 지우려고 연 파일에서 두 구현의 성공·실패가 갈린다.
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path.to_os_string())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read().map_err(|error| {
        let (number, reason) = match os_code(&error) {
            2 | 3 | 15 | 18 | 53 | 67 | 161 | 206 => (2, "No such file or directory"),
            5 | 16 | 19..=36 | 65 | 82 | 83 | 108 | 132 | 158 | 167 => (13, "Permission denied"),
            80 | 183 => (17, "File exists"),
            4 => (24, "Too many open files"),
            _ => (22, "Invalid argument"),
        };
        let mut message = PyStr::from(format!("[Errno {number}] {reason}: "));
        message.push_py(&pystr::repr(path.as_str()));
        PyError::os(message)
    })
}

/// `ntpath.normpath`(3.12의 `_Py_normpath`). 빈 결과는 `.`이다.
fn normpath(source: &[u32]) -> Vec<u32> {
    const DOT: u32 = '.' as u32;
    let size = source.len();
    let sep_at = |index: usize| index < size && is_sep(source[index]);
    let sep_or_end = |index: usize| index >= size || is_sep(source[index]);
    let mut out: Vec<u32> = Vec::new();
    let mut at = 0;
    // 이 자리 앞으로는 `..`이 지우지 못한다.
    let mut floor = 0;
    let mut last = 0u32;
    if size >= 1 && source[0] == DOT && sep_at(1) {
        at = 2;
        while sep_at(at) {
            at += 1;
        }
        last = SEP;
    } else if size >= 2 && source[1] == COLON {
        out.extend_from_slice(&source[..2]);
        at = 2;
        floor = 2;
        last = COLON;
    } else if sep_at(0) && sep_at(1) {
        // `\\`로 시작하는 경로는 첫 두 조각(서버와 공유 이름, `?`와 장치)을 그대로 둔다.
        let mut remaining = 2;
        out.extend_from_slice(&[SEP, SEP]);
        at = 2;
        while at < size && remaining > 0 {
            last = if is_sep(source[at]) { SEP } else { source[at] };
            if last == SEP {
                remaining -= 1;
            }
            out.push(last);
            at += 1;
        }
        floor = if remaining > 0 { out.len() } else { out.len() - 1 };
    }
    while at < size {
        let code = if source[at] == ALT { SEP } else { source[at] };
        if last != SEP {
            out.push(code);
            last = code;
        } else if code == DOT && sep_or_end(at + 1) {
            // `.` 조각은 버린다.
        } else if code == DOT && source.get(at + 1) == Some(&DOT) && sep_or_end(at + 2) {
            let mut start = out.len();
            while start != floor {
                start -= 1;
                if out[start] != SEP {
                    break;
                }
            }
            while start != floor && out[start - 1] != SEP {
                start -= 1;
            }
            let previous_is_parent = out.get(start) == Some(&DOT)
                && out.get(start + 1) == Some(&DOT)
                && out.get(start + 2).is_some_and(|code| is_sep(*code));
            if out.len() == floor || previous_is_parent {
                out.extend_from_slice(&[DOT, DOT]);
                last = DOT;
            } else if out.get(start) == Some(&SEP) {
                out.truncate(start + 1);
            } else {
                out.truncate(start);
            }
            at += 1;
        } else if code != SEP {
            out.push(code);
            last = code;
        }
        at += 1;
    }
    while out.len() > floor + 1 && out.last() == Some(&SEP) {
        out.pop();
    }
    if out.is_empty() {
        out.push(DOT);
    }
    out
}

/// `ntpath.split`: (머리, 마지막 조각).
fn split(path: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (drive, root, rest) = splitroot(path);
    let cut = rest.iter().rposition(|code| is_sep(*code)).map_or(0, |index| index + 1);
    let mut head = rest[..cut].to_vec();
    while head.last().is_some_and(|code| is_sep(*code)) {
        head.pop();
    }
    ([drive, root, &head].concat(), rest[cut..].to_vec())
}

/// 운영체제가 알려 주는 최종 경로(`\\?\`로 시작한다). 실패하면 Windows 오류 번호다.
fn final_path(path: &[u32]) -> Result<Vec<u32>, u32> {
    match std::fs::canonicalize(OsString::from_wide(&text(path).to_wide())) {
        Ok(real) => Ok(PyStr::from_wide(&real.as_os_str().encode_wide().collect::<Vec<u16>>()).to_vec()),
        Err(error) => Err(os_code(&error)),
    }
}

/// `ntpath.realpath(path)`(strict=False).
fn realpath(source: &[u32]) -> Vec<u32> {
    let codes = |value: &str| value.chars().map(|character| character as u32).collect::<Vec<u32>>();
    let prefix = codes("\\\\?\\");
    let unc_prefix = codes("\\\\?\\UNC\\");
    let mut path = normpath(source);
    if text(&path).lower().eq_str("nul") {
        return codes("\\\\.\\NUL");
    }
    let had_prefix = path.starts_with(&prefix);
    if !had_prefix {
        // 상대 경로는 현재 폴더에 잇는다.
        if let Ok(absolute) = std::path::absolute(OsString::from_wide(&text(&path).to_wide())) {
            path = PyStr::from_wide(&absolute.as_os_str().encode_wide().collect::<Vec<u16>>()).to_vec();
        }
    }
    let (mut resolved, first_error) = match final_path(&path) {
        Ok(real) => (real, 0),
        Err(code) => {
            // 있는 데까지만 풀고 나머지는 이어 붙인다.
            let mut head = path.clone();
            let mut tail: Vec<u32> = Vec::new();
            let mut found = None;
            while !head.is_empty() {
                if let Ok(real) = final_path(&head) {
                    found = Some(if tail.is_empty() { real } else { join(&real, &tail) });
                    break;
                }
                let (parent, name) = split(&head);
                if !parent.is_empty() && name.is_empty() {
                    found = Some([parent, tail.clone()].concat());
                    break;
                }
                tail = if tail.is_empty() { name } else { join(&name, &tail) };
                head = parent;
            }
            (found.unwrap_or(tail), code)
        }
    };
    if !had_prefix && resolved.starts_with(&prefix) {
        let short = if resolved.starts_with(&unc_prefix) {
            [&codes("\\\\"), &resolved[unc_prefix.len()..]].concat()
        } else {
            resolved[prefix.len()..].to_vec()
        };
        // 접두사를 뗀 경로가 같은 파일을 가리킬 때만 뗀 것을 쓴다.
        let same = match final_path(&short) {
            Ok(again) => again == resolved,
            Err(code) => code == first_error,
        };
        if same {
            resolved = short;
        }
    }
    resolved
}

/// `Path(text).resolve()`. 있는 파일이면 운영체제가 알려 주는 최종 경로다.
pub fn resolve(source: &PyStr) -> PyPath {
    PyPath::new(&text(&realpath(&PyPath::new(source).as_str().to_vec())))
}

/// 같은 파일을 가리키는 경로끼리 같아지는 글자. `path.resolve()`로 하는 중복 판정에 쓴다.
pub fn identity(path: &PyPath) -> PyStr {
    resolve(path.as_str()).normcase()
}

// glob ----------------------------------------------------------------------------------------

/// `fnmatch` 패턴의 한 조각.
enum Token {
    Star,
    AnyChar,
    Never,
    Literal(u32),
    NotLiteral(u32),
    Class(Class),
}

struct Class {
    negated: bool,
    /// 대소문자 대응이 있는 문자가 들어 있는가. 없으면 글자를 그대로 견준다.
    cased: bool,
    /// 기본 다국어 평면의 문자(대소문자를 무시할 때는 소문자로 옮긴 것).
    members: HashSet<u32>,
    /// 기본 다국어 평면 밖의 문자(낱자는 `None`)와 구간. Python의 `re`는 이들을 따로 견준다.
    outside: Vec<(u32, Option<u32>)>,
}

impl Class {
    fn build(negated: bool, literals: &[u32], ranges: &[(u32, u32)]) -> Class {
        let mut class = Class { negated, cased: false, members: HashSet::new(), outside: Vec::new() };
        let add = |class: &mut Class, code: u32| {
            let lowered = pystr::simple_lower(code);
            class.members.insert(lowered);
            class.members.extend(pystr::extra_cases(lowered));
        };
        for code in literals {
            if *code > 0xFFFF {
                class.outside.push((*code, None));
                class.cased = true;
            } else {
                add(&mut class, *code);
                class.cased |= pystr::has_simple_case(*code);
            }
        }
        for (low, high) in ranges {
            for code in *low..=(*high).min(0xFFFF) {
                add(&mut class, code);
                class.cased |= pystr::has_simple_case(code);
            }
            if *high > 0xFFFF {
                class.outside.push((*low, Some(*high)));
                class.cased = true;
            }
        }
        class
    }

    fn contains(&self, code: u32) -> bool {
        let found = if self.cased {
            let lowered = pystr::simple_lower(code);
            // Python은 대문자 대응이 여러 글자일 때 첫 글자를 쓴다.
            let upper = pystr::upper_first(lowered);
            self.members.contains(&lowered)
                || self.outside.iter().any(|(low, high)| match high {
                    None => lowered == *low,
                    Some(high) => (*low..=*high).contains(&lowered) || (*low..=*high).contains(&upper),
                })
        } else {
            self.members.contains(&code)
        };
        found != self.negated
    }
}

/// `re.compile(fnmatch.translate(pattern), re.IGNORECASE).match`.
pub struct Pattern {
    tokens: Vec<Token>,
}

impl Pattern {
    pub fn new(pattern: &PyStr) -> Pattern {
        let pat = pattern.to_vec();
        let total = pat.len();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < total {
            let code = pat[i];
            i += 1;
            if code == '*' as u32 {
                if !matches!(tokens.last(), Some(Token::Star)) {
                    tokens.push(Token::Star);
                }
            } else if code == '?' as u32 {
                tokens.push(Token::AnyChar);
            } else if code == '[' as u32 {
                let mut j = i;
                if j < total && pat[j] == '!' as u32 {
                    j += 1;
                }
                if j < total && pat[j] == ']' as u32 {
                    j += 1;
                }
                while j < total && pat[j] != ']' as u32 {
                    j += 1;
                }
                if j >= total {
                    tokens.push(Token::Literal('[' as u32));
                } else {
                    tokens.push(Pattern::class(&pat, i, j));
                    i = j + 1;
                }
            } else {
                tokens.push(Token::Literal(code));
            }
        }
        Pattern { tokens }
    }

    /// `[`와 `]` 사이(`pat[start..end]`)를 문자 묶음으로 만든다. `fnmatch.translate`와 같은 규칙이다.
    fn class(pat: &[u32], start: usize, end: usize) -> Token {
        let dash = '-' as u32;
        let bang = '!' as u32;
        let stuff = &pat[start..end];
        // 묶음들 사이의 `-`만 구간을 만든다. 묶음 안의 `-`는 그냥 문자다.
        let mut chunks: Vec<Vec<u32>> = Vec::new();
        if !stuff.contains(&dash) {
            chunks.push(stuff.to_vec());
        } else {
            let mut i = start;
            let mut k = if pat[start] == bang { start + 2 } else { start + 1 };
            while let Some(found) = (k.min(end)..end).find(|index| pat[*index] == dash) {
                chunks.push(pat[i..found].to_vec());
                i = found + 1;
                k = found + 3;
            }
            if i < end {
                chunks.push(pat[i..end].to_vec());
            } else if let Some(last) = chunks.last_mut() {
                last.push(dash);
            }
            // 거꾸로 된 구간은 없앤다.
            for index in (1..chunks.len()).rev() {
                if chunks[index - 1].last() > chunks[index].first() {
                    let tail = chunks.remove(index);
                    let previous = &mut chunks[index - 1];
                    previous.pop();
                    previous.extend_from_slice(&tail[1..]);
                }
            }
        }
        let joined_is = |expected: &[u32]| chunks.len() == 1 && chunks[0] == expected;
        if chunks.iter().all(|chunk| chunk.is_empty()) {
            return Token::Never;
        }
        if joined_is(&[bang]) {
            return Token::AnyChar;
        }
        let negated = chunks[0].first() == Some(&bang);
        if negated {
            chunks[0].remove(0);
        }
        let mut literals = Vec::new();
        let mut ranges = Vec::new();
        let count = chunks.len();
        for (index, chunk) in chunks.iter().enumerate() {
            let from = usize::from(index > 0);
            let to = if index + 1 < count { chunk.len().saturating_sub(1) } else { chunk.len() };
            if from < to {
                literals.extend_from_slice(&chunk[from..to]);
            }
            if index + 1 < count {
                if let (Some(low), Some(high)) = (chunk.last(), chunks[index + 1].first()) {
                    ranges.push((*low, *high));
                }
            }
        }
        // Python의 `re`는 문자 하나뿐인 묶음을 그 문자 하나로 바꿔 읽는다.
        if ranges.is_empty() && literals.iter().all(|code| *code == literals[0]) {
            if let Some(only) = literals.first() {
                return if negated { Token::NotLiteral(*only) } else { Token::Literal(*only) };
            }
        }
        Token::Class(Class::build(negated, &literals, &ranges))
    }

    fn literal_matches(expected: u32, code: u32) -> bool {
        if !pystr::has_simple_case(expected) {
            return code == expected;
        }
        let wanted = pystr::simple_lower(expected);
        let lowered = pystr::simple_lower(code);
        lowered == wanted || pystr::extra_cases(wanted).contains(&lowered)
    }

    fn token_matches(token: &Token, code: u32) -> bool {
        match token {
            Token::AnyChar => true,
            Token::Never | Token::Star => false,
            Token::Literal(expected) => Pattern::literal_matches(*expected, code),
            Token::NotLiteral(expected) => !Pattern::literal_matches(*expected, code),
            Token::Class(class) => class.contains(code),
        }
    }

    pub fn matches(&self, name: &PyStr) -> bool {
        let name = name.to_vec();
        let tokens = &self.tokens;
        let (mut at, mut token) = (0usize, 0usize);
        let mut retry: Option<(usize, usize)> = None;
        while at < name.len() {
            match tokens.get(token) {
                Some(Token::Star) => {
                    retry = Some((token, at));
                    token += 1;
                }
                Some(other) if Pattern::token_matches(other, name[at]) => {
                    at += 1;
                    token += 1;
                }
                _ => match retry {
                    Some((star, position)) => {
                        retry = Some((star, position + 1));
                        token = star + 1;
                        at = position + 1;
                    }
                    None => return false,
                },
            }
        }
        tokens[token..].iter().all(|rest| matches!(rest, Token::Star))
    }
}

enum Selector {
    /// 빈 조각. 지금 경로를 그대로 내놓는다.
    Terminating,
    /// `..`
    Parent,
    Wildcard(Pattern),
    /// `**`
    Recursive,
}

fn selectors(parts: &[PyStr]) -> Result<Vec<Selector>, PyError> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < parts.len() {
        let part = &parts[index];
        if part.is_empty() {
            out.push(Selector::Terminating);
            break;
        }
        if part.eq_str("**") {
            while index < parts.len() && parts[index].eq_str("**") {
                index += 1;
            }
            out.push(Selector::Recursive);
            continue;
        }
        if part.eq_str("..") {
            out.push(Selector::Parent);
        } else if part.as_bytes().windows(2).any(|pair| pair == b"**") {
            return Err(PyError::value("Invalid pattern: '**' can only be an entire path component"));
        } else {
            out.push(Selector::Wildcard(Pattern::new(part)));
        }
        index += 1;
    }
    Ok(out)
}

fn entry_is_dir(parent: &PyPath, entry: &winapi::Entry) -> bool {
    match entry.kind {
        EntryKind::Directory => true,
        EntryKind::File => false,
        EntryKind::Symlink => std::fs::metadata(parent.child(&entry.name).to_os_string()).is_ok_and(|target| target.is_dir()),
    }
}

/// `Path.walk()`가 내놓는 순서대로, 시작 폴더와 그 아래의 모든 폴더.
/// 심볼릭 링크는 따라가지 않고 정션은 따라간다.
fn directories(start: &PyPath) -> Vec<PyPath> {
    let mut out = vec![start.clone()];
    let mut pending = vec![start.clone()];
    while let Some(path) = pending.pop() {
        let Some(entries) = winapi::list_directory(path.as_str()) else { continue };
        let children: Vec<PyPath> = entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Directory)
            .map(|entry| path.child(&entry.name))
            .collect();
        out.extend(children.iter().cloned());
        pending.extend(children.into_iter().rev());
    }
    out
}

fn select(chain: &[Selector], parent: &PyPath, out: &mut Vec<PyPath>) {
    match chain.first() {
        None | Some(Selector::Terminating) => out.push(parent.clone()),
        Some(Selector::Parent) => select(&chain[1..], &parent.child(&PyStr::from("..")), out),
        Some(Selector::Wildcard(pattern)) => {
            let directories_only = chain.len() > 1;
            let Some(entries) = winapi::list_directory(parent.as_str()) else { return };
            for entry in &entries {
                if directories_only && !entry_is_dir(parent, entry) {
                    continue;
                }
                if pattern.matches(&entry.name) {
                    select(&chain[1..], &parent.child(&entry.name), out);
                }
            }
        }
        Some(Selector::Recursive) => {
            for start in directories(parent) {
                select(&chain[1..], &start, out);
            }
        }
    }
}

fn pattern_parts(pattern: &PyStr) -> Result<Vec<PyStr>, PyError> {
    let codes = pattern.to_vec();
    let (drive, root, mut parts) = parse(&codes);
    if !drive.is_empty() || !root.is_empty() {
        return Err(PyError::other("Non-relative patterns are unsupported"));
    }
    if codes.last().is_some_and(|code| is_sep(*code)) {
        parts.push(PyStr::new());
    }
    Ok(parts)
}

fn run(root: &PyPath, parts: &[PyStr]) -> Result<Vec<PyPath>, PyError> {
    let chain = selectors(parts)?;
    let mut out = Vec::new();
    if is_dir(root)? {
        select(&chain, root, &mut out);
    }
    Ok(out)
}

/// `list(root.glob(pattern))`.
pub fn glob(root: &PyPath, pattern: &PyStr) -> Result<Vec<PyPath>, PyError> {
    if pattern.is_empty() {
        let mut message = PyStr::from("Unacceptable pattern: ");
        message.push_py(&pystr::repr(pattern));
        return Err(PyError::value(message));
    }
    run(root, &pattern_parts(pattern)?)
}

/// `list(root.rglob(pattern))`.
pub fn rglob(root: &PyPath, pattern: &PyStr) -> Result<Vec<PyPath>, PyError> {
    let mut parts = vec![PyStr::from("**")];
    parts.extend(pattern_parts(pattern)?);
    run(root, &parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pycompat::vectors::{field, rows as vectors, show};

    fn path(source: &str) -> String {
        PyPath::new(&PyStr::from(source)).as_str().to_string_lossy()
    }

    fn matches(pattern: &str, name: &str) -> bool {
        Pattern::new(&PyStr::from(pattern)).matches(&PyStr::from(name))
    }

    #[test]
    fn formats_paths_like_pathlib() {
        assert_eq!(path("C:/Users//me/./x/"), "C:\\Users\\me\\x");
        assert_eq!(path(""), ".");
        assert_eq!(path("."), ".");
        assert_eq!(path("a/../b"), "a\\..\\b");
        assert_eq!(path("C:"), "C:");
        assert_eq!(path("C:x/y"), "C:x\\y");
        assert_eq!(path("/x"), "\\x");
        assert_eq!(path("//server/share/x/"), "\\\\server\\share\\x");
        assert_eq!(path("//server/share"), "\\\\server\\share\\");
        assert_eq!(path("//?/C:/x"), "\\\\?\\C:\\x");
        assert_eq!(path("./c:x"), ".\\c:x");
        assert_eq!(path("\\\\.\\NUL"), "\\\\.\\NUL");
    }

    #[test]
    fn joins_and_names_like_pathlib() {
        let home = PyPath::new(&PyStr::from("C:/Users/me/"));
        let root = home.joined(&["AppData", "LocalLow"]);
        assert_eq!(root.as_str().to_string_lossy(), "C:\\Users\\me\\AppData\\LocalLow");
        assert_eq!(root.child(&PyStr::from("Co")).as_str().to_string_lossy(), "C:\\Users\\me\\AppData\\LocalLow\\Co");
        assert_eq!(PyPath::new(&PyStr::new()).joined(&["AppData", "LocalLow"]).as_str().to_string_lossy(), "AppData\\LocalLow");
        assert_eq!(PyPath::new(&PyStr::from("C:\\")).child(&PyStr::from("x")).as_str().to_string_lossy(), "C:\\x");
        assert_eq!(PyPath::new(&PyStr::from("C:")).joined(&["a"]).as_str().to_string_lossy(), "C:a");
        assert_eq!(PyPath::new(&PyStr::from("dir/s.json")).name().to_string_lossy(), "s.json");
        assert_eq!(PyPath::new(&PyStr::from("..")).name().to_string_lossy(), "..");
        assert_eq!(PyPath::new(&PyStr::from("C:\\")).name().to_string_lossy(), "");
        let parts = |name: &str| {
            let (stem, suffix) = stem_of_name(&PyStr::from(name));
            (stem.to_string_lossy(), suffix.to_string_lossy())
        };
        assert_eq!(parts("a.b.json"), ("a.b".to_string(), ".json".to_string()));
        assert_eq!(parts(".hidden"), (".hidden".to_string(), String::new()));
        assert_eq!(parts("name."), ("name.".to_string(), String::new()));
        assert_eq!(parts("x:y.json"), ("x:y".to_string(), ".json".to_string()));
        assert!(PyPath::new(&PyStr::from("C:/A/b")) == PyPath::new(&PyStr::from("c:\\a\\B")));
    }

    /// `tools/make_test_vectors.py`가 Python 3.12에서 뽑은 정답 표.
    #[test]
    fn matches_names_like_fnmatch() {
        assert!(matches("session.json", "SESSION.JSON"));
        assert!(!matches("s-*.json", "s.json"));
        let mut wrong = Vec::new();
        for row in vectors("fnmatch") {
            let (pattern, name) = (field(row[0]).unwrap(), field(row[1]).unwrap());
            if Pattern::new(&pattern).matches(&name) != (row[2] == "1") {
                wrong.push(format!("{} against {} should be {}", show(&pattern), show(&name), row[2]));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }

    #[test]
    fn parses_paths_like_pathlib() {
        let mut wrong = Vec::new();
        for row in vectors("path") {
            let source = field(row[0]).unwrap();
            let path = PyPath::new(&source);
            let name = path.name();
            let (stem, suffix) = stem_of_name(&name);
            let got = [path.as_str().clone(), name, stem, suffix];
            let expected: Vec<PyStr> = row[1..5].iter().map(|value| field(value).unwrap()).collect();
            if got.as_slice() != expected.as_slice() {
                wrong.push(format!("{}: {:?} should be {:?}", show(&source), got.map(|v| show(&v)), expected.iter().map(show).collect::<Vec<_>>()));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }

    #[test]
    fn normalizes_like_ntpath() {
        let mut wrong = Vec::new();
        for row in vectors("normpath") {
            let source = field(row[0]).unwrap();
            let got = text(&normpath(&source.to_vec()));
            if got != field(row[1]).unwrap() {
                wrong.push(format!("{} gave {} but should be {}", show(&source), show(&got), show(&field(row[1]).unwrap())));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }

    #[test]
    fn finds_home_like_pathlib() {
        let mut wrong = Vec::new();
        for row in vectors("home") {
            let values: Vec<Option<PyStr>> = row[..3].iter().map(|value| field(value)).collect();
            let environment = |name: &str| match name {
                "USERPROFILE" => values[0].clone(),
                "HOMEDRIVE" => values[1].clone(),
                "HOMEPATH" => values[2].clone(),
                _ => None,
            };
            let got = match home(&environment) {
                Ok(path) => path.joined(&["AppData", "LocalLow"]).as_str().clone(),
                Err(_) => PyStr::from("!"),
            };
            if got != field(row[3]).unwrap() {
                wrong.push(format!("{:?} gave {} but should be {}", row, show(&got), show(&field(row[3]).unwrap())));
            }
        }
        assert!(wrong.is_empty(), "{} wrong, first: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
    }
}
