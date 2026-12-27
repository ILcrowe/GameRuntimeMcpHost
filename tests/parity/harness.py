"""단일 실행 파일을 띄우고 결과를 기록해 굳혀 둔 답과 견주는 도구.

기록 단위는 "입력 하나에 대해 Host가 stdout에 쓴 줄 전부(바이트 그대로)"와
"그동안 가짜 Runtime이 받은 요청 전부"다. 기록은 `expected_records.txt`에 굳혀 둔 답과 같아야 한다.
"""

from __future__ import annotations

import hashlib
import json
import os
import queue
import re
import shutil
import subprocess
import threading
from pathlib import Path

from .fake_runtime import FakeRuntime, comparable_request

REPO = Path(__file__).resolve().parents[2]
EXE_ENV = "GAME_RUNTIME_MCP_HOST_EXE"
REQUIRED_ENV = "GAME_RUNTIME_MCP_PARITY_REQUIRED"
DEFAULT_EXE = REPO / "rust" / "target" / "release" / "game-runtime-mcp-host.exe"

# 수정 시각을 고정해 실행할 때마다 같은 파일 상태를 보게 한다.
BASE_MTIME_NS = 1_700_000_000_000_000_000


def native_executable() -> Path | None:
    """검사할 실행 파일 경로. 없으면 None."""

    configured = os.environ.get(EXE_ENV)
    candidate = Path(configured) if configured else DEFAULT_EXE
    return candidate if candidate.is_file() else None


def command(implementation: str) -> list[str]:
    """구현 이름을 실행 명령으로 바꾼다. 구현은 단일 실행 파일(`native`) 하나다."""

    if implementation != "native":
        raise ValueError(f"unknown implementation: {implementation}")
    executable = native_executable()
    if executable is None:
        raise FileNotFoundError("native executable is not built")
    return [str(executable)]


def base_env(**extra: str | None) -> dict[str, str]:
    """Host 설정용 환경 변수와 프록시 환경 변수를 지운 환경.

    Host는 프록시 설정을 쓰지 않는다. 그래도 실행하는 기기와 무관하게 같은 조건에서 돌도록 지우고,
    프록시 환경 변수가 있을 때의 동작은 그것만 보는 입력에서 따로 확인한다.
    값이 None인 이름은 환경에서 뺀다.
    """

    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().startswith("GAME_RUNTIME_")
        and key.upper()
        not in {"HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "FTP_PROXY"}
    }
    for key, value in extra.items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value
    return env


def set_mtime(path: Path, sequence: int) -> None:
    """수정 시각을 정해 둔 값으로 맞춘다. sequence가 클수록 최근이다."""

    stamp = BASE_MTIME_NS + sequence * 1_000_000_000
    os.utime(path, ns=(stamp, stamp))


def write_json(path: Path, value, sequence: int | None = None) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False), encoding="utf-8")
    if sequence is not None:
        set_mtime(path, sequence)
    return path


def message(method: str, params=None, request_id=1) -> bytes:
    body = {"jsonrpc": "2.0", "id": request_id, "method": method}
    if params is not None:
        body["params"] = params
    return json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode("utf-8") + b"\n"


def call(name, arguments=None, request_id=1) -> bytes:
    params = {"name": name}
    if arguments is not None:
        params["arguments"] = arguments
    return message("tools/call", params, request_id)


def raw(text: str) -> bytes:
    return text.encode("utf-8") + b"\n"


class HostProcess:
    """Host 하나를 띄워 줄을 넣고 응답 줄을 받는다."""

    def __init__(self, implementation: str, args, env: dict[str, str], cwd: Path):
        self.process = subprocess.Popen(
            command(implementation) + [str(item) for item in args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            cwd=str(cwd),
        )
        self._lines: queue.Queue = queue.Queue()
        self._stderr: list[bytes] = []
        self._sequence = 0
        self._readers = [
            threading.Thread(target=self._read_stdout, daemon=True),
            threading.Thread(target=self._read_stderr, daemon=True),
        ]
        for reader in self._readers:
            reader.start()

    def _read_stdout(self) -> None:
        stream = self.process.stdout
        while True:
            line = stream.readline()
            if not line:
                self._lines.put(None)
                return
            self._lines.put(line)

    def _read_stderr(self) -> None:
        for chunk in iter(lambda: self.process.stderr.read(65536), b""):
            self._stderr.append(chunk)

    @property
    def stderr(self) -> bytes:
        return b"".join(self._stderr)

    def exchange(self, data: bytes, timeout: float = 60) -> list[bytes]:
        """data를 넣고, 바로 뒤에 넣은 끝 표시의 응답이 나오기 전까지 나온 줄을 돌려준다.

        응답이 없는 입력(알림, 빈 줄)과 응답이 여러 줄인 입력도 같은 방식으로 받는다.
        Host가 끝나면 `<<exit N>>`, 제한 시간 안에 끝 표시가 안 나오면 `<<timeout>>`을 덧붙인다.
        """

        self._sequence += 1
        marker = f"__end_{self._sequence}__"
        sentinel = message("ping", request_id=marker)
        needle = f'"id":"{marker}"'.encode()
        try:
            self.process.stdin.write(data + sentinel)
            self.process.stdin.flush()
        except OSError:
            pass
        collected: list[bytes] = []
        while True:
            try:
                line = self._lines.get(timeout=timeout)
            except queue.Empty:
                collected.append(b"<<timeout>>")
                self.process.kill()
                return collected
            if line is None:
                collected.append(b"<<exit %d>>" % self.process.wait(30))
                return collected
            if needle in line:
                return collected
            collected.append(line)

    def close(self) -> int:
        try:
            self.process.stdin.close()
        except OSError:
            pass
        try:
            code = self.process.wait(30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = self.process.wait(30)
        # 읽는 스레드가 끝까지 읽은 뒤에 파이프를 닫는다.
        for reader in self._readers:
            reader.join(10)
        for stream in (self.process.stdout, self.process.stderr):
            try:
                stream.close()
            except OSError:
                pass
        return code


def run_to_exit(
    implementation: str,
    args,
    env: dict[str, str],
    cwd: Path,
    stdin: bytes = b"",
    timeout: float = 60,
) -> dict:
    """Host를 띄워 stdin을 다 넣고 끝날 때까지 기다린다. 종료 코드와 stdout을 돌려준다."""

    try:
        completed = subprocess.run(
            command(implementation) + [str(item) for item in args],
            input=stdin,
            capture_output=True,
            env=env,
            cwd=str(cwd),
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return {"exit": "timeout", "stdout": b""}
    return {"exit": completed.returncode, "stdout": completed.stdout}


class Runner:
    """입력 묶음을 실행하며 기록을 모은다."""

    def __init__(
        self,
        implementation: str,
        work: Path,
        runtimes: dict[str, FakeRuntime],
        extras: dict | None = None,
    ):
        self.implementation = implementation
        self.work = work
        self.runtimes = runtimes
        # 요청을 기록하지 않는 보조 자원(듣지 않는 포트 등).
        self.extras = extras or {}
        self.records: dict[str, object] = {}
        self._hosts: list[HostProcess] = []

    # 준비 ---------------------------------------------------------------------------------

    def fresh_dir(self, name: str) -> Path:
        """같은 이름의 폴더를 비워서 다시 만든다. 경로가 같아야 오류 문장까지 비교된다."""

        path = self.work / name
        if path.exists():
            shutil.rmtree(path)
        path.mkdir(parents=True)
        return path

    def reset_runtimes(self) -> None:
        for runtime in self.runtimes.values():
            runtime.reset()

    def host(self, args, cwd: Path | None = None, **env: str) -> HostProcess:
        process = HostProcess(
            self.implementation, args, base_env(**env), cwd or self.work
        )
        self._hosts.append(process)
        return process

    def close_hosts(self) -> None:
        hosts, self._hosts = self._hosts, []
        for process in hosts:
            process.close()

    # 기록 ---------------------------------------------------------------------------------

    def record(self, case: str, value) -> None:
        if case in self.records:
            raise AssertionError(f"duplicate parity case id: {case}")
        self.records[case] = value

    def _seen(self) -> dict[str, int]:
        return {name: len(runtime.requests) for name, runtime in self.runtimes.items()}

    def _since(self, before: dict[str, int]) -> dict[str, list]:
        received = {}
        for name, runtime in self.runtimes.items():
            fresh = runtime.requests[before[name] :]
            if fresh:
                received[name] = [comparable_request(item) for item in fresh]
        return received

    def exchange(self, case: str, process: HostProcess, data: bytes, timeout: float = 60):
        """입력 하나를 넣고 stdout 줄과 그동안 Runtime들이 받은 요청을 기록한다."""

        before = self._seen()
        lines = process.exchange(data, timeout)
        value = {"stdout": lines, "requests": self._since(before)}
        self.record(case, value)
        return value

    def run_to_exit(self, case: str, args, stdin: bytes = b"", cwd: Path | None = None, **env: str):
        before = self._seen()
        value = run_to_exit(
            self.implementation, args, base_env(**env), cwd or self.work, stdin
        )
        value["requests"] = self._since(before)
        self.record(case, value)
        return value


def stdout_of(record: dict) -> bytes:
    """기록 하나에서 Host가 stdout에 쓴 바이트 전부."""

    written = record.get("stdout", b"")
    return written if isinstance(written, bytes) else b"".join(written)


# Windows가 지어 주는 오류 문장은 표시 언어에 따라 다르다. 번호까지만 견준다.
_OS_MESSAGE = re.compile(r"""(\[WinError \d+\] )[^>"':]*""")
# 이보다 긴 기록은 굳혀 둔 답 파일에 길이와 SHA-256만 적는다(가장 긴 두 입력이 수 MB다).
_LONG_RECORD = 20000


def frozen(records: dict, work: Path) -> dict[str, str]:
    """기록을 입력마다 한 줄 글자로 바꾼다.

    실행할 때마다 달라지는 작업 폴더 경로는 `<WORK>`로 적는다. 구분자 `\\`가 몇 겹으로 적혔든,
    `/`로 적혔든 같은 경로로 본다. 포트는 `collect`가 정해진 번호를 쓰므로 그대로 둔다.
    """

    if not str(work).isascii():
        raise ValueError("the work folder path must be ASCII to compare with the frozen answers; set TEMP to an ASCII path")
    pattern = re.compile(
        r"[\\/]+".join(re.escape(part.rstrip("\\/")) for part in work.parts), re.IGNORECASE
    )
    result: dict[str, str] = {}
    for case, value in records.items():
        text = _OS_MESSAGE.sub(r"\1<OS message>", pattern.sub("<WORK>", repr(value)))
        if len(text) > _LONG_RECORD:
            digest = hashlib.sha256(text.encode("utf-8")).hexdigest()
            text = f"<{len(text)} characters, sha256 {digest}>"
        result[case] = text
    return result


def differences(reference: dict, candidate: dict, limit: int = 400) -> list[str]:
    """굳혀 둔 답(reference)과 이번 기록(candidate)에서 다른 항목을 사람이 읽을 수 있는 줄로 돌려준다."""

    found: list[str] = []
    for case in reference:
        if case not in candidate:
            found.append(f"{case}: this run has no record")
            continue
        if reference[case] != candidate[case]:
            found.append(
                f"{case}\n    expected: {str(reference[case])[:limit]}\n    actual  : {str(candidate[case])[:limit]}"
            )
    for case in candidate:
        if case not in reference:
            found.append(f"{case}: the frozen answers have no record")
    return found
