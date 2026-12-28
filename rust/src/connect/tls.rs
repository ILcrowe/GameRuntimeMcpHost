//! Runtime Adapter와의 TLS 연결. 외부 crate 없이 Windows의 SChannel(SSPI)을 직접 부른다.
//!
//! Python Host의 `_tls_context`·`_secure_socket`·`_RuntimeTlsSocket`과 같은 일을 한다.
//! TLS 1.2에서 ECDHE 키 교환과 AES-GCM 조합만 받고, 서버 이름(SNI)은 보내지 않으며, 재협상하지 않는다.
//! 인증 기관·이름·유효기간은 보지 않고, 받은 인증서(DER)의 SHA-256이 Session Descriptor의 지문과 같은지만 본다.
//! 실패는 SChannel의 오류 번호 대신 Python Host와 같은 고정 문장으로 낸다.

use std::ffi::c_void;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use crate::connect::http::{SocketError, TIMEOUT};
use crate::pycompat::pystr::PyStr;

/// Python Host와 같은 글자다.
pub const HANDSHAKE_MESSAGE: &str = "Runtime endpoint TLS handshake failed.";
pub const CERTIFICATE_MESSAGE: &str = "Runtime endpoint certificate does not match tlsCertificateSha256.";
pub const CONNECTION_MESSAGE: &str = "Runtime endpoint TLS connection failed.";

/// 받는 조합: TLS 1.2의 ECDHE + AES-GCM 네 가지(OpenSSL의 `ECDHE+AESGCM`).
const ALLOWED_SUITES: [u32; 4] = [0xC02B, 0xC02C, 0xC02F, 0xC030];
/// TLS 레코드 머리의 길이와, 머리에 적히는 TLS 1.2의 판.
const RECORD_HEADER: usize = 5;
const TLS_1_2: [u8; 2] = [3, 3];
/// 레코드 본문 길이의 한도. OpenSSL이 본문을 읽기 전에 거절하는 값(16384 + 320)과 같다.
const MAX_RECORD_BODY: usize = 16384 + 320;
/// TLS 연결을 맺는 동안 풀지 못한 채 쌓아 두는 바이트의 한도.
const MAX_PENDING_HANDSHAKE: usize = 64 * 1024;
/// TLS 연결을 맺는 동안 SChannel이 일을 진행하는 횟수의 한도. 정상 연결은 몇 번이면 끝난다.
const MAX_HANDSHAKE_STEPS: usize = 64;

const SECPKG_CRED_OUTBOUND: u32 = 2;
const SCH_CREDENTIALS_VERSION: u32 = 5;
const SP_PROT_TLS1_2_CLIENT: u32 = 0x0000_0800;
const SCH_CRED_MANUAL_CRED_VALIDATION: u32 = 0x0000_0008;
const SCH_CRED_NO_DEFAULT_CREDS: u32 = 0x0000_0010;
const SCH_USE_STRONG_CRYPTO: u32 = 0x0040_0000;
/// `eTlsAlgorithmUsage`.
const USAGE_KEY_EXCHANGE: u32 = 0;
const USAGE_CIPHER: u32 = 2;

/// 순서 확인, 암호화, 넘겨준 자격만 사용, 출력 버퍼는 SChannel이 잡음, 스트림 방식, 인증서 확인은 직접.
const CONTEXT_REQUIREMENTS: u32 = 0x0000_0004 | 0x0000_0008 | 0x0000_0010 | 0x0000_0080 | 0x0000_0100 | 0x0000_4000 | 0x0000_8000 | 0x0008_0000;

const SECBUFFER_VERSION: u32 = 0;
const SECBUFFER_EMPTY: u32 = 0;
const SECBUFFER_DATA: u32 = 1;
const SECBUFFER_TOKEN: u32 = 2;
const SECBUFFER_EXTRA: u32 = 5;
const SECBUFFER_STREAM_TRAILER: u32 = 6;
const SECBUFFER_STREAM_HEADER: u32 = 7;

const SEC_E_OK: i32 = 0;
const SEC_I_CONTINUE_NEEDED: i32 = 0x0009_0312;
const SEC_I_CONTEXT_EXPIRED: i32 = 0x0009_0317;
const SEC_I_INCOMPLETE_CREDENTIALS: i32 = 0x0009_0320;
const SEC_E_INCOMPLETE_MESSAGE: i32 = 0x8009_0318_u32 as i32;

const SECPKG_ATTR_STREAM_SIZES: u32 = 4;
const SECPKG_ATTR_REMOTE_CERT_CONTEXT: u32 = 0x53;
const SECPKG_ATTR_CIPHER_INFO: u32 = 0x64;

/// Windows가 정해 둔 SHA-256 가짜 핸들(`BCRYPT_SHA256_ALG_HANDLE`).
const BCRYPT_SHA256_ALG_HANDLE: usize = 0x41;

// 아래 구조체는 Windows SDK의 것과 같은 배치다. SChannel이 읽거나 채우는 칸이라 여기서 읽지 않는 것이 있다.

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SecHandle {
    lower: usize,
    upper: usize,
}

#[repr(C)]
struct SecBuffer {
    size: u32,
    kind: u32,
    data: *mut c_void,
}

impl SecBuffer {
    fn empty() -> SecBuffer {
        SecBuffer { size: 0, kind: SECBUFFER_EMPTY, data: null_mut() }
    }

    /// `bytes`를 가리키는 버퍼. 돌려준 값은 그 메모리가 살아 있는 동안에만 SChannel에 넘긴다.
    fn over(kind: u32, bytes: &mut [u8]) -> SecBuffer {
        SecBuffer { size: bytes.len() as u32, kind, data: bytes.as_mut_ptr() as *mut c_void }
    }
}

#[repr(C)]
#[allow(dead_code)]
struct SecBufferDesc {
    version: u32,
    count: u32,
    buffers: *mut SecBuffer,
}

impl SecBufferDesc {
    fn over(buffers: &mut [SecBuffer]) -> SecBufferDesc {
        SecBufferDesc { version: SECBUFFER_VERSION, count: buffers.len() as u32, buffers: buffers.as_mut_ptr() }
    }
}

#[repr(C)]
#[allow(dead_code)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
#[allow(dead_code)]
struct CryptoSettings {
    usage: u32,
    algorithm: UnicodeString,
    chaining_mode_count: u32,
    chaining_modes: *mut UnicodeString,
    minimum_bit_length: u32,
    maximum_bit_length: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct TlsParameters {
    alpn_count: u32,
    alpn_ids: *mut UnicodeString,
    disabled_protocols: u32,
    disabled_crypto_count: u32,
    disabled_crypto: *mut CryptoSettings,
    flags: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct SchCredentials {
    version: u32,
    credential_format: u32,
    credential_count: u32,
    credentials: *const c_void,
    root_store: *mut c_void,
    mapper_count: u32,
    mappers: *const c_void,
    session_lifespan: u32,
    flags: u32,
    tls_parameter_count: u32,
    tls_parameters: *mut TlsParameters,
}

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)]
struct StreamSizes {
    header: u32,
    trailer: u32,
    maximum_message: u32,
    buffers: u32,
    block_size: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct CertContext {
    encoding: u32,
    encoded: *const u8,
    encoded_size: u32,
    info: *const c_void,
    store: *mut c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct CipherInfo {
    version: u32,
    protocol: u32,
    cipher_suite: u32,
    base_cipher_suite: u32,
    cipher_suite_name: [u16; 64],
    cipher_name: [u16; 64],
    cipher_length: u32,
    cipher_block_length: u32,
    hash_name: [u16; 64],
    hash_length: u32,
    exchange_name: [u16; 64],
    minimum_exchange_length: u32,
    maximum_exchange_length: u32,
    certificate_name: [u16; 64],
    key_type: u32,
}

#[link(name = "secur32")]
extern "system" {
    fn AcquireCredentialsHandleW(
        principal: *const u16,
        package: *const u16,
        credential_use: u32,
        logon_id: *const c_void,
        auth_data: *const c_void,
        get_key_fn: *const c_void,
        get_key_argument: *const c_void,
        credential: *mut SecHandle,
        expiry: *mut i64,
    ) -> i32;
    fn FreeCredentialsHandle(credential: *mut SecHandle) -> i32;
    fn InitializeSecurityContextW(
        credential: *mut SecHandle,
        context: *mut SecHandle,
        target_name: *const u16,
        context_requirements: u32,
        reserved1: u32,
        target_data_representation: u32,
        input: *mut SecBufferDesc,
        reserved2: u32,
        new_context: *mut SecHandle,
        output: *mut SecBufferDesc,
        context_attributes: *mut u32,
        expiry: *mut i64,
    ) -> i32;
    fn DeleteSecurityContext(context: *mut SecHandle) -> i32;
    fn FreeContextBuffer(buffer: *mut c_void) -> i32;
    fn QueryContextAttributesW(context: *mut SecHandle, attribute: u32, buffer: *mut c_void) -> i32;
    fn EncryptMessage(context: *mut SecHandle, quality: u32, message: *mut SecBufferDesc, sequence: u32) -> i32;
    fn DecryptMessage(context: *mut SecHandle, message: *mut SecBufferDesc, sequence: u32, quality: *mut u32) -> i32;
}

#[link(name = "crypt32")]
extern "system" {
    fn CertFreeCertificateContext(context: *const CertContext) -> i32;
}

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptHash(
        algorithm: *mut c_void,
        secret: *const u8,
        secret_size: u32,
        input: *const u8,
        input_size: u32,
        output: *mut u8,
        output_size: u32,
    ) -> i32;
}

fn timed_out() -> SocketError {
    SocketError { message: PyStr::from("timed out"), refused: false }
}

/// 요청을 한 바이트도 보내기 전의 실패(Python Host의 `_TlsRejected`).
fn rejected(message: &str) -> SocketError {
    SocketError { message: PyStr::from(message), refused: true }
}

/// TLS가 맺어진 뒤의 실패.
fn broken() -> SocketError {
    SocketError { message: PyStr::from(CONNECTION_MESSAGE), refused: false }
}

fn is_timeout(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

/// 제한 시간까지 남은 시간. 다 썼으면 `None`이다.
fn remaining(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

/// 0으로 끝나는 UTF-16 글자.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `wide`가 만든 글자를 가리키는 `UNICODE_STRING`. 길이는 끝의 0을 뺀 바이트 수다.
fn unicode(text: &mut [u16]) -> UnicodeString {
    let bytes = ((text.len() - 1) * 2) as u16;
    UnicodeString { length: bytes, maximum_length: bytes + 2, buffer: text.as_mut_ptr() }
}

pub(crate) fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut digest = [0u8; 32];
    // SAFETY: 입력과 출력은 넘긴 길이만큼 유효한 메모리다. 알고리즘 핸들은 Windows가 정해 둔 가짜 핸들이다.
    let status = unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE as *mut c_void, null(), 0, data.as_ptr(), data.len() as u32, digest.as_mut_ptr(), digest.len() as u32)
    };
    (status == 0).then_some(digest)
}

/// TLS 1.2만 쓰고 AES-CBC·RSA 키 교환·DH 키 교환·3DES를 끈 자격을 얻는다.
/// 남는 조합이 ECDHE + AES-GCM이다. 연결마다 새로 얻으므로 앞선 연결의 TLS 세션을 이어 쓰지 않는다.
fn acquire_credential() -> Option<SecHandle> {
    let package = wide("Microsoft Unified Security Protocol Provider");
    let (mut aes, mut cbc, mut rsa, mut dh, mut triple_des) = (wide("AES"), wide("ChainingModeCBC"), wide("RSA"), wide("DH"), wide("3DES"));
    let mut cbc_only = [unicode(&mut cbc)];
    let whole = |usage: u32, algorithm: &mut [u16]| CryptoSettings {
        usage,
        algorithm: unicode(algorithm),
        chaining_mode_count: 0,
        chaining_modes: null_mut(),
        minimum_bit_length: 0,
        maximum_bit_length: 0,
    };
    let mut disabled = [
        CryptoSettings {
            usage: USAGE_CIPHER,
            algorithm: unicode(&mut aes),
            chaining_mode_count: cbc_only.len() as u32,
            chaining_modes: cbc_only.as_mut_ptr(),
            minimum_bit_length: 0,
            maximum_bit_length: 0,
        },
        whole(USAGE_KEY_EXCHANGE, &mut rsa),
        whole(USAGE_KEY_EXCHANGE, &mut dh),
        whole(USAGE_CIPHER, &mut triple_des),
    ];
    let mut parameters = TlsParameters {
        alpn_count: 0,
        alpn_ids: null_mut(),
        disabled_protocols: !SP_PROT_TLS1_2_CLIENT,
        disabled_crypto_count: disabled.len() as u32,
        disabled_crypto: disabled.as_mut_ptr(),
        flags: 0,
    };
    let settings = SchCredentials {
        version: SCH_CREDENTIALS_VERSION,
        credential_format: 0,
        credential_count: 0,
        credentials: null(),
        root_store: null_mut(),
        mapper_count: 0,
        mappers: null(),
        session_lifespan: 0,
        flags: SCH_CRED_MANUAL_CRED_VALIDATION | SCH_CRED_NO_DEFAULT_CREDS | SCH_USE_STRONG_CRYPTO,
        tls_parameter_count: 1,
        tls_parameters: &mut parameters,
    };
    let mut credential = SecHandle::default();
    let mut expiry = 0i64;
    // SAFETY: package는 0으로 끝나는 UTF-16이다. settings와 그것이 가리키는 값들(parameters, disabled, 글자들)은
    // 이 호출이 끝날 때까지 살아 있고, SChannel은 호출 안에서 설정을 복사한다. 나머지 포인터는 쓰지 않는 인자다.
    let status = unsafe {
        AcquireCredentialsHandleW(
            null(),
            package.as_ptr(),
            SECPKG_CRED_OUTBOUND,
            null(),
            &settings as *const SchCredentials as *const c_void,
            null(),
            null(),
            &mut credential,
            &mut expiry,
        )
    };
    (status == SEC_E_OK).then_some(credential)
}

/// `pending` 맨 앞 레코드의 전체 길이. 레코드가 덜 왔으면 `None`이다.
/// OpenSSL은 레코드 머리의 판과 길이를 본문보다 먼저 보고 거절한다. 같은 자리에서 끝나도록 SChannel에 넘기기 전에 본다.
fn record_span(pending: &[u8]) -> Result<Option<usize>, SocketError> {
    if pending.len() < RECORD_HEADER {
        return Ok(None);
    }
    let length = usize::from(u16::from_be_bytes([pending[3], pending[4]]));
    if pending[1..3] != TLS_1_2 || length > MAX_RECORD_BODY {
        return Err(broken());
    }
    let total = RECORD_HEADER + length;
    Ok((pending.len() >= total).then_some(total))
}

/// TLS가 맺어지고 상대의 인증서 지문까지 확인된 연결.
pub struct TlsStream {
    stream: TcpStream,
    credential: SecHandle,
    context: Option<SecHandle>,
    sizes: StreamSizes,
    /// 소켓에서 읽었지만 아직 풀지 않은 바이트.
    incoming: Vec<u8>,
    /// 풀었지만 아직 내주지 않은 바이트.
    plain: Vec<u8>,
    plain_at: usize,
    ended: bool,
}

impl Drop for TlsStream {
    fn drop(&mut self) {
        // SAFETY: 두 핸들은 이 값이 얻은 것이고 여기서 한 번만 놓는다.
        unsafe {
            if let Some(mut context) = self.context.take() {
                DeleteSecurityContext(&mut context);
            }
            FreeCredentialsHandle(&mut self.credential);
        }
    }
}

impl TlsStream {
    /// 연결된 소켓 위에서 TLS를 맺고, 받은 인증서의 지문이 `pin`과 같을 때만 돌려준다(`_secure_socket`).
    /// 실패하면 소켓은 닫힌다. 이 함수가 돌아오기 전에는 토큰과 명령이 한 바이트도 나가지 않는다.
    pub fn connect(stream: TcpStream, pin: &[u8; 32]) -> Result<TlsStream, SocketError> {
        let deadline = Instant::now() + TIMEOUT;
        let credential = acquire_credential().ok_or_else(|| rejected(HANDSHAKE_MESSAGE))?;
        let mut tls = TlsStream {
            stream,
            credential,
            context: None,
            sizes: StreamSizes::default(),
            incoming: Vec::new(),
            plain: Vec::new(),
            plain_at: 0,
            ended: false,
        };
        tls.handshake(deadline)?;
        tls.inspect(pin)?;
        Ok(tls)
    }

    /// 소켓에 모두 쓴다. 제한 시간이 지났으면 `TimedOut` 오류다.
    fn write_all(&mut self, bytes: &[u8], deadline: Instant) -> std::io::Result<()> {
        let Some(left) = remaining(deadline) else { return Err(ErrorKind::TimedOut.into()) };
        self.stream.set_write_timeout(Some(left))?;
        self.stream.write_all(bytes)
    }

    /// 소켓에서 읽어 `incoming`에 붙인다. 0이면 상대가 닫았다. 제한 시간이 지났으면 `TimedOut` 오류다.
    fn read_more(&mut self, deadline: Instant) -> std::io::Result<usize> {
        let Some(left) = remaining(deadline) else { return Err(ErrorKind::TimedOut.into()) };
        self.stream.set_read_timeout(Some(left))?;
        let mut chunk = [0u8; 16384];
        let count = self.stream.read(&mut chunk)?;
        self.incoming.extend_from_slice(&chunk[..count]);
        Ok(count)
    }

    /// TLS 연결을 맺는다. 제한 시간은 전체에 하나다(Python의 `do_handshake`와 같다).
    fn handshake(&mut self, deadline: Instant) -> Result<(), SocketError> {
        let mut need_read = false;
        let mut steps = 0;
        loop {
            if need_read {
                match self.read_more(deadline) {
                    Ok(0) => return Err(rejected(HANDSHAKE_MESSAGE)),
                    Ok(_) => {}
                    Err(error) if is_timeout(&error) => return Err(timed_out()),
                    Err(_) => return Err(rejected(HANDSHAKE_MESSAGE)),
                }
            }

            let first = self.context.is_none();
            let mut context = self.context.unwrap_or_default();
            let context_pointer: *mut SecHandle = &mut context;
            let mut input = [SecBuffer::over(SECBUFFER_TOKEN, &mut self.incoming), SecBuffer::empty()];
            let mut input_description = SecBufferDesc::over(&mut input);
            let mut output = [SecBuffer { size: 0, kind: SECBUFFER_TOKEN, data: null_mut() }];
            let mut output_description = SecBufferDesc::over(&mut output);
            let mut attributes = 0u32;
            let mut expiry = 0i64;
            // SAFETY: 버퍼 서술은 모두 이 호출 동안 살아 있는 지역 값을 가리키고, 입력 버퍼는 self.incoming의 유효한 범위다.
            // 첫 호출에는 문맥과 입력이 없다. 서버 이름을 넘기지 않으므로 SNI는 나가지 않는다.
            let status = unsafe {
                InitializeSecurityContextW(
                    &mut self.credential,
                    if first { null_mut() } else { context_pointer },
                    null(),
                    CONTEXT_REQUIREMENTS,
                    0,
                    0,
                    if first { null_mut() } else { &mut input_description },
                    0,
                    context_pointer,
                    &mut output_description,
                    &mut attributes,
                    &mut expiry,
                )
            };
            let progressed = status == SEC_E_OK || status == SEC_I_CONTINUE_NEEDED;
            if (!first || progressed) && (context.lower != 0 || context.upper != 0) {
                self.context = Some(context);
            }

            // 보낼 것이 있으면 보내고, SChannel이 잡은 버퍼를 놓는다.
            let token = output[0].data;
            let mut written = Ok(());
            if !token.is_null() {
                if progressed && output[0].size > 0 {
                    // SAFETY: SChannel이 잡아 준 버퍼이고 길이는 SChannel이 적은 값이다.
                    let bytes = unsafe { std::slice::from_raw_parts(token as *const u8, output[0].size as usize) };
                    written = self.write_all(bytes, deadline);
                }
                // SAFETY: SChannel이 잡아 준 버퍼는 이 함수로 한 번 놓는다.
                unsafe { FreeContextBuffer(token) };
            }
            match written {
                Ok(()) => {}
                Err(error) if is_timeout(&error) => return Err(timed_out()),
                Err(_) => return Err(rejected(HANDSHAKE_MESSAGE)),
            }

            if status == SEC_E_INCOMPLETE_MESSAGE {
                // 레코드가 덜 왔다. 받은 것은 그대로 두고 더 읽는다.
                if self.incoming.len() > MAX_PENDING_HANDSHAKE {
                    return Err(rejected(HANDSHAKE_MESSAGE));
                }
                need_read = true;
                continue;
            }
            steps += 1;
            if steps > MAX_HANDSHAKE_STEPS {
                return Err(rejected(HANDSHAKE_MESSAGE));
            }
            if status == SEC_I_INCOMPLETE_CREDENTIALS {
                // 서버가 클라이언트 인증서를 요청했다. 이때 입력은 쓰이지 않았으므로 그대로 두고 다시 부른다.
                // 내줄 인증서가 없으므로 인증서 없이 이어 간다.
                need_read = false;
                continue;
            }
            if !first {
                // 쓰고 남긴 바이트(다음 레코드의 앞부분)만 남긴다.
                let extra = if input[1].kind == SECBUFFER_EXTRA { input[1].size as usize } else { 0 };
                let used = self.incoming.len().saturating_sub(extra);
                self.incoming.drain(..used);
            }
            match status {
                SEC_E_OK => return Ok(()),
                SEC_I_CONTINUE_NEEDED => need_read = self.incoming.is_empty(),
                _ => return Err(rejected(HANDSHAKE_MESSAGE)),
            }
        }
    }

    /// 맺어진 연결이 받는 조합인지 보고, 받은 인증서의 지문을 `pin`과 견준다.
    fn inspect(&mut self, pin: &[u8; 32]) -> Result<(), SocketError> {
        let Some(mut context) = self.context else { return Err(rejected(HANDSHAKE_MESSAGE)) };
        // SAFETY: 받는 구조체는 이 속성이 채우는 배치 그대로다.
        let status = unsafe {
            QueryContextAttributesW(&mut context, SECPKG_ATTR_STREAM_SIZES, &mut self.sizes as *mut StreamSizes as *mut c_void)
        };
        if status != SEC_E_OK || self.sizes.maximum_message == 0 {
            return Err(rejected(HANDSHAKE_MESSAGE));
        }
        // SAFETY: CipherInfo는 정수와 UTF-16 배열뿐이라 0으로 채운 값이 유효하다.
        let mut cipher: CipherInfo = unsafe { std::mem::zeroed() };
        // SAFETY: 받는 구조체는 이 속성이 채우는 배치 그대로다.
        let status = unsafe {
            QueryContextAttributesW(&mut context, SECPKG_ATTR_CIPHER_INFO, &mut cipher as *mut CipherInfo as *mut c_void)
        };
        // 끄는 목록이 놓친 조합이 맺어졌더라도 여기서 거절한다.
        if status != SEC_E_OK || !ALLOWED_SUITES.contains(&cipher.cipher_suite) {
            return Err(rejected(HANDSHAKE_MESSAGE));
        }
        let mut certificate: *const CertContext = null();
        // SAFETY: 이 속성은 인증서 문맥을 가리키는 포인터 하나를 돌려준다.
        let status = unsafe {
            QueryContextAttributesW(
                &mut context,
                SECPKG_ATTR_REMOTE_CERT_CONTEXT,
                &mut certificate as *mut *const CertContext as *mut c_void,
            )
        };
        if status != SEC_E_OK || certificate.is_null() {
            return Err(rejected(CERTIFICATE_MESSAGE));
        }
        // SAFETY: certificate는 방금 받은 유효한 인증서 문맥이고, DER 바이트는 그 문맥을 놓기 전까지 유효하다.
        let digest = unsafe {
            let der = std::slice::from_raw_parts((*certificate).encoded, (*certificate).encoded_size as usize);
            let digest = sha256(der);
            CertFreeCertificateContext(certificate);
            digest
        };
        match digest {
            Some(digest) if digest == *pin => Ok(()),
            _ => Err(rejected(CERTIFICATE_MESSAGE)),
        }
    }

    /// 평문을 TLS 레코드로 감싸 모두 보낸다(`_RuntimeTlsSocket.sendall`). 제한 시간은 호출 하나에 하나다.
    pub fn send(&mut self, data: &[u8]) -> Result<(), SocketError> {
        let Some(mut context) = self.context else { return Err(broken()) };
        let deadline = Instant::now() + TIMEOUT;
        let (header, trailer) = (self.sizes.header as usize, self.sizes.trailer as usize);
        for piece in data.chunks(self.sizes.maximum_message as usize) {
            let mut record = vec![0u8; header + piece.len() + trailer];
            record[header..header + piece.len()].copy_from_slice(piece);
            let (head, rest) = record.split_at_mut(header);
            let (body, tail) = rest.split_at_mut(piece.len());
            let mut buffers = [
                SecBuffer::over(SECBUFFER_STREAM_HEADER, head),
                SecBuffer::over(SECBUFFER_DATA, body),
                SecBuffer::over(SECBUFFER_STREAM_TRAILER, tail),
                SecBuffer::empty(),
            ];
            let mut description = SecBufferDesc::over(&mut buffers);
            // SAFETY: 버퍼 서술은 이 호출 동안 살아 있는 record의 서로 겹치지 않는 세 구간을 가리킨다. SChannel은 그 자리에서 감싼다.
            let status = unsafe { EncryptMessage(&mut context, 0, &mut description, 0) };
            if status != SEC_E_OK {
                return Err(broken());
            }
            let total = buffers[0].size as usize + buffers[1].size as usize + buffers[2].size as usize;
            let Some(wrapped) = record.get(..total) else { return Err(broken()) };
            match self.write_all(wrapped, deadline) {
                Ok(()) => {}
                Err(error) if is_timeout(&error) => return Err(timed_out()),
                Err(_) => return Err(broken()),
            }
        }
        Ok(())
    }

    /// 풀린 바이트를 `out`에 담는다(`_RuntimeTlsSocket.recv_into`). 0이면 응답이 끝났다.
    /// 종료 알림이 왔든, 알림 없이 닫혔든, 강제로 끊겼든 응답이 거기서 끝난 것으로 본다.
    /// 풀리지 않는 레코드와 TLS 경고만 오류다. 제한 시간은 호출 하나에 하나다.
    pub fn receive(&mut self, out: &mut [u8]) -> Result<usize, SocketError> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if self.plain_at < self.plain.len() {
                let count = out.len().min(self.plain.len() - self.plain_at);
                out[..count].copy_from_slice(&self.plain[self.plain_at..self.plain_at + count]);
                self.plain_at += count;
                return Ok(count);
            }
            if self.ended {
                return Ok(0);
            }
            self.plain.clear();
            self.plain_at = 0;
            if self.unwrap_record()? {
                continue;
            }
            match self.read_more(deadline) {
                Ok(0) => self.ended = true,
                Ok(_) => {}
                Err(error) if is_timeout(&error) => return Err(timed_out()),
                // 상대가 연결을 강제로 끊었다. Python Host처럼 응답이 거기서 끝난 것으로 본다.
                Err(_) => self.ended = true,
            }
        }
    }

    /// `incoming` 맨 앞의 레코드 하나를 풀어 `plain`에 담는다. 레코드가 덜 왔으면 `false`다.
    fn unwrap_record(&mut self) -> Result<bool, SocketError> {
        let Some(total) = record_span(&self.incoming)? else { return Ok(false) };
        let Some(mut context) = self.context else { return Err(broken()) };
        let mut buffers =
            [SecBuffer::over(SECBUFFER_DATA, &mut self.incoming[..total]), SecBuffer::empty(), SecBuffer::empty(), SecBuffer::empty()];
        let mut description = SecBufferDesc::over(&mut buffers);
        // SAFETY: 버퍼 서술은 이 호출 동안 살아 있는 self.incoming의 레코드 하나를 가리킨다. SChannel은 그 자리에서 푼다.
        let status = unsafe { DecryptMessage(&mut context, &mut description, 0, null_mut()) };
        match status {
            SEC_E_OK => {
                let base = self.incoming.as_ptr() as usize;
                for buffer in &buffers {
                    if buffer.kind != SECBUFFER_DATA || buffer.size == 0 {
                        continue;
                    }
                    // 풀린 내용은 넘겨준 레코드 안에 있다. 그 밖을 가리키면 쓰지 않는다.
                    let offset = (buffer.data as usize).wrapping_sub(base);
                    let size = buffer.size as usize;
                    if buffer.data.is_null() || offset > total || size > total - offset {
                        return Err(broken());
                    }
                    self.plain.extend_from_slice(&self.incoming[offset..offset + size]);
                }
                self.incoming.drain(..total);
                Ok(true)
            }
            // 상대가 종료를 알렸다.
            SEC_I_CONTEXT_EXPIRED => {
                self.incoming.clear();
                self.ended = true;
                Ok(true)
            }
            // 풀리지 않는 레코드, TLS 경고, 재협상 요청은 모두 실패다. 재협상은 하지 않는다.
            _ => Err(broken()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn hashes_like_hashlib() {
        let hex: String = sha256(b"abc").unwrap().iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn finds_record_boundaries() {
        let span = |pending: &[u8]| record_span(pending).map_err(|error| error.message.to_string_lossy());
        let failed = || Err(CONNECTION_MESSAGE.to_string());
        assert_eq!(span(b""), Ok(None));
        assert_eq!(span(b"\x17\x03\x03\x00"), Ok(None));
        assert_eq!(span(b"\x17\x03\x03\x00\x02\xAA"), Ok(None));
        assert_eq!(span(b"\x17\x03\x03\x00\x02\xAA\xBB\xCC"), Ok(Some(7)));
        assert_eq!(span(b"\x15\x03\x03\x00\x00"), Ok(Some(5)));
        // 평문이나 다른 판의 레코드는 본문을 기다리지 않고 거절한다.
        assert_eq!(span(b"HTTP/1.1 200 OK\r\n\r\n"), failed());
        assert_eq!(span(b"\x17\x03\x01\x00\x02\xAA\xBB"), failed());
        assert_eq!(span(b"\x17\x03\x04\x00\x02\xAA\xBB"), failed());
        // 길이 한도: 16704까지는 기다리고 16705부터 거절한다.
        assert_eq!(span(b"\x17\x03\x03\x41\x40"), Ok(None));
        assert_eq!(span(b"\x17\x03\x03\x41\x41"), failed());
    }

    /// TLS를 하지 않는 서버에 붙어, 첫 인사(ClientHello)가 정한 대로 나가는지와 실패가 실행 전 거절로 나오는지 본다.
    #[test]
    fn offers_only_tls_1_2_with_ecdhe_and_aes_gcm() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut hello = [0u8; 4096];
            let count = stream.read(&mut hello).unwrap();
            stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").unwrap();
            hello[..count].to_vec()
        });
        let stream = TcpStream::connect(address).unwrap();
        let error = TlsStream::connect(stream, &[0; 32]).err().unwrap();
        assert_eq!(error.message.to_string_lossy(), HANDSHAKE_MESSAGE);
        assert!(error.refused);

        let hello = server.join().unwrap();
        let number = |at: usize| usize::from(u16::from_be_bytes([hello[at], hello[at + 1]]));
        // 레코드 머리(5)와 핸드셰이크 머리(4) 뒤에 client_version, random(32), session_id가 온다.
        assert_eq!((hello[0], hello[5]), (22, 1), "not a ClientHello");
        assert_eq!(hello[9..11], TLS_1_2);
        let mut at = 9 + 2 + 32;
        at += 1 + usize::from(hello[at]);
        let suites_end = at + 2 + number(at);
        let suites: Vec<u32> = (at + 2..suites_end).step_by(2).map(|at| number(at) as u32).collect();
        at = suites_end;
        at += 1 + usize::from(hello[at]);
        let extensions_end = at + 2 + number(at);
        at += 2;
        let mut extensions = Vec::new();
        while at < extensions_end {
            extensions.push(number(at));
            at += 4 + number(at + 2);
        }
        // 0x00FF는 조합이 아니라 재협상 보호 표시다.
        assert!(!suites.is_empty() && suites.iter().all(|suite| ALLOWED_SUITES.contains(suite) || *suite == 0x00FF), "suites {suites:x?}");
        // 서버 이름(0)과 supported_versions(43, TLS 1.3 제안)는 보내지 않는다.
        assert!(!extensions.contains(&0) && !extensions.contains(&43), "extensions {extensions:?}");
    }
}
