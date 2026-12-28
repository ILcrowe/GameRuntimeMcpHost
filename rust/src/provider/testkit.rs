//! 세션 테스트가 함께 쓰는 것: 가짜 AI 프로그램의 자리와 테스트마다 따로 쓰는 임시 폴더.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_FOLDER: AtomicU32 = AtomicU32::new(0);

/// `cargo test`가 함께 빌드하는 가짜 AI 프로그램(`tests/fake_agent/agent.rs`)의 경로.
pub fn fake_agent() -> String {
    // 테스트 실행 파일은 `target/<profile>` 아래 어딘가에 있고(깊이는 cargo 판마다 다르다),
    // 가짜 프로그램은 `target/<profile>/fake-agent.exe`에 놓인다. 위로 올라가며 찾는다.
    let test_binary = std::env::current_exe().expect("test binary path");
    let file = test_binary
        .ancestors()
        .skip(1)
        .map(|folder| folder.join("fake-agent.exe"))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("fake-agent.exe is missing above {}. Run the whole `cargo test` so it is built.", test_binary.display()));
    file.to_str().expect("utf-8 path").to_string()
}

/// 테스트가 끝나면 지워지는 폴더.
pub struct TempFolder {
    pub path: String,
}

impl TempFolder {
    pub fn new(label: &str) -> Self {
        let number = NEXT_FOLDER.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("grmh provider {} {number} {label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        TempFolder { path: folder.to_str().expect("utf-8 path").to_string() }
    }

    pub fn file(&self, name: &str) -> String {
        PathBuf::from(&self.path).join(name).to_str().expect("utf-8 path").to_string()
    }

    pub fn write(&self, name: &str, text: &str) -> String {
        let file = self.file(name);
        std::fs::write(&file, text).expect("write temp file");
        file
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        // `.cmd`로 감싸 띄운 가짜 프로그램은 stdin이 닫힌 것을 보고 조금 뒤에 끝난다.
        // 그때까지는 그 프로그램의 작업 폴더를 지울 수 없으므로 잠깐 되풀이한다.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::fs::remove_dir_all(&self.path).is_err() && PathBuf::from(&self.path).exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
