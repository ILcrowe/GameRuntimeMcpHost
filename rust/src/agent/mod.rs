//! `agent` 실행 방식: 게임이 대기 목록에 쌓은 일을 AI 프로그램(Codex·Grok·Claude·Antigravity)에 보내고 답을 게임에 넣는다.
//!
//! 첫 인자가 `agent`일 때만 여기로 온다. 그 밖의 실행은 전과 같다.
//! 이 방식에서만 다른 프로그램을 띄운다. 무엇을 띄우고 무엇을 거절하는지는 `SECURITY.md`의
//! "Agent mode boundary"가 정본이다.
//!
//! 종료 코드: 0 게임이 끝나서 같이 끝남, 1 시작하지 못함(설정·세션), 2 인자가 틀림, 3 같은 상태 폴더로 이미 도는 중.
//! stdout에는 아무것도 쓰지 않는다.

mod failure;
mod game;
mod lifetime;
mod pump;
mod settings;

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::connect::runtime::RuntimeClient;
use crate::pycompat::pyjson::{self, Val};
use crate::pycompat::pypath;
use crate::pycompat::pystr::PyStr;

const USAGE: &str =
    "usage: game-runtime-mcp-host agent [-h] --session-file SESSION_FILE --agent-file AGENT_FILE --state-root STATE_ROOT";
const HELP_TEXT: &str = "\nTakes requests the game queued, sends them to a provider CLI and puts the answers back.\n\noptions:\n  -h, --help            show this help message and exit\n  --session-file SESSION_FILE\n                        session descriptor the game wrote\n  --agent-file AGENT_FILE\n                        agent settings file (JSON)\n  --state-root STATE_ROOT\n                        folder for conversation logs and provider working folders\n\nexit codes: 0 the game ended, 1 could not start, 2 wrong arguments, 3 another agent already runs for the state folder";

const EXIT_GAME_ENDED: i32 = 0;
const EXIT_NOT_STARTED: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_ALREADY_RUNNING: i32 = 3;

/// 게임이 세션 파일을 쓰기 전에 켜졌을 때 기다리는 시간.
const SESSION_WAIT: Duration = Duration::from_secs(10);
const OPTIONS: [&str; 3] = ["--session-file", "--agent-file", "--state-root"];

struct Arguments {
    session_file: PyStr,
    agent_file: PathBuf,
    state_root: PathBuf,
}

fn os_path(text: &PyStr) -> PathBuf {
    PathBuf::from(OsString::from_wide(&text.to_wide()))
}

/// `agent` 뒤의 인자를 읽는다. `Ok(None)`은 도움말이다.
fn parse(arguments: &[PyStr]) -> Result<Option<Arguments>, String> {
    let mut values: [Option<PyStr>; 3] = [None, None, None];
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument.eq_str("-h") || argument.eq_str("--help") {
            return Ok(None);
        }
        let codes = argument.to_vec();
        let (name, attached) = match codes.iter().position(|code| *code == '=' as u32) {
            Some(at) => (PyStr::from_chars(codes[..at].iter().copied()), Some(PyStr::from_chars(codes[at + 1..].iter().copied()))),
            None => (argument.clone(), None),
        };
        let Some(index) = OPTIONS.iter().position(|option| name.eq_str(option)) else {
            return Err(format!("unrecognized arguments: {}", argument.to_string_lossy()));
        };
        let value = match attached {
            Some(value) => value,
            None => rest.next().cloned().ok_or_else(|| format!("argument {}: expected one argument", OPTIONS[index]))?,
        };
        values[index] = Some(value);
    }
    let [session_file, agent_file, state_root] = values;
    let required = |value: Option<PyStr>, name: &str| value.filter(|value| !value.is_empty()).ok_or_else(|| format!("the following argument is required: {name}"));
    Ok(Some(Arguments {
        session_file: required(session_file, OPTIONS[0])?,
        agent_file: os_path(&required(agent_file, OPTIONS[1])?),
        state_root: os_path(&required(state_root, OPTIONS[2])?),
    }))
}

/// 세션 파일에 적힌 게임 프로세스 번호.
fn process_id(descriptor: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(descriptor);
    let value = pyjson::loads(&PyStr::from(text.trim_start_matches('\u{feff}'))).ok()?;
    match value.as_dict()?.get("processId") {
        Some(Val::Int(id)) => id.to_u64().and_then(|id| u32::try_from(id).ok()),
        _ => None,
    }
}

/// 게임의 세션에 붙는다. 세션 파일이 아직 없으면 잠깐 기다린다.
fn attach(session_file: &PyStr) -> Result<(game::Game, lifetime::GameWatch), String> {
    let path = pypath::resolve(session_file);
    let file = PathBuf::from(path.to_os_string());
    let deadline = Instant::now() + SESSION_WAIT;
    loop {
        match std::fs::read(&file) {
            Ok(fingerprint) => {
                let client = RuntimeClient::new(path.clone()).map_err(|error| format!("session descriptor: {}", error.message.to_string_lossy()))?;
                // 읽는 사이에 게임이 파일을 바꿨으면 연결 정보와 지문이 서로 다른 세션의 것이다. 다시 읽는다.
                if std::fs::read(&file).is_ok_and(|again| again == fingerprint) {
                    let watch = lifetime::GameWatch::new(&file, fingerprint.clone(), process_id(&fingerprint));
                    return Ok((game::Game::new(client), watch));
                }
            }
            Err(error) if Instant::now() >= deadline => return Err(format!("session descriptor could not be read: {error}")),
            Err(_) => {}
        }
        if Instant::now() >= deadline {
            return Err("session descriptor kept changing".to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `game-runtime-mcp-host agent …`의 본체. 종료 코드를 돌려준다.
pub fn run(arguments: &[PyStr]) -> i32 {
    let arguments = match parse(arguments) {
        Ok(Some(arguments)) => arguments,
        Ok(None) => {
            eprintln!("{USAGE}\n{HELP_TEXT}");
            return EXIT_GAME_ENDED;
        }
        Err(problem) => {
            eprintln!("{USAGE}\ngame-runtime-mcp-host agent: error: {problem}");
            return EXIT_USAGE;
        }
    };
    let not_started = |problem: String| {
        eprintln!("game-runtime-mcp-host agent: could not start: {problem}");
        EXIT_NOT_STARTED
    };
    let settings = match settings::Settings::load(&arguments.agent_file) {
        Ok(settings) => settings,
        Err(problem) => return not_started(problem),
    };
    let state_root = match std::path::absolute(&arguments.state_root) {
        Ok(state_root) => state_root,
        Err(error) => return not_started(format!("state folder: {error}")),
    };
    // 게임에 말을 걸기 전에 잠근다. 이미 도는 agent가 있으면 여기서 끝난다.
    let _lock = match lifetime::take_lock(&state_root) {
        Ok(lock) => lock,
        Err(lifetime::LockError::Held) => {
            eprintln!("game-runtime-mcp-host agent: another agent is already running for this state folder");
            return EXIT_ALREADY_RUNNING;
        }
        Err(lifetime::LockError::Other(problem)) => return not_started(format!("state folder: {problem}")),
    };
    if let Err(problem) = lifetime::end_children_with_this_process() {
        // 못 묶어도 정상 종료에서는 띄운 프로그램을 닫는다. 강제 종료 때만 남을 수 있다.
        eprintln!("game-runtime-mcp-host agent: warning: provider CLIs may outlive a crash: {problem}");
    }
    let (game, watch) = match attach(&arguments.session_file) {
        Ok(attached) => attached,
        Err(problem) => return not_started(problem),
    };
    eprintln!("agent: attached");
    let reason = pump::Pump::new(settings, state_root, Rc::new(game), Rc::new(watch)).run();
    eprintln!("agent: stopped: {reason}");
    EXIT_GAME_ENDED
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(list: &[&str]) -> Vec<PyStr> {
        list.iter().map(|text| PyStr::from(*text)).collect()
    }

    #[test]
    fn arguments_are_read_in_both_forms() {
        let parsed = parse(&arguments(&["--session-file", "s.json", "--agent-file=a.json", "--state-root", "C:/state"])).unwrap().unwrap();
        assert!(parsed.session_file.eq_str("s.json"));
        assert_eq!(parsed.agent_file, PathBuf::from("a.json"));
        assert_eq!(parsed.state_root, PathBuf::from("C:/state"));
        assert!(parse(&arguments(&["--help"])).unwrap().is_none());
        assert!(parse(&arguments(&["--session-file", "s", "-h"])).unwrap().is_none());
    }

    #[test]
    fn wrong_arguments_are_refused() {
        let cases: [(&[&str], &str); 6] = [
            (&[], "required: --session-file"),
            (&["--session-file", "s", "--agent-file", "a"], "required: --state-root"),
            (&["--session-file", "s", "--agent-file", "a", "--state-root="], "required: --state-root"),
            (&["--session-file", "s", "--agent-file", "a", "--state-root"], "--state-root: expected one argument"),
            (&["--session-file", "s", "--agent-file", "a", "--state-root", "r", "--tools-file", "t"], "unrecognized arguments: --tools-file"),
            (&["extra"], "unrecognized arguments: extra"),
        ];
        for (list, expected) in cases {
            let problem = parse(&arguments(list)).err().unwrap_or_else(|| panic!("arguments were accepted: {list:?}"));
            assert!(problem.contains(expected), "{list:?}\n  said: {problem}");
        }
    }

    #[test]
    fn process_id_is_read_from_the_descriptor() {
        assert_eq!(process_id(br#"{"endpoint":"http://127.0.0.1:1/","processId":4321}"#), Some(4321));
        assert_eq!(process_id(br#"{"processId":"4321"}"#), None);
        assert_eq!(process_id(br#"{"processId":99999999999}"#), None);
        assert_eq!(process_id(b"not json"), None);
    }
}
