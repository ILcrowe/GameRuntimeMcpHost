//! 테스트가 쓰는 작은 JSON 읽기와 문자열 적기.
//!
//! 실행 파일 안의 코드는 테스트에서 쓸 수 없고 crate는 넣지 않으므로 여기에 둔다. 틀린 JSON을 만나면 panic한다.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> &Json {
        match self {
            Json::Object(fields) => fields.iter().find(|(name, _)| name == key).map_or(&Json::Null, |(_, value)| value),
            _ => &Json::Null,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Json::Text(text) => text,
            _ => "",
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.bytes.get(self.at).is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn eat(&mut self, word: &str) -> bool {
        let matched = self.bytes[self.at..].starts_with(word.as_bytes());
        if matched {
            self.at += word.len();
        }
        matched
    }

    fn hex4(&mut self) -> u32 {
        let digits = std::str::from_utf8(&self.bytes[self.at..self.at + 4]).expect("hex digits");
        self.at += 4;
        u32::from_str_radix(digits, 16).expect("hex digits")
    }

    fn string(&mut self) -> String {
        assert!(self.eat("\""), "string expected at {}", self.at);
        let mut out = Vec::new();
        loop {
            let byte = self.bytes[self.at];
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(out).expect("utf-8 string"),
                b'\\' => {
                    let escape = self.bytes[self.at];
                    self.at += 1;
                    let character = match escape {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'u' => {
                            let mut code = self.hex4();
                            if (0xD800..0xDC00).contains(&code) && self.eat("\\u") {
                                code = 0x10000 + ((code - 0xD800) << 10) + (self.hex4() - 0xDC00);
                            }
                            char::from_u32(code).unwrap_or('\u{fffd}')
                        }
                        other => other as char,
                    };
                    out.extend(character.to_string().as_bytes());
                }
                other => out.push(other),
            }
        }
    }

    fn value(&mut self) -> Json {
        self.space();
        let first = self.bytes[self.at];
        let value = match first {
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                loop {
                    self.space();
                    if self.eat("}") {
                        break;
                    }
                    let name = self.string();
                    self.space();
                    assert!(self.eat(":"));
                    fields.push((name, self.value()));
                    self.space();
                    self.eat(",");
                }
                Json::Object(fields)
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    if self.eat("]") {
                        break;
                    }
                    items.push(self.value());
                    self.space();
                    self.eat(",");
                }
                Json::List(items)
            }
            b'"' => Json::Text(self.string()),
            _ if self.eat("true") => Json::Bool(true),
            _ if self.eat("false") => Json::Bool(false),
            _ if self.eat("null") => Json::Null,
            _ => {
                let start = self.at;
                while self.bytes.get(self.at).is_some_and(|byte| b"+-.eE0123456789".contains(byte)) {
                    self.at += 1;
                }
                Json::Number(std::str::from_utf8(&self.bytes[start..self.at]).expect("number").parse().expect("number"))
            }
        };
        self.space();
        value
    }
}

pub fn parse(text: &str) -> Json {
    Parser { bytes: text.as_bytes(), at: 0 }.value()
}

/// JSON 문자열로 적는다.
pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if (other as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", other as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
