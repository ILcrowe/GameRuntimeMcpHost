//! 테스트용 가짜 AI 프로그램. 대본 파일을 읽어 적힌 대로 움직인다. Release 묶음에는 싣지 않는다.
//!
//!     fake-agent <대본 파일> [--log <받은 줄을 적을 파일>]
//!     fake-agent --echo-args <인자...>
//!
//! `--echo-args`는 받은 인자를 JSON 배열 한 줄로 적고 끝난다. `.cmd`를 거쳐도 인자가 그대로 오는지 볼 때 쓴다.
//!
//! 대본은 한 줄에 지시 하나다. 빈 줄과 `#`으로 시작하는 줄은 건너뛴다.
//!
//! | 지시 | 하는 일 |
//! |---|---|
//! | `expect A && B` | stdin에서 한 줄을 받는다. A와 B가 모두 들어 있지 않으면 stderr에 남기고 97로 끝난다 |
//! | `send 글` | stdout에 한 줄을 쓴다. `{id}`는 마지막으로 받은 요청(`method`가 있는 줄)의 `"id"` 값으로 바뀐다 |
//! | `stderr 글` | stderr에 한 줄을 쓴다 |
//! | `env 이름` | 환경 변수 값을 `{"method":"env","params":{"name":…,"value":…}}`로 쓴다 |
//! | `cwd` | 작업 폴더를 `{"method":"cwd","params":{"value":…}}`로 쓴다 |
//! | `sleep 밀리초` | 기다린다 |
//! | `exit 코드` | 그 코드로 끝난다 |
//! | `wait-eof` | stdin이 닫힐 때까지 받은 줄을 버리며 기다린다 |
//! | `write 파일 => 글` | 파일에 글을 쓴다. 폴더가 없으면 만든다 |
//! | `log-args` | 받은 명령줄 인자를 `--log` 파일에 `args ["a", "b"]` 한 줄로 적는다 |
//! | `next-launch` | 여기서 대본을 나눈다. 첫 실행은 첫 부분을, 다시 띄우면 다음 부분을 따른다 |
//!
//! 대본이 끝나면 0으로 끝난다. `expect`를 기다리다 stdin이 닫히면 98로 끝난다.
//! `next-launch`가 있는 대본은 몇 번째 실행인지를 `<대본 파일>.launches`에 적어 둔다. 부분보다 많이 띄우면 2로 끝난다.

use std::io::{BufRead, Write};

const UNEXPECTED_LINE: i32 = 97;
const INPUT_CLOSED: i32 = 98;
const USAGE: i32 = 2;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("--echo-args") {
        let items: Vec<String> = arguments[1..].iter().map(|argument| json_string(argument)).collect();
        write_out(&format!("[{}]", items.join(", ")));
        return;
    }
    let Some(script_path) = arguments.first() else {
        eprintln!("fake-agent: usage: fake-agent <script> [--log <file>]");
        std::process::exit(USAGE);
    };
    let log_path = match arguments.get(1).map(String::as_str) {
        Some("--log") => arguments.get(2).cloned(),
        _ => None,
    };
    let script = match std::fs::read_to_string(script_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("fake-agent: cannot read script {script_path}: {error}");
            std::process::exit(USAGE);
        }
    };
    let script = match section_for_this_launch(&script, script_path) {
        Ok(section) => section,
        Err(message) => {
            eprintln!("fake-agent: {message}");
            std::process::exit(USAGE);
        }
    };
    std::process::exit(play(&script, log_path.as_deref(), &arguments));
}

/// `next-launch`로 나뉜 대본에서 이번 실행이 따를 부분을 고른다. 나뉘지 않은 대본은 그대로다.
fn section_for_this_launch(script: &str, script_path: &str) -> Result<String, String> {
    let mut sections = vec![String::new()];
    for line in script.lines() {
        if line.trim() == "next-launch" {
            sections.push(String::new());
        } else if let Some(section) = sections.last_mut() {
            section.push_str(line);
            section.push('\n');
        }
    }
    if sections.len() == 1 {
        return Ok(script.to_string());
    }
    let counter = format!("{script_path}.launches");
    let launch: usize = std::fs::read_to_string(&counter).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
    std::fs::write(&counter, (launch + 1).to_string()).map_err(|error| format!("cannot write {counter}: {error}"))?;
    sections.into_iter().nth(launch).ok_or_else(|| format!("no script section for launch {}", launch + 1))
}

fn play(script: &str, log_path: Option<&str>, arguments: &[String]) -> i32 {
    let mut input = Input { log_path: log_path.map(str::to_string), last_id: String::from("null") };
    for step in script.lines() {
        let step = step.trim();
        if step.is_empty() || step.starts_with('#') {
            continue;
        }
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        match verb {
            "expect" => {
                let Some(line) = input.read() else {
                    eprintln!("fake-agent: stdin closed while waiting for: {rest}");
                    return INPUT_CLOSED;
                };
                if let Some(missing) = rest.split(" && ").find(|part| !line.contains(part.trim())) {
                    eprintln!("fake-agent: unexpected line (wanted {missing}): {line}");
                    return UNEXPECTED_LINE;
                }
            }
            "send" => write_out(&rest.replace("{id}", &input.last_id)),
            "stderr" => eprintln!("{rest}"),
            "env" => {
                let value = std::env::var(rest).unwrap_or_default();
                write_out(&format!(
                    "{{\"method\":\"env\",\"params\":{{\"name\":{},\"value\":{}}}}}",
                    json_string(rest),
                    json_string(&value)
                ));
            }
            "cwd" => {
                let value = std::env::current_dir().map(|path| path.display().to_string()).unwrap_or_default();
                write_out(&format!("{{\"method\":\"cwd\",\"params\":{{\"value\":{}}}}}", json_string(&value)));
            }
            "sleep" => std::thread::sleep(std::time::Duration::from_millis(rest.parse().unwrap_or(0))),
            "exit" => return rest.parse().unwrap_or(0),
            "wait-eof" => while input.read().is_some() {},
            "write" => {
                let Some((file, text)) = rest.split_once(" => ") else {
                    eprintln!("fake-agent: write needs `file => text`: {step}");
                    return USAGE;
                };
                if let Some(parent) = std::path::Path::new(file).parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Err(error) = std::fs::write(file, text) {
                    eprintln!("fake-agent: cannot write {file}: {error}");
                    return USAGE;
                }
            }
            "log-args" => {
                let items: Vec<String> = arguments.iter().map(|argument| json_string(argument)).collect();
                input.log(&format!("args [{}]", items.join(", ")));
            }
            _ => {
                eprintln!("fake-agent: unknown script step: {step}");
                return USAGE;
            }
        }
    }
    0
}

struct Input {
    log_path: Option<String>,
    last_id: String,
}

impl Input {
    /// stdin에서 한 줄을 받아 적어 둔다. 닫혔으면 None.
    fn read(&mut self) -> Option<String> {
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {}
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        self.log(&line);
        // 요청(`method`가 있는 줄)의 id만 기억한다. 이쪽이 보낸 요청에 대한 답의 id는 `{id}`에 쓰지 않는다.
        if line.contains("\"method\":") {
            if let Some(id) = id_of(&line) {
                self.last_id = id;
            }
        }
        Some(line)
    }
}

impl Input {
    fn log(&self, line: &str) {
        if let Some(path) = &self.log_path {
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

/// 줄에서 `"id":` 뒤의 값을 글자 그대로 떼어 낸다. 수와 따옴표 글만 다룬다.
fn id_of(line: &str) -> Option<String> {
    let rest = line.split_once("\"id\":")?.1.trim_start();
    let end = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.find('"')? + 2
    } else {
        rest.find([',', '}']).unwrap_or(rest.len())
    };
    Some(rest[..end].trim().to_string())
}

fn write_out(line: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(line.as_bytes());
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if (character as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", character as u32)),
            character => out.push(character),
        }
    }
    out.push('"');
    out
}
