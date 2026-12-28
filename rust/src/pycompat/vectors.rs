//! 단위 테스트가 견주는 정답 표(`testdata/python312_vectors.txt`).
//! 기준 판인 Python 3.12.0의 표준 라이브러리에서 뽑아 굳힌 자료다. 뽑던 도구는 0.6.0 뒤에 뺐고 표는 다시 만들지 않는다.

use crate::pycompat::pystr::{self, PyStr};

const VECTORS: &str = include_str!("../../testdata/python312_vectors.txt");

/// 칸 하나. 코드 포인트(16진수)를 빈칸으로 이어 적은 글자이고, `-`는 빈 글자, `~`는 없음이다.
pub fn field(source: &str) -> Option<PyStr> {
    match source {
        "~" => None,
        "-" => Some(PyStr::new()),
        _ => Some(PyStr::from_chars(source.split(' ').map(|code| u32::from_str_radix(code, 16).unwrap()))),
    }
}

/// 한 종류의 줄들. 종류를 적은 첫 칸은 뺀다.
pub fn rows(kind: &str) -> Vec<Vec<&'static str>> {
    let rows: Vec<Vec<&str>> =
        VECTORS.lines().map(|line| line.split('\t').collect::<Vec<&str>>()).filter(|row| row[0] == kind).collect();
    assert!(!rows.is_empty(), "no {kind} vectors");
    rows.into_iter().map(|row| row[1..].to_vec()).collect()
}

pub fn show(value: &PyStr) -> String {
    pystr::repr(value).to_string_lossy()
}
