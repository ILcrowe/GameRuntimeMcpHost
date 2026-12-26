//! Python `json` 모듈과 같은 값을 읽고 쓴다.
//!
//! 값의 표기(정수 자릿수, 실수 표기, 키 순서, NaN·Infinity)와 오류 문장·위치를
//! Python 3.12의 `json.loads`·`json.dumps`와 같게 맞춘다.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::pycompat::errors::PyError;
use crate::pycompat::pystr::{self, PyStr};

/// 이보다 깊게 겹친 배열·객체는 읽지 않는다. Python은 재귀 한도로 같은 종류의 오류를 낸다.
pub const MAX_DEPTH: usize = 1000;

/// Python이 정수 글자를 읽을 때 두는 자릿수 한도(`sys.int_info.default_max_str_digits`).
const MAX_INT_DIGITS: usize = 4300;

/// 임의 자릿수 정수. 자릿수 글자를 그대로 둔다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyInt {
    negative: bool,
    digits: String,
}

impl PyInt {
    pub fn from_u64(value: u64) -> Self {
        PyInt { negative: false, digits: value.to_string() }
    }

    /// 앞의 0이 없는 십진 글자에서 만든다. `-0`은 0이 된다.
    pub fn from_decimal(negative: bool, digits: &str) -> Self {
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            PyInt { negative: false, digits: "0".to_string() }
        } else {
            PyInt { negative, digits: trimmed.to_string() }
        }
    }

    pub fn is_zero(&self) -> bool {
        self.digits == "0"
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// 음수가 아니고 u64에 들어가면 그 값.
    pub fn to_u64(&self) -> Option<u64> {
        if self.negative {
            None
        } else {
            self.digits.parse().ok()
        }
    }

    pub fn text(&self) -> String {
        if self.negative {
            format!("-{}", self.digits)
        } else {
            self.digits.clone()
        }
    }

    pub fn compare(&self, other: &PyInt) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (negative, _) => {
                let magnitude = self
                    .digits
                    .len()
                    .cmp(&other.digits.len())
                    .then_with(|| self.digits.cmp(&other.digits));
                if negative {
                    magnitude.reverse()
                } else {
                    magnitude
                }
            }
        }
    }

    /// 실수와 정확히 비교한다. NaN이면 None.
    fn compare_float(&self, other: f64) -> Option<Ordering> {
        if other.is_nan() {
            return None;
        }
        if other.is_infinite() {
            return Some(if other > 0.0 { Ordering::Less } else { Ordering::Greater });
        }
        if self.digits.len() <= 15 {
            let own: f64 = self.text().parse().unwrap_or(0.0);
            return own.partial_cmp(&other);
        }
        let whole = other.trunc();
        let order = self.compare(&float_to_int(whole));
        if order != Ordering::Equal {
            return Some(order);
        }
        // 정수 부분이 같으면 실수의 소수 부분이 순서를 정한다.
        Some(0.0f64.partial_cmp(&(other - whole)).unwrap_or(Ordering::Equal))
    }
}

/// 정수 값인 실수를 정확한 십진 정수로 바꾼다.
pub fn float_to_int(value: f64) -> PyInt {
    let bits = value.to_bits();
    let negative = (bits >> 63) != 0;
    let exponent = ((bits >> 52) & 0x7FF) as i64;
    let fraction = bits & 0x000F_FFFF_FFFF_FFFF;
    if exponent == 0 {
        return PyInt::from_u64(0);
    }
    let mantissa = fraction | (1u64 << 52);
    let shift = exponent - 1075;
    if shift <= 0 {
        let whole = if shift <= -64 { 0 } else { mantissa >> (-shift) };
        return PyInt::from_decimal(negative, &whole.to_string());
    }
    // 10^9 진법으로 2를 거듭 곱한다.
    let mut limbs: Vec<u32> = Vec::new();
    let mut rest = mantissa;
    while rest > 0 {
        limbs.push((rest % 1_000_000_000) as u32);
        rest /= 1_000_000_000;
    }
    for _ in 0..shift {
        let mut carry = 0u64;
        for limb in limbs.iter_mut() {
            let doubled = *limb as u64 * 2 + carry;
            *limb = (doubled % 1_000_000_000) as u32;
            carry = doubled / 1_000_000_000;
        }
        if carry > 0 {
            limbs.push(carry as u32);
        }
    }
    let mut digits = String::new();
    for (index, limb) in limbs.iter().rev().enumerate() {
        if index == 0 {
            digits.push_str(&limb.to_string());
        } else {
            digits.push_str(&format!("{limb:09}"));
        }
    }
    PyInt::from_decimal(negative, &digits)
}

/// `int(글자)`가 실패한 이유.
#[derive(Debug, PartialEq, Eq)]
pub enum IntError {
    /// `invalid literal for int() with base N`.
    Invalid,
    /// 십진 자릿수가 한도를 넘었다. 값은 자릿수.
    TooManyDigits(usize),
}

impl IntError {
    /// 자릿수 한도 오류의 문장.
    pub fn digit_limit_message(count: usize) -> String {
        format!(
            "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {count} digits; use sys.set_int_max_str_digits() to increase the limit"
        )
    }
}

/// 부호와 자릿값들. `int()`가 글자를 읽는 규칙(앞뒤 공백, 부호, 숫자 사이의 밑줄 하나)을 따른다.
fn scan_int(bytes: &[u8], base: u32) -> Result<(bool, Vec<u8>), IntError> {
    let space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r');
    let digit = |byte: u8| (byte as char).to_digit(base).map(|value| value as u8);
    let mut at = 0;
    while at < bytes.len() && space(bytes[at]) {
        at += 1;
    }
    let mut negative = false;
    match bytes.get(at) {
        Some(b'+') => at += 1,
        Some(b'-') => {
            negative = true;
            at += 1;
        }
        _ => {}
    }
    if base == 16 && bytes.get(at) == Some(&b'0') && matches!(bytes.get(at + 1), Some(b'x' | b'X')) {
        at += 2;
        if bytes.get(at) == Some(&b'_') {
            at += 1;
        }
    }
    if bytes.get(at) == Some(&b'_') {
        return Err(IntError::Invalid);
    }
    let mut digits = Vec::new();
    let mut previous = 0u8;
    while let Some(byte) = bytes.get(at).copied() {
        if byte == b'_' {
            if previous == b'_' {
                return Err(IntError::Invalid);
            }
        } else if let Some(value) = digit(byte) {
            digits.push(value);
        } else {
            break;
        }
        previous = byte;
        at += 1;
    }
    if previous == b'_' || digits.is_empty() {
        return Err(IntError::Invalid);
    }
    while at < bytes.len() && space(bytes[at]) {
        at += 1;
    }
    if at != bytes.len() {
        return Err(IntError::Invalid);
    }
    Ok((negative, digits))
}

/// `int(text)`. 글자는 Python `str`이다. ASCII 밖의 공백과 십진 숫자도 받는다.
pub fn int_from_str(text: &PyStr) -> Result<PyInt, IntError> {
    let mut ascii = Vec::with_capacity(text.as_bytes().len());
    for code in text.chars() {
        if code < 127 {
            ascii.push(code as u8);
        } else if pystr::is_space(code) {
            ascii.push(b' ');
        } else if let Some(value) = pystr::decimal_digit(code) {
            ascii.push(b'0' + value as u8);
        } else {
            return Err(IntError::Invalid);
        }
    }
    let (negative, digits) = scan_int(&ascii, 10)?;
    if digits.len() > MAX_INT_DIGITS {
        return Err(IntError::TooManyDigits(digits.len()));
    }
    let text: String = digits.iter().map(|value| (b'0' + value) as char).collect();
    Ok(PyInt::from_decimal(negative, &text))
}

/// `int(bytes, 16)`. 부호와 크기를 돌려주고, 크기가 u64를 넘으면 None이다.
pub fn int_from_hex_bytes(bytes: &[u8]) -> Result<(bool, Option<u64>), IntError> {
    let (negative, digits) = scan_int(bytes, 16)?;
    let mut value = Some(0u64);
    for digit in digits {
        value = value.and_then(|current| current.checked_mul(16)).and_then(|current| current.checked_add(digit as u64));
    }
    Ok((negative && value != Some(0), value))
}

#[derive(Clone, Debug)]
pub enum Val {
    Null,
    Bool(bool),
    Int(PyInt),
    Float(f64),
    Str(PyStr),
    List(Vec<Val>),
    Dict(Dict),
}

/// 넣은 순서를 지키는 객체. 같은 키가 다시 오면 자리는 처음 것, 값은 마지막 것이다(Python `dict`).
#[derive(Clone, Debug, Default)]
pub struct Dict {
    entries: Vec<(PyStr, Val)>,
    index: HashMap<PyStr, usize>,
}

impl Dict {
    pub fn new() -> Self {
        Dict::default()
    }

    pub fn insert(&mut self, key: PyStr, value: Val) {
        match self.index.get(&key) {
            Some(position) => self.entries[*position].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    pub fn set(&mut self, key: &str, value: Val) {
        self.insert(PyStr::from(key), value);
    }

    pub fn get(&self, key: &str) -> Option<&Val> {
        self.get_py(&PyStr::from(key))
    }

    pub fn get_py(&self, key: &PyStr) -> Option<&Val> {
        self.index.get(key).map(|position| &self.entries[*position].1)
    }

    pub fn contains(&self, key: &PyStr) -> bool {
        self.index.contains_key(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &(PyStr, Val)> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Val {
    pub fn str(text: &str) -> Val {
        Val::Str(PyStr::from(text))
    }

    pub fn int(value: u64) -> Val {
        Val::Int(PyInt::from_u64(value))
    }

    pub fn negative_int(magnitude: u64) -> Val {
        Val::Int(PyInt::from_decimal(true, &magnitude.to_string()))
    }

    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Val::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Val::Null)
    }

    /// `type(value).__name__`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Val::Null => "NoneType",
            Val::Bool(_) => "bool",
            Val::Int(_) => "int",
            Val::Float(_) => "float",
            Val::Str(_) => "str",
            Val::List(_) => "list",
            Val::Dict(_) => "dict",
        }
    }

    /// `bool(value)`.
    pub fn truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(value) => *value,
            Val::Int(value) => !value.is_zero(),
            Val::Float(value) => *value != 0.0,
            Val::Str(value) => !value.is_empty(),
            Val::List(value) => !value.is_empty(),
            Val::Dict(value) => !value.is_empty(),
        }
    }

    /// `str(value)`.
    pub fn py_str(&self) -> PyStr {
        match self {
            Val::Str(text) => text.clone(),
            other => other.py_repr(),
        }
    }

    /// `repr(value)`.
    pub fn py_repr(&self) -> PyStr {
        let mut out = PyStr::new();
        self.write_repr(&mut out);
        out
    }

    fn write_repr(&self, out: &mut PyStr) {
        match self {
            Val::Null => out.push_str("None"),
            Val::Bool(true) => out.push_str("True"),
            Val::Bool(false) => out.push_str("False"),
            Val::Int(value) => out.push_str(&value.text()),
            Val::Float(value) => out.push_str(&float_repr(*value)),
            Val::Str(text) => out.push_py(&pystr::repr(text)),
            Val::List(items) => {
                out.push_str("[");
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    item.write_repr(out);
                }
                out.push_str("]");
            }
            Val::Dict(dict) => {
                out.push_str("{");
                for (index, (key, value)) in dict.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    out.push_py(&pystr::repr(key));
                    out.push_str(": ");
                    value.write_repr(out);
                }
                out.push_str("}");
            }
        }
    }
}

enum Number<'a> {
    Int(std::borrow::Cow<'a, PyInt>),
    Float(f64),
}

fn as_number(value: &Val) -> Option<Number<'_>> {
    match value {
        Val::Bool(flag) => Some(Number::Int(std::borrow::Cow::Owned(PyInt::from_u64(*flag as u64)))),
        Val::Int(int) => Some(Number::Int(std::borrow::Cow::Borrowed(int))),
        Val::Float(float) => Some(Number::Float(*float)),
        _ => None,
    }
}

/// 두 값이 모두 수(bool·int·float)일 때 Python처럼 정확히 비교한다. 수가 아니거나 NaN이 끼면 None.
pub fn compare_numbers(left: &Val, right: &Val) -> Option<Ordering> {
    match (as_number(left)?, as_number(right)?) {
        (Number::Int(a), Number::Int(b)) => Some(a.compare(&b)),
        (Number::Int(a), Number::Float(b)) => a.compare_float(b),
        (Number::Float(a), Number::Int(b)) => b.compare_float(a).map(Ordering::reverse),
        (Number::Float(a), Number::Float(b)) => a.partial_cmp(&b),
    }
}

/// `left in [right]`에 쓰이는 같음. Python은 같은 객체이면 같다고 보는데,
/// `json`이 읽은 NaN은 언제나 같은 객체이므로 NaN끼리도 같다.
pub fn equal(left: &Val, right: &Val) -> bool {
    match (left, right) {
        (Val::Null, Val::Null) => true,
        (Val::Str(a), Val::Str(b)) => a == b,
        (Val::List(a), Val::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equal(x, y)),
        (Val::Dict(a), Val::Dict(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, value)| b.get_py(key).is_some_and(|other| equal(value, other)))
        }
        (Val::Float(a), Val::Float(b)) if a.is_nan() && b.is_nan() => true,
        _ => compare_numbers(left, right) == Some(Ordering::Equal),
    }
}

/// `repr(float)`.
pub fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    // `{:e}`는 되읽으면 같은 값이 되는 가장 짧은 자릿수를 준다. Python도 같은 자릿수를 쓴다.
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|character| character.is_ascii_digit()).collect();
    let point = exponent + 1;
    let count = digits.len() as i32;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if point <= -4 || point > 16 {
        out.push_str(&digits[..1]);
        if count > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let shown = point - 1;
        out.push('e');
        out.push(if shown < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", shown.abs()));
    } else if point <= 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-point) as usize));
        out.push_str(&digits);
    } else if point >= count {
        out.push_str(&digits);
        out.push_str(&"0".repeat((point - count) as usize));
        out.push_str(".0");
    } else {
        out.push_str(&digits[..point as usize]);
        out.push('.');
        out.push_str(&digits[point as usize..]);
    }
    out
}

// 쓰기 ----------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Style {
    /// ASCII 밖 문자를 `\uXXXX`로 적는다(`ensure_ascii=True`).
    pub ensure_ascii: bool,
    /// 구분자를 `,`와 `:`로 쓴다. 아니면 Python 기본값 `, `와 `: `.
    pub compact: bool,
    /// 짝 없는 서러게이트를 `\udXXX`로 적는다. stdout으로 나가는 마지막 글에만 쓴다.
    /// UTF-8로 쓸 수 없는 글자라서, Python Host도 같은 표기로 바꿔 내보낸다.
    pub escape_lone_surrogates: bool,
}

/// 게임 Runtime으로 보내는 본문. `json.dumps(value, separators=(",", ":"))`.
pub const BODY: Style = Style { ensure_ascii: true, compact: true, escape_lone_surrogates: false };
/// Tool 결과에 넣는 글. `json.dumps(value, ensure_ascii=False)`.
pub const TEXT: Style = Style { ensure_ascii: false, compact: false, escape_lone_surrogates: false };
/// stdout으로 내보내는 한 줄. `json.dumps(value, ensure_ascii=False, separators=(",", ":"))`.
pub const LINE: Style = Style { ensure_ascii: false, compact: true, escape_lone_surrogates: true };

pub fn dumps(value: &Val, style: Style) -> PyStr {
    let mut out = PyStr::new();
    write_value(value, style, &mut out);
    out
}

fn write_value(value: &Val, style: Style, out: &mut PyStr) {
    match value {
        Val::Null => out.push_str("null"),
        Val::Bool(true) => out.push_str("true"),
        Val::Bool(false) => out.push_str("false"),
        Val::Int(int) => out.push_str(&int.text()),
        Val::Float(float) => {
            if float.is_nan() {
                out.push_str("NaN");
            } else if float.is_infinite() {
                out.push_str(if *float > 0.0 { "Infinity" } else { "-Infinity" });
            } else {
                out.push_str(&float_repr(*float));
            }
        }
        Val::Str(text) => write_string(text, style, out),
        Val::List(items) => {
            out.push_str("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(if style.compact { "," } else { ", " });
                }
                write_value(item, style, out);
            }
            out.push_str("]");
        }
        Val::Dict(dict) => {
            out.push_str("{");
            for (index, (key, item)) in dict.iter().enumerate() {
                if index > 0 {
                    out.push_str(if style.compact { "," } else { ", " });
                }
                write_string(key, style, out);
                out.push_str(if style.compact { ":" } else { ": " });
                write_value(item, style, out);
            }
            out.push_str("}");
        }
    }
}

fn write_string(text: &PyStr, style: Style, out: &mut PyStr) {
    out.push_str("\"");
    for code in text.chars() {
        match code {
            0x22 => out.push_str("\\\""),
            0x5C => out.push_str("\\\\"),
            0x0A => out.push_str("\\n"),
            0x0D => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x08 => out.push_str("\\b"),
            0x0C => out.push_str("\\f"),
            code if code < 0x20 => out.push_str(&format!("\\u{code:04x}")),
            code if code < 0x7F => out.push(code),
            code if style.ensure_ascii => {
                if code >= 0x10000 {
                    let offset = code - 0x10000;
                    out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xD800 + (offset >> 10), 0xDC00 + (offset & 0x3FF)));
                } else {
                    out.push_str(&format!("\\u{code:04x}"));
                }
            }
            code if style.escape_lone_surrogates && (0xD800..0xE000).contains(&code) => {
                out.push_str(&format!("\\u{code:04x}"));
            }
            code => out.push(code),
        }
    }
    out.push_str("\"");
}

// 읽기 ----------------------------------------------------------------------------------------

/// `json.loads(text)`.
pub fn loads(text: &PyStr) -> Result<Val, PyError> {
    let mut parser = Parser { bytes: text.as_bytes(), depth: 0 };
    if parser.bytes.starts_with("\u{feff}".as_bytes()) {
        return Err(parser.error("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let start = parser.skip_whitespace(0);
    let (value, end) = parser.value(start)?;
    let end = parser.skip_whitespace(end);
    if end != parser.bytes.len() {
        return Err(parser.error("Extra data", end));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    depth: usize,
}

impl Parser<'_> {
    /// `JSONDecodeError`의 문장. 위치는 바이트가 아니라 문자 수로 센다.
    fn error(&self, message: &str, at: usize) -> PyError {
        let at = at.min(self.bytes.len());
        let before = &self.bytes[..at];
        let characters = |slice: &[u8]| slice.iter().filter(|byte| (**byte & 0xC0) != 0x80).count();
        let position = characters(before);
        let line = before.iter().filter(|byte| **byte == b'\n').count() + 1;
        let column = match before.iter().rposition(|byte| *byte == b'\n') {
            Some(newline) => characters(&before[newline + 1..]) + 1,
            None => position + 1,
        };
        PyError::value(format!("{message}: line {line} column {column} (char {position})"))
    }

    fn peek(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    fn skip_whitespace(&self, mut at: usize) -> usize {
        while matches!(self.peek(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            at += 1;
        }
        at
    }

    fn matches(&self, at: usize, word: &str) -> bool {
        self.bytes[at..].starts_with(word.as_bytes())
    }

    fn enter(&mut self, what: &str) -> Result<(), PyError> {
        if self.depth >= MAX_DEPTH {
            return Err(PyError::other(format!(
                "maximum recursion depth exceeded while decoding a JSON {what} from a unicode string"
            )));
        }
        self.depth += 1;
        Ok(())
    }

    /// 값 하나를 읽고 (값, 다음 위치)를 돌려준다. 값이 아니면 그 자리에서 "Expecting value".
    fn value(&mut self, at: usize) -> Result<(Val, usize), PyError> {
        match self.peek(at) {
            Some(b'"') => {
                let (text, next) = self.string(at + 1)?;
                Ok((Val::Str(text), next))
            }
            Some(b'{') => {
                self.enter("object")?;
                let result = self.object(at + 1);
                self.depth -= 1;
                result
            }
            Some(b'[') => {
                self.enter("array")?;
                let result = self.array(at + 1);
                self.depth -= 1;
                result
            }
            Some(b'n') if self.matches(at, "null") => Ok((Val::Null, at + 4)),
            Some(b't') if self.matches(at, "true") => Ok((Val::Bool(true), at + 4)),
            Some(b'f') if self.matches(at, "false") => Ok((Val::Bool(false), at + 5)),
            Some(b'N') if self.matches(at, "NaN") => Ok((Val::Float(f64::NAN), at + 3)),
            Some(b'I') if self.matches(at, "Infinity") => Ok((Val::Float(f64::INFINITY), at + 8)),
            Some(b'-') if self.matches(at, "-Infinity") => Ok((Val::Float(f64::NEG_INFINITY), at + 9)),
            _ => self.number(at),
        }
    }

    fn number(&self, start: usize) -> Result<(Val, usize), PyError> {
        let digit = |at: usize| matches!(self.peek(at), Some(b'0'..=b'9'));
        let mut at = start;
        let negative = self.peek(at) == Some(b'-');
        if negative {
            at += 1;
        }
        let digits_start = at;
        match self.peek(at) {
            Some(b'1'..=b'9') => {
                while digit(at) {
                    at += 1;
                }
            }
            Some(b'0') => at += 1,
            _ => return Err(self.error("Expecting value", start)),
        }
        let digits_end = at;
        let mut is_float = false;
        if self.peek(at) == Some(b'.') && digit(at + 1) {
            is_float = true;
            at += 2;
            while digit(at) {
                at += 1;
            }
        }
        if matches!(self.peek(at), Some(b'e' | b'E')) {
            let mut exponent = at + 1;
            if matches!(self.peek(exponent), Some(b'+' | b'-')) {
                exponent += 1;
            }
            if digit(exponent) {
                while digit(exponent) {
                    exponent += 1;
                }
                is_float = true;
                at = exponent;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..at]).unwrap_or("0");
        if is_float {
            return Ok((Val::Float(text.parse().unwrap_or(f64::NAN)), at));
        }
        let count = digits_end - digits_start;
        if count > MAX_INT_DIGITS {
            return Err(PyError::value(IntError::digit_limit_message(count)));
        }
        let digits = std::str::from_utf8(&self.bytes[digits_start..digits_end]).unwrap_or("0");
        Ok((Val::Int(PyInt::from_decimal(negative, digits)), at))
    }

    /// 여는 따옴표 다음 위치부터 문자열을 읽는다.
    fn string(&self, start: usize) -> Result<(PyStr, usize), PyError> {
        let bytes = self.bytes;
        let begin = start - 1;
        let total = bytes.len();
        let mut out = PyStr::new();
        let mut end = start;
        loop {
            let mut next = end;
            while next < total && bytes[next] != b'"' && bytes[next] != b'\\' {
                if bytes[next] <= 0x1F {
                    return Err(self.error("Invalid control character at", next));
                }
                next += 1;
            }
            if next >= total {
                return Err(self.error("Unterminated string starting at", begin));
            }
            out.push_raw(&bytes[end..next]);
            let found = bytes[next];
            next += 1;
            if found == b'"' {
                return Ok((out, next));
            }
            if next == total {
                return Err(self.error("Unterminated string starting at", begin));
            }
            let escape = bytes[next];
            if escape != b'u' {
                end = next + 1;
                let code = match escape {
                    b'"' => 0x22,
                    b'\\' => 0x5C,
                    b'/' => 0x2F,
                    b'b' => 0x08,
                    b'f' => 0x0C,
                    b'n' => 0x0A,
                    b'r' => 0x0D,
                    b't' => 0x09,
                    _ => return Err(self.error("Invalid \\escape", end - 2)),
                };
                out.push(code);
                continue;
            }
            next += 1;
            end = next + 4;
            if end >= total {
                return Err(self.error("Invalid \\uXXXX escape", next - 1));
            }
            let mut code = self.hex4(next).ok_or_else(|| self.error("Invalid \\uXXXX escape", end - 5))?;
            if (0xD800..0xDC00).contains(&code)
                && end + 6 < total
                && bytes[end] == b'\\'
                && bytes[end + 1] == b'u'
            {
                let second = self
                    .hex4(end + 2)
                    .ok_or_else(|| self.error("Invalid \\uXXXX escape", end + 1))?;
                if (0xDC00..0xE000).contains(&second) {
                    code = 0x10000 + ((code - 0xD800) << 10) + (second - 0xDC00);
                    end += 6;
                }
            }
            out.push(code);
        }
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let mut code = 0u32;
        for index in at..at + 4 {
            let digit = (*self.bytes.get(index)? as char).to_digit(16)?;
            code = code << 4 | digit;
        }
        Some(code)
    }

    /// `{` 다음 위치부터 객체를 읽는다.
    fn object(&mut self, start: usize) -> Result<(Val, usize), PyError> {
        let mut dict = Dict::new();
        let mut at = self.skip_whitespace(start);
        if self.peek(at) != Some(b'}') {
            loop {
                if self.peek(at) != Some(b'"') {
                    return Err(self.error("Expecting property name enclosed in double quotes", at));
                }
                let (key, next) = self.string(at + 1)?;
                at = self.skip_whitespace(next);
                if self.peek(at) != Some(b':') {
                    return Err(self.error("Expecting ':' delimiter", at));
                }
                at = self.skip_whitespace(at + 1);
                let (value, next) = self.value(at)?;
                dict.insert(key, value);
                at = self.skip_whitespace(next);
                match self.peek(at) {
                    Some(b'}') => break,
                    Some(b',') => at = self.skip_whitespace(at + 1),
                    _ => return Err(self.error("Expecting ',' delimiter", at)),
                }
            }
        }
        Ok((Val::Dict(dict), at + 1))
    }

    /// `[` 다음 위치부터 배열을 읽는다.
    fn array(&mut self, start: usize) -> Result<(Val, usize), PyError> {
        let mut items = Vec::new();
        let mut at = self.skip_whitespace(start);
        if self.peek(at) != Some(b']') {
            loop {
                let (value, next) = self.value(at)?;
                items.push(value);
                at = self.skip_whitespace(next);
                match self.peek(at) {
                    Some(b']') => break,
                    Some(b',') => at = self.skip_whitespace(at + 1),
                    _ => return Err(self.error("Expecting ',' delimiter", at)),
                }
            }
        }
        Ok((Val::List(items), at + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Val, PyError> {
        loads(&PyStr::from(text))
    }

    fn message(text: &str) -> String {
        parse(text).unwrap_err().message.to_string_lossy()
    }

    fn round_trip(text: &str, style: Style) -> String {
        dumps(&parse(text).unwrap(), style).to_string_lossy()
    }

    #[test]
    fn float_repr_matches_python() {
        let cases = [
            (1.0, "1.0"),
            (100000.0, "100000.0"),
            (1e-7, "1e-07"),
            (0.1, "0.1"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1e22, "1e+22"),
            (123456789.123456789, "123456789.12345679"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (2.5e-5, "2.5e-05"),
            (-0.0, "-0.0"),
            (0.0, "0.0"),
            (1.5e300, "1.5e+300"),
            (9999999999999998.0, "9999999999999998.0"),
            (0.30000000000000004, "0.30000000000000004"),
            (-123.456, "-123.456"),
        ];
        for (value, expected) in cases {
            assert_eq!(float_repr(value), expected);
        }
    }

    #[test]
    fn keeps_number_forms() {
        assert_eq!(
            round_trip("[1E5,-0,123456789012345678901234567890,1.10,-0.0,1e400,NaN,-Infinity]", LINE),
            "[100000.0,0,123456789012345678901234567890,1.1,-0.0,Infinity,NaN,-Infinity]"
        );
    }

    #[test]
    fn duplicate_keys_keep_first_position_and_last_value() {
        assert_eq!(round_trip(r#"{"a":1,"b":2,"a":3}"#, TEXT), r#"{"a": 3, "b": 2}"#);
    }

    #[test]
    fn string_escapes_follow_the_style() {
        let source = r#"["é😀\/\b\u0001\u007f\u2028","\ud83d\ude00","\ud800x"]"#;
        assert_eq!(
            round_trip(source, BODY),
            r#"["\u00e9\ud83d\ude00/\b\u0001\u007f\u2028","\ud83d\ude00","\ud800x"]"#
        );
        assert_eq!(
            round_trip(source, LINE),
            "[\"é😀/\\b\\u0001\u{7f}\u{2028}\",\"😀\",\"\\ud800x\"]"
        );
    }

    #[test]
    fn error_messages_match_python() {
        assert_eq!(message("{\n"), "Expecting property name enclosed in double quotes: line 2 column 1 (char 2)");
        assert_eq!(message("{\"a\":1,}"), "Expecting property name enclosed in double quotes: line 1 column 8 (char 7)");
        assert_eq!(message("[1,]"), "Expecting value: line 1 column 4 (char 3)");
        assert_eq!(message("[1 2]"), "Expecting ',' delimiter: line 1 column 4 (char 3)");
        assert_eq!(message("{\"a\" 1}"), "Expecting ':' delimiter: line 1 column 6 (char 5)");
        assert_eq!(message("\"abc\n"), "Invalid control character at: line 1 column 5 (char 4)");
        assert_eq!(message("\"abc"), "Unterminated string starting at: line 1 column 1 (char 0)");
        assert_eq!(message("\"\\q\""), "Invalid \\escape: line 1 column 2 (char 1)");
        assert_eq!(message("\"\\u12\""), "Invalid \\uXXXX escape: line 1 column 3 (char 2)");
        assert_eq!(message("\"\\ud800\\u12\""), "Invalid \\uXXXX escape: line 1 column 9 (char 8)");
        assert_eq!(message("1 2"), "Extra data: line 1 column 3 (char 2)");
        assert_eq!(message("01"), "Extra data: line 1 column 2 (char 1)");
        assert_eq!(message("-"), "Expecting value: line 1 column 1 (char 0)");
        assert_eq!(message("{\"가나\" 1}"), "Expecting ':' delimiter: line 1 column 7 (char 6)");
        assert_eq!(message("\u{feff}{}"), "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)");
        assert_eq!(message(""), "Expecting value: line 1 column 1 (char 0)");
    }

    #[test]
    fn integer_digit_limit_matches_python() {
        assert!(parse(&"1".repeat(4300)).is_ok());
        assert_eq!(
            message(&"1".repeat(4301)),
            "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"
        );
    }

    #[test]
    fn depth_is_limited() {
        // 실행 파일은 큰 스택을 가진 스레드에서 돈다. 테스트도 같은 조건으로 본다.
        let check = || {
            assert!(parse(&format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH))).is_ok());
            let error = parse(&format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1))).unwrap_err();
            assert!(!error.is_bridge_error());
        };
        std::thread::Builder::new().stack_size(64 << 20).spawn(check).unwrap().join().unwrap();
    }

    #[test]
    fn numbers_compare_exactly() {
        let value = |text: &str| parse(text).unwrap();
        assert!(equal(&value("1"), &value("1.0")));
        assert!(equal(&value("true"), &value("1")));
        assert!(!equal(&value("9007199254740993"), &value("9007199254740992.0")));
        assert!(equal(&value("9007199254740992"), &value("9007199254740992.0")));
        assert!(equal(&value("100000000000000000000"), &value("1e20")));
        assert!(!equal(&value("99999999999999999999"), &value("1e20")));
        assert_eq!(compare_numbers(&value("99999999999999999999"), &value("1e20")), Some(Ordering::Less));
        assert_eq!(compare_numbers(&value("1"), &value("NaN")), None);
        assert!(equal(&value("[NaN]"), &value("[NaN]")));
        assert!(equal(&value(r#"{"k":1,"j":[null]}"#), &value(r#"{"j":[null],"k":true}"#)));
        assert!(!equal(&value("\"1\""), &value("1")));
    }

    #[test]
    fn repr_matches_python() {
        let value = parse(r#"["a",1,null,true,2.50,{"a":"b'c"},1e16,NaN,-Infinity]"#).unwrap();
        assert_eq!(
            value.py_repr().to_string_lossy(),
            "['a', 1, None, True, 2.5, {'a': \"b'c\"}, 1e+16, nan, -inf]"
        );
    }

    #[test]
    fn int_parsing_matches_python() {
        let parse = |text: &str| int_from_str(&PyStr::from(text)).map(|value| value.text());
        assert_eq!(parse(" +0_12\n").as_deref(), Ok("12"));
        assert_eq!(parse("-0").as_deref(), Ok("0"));
        assert_eq!(parse("\u{a0}-7\u{3000}").as_deref(), Ok("-7"));
        assert_eq!(parse("\u{663}\u{ff19}").as_deref(), Ok("39"));
        for bad in ["", " ", "_1", "1_", "1__2", "+", "1 2", "0x10", "1.0", "\u{1c}5", "12\0", "\u{b2}"] {
            assert_eq!(parse(bad), Err(IntError::Invalid), "{bad:?}");
        }
        assert_eq!(parse(&"9".repeat(4301)), Err(IntError::TooManyDigits(4301)));
        assert!(parse(&"9".repeat(4300)).is_ok());
        assert_eq!(int_from_hex_bytes(b" 1A\r\n"), Ok((false, Some(26))));
        assert_eq!(int_from_hex_bytes(b"0x_ff"), Ok((false, Some(255))));
        assert_eq!(int_from_hex_bytes(b"-5"), Ok((true, Some(5))));
        assert_eq!(int_from_hex_bytes(b"-0"), Ok((false, Some(0))));
        assert_eq!(int_from_hex_bytes(b"fffffffffffffffff"), Ok((false, None)));
        assert_eq!(int_from_hex_bytes(b""), Err(IntError::Invalid));
        assert_eq!(int_from_hex_bytes(b"zz"), Err(IntError::Invalid));
        assert_eq!(int_from_hex_bytes(b"\xb2"), Err(IntError::Invalid));
    }
}
