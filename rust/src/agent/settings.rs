//! 게임 개발자가 쓰는 설정 파일, 요청마다 붙는 옵션, 범위(`scope`)를 읽고 검사한다.
//!
//! 모르는 이름이나 틀린 값은 고쳐 읽지 않고 거절한다. 설정 파일이 틀리면 시작하지 않고,
//! 옵션이나 범위가 틀리면 그 요청만 닫는다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

/// 이야기가 이어지는 본 대화의 이름.
pub const PRIMARY: &str = "primary";
pub const CODEX: &str = "codex";
pub const GROK: &str = "grok";
pub const CLAUDE: &str = "claude";
pub const ANTIGRAVITY: &str = "antigravity";

const DEFAULT_TIMEOUT_SECONDS: u64 = 105;
const TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 10..=3600;
const DEFAULT_REASONING_EFFORT: &str = "medium";
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SEED_MESSAGES: usize = 200;
const WINDOWS_DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4",
    "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// 영문·숫자와 `extra`의 글자로만 된, 1자 이상 `max`자 이하의 글인가.
fn made_of(text: &str, extra: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.chars().all(|character| character.is_ascii_alphanumeric() || extra.contains(character))
}

fn is_model_text(text: &str) -> bool {
    made_of(text, "._:-", 64)
}

fn is_conversation_name(text: &str) -> bool {
    made_of(text, "_-", 64)
}

fn is_saved_id(text: &str) -> bool {
    made_of(text, "_.:-", 128)
}

/// `/`로 나눈 상대 경로의 부분들. 폴더 밖으로 나가거나 Windows가 달리 읽는 이름은 거절한다.
fn safe_parts(relative: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = relative.split('/').collect();
    let safe = |part: &&str| {
        made_of(part, "_.-", 64)
            && *part != "."
            && *part != ".."
            // Windows는 끝의 점을 떼고 읽는다.
            && !part.ends_with('.')
            // `nul`, `nul.txt`는 파일이 아니라 장치다.
            && !WINDOWS_DEVICE_NAMES.contains(&part.split('.').next().unwrap_or("").to_ascii_lowercase().as_str())
    };
    parts.iter().all(safe).then_some(parts)
}

/// 범위 하나가 쓰는 폴더. 빈 범위는 `unscoped`, 그 밖에는 `scopes/<범위>`다. 폴더를 만들지는 않는다.
pub fn scope_folder(state_root: &Path, scope: &str) -> Result<PathBuf, String> {
    if scope.is_empty() {
        return Ok(state_root.join("unscoped"));
    }
    let parts = safe_parts(scope).ok_or(
        "scope must be a relative folder: parts of letters, digits, '_', '-' and '.', separated by '/', without '..', a trailing dot or a device name",
    )?;
    Ok(parts.iter().fold(state_root.join("scopes"), |folder, part| folder.join(part)))
}

/// JSON 객체 하나를 이름으로 읽는다. 다 읽은 뒤 `finish`가 읽지 않은 이름을 거절한다.
struct Fields<'a> {
    place: String,
    dict: &'a Dict,
    read: Vec<&'static str>,
}

impl<'a> Fields<'a> {
    fn new(place: &str, value: &'a Val) -> Result<Self, String> {
        let dict = value.as_dict().ok_or_else(|| format!("{place} must be an object"))?;
        Ok(Fields { place: place.to_string(), dict, read: Vec::new() })
    }

    fn value(&mut self, key: &'static str) -> Option<&'a Val> {
        self.read.push(key);
        self.dict.get(key).filter(|value| !value.is_null())
    }

    fn text(&mut self, key: &'static str) -> Result<Option<String>, String> {
        match self.value(key) {
            None => Ok(None),
            Some(Val::Str(text)) => Ok(Some(text.to_string_lossy())),
            Some(_) => Err(format!("{}.{key} must be text", self.place)),
        }
    }

    fn checked_text(&mut self, key: &'static str, check: fn(&str) -> bool, rule: &str) -> Result<Option<String>, String> {
        match self.text(key)? {
            Some(text) if !check(&text) => Err(format!("{}.{key} {rule}", self.place)),
            other => Ok(other),
        }
    }

    /// 모델이나 추론량처럼 비워 둘 수 있는 글. 없거나 빈 글이면 빈 글이다.
    fn optional_model_text(&mut self, key: &'static str) -> Result<String, String> {
        match self.text(key)? {
            None => Ok(String::new()),
            Some(text) if text.is_empty() || is_model_text(&text) => Ok(text),
            Some(_) => Err(format!("{}.{key} {MODEL_RULE}", self.place)),
        }
    }

    fn flag(&mut self, key: &'static str, default: bool) -> Result<bool, String> {
        match self.value(key) {
            None => Ok(default),
            Some(Val::Bool(flag)) => Ok(*flag),
            Some(_) => Err(format!("{}.{key} must be true or false", self.place)),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self.dict.iter().find(|(key, _)| !self.read.iter().any(|read| key.eq_str(read))) {
            Some((key, _)) => Err(format!("{} has an unknown name: {}", self.place, key.to_string_lossy())),
            None => Ok(()),
        }
    }
}

const MODEL_RULE: &str = "may use letters, digits, '.', '_', '-' and ':' only (1 to 64)";
const CONVERSATION_RULE: &str = "may use letters, digits, '_' and '-' only (1 to 64)";

fn read_json_object(file: &Path, place: &str) -> Result<Val, String> {
    let size = std::fs::metadata(file).map_err(|error| format!("{place} could not be read: {error}"))?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{place} is larger than {MAX_FILE_BYTES} bytes"));
    }
    let bytes = std::fs::read(file).map_err(|error| format!("{place} could not be read: {error}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{place} is not UTF-8 text"))?;
    let value = pyjson::loads(&PyStr::from(text.strip_prefix('\u{feff}').unwrap_or(&text)))
        .map_err(|error| format!("{place} is not valid JSON: {}", error.message.to_string_lossy()))?;
    if value.as_dict().is_none() {
        return Err(format!("{place} must be a JSON object"));
    }
    Ok(value)
}

pub struct CodexSettings {
    /// Codex 실행 파일. 없으면 PATH에서 찾는다.
    pub command: Option<String>,
    pub model: String,
    pub reasoning_effort: String,
    pub disable_mcp_servers: bool,
    pub base_instructions: Option<String>,
    /// 요청이 역할 기록(`seedHistory`)을 넣어 새 대화를 만들 수 있게 한다.
    pub role_history: bool,
}

impl CodexSettings {
    fn read(value: &Val) -> Result<Self, String> {
        let mut fields = Fields::new("providers.codex", value)?;
        let settings = CodexSettings {
            command: fields.text("command")?.filter(|command| !command.is_empty()),
            // 모델을 비워 두면 Codex가 그때그때 고른 모델로 돈다. 게임 결과가 달라지므로 적게 한다.
            model: fields.checked_text("model", is_model_text, MODEL_RULE)?.ok_or("providers.codex.model is required")?,
            reasoning_effort: fields
                .checked_text("reasoningEffort", is_model_text, MODEL_RULE)?
                .unwrap_or_else(|| DEFAULT_REASONING_EFFORT.to_string()),
            disable_mcp_servers: fields.flag("disableMcpServers", true)?,
            base_instructions: fields.text("baseInstructions")?.filter(|text| !text.is_empty()),
            role_history: fields.flag("roleHistory", false)?,
        };
        fields.finish()?;
        Ok(settings)
    }
}

pub struct GrokSettings {
    /// Grok 실행 파일. 없으면 PATH에서 찾는다.
    pub command: Option<String>,
    /// 비워 두면 Grok이 고른 모델로 돈다.
    pub model: String,
    /// 비워 두면 추론량을 건드리지 않는다. `default`는 Grok이 그 모델의 기본이라고 알린 값이다.
    pub reasoning_effort: String,
    /// 비워 두면 모듈의 기본 지시를 쓴다.
    pub system_prompt: Option<String>,
}

impl GrokSettings {
    fn read(value: &Val) -> Result<Self, String> {
        let mut fields = Fields::new("providers.grok", value)?;
        let settings = GrokSettings {
            command: fields.text("command")?.filter(|command| !command.is_empty()),
            model: fields.optional_model_text("model")?,
            reasoning_effort: fields.optional_model_text("reasoningEffort")?,
            system_prompt: fields.text("systemPrompt")?.filter(|text| !text.trim().is_empty()),
        };
        fields.finish()?;
        Ok(settings)
    }
}

pub struct ClaudeSettings {
    /// Claude Code 실행 파일. 없으면 PATH에서 찾는다.
    pub command: Option<String>,
    pub model: String,
    /// 비워 두면 추론량을 넘기지 않는다. Claude Code가 정한 기본으로 돈다.
    pub reasoning_effort: String,
    /// 비워 두면 모듈의 기본 지시를 쓴다.
    pub system_prompt: Option<String>,
}

impl ClaudeSettings {
    fn read(value: &Val) -> Result<Self, String> {
        let mut fields = Fields::new("providers.claude", value)?;
        let settings = ClaudeSettings {
            command: fields.text("command")?.filter(|command| !command.is_empty()),
            // Codex와 같은 까닭으로 모델을 적게 한다. 비워 두면 그때그때 고른 모델로 돌아 게임 결과가 달라진다.
            model: fields.checked_text("model", is_model_text, MODEL_RULE)?.ok_or("providers.claude.model is required")?,
            reasoning_effort: fields.optional_model_text("reasoningEffort")?,
            system_prompt: fields.text("systemPrompt")?.filter(|text| !text.trim().is_empty()),
        };
        fields.finish()?;
        Ok(settings)
    }
}

pub struct AntigravitySettings {
    /// Antigravity 실행 파일. 없으면 PATH에서 `agy`를 찾는다.
    pub command: Option<String>,
    pub model: String,
    /// 비워 두면 추론량을 건드리지 않는다. Antigravity가 그 모델에 정한 기본으로 돈다.
    pub reasoning_effort: String,
    /// 비워 두면 모듈의 기본 지시를 쓴다. Antigravity의 기본 지시문 뒤에 붙는다.
    pub system_prompt: Option<String>,
}

impl AntigravitySettings {
    fn read(value: &Val) -> Result<Self, String> {
        let mut fields = Fields::new("providers.antigravity", value)?;
        let settings = AntigravitySettings {
            command: fields.text("command")?.filter(|command| !command.is_empty()),
            // Codex와 같은 까닭으로 모델을 적게 한다. 비워 두면 그때그때 고른 모델로 돌아 게임 결과가 달라진다.
            model: fields.checked_text("model", is_model_text, MODEL_RULE)?.ok_or("providers.antigravity.model is required")?,
            reasoning_effort: fields.optional_model_text("reasoningEffort")?,
            system_prompt: fields.text("systemPrompt")?.filter(|text| !text.trim().is_empty()),
        };
        fields.finish()?;
        Ok(settings)
    }
}

/// 게임이 보내는 일의 종류 하나.
pub struct Kind {
    pub provider: String,
    pub conversation: String,
    pub timeout_seconds: u64,
    /// 답이 따라야 하는 JSON Schema. 없으면 빈 객체다.
    pub output_schema: Dict,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

pub struct Settings {
    pub codex: Option<CodexSettings>,
    pub grok: Option<GrokSettings>,
    pub claude: Option<ClaudeSettings>,
    pub antigravity: Option<AntigravitySettings>,
    kinds: HashMap<String, Kind>,
    /// 요청마다 새로 열고 버리는 대화의 이름.
    pub stateless_conversations: Vec<String>,
}

/// 요청 하나를 어떻게 처리할지 정한 것. 옵션 > 종류 > AI 프로그램 설정 순으로 고른다.
pub struct Plan {
    pub provider: String,
    pub conversation: String,
    pub model: String,
    pub reasoning_effort: String,
    pub output_schema: Dict,
    pub seed_history: Option<Vec<Val>>,
    /// 저장된 대화의 (대화 ID, 턴 ID). 그 턴까지를 떠서 본 대화로 삼는다.
    pub fork_through: Option<(String, String)>,
    pub timeout_seconds: u64,
}

impl Settings {
    pub fn load(file: &Path) -> Result<Settings, String> {
        let root = read_json_object(file, "agent settings file")?;
        let folder = file.parent().unwrap_or(Path::new("."));
        let mut fields = Fields::new("agent settings", &root)?;

        let mut codex = None;
        let mut providers = Fields::new("providers", fields.value("providers").ok_or("providers is required")?)?;
        if let Some(value) = providers.value(CODEX) {
            codex = Some(CodexSettings::read(value)?);
        }
        let mut grok = None;
        if let Some(value) = providers.value(GROK) {
            grok = Some(GrokSettings::read(value)?);
        }
        let mut claude = None;
        if let Some(value) = providers.value(CLAUDE) {
            claude = Some(ClaudeSettings::read(value)?);
        }
        let mut antigravity = None;
        if let Some(value) = providers.value(ANTIGRAVITY) {
            antigravity = Some(AntigravitySettings::read(value)?);
        }
        providers.finish()?;
        let configured: Vec<&str> = codex
            .iter()
            .map(|_| CODEX)
            .chain(grok.iter().map(|_| GROK))
            .chain(claude.iter().map(|_| CLAUDE))
            .chain(antigravity.iter().map(|_| ANTIGRAVITY))
            .collect();
        let default_provider = match fields.text("defaultProvider")? {
            Some(name) if configured.contains(&name.as_str()) => name,
            Some(name) => return Err(format!("defaultProvider names a provider that is not listed: {name}")),
            None if configured.len() == 1 => configured[0].to_string(),
            None => return Err("defaultProvider is required unless exactly one provider is listed".to_string()),
        };

        let listed = fields.value("kinds").and_then(Val::as_dict).filter(|kinds| !kinds.is_empty()).ok_or("kinds must list at least one kind")?;
        let mut kinds = HashMap::new();
        let mut stateless_conversations = Vec::new();
        let mut kept_conversations = Vec::new();
        for (name, value) in listed.iter() {
            let name = name.to_string_lossy();
            let place = format!("kinds.{name}");
            let mut kind_fields = Fields::new(&place, value)?;
            let provider = kind_fields.text("provider")?.unwrap_or_else(|| default_provider.clone());
            if !configured.contains(&provider.as_str()) {
                return Err(format!("{place}.provider names a provider that is not listed: {provider}"));
            }
            let conversation =
                kind_fields.checked_text("conversation", is_conversation_name, CONVERSATION_RULE)?.unwrap_or_else(|| PRIMARY.to_string());
            let stateless = kind_fields.flag("stateless", false)?;
            if stateless && conversation == PRIMARY {
                return Err(format!("{place}.stateless cannot be used with the primary conversation"));
            }
            // Grok의 보조 대화는 Grok이 켜져 있는 동안 이어진다. 요청마다 열고 버리는 길은 Grok에만 없다.
            if stateless && provider == GROK {
                return Err(format!("{place}.stateless is not available for the grok provider"));
            }
            if stateless { &mut stateless_conversations } else { &mut kept_conversations }.push(conversation.clone());
            let timeout_seconds = match kind_fields.value("timeoutSeconds") {
                None => DEFAULT_TIMEOUT_SECONDS,
                Some(Val::Int(seconds)) if seconds.to_u64().is_some_and(|seconds| TIMEOUT_RANGE.contains(&seconds)) => {
                    seconds.to_u64().unwrap_or(DEFAULT_TIMEOUT_SECONDS)
                }
                Some(_) => return Err(format!("{place}.timeoutSeconds must be a whole number from 10 to 3600")),
            };
            let output_schema = match kind_fields.text("outputSchemaFile")? {
                None => Dict::new(),
                Some(relative) => {
                    let parts = safe_parts(&relative)
                        .ok_or_else(|| format!("{place}.outputSchemaFile must be a relative path inside the folder of the settings file"))?;
                    let schema_file = parts.iter().fold(folder.to_path_buf(), |path, part| path.join(part));
                    read_json_object(&schema_file, &format!("{place}.outputSchemaFile"))?.as_dict().cloned().unwrap_or_default()
                }
            };
            let kind = Kind {
                provider,
                conversation,
                timeout_seconds,
                output_schema,
                model: kind_fields.checked_text("model", is_model_text, MODEL_RULE)?,
                reasoning_effort: kind_fields.checked_text("reasoningEffort", is_model_text, MODEL_RULE)?,
            };
            kind_fields.finish()?;
            kinds.insert(name, kind);
        }
        if let Some(both) = stateless_conversations.iter().find(|name| kept_conversations.contains(name)) {
            return Err(format!("conversation {both} is stateless in one kind and kept in another"));
        }
        stateless_conversations.sort();
        stateless_conversations.dedup();
        fields.finish()?;
        Ok(Settings { codex, grok, claude, antigravity, kinds, stateless_conversations })
    }

    pub fn kind(&self, name: &str) -> Option<&Kind> {
        self.kinds.get(name)
    }

    fn provider_defaults(&self, provider: &str) -> Option<(&str, &str, bool)> {
        match provider {
            CODEX => self.codex.as_ref().map(|codex| (codex.model.as_str(), codex.reasoning_effort.as_str(), codex.role_history)),
            GROK => self.grok.as_ref().map(|grok| (grok.model.as_str(), grok.reasoning_effort.as_str(), false)),
            CLAUDE => self.claude.as_ref().map(|claude| (claude.model.as_str(), claude.reasoning_effort.as_str(), false)),
            ANTIGRAVITY => self.antigravity.as_ref().map(|antigravity| (antigravity.model.as_str(), antigravity.reasoning_effort.as_str(), false)),
            _ => None,
        }
    }

    /// 종류의 설정에 요청 옵션을 얹는다. `options`는 게임이 보낸 값 그대로다(JSON 객체를 적은 글, 또는 빈 글).
    pub fn plan(&self, kind: &Kind, options: &Val) -> Result<Plan, String> {
        let parsed;
        let options = match options {
            Val::Null => None,
            Val::Str(text) if text.is_blank() => None,
            Val::Str(text) => {
                parsed = pyjson::loads(text).map_err(|error| format!("options is not valid JSON: {}", error.message.to_string_lossy()))?;
                Some(&parsed)
            }
            other => Some(other),
        };
        let empty = Val::Dict(Dict::new());
        let mut fields = Fields::new("options", options.unwrap_or(&empty))?;

        let provider = fields.text("provider")?.unwrap_or_else(|| kind.provider.clone());
        let (default_model, default_effort, role_history) =
            self.provider_defaults(&provider).ok_or_else(|| format!("options.provider names a provider that is not listed: {provider}"))?;
        let conversation =
            fields.checked_text("conversation", is_conversation_name, CONVERSATION_RULE)?.unwrap_or_else(|| kind.conversation.clone());
        // 종류에 적힌 모델과 추론량은 그 종류의 AI 프로그램에 맞춘 값이다. 요청이 다른 AI 프로그램을 고르면 따라가지 않는다.
        let same_provider = provider == kind.provider;
        // Grok은 모델과 추론량을 비워 둘 수 있다. 그때는 빈 글로 두고 Grok이 고른 것을 쓴다.
        let model = fields
            .checked_text("model", is_model_text, MODEL_RULE)?
            .or_else(|| kind.model.clone().filter(|_| same_provider))
            .unwrap_or_else(|| default_model.to_string());
        let reasoning_effort = fields
            .checked_text("reasoningEffort", is_model_text, MODEL_RULE)?
            .or_else(|| kind.reasoning_effort.clone().filter(|_| same_provider))
            .unwrap_or_else(|| default_effort.to_string());
        let output_schema = match fields.value("outputSchema") {
            None => kind.output_schema.clone(),
            Some(Val::Dict(schema)) => schema.clone(),
            Some(_) => return Err("options.outputSchema must be an object".to_string()),
        };

        let seed_history = match fields.value("seedHistory") {
            None => None,
            Some(Val::List(messages)) if messages.len() <= MAX_SEED_MESSAGES => {
                for message in messages {
                    let mut message_fields = Fields::new("options.seedHistory[]", message)?;
                    let role = message_fields.text("role")?.unwrap_or_default();
                    let content = message_fields.text("content")?.unwrap_or_default();
                    message_fields.finish()?;
                    if !(role == "user" || role == "assistant") || content.trim().is_empty() {
                        return Err("options.seedHistory must hold non-empty user/assistant text only".to_string());
                    }
                }
                Some(messages.clone())
            }
            Some(_) => return Err(format!("options.seedHistory must be a list of at most {MAX_SEED_MESSAGES} messages")),
        };
        let fork_through = match fields.value("forkThrough") {
            None => None,
            Some(value) => {
                let rule = "may use letters, digits, '_', '.', ':' and '-' only (1 to 128)";
                let mut fork_fields = Fields::new("options.forkThrough", value)?;
                let thread = fork_fields.checked_text("threadId", is_saved_id, rule)?.ok_or("options.forkThrough.threadId is required")?;
                let turn = fork_fields.checked_text("turnId", is_saved_id, rule)?.ok_or("options.forkThrough.turnId is required")?;
                fork_fields.finish()?;
                Some((thread, turn))
            }
        };
        fields.finish()?;

        if seed_history.is_some() && fork_through.is_some() {
            return Err("options.seedHistory and options.forkThrough cannot be used together".to_string());
        }
        // 기록을 넣어 새 대화를 만들거나 저장된 대화를 떠 오는 것은 Codex에만 있다.
        if provider != CODEX && (seed_history.is_some() || fork_through.is_some()) {
            return Err(format!("options.seedHistory and options.forkThrough are not available for the {provider} provider"));
        }
        if provider == GROK && self.stateless_conversations.contains(&conversation) {
            return Err(format!("conversation {conversation} is stateless, which is not available for the grok provider"));
        }
        if (seed_history.is_some() || fork_through.is_some()) && conversation != PRIMARY {
            return Err("options.seedHistory and options.forkThrough work on the primary conversation only".to_string());
        }
        if seed_history.is_some() && !role_history {
            return Err("options.seedHistory needs roleHistory enabled for the provider in the settings file".to_string());
        }
        Ok(Plan { provider, conversation, model, reasoning_effort, output_schema, seed_history, fork_through, timeout_seconds: kind.timeout_seconds })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testkit::TempFolder;

    const BASIC: &str = r#"{
        "providers": { "codex": { "model": "gpt-5.1-codex", "roleHistory": true } },
        "kinds": {
            "turn": { "timeoutSeconds": 60, "outputSchemaFile": "schemas/turn.schema.json" },
            "summary": { "conversation": "summary", "stateless": true, "model": "small:1", "reasoningEffort": "low" },
            "note": { "conversation": "notes" }
        }
    }"#;

    fn load(text: &str) -> Result<Settings, String> {
        let folder = TempFolder::new("agent settings");
        std::fs::create_dir_all(Path::new(&folder.path).join("schemas")).unwrap();
        folder.write("schemas/turn.schema.json", r#"{"type":"object","required":["answer"]}"#);
        folder.write("list.json", "[1]");
        Settings::load(Path::new(&folder.write("agent.json", text)))
    }

    fn refused(text: &str) -> String {
        load(text).err().unwrap_or_else(|| panic!("settings were accepted: {text}"))
    }

    fn options(text: &str) -> Val {
        Val::str(text)
    }

    /// 저장소에 둔 설정 견본이 지금의 읽기 규칙을 그대로 통과하는지 본다.
    #[test]
    fn example_settings_file_is_accepted() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/agent-settings.example.json");
        let settings = Settings::load(&example).unwrap_or_else(|problem| panic!("{}: {problem}", example.display()));
        assert!(settings.codex.is_some());
        let turn = settings.kind("turn").unwrap();
        assert_eq!((turn.provider.as_str(), turn.conversation.as_str(), turn.timeout_seconds), ("codex", "primary", 105));
        let summary = settings.kind("summary").unwrap();
        assert_eq!((summary.conversation.as_str(), summary.timeout_seconds), ("summary", 60));
        assert_eq!(settings.stateless_conversations, ["summary"]);
    }

    #[test]
    fn settings_file_is_read_with_defaults() {
        let settings = load(BASIC).unwrap();
        let codex = settings.codex.as_ref().unwrap();
        assert_eq!(codex.model, "gpt-5.1-codex");
        assert_eq!(codex.reasoning_effort, "medium");
        assert!(codex.disable_mcp_servers);
        assert!(codex.command.is_none());
        assert_eq!(settings.stateless_conversations, ["summary"]);

        let turn = settings.kind("turn").unwrap();
        assert_eq!((turn.provider.as_str(), turn.conversation.as_str(), turn.timeout_seconds), ("codex", "primary", 60));
        assert!(turn.output_schema.get("required").is_some());
        let summary = settings.kind("summary").unwrap();
        assert_eq!((summary.conversation.as_str(), summary.timeout_seconds), ("summary", 105));
        assert!(summary.output_schema.is_empty());
        assert!(settings.kind("other").is_none());
    }

    #[test]
    fn wrong_settings_are_refused() {
        let cases = [
            ("[]", "must be a JSON object"),
            ("{", "not valid JSON"),
            (r#"{"kinds":{"a":{}}}"#, "providers is required"),
            (r#"{"providers":{},"kinds":{"a":{}}}"#, "defaultProvider is required"),
            (r#"{"providers":{"codex":{}},"kinds":{"a":{}}}"#, "providers.codex.model is required"),
            (r#"{"providers":{"codex":{"model":""}},"kinds":{"a":{}}}"#, "providers.codex.model may use"),
            (r#"{"providers":{"codex":{"model":"a b"}},"kinds":{"a":{}}}"#, "providers.codex.model may use"),
            (r#"{"providers":{"codex":{"model":"m","sandbox":"off"}},"kinds":{"a":{}}}"#, "unknown name: sandbox"),
            (r#"{"providers":{"codex":{"model":"m"},"grok":{}},"kinds":{"a":{}}}"#, "defaultProvider is required"),
            (r#"{"providers":{"grok":{"model":"a b"}},"kinds":{"a":{}}}"#, "providers.grok.model may use"),
            (r#"{"providers":{"grok":{"reasoningEffort":"hi gh"}},"kinds":{"a":{}}}"#, "providers.grok.reasoningEffort may use"),
            (r#"{"providers":{"grok":{"disableMcpServers":false}},"kinds":{"a":{}}}"#, "unknown name: disableMcpServers"),
            (r#"{"providers":{"grok":{"sourceHome":"C:/x"}},"kinds":{"a":{}}}"#, "unknown name: sourceHome"),
            (r#"{"providers":{"grok":{"systemPrompt":7}},"kinds":{"a":{}}}"#, "providers.grok.systemPrompt must be text"),
            (r#"{"providers":{"grok":{}},"kinds":{"a":{"conversation":"x","stateless":true}}}"#, "not available for the grok provider"),
            (
                r#"{"providers":{"codex":{"model":"m"},"grok":{}},"defaultProvider":"codex","kinds":{"a":{"provider":"grok","conversation":"x","stateless":true}}}"#,
                "not available for the grok provider",
            ),
            (r#"{"providers":{"claude":{}},"kinds":{"a":{}}}"#, "providers.claude.model is required"),
            (r#"{"providers":{"claude":{"model":"a b"}},"kinds":{"a":{}}}"#, "providers.claude.model may use"),
            (r#"{"providers":{"claude":{"model":"m","reasoningEffort":"hi gh"}},"kinds":{"a":{}}}"#, "providers.claude.reasoningEffort may use"),
            (r#"{"providers":{"claude":{"model":"m","tools":"default"}},"kinds":{"a":{}}}"#, "unknown name: tools"),
            (r#"{"providers":{"claude":{"model":"m","systemPrompt":7}},"kinds":{"a":{}}}"#, "providers.claude.systemPrompt must be text"),
            (r#"{"providers":{"codex":{"model":"m"},"claude":{"model":"m"}},"kinds":{"a":{}}}"#, "defaultProvider is required"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"provider":"claude"}}}"#, "not listed: claude"),
            (r#"{"providers":{"antigravity":{}},"kinds":{"a":{}}}"#, "providers.antigravity.model is required"),
            (r#"{"providers":{"antigravity":{"model":"a b"}},"kinds":{"a":{}}}"#, "providers.antigravity.model may use"),
            (r#"{"providers":{"antigravity":{"model":"m","reasoningEffort":"hi gh"}},"kinds":{"a":{}}}"#, "providers.antigravity.reasoningEffort may use"),
            (r#"{"providers":{"antigravity":{"model":"m","toolPermission":"always-proceed"}},"kinds":{"a":{}}}"#, "unknown name: toolPermission"),
            (r#"{"providers":{"antigravity":{"model":"m","systemPrompt":7}},"kinds":{"a":{}}}"#, "providers.antigravity.systemPrompt must be text"),
            (r#"{"providers":{"codex":{"model":"m"},"antigravity":{"model":"m"}},"kinds":{"a":{}}}"#, "defaultProvider is required"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"provider":"antigravity"}}}"#, "not listed: antigravity"),
            (r#"{"providers":{"codex":{"model":"m"},"other":{}},"kinds":{"a":{}}}"#, "unknown name: other"),
            (r#"{"providers":{"codex":{"model":"m"}},"defaultProvider":"grok","kinds":{"a":{}}}"#, "not listed: grok"),
            (r#"{"providers":{"codex":{"model":"m"}}}"#, "at least one kind"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{}}"#, "at least one kind"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{}},"extra":1}"#, "unknown name: extra"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"provider":"grok"}}}"#, "not listed: grok"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"timeoutSeconds":9}}}"#, "from 10 to 3600"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"timeoutSeconds":"60"}}}"#, "from 10 to 3600"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"stateless":true}}}"#, "primary conversation"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"conversation":"a/b"}}}"#, "conversation may use"),
            (
                r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"conversation":"x","stateless":true},"b":{"conversation":"x"}}}"#,
                "stateless in one kind and kept in another",
            ),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"outputSchemaFile":"../turn.json"}}}"#, "inside the folder"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"outputSchemaFile":"C:/turn.json"}}}"#, "inside the folder"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"outputSchemaFile":"missing.json"}}}"#, "could not be read"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"outputSchemaFile":"list.json"}}}"#, "must be a JSON object"),
            (r#"{"providers":{"codex":{"model":"m"}},"kinds":{"a":{"prompt":"x"}}}"#, "unknown name: prompt"),
        ];
        for (text, expected) in cases {
            let problem = refused(text);
            assert!(problem.contains(expected), "{text}\n  said: {problem}\n  expected: {expected}");
        }
    }

    #[test]
    fn options_override_the_kind_and_the_kind_overrides_the_provider() {
        let settings = load(BASIC).unwrap();
        let turn = settings.kind("turn").unwrap();
        let plain = settings.plan(turn, &options("")).unwrap();
        assert_eq!((plain.model.as_str(), plain.reasoning_effort.as_str(), plain.conversation.as_str()), ("gpt-5.1-codex", "medium", "primary"));
        assert_eq!(plain.timeout_seconds, 60);
        assert!(plain.output_schema.get("required").is_some());
        assert!(plain.seed_history.is_none() && plain.fork_through.is_none());

        let summary = settings.plan(settings.kind("summary").unwrap(), &Val::Null).unwrap();
        assert_eq!((summary.model.as_str(), summary.reasoning_effort.as_str(), summary.conversation.as_str()), ("small:1", "low", "summary"));

        let chosen = settings
            .plan(turn, &options(r#"{"model":"big-2","reasoningEffort":"high","conversation":"side","outputSchema":{"type":"object"}}"#))
            .unwrap();
        assert_eq!((chosen.model.as_str(), chosen.reasoning_effort.as_str(), chosen.conversation.as_str()), ("big-2", "high", "side"));
        assert!(chosen.output_schema.get("required").is_none());

        let seeded = settings.plan(turn, &options(r#"{"seedHistory":[{"role":"user","content":"hi"},{"role":"assistant","content":"yo"}]}"#));
        assert_eq!(seeded.unwrap().seed_history.unwrap().len(), 2);
        let forked = settings.plan(turn, &options(r#"{"forkThrough":{"threadId":"thread-1","turnId":"turn:2"}}"#)).unwrap();
        assert_eq!(forked.fork_through.unwrap(), ("thread-1".to_string(), "turn:2".to_string()));
    }

    #[test]
    fn wrong_options_are_refused() {
        let settings = load(BASIC).unwrap();
        let turn = settings.kind("turn").unwrap();
        let cases = [
            ("[]", "options must be an object"),
            ("{", "not valid JSON"),
            (r#"{"sandbox":"danger-full-access"}"#, "unknown name: sandbox"),
            (r#"{"command":"calc.exe"}"#, "unknown name: command"),
            (r#"{"provider":"grok"}"#, "not listed: grok"),
            (r#"{"model":"a b"}"#, "options.model may use"),
            (r#"{"model":"a\"b"}"#, "options.model may use"),
            (r#"{"model":7}"#, "options.model must be text"),
            (r#"{"reasoningEffort":"high;rm"}"#, "options.reasoningEffort may use"),
            (r#"{"conversation":"../x"}"#, "options.conversation may use"),
            (r#"{"outputSchema":"x"}"#, "options.outputSchema must be an object"),
            (r#"{"seedHistory":{}}"#, "must be a list"),
            (r#"{"seedHistory":[{"role":"system","content":"x"}]}"#, "user/assistant text only"),
            (r#"{"seedHistory":[{"role":"user","content":"  "}]}"#, "user/assistant text only"),
            (r#"{"seedHistory":[{"role":"user","content":"x","name":"y"}]}"#, "unknown name: name"),
            (r#"{"forkThrough":{"threadId":"a"}}"#, "turnId is required"),
            (r#"{"forkThrough":{"threadId":"a/b","turnId":"c"}}"#, "threadId may use"),
            (r#"{"forkThrough":{"threadId":"a","turnId":"c"},"seedHistory":[]}"#, "cannot be used together"),
            (r#"{"conversation":"side","seedHistory":[]}"#, "primary conversation only"),
            (r#"{"conversation":"side","forkThrough":{"threadId":"a","turnId":"c"}}"#, "primary conversation only"),
        ];
        for (text, expected) in cases {
            let problem = settings.plan(turn, &options(text)).err().unwrap_or_else(|| panic!("options were accepted: {text}"));
            assert!(problem.contains(expected), "{text}\n  said: {problem}\n  expected: {expected}");
        }

        let without_history = load(r#"{"providers":{"codex":{"model":"m"}},"kinds":{"turn":{}}}"#).unwrap();
        let problem = without_history.plan(without_history.kind("turn").unwrap(), &options(r#"{"seedHistory":[]}"#)).err().unwrap();
        assert!(problem.contains("roleHistory"), "{problem}");
    }

    #[test]
    fn grok_can_be_listed_alone_or_beside_codex() {
        let alone = load(r#"{"providers":{"grok":{}},"kinds":{"turn":{},"note":{"conversation":"notes","model":"grok-4.7"}}}"#).unwrap();
        assert!(alone.codex.is_none());
        let grok = alone.grok.as_ref().unwrap();
        assert!(grok.command.is_none() && grok.model.is_empty() && grok.reasoning_effort.is_empty() && grok.system_prompt.is_none());
        let turn = alone.kind("turn").unwrap();
        assert_eq!(turn.provider, "grok");
        // 모델과 추론량을 적지 않으면 빈 글이다. Grok이 고른 것으로 돈다.
        let plain = alone.plan(turn, &options("")).unwrap();
        assert_eq!((plain.provider.as_str(), plain.model.as_str(), plain.reasoning_effort.as_str()), ("grok", "", ""));
        let note = alone.plan(alone.kind("note").unwrap(), &options(r#"{"reasoningEffort":"default"}"#)).unwrap();
        assert_eq!((note.conversation.as_str(), note.model.as_str(), note.reasoning_effort.as_str()), ("notes", "grok-4.7", "default"));

        let both = load(
            r#"{"providers":{"codex":{"model":"m","roleHistory":true},
                "grok":{"command":"grok","model":"","reasoningEffort":"high","systemPrompt":"Answer for this game."}},
                "defaultProvider":"codex",
                "kinds":{"turn":{},"talk":{"provider":"grok"},"summary":{"conversation":"summary","stateless":true}}}"#,
        )
        .unwrap();
        let grok = both.grok.as_ref().unwrap();
        assert_eq!((grok.command.as_deref(), grok.reasoning_effort.as_str()), (Some("grok"), "high"));
        assert_eq!(grok.system_prompt.as_deref(), Some("Answer for this game."));
        assert_eq!(both.kind("turn").unwrap().provider, "codex");
        let talk = both.kind("talk").unwrap();
        assert_eq!(both.plan(talk, &options("")).unwrap().reasoning_effort, "high");
        // 요청이 AI 프로그램을 바꿔 고를 수 있다.
        let moved = both.plan(both.kind("turn").unwrap(), &options(r#"{"provider":"grok"}"#)).unwrap();
        assert_eq!((moved.provider.as_str(), moved.model.as_str()), ("grok", ""));
        // 종류에 적힌 모델과 추론량은 그 종류의 AI 프로그램 것이라, 요청이 다른 AI 프로그램을 고르면 따라가지 않는다.
        let pinned = load(
            r#"{"providers":{"codex":{"model":"m","reasoningEffort":"low"},"claude":{"model":"c"}},
                "defaultProvider":"codex",
                "kinds":{"turn":{"model":"m-big","reasoningEffort":"high"}}}"#,
        )
        .unwrap();
        let turn = pinned.kind("turn").unwrap();
        let kept = pinned.plan(turn, &options(r#"{"provider":"codex"}"#)).unwrap();
        assert_eq!((kept.provider.as_str(), kept.model.as_str(), kept.reasoning_effort.as_str()), ("codex", "m-big", "high"));
        let other = pinned.plan(turn, &options(r#"{"provider":"claude"}"#)).unwrap();
        assert_eq!((other.provider.as_str(), other.model.as_str(), other.reasoning_effort.as_str()), ("claude", "c", ""));
        let chosen = pinned.plan(turn, &options(r#"{"provider":"claude","model":"c-2","reasoningEffort":"low"}"#)).unwrap();
        assert_eq!((chosen.model.as_str(), chosen.reasoning_effort.as_str()), ("c-2", "low"));

        // Codex에만 있는 것은 Grok에서 거절한다.
        let cases = [
            (r#"{"seedHistory":[{"role":"user","content":"hi"}]}"#, "not available for the grok provider"),
            (r#"{"forkThrough":{"threadId":"a","turnId":"b"}}"#, "not available for the grok provider"),
            (r#"{"conversation":"summary"}"#, "is stateless"),
        ];
        for (text, expected) in cases {
            let problem = both.plan(talk, &options(text)).err().unwrap_or_else(|| panic!("options were accepted: {text}"));
            assert!(problem.contains(expected), "{text}\n  said: {problem}\n  expected: {expected}");
        }
    }

    #[test]
    fn claude_can_be_listed_alone_or_beside_the_others() {
        let alone = load(
            r#"{"providers":{"claude":{"model":"claude-sonnet-5-6"}},
                "kinds":{"turn":{},"note":{"conversation":"notes","reasoningEffort":"low"},"summary":{"conversation":"summary","stateless":true}}}"#,
        )
        .unwrap();
        let claude = alone.claude.as_ref().unwrap();
        assert!(claude.command.is_none() && claude.reasoning_effort.is_empty() && claude.system_prompt.is_none());
        assert_eq!(alone.kind("turn").unwrap().provider, "claude");
        // 추론량을 적지 않으면 빈 글이다. Claude Code가 정한 기본으로 돈다.
        let plain = alone.plan(alone.kind("turn").unwrap(), &options("")).unwrap();
        assert_eq!((plain.provider.as_str(), plain.model.as_str(), plain.reasoning_effort.as_str()), ("claude", "claude-sonnet-5-6", ""));
        let note = alone.plan(alone.kind("note").unwrap(), &options(r#"{"model":"claude-haiku-5-5"}"#)).unwrap();
        assert_eq!((note.conversation.as_str(), note.model.as_str(), note.reasoning_effort.as_str()), ("notes", "claude-haiku-5-5", "low"));
        // 한 번 쓰고 버리는 대화는 Claude에도 있다.
        assert_eq!(alone.stateless_conversations, ["summary"]);
        assert_eq!(alone.plan(alone.kind("summary").unwrap(), &options("")).unwrap().conversation, "summary");

        let all = load(
            r#"{"providers":{"codex":{"model":"m","roleHistory":true},"grok":{},
                "claude":{"command":"claude","model":"claude-sonnet-5-6","reasoningEffort":"high","systemPrompt":"Answer for this game."}},
                "defaultProvider":"codex",
                "kinds":{"turn":{},"talk":{"provider":"claude"}}}"#,
        )
        .unwrap();
        let claude = all.claude.as_ref().unwrap();
        assert_eq!((claude.command.as_deref(), claude.system_prompt.as_deref()), (Some("claude"), Some("Answer for this game.")));
        let talk = all.kind("talk").unwrap();
        assert_eq!(all.plan(talk, &options("")).unwrap().reasoning_effort, "high");
        // 요청이 AI 프로그램을 바꿔 고를 수 있다.
        let moved = all.plan(all.kind("turn").unwrap(), &options(r#"{"provider":"claude"}"#)).unwrap();
        assert_eq!((moved.provider.as_str(), moved.model.as_str()), ("claude", "claude-sonnet-5-6"));

        // Codex에만 있는 것은 Claude에서 거절한다.
        let cases = [
            (r#"{"seedHistory":[{"role":"user","content":"hi"}]}"#, "not available for the claude provider"),
            (r#"{"forkThrough":{"threadId":"a","turnId":"b"}}"#, "not available for the claude provider"),
        ];
        for (text, expected) in cases {
            let problem = all.plan(talk, &options(text)).err().unwrap_or_else(|| panic!("options were accepted: {text}"));
            assert!(problem.contains(expected), "{text}\n  said: {problem}\n  expected: {expected}");
        }
    }

    #[test]
    fn antigravity_can_be_listed_alone_or_beside_the_others() {
        let alone = load(
            r#"{"providers":{"antigravity":{"model":"gemini-4-hydrogen"}},
                "kinds":{"turn":{},"note":{"conversation":"notes","reasoningEffort":"low"},"summary":{"conversation":"summary","stateless":true}}}"#,
        )
        .unwrap();
        let antigravity = alone.antigravity.as_ref().unwrap();
        assert!(antigravity.command.is_none() && antigravity.reasoning_effort.is_empty() && antigravity.system_prompt.is_none());
        assert_eq!(alone.kind("turn").unwrap().provider, "antigravity");
        // 추론량을 적지 않으면 빈 글이다. Antigravity가 그 모델에 정한 기본으로 돈다.
        let plain = alone.plan(alone.kind("turn").unwrap(), &options("")).unwrap();
        assert_eq!((plain.provider.as_str(), plain.model.as_str(), plain.reasoning_effort.as_str()), ("antigravity", "gemini-4-hydrogen", ""));
        let note = alone.plan(alone.kind("note").unwrap(), &options(r#"{"model":"gemini-4-neon"}"#)).unwrap();
        assert_eq!((note.conversation.as_str(), note.model.as_str(), note.reasoning_effort.as_str()), ("notes", "gemini-4-neon", "low"));
        // 한 번 쓰고 버리는 대화는 Antigravity에도 있다.
        assert_eq!(alone.stateless_conversations, ["summary"]);
        assert_eq!(alone.plan(alone.kind("summary").unwrap(), &options("")).unwrap().conversation, "summary");

        let all = load(
            r#"{"providers":{"codex":{"model":"m","roleHistory":true},"grok":{},"claude":{"model":"c"},
                "antigravity":{"command":"agy","model":"gemini-4-hydrogen","reasoningEffort":"high","systemPrompt":"Answer for this game."}},
                "defaultProvider":"codex",
                "kinds":{"turn":{},"talk":{"provider":"antigravity"}}}"#,
        )
        .unwrap();
        let antigravity = all.antigravity.as_ref().unwrap();
        assert_eq!((antigravity.command.as_deref(), antigravity.system_prompt.as_deref()), (Some("agy"), Some("Answer for this game.")));
        let talk = all.kind("talk").unwrap();
        assert_eq!(all.plan(talk, &options("")).unwrap().reasoning_effort, "high");
        // 요청이 AI 프로그램을 바꿔 고를 수 있다.
        let moved = all.plan(all.kind("turn").unwrap(), &options(r#"{"provider":"antigravity"}"#)).unwrap();
        assert_eq!((moved.provider.as_str(), moved.model.as_str()), ("antigravity", "gemini-4-hydrogen"));

        // Codex에만 있는 것은 Antigravity에서 거절한다.
        let cases = [
            (r#"{"seedHistory":[{"role":"user","content":"hi"}]}"#, "not available for the antigravity provider"),
            (r#"{"forkThrough":{"threadId":"a","turnId":"b"}}"#, "not available for the antigravity provider"),
        ];
        for (text, expected) in cases {
            let problem = all.plan(talk, &options(text)).err().unwrap_or_else(|| panic!("options were accepted: {text}"));
            assert!(problem.contains(expected), "{text}\n  said: {problem}\n  expected: {expected}");
        }
    }

    #[test]
    fn scope_stays_inside_the_state_folder() {
        let root = Path::new("C:/state");
        assert_eq!(scope_folder(root, "").unwrap(), root.join("unscoped"));
        assert_eq!(scope_folder(root, "scenario_1/slot_2/run-3.a").unwrap(), root.join("scopes").join("scenario_1").join("slot_2").join("run-3.a"));
        let refused = [
            "..", "a/../b", "/a", "a/", "a//b", "C:/a", "C:a", "a\\b", "\\\\server\\share", ".", "a/.", "a.", "a/b.", "nul", "a/NUL", "con.txt",
            "COM1", "lpt9.log", "a b", "가", "a*", "a?b", "a:b", "~/a", "%TEMP%",
        ];
        for scope in refused {
            assert!(scope_folder(root, scope).is_err(), "scope was accepted: {scope}");
        }
        assert!(scope_folder(root, &"a".repeat(64)).is_ok());
        assert!(scope_folder(root, &"a".repeat(65)).is_err());
    }
}
