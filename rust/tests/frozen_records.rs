//! 실행 파일의 답이 굳혀 둔 답과 같은지 본다.
//!
//! 실행 파일을 실제 프로세스로 띄워 가짜 게임 앞에서 입력을 넣고, stdout에 쓴 바이트와 가짜 게임이 받은 요청이
//! `tests/data/expected_records.txt`와 같은지 본다.
//!
//! - 사례는 `tests/data/frozen_cases.txt`에 자료로 있다(모양은 `support/replay.rs` 머리). 12초 기다림 세 건만 코드에 있다.
//! - 굳혀 둔 답은 0.6.0의 실행 파일이 낸 답이다. 답을 일부러 바꿨으면 맨 아래 `freeze_answers`로 다시 굳힌다.
//! - 가짜 게임이 정해 둔 포트(38611~38615)를 쓴다. 다른 프로그램이 같은 때 쓰고 있으면 시작하지 못한다.
//! - 다른 실행 파일을 검사하려면 `GAME_RUNTIME_MCP_HOST_EXE`에 경로를 준다.

#[path = "support/fake_game.rs"]
mod fake_game;
#[path = "support/replay.rs"]
mod replay;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fake_game::{FakeGame, Reply, Request};
use replay::{Outcome, Py};

/// 입력이 통째로 빠진 채 "다름 0건"이 되는 일을 막는 하한. 지금 묶음은 이보다 많다.
const MINIMUM_CASES: usize = 1200;

/// 기록은 한 번만 모으고 여러 검사가 함께 쓴다(전체 실행에 1분쯤 걸린다).
fn outcome() -> &'static Outcome {
    static OUTCOME: OnceLock<Result<Outcome, String>> = OnceLock::new();
    let collected = OUTCOME.get_or_init(|| {
        std::panic::catch_unwind(replay::run).map_err(|panic| {
            let reason = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()));
            reason.unwrap_or_else(|| "the cases could not be run".to_string())
        })
    });
    match collected {
        Ok(outcome) => outcome,
        Err(reason) => panic!("the cases could not be run: {reason}"),
    }
}

fn expected_path() -> std::path::PathBuf {
    replay::repository().join("rust").join("tests").join("data").join("expected_records.txt")
}

/// 굳혀 둔 답. 한 줄에 `사례 이름<TAB>기록`.
fn expected() -> Vec<(String, String)> {
    let path = expected_path();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("cannot read {path:?}: {error}"));
    text.lines().map(|line| line.split_once('\t').map_or((line.to_string(), String::new()), |(case, record)| (case.to_string(), record.to_string()))).collect()
}

fn shown(lines: &[String]) -> String {
    let limit = 20;
    let mut text = lines.iter().take(limit).map(|line| line.escape_default().to_string()).collect::<Vec<_>>().join("\n");
    if lines.len() > limit {
        text.push_str(&format!("\n... and {} more", lines.len() - limit));
    }
    text
}

fn clipped(text: &str) -> String {
    text.chars().take(400).collect()
}

#[test]
fn every_input_ran() {
    let actual: HashSet<&str> = outcome().frozen.iter().map(|(case, _)| case.as_str()).collect();
    let expected = expected();
    let wanted: HashSet<&str> = expected.iter().map(|(case, _)| case.as_str()).collect();
    assert!(actual.len() >= MINIMUM_CASES, "only {} cases ran", actual.len());
    let mut missing: Vec<&&str> = wanted.difference(&actual).collect();
    let mut extra: Vec<&&str> = actual.difference(&wanted).collect();
    missing.sort();
    extra.sort();
    assert!(missing.is_empty() && extra.is_empty(), "cases that did not run: {missing:?}; cases without a frozen answer: {extra:?}");
}

#[test]
fn same_answers() {
    let actual: HashMap<&str, &str> = outcome().frozen.iter().map(|(case, text)| (case.as_str(), text.as_str())).collect();
    let expected = expected();
    let mut found = Vec::new();
    for (case, wanted) in &expected {
        match actual.get(case.as_str()) {
            None => found.push(format!("{case}: this run has no record")),
            Some(text) if text != wanted => found.push(format!("{case}\n    expected: {}\n    actual  : {}", clipped(wanted), clipped(text))),
            Some(_) => {}
        }
    }
    let wanted: HashSet<&str> = expected.iter().map(|(case, _)| case.as_str()).collect();
    for (case, _) in &outcome().frozen {
        if !wanted.contains(case.as_str()) {
            found.push(format!("{case}: the frozen answers have no record"));
        }
    }
    assert!(found.is_empty(), "{} inputs answered differently:\n{}", found.len(), shown(&found));
}

/// 경계 사례의 답이 `SECURITY.md`의 "Failure scenarios"에 적은 대로인지 본다.
#[test]
fn boundary_answers_are_as_written() {
    let outcome = outcome();
    let records: HashMap<&str, &Py> = outcome.records.iter().map(|(case, value)| (case.as_str(), value)).collect();
    let mut problems = Vec::new();
    for wanted in &outcome.boundary {
        let Some(record) = records.get(wanted.case.as_str()) else {
            if !wanted.optional {
                problems.push(format!("{}: boundary input was not run", wanted.case));
            }
            continue;
        };
        let written = record.stdout();
        for needle in &wanted.contains {
            if !written.windows(needle.len()).any(|window| window == needle.as_slice()) {
                let head: Vec<u8> = written.iter().take(300).copied().collect();
                problems.push(format!("{}: stdout lacks {:?}; got {:?}", wanted.case, String::from_utf8_lossy(needle), String::from_utf8_lossy(&head)));
            }
        }
        let mut received: Vec<String> = match record.get("requests") {
            Some(Py::Dict(games)) => games.iter().map(|(name, _)| name.clone()).collect(),
            _ => Vec::new(),
        };
        received.sort();
        let mut asked = wanted.requests.clone();
        asked.sort();
        if received != asked {
            problems.push(format!("{}: requests went to {received:?}, expected {asked:?}", wanted.case));
        }
        match record.get("exit") {
            None | Some(Py::Int(0)) => {}
            Some(code) => problems.push(format!("{}: host exited with {}", wanted.case, code.repr())),
        }
    }
    let known: HashSet<&str> = outcome.boundary.iter().map(|wanted| wanted.case.as_str()).collect();
    for (case, _) in &outcome.records {
        if case.starts_with("boundary/") && !known.contains(case.as_str()) {
            problems.push(format!("{case}: boundary input has no expected answer"));
        }
    }
    assert!(problems.is_empty(), "{}", shown(&problems));
}

// ---------------------------------------------------------------- 검사 도구 자체

#[test]
fn records_are_written_the_way_python_writes_them() {
    let record = Py::Dict(vec![
        ("exit".into(), Py::Int(3221225477)),
        ("stdout".into(), Py::List(vec![Py::Bytes(b"plain\n".to_vec()), Py::Bytes(b"it's".to_vec()), Py::Bytes(b"it's \"both\"".to_vec()), Py::Bytes(vec![0, 9, 13, 0x5c, 0x7f, 0xff])])),
        ("requests".into(), Py::Dict(vec![("A".into(), Py::List(vec![Py::Pair(Box::new((Py::Bytes(b"Host".to_vec()), Py::Bytes(Vec::new()))))]))])),
        ("empty".into(), Py::List(Vec::new())),
        ("none".into(), Py::Dict(Vec::new())),
        ("word".into(), Py::Text("timeout".into())),
    ]);
    assert_eq!(
        record.repr(),
        r#"{'exit': 3221225477, 'stdout': [b'plain\n', b"it's", b'it\'s "both"', b'\x00\t\r\\\x7f\xff'], 'requests': {'A': [(b'Host', b'')]}, 'empty': [], 'none': {}, 'word': 'timeout'}"#
    );
}

#[test]
fn hash_matches_known_answers() {
    assert_eq!(replay::sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(replay::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(replay::sha256_hex(&[b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}

#[test]
fn changing_parts_of_a_record_are_hidden_before_comparing() {
    let parts: Vec<String> = ["C:", "Temp", "grmh-parity-1"].iter().map(|part| part.to_string()).collect();
    let text = r#"b'c:\\\\temp\\\\GRMH-parity-1\\\\a.json' b'C:/Temp//grmh-parity-1/b' [WinError 10061] 대상 컴퓨터에서 거부>' [WinError x] C:\\Temp\\other"#;
    assert_eq!(replay::freeze(text, &parts), r#"b'<WORK>\\\\a.json' b'<WORK>/b' [WinError 10061] <OS message>>' [WinError x] C:\\Temp\\other"#);
    let long = "x".repeat(20001);
    assert_eq!(replay::freeze(&long, &parts), format!("<20001 characters, sha256 {}>", replay::sha256_hex(long.as_bytes())));
    assert_eq!(replay::freeze(&"x".repeat(20000), &parts).len(), 20000);
}

/// 가짜 게임에 요청 하나를 보내고 닫힐 때까지 받은 바이트를 돌려준다. 강제로 끊기면 오류다.
fn ask(game: &FakeGame, request: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut connection = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], game.port())), Duration::from_secs(5))?;
    connection.set_read_timeout(Some(Duration::from_secs(5)))?;
    connection.write_all(request)?;
    let mut answer = Vec::new();
    connection.read_to_end(&mut answer)?;
    Ok(answer)
}

#[test]
fn fake_game_records_requests_and_answers_as_told() {
    let mut game = FakeGame::start("T", SocketAddr::from(([127, 0, 0, 1], 0))).expect("the fake game listens");
    let request = b"POST /rpc HTTP/1.1\r\nHost: x\r\nUser-Agent: any\r\nNo-Colon\r\nContent-Length:  5 \r\n\r\nhello";

    // 정해 둔 바이트를 그대로 돌려주고, 받은 요청을 줄·헤더·본문으로 적는다.
    game.set_reply(Reply::Bytes(Arc::new(b"HTTP/1.1 200 OK\r\n\r\nraw".to_vec())));
    assert_eq!(ask(&game, request).expect("an answer"), b"HTTP/1.1 200 OK\r\n\r\nraw");
    let header = |name: &str, value: &str| (name.as_bytes().to_vec(), value.as_bytes().to_vec());
    assert_eq!(
        game.since(0),
        vec![Request::Whole {
            line: b"POST /rpc HTTP/1.1".to_vec(),
            headers: vec![header("Host", "x"), header("User-Agent", "any"), header("No-Colon", ""), header("Content-Length", "5")],
            body: b"hello".to_vec(),
        }]
    );

    // 머리가 다 오기 전에 닫힌 요청은 받은 만큼만 적는다. 빈 답은 아무것도 보내지 않고 닫는다.
    game.set_reply(Reply::Bytes(Arc::new(Vec::new())));
    let mut half = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], game.port()))).expect("a connection");
    half.write_all(b"POST /rpc HT").expect("a partial request");
    half.shutdown(std::net::Shutdown::Write).expect("the sending side closes");
    let mut nothing = Vec::new();
    half.read_to_end(&mut nothing).expect("the fake game closes");
    assert!(nothing.is_empty());
    assert_eq!(game.since(1), vec![Request::Incomplete(b"POST /rpc HT".to_vec())]);

    // 강제로 끊는 답은 읽는 쪽에 오류로 보인다.
    game.set_reply(Reply::Reset(Arc::new(Vec::new())));
    assert!(ask(&game, request).is_err());

    // 붙잡는 답은 놓아줄 때까지 닫히지 않는다.
    game.set_reply(Reply::Stall(Arc::new(b"HTTP/1.1 200 OK\r\nContent-Le".to_vec())));
    let mut held = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], game.port()))).expect("a connection");
    held.write_all(request).expect("a request");
    held.set_read_timeout(Some(Duration::from_secs(5))).expect("a read timeout");
    let mut prefix = [0u8; 27];
    held.read_exact(&mut prefix).expect("the prefix arrives");
    assert_eq!(&prefix, b"HTTP/1.1 200 OK\r\nContent-Le");
    std::thread::sleep(Duration::from_millis(200));
    held.set_nonblocking(true).expect("a non-blocking read");
    let silent = held.read(&mut [0u8; 1]);
    assert_eq!(silent.err().map(|error| error.kind()), Some(std::io::ErrorKind::WouldBlock), "the connection must stay open and silent");
    held.set_nonblocking(false).expect("a blocking read");
    game.release();
    assert_eq!(held.read(&mut [0u8; 1]).ok(), Some(0), "releasing closes the held connection");

    // 듣기를 멈추면 연결이 거부되고, 다시 들으면 같은 포트로 붙는다. 처음 상태로 돌리면 기록이 비워진다.
    assert_eq!(game.seen(), 4);
    game.pause();
    assert!(TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], game.port())), Duration::from_secs(5)).is_err());
    game.resume();
    game.set_reply(Reply::Bytes(Arc::new(b"again".to_vec())));
    assert_eq!(ask(&game, request).expect("an answer"), b"again");
    game.reset();
    assert_eq!(game.seen(), 0);
}

// ---------------------------------------------------------------- 답 다시 굳히기

/// 굳혀 둔 답을 이번 실행의 답으로 다시 쓴다. 실행 파일의 답을 일부러 바꿨을 때만 돌린다.
///
/// `cargo test --release --locked --test frozen_records freeze_answers -- --ignored`
///
/// 쓴 뒤에는 `git diff`로 바뀐 줄이 의도한 것뿐인지 본다.
#[test]
#[ignore = "rewrites the frozen answers; run it only after changing an answer on purpose"]
fn freeze_answers() {
    let text: String = outcome().frozen.iter().map(|(case, record)| format!("{case}\t{record}\n")).collect();
    std::fs::write(expected_path(), text).expect("the frozen answers can be written");
}
