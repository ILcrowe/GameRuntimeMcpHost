//! AI 프로그램 쪽 실패를 게임에 알릴 코드로 가른다.
//!
//! 게임은 이 코드로 플레이어에게 무엇을 보여 줄지 정한다(로그인 안내, 다시 시도 등).
//! 가르는 기준은 오류 글에 든 낱말이다. AI 프로그램이 오류를 종류로 나눠 주지 않기 때문이다.

use crate::provider::Failure;

/// 게임에 보내는 메시지에 싣는 오류 글의 길이(글자). 끝쪽에 원인이 있어 끝을 남긴다.
const DETAIL_CHARS: usize = 1200;

pub const AUTHENTICATION_REQUIRED: &str = "provider_authentication_required";
pub const CONSENT_REQUIRED: &str = "provider_consent_required";
pub const MODEL_SELECTION_UNSUPPORTED: &str = "model_selection_unsupported";
pub const MODEL_REJECTED: &str = "model_rejected";
pub const MODEL_UNAVAILABLE: &str = "model_unavailable";
pub const ACCESS_DENIED: &str = "access_denied";
pub const CONNECTION_FAILED: &str = "connection_failed";
pub const GENERATION_FAILED: &str = "generation_failed";

fn any(detail: &str, words: &[&str]) -> bool {
    words.iter().any(|word| detail.contains(word))
}

fn code_of(failure: &Failure) -> &'static str {
    let detail = failure.message().to_lowercase();
    if any(&detail, &["not authenticated", "authentication is required", "unauthorized", "invalid_api_key", "token expired"]) {
        return AUTHENTICATION_REQUIRED;
    }
    if detail.contains("does not advertise in-session model selection") {
        return MODEL_SELECTION_UNSUPPORTED;
    }
    if any(&detail, &["session/set_model", "session/set_config_option"]) && detail.contains("invalid params") {
        return MODEL_REJECTED;
    }
    if detail.contains("model") && any(&detail, &["not supported", "not found", "does not exist", "unknown model", "invalid model"]) {
        return MODEL_UNAVAILABLE;
    }
    if any(&detail, &["permission denied", "access denied", "forbidden", "insufficient_permissions"]) {
        return ACCESS_DENIED;
    }
    // 프로그램을 띄우지 못한 것(설치 안 됨, 실행 거절)도 연결 실패로 알린다.
    if failure.is_timeout()
        || matches!(failure, Failure::Os(_))
        || any(&detail, &["timed out", "connection refused", "connection reset", "broken pipe"])
    {
        return CONNECTION_FAILED;
    }
    GENERATION_FAILED
}

fn summary_of(code: &str) -> &'static str {
    match code {
        AUTHENTICATION_REQUIRED => "The provider CLI is not signed in.",
        MODEL_SELECTION_UNSUPPORTED => "The provider CLI cannot change the model inside a session.",
        MODEL_REJECTED => "The provider CLI rejected the requested model.",
        MODEL_UNAVAILABLE => "The requested model is not available.",
        ACCESS_DENIED => "The provider refused access.",
        CONNECTION_FAILED => "The provider CLI could not be started or did not answer in time.",
        _ => "The provider CLI failed to produce an answer.",
    }
}

/// 동의가 없어 거절한 까닭을 게임 개발자가 읽을 글로 바꾼다. 까닭의 이름은 메시지 끝에 붙는다.
fn consent_summary(reason: &str) -> &'static str {
    match reason {
        "consent_denied" => "The player declined this provider for the session. Nothing was started.",
        "consent_cancelled" => "The player withdrew approval. New requests are blocked.",
        "consent_scope_mismatch" => "The approval on record covers a different state folder.",
        "runtime_profile_required" => "The dedicated provider settings have not been verified yet.",
        _ => "The player has not approved this provider. No sign-in, settings or model request was started.",
    }
}

/// 실패 하나를 (코드, 게임에 보낼 메시지)로 바꾼다.
pub fn classify(failure: &Failure) -> (&'static str, String) {
    if let Failure::Denied { reason, .. } = failure {
        return (CONSENT_REQUIRED, format!("{} ({reason})", consent_summary(reason)));
    }
    let code = code_of(failure);
    let detail: Vec<char> = failure.message().chars().collect();
    let tail: String = detail[detail.len().saturating_sub(DETAIL_CHARS)..].iter().collect();
    (code, format!("{} {}", summary_of(code), tail.trim()).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pycompat::pyjson::Val;

    fn runtime(text: &str) -> Failure {
        Failure::Runtime(text.to_string())
    }

    #[test]
    fn failures_are_sorted_by_the_words_in_their_text() {
        let table = [
            (runtime("Codex turn ended with status failed: Not authenticated. Run codex login."), AUTHENTICATION_REQUIRED),
            (runtime("401 Unauthorized"), AUTHENTICATION_REQUIRED),
            (runtime("error: invalid_api_key"), AUTHENTICATION_REQUIRED),
            (runtime("Token expired, sign in again"), AUTHENTICATION_REQUIRED),
            (runtime("Grok ACP does not advertise in-session model selection"), MODEL_SELECTION_UNSUPPORTED),
            (runtime("session/set_model failed: Invalid params"), MODEL_REJECTED),
            (runtime("session/set_config_option failed: invalid params"), MODEL_REJECTED),
            (runtime("The model `gpt-x` does not exist"), MODEL_UNAVAILABLE),
            (runtime("model is not supported when using this account"), MODEL_UNAVAILABLE),
            (runtime("Unknown model: abc"), MODEL_UNAVAILABLE),
            (runtime("Permission denied by policy"), ACCESS_DENIED),
            (runtime("403 Forbidden"), ACCESS_DENIED),
            (runtime("insufficient_permissions for this workspace"), ACCESS_DENIED),
            (Failure::Timeout("codex-app-server did not answer turn/start".to_string()), CONNECTION_FAILED),
            (Failure::Os("Codex CLI was not found. Verify `codex --version`.".to_string()), CONNECTION_FAILED),
            (runtime("request timed out"), CONNECTION_FAILED),
            (runtime("Connection refused"), CONNECTION_FAILED),
            (runtime("stream error: broken pipe"), CONNECTION_FAILED),
            (runtime("codex-app-server exited with code 3"), GENERATION_FAILED),
            (Failure::Value("No JSON object found in provider output".to_string()), GENERATION_FAILED),
            (
                Failure::Rpc { method: "turn/start".to_string(), error: Val::Null, message: "turn/start failed: overloaded".to_string() },
                GENERATION_FAILED,
            ),
        ];
        for (failure, expected) in table {
            assert_eq!(classify(&failure).0, expected, "{}", failure.message());
        }
    }

    #[test]
    fn missing_consent_has_its_own_code_and_names_the_reason() {
        for reason in ["consent_required", "consent_denied", "consent_cancelled", "consent_scope_mismatch", "runtime_profile_required"] {
            // 세션이 붙인 글에 다른 코드의 낱말이 있어도 동의 코드로 간다.
            let (code, message) = classify(&Failure::Denied { reason, message: "not authenticated".to_string() });
            assert_eq!(code, CONSENT_REQUIRED);
            assert!(message.ends_with(&format!("({reason})")), "{message}");
            assert!(!message.contains("not authenticated"), "{message}");
        }
    }

    #[test]
    fn sign_in_wins_over_other_words() {
        // 로그인이 안 된 것은 다른 낱말이 같이 있어도 로그인 안내로 간다.
        let failure = runtime("model not found; authentication is required");
        assert_eq!(classify(&failure).0, AUTHENTICATION_REQUIRED);
    }

    #[test]
    fn message_keeps_the_end_of_a_long_error() {
        let failure = runtime(&format!("{}끝", "가".repeat(3000)));
        let (code, message) = classify(&failure);
        assert_eq!(code, GENERATION_FAILED);
        assert!(message.starts_with("The provider CLI failed to produce an answer. "));
        assert!(message.ends_with("끝"));
        assert_eq!(message.chars().count(), "The provider CLI failed to produce an answer. ".chars().count() + DETAIL_CHARS);
    }
}
