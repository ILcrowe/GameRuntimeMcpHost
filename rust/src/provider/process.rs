//! 다른 프로그램을 띄우는 곳. 프로그램을 띄우는 코드는 이 파일에만 둔다.

use std::ffi::OsStr;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::provider::Failure;

/// 콘솔 창을 만들지 않는다(`subprocess.CREATE_NO_WINDOW`).
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 따옴표 없이 두어도 `cmd.exe`가 건드리지 않는 ASCII 기호.
const BATCH_UNQUOTED: &str = "#$*+-./:?@\\_";
const BATCH_REJECTED: [char; 3] = ['\0', '\r', '\n'];
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// `.cmd`·`.bat`인가. 이런 파일은 `cmd.exe`가 줄을 제 규칙으로 읽으므로 줄을 직접 만든다.
pub fn is_batch(program: &str) -> bool {
    Path::new(program)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
}

/// 인자 하나를 `cmd.exe`가 `.cmd`·`.bat`에 그대로 넘기도록 적는다.
fn append_batch_argument(line: &mut String, argument: &str) -> Result<(), Failure> {
    if argument.contains(BATCH_REJECTED) {
        return Err(Failure::Value(
            "This argument has a line break or NUL and cannot be passed to a .cmd/.bat \
             command safely. Run the provider's .exe directly instead of the .cmd wrapper."
                .to_string(),
        ));
    }
    // 건드리지 않는다고 아는 글자가 아니면 모두 따옴표 안에 둔다. `cmd.exe`가 프로그램보다 먼저
    // 줄을 읽으므로 `&`, `|`, `<`, `>`, `^`, 빈칸은 따옴표 안에 있어야 한다.
    let quote = argument.is_empty()
        || argument.ends_with('\\')
        || argument.chars().any(|character| {
            (character.is_ascii() && !(character.is_ascii_alphanumeric() || BATCH_UNQUOTED.contains(character)))
                || ('\u{7f}'..='\u{9f}').contains(&character)
        });
    if quote {
        line.push('"');
    }
    let mut backslashes = 0;
    for character in argument.chars() {
        if character == '\\' {
            backslashes += 1;
        } else {
            if character == '"' {
                // `""`는 cmd.exe와 C 런타임 둘 다에게 따옴표 글자다. cmd.exe는 `\"`를 모른다.
                line.extend(std::iter::repeat('\\').take(backslashes));
                line.push('"');
            } else if character == '%' {
                // `%cd:~,%`는 빈 글로 풀린다. cmd.exe가 `%이름%` 짝을 보지 못해 `%`가 적힌 대로 간다.
                line.push_str("%%cd:~,");
            }
            backslashes = 0;
        }
        line.push(character);
    }
    if quote {
        line.extend(std::iter::repeat('\\').take(backslashes));
        line.push('"');
    }
    Ok(())
}

/// `cmd.exe` 뒤에 붙는 부분. `/c`가 벗기는 바깥 따옴표 한 쌍 안에 명령 전체를 둔다.
/// `/e:ON`은 `%cd:~,%` 문법을 살리고 `/v:OFF`는 `!이름!`을 글자로 둔다.
fn batch_arguments(command: &[String]) -> Result<String, Failure> {
    let script = &command[0];
    if script.contains('"') || script.ends_with('\\') || script.contains(BATCH_REJECTED) {
        return Err(Failure::Value(
            "The .cmd/.bat path has a character that cannot be passed to cmd.exe safely.".to_string(),
        ));
    }
    let mut line = format!("/e:ON /v:OFF /d /c \"\"{script}\"");
    for argument in &command[1..] {
        line.push(' ');
        append_batch_argument(&mut line, argument)?;
    }
    line.push('"');
    Ok(line)
}

fn command_shell(comspec: Option<String>) -> String {
    match comspec {
        Some(shell) if !shell.is_empty() && !shell.contains('"') => shell,
        _ => "cmd.exe".to_string(),
    }
}

/// `.cmd`·`.bat`을 인자와 함께 실행하는 `cmd.exe` 명령줄 전체. 지금은 테스트만 부른다.
#[cfg_attr(not(test), allow(dead_code))]
pub fn batch_command_line(command: &[String]) -> Result<String, Failure> {
    let shell = command_shell(std::env::var("COMSPEC").ok());
    Ok(format!("\"{shell}\" {}", batch_arguments(command)?))
}

/// 띄우기 전에 명령을 살핀다. 띄울 수 없는 명령이면 세션을 만들 때 바로 알린다.
pub fn check(command: &[String]) -> Result<(), Failure> {
    let program = command.first().ok_or_else(|| Failure::Value("command is empty".to_string()))?;
    if is_batch(program) {
        batch_arguments(command)?;
    }
    Ok(())
}

/// 프로그램을 창 없이 띄운다. stdin·stdout·stderr는 모두 파이프다.
/// 환경 변수는 이 프로세스의 것에 `env`를 덮어쓴 것이다.
pub fn spawn(command: &[String], cwd: Option<&Path>, env: &[(String, String)]) -> Result<Child, Failure> {
    check(command)?;
    let mut launch = if is_batch(&command[0]) {
        let mut launch = Command::new(command_shell(std::env::var("COMSPEC").ok()));
        launch.raw_arg(batch_arguments(command)?);
        launch
    } else {
        let mut launch = Command::new(&command[0]);
        launch.args(&command[1..]);
        launch
    };
    if let Some(cwd) = cwd {
        launch.current_dir(std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf()));
    }
    launch
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    launch.spawn().map_err(|error| Failure::os(&error))
}

/// 끝까지 돌린 프로그램이 남긴 것.
pub struct Finished {
    /// 종료 코드. 운영체제가 알려 주지 않으면 `None`이다.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

/// 프로그램을 창 없이 띄워 끝날 때까지 기다리고 stdout을 모아 돌려준다. stdin은 바로 닫고 stderr는 버린다.
/// `timeout` 안에 끝나지 않으면 끝내고 시간 넘김을 돌려준다. 오류 글에는 `name`만 넣고 명령과 경로는 넣지 않는다.
pub fn run_to_end(command: &[String], cwd: Option<&Path>, env: &[(String, String)], timeout: Duration, name: &str) -> Result<Finished, Failure> {
    let mut child = spawn(command, cwd, env)?;
    drop(child.stdin.take());
    let (sender, collected) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stdout, &mut bytes);
            let _ = sender.send(bytes);
        });
    }
    if let Some(mut stderr) = child.stderr.take() {
        // 읽어 주지 않으면 프로그램이 stderr에 쓰다가 멈춘다.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Timeout(format!("{name} timed out after {} seconds", timeout.as_secs())));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => return Err(Failure::os(&error)),
        }
    };
    // 프로그램이 끝나면 파이프도 닫힌다. 손자 프로그램이 파이프를 쥐고 있어도 오래 기다리지 않는다.
    let stdout = collected.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    Ok(Finished { code: status.code(), stdout })
}

/// PATH에서 프로그램을 찾는다. 이름에 폴더가 들어 있으면 그 파일만 본다.
/// 확장자가 PATHEXT에 없으면 PATHEXT의 확장자를 차례로 붙여 본다. 현재 폴더는 찾지 않는다.
pub fn find_program(name: &str, path: Option<&OsStr>, pathext: Option<&str>) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name.contains(['\\', '/', ':']) {
        return Path::new(name).is_file().then(|| name.to_string());
    }
    let extensions: Vec<&str> = pathext
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_PATHEXT)
        .split(';')
        .filter(|extension| !extension.is_empty())
        .collect();
    let lowered = name.to_ascii_lowercase();
    let candidates: Vec<String> = if extensions.iter().any(|extension| lowered.ends_with(&extension.to_ascii_lowercase())) {
        vec![name.to_string()]
    } else {
        extensions.iter().map(|extension| format!("{name}{extension}")).collect()
    };
    for folder in std::env::split_paths(path?) {
        if folder.as_os_str().is_empty() {
            continue;
        }
        for candidate in &candidates {
            let file = folder.join(candidate);
            if file.is_file() {
                return file.to_str().map(str::to_string);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testkit::{fake_agent, TempFolder};
    use std::io::Read;

    /// `tests/test_agent_sessions.py`의 `BatchCommandLineTests.ARGUMENTS`.
    const ARGUMENTS: [&str; 11] = [
        "hello world",
        "hello\" & echo INJECTED & rem \"",
        "os=%OS% and 100%",
        "!OS! wow!",
        "a ^ b | c < d > e & f",
        "{\"type\":\"object\",\"properties\":{\"a\":{\"type\":\"string\",\"description\":\"x & y > z\"}}}",
        "path C:\\dir\\ \"quoted\\\" end\\",
        "안녕 \"세계\" 100% & 끝",
        "",
        "(a) [b] {c} ;,= 'single' `tick` ~",
        "a\tb",
    ];

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn output(mut child: Child) -> (String, String, Option<i32>) {
        drop(child.stdin.take());
        let (mut out, mut err) = (String::new(), String::new());
        child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        (out, err, child.wait().unwrap().code())
    }

    fn echoed(arguments: &[&str]) -> String {
        let items: Vec<String> = arguments
            .iter()
            .map(|argument| {
                let escaped = argument.replace('\\', "\\\\").replace('"', "\\\"").replace('\t', "\\t");
                format!("\"{escaped}\"")
            })
            .collect();
        format!("[{}]\n", items.join(", "))
    }

    #[test]
    fn other_commands_are_not_treated_as_batch() {
        assert!(!is_batch("grok.exe"));
        assert!(!is_batch("grok"));
        assert!(is_batch("C:\\tools\\grok.CMD"));
        assert!(is_batch("grok.bat"));
        // .exe는 줄바꿈이 든 인자도 그대로 받는다(줄을 만드는 것은 표준 라이브러리다).
        assert!(check(&strings(&["grok.exe", "-p", "line1\nline2 & echo X"])).is_ok());
        assert!(matches!(check(&[]), Err(Failure::Value(message)) if message == "command is empty"));
    }

    #[test]
    fn line_break_and_nul_are_rejected() {
        for value in ["line1\nline2", "line1\rline2", "a\0b"] {
            let failure = batch_command_line(&strings(&["C:\\tools\\grok.cmd", "-p", value])).unwrap_err();
            assert!(matches!(&failure, Failure::Value(message) if message.starts_with("This argument has a line break or NUL")), "{failure:?}");
            assert!(check(&strings(&["C:\\tools\\grok.cmd", "-p", value])).is_err());
        }
    }

    #[test]
    fn script_path_that_cannot_be_quoted_is_rejected() {
        for script in ["C:\\to\"ols\\grok.cmd", "C:\\tools\\"] {
            let failure = batch_command_line(&strings(&[script, "-p", "x"])).unwrap_err();
            assert!(matches!(&failure, Failure::Value(message) if message.starts_with("The .cmd/.bat path")), "{failure:?}");
        }
    }

    #[test]
    fn percent_and_quote_are_written_so_cmd_leaves_them_alone() {
        let line = batch_command_line(&strings(&["C:\\tools\\grok.cmd", "--flag", "a\"b", "50%"])).unwrap();
        assert!(
            line.ends_with(" /e:ON /v:OFF /d /c \"\"C:\\tools\\grok.cmd\" --flag \"a\"\"b\" \"50%%cd:~,%\"\""),
            "{line}"
        );
        assert_eq!(command_shell(Some("C:\\x\"y\\cmd.exe".to_string())), "cmd.exe");
        assert_eq!(command_shell(None), "cmd.exe");
    }

    #[test]
    fn batch_file_receives_every_argument_unchanged() {
        // 폴더 이름에 빈칸을 넣는다. npm이 만드는 명령 감싸개처럼 `%*`를 프로그램에 넘긴다.
        let folder = TempFolder::new("batch command");
        let shim = folder.write("shim.cmd", &format!("@\"{}\" --echo-args %*\r\n", fake_agent()));
        for argument in ARGUMENTS {
            let expected = ["--flag", "-p", argument];
            let mut command = vec![shim.clone()];
            command.extend(strings(&expected));
            let (out, err, code) = output(spawn(&command, None, &[]).unwrap());
            // cmd.exe가 제멋대로 실행한 것이 있으면 JSON 앞뒤에 글이 붙는다.
            assert_eq!(out, echoed(&expected), "{argument:?} stderr={err}");
            assert_eq!(code, Some(0));
        }
    }

    #[test]
    fn program_runs_directly_with_environment_and_folder() {
        let folder = TempFolder::new("direct");
        let script = folder.write("script.txt", "env GRMH_TEST_VALUE\ncwd\nstderr 끝\nexit 7\n");
        let child = spawn(
            &[fake_agent(), script],
            Some(Path::new(&folder.path)),
            &[("GRMH_TEST_VALUE".to_string(), "값 & \"둘\"".to_string())],
        )
        .unwrap();
        let (out, err, code) = output(child);
        let mut lines = out.lines();
        assert_eq!(
            lines.next(),
            Some("{\"method\":\"env\",\"params\":{\"name\":\"GRMH_TEST_VALUE\",\"value\":\"값 & \\\"둘\\\"\"}}")
        );
        assert!(lines.next().unwrap().contains(&folder.path.replace('\\', "\\\\")), "{out}");
        assert_eq!(err.trim_end(), "끝");
        assert_eq!(code, Some(7));
    }

    #[test]
    fn program_runs_to_its_end_and_returns_what_it_printed() {
        let folder = TempFolder::new("run to end");
        let script = folder.write("script.txt", "stderr 버리는 글\nsend 첫 줄\nsend 둘째 줄\nexit 3\n");
        let finished = run_to_end(&[fake_agent(), script], Some(Path::new(&folder.path)), &[], Duration::from_secs(20), "probe").unwrap();
        assert_eq!(String::from_utf8(finished.stdout).unwrap(), "첫 줄\n둘째 줄\n");
        assert_eq!(finished.code, Some(3));

        // 끝나지 않는 프로그램은 기한에 끝낸다. 오류 글에 명령이나 경로가 없다.
        let slow = folder.write("slow.txt", "sleep 30000\n");
        let started = Instant::now();
        let failure = run_to_end(&[fake_agent(), slow], None, &[], Duration::from_secs(1), "probe").err().unwrap();
        assert!(matches!(&failure, Failure::Timeout(message) if message == "probe timed out after 1 seconds"), "{failure:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn missing_program_is_an_os_error() {
        let failure = spawn(&strings(&["C:\\no-such-folder-grmh\\nothing.exe"]), None, &[]).unwrap_err();
        assert!(matches!(&failure, Failure::Os(message) if message.starts_with("[WinError ")), "{failure:?}");
    }

    #[test]
    fn programs_are_found_on_path_by_pathext() {
        let folder = TempFolder::new("find");
        let other = TempFolder::new("find-empty");
        let tool = folder.write("tool.cmd", "@exit /b 0\r\n");
        folder.write("plain.txt", "x");
        let path = std::env::join_paths([&other.path, &folder.path]).unwrap();
        let path = Some(path.as_os_str());
        // 붙인 확장자는 PATHEXT에 적힌 글자 그대로다(Python `shutil.which`와 같다).
        assert_eq!(find_program("tool", path, Some(".EXE;.CMD")), Some(folder.file("tool.CMD")));
        assert_eq!(find_program("tool.cmd", path, None), Some(tool.clone()));
        assert_eq!(find_program("tool", path, Some(".EXE")), None);
        assert_eq!(find_program("plain.txt", path, None), None);
        assert_eq!(find_program("missing", path, None), None);
        assert_eq!(find_program(&tool, None, None), Some(tool));
        assert_eq!(find_program("tool", None, None), None);
        assert_eq!(find_program("", path, None), None);
    }
}
