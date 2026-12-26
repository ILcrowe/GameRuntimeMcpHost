"""테스트용 자체 서명 인증서를 표준 라이브러리만으로 만든다.

테스트 전용이다. 여기서 만든 키는 127.0.0.1에서 듣는 가짜 Runtime에만 쓰고 저장소에 두지 않는다.
서명과 키 생성은 속도와 부채널을 고려하지 않았으므로 다른 용도로 쓰지 않는다.
"""

from __future__ import annotations

import base64
import functools
import hashlib
import secrets
from dataclasses import dataclass

_OID_RSA = bytes.fromhex("06092a864886f70d010101")
_OID_SHA256_RSA = bytes.fromhex("06092a864886f70d01010b")
_OID_EC_PUBLIC_KEY = bytes.fromhex("06072a8648ce3d0201")
_OID_P256 = bytes.fromhex("06082a8648ce3d030107")
_OID_ECDSA_SHA256 = bytes.fromhex("06082a8648ce3d040302")
_OID_COMMON_NAME = bytes.fromhex("0603550403")
_NULL = b"\x05\x00"
_SHA256_DIGEST_INFO = bytes.fromhex("3031300d060960864801650304020105000420")

_P = 0xFFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF
_A = _P - 3
_B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
_G = (
    0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
    0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5,
)
_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551

_SMALL_PRIMES = [
    value for value in range(3, 2000, 2) if all(value % factor for factor in range(3, int(value**0.5) + 1, 2))
]


@dataclass(frozen=True)
class Identity:
    """가짜 Runtime 하나가 쓰는 인증서와 개인 키."""

    certificate_der: bytes
    certificate_pem: str
    private_key_pem: str

    @property
    def fingerprint(self) -> str:
        """Session Descriptor의 `tlsCertificateSha256`에 적는 값."""

        return hashlib.sha256(self.certificate_der).hexdigest()


def _length(size: int) -> bytes:
    if size < 0x80:
        return bytes([size])
    body = size.to_bytes((size.bit_length() + 7) // 8, "big")
    return bytes([0x80 | len(body)]) + body


def _tlv(tag: int, body: bytes) -> bytes:
    return bytes([tag]) + _length(len(body)) + body


def _sequence(*parts: bytes) -> bytes:
    return _tlv(0x30, b"".join(parts))


def _integer(value: int) -> bytes:
    # 맨 위 비트가 서면 음수로 읽히므로 0 바이트 하나를 앞에 둔다.
    return _tlv(0x02, value.to_bytes(value.bit_length() // 8 + 1, "big"))


def _bit_string(body: bytes) -> bytes:
    return _tlv(0x03, b"\x00" + body)


def _pem(label: str, der: bytes) -> str:
    text = base64.b64encode(der).decode("ascii")
    lines = [text[at : at + 64] for at in range(0, len(text), 64)]
    return f"-----BEGIN {label}-----\n" + "\n".join(lines) + f"\n-----END {label}-----\n"


def _name(common_name: str) -> bytes:
    attribute = _sequence(_OID_COMMON_NAME, _tlv(0x0C, common_name.encode("utf-8")))
    return _sequence(_tlv(0x31, attribute))


def _certificate(public_key_info: bytes, signature_algorithm: bytes, sign, *, common_name: str, expired: bool) -> bytes:
    # Host는 지문만 보므로 유효기간은 확인 대상이 아니다. `expired`는 그 점을 시험할 때 쓴다.
    validity = ("200101000000Z", "200102000000Z") if expired else ("200101000000Z", "491231235959Z")
    to_be_signed = _sequence(
        _tlv(0xA0, _integer(2)),
        _integer(secrets.randbits(63) + 1),
        signature_algorithm,
        _name(common_name),
        _sequence(*(_tlv(0x17, moment.encode("ascii")) for moment in validity)),
        _name(common_name),
        public_key_info,
    )
    return _sequence(to_be_signed, signature_algorithm, _bit_string(sign(to_be_signed)))


def _is_probable_prime(candidate: int) -> bool:
    for prime in _SMALL_PRIMES:
        if candidate % prime == 0:
            return candidate == prime
    odd, twos = candidate - 1, 0
    while odd % 2 == 0:
        odd //= 2
        twos += 1
    for _ in range(24):
        value = pow(secrets.randbelow(candidate - 3) + 2, odd, candidate)
        if value in (1, candidate - 1):
            continue
        for _ in range(twos - 1):
            value = pow(value, 2, candidate)
            if value == candidate - 1:
                break
        else:
            return False
    return True


def _prime(bits: int, exponent: int) -> int:
    while True:
        # 위 두 비트를 세워 두 소수의 곱이 정확히 2 * bits 비트가 되게 한다.
        candidate = secrets.randbits(bits) | (0b11 << (bits - 2)) | 1
        if (candidate - 1) % exponent and _is_probable_prime(candidate):
            return candidate


def rsa_identity(*, common_name: str = "game-runtime-mcp-test", expired: bool = False) -> Identity:
    """RSA 2048 키로 서명한 인증서를 만든다."""

    exponent = 65537
    first = _prime(1024, exponent)
    second = _prime(1024, exponent)
    while second == first:
        second = _prime(1024, exponent)
    modulus = first * second
    private = pow(exponent, -1, (first - 1) * (second - 1))
    size = (modulus.bit_length() + 7) // 8

    def sign(message: bytes) -> bytes:
        digest = _SHA256_DIGEST_INFO + hashlib.sha256(message).digest()
        padded = b"\x00\x01" + b"\xff" * (size - len(digest) - 3) + b"\x00" + digest
        return pow(int.from_bytes(padded, "big"), private, modulus).to_bytes(size, "big")

    algorithm = _sequence(_OID_SHA256_RSA, _NULL)
    public_key_info = _sequence(
        _sequence(_OID_RSA, _NULL),
        _bit_string(_sequence(_integer(modulus), _integer(exponent))),
    )
    certificate = _certificate(public_key_info, algorithm, sign, common_name=common_name, expired=expired)
    key = _sequence(
        _integer(0),
        _integer(modulus),
        _integer(exponent),
        _integer(private),
        _integer(first),
        _integer(second),
        _integer(private % (first - 1)),
        _integer(private % (second - 1)),
        _integer(pow(second, -1, first)),
    )
    return Identity(certificate, _pem("CERTIFICATE", certificate), _pem("RSA PRIVATE KEY", key))


def _add(left, right):
    if left is None:
        return right
    if right is None:
        return left
    (x1, y1), (x2, y2) = left, right
    if x1 == x2:
        if (y1 + y2) % _P == 0:
            return None
        slope = (3 * x1 * x1 + _A) * pow(2 * y1, -1, _P) % _P
    else:
        slope = (y2 - y1) * pow(x2 - x1, -1, _P) % _P
    x3 = (slope * slope - x1 - x2) % _P
    return x3, (slope * (x1 - x3) - y1) % _P


def _multiply(scalar: int, point):
    result = None
    while scalar:
        if scalar & 1:
            result = _add(result, point)
        point = _add(point, point)
        scalar >>= 1
    return result


def ec_identity(*, common_name: str = "game-runtime-mcp-test", expired: bool = False) -> Identity:
    """P-256 키로 서명한 인증서를 만든다."""

    private = secrets.randbelow(_N - 1) + 1
    x, y = _multiply(private, _G)
    point = b"\x04" + x.to_bytes(32, "big") + y.to_bytes(32, "big")

    def sign(message: bytes) -> bytes:
        digest = int.from_bytes(hashlib.sha256(message).digest(), "big")
        while True:
            nonce = secrets.randbelow(_N - 1) + 1
            r = _multiply(nonce, _G)[0] % _N
            s = pow(nonce, -1, _N) * (digest + r * private) % _N
            if r and s:
                return _sequence(_integer(r), _integer(s))

    algorithm = _sequence(_OID_ECDSA_SHA256)
    public_key_info = _sequence(_sequence(_OID_EC_PUBLIC_KEY, _OID_P256), _bit_string(point))
    certificate = _certificate(public_key_info, algorithm, sign, common_name=common_name, expired=expired)
    key = _sequence(
        _integer(1),
        _tlv(0x04, private.to_bytes(32, "big")),
        _tlv(0xA0, _OID_P256),
        _tlv(0xA1, _bit_string(point)),
    )
    return Identity(certificate, _pem("CERTIFICATE", certificate), _pem("EC PRIVATE KEY", key))


@functools.lru_cache(maxsize=None)
def shared(kind: str, slot: str = "first") -> Identity:
    """같은 프로세스 안에서 다시 쓰는 인증서. `kind`는 `rsa`·`ec`, `slot`은 서로 다른 인증서를 가르는 이름이다.

    RSA 키는 만드는 데 수백 밀리초가 걸리므로 테스트마다 새로 만들지 않는다.
    """

    if kind == "rsa":
        return rsa_identity(expired=slot == "expired")
    if kind == "ec":
        return ec_identity(expired=slot == "expired")
    raise ValueError(f"unknown identity kind: {kind}")
