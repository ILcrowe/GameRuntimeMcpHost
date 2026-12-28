//! 가짜 AI 프로그램(`tests/fake_agent/agent.rs`)이 대본대로 움직이는지 본다.
//!
//! 세션 테스트는 진짜 Codex·Grok 대신 이 프로그램을 띄운다. 그래서 이 프로그램이 틀리면
//! 세션 테스트의 통과도 믿을 수 없다. `cargo test`가 이 파일 때문에 가짜 프로그램을 함께 빌드한다.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const FAKE_AGENT: &str = env!("CARGO_BIN_EXE_fake-agent");

struct Folder(PathBuf);

impl Folder {
    fn new(label: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("grmh fake agent {} {label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.0.join(name);
        std::fs::write(&file, text).unwrap();
        file
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn play(folder: &Folder, script: &str) -> Child {
    Command::new(FAKE_AGENT)
        .arg(folder.write("script.txt", script))
        .arg("--log")
        .arg(folder.0.join("received.log"))
        .env("FAKE_AGENT_TEST_VALUE", "값 1")
        .current_dir(&folder.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn finish(mut child: Child, input: &str) -> (i32, Vec<String>, String) {
    let mut stdin = child.stdin.take().unwrap();
    // 가짜 프로그램이 먼저 끝나면 쓰기가 실패할 수 있다. 그 경우도 종료 코드로 판정한다.
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let lines = String::from_utf8(output.stdout).unwrap().lines().map(str::to_string).collect();
    (output.status.code().unwrap(), lines, String::from_utf8(output.stderr).unwrap())
}

#[test]
fn script_is_played_in_order() {
    let folder = Folder::new("order");
    let child = play(
        &folder,
        "# 설명 줄과 빈 줄은 건너뛴다\n\
         \n\
         send {\"method\":\"hello\"}\n\
         expect \"method\":\"initialize\" && \"한글\"\n\
         send {\"id\":{id},\"result\":{}}\n\
         env FAKE_AGENT_TEST_VALUE\n\
         cwd\n\
         stderr 경고 한 줄\n\
         expect \"method\":\"next\"\n\
         send {\"id\":{id},\"result\":1}\n\
         exit 5\n",
    );
    let (code, lines, stderr) = finish(
        child,
        "{\"id\":7,\"method\":\"initialize\",\"params\":\"한글\"}\r\n{\"id\":\"abc\",\"method\":\"next\"}\r\n",
    );
    assert_eq!(code, 5, "{stderr}");
    assert_eq!(lines[0], "{\"method\":\"hello\"}");
    assert_eq!(lines[1], "{\"id\":7,\"result\":{}}");
    assert_eq!(lines[2], "{\"method\":\"env\",\"params\":{\"name\":\"FAKE_AGENT_TEST_VALUE\",\"value\":\"값 1\"}}");
    assert!(lines[3].starts_with("{\"method\":\"cwd\",\"params\":{\"value\":\""), "{}", lines[3]);
    assert!(lines[3].contains("grmh fake agent"), "{}", lines[3]);
    assert_eq!(lines[4], "{\"id\":\"abc\",\"result\":1}");
    assert_eq!(lines.len(), 5);
    assert_eq!(stderr.trim_end(), "경고 한 줄");
    let received = std::fs::read_to_string(folder.0.join("received.log")).unwrap();
    assert_eq!(
        received.lines().collect::<Vec<_>>(),
        ["{\"id\":7,\"method\":\"initialize\",\"params\":\"한글\"}", "{\"id\":\"abc\",\"method\":\"next\"}"]
    );
}

#[test]
fn unexpected_line_ends_with_97() {
    let folder = Folder::new("unexpected");
    let child = play(&folder, "expect \"method\":\"a\" && \"x\":1\nsend {\"id\":{id},\"result\":{}}\n");
    let (code, lines, stderr) = finish(child, "{\"id\":1,\"method\":\"a\",\"x\":2}\n");
    assert_eq!(code, 97);
    assert!(lines.is_empty());
    assert!(stderr.contains("unexpected line"), "{stderr}");
}

#[test]
fn closed_input_ends_with_98_and_wait_eof_ends_with_0() {
    let folder = Folder::new("closed");
    let (code, _, stderr) = finish(play(&folder, "expect \"method\":\"a\"\n"), "");
    assert_eq!(code, 98, "{stderr}");
    let (code, lines, _) = finish(play(&folder, "send {\"method\":\"ready\"}\nwait-eof\n"), "{\"ignored\":true}\n");
    assert_eq!(code, 0);
    assert_eq!(lines, ["{\"method\":\"ready\"}"]);
}

#[test]
fn arguments_are_echoed_as_received() {
    let output = Command::new(FAKE_AGENT).args(["--echo-args", "a b", "", "따옴표 \" 와 \\ 역슬래시", "100%"]).output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        "[\"a b\", \"\", \"따옴표 \\\" 와 \\\\ 역슬래시\", \"100%\"]"
    );
}

#[test]
fn each_launch_follows_the_next_section_and_arguments_are_logged() {
    let folder = Folder::new("launches");
    let script = "send {\"method\":\"first\"}\nnext-launch\nlog-args\nsend {\"method\":\"second\"}\n";
    let (code, lines, _) = finish(play(&folder, script), "");
    assert_eq!((code, lines), (0, vec!["{\"method\":\"first\"}".to_string()]));
    let (code, lines, _) = finish(play(&folder, script), "");
    assert_eq!((code, lines), (0, vec!["{\"method\":\"second\"}".to_string()]));
    let received = std::fs::read_to_string(folder.0.join("received.log")).unwrap();
    assert!(received.starts_with("args [\""), "{received}");
    assert!(received.trim_end().ends_with("received.log\"]"), "{received}");
    // 대본의 부분보다 많이 띄우면 알린다.
    let (code, _, stderr) = finish(play(&folder, script), "");
    assert_eq!(code, 2);
    assert!(stderr.contains("no script section for launch 3"), "{stderr}");
}

#[test]
fn missing_script_is_a_usage_error() {
    let output = Command::new(FAKE_AGENT).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
}
