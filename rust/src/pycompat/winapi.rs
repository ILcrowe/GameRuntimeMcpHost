//! Windows API를 직접 부르는 부분. Python이 같은 API로 만드는 값을 그대로 얻기 위해서다.

use std::ffi::c_void;

use crate::pycompat::pystr::PyStr;

const FORMAT_MESSAGE_IGNORE_INSERTS: u32 = 0x0000_0200;
const FORMAT_MESSAGE_FROM_SYSTEM: u32 = 0x0000_1000;
const LANG_USER_DEFAULT: u32 = 0x0400;
const INVALID_HANDLE_VALUE: isize = -1;
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

#[repr(C)]
struct FindData {
    attributes: u32,
    creation_time: [u32; 2],
    last_access_time: [u32; 2],
    last_write_time: [u32; 2],
    size_high: u32,
    size_low: u32,
    reserved0: u32,
    reserved1: u32,
    file_name: [u16; 260],
    alternate_file_name: [u16; 14],
}

#[link(name = "kernel32")]
extern "system" {
    fn FormatMessageW(
        flags: u32,
        source: *const c_void,
        message_id: u32,
        language_id: u32,
        buffer: *mut u16,
        size: u32,
        arguments: *const c_void,
    ) -> u32;
    fn FindFirstFileW(file_name: *const u16, find_data: *mut FindData) -> isize;
    fn FindNextFileW(handle: isize, find_data: *mut FindData) -> i32;
    fn FindClose(handle: isize) -> i32;
}

/// Windows 오류 번호의 설명. Python처럼 끝의 공백과 마침표를 뗀다.
pub fn error_text(code: u32) -> PyStr {
    let mut buffer = [0u16; 1024];
    // SAFETY: buffer는 넘긴 길이만큼 쓸 수 있는 메모리이고, 다른 포인터 인자는 쓰지 않는 플래그 조합이다.
    let length = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            std::ptr::null(),
            code,
            LANG_USER_DEFAULT,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            std::ptr::null(),
        )
    } as usize;
    if length == 0 {
        return PyStr::from(format!("Windows Error 0x{code:08x}"));
    }
    let mut end = length;
    while end > 0 && (buffer[end - 1] <= 0x20 || buffer[end - 1] == '.' as u16) {
        end -= 1;
    }
    PyStr::from_wide(&buffer[..end])
}

/// `str(OSError)` 가운데 `[WinError N] 설명` 꼴.
pub fn win_error(code: u32) -> PyStr {
    let mut message = PyStr::from(format!("[WinError {code}] "));
    message.push_py(&error_text(code));
    message
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    /// 폴더. 정션도 여기에 든다(Python의 `DirEntry.is_dir(follow_symlinks=False)`가 참).
    Directory,
    /// 심볼릭 링크. 가리키는 것이 폴더인지는 따로 확인해야 한다.
    Symlink,
}

pub struct Entry {
    pub name: PyStr,
    pub kind: EntryKind,
}

/// 폴더의 항목을 Windows가 주는 순서대로 돌려준다. Python의 `os.scandir`와 같은 API·같은 순서다.
pub fn list_directory(path: &PyStr) -> Option<Vec<Entry>> {
    let mut pattern = path.to_wide();
    if pattern.contains(&0) {
        return None;
    }
    if !matches!(pattern.last(), Some(unit) if *unit == '\\' as u16 || *unit == '/' as u16 || *unit == ':' as u16) {
        pattern.push('\\' as u16);
    }
    pattern.extend("*.*".encode_utf16());
    pattern.push(0);
    // SAFETY: FindData는 모든 비트 패턴이 유효한 정수 배열 구조체다.
    let mut data: FindData = unsafe { std::mem::zeroed() };
    // SAFETY: pattern은 0으로 끝나는 UTF-16 글자이고 data는 쓸 수 있는 구조체다.
    let handle = unsafe { FindFirstFileW(pattern.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entries = Vec::new();
    loop {
        let length = data.file_name.iter().position(|unit| *unit == 0).unwrap_or(data.file_name.len());
        let name = &data.file_name[..length];
        let dot = '.' as u16;
        if name != [dot] && name != [dot, dot] {
            let kind = if data.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && data.reserved0 == IO_REPARSE_TAG_SYMLINK {
                EntryKind::Symlink
            } else if data.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                EntryKind::Directory
            } else {
                EntryKind::File
            };
            entries.push(Entry { name: PyStr::from_wide(name), kind });
        }
        // SAFETY: handle은 위에서 받은 유효한 검색 핸들이다.
        if unsafe { FindNextFileW(handle, &mut data) } == 0 {
            break;
        }
    }
    // SAFETY: handle은 아직 닫지 않은 유효한 검색 핸들이다.
    unsafe { FindClose(handle) };
    Some(entries)
}
