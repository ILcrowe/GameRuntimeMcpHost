"""굳힌 답 검사의 사례를 자료 파일로 떠낸다.

    cd tests
    python -X utf8 -m parity.dump_cases

사례 묶음(`cases_*.py`)을 평소처럼 실행 파일에 돌리면서, 실행 파일이 볼 수 있는 것을 차례대로 적는다:
작업 폴더의 파일, 가짜 게임이 돌려줄 답과 듣는지 여부, 실행 인자와 환경 변수, 넣는 바이트.
적은 것은 `rust/tests/data/frozen_cases.txt`이고 `rust/tests/frozen_records.rs`가 읽어 그대로 다시 한다.

- 파일과 가짜 게임의 상태는 사례 코드가 무엇을 불렀는지가 아니라, 실행 파일을 건드리기 직전의 실제 상태를
  앞 상태와 견줘 적는다. 사례가 파일을 어떤 방법으로 만들든 빠지지 않는다.
- 12초 기다림 묶음(`group_slow`)은 세 실행 파일을 동시에 기다리는 모양이라 떠내지 않는다. Rust 쪽에 직접 적혀 있다.
- 사례를 고쳤으면 다시 떠내고 `git diff`로 바뀐 줄을 본다.

자료 파일의 모양은 `rust/tests/support/replay.rs` 머리에 적혀 있다.
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import sys
import tempfile
from pathlib import Path

from . import cases_boundary, cases_native, cases_protocol, cases_runtime
from .collect import PORTS, read_expected
from .fake_runtime import DeadPort, FakeRuntime, Reset, Stall
from .harness import BASE_MTIME_NS, REPO, Runner, frozen

OUTPUT = REPO / "rust" / "tests" / "data" / "frozen_cases.txt"
GROUPS = cases_protocol.GROUPS + cases_runtime.GROUPS + cases_boundary.GROUPS + cases_native.GROUPS

# 이 길이 안에서 되풀이되는 바이트 묶음은 "묶음 × 횟수"로 적는다(가장 긴 답은 64 MB다).
_REPEAT = re.compile(rb"(.{1,48}?)\1{3,}", re.DOTALL)
_REPEAT_WORTH = 64


def _plain(data: bytes) -> str:
    parts = []
    for byte in data:
        if byte == 0x5C:
            parts.append("\\\\")
        elif 0x20 <= byte <= 0x7E:
            parts.append(chr(byte))
        else:
            parts.append("\\x%02x" % byte)
    return "".join(parts)


def _packed(data: bytes) -> str:
    parts = []
    at = 0
    for match in _REPEAT.finditer(data):
        if match.end() - match.start() < _REPEAT_WORTH:
            continue
        unit = match.group(1)
        parts.append(_plain(data[at : match.start()]))
        parts.append("\\*%d{%s}" % ((match.end() - match.start()) // len(unit), _plain(unit).replace("}", "\\x7d")))
        at = match.end()
    parts.append(_plain(data[at:]))
    return "".join(parts)


class Encoder:
    """바이트를 한 줄에 들어가는 ASCII 글자로 적는다. 작업 폴더와 저장소 경로는 자리 표시로 바꾼다."""

    def __init__(self, work: Path):
        native = str(work)
        self.places = [
            (native.replace("\\", "\\\\").encode(), "\\d"),
            (native.encode(), "\\w"),
            (work.as_posix().encode(), "\\W"),
            (str(REPO).encode(), "\\p"),
        ]
        self._split = re.compile(b"(" + b"|".join(re.escape(needle) for needle, _ in self.places) + b")")
        self._tokens = dict(self.places)

    def __call__(self, value: bytes | str) -> str:
        data = value.encode("utf-8") if isinstance(value, str) else bytes(value)
        if not data:
            return "\\e"
        text = "".join(self._tokens.get(piece) or _packed(piece) for piece in self._split.split(data) if piece)
        if text.endswith(" "):
            text = text[:-1] + "\\x20"
        if self.decode(text) != data:
            raise AssertionError(f"encoding does not round-trip: {data[:80]!r}")
        return text

    def decode(self, text: str) -> bytes:
        back = {token[1]: needle for needle, token in self.places}
        out = bytearray()
        at = 0
        while at < len(text):
            char = text[at]
            if char != "\\":
                out.append(ord(char))
                at += 1
                continue
            kind = text[at + 1]
            if kind == "\\":
                out.append(0x5C)
                at += 2
            elif kind == "x":
                out.append(int(text[at + 2 : at + 4], 16))
                at += 4
            elif kind == "e":
                at += 2
            elif kind == "*":
                brace = text.index("{", at)
                end = text.index("}", brace)
                out += self.decode(text[brace + 1 : end]) * int(text[at + 2 : brace])
                at = end + 1
            else:
                out += back[kind]
                at += 2
        return bytes(out)


def _snapshot(root: Path) -> dict[str, tuple]:
    """작업 폴더 안의 모든 것. 상대 경로 -> ("dir",) | ("file", 내용, 수정 시각) | ("junction", 가리키는 상대 경로)."""

    found: dict[str, tuple] = {}

    def walk(folder: str, relative: str) -> None:
        with os.scandir(folder) as entries:
            ordered = sorted(entries, key=lambda entry: entry.name)
        for entry in ordered:
            name = f"{relative}/{entry.name}" if relative else entry.name
            status = entry.stat(follow_symlinks=False)
            if getattr(status, "st_reparse_tag", 0) == stat.IO_REPARSE_TAG_MOUNT_POINT:
                target = os.readlink(entry.path)
                if target.startswith("\\\\?\\"):
                    target = target[4:]
                found[name] = ("junction", Path(target).relative_to(root).as_posix())
            elif entry.is_dir(follow_symlinks=False):
                found[name] = ("dir",)
                walk(entry.path, name)
            else:
                found[name] = ("file", Path(entry.path).read_bytes(), status.st_mtime_ns)

    walk(str(root), "")
    return found


def _sequence(mtime_ns: int) -> int | None:
    """`set_mtime`으로 맞춘 수정 시각이면 그 순번, 아니면 None(쓴 때의 시각)."""

    delta = mtime_ns - BASE_MTIME_NS
    if delta >= 0 and delta % 1_000_000_000 == 0 and delta // 1_000_000_000 < 1_000_000:
        return delta // 1_000_000_000
    return None


class DumpRunner(Runner):
    """사례를 실행하면서 실행 파일이 볼 수 있는 것을 차례대로 적는 실행기."""

    def __init__(self, implementation, work, runtimes, extras):
        super().__init__(implementation, work, runtimes, extras)
        self.encode = Encoder(work)
        self.lines: list[str] = []
        self.cases: list[str] = []
        self._files: dict[str, tuple] = {}
        self._runtime_state: dict[str, tuple | None] = {name: None for name in runtimes}
        self._host_ids: dict[int, int] = {}
        self._inside = False
        self._exit_only: tuple[str, dict] | None = None

    # 적기 ---------------------------------------------------------------------------------

    def _line(self, *fields) -> None:
        self.lines.append("\t".join(str(field) for field in fields))

    def _relative(self, path) -> str:
        relative = Path(path).resolve().relative_to(self.work).as_posix()
        return self.encode(relative)

    def _sync_files(self) -> None:
        now = _snapshot(self.work)
        before = self._files
        gone = [name for name, entry in before.items() if name not in now or now[name][0] != entry[0] or (entry[0] == "junction" and now[name] != entry)]
        for name in sorted(gone, key=lambda item: (-item.count("/"), item)):
            self._line("rm" if before[name][0] == "file" else "rmdir", self.encode(name))
        fresh = [name for name in now if name not in before or name in gone]
        for name in sorted(fresh, key=lambda item: (item.count("/"), item)):
            if now[name][0] == "dir":
                self._line("mkdir", self.encode(name))
        for name, entry in now.items():
            if entry[0] != "file":
                continue
            old = before.get(name) if name not in gone else None
            sequence = _sequence(entry[2])
            if old is None or old[1] != entry[1] or (sequence is None and old[2] != entry[2]):
                self._line("write", self.encode(name), "-" if sequence is None else sequence, self.encode(entry[1]))
            elif old[2] != entry[2]:
                self._line("mtime", self.encode(name), sequence)
        for name in fresh:
            if now[name][0] == "junction":
                self._line("junction", self.encode(name), self.encode(now[name][1]))
        self._files = now

    def _sync_runtimes(self) -> None:
        for name, runtime in self.runtimes.items():
            reply = runtime.reply
            if isinstance(reply, (bytes, bytearray)):
                state = ("bytes", bytes(reply))
            elif isinstance(reply, Stall):
                state = ("stall", reply.prefix)
            elif isinstance(reply, Reset):
                state = ("reset", reply.prefix)
            else:
                raise AssertionError(f"reply of {name} cannot be written as data: {reply!r}")
            if runtime.refuse_handshake is not None or runtime.refuse_request is not None or runtime.tls is not None:
                raise AssertionError(f"{name} uses a setting that the data file does not carry")
            listening = runtime._server is not None
            old = self._runtime_state[name]
            if old is None or old[0] != listening:
                if old is not None or not listening:
                    self._line("resume" if listening else "pause", name)
            if old is None or old[1] != state:
                self._line("reply", name, state[0], self.encode(state[1]))
            self._runtime_state[name] = (listening, state)

    def _sync(self) -> None:
        self._sync_files()
        self._sync_runtimes()

    def _launch_fields(self, args, cwd, env) -> list:
        fields = [self._relative(cwd or self.work) if Path(cwd or self.work).resolve() != self.work else ".", len(args)]
        fields += [self.encode(str(item)) for item in args]
        for key, value in env.items():
            if value is None:
                raise AssertionError("removing a variable is not carried by the data file")
            fields.append(f"{key}={self.encode(value)}")
        return fields

    # 실행기가 하는 일마다 적는다 -----------------------------------------------------------

    def reset_runtimes(self) -> None:
        super().reset_runtimes()
        self._line("reset")
        # 처음 상태의 답도 다시 적게 한다. 읽는 쪽이 처음 답을 따로 알 필요가 없다.
        self._runtime_state = {name: None for name in self.runtimes}

    def host(self, args, cwd=None, **env):
        self._sync()
        process = super().host(args, cwd, **env)
        self._host_ids[id(process)] = len(self._host_ids) + 1
        self._line("host", self._host_ids[id(process)], *self._launch_fields(args, cwd, env))
        return process

    def close_hosts(self) -> None:
        self._line("close")
        super().close_hosts()

    def exchange(self, case, process, data, timeout=60):
        self._sync()
        self._line("exchange", case, self._host_ids[id(process)], timeout, self.encode(data))
        self.cases.append(case)
        self._inside = True
        try:
            return super().exchange(case, process, data, timeout)
        finally:
            self._inside = False

    def run_to_exit(self, case, args, stdin=b"", cwd=None, **env):
        self._sync()
        folder, name = case.rsplit("/", 1)
        self._inside = True
        try:
            value = super().run_to_exit(case, args, stdin, cwd, **env)
        finally:
            self._inside = False
        if name.startswith("_"):
            # 종료 코드만 남기는 사례: 사례 코드가 곧이어 밑줄 없는 이름으로 종료 코드만 적는다.
            kept = f"{folder}/{name[1:]}"
            self._exit_only = (kept, {"exit": value["exit"]})
            self._line("runexit", kept, "exit", self.encode(stdin), *self._launch_fields(args, cwd, env))
            self.cases.append(kept)
        else:
            self._line("runexit", case, "full", self.encode(stdin), *self._launch_fields(args, cwd, env))
            self.cases.append(case)
        return value

    def record(self, case, value) -> None:
        if not self._inside:
            if self._exit_only != (case, value):
                raise AssertionError(f"{case} is recorded in a way the data file does not carry")
            self._exit_only = None
        super().record(case, value)


def main() -> int:
    work = Path(tempfile.mkdtemp(prefix="grmh-parity-")).resolve()
    runtimes: dict[str, FakeRuntime] = {}
    dead = None
    try:
        for name in "ABC":
            runtimes[name] = FakeRuntime(name, port=PORTS[name])
        runtimes["V6"] = FakeRuntime("V6", "::1", port=PORTS["V6"])
        dead = DeadPort(PORTS["dead"])
        runner = DumpRunner("native", work, runtimes, {"dead": dead})
        try:
            for group in GROUPS:
                group(runner)
        finally:
            runner.close_hosts()
        actual = frozen(runner.records, work)
    finally:
        for runtime in runtimes.values():
            runtime.close()
        if dead is not None:
            dead.close()
        shutil.rmtree(work, ignore_errors=True)

    if sorted(runner.cases) != sorted(runner.records):
        raise AssertionError("the cases written to the data file are not the cases that were recorded")
    expected = read_expected()
    wrong = [case for case in actual if expected.get(case) != actual[case]]
    if wrong:
        raise AssertionError(f"this run does not match the frozen answers, so it is not written: {wrong[:5]}")

    head = [
        "# Frozen-answer cases as data. Written by `python -X utf8 -m parity.dump_cases` in tests/; do not edit by hand.",
        "# The format is described at the top of rust/tests/support/replay.rs.",
    ]
    head += [f"port\t{name}\t{port}" for name, port in PORTS.items()]
    for case, wanted in cases_boundary.EXPECTED.items():
        head.append("\t".join(["boundary", case, "1" if wanted.optional else "0", ",".join(wanted.requests) or "-"] + [runner.encode(item) for item in wanted.contains]))
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    with OUTPUT.open("w", encoding="ascii", newline="\n") as stream:
        for line in head + runner.lines:
            stream.write(line + "\n")
    print(f"wrote {len(runner.cases)} cases, {len(head) + len(runner.lines)} lines, {OUTPUT.stat().st_size} bytes to {OUTPUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
