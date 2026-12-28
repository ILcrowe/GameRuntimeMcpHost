//! 언제 끝나야 하는지와, 끝날 때 남기지 않는 것.
//!
//! - 상태 폴더 하나에는 agent 하나만 돈다(잠금 파일).
//! - 게임의 세션 파일이 없어지거나 바뀌면, 또는 게임 프로세스가 끝나면 같이 끝난다.
//! - 이 프로세스가 어떻게 끝나든 띄운 AI 프로그램은 함께 끝난다(Windows 잡 객체).

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const ERROR_SHARING_VIOLATION: i32 = 32;
const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_OBJECT_0: u32 = 0;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

#[repr(C)]
#[derive(Default)]
struct BasicLimits {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    basic: BasicLimits,
    io_counters: [u64; 6],
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> isize;
    fn SetInformationJobObject(job: isize, class: u32, information: *const c_void, length: u32) -> i32;
    fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
    fn GetCurrentProcess() -> isize;
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> isize;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
}

/// 상태 폴더의 잠금. 들고 있는 동안 같은 폴더로는 다른 agent가 뜨지 못한다.
pub struct Lock {
    _file: File,
}

pub enum LockError {
    /// 다른 agent가 이미 들고 있다.
    Held,
    Other(String),
}

/// 상태 폴더를 만들고 잠근다. 프로세스가 끝나면 운영체제가 잠금을 푼다.
pub fn take_lock(state_root: &Path) -> Result<Lock, LockError> {
    std::fs::create_dir_all(state_root).map_err(|error| LockError::Other(error.to_string()))?;
    // 공유를 하나도 허락하지 않고 열어 둔다. 두 번째로 여는 쪽은 공유 위반으로 실패한다.
    match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(state_root.join("agent.lock")) {
        Ok(file) => Ok(Lock { _file: file }),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Err(LockError::Held),
        Err(error) => Err(LockError::Other(error.to_string())),
    }
}

/// 이 프로세스가 끝나면 여기서 띄운 프로세스가 모두 끝나게 한다.
///
/// 이 프로세스를 "마지막 손잡이가 닫히면 모두 끝낸다"는 잡 객체에 넣는다. 띄운 프로세스는 같은 잡에
/// 들어가고, 손잡이는 이 프로세스만 들고 있으므로 이 프로세스가 죽으면(강제 종료 포함) 함께 끝난다.
/// 손잡이는 일부러 닫지 않는다.
pub fn end_children_with_this_process() -> Result<(), String> {
    // SAFETY: 인자는 null이거나 이 함수 안에서 살아 있는 값의 주소다.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job == 0 {
            return Err(format!("CreateJobObjectW failed: {}", std::io::Error::last_os_error()));
        }
        let limits =
            ExtendedLimits { basic: BasicLimits { limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, ..Default::default() }, ..Default::default() };
        let size = std::mem::size_of::<ExtendedLimits>() as u32;
        if SetInformationJobObject(job, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&limits as *const ExtendedLimits).cast(), size) == 0 {
            let error = std::io::Error::last_os_error();
            CloseHandle(job);
            return Err(format!("SetInformationJobObject failed: {error}"));
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            let error = std::io::Error::last_os_error();
            // 아직 아무도 들어 있지 않은 잡이라 닫아도 끝나는 프로세스가 없다.
            CloseHandle(job);
            return Err(format!("AssignProcessToJobObject failed: {error}"));
        }
    }
    Ok(())
}

/// 게임 프로세스의 손잡이.
struct ProcessHandle(isize);

impl ProcessHandle {
    fn open(process_id: u32) -> Option<ProcessHandle> {
        // SAFETY: 값만 넘기는 호출이다.
        let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, process_id) };
        (handle != 0).then_some(ProcessHandle(handle))
    }

    fn ended(&self) -> bool {
        // SAFETY: 이 구조체가 들고 있는 동안 손잡이는 열려 있다.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: 한 번만 닫는다.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// 게임이 아직 있는지 보는 눈.
pub struct GameWatch {
    session_file: PathBuf,
    /// 붙을 때 읽은 세션 파일의 내용. 달라지면 다른 세션이다.
    fingerprint: Vec<u8>,
    process: Option<ProcessHandle>,
}

impl GameWatch {
    /// `process_id`는 세션 파일에 적힌 게임 프로세스 번호다. 없거나 열 수 없으면 프로세스는 보지 않는다.
    pub fn new(session_file: &Path, fingerprint: Vec<u8>, process_id: Option<u32>) -> GameWatch {
        // 0은 Windows의 System Idle Process라 게임일 수 없다.
        let process = process_id.filter(|id| *id != 0).and_then(ProcessHandle::open);
        GameWatch { session_file: session_file.to_path_buf(), fingerprint, process }
    }

    /// 게임 프로세스를 직접 보고 있는가.
    pub fn watches_process(&self) -> bool {
        self.process.is_some()
    }

    /// 게임이 끝났으면 그 까닭을 돌려준다.
    pub fn gone(&self) -> Option<&'static str> {
        if self.process.as_ref().is_some_and(ProcessHandle::ended) {
            return Some("game process ended");
        }
        match std::fs::read(&self.session_file) {
            Ok(bytes) if bytes != self.fingerprint => Some("session descriptor replaced"),
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some("session descriptor removed"),
            // 게임이 파일을 바꾸는 순간에는 잠깐 읽지 못할 수 있다. 다음 차례에 다시 본다.
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testkit::TempFolder;

    #[test]
    fn second_lock_on_the_same_folder_is_refused() {
        let folder = TempFolder::new("agent lock");
        let state_root = std::path::Path::new(&folder.path).join("state");
        let first = take_lock(&state_root);
        assert!(first.is_ok());
        assert!(matches!(take_lock(&state_root), Err(LockError::Held)));
        drop(first);
        assert!(take_lock(&state_root).is_ok());
    }

    #[test]
    fn watch_reports_a_removed_or_replaced_descriptor() {
        let folder = TempFolder::new("agent watch");
        let session_file = std::path::Path::new(&folder.path).join("session.json");
        std::fs::write(&session_file, b"first").unwrap();
        let watch = GameWatch::new(&session_file, b"first".to_vec(), None);
        assert!(!watch.watches_process());
        assert_eq!(watch.gone(), None);
        std::fs::write(&session_file, b"second").unwrap();
        assert_eq!(watch.gone(), Some("session descriptor replaced"));
        std::fs::remove_file(&session_file).unwrap();
        assert_eq!(watch.gone(), Some("session descriptor removed"));
    }

    #[test]
    fn watch_reports_an_ended_process() {
        let folder = TempFolder::new("agent process");
        let session_file = std::path::Path::new(&folder.path).join("session.json");
        std::fs::write(&session_file, b"same").unwrap();
        let mut child = std::process::Command::new("cmd.exe").args(["/d", "/c", "exit 0"]).spawn().unwrap();
        let watch = GameWatch::new(&session_file, b"same".to_vec(), Some(child.id()));
        assert!(watch.watches_process());
        child.wait().unwrap();
        assert_eq!(watch.gone(), Some("game process ended"));
    }
}
