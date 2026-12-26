//! 명령줄 인자 해석. Python Host가 쓰는 `argparse`(Python 3.12)와 같은 인자를 받고 같은 종료 코드를 낸다.

use std::os::windows::ffi::OsStrExt;

use crate::pycompat::pystr::{self, PyStr};

/// 옵션에 들어온 값.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    /// 주어지지 않았다(Python의 None).
    Missing,
    Text(PyStr),
    /// `--option=--`. argparse 3.12는 이 값을 빈 목록으로 만든다.
    EmptyList,
}

impl Given {
    /// 비어 있지 않은 글자만 돌려준다(`value or None`).
    pub fn text_or_none(&self) -> Option<&PyStr> {
        match self {
            Given::Text(text) if !text.is_empty() => Some(text),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Args {
    pub session_file: Given,
    pub session_name: Given,
    pub session_product: Given,
    pub session_instance: Given,
    pub session_role: Given,
    pub tools_file: Given,
}

/// 인자 해석이 Host를 끝내는 경우.
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// 도움말을 보여 주고 종료 코드 0으로 끝낸다.
    Help,
    /// 잘못된 인자. 문장을 보여 주고 종료 코드 2로 끝낸다.
    Usage(String),
}

const HELP: usize = usize::MAX;
const OPTIONS: [(&str, usize); 8] = [
    ("-h", HELP),
    ("--help", HELP),
    ("--session-file", 0),
    ("--session-name", 1),
    ("--session-product", 2),
    ("--session-instance", 3),
    ("--session-role", 4),
    ("--tools-file", 5),
];

pub const USAGE: &str = "usage: game-runtime-mcp-host [-h] [--session-file SESSION_FILE] [--session-name SESSION_NAME]\n                             [--session-product SESSION_PRODUCT] [--session-instance SESSION_INSTANCE]\n                             [--session-role SESSION_ROLE] [--tools-file TOOLS_FILE]";

pub const HELP_TEXT: &str = "\noptions:\n  -h, --help            show this help message and exit\n  --session-file SESSION_FILE\n  --session-name SESSION_NAME\n  --session-product SESSION_PRODUCT\n  --session-instance SESSION_INSTANCE\n  --session-role SESSION_ROLE\n  --tools-file TOOLS_FILE\n\nenvironment: GAME_RUNTIME_MCP_SESSION, GAME_RUNTIME_MCP_SESSION_NAME, GAME_RUNTIME_MCP_SESSION_PRODUCT,\n             GAME_RUNTIME_MCP_SESSION_INSTANCE, GAME_RUNTIME_MCP_SESSION_ROLE, GAME_RUNTIME_MCP_TOOLS";

/// 인자 하나를 옵션으로 읽은 결과: (대상, 옵션 이름, `=` 뒤에 붙은 값).
type Optional = (Option<usize>, PyStr, Option<PyStr>);

fn lookup(option: &PyStr) -> Option<usize> {
    OPTIONS.iter().find(|(name, _)| option.eq_str(name)).map(|(_, target)| *target)
}

fn split_once(text: &PyStr, separator: char) -> Option<(PyStr, PyStr)> {
    let codes = text.to_vec();
    let at = codes.iter().position(|code| *code == separator as u32)?;
    Some((PyStr::from_chars(codes[..at].iter().copied()), PyStr::from_chars(codes[at + 1..].iter().copied())))
}

/// `^-\d+$|^-\d*\.\d+$`. 값으로 쓸 수 있는 음수 꼴인가.
fn looks_like_negative_number(codes: &[u32]) -> bool {
    // `$`는 맨 끝의 줄바꿈 하나 앞에서도 맞는다.
    let codes = match codes.split_last() {
        Some((last, rest)) if *last == '\n' as u32 => rest,
        _ => codes,
    };
    let Some((first, rest)) = codes.split_first() else { return false };
    if *first != '-' as u32 {
        return false;
    }
    let digits = |part: &[u32]| part.iter().all(|code| pystr::decimal_digit(*code).is_some());
    if !rest.is_empty() && digits(rest) {
        return true;
    }
    match rest.iter().rposition(|code| *code == '.' as u32) {
        Some(dot) => digits(&rest[..dot]) && dot + 1 < rest.len() && digits(&rest[dot + 1..]),
        None => false,
    }
}

/// argparse의 `_parse_optional`. None이면 값(위치 인자)이다.
fn parse_optional(argument: &PyStr) -> Result<Option<Optional>, Stop> {
    let codes = argument.to_vec();
    let dash = '-' as u32;
    if codes.first() != Some(&dash) {
        return Ok(None);
    }
    if let Some(target) = lookup(argument) {
        return Ok(Some((Some(target), argument.clone(), None)));
    }
    if codes.len() == 1 {
        return Ok(None);
    }
    if let Some((option, explicit)) = split_once(argument, '=') {
        if let Some(target) = lookup(&option) {
            return Ok(Some((Some(target), option, Some(explicit))));
        }
    }

    let mut found: Vec<Optional> = Vec::new();
    if codes[1] == dash {
        let (prefix, explicit) = match split_once(argument, '=') {
            Some((prefix, explicit)) => (prefix, Some(explicit)),
            None => (argument.clone(), None),
        };
        for (name, target) in OPTIONS {
            if name.as_bytes().starts_with(prefix.as_bytes()) {
                found.push((Some(target), PyStr::from(name), explicit.clone()));
            }
        }
    } else {
        let short = PyStr::from_chars(codes[..2].iter().copied());
        let rest = PyStr::from_chars(codes[2..].iter().copied());
        for (name, target) in OPTIONS {
            if short.eq_str(name) {
                found.push((Some(target), PyStr::from(name), Some(rest.clone())));
            } else if name.as_bytes().starts_with(argument.as_bytes()) {
                found.push((Some(target), PyStr::from(name), None));
            }
        }
    }
    if found.len() > 1 {
        let names: Vec<String> = found.iter().map(|(_, name, _)| name.to_string_lossy()).collect();
        return Err(Stop::Usage(format!(
            "ambiguous option: {} could match {}",
            argument.to_string_lossy(),
            names.join(", ")
        )));
    }
    if let Some(only) = found.pop() {
        return Ok(Some(only));
    }
    if looks_like_negative_number(&codes) || codes.contains(&(' ' as u32)) {
        return Ok(None);
    }
    Ok(Some((None, argument.clone(), None)))
}

fn option_label(target: usize) -> &'static str {
    OPTIONS.iter().find(|(_, index)| *index == target).map(|(name, _)| *name).unwrap_or("-h")
}

/// 환경 변수와 기본값으로 채운 뒤 인자를 읽는다. `environment`는 대문자로 바꾼 이름으로 찾는다.
pub fn parse(arguments: &[PyStr], environment: &dyn Fn(&str) -> Option<PyStr>) -> Result<Args, Stop> {
    let from_environment = |name: &str| environment(name).map_or(Given::Missing, Given::Text);
    let or_default = |name: &str, default: &str| Given::Text(environment(name).unwrap_or_else(|| PyStr::from(default)));
    let mut values = [
        from_environment("GAME_RUNTIME_MCP_SESSION"),
        or_default("GAME_RUNTIME_MCP_SESSION_NAME", "llm-conversation-lab-runtime-mcp.json"),
        or_default("GAME_RUNTIME_MCP_SESSION_PRODUCT", "LLMConversationLab"),
        from_environment("GAME_RUNTIME_MCP_SESSION_INSTANCE"),
        from_environment("GAME_RUNTIME_MCP_SESSION_ROLE"),
        from_environment("GAME_RUNTIME_MCP_TOOLS"),
    ];
    let tools_required = environment("GAME_RUNTIME_MCP_TOOLS").is_none();
    let mut tools_seen = false;

    // 먼저 모든 인자를 옵션(O)·값(A)·`--`(-)로 나눈다. 모호한 줄임은 여기서 끝난다.
    let mut kinds: Vec<char> = Vec::with_capacity(arguments.len());
    let mut optionals: Vec<Option<Optional>> = Vec::with_capacity(arguments.len());
    let mut after_double_dash = false;
    for argument in arguments {
        if after_double_dash {
            kinds.push('A');
            optionals.push(None);
        } else if argument.eq_str("--") {
            kinds.push('-');
            optionals.push(None);
            after_double_dash = true;
        } else {
            let optional = parse_optional(argument)?;
            kinds.push(if optional.is_some() { 'O' } else { 'A' });
            optionals.push(optional);
        }
    }

    let mut extras = 0usize;
    let mut index = 0;
    let last_option = kinds.iter().rposition(|kind| *kind == 'O');
    while last_option.is_some_and(|last| index <= last) {
        if kinds[index] != 'O' {
            extras += 1;
            index += 1;
            continue;
        }
        let Some((mut target, mut option, mut explicit)) = optionals[index].clone() else { unreachable!() };
        let mut actions: Vec<(usize, Option<Given>)> = Vec::new();
        let stop;
        loop {
            let Some(action) = target else {
                extras += 1;
                stop = index + 1;
                break;
            };
            match explicit.take() {
                Some(attached) => {
                    let single_dash = option.to_vec().get(1) != Some(&('-' as u32));
                    if action == HELP && single_dash && !attached.is_empty() {
                        // `-hx`: 값이 없는 한 글자 옵션 뒤의 글자는 또 다른 한 글자 옵션으로 읽는다.
                        actions.push((action, None));
                        let codes = attached.to_vec();
                        let next = PyStr::from_chars(['-' as u32, codes[0]]);
                        match lookup(&next) {
                            Some(found) => {
                                target = Some(found);
                                option = next;
                                explicit = (codes.len() > 1).then(|| PyStr::from_chars(codes[1..].iter().copied()));
                            }
                            None => {
                                return Err(Stop::Usage(format!(
                                    "argument -h/--help: ignored explicit argument {}",
                                    pystr::repr(&attached).to_string_lossy()
                                )))
                            }
                        }
                    } else if action == HELP {
                        return Err(Stop::Usage(format!(
                            "argument -h/--help: ignored explicit argument {}",
                            pystr::repr(&attached).to_string_lossy()
                        )));
                    } else {
                        // `--option=--`의 값은 argparse 3.12에서 빈 목록이 된다.
                        let value = if attached.eq_str("--") { Given::EmptyList } else { Given::Text(attached) };
                        actions.push((action, Some(value)));
                        stop = index + 1;
                        break;
                    }
                }
                None if action == HELP => {
                    actions.push((action, None));
                    stop = index + 1;
                    break;
                }
                None => {
                    if kinds.get(index + 1) != Some(&'A') {
                        return Err(Stop::Usage(format!("argument {}: expected one argument", option_label(action))));
                    }
                    actions.push((action, Some(Given::Text(arguments[index + 1].clone()))));
                    stop = index + 2;
                    break;
                }
            }
        }
        for (action, value) in actions {
            if action == HELP {
                return Err(Stop::Help);
            }
            if action == 5 {
                tools_seen = true;
            }
            if let Some(value) = value {
                values[action] = value;
            }
        }
        index = stop;
    }
    extras += arguments.len() - index;

    if tools_required && !tools_seen {
        return Err(Stop::Usage("the following arguments are required: --tools-file".to_string()));
    }
    if extras > 0 {
        return Err(Stop::Usage("unrecognized arguments".to_string()));
    }
    let [session_file, session_name, session_product, session_instance, session_role, tools_file] = values;
    Ok(Args { session_file, session_name, session_product, session_instance, session_role, tools_file })
}

/// 이 프로세스의 인자(실행 파일 이름 제외).
pub fn process_arguments() -> Vec<PyStr> {
    std::env::args_os().skip(1).map(|argument| PyStr::from_wide(&argument.encode_wide().collect::<Vec<u16>>())).collect()
}

/// 이 프로세스의 환경 변수. Python의 `os.environ`처럼 이름을 대문자로 바꿔 찾고, 같은 이름이면 뒤의 것이 쓰인다.
pub fn process_environment(name: &str) -> Option<PyStr> {
    let mut found = None;
    for (key, value) in std::env::vars_os() {
        let key = PyStr::from_wide(&key.encode_wide().collect::<Vec<u16>>());
        if key.upper().eq_str(name) {
            found = Some(PyStr::from_wide(&value.encode_wide().collect::<Vec<u16>>()));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(arguments: &[&str], tools_in_environment: bool) -> Result<Args, Stop> {
        let arguments: Vec<PyStr> = arguments.iter().map(|argument| PyStr::from(*argument)).collect();
        let environment = move |name: &str| {
            (tools_in_environment && name == "GAME_RUNTIME_MCP_TOOLS").then(|| PyStr::from("env-tools.json"))
        };
        parse(&arguments, &environment)
    }

    fn code(arguments: &[&str]) -> i32 {
        match run(arguments, false) {
            Ok(_) => -1,
            Err(Stop::Help) => 0,
            Err(Stop::Usage(_)) => 2,
        }
    }

    fn text(value: &Given) -> String {
        match value {
            Given::Text(text) => text.to_string_lossy(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn reads_values_like_argparse() {
        let args = run(&["--tools-file", "t.json", "--session-f=s.json", "--session-name", "-5", "--session-role="], false)
            .unwrap();
        assert_eq!(text(&args.tools_file), "t.json");
        assert_eq!(text(&args.session_file), "s.json");
        assert_eq!(text(&args.session_name), "-5");
        assert_eq!(text(&args.session_role), "");
        assert_eq!(text(&args.session_product), "LLMConversationLab");
        assert_eq!(args.session_instance, Given::Missing);
        assert_eq!(text(&run(&["--t", "a", "--tools-file", "b"], false).unwrap().tools_file), "b");
        assert_eq!(text(&run(&[], true).unwrap().tools_file), "env-tools.json");
        assert_eq!(text(&run(&["--session-name", "-a b"], true).unwrap().session_name), "-a b");
        assert_eq!(text(&run(&["--session-name", "-"], true).unwrap().session_name), "-");
        assert_eq!(text(&run(&["--session-name", ""], true).unwrap().session_name), "");
        assert_eq!(text(&run(&["--session-name", "-.5"], true).unwrap().session_name), "-.5");
        assert_eq!(text(&run(&["--session-name=-abc"], true).unwrap().session_name), "-abc");
        assert_eq!(run(&["--session-name=--"], true).unwrap().session_name, Given::EmptyList);
    }

    #[test]
    fn exit_codes_match_argparse() {
        assert_eq!(code(&[]), 2);
        assert_eq!(code(&["-h"]), 0);
        assert_eq!(code(&["--help"]), 0);
        assert_eq!(code(&["--he"]), 0);
        assert_eq!(code(&["--h"]), 0);
        assert_eq!(code(&["-hh"]), 0);
        assert_eq!(code(&["-hx"]), 2);
        assert_eq!(code(&["--help=x"]), 2);
        assert_eq!(code(&["--help="]), 2);
        assert_eq!(code(&["-h=x"]), 2);
        assert_eq!(code(&["--tools-file", "t", "--help"]), 0);
        assert_eq!(code(&["--zzz", "-h"]), 0);
        assert_eq!(code(&["x", "-h"]), 0);
        assert_eq!(code(&["-h", "--s"]), 2);
        assert_eq!(code(&["--session", "s", "--tools-file", "t"]), 2);
        assert_eq!(code(&["--tools-file"]), 2);
        assert_eq!(code(&["--tools-file", "--session-file", "s"]), 2);
        assert_eq!(code(&["--tools-file", "-abc"]), 2);
        assert_eq!(code(&["--tools-file", "t", "--"]), 2);
        assert_eq!(code(&["--tools-file", "--", "t"]), 2);
        assert_eq!(code(&["--", "-h"]), 2);
        assert_eq!(code(&["-h", "--"]), 0);
        assert_eq!(code(&["--tools-file", "t", "extra"]), 2);
        assert_eq!(code(&["--tools-file", "t", "-x"]), 2);
        assert_eq!(code(&["--tools-file", "t", "--zzz"]), 2);
        assert_eq!(code(&["--tools-file", "t"]), -1);
        assert_eq!(code(&["--tools-file="]), -1);
        assert_eq!(code(&["--=x"]), 2);
    }
}
