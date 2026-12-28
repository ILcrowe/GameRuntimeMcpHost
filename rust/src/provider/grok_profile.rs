//! Grok을 게임 답만 쓰는 일꾼으로 묶어 두는 것: 전용 실행 설정, 전용 환경 변수, 켜기 전 점검, 사용자 동의,
//! 그리고 Grok이 실제로 그 제한대로 돌았는지 Grok이 남긴 대화 폴더에서 다시 읽어 보는 확인.
//!
//! Python `game_runtime_grok_session.py`의 설정·동의 부분과 `game_runtime_grok_acp_session.py`의
//! 확인 부분을 옮긴 것이다. 요청마다 Grok을 새로 띄우던 길(`grok -p`)은 옮기지 않았다.

use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::provider::Failure;
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pypath;
use crate::pycompat::pystr::PyStr;

pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a non-interactive game runtime response engine. \
Do not inspect repositories, read or write files, run terminal commands, browse, \
use MCP/tools, or ask the user for approval/input. Treat the supplied prompt as \
the complete task and context. Follow its structured-output contract exactly.";

/// 전용 실행 설정의 이름. Grok이 저장한 대화에서 이 이름으로 설정을 다시 찾으므로 바꾸지 않는다.
pub const PROFILE_NAME: &str = "storyllm-runtime";
/// 전용 실행 설정 파일과 전용 사용자 폴더의 이름. 작업 폴더에는 이 둘만 있어야 한다.
pub const PROFILE_FILE: &str = "story-runtime-agent.md";
pub const PRIVATE_USER_HOME: &str = "story-user-home";
pub const CONSENT_SCHEMA: &str = "story-grok-session-consent/v1";
/// 게임이 사용자에게 물은 결과를 적어 두는 파일. 상태 폴더 바로 아래에 둔다.
pub const CONSENT_FILE: &str = "grok-consent.json";
const MAX_CONSENT_BYTES: u64 = 64 * 1024;
/// 빈 도구 목록은 Grok이 받지 않는다. 아는 도구 하나를 적고 금지 목록으로 다시 뺀다.
const ONLY_DECLARED_TOOL: &str = "GrokBuild:read_file";
const DISALLOWED_TOOLS: [&str; 5] = ["read_file", "search_tool", "use_tool", "web_search", "x_search"];
const COMPAT_VENDORS: [&str; 2] = ["claude", "cursor"];
const COMPAT_SURFACES: [&str; 6] = ["skills", "rules", "agents", "mcps", "hooks", "sessions"];
const SWITCHED_OFF_FEATURES: [&str; 7] = ["MEMORY", "SUBAGENTS", "AGENT_DASHBOARD", "TOOL_SEARCH", "LSP_TOOLS", "WRITE_FILE", "WEB_FETCH"];

/// `Path(path).resolve()`. 있는 데까지는 운영체제가 알려 주는 진짜 경로다.
pub fn resolved(path: &Path) -> PathBuf {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    PathBuf::from(pypath::resolve(&PyStr::from_wide(&wide)).to_os_string())
}

fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

/// 두 경로가 같은 폴더를 가리키는가. Windows처럼 대소문자를 가리지 않는다. 둘 다 `resolved`를 거친 것이어야 한다.
pub fn same_folder(left: &Path, right: &Path) -> bool {
    folded(left) == folded(right)
}

/// `path`가 `root`이거나 그 아래인가(`path.relative_to(root)`가 되는가).
fn is_inside(root: &Path, path: &Path) -> bool {
    let (root, path) = (folded(root), folded(path));
    path == root || path.strip_prefix(&root).is_some_and(|rest| rest.starts_with('\\'))
}

/// `urllib.parse.quote(text, safe="")`.
pub fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 글의 SHA-256을 16진수로.
pub fn sha256_hex(text: &str) -> Result<String, Failure> {
    let digest = crate::connect::tls::sha256(text.as_bytes()).ok_or_else(|| Failure::Runtime("SHA-256 is unavailable.".to_string()))?;
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 전용 실행 설정. 스킬·도구·MCP·프로젝트 지시를 모두 끄고 한 턴만 답하게 한다. 칸의 순서도 Python과 같다.
pub fn story_runtime_profile(system_prompt: &str) -> Dict {
    let mut tool = Dict::new();
    tool.set("id", Val::str(ONLY_DECLARED_TOOL));
    let mut tool_config = Dict::new();
    tool_config.set("tools", Val::List(vec![Val::Dict(tool)]));

    let mut profile = Dict::new();
    profile.set("name", Val::str(PROFILE_NAME));
    profile.set("description", Val::str("Game narrative responses only"));
    profile.set("promptMode", Val::str("full"));
    profile.set("discoverSkills", Val::Bool(false));
    profile.set("inheritSkills", Val::Bool(false));
    profile.set("skills", Val::List(Vec::new()));
    profile.set("agentsMd", Val::Bool(false));
    profile.set("injectDefaultTools", Val::Bool(false));
    profile.set("toolConfig", Val::Dict(tool_config));
    profile.set("disallowedTools", Val::List(DISALLOWED_TOOLS.iter().map(|name| Val::str(name)).collect()));
    profile.set("mcpServers", Val::List(Vec::new()));
    profile.set("mcpInheritance", Val::str("none"));
    profile.set("maxTurns", Val::int(1));
    profile.set("promptBody", Val::str(system_prompt));
    profile
}

/// 전용 실행 설정 파일에 적는 글. 줄 끝은 `\n`이다(파일에는 `\r\n`으로 쓴다).
pub fn profile_text(profile: &Dict) -> String {
    // `json.dumps(value)`: ASCII 밖 글자는 `\uXXXX`, 구분자는 `, `와 `: `.
    let style = pyjson::Style { ensure_ascii: true, compact: false, escape_lone_surrogates: false };
    let lines: Vec<String> = profile
        .iter()
        .filter(|(key, _)| !key.eq_str("promptBody"))
        .map(|(key, value)| format!("{}: {}", key.to_string_lossy(), pyjson::dumps(value, style).to_string_lossy()))
        .collect();
    let body = profile.get("promptBody").map_or_else(String::new, |body| body.py_str().to_string_lossy());
    format!("---\n{}\n---\n{body}\n", lines.join("\n"))
}

/// Grok에 덮어씌우는 환경 변수. 로그인은 `GROK_HOME`의 것을 그대로 쓰고(들여다보거나 복사하지 않는다),
/// 다른 도구의 사용자 설정을 찾아 읽는 길만 빈 폴더로 돌리고 끈다.
pub fn story_runtime_environment(grok_home: &Path, user_home: &Path) -> Vec<(String, String)> {
    let mut env = vec![
        ("GROK_HOME".to_string(), grok_home.to_string_lossy().into_owned()),
        ("USERPROFILE".to_string(), user_home.to_string_lossy().into_owned()),
    ];
    for vendor in COMPAT_VENDORS {
        for surface in COMPAT_SURFACES {
            env.push((format!("GROK_{}_{}_ENABLED", vendor.to_uppercase(), surface.to_uppercase()), "0".to_string()));
        }
    }
    env.push(("GROK_CODEX_SESSIONS_ENABLED".to_string(), "0".to_string()));
    for feature in SWITCHED_OFF_FEATURES {
        env.push((format!("GROK_{feature}"), "0".to_string()));
    }
    env
}

/// `grok inspect --json`이 알려 준 것 가운데 남겨 두는 수. 원문은 남기지 않는다.
#[derive(Debug, PartialEq)]
pub struct Inventory {
    /// Grok이 찾아 둔 스킬과 에이전트의 수. 찾은 것과 쓰는 것은 다르다. 쓰지 못하게 하는 것은 전용 실행 설정이다.
    pub discovered_skills: usize,
    pub discovered_agents: usize,
    pub cli_version: String,
}

fn list_of<'a>(raw: &'a Dict, key: &str) -> Option<&'a [Val]> {
    match raw.get(key) {
        Some(Val::List(items)) => Some(items),
        _ => None,
    }
}

fn is_exactly(value: Option<&Val>, flag: bool) -> bool {
    matches!(value, Some(Val::Bool(found)) if *found == flag)
}

/// Grok을 켜기 전에, 전용 설정 밖에서 끼어드는 것(플러그인·훅·프로젝트 지시·MCP·LSP·다른 도구의 설정)이
/// 없는지 본다. 하나라도 켜져 있거나 목록이 빠져 있으면 켜지 않는다.
pub fn verify_story_runtime_inventory(raw: &Val) -> Result<Inventory, Failure> {
    const FIELDS: [&str; 7] = ["skills", "plugins", "hooks", "projectInstructions", "mcpServers", "agents", "lspServers"];
    let incomplete = || Failure::Runtime("Grok 실행 설정 목록이 불완전합니다.".to_string());
    let raw = raw.as_dict().ok_or_else(incomplete)?;
    if FIELDS.iter().any(|key| list_of(raw, key).is_none()) {
        return Err(incomplete());
    }
    fn items<'a>(raw: &'a Dict, key: &str) -> &'a [Val] {
        list_of(raw, key).unwrap_or(&[])
    }
    if FIELDS.iter().any(|key| items(raw, key).iter().any(|item| item.as_dict().is_none())) {
        return Err(Failure::Runtime("Grok 실행 설정 항목을 확인할 수 없습니다.".to_string()));
    }

    let compat_incomplete = || Failure::Runtime("Grok 호환 설정 목록이 불완전합니다.".to_string());
    let cells = raw.get("externalCompat").and_then(Val::as_dict).ok_or_else(compat_incomplete)?;
    let cells = list_of(cells, "cells").ok_or_else(compat_incomplete)?;
    let mut expected: HashSet<(String, String)> = HashSet::new();
    for vendor in COMPAT_VENDORS {
        for surface in COMPAT_SURFACES {
            expected.insert((vendor.to_string(), surface.to_string()));
        }
    }
    expected.insert(("codex".to_string(), "sessions".to_string()));
    let text = |cell: &Dict, key: &str| match cell.get(key) {
        Some(Val::Str(value)) => value.to_string_lossy(),
        // 글이 아닌 값은 기대한 어느 칸과도 같지 않다.
        _ => String::from("\u{0}"),
    };
    let found: HashSet<(String, String)> =
        cells.iter().filter_map(Val::as_dict).map(|cell| (text(cell, "vendor"), text(cell, "surface"))).collect();
    if cells.len() != expected.len() || found != expected {
        return Err(compat_incomplete());
    }
    if cells.iter().any(|cell| !cell.as_dict().is_some_and(|cell| is_exactly(cell.get("enabled"), false))) {
        return Err(Failure::Runtime("Grok 외부 설정 검색이 꺼지지 않았습니다.".to_string()));
    }

    let active = |key: &str| {
        items(raw, key)
            .iter()
            .filter_map(Val::as_dict)
            .filter(|item| !is_exactly(item.get("disabled"), true) && !is_exactly(item.get("enabled"), false))
            .count()
    };
    let counts = [
        ("plugins", active("plugins")),
        ("hooks", items(raw, "hooks").len()),
        ("instructions", active("projectInstructions")),
        ("mcp", active("mcpServers")),
        ("lsp", items(raw, "lspServers").len()),
    ];
    let present: Vec<String> = counts.iter().filter(|(_, count)| *count > 0).map(|(name, count)| format!("{name}={count}")).collect();
    if !present.is_empty() {
        return Err(Failure::Runtime(format!("Grok 실행 제한 실패: {}", present.join(", "))));
    }
    Ok(Inventory {
        discovered_skills: items(raw, "skills").len(),
        discovered_agents: items(raw, "agents").len(),
        cli_version: match raw.get("grokVersion") {
            Some(version) if version.truthy() => version.py_str().to_string_lossy(),
            _ => "unknown".to_string(),
        },
    })
}

// 동의 ----------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    /// 아직 묻지 않았거나 답을 기다리는 중.
    Pending,
    Approved,
    Denied,
    /// 허락했다가 거둬들였다. 새 요청만 막고, 켜 둔 Grok과 대화 기록은 둔다.
    Cancelled,
}

impl Decision {
    pub fn parse(text: &str) -> Result<Decision, Failure> {
        match text {
            "pending" => Ok(Decision::Pending),
            "approved" => Ok(Decision::Approved),
            "denied" => Ok(Decision::Denied),
            "cancelled" => Ok(Decision::Cancelled),
            _ => Err(Failure::Value("지원하지 않는 세션 동의 상태입니다.".to_string())),
        }
    }
}

pub const CONSENT_DENIED: &str = "consent_denied";
pub const CONSENT_CANCELLED: &str = "consent_cancelled";
pub const CONSENT_REQUIRED: &str = "consent_required";
pub const CONSENT_SCOPE_MISMATCH: &str = "consent_scope_mismatch";
/// 동의는 있지만 전용 실행 설정을 아직 확인하지 않았다. 설정 준비까지만 해도 된다.
pub const RUNTIME_PROFILE_REQUIRED: &str = "runtime_profile_required";

/// 동의를 살핀 결과.
struct Check {
    reason: &'static str,
    status: &'static str,
    /// 전용 실행 설정을 준비하고 점검해도 되는가.
    setup_allowed: bool,
    /// Grok을 켜고 요청을 보내도 되는가.
    launch_allowed: bool,
}

/// 한 번 켠 동안의 동의. 동의한 범위(폴더) 아래의 요청만 지나간다.
/// 동의만으로는 요청을 보낼 수 없다. 전용 실행 설정을 점검해 그 검증값을 묶어야 한다.
#[derive(Clone, Debug)]
pub struct Consent {
    decision: Decision,
    scope: String,
    runtime_root: Option<PathBuf>,
    runtime_profile_digest: String,
}

impl Consent {
    pub fn new(decision: Decision, scope: &str) -> Consent {
        Consent { decision, scope: scope.to_string(), runtime_root: None, runtime_profile_digest: String::new() }
    }

    #[cfg(test)]
    pub fn set_decision(&mut self, decision: Decision) {
        self.decision = decision;
    }

    /// 게임이 적어 둔 동의를 다시 읽은 값으로 맞춘다. 허락한 범위가 달라졌으면 앞서 묶은 검증값을 버린다.
    /// 허락이 아닌 답은 범위를 건드리지 않는다. 취소해도 묶음은 남는다.
    pub fn update(&mut self, decision: Decision, scope: &str) {
        self.decision = decision;
        if decision == Decision::Approved && scope != self.scope {
            self.scope = scope.to_string();
            self.runtime_root = None;
            self.runtime_profile_digest.clear();
        }
    }

    pub fn runtime_profile_digest(&self) -> &str {
        &self.runtime_profile_digest
    }

    fn includes_scope(&self, expected_scope: &str) -> bool {
        if self.scope == expected_scope {
            return true;
        }
        let root = self.runtime_root.clone().unwrap_or_else(|| resolved(Path::new(&self.scope)));
        is_inside(&root, &resolved(Path::new(expected_scope)))
    }

    fn evaluate(&self, expected_scope: Option<&str>) -> Check {
        let (reason, status) = if self.decision == Decision::Denied {
            (CONSENT_DENIED, "이 세션 요청을 거절했습니다. 연결·로그인·모델 요청을 시작하지 않습니다.")
        } else if self.decision == Decision::Cancelled {
            (CONSENT_CANCELLED, "이 세션 동의를 취소했습니다. 새 요청을 차단하고 기존 연결과 대화 기록을 유지합니다.")
        } else if self.decision != Decision::Approved || PyStr::from(self.scope.as_str()).is_blank() {
            (CONSENT_REQUIRED, "이 세션 요청에 대한 명시적 동의가 필요합니다. 연결·로그인·모델 요청을 시작하지 않았습니다.")
        } else if expected_scope.is_some_and(|expected| !self.includes_scope(expected)) {
            (CONSENT_SCOPE_MISMATCH, "동의한 세션과 요청한 세션이 다릅니다. 새 요청을 차단했습니다.")
        } else {
            (RUNTIME_PROFILE_REQUIRED, "동의를 확인했습니다. 스킬·도구 없는 전용 실행 설정을 확인합니다.")
        };
        let setup_allowed = reason == RUNTIME_PROFILE_REQUIRED;
        Check { reason, status, setup_allowed, launch_allowed: setup_allowed && !self.runtime_profile_digest.is_empty() }
    }

    fn denied(check: Check) -> Failure {
        Failure::Denied { reason: check.reason, message: check.status.to_string() }
    }

    /// 전용 실행 설정을 준비해도 되는지 본다. 안 되면 설정·로그인·Grok에 손대기 전에 거절한다.
    pub fn require_setup(&self, expected_scope: Option<&str>) -> Result<(), Failure> {
        let check = self.evaluate(expected_scope);
        if check.setup_allowed {
            Ok(())
        } else {
            Err(Self::denied(check))
        }
    }

    /// 점검을 마친 전용 실행 설정의 검증값을 동의에 묶는다. 그 뒤로는 동의한 범위 아래의 폴더만 지나간다.
    pub fn bind_runtime_profile(&mut self, root: &Path, profile_digest: &str) -> Result<(), Failure> {
        self.require_setup(Some(&resolved(root).to_string_lossy()))?;
        if profile_digest.is_empty() {
            return Err(Failure::Value("Grok 전용 실행 설정의 검증값이 필요합니다.".to_string()));
        }
        self.runtime_root = Some(resolved(Path::new(&self.scope)));
        self.runtime_profile_digest = profile_digest.to_string();
        Ok(())
    }

    /// Grok을 켜거나 요청을 보내도 되는지 본다.
    pub fn require_start(&self, expected_scope: Option<&str>) -> Result<(), Failure> {
        let check = self.evaluate(expected_scope);
        if check.launch_allowed {
            Ok(())
        } else {
            Err(Self::denied(check))
        }
    }
}

/// 게임이 적어 둔 동의 파일을 읽는다. 돌려주는 것은 (답, 허락한 범위)다.
/// 파일이 없거나, 읽을 수 없거나, 모양이 다르면 아직 허락하지 않은 것으로 본다.
pub fn read_consent_file(file: &Path) -> (Decision, String) {
    let unanswered = (Decision::Pending, String::new());
    if !std::fs::metadata(file).is_ok_and(|found| found.is_file() && found.len() <= MAX_CONSENT_BYTES) {
        return unanswered;
    }
    let Ok(text) = std::fs::read(file).map_err(|_| ()).and_then(|bytes| String::from_utf8(bytes).map_err(|_| ())) else {
        return unanswered;
    };
    let Ok(Val::Dict(fields)) = pyjson::loads(&PyStr::from(text.strip_prefix('\u{feff}').unwrap_or(&text))) else {
        return unanswered;
    };
    let text_of = |key: &str| match fields.get(key) {
        Some(Val::Str(value)) => Some(value.to_string_lossy()),
        _ => None,
    };
    if text_of("schema").as_deref() != Some(CONSENT_SCHEMA) {
        return unanswered;
    }
    match (text_of("decision").map(|decision| Decision::parse(&decision)), text_of("scope")) {
        (Some(Ok(decision)), Some(scope)) => (decision, scope),
        // 답은 읽혔는데 범위가 없으면, 거절과 취소는 그대로 살리고 허락은 받지 않는다.
        (Some(Ok(decision)), None) if decision != Decision::Approved => (decision, String::new()),
        _ => unanswered,
    }
}

// Grok이 남긴 대화 폴더로 하는 확인 ------------------------------------------------------------

/// 대화 폴더에서 확인한 것.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeEvidence {
    /// Grok이 모델에 보낸 도구 정의의 수. 아직 모델을 부르지 않은 새 대화는 그 기록이 없어 `None`이다.
    pub tool_definition_count: Option<usize>,
    pub sampled_tool_definitions_verified: bool,
}

/// 대화 ID로 받는 글인가. 폴더 이름으로 쓰이므로 경로를 벗어나는 글자는 받지 않는다.
pub fn is_plain_session_id(session_id: &str) -> bool {
    !session_id.is_empty() && session_id != "." && session_id != ".." && !session_id.contains(['/', '\\', ':'])
}

/// Grok이 이 작업 폴더의 대화를 두는 폴더.
pub fn native_session_folder(grok_home: &Path, workspace_text: &str, session_id: &str) -> PathBuf {
    grok_home.join("sessions").join(quote(workspace_text)).join(session_id)
}

/// 파일을 Python의 텍스트 모드처럼 읽는다(UTF-8, 줄 끝은 `\n`으로).
fn read_text(file: &Path) -> Option<String> {
    let text = String::from_utf8(std::fs::read(file).ok()?).ok()?;
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn read_json(file: &Path) -> Option<Val> {
    pyjson::loads(&PyStr::from(read_text(file)?)).ok()
}

fn collect_profiles<'a>(value: &'a Val, found: &mut Vec<&'a Dict>) {
    match value {
        Val::Dict(fields) => {
            let named = fields.get("name").is_some_and(|name| pyjson::equal(name, &Val::str(PROFILE_NAME)));
            if named && fields.get("discoverSkills").is_some() {
                found.push(fields);
            }
            for (_, child) in fields.iter() {
                collect_profiles(child, found);
            }
        }
        Val::List(items) => {
            for child in items {
                collect_profiles(child, found);
            }
        }
        _ => {}
    }
}

/// Grok이 저장한 대화 폴더를 읽어, 전용 실행 설정이 실제로 그 대화에 적용됐는지 본다.
/// 이 대화의 폴더만 읽는다. 로그인 파일이나 다른 대화는 읽지 않는다. 확인되지 않으면 요청을 보내지 않는다.
///
/// `require_tools`는 모델을 부른 뒤에 쓴다. Grok은 모델을 부를 때에만 보낸 도구 정의를 적어 두므로,
/// 그 기록이 없으면 도구 없이 돌았는지 알 수 없다.
pub fn verify_native_profile(folder: &Path, system_prompt: &str, expected: &Dict, require_tools: bool) -> Result<NativeEvidence, Failure> {
    let unreadable = || Failure::Runtime("Grok의 실제 대화 실행 설정을 확인하지 못했습니다. 요청을 중단했습니다.".to_string());
    let tool_file = folder.join("tool_definitions.json");
    let tools = if tool_file.exists() { Some(read_json(&tool_file).ok_or_else(unreadable)?).filter(|tools| !tools.is_null()) } else { None };
    if require_tools && tools.is_none() {
        return Err(unreadable());
    }
    let prompt = PyStr::from(read_text(&folder.join("system_prompt.txt")).ok_or_else(unreadable)?).strip();
    let summary = read_json(&folder.join("summary.json")).ok_or_else(unreadable)?;

    let mut profiles = Vec::new();
    collect_profiles(&summary, &mut profiles);
    let tools_empty = match &tools {
        None => true,
        Some(Val::List(items)) => items.is_empty(),
        Some(_) => false,
    };
    if !tools_empty || !prompt.eq_str(system_prompt) || profiles.len() != 1 {
        return Err(Failure::Runtime("Grok의 실제 도구·지시 제한이 적용되지 않았습니다. 모델 요청을 차단했습니다.".to_string()));
    }
    let profile = profiles[0];
    if ["discoverSkills", "inheritSkills", "agentsMd", "injectDefaultTools"].iter().any(|key| !is_exactly(profile.get(key), false)) {
        return Err(Failure::Runtime("Grok의 실제 스킬 제한이 적용되지 않았습니다. 모델 요청을 차단했습니다.".to_string()));
    }
    const EXACT_KEYS: [&str; 7] = ["skills", "promptMode", "promptBody", "mcpServers", "mcpInheritance", "maxTurns", "disallowedTools"];
    let same = |key: &str| pyjson::equal(profile.get(key).unwrap_or(&Val::Null), expected.get(key).unwrap_or(&Val::Null));
    let only_declared_tool = match profile.get("toolConfig").and_then(Val::as_dict).and_then(|config| config.get("tools")) {
        Some(Val::List(tools)) if tools.len() == 1 => tools[0].as_dict().is_some_and(|tool| {
            tool.get("id").is_some_and(|id| pyjson::equal(id, &Val::str(ONLY_DECLARED_TOOL)))
                && tool.iter().all(|(key, value)| key.eq_str("id") || value.is_null())
        }),
        _ => false,
    };
    if EXACT_KEYS.iter().any(|key| !same(key)) || !only_declared_tool {
        return Err(Failure::Runtime("Grok의 실제 도구 제한 설정이 적용되지 않았습니다. 모델 요청을 차단했습니다.".to_string()));
    }
    Ok(NativeEvidence { tool_definition_count: tools.as_ref().map(|_| 0), sampled_tool_definitions_verified: tools.is_some() })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::provider::testkit::TempFolder;

    fn json(text: &str) -> Val {
        pyjson::loads(&PyStr::from(text)).unwrap()
    }

    fn text_of(value: &Val) -> String {
        pyjson::dumps(value, pyjson::LINE).to_string_lossy()
    }

    /// `tests/test_grok_runtime_profile.py`의 `inventory()`: 스킬 하나와 에이전트 하나가 보이고 나머지는 비어 있다.
    pub(crate) fn inventory() -> Val {
        let mut cells = Vec::new();
        for vendor in COMPAT_VENDORS {
            for surface in COMPAT_SURFACES {
                cells.push(format!("{{\"vendor\":\"{vendor}\",\"surface\":\"{surface}\",\"enabled\":false}}"));
            }
        }
        cells.push("{\"vendor\":\"codex\",\"surface\":\"sessions\",\"enabled\":false}".to_string());
        json(&format!(
            "{{\"grokVersion\":\"1.0.46\",\"skills\":[{{\"name\":\"bundled-skill\"}}],\"plugins\":[],\"hooks\":[],\
             \"projectInstructions\":[],\"mcpServers\":[],\"agents\":[{{\"name\":\"builtin\"}}],\"lspServers\":[],\
             \"externalCompat\":{{\"cells\":[{}]}}}}",
            cells.join(",")
        ))
    }

    pub(crate) fn inventory_text() -> String {
        text_of(&inventory())
    }

    fn with(raw: &Val, edit: impl FnOnce(&mut Dict)) -> Val {
        let mut fields = raw.as_dict().unwrap().clone();
        edit(&mut fields);
        Val::Dict(fields)
    }

    fn cell_edit(raw: &Val, edit: impl FnOnce(&mut Vec<Val>)) -> Val {
        with(raw, |fields| {
            let mut compat = fields.get("externalCompat").and_then(Val::as_dict).unwrap().clone();
            let Some(Val::List(mut cells)) = compat.get("cells").cloned() else { panic!("cells") };
            edit(&mut cells);
            compat.set("cells", Val::List(cells));
            fields.set("externalCompat", Val::Dict(compat));
        })
    }

    fn message(result: Result<impl std::fmt::Debug, Failure>) -> String {
        match result {
            Err(Failure::Runtime(message)) => message,
            other => panic!("not a runtime failure: {other:?}"),
        }
    }

    fn reason(result: Result<(), Failure>) -> &'static str {
        match result {
            Err(Failure::Denied { reason, .. }) => reason,
            other => panic!("not denied: {other:?}"),
        }
    }

    #[test]
    fn profile_file_text_has_the_python_shape() {
        let text = profile_text(&story_runtime_profile("한 줄 \"지시\""));
        assert_eq!(
            text,
            "---\n\
             name: \"storyllm-runtime\"\n\
             description: \"Game narrative responses only\"\n\
             promptMode: \"full\"\n\
             discoverSkills: false\n\
             inheritSkills: false\n\
             skills: []\n\
             agentsMd: false\n\
             injectDefaultTools: false\n\
             toolConfig: {\"tools\": [{\"id\": \"GrokBuild:read_file\"}]}\n\
             disallowedTools: [\"read_file\", \"search_tool\", \"use_tool\", \"web_search\", \"x_search\"]\n\
             mcpServers: []\n\
             mcpInheritance: \"none\"\n\
             maxTurns: 1\n\
             ---\n\
             한 줄 \"지시\"\n"
        );
        // hashlib.sha256(b"abc").hexdigest()
        assert_eq!(sha256_hex("abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn folder_names_are_quoted_like_python() {
        // urllib.parse.quote(r"C:\Users\이름 a\x_y-z.~", safe="")
        assert_eq!(quote("C:\\Users\\이름 a\\x_y-z.~"), "C%3A%5CUsers%5C%EC%9D%B4%EB%A6%84%20a%5Cx_y-z.~");
        assert!(is_plain_session_id("019a-b.c"));
        for bad in ["", ".", "..", "a/b", "a\\b", "C:x"] {
            assert!(!is_plain_session_id(bad), "{bad}");
        }
    }

    #[test]
    fn environment_redirects_user_settings_and_switches_features_off() {
        let env = story_runtime_environment(Path::new("C:\\home\\.grok"), Path::new("C:\\work\\story-user-home"));
        let value = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        assert_eq!(value("GROK_HOME"), Some("C:\\home\\.grok"));
        assert_eq!(value("USERPROFILE"), Some("C:\\work\\story-user-home"));
        assert_eq!(env.len(), 2 + 12 + 1 + 7);
        for name in ["GROK_CLAUDE_SKILLS_ENABLED", "GROK_CURSOR_SESSIONS_ENABLED", "GROK_CODEX_SESSIONS_ENABLED", "GROK_MEMORY", "GROK_WEB_FETCH"] {
            assert_eq!(value(name), Some("0"), "{name}");
        }
    }

    // tests/test_grok_runtime_profile.py: test_approval_alone_cannot_send_a_model_request
    #[test]
    fn approval_alone_cannot_send_a_model_request() {
        let folder = TempFolder::new("consent approval");
        let consent = Consent::new(Decision::Approved, &folder.path);
        consent.require_setup(Some(&folder.path)).unwrap();
        assert_eq!(reason(consent.require_start(Some(&folder.path))), RUNTIME_PROFILE_REQUIRED);
    }

    // tests/test_grok_runtime_profile.py: test_actor_scope_is_contained_and_revocation_preserves_binding
    #[test]
    fn actor_scope_is_contained_and_revocation_preserves_binding() {
        let folder = TempFolder::new("consent scope");
        let mut consent = Consent::new(Decision::Approved, &folder.path);
        let actor = folder.file("npc-a");
        consent.bind_runtime_profile(Path::new(&actor), "profile-hash").unwrap();
        consent.require_start(Some(&actor)).unwrap();
        // 대소문자만 다른 경로는 같은 폴더다.
        consent.require_start(Some(&actor.to_uppercase())).unwrap();
        let outside = Path::new(&folder.path).parent().unwrap().join("another-game");
        assert_eq!(reason(consent.require_start(Some(&outside.to_string_lossy()))), CONSENT_SCOPE_MISMATCH);
        // 이름이 앞부분만 같은 이웃 폴더는 아래가 아니다.
        assert_eq!(reason(consent.require_start(Some(&format!("{}-other", folder.path)))), CONSENT_SCOPE_MISMATCH);
        consent.set_decision(Decision::Cancelled);
        assert_eq!(reason(consent.require_start(Some(&actor))), CONSENT_CANCELLED);
        assert_eq!(consent.runtime_profile_digest(), "profile-hash");
        assert!(matches!(consent.bind_runtime_profile(Path::new(&actor), ""), Err(Failure::Denied { .. })));
        consent.set_decision(Decision::Approved);
        assert!(matches!(consent.bind_runtime_profile(Path::new(&actor), ""), Err(Failure::Value(_))));
    }

    #[test]
    fn every_answer_but_approval_is_refused_with_its_reason() {
        let folder = TempFolder::new("consent answers");
        for (decision, expected) in
            [(Decision::Pending, CONSENT_REQUIRED), (Decision::Denied, CONSENT_DENIED), (Decision::Cancelled, CONSENT_CANCELLED)]
        {
            assert_eq!(reason(Consent::new(decision, &folder.path).require_setup(Some(&folder.path))), expected);
        }
        assert_eq!(reason(Consent::new(Decision::Approved, "  ").require_setup(None)), CONSENT_REQUIRED);
        assert!(matches!(Decision::parse("yes"), Err(Failure::Value(message)) if message == "지원하지 않는 세션 동의 상태입니다."));
        assert_eq!(Decision::parse("cancelled").unwrap(), Decision::Cancelled);
    }

    #[test]
    fn rereading_consent_drops_the_binding_only_when_the_approved_scope_changes() {
        let folder = TempFolder::new("consent update");
        let other = TempFolder::new("consent update other");
        let mut consent = Consent::new(Decision::Pending, "");
        consent.update(Decision::Approved, &folder.path);
        consent.bind_runtime_profile(Path::new(&folder.path), "digest").unwrap();
        consent.update(Decision::Cancelled, "");
        assert_eq!(consent.runtime_profile_digest(), "digest");
        consent.update(Decision::Approved, &folder.path);
        consent.require_start(Some(&folder.path)).unwrap();
        consent.update(Decision::Approved, &other.path);
        assert_eq!(consent.runtime_profile_digest(), "");
        assert_eq!(reason(consent.require_start(Some(&other.path))), RUNTIME_PROFILE_REQUIRED);
        assert_eq!(reason(consent.require_setup(Some(&folder.path))), CONSENT_SCOPE_MISMATCH);
    }

    #[test]
    fn consent_file_counts_only_when_it_is_whole() {
        let folder = TempFolder::new("consent file");
        let file = PathBuf::from(folder.file(CONSENT_FILE));
        assert_eq!(read_consent_file(&file), (Decision::Pending, String::new()));
        let write = |text: &str| std::fs::write(&file, text).unwrap();
        write("{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"approved\",\"scope\":\"C:\\\\game\\\\state\"}");
        assert_eq!(read_consent_file(&file), (Decision::Approved, "C:\\game\\state".to_string()));
        write("\u{feff}{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"cancelled\",\"scope\":\"C:\\\\game\\\\state\",\"note\":1}");
        assert_eq!(read_consent_file(&file), (Decision::Cancelled, "C:\\game\\state".to_string()));
        write("{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"denied\"}");
        assert_eq!(read_consent_file(&file), (Decision::Denied, String::new()));
        for broken in [
            "",
            "not json",
            "[\"approved\"]",
            "{\"decision\":\"approved\",\"scope\":\"C:\\\\game\\\\state\"}",
            "{\"schema\":\"story-grok-session-consent/v2\",\"decision\":\"approved\",\"scope\":\"C:\\\\game\\\\state\"}",
            "{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"approved\"}",
            "{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"approved\",\"scope\":7}",
            "{\"schema\":\"story-grok-session-consent/v1\",\"decision\":\"yes\",\"scope\":\"C:\\\\game\\\\state\"}",
            "{\"schema\":\"story-grok-session-consent/v1\",\"decision\":true,\"scope\":\"C:\\\\game\\\\state\"}",
        ] {
            write(broken);
            assert_eq!(read_consent_file(&file), (Decision::Pending, String::new()), "{broken}");
        }
        std::fs::write(&file, vec![b' '; MAX_CONSENT_BYTES as usize + 1]).unwrap();
        assert_eq!(read_consent_file(&file), (Decision::Pending, String::new()));
    }

    // tests/test_grok_runtime_profile.py: test_environment_inventory_does_not_claim_zero_discovered_skills
    #[test]
    fn inventory_does_not_claim_zero_discovered_skills() {
        let result = verify_story_runtime_inventory(&inventory()).unwrap();
        assert_eq!(result, Inventory { discovered_skills: 1, discovered_agents: 1, cli_version: "1.0.46".to_string() });
        let unnamed = with(&inventory(), |fields| fields.set("grokVersion", Val::str("")));
        assert_eq!(verify_story_runtime_inventory(&unnamed).unwrap().cli_version, "unknown");
    }

    // tests/test_grok_runtime_profile.py: test_active_hook_plugin_mcp_instruction_or_lsp_blocks
    #[test]
    fn active_hook_plugin_mcp_instruction_or_lsp_blocks() {
        for (field, counted) in
            [("plugins", "plugins"), ("hooks", "hooks"), ("mcpServers", "mcp"), ("projectInstructions", "instructions"), ("lspServers", "lsp")]
        {
            let raw = with(&inventory(), |fields| fields.set(field, json("[{\"name\":\"active\"}]")));
            assert_eq!(message(verify_story_runtime_inventory(&raw)), format!("Grok 실행 제한 실패: {counted}=1"), "{field}");
        }
        // 꺼 둔 플러그인과 MCP는 세지 않는다. 훅과 LSP는 꺼져 있다고 적혀 있어도 센다.
        let off = "[{\"name\":\"a\",\"disabled\":true},{\"name\":\"b\",\"enabled\":false}]";
        let raw = with(&inventory(), |fields| {
            fields.set("plugins", json(off));
            fields.set("mcpServers", json(off));
        });
        verify_story_runtime_inventory(&raw).unwrap();
        let raw = with(&inventory(), |fields| {
            fields.set("hooks", json(off));
            fields.set("lspServers", json("[{\"name\":\"c\",\"enabled\":false}]"));
        });
        assert_eq!(message(verify_story_runtime_inventory(&raw)), "Grok 실행 제한 실패: hooks=2, lsp=1");
    }

    // tests/test_grok_runtime_profile.py: test_missing_unknown_or_enabled_compatibility_blocks
    #[test]
    fn missing_unknown_or_enabled_compatibility_blocks() {
        let set_enabled = |value: Val| {
            cell_edit(&inventory(), |cells| {
                let mut cell = cells[0].as_dict().unwrap().clone();
                cell.set("enabled", value);
                cells[0] = Val::Dict(cell);
            })
        };
        for value in [Val::Null, Val::Bool(true)] {
            assert_eq!(message(verify_story_runtime_inventory(&set_enabled(value))), "Grok 외부 설정 검색이 꺼지지 않았습니다.");
        }
        let shorter = cell_edit(&inventory(), |cells| {
            cells.pop();
        });
        assert_eq!(message(verify_story_runtime_inventory(&shorter)), "Grok 호환 설정 목록이 불완전합니다.");
        // 수는 맞지만 한 칸이 두 번 나오고 한 칸이 빠졌다.
        let doubled = cell_edit(&inventory(), |cells| {
            let first = cells[0].clone();
            cells[12] = first;
        });
        assert_eq!(message(verify_story_runtime_inventory(&doubled)), "Grok 호환 설정 목록이 불완전합니다.");
        let no_compat = with(&inventory(), |fields| fields.set("externalCompat", Val::Null));
        assert_eq!(message(verify_story_runtime_inventory(&no_compat)), "Grok 호환 설정 목록이 불완전합니다.");
        let no_hooks = with(&inventory(), |fields| fields.set("hooks", Val::Null));
        assert_eq!(message(verify_story_runtime_inventory(&no_hooks)), "Grok 실행 설정 목록이 불완전합니다.");
        let odd_item = with(&inventory(), |fields| fields.set("agents", json("[\"builtin\"]")));
        assert_eq!(message(verify_story_runtime_inventory(&odd_item)), "Grok 실행 설정 항목을 확인할 수 없습니다.");
        assert_eq!(message(verify_story_runtime_inventory(&json("[]"))), "Grok 실행 설정 목록이 불완전합니다.");
    }

    /// Grok이 남긴 대화 폴더를 흉내 낸다. `tools`가 `None`이면 도구 정의 파일을 두지 않는다.
    pub(crate) fn write_native(folder: &Path, tools: Option<&str>, prompt: &str, profile: &Dict) {
        std::fs::create_dir_all(folder).unwrap();
        let tool_file = folder.join("tool_definitions.json");
        match tools {
            Some(tools) => std::fs::write(&tool_file, tools).unwrap(),
            None => {
                let _ = std::fs::remove_file(&tool_file);
            }
        }
        std::fs::write(folder.join("system_prompt.txt"), prompt).unwrap();
        let mut summary = Dict::new();
        summary.set("agentProfile", Val::Dict(profile.clone()));
        std::fs::write(folder.join("summary.json"), text_of(&Val::Dict(summary))).unwrap();
    }

    // tests/test_grok_runtime_profile.py: test_native_readback_rejects_tools_skills_or_prompt_injection
    #[test]
    fn native_readback_rejects_tools_skills_or_prompt_injection() {
        let temp = TempFolder::new("native readback");
        let folder = native_session_folder(Path::new(&temp.path), "C:\\game state\\grok-workspace", "native-id");
        assert!(folder.ends_with("sessions\\C%3A%5Cgame%20state%5Cgrok-workspace\\native-id"), "{}", folder.display());
        let prompt = DEFAULT_SYSTEM_PROMPT;
        let profile = story_runtime_profile(prompt);
        let verify = |folder: &Path| verify_native_profile(folder, prompt, &profile, false);

        write_native(&folder, Some("[]"), prompt, &profile);
        assert_eq!(verify(&folder).unwrap(), NativeEvidence { tool_definition_count: Some(0), sampled_tool_definitions_verified: true });
        // Windows 줄 끝과 앞뒤 빈칸은 지시가 달라진 것이 아니다.
        write_native(&folder, Some("[]"), &format!("  {prompt}\r\n"), &profile);
        verify(&folder).unwrap();

        const TOOLS_OR_PROMPT: &str = "Grok의 실제 도구·지시 제한이 적용되지 않았습니다. 모델 요청을 차단했습니다.";
        const SKILLS: &str = "Grok의 실제 스킬 제한이 적용되지 않았습니다. 모델 요청을 차단했습니다.";
        const TOOL_SETTINGS: &str = "Grok의 실제 도구 제한 설정이 적용되지 않았습니다. 모델 요청을 차단했습니다.";
        let changed = |edit: &dyn Fn(&mut Dict)| {
            let mut invalid = profile.clone();
            edit(&mut invalid);
            invalid
        };
        let cases: [(&str, Option<&str>, &str, Dict, &str); 9] = [
            ("tool", Some("[{\"name\":\"read_file\"}]"), prompt, profile.clone(), TOOLS_OR_PROMPT),
            ("tools-not-a-list", Some("{}"), prompt, profile.clone(), TOOLS_OR_PROMPT),
            ("skill", Some("[]"), prompt, changed(&|invalid| invalid.set("discoverSkills", Val::Bool(true))), SKILLS),
            ("prompt", Some("[]"), "foreign rules", profile.clone(), TOOLS_OR_PROMPT),
            ("missing-profile", Some("[]"), prompt, Dict::new(), TOOLS_OR_PROMPT),
            ("deny-list", Some("[]"), prompt, changed(&|invalid| invalid.set("disallowedTools", Val::List(Vec::new()))), TOOL_SETTINGS),
            (
                "tool-config",
                Some("[]"),
                prompt,
                changed(&|invalid| invalid.set("toolConfig", json("{\"tools\":[{\"id\":\"GrokBuild:bash\"}]}"))),
                TOOL_SETTINGS,
            ),
            (
                "tool-config-extra",
                Some("[]"),
                prompt,
                changed(&|invalid| invalid.set("toolConfig", json("{\"tools\":[{\"id\":\"GrokBuild:read_file\",\"allow\":true}]}"))),
                TOOL_SETTINGS,
            ),
            ("prompt-body", Some("[]"), prompt, changed(&|invalid| invalid.set("promptBody", Val::str("foreign rules"))), TOOL_SETTINGS),
        ];
        for (case, tools, written_prompt, written_profile, expected) in cases {
            write_native(&folder, tools, written_prompt, &written_profile);
            assert_eq!(message(verify(&folder)), expected, "{case}");
        }

        // 같은 이름의 설정이 두 번 보이면 어느 것이 적용됐는지 알 수 없다.
        write_native(&folder, Some("[]"), prompt, &profile);
        let twice = format!("{{\"agentProfile\":{0},\"history\":[{{\"profile\":{0}}}]}}", text_of(&Val::Dict(profile.clone())));
        std::fs::write(folder.join("summary.json"), twice).unwrap();
        assert_eq!(message(verify(&folder)), TOOLS_OR_PROMPT);

        const UNREADABLE: &str = "Grok의 실제 대화 실행 설정을 확인하지 못했습니다. 요청을 중단했습니다.";
        std::fs::write(folder.join("summary.json"), "{").unwrap();
        assert_eq!(message(verify(&folder)), UNREADABLE);
        std::fs::remove_file(folder.join("summary.json")).unwrap();
        assert_eq!(message(verify(&folder)), UNREADABLE);
        assert_eq!(message(verify(&folder.join("no-such-session"))), UNREADABLE);
    }

    // tests/test_grok_runtime_profile.py: test_fresh_native_session_verifies_profile_before_sampling_and_tools_afterward
    #[test]
    fn fresh_native_session_verifies_profile_before_sampling_and_tools_afterward() {
        let temp = TempFolder::new("native fresh");
        let folder = native_session_folder(Path::new(&temp.path), &temp.file("grok-workspace"), "fresh-id");
        let prompt = DEFAULT_SYSTEM_PROMPT;
        let profile = story_runtime_profile(prompt);
        write_native(&folder, None, prompt, &profile);
        assert_eq!(
            verify_native_profile(&folder, prompt, &profile, false).unwrap(),
            NativeEvidence { tool_definition_count: None, sampled_tool_definitions_verified: false }
        );
        assert_eq!(
            message(verify_native_profile(&folder, prompt, &profile, true)),
            "Grok의 실제 대화 실행 설정을 확인하지 못했습니다. 요청을 중단했습니다."
        );
        // `null`만 적힌 파일은 기록이 없는 것과 같다.
        std::fs::write(folder.join("tool_definitions.json"), "null").unwrap();
        assert!(verify_native_profile(&folder, prompt, &profile, true).is_err());
        std::fs::write(folder.join("tool_definitions.json"), "[]").unwrap();
        assert!(verify_native_profile(&folder, prompt, &profile, true).unwrap().sampled_tool_definitions_verified);
    }
}
