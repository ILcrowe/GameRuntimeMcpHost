//! 나르는 고리: 게임의 대기 목록에서 일을 하나 꺼내 AI 프로그램에 보내고, 답이나 실패를 게임에 넣는다.
//!
//! 한 번에 하나만 처리한다. 처리하는 동안에도 1초마다 그 일이 아직 열려 있는지와 게임이 있는지를 보고,
//! 아니면 AI 프로그램의 턴을 멈춘다.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::failure::{self, GENERATION_FAILED};
use super::game::{Game, GameError, Request};
use super::lifetime::GameWatch;
use super::settings::{self, Plan, Settings, ANTIGRAVITY, CLAUDE, CODEX, GROK, PRIMARY};
use crate::provider::antigravity::{AntigravityOptions, AntigravitySession};
use crate::provider::claude::{ClaudeOptions, ClaudeSession};
use crate::provider::codex::{CodexOptions, CodexSession, RequestCheck, TextObserver};
use crate::provider::grok::{GrokOptions, GrokSession};
use crate::provider::process::find_program;
use crate::provider::store::remaining_request_timeout;
use crate::provider::Failure;
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;

/// 대기 목록을 묻는 간격.
const POLL: Duration = Duration::from_millis(500);
/// 처리 중인 일이 아직 열려 있는지 묻는 간격.
const OPEN_CHECK: Duration = Duration::from_secs(1);
/// 쓰는 중인 글을 게임에 알리는 간격.
const PROGRESS_GAP: Duration = Duration::from_millis(250);
/// 게임이 받는 쓰는 중인 글의 길이 상한(UTF-16 단위).
const MAX_PROGRESS_UNITS: usize = 200_000;
const PENDING_LIMIT: u64 = 8;
/// 게임 프로세스를 직접 볼 수 없을 때, 게임에 닿지 못한 채 이만큼 지나면 끝난 것으로 본다.
const UNREACHABLE_LIMIT: Duration = Duration::from_secs(15);

/// Grok과 Antigravity의 작업 폴더를 두는 곳(상태 폴더 아래). 저장 범위가 바뀌어도 프로그램 하나를 함께 쓰므로 범위 폴더 밖에 둔다.
const TRANSPORT_FOLDER: &str = "connection";

const KIND_UNKNOWN: &str = "kind_unknown";
const OPTIONS_INVALID: &str = "options_invalid";
const SCOPE_INVALID: &str = "scope_invalid";
const DEADLINE_EXCEEDED: &str = "deadline_exceeded";

/// 일 하나를 처리한 결과.
enum Outcome {
    Done {
        result: PyStr,
        meta: PyStr,
    },
    Failed {
        code: &'static str,
        message: String,
    },
    /// 게임이 먼저 닫았거나 게임이 끝났다. 알릴 곳이 없다.
    Dropped(&'static str),
}

fn failed(code: &'static str, message: impl Into<String>) -> Outcome {
    Outcome::Failed { code, message: message.into() }
}

/// 턴을 기다리다 멈춘 까닭.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    None,
    RequestClosed,
    GameGone,
}

/// stderr에 적어도 되는 글자만 남긴다. 요청 ID와 종류는 게임이 준 값이다.
fn safe(text: &str) -> String {
    let kept: String =
        text.chars().take(64).map(|character| if character.is_ascii_alphanumeric() || "_.:-".contains(character) { character } else { '?' }).collect();
    if kept.is_empty() {
        "-".to_string()
    } else {
        kept
    }
}

/// 턴을 기다리는 동안 불리는 확인. 일이 닫혔거나 게임이 끝났으면 오류를 돌려줘 턴을 멈추게 한다.
fn open_check(game: Rc<Game>, watch: Rc<GameWatch>, id: String, stop: Rc<Cell<Stop>>) -> RequestCheck {
    let mut checked: Option<Instant> = None;
    Box::new(move || {
        if stop.get() == Stop::None && checked.is_some_and(|at| at.elapsed() < OPEN_CHECK) {
            return Ok(());
        }
        checked = Some(Instant::now());
        if stop.get() == Stop::None && watch.gone().is_some() {
            stop.set(Stop::GameGone);
        }
        // 게임에 닿지 못한 것은 닫힌 것이 아니다. 게임이 끝났는지는 위에서 본다.
        if stop.get() == Stop::None && game.open_ids().is_ok_and(|open| !open.contains(&id)) {
            stop.set(Stop::RequestClosed);
        }
        match stop.get() {
            Stop::None => Ok(()),
            Stop::RequestClosed => Err(Failure::Runtime("The game closed the request.".to_string())),
            Stop::GameGone => Err(Failure::Runtime("The game session ended.".to_string())),
        }
    })
}

/// 쓰는 중인 글을 게임에 알린다. 알리지 못해도 턴은 계속한다.
fn progress_sender(game: Rc<Game>, id: String) -> TextObserver {
    let mut sent: Option<Instant> = None;
    Box::new(move |text: &PyStr| {
        if sent.is_some_and(|at| at.elapsed() < PROGRESS_GAP) || text.to_wide().len() > MAX_PROGRESS_UNITS {
            return;
        }
        sent = Some(Instant::now());
        let _ = game.progress(&id, text);
    })
}

/// 정한 대로 Codex에 턴을 보낸다.
fn generate(session: &mut CodexSession, plan: &Plan, content: &str) -> Result<Dict, Failure> {
    let (model, effort, schema) = (plan.model.as_str(), plan.reasoning_effort.as_str(), &plan.output_schema);
    if plan.conversation != PRIMARY {
        return session.generate_utility(&plan.conversation, content, schema, model, effort);
    }
    if let Some(history) = &plan.seed_history {
        return session.generate_seeded(content, history, schema, model, effort);
    }
    if let Some((thread, turn)) = &plan.fork_through {
        session.fork_primary_through(thread, turn, model, effort)?;
    }
    session.generate(content, schema, model, effort)
}

/// 턴이 답 없이 끝난 까닭을 게임에 알릴 결과로 바꾼다.
fn failure_outcome(stop: Stop, failure: &Failure, deadline_limited: bool) -> Outcome {
    match stop {
        Stop::RequestClosed => Outcome::Dropped("closed"),
        Stop::GameGone => Outcome::Dropped("game_gone"),
        Stop::None if failure.is_timeout() && deadline_limited => failed(DEADLINE_EXCEEDED, "The deadline passed before the provider CLI finished."),
        Stop::None => {
            let (code, message) = failure::classify(failure);
            failed(code, message)
        }
    }
}

/// 답과 함께 게임에 돌려주는 정보의 공통 칸.
fn answer_meta(provider: &str, plan: &Plan, session_id: &str) -> Dict {
    let mut meta = Dict::new();
    meta.set("provider", Val::str(provider));
    meta.set("conversation", Val::str(&plan.conversation));
    meta.set("sessionId", Val::str(session_id));
    meta
}

fn done(answer: Dict, meta: Dict) -> Outcome {
    Outcome::Done { result: pyjson::dumps(&Val::Dict(answer), pyjson::LINE), meta: pyjson::dumps(&Val::Dict(meta), pyjson::LINE) }
}

/// 켜 둔 Codex와 그것이 쓰는 범위 폴더.
struct CodexWorker {
    scope_folder: PathBuf,
    session: CodexSession,
}

/// 켜 둔 Claude와 그것이 쓰는 범위 폴더.
struct ClaudeWorker {
    scope_folder: PathBuf,
    session: ClaudeSession,
}

pub struct Pump {
    settings: Settings,
    state_root: PathBuf,
    game: Rc<Game>,
    watch: Rc<GameWatch>,
    codex: Option<CodexWorker>,
    /// 켜 둔 Grok. 범위가 바뀌어도 끄지 않고 대화만 바꾼다.
    grok: Option<GrokSession>,
    claude: Option<ClaudeWorker>,
    /// 켜 둔 Antigravity. 범위가 바뀌어도 끄지 않고 대화만 바꾼다.
    antigravity: Option<AntigravitySession>,
    /// 처리는 끝났는데 게임에 닿지 못해 알리지 못한 결과. 그 일이 다시 보이면 다시 만들지 않고 이것을 보낸다.
    unreported: HashMap<String, Outcome>,
    /// 게임이 결과를 받지 않는 일. 대기 목록에서 사라질 때까지 건너뛴다.
    skipped: HashSet<String>,
}

impl Pump {
    pub fn new(settings: Settings, state_root: PathBuf, game: Rc<Game>, watch: Rc<GameWatch>) -> Pump {
        Pump { settings, state_root, game, watch, codex: None, grok: None, claude: None, antigravity: None, unreported: HashMap::new(), skipped: HashSet::new() }
    }

    /// 게임이 끝날 때까지 돈다. 끝난 까닭을 돌려준다.
    pub fn run(&mut self) -> &'static str {
        let mut unreachable_since: Option<Instant> = None;
        let reason = loop {
            if let Some(reason) = self.watch.gone() {
                break reason;
            }
            match self.game.pending(PENDING_LIMIT) {
                Ok(requests) => {
                    unreachable_since = None;
                    self.unreported.retain(|id, _| requests.iter().any(|request| request.id == *id));
                    self.skipped.retain(|id| requests.iter().any(|request| request.id == *id));
                    if let Some(request) = requests.iter().find(|request| !self.skipped.contains(&request.id)) {
                        self.handle(request);
                        // 기다리는 일이 더 있을 수 있으니 쉬지 않고 다시 묻는다.
                        continue;
                    }
                }
                Err(GameError::Unreachable(_)) => {
                    let since = *unreachable_since.get_or_insert_with(Instant::now);
                    if !self.watch.watches_process() && since.elapsed() >= UNREACHABLE_LIMIT {
                        break "game unreachable";
                    }
                }
                Err(GameError::Refused { .. }) => unreachable_since = None,
            }
            std::thread::sleep(POLL);
        };
        self.close();
        reason
    }

    fn close(&mut self) {
        self.close_codex();
        if let Some(mut session) = self.grok.take() {
            session.close();
        }
        self.close_claude();
        if let Some(mut session) = self.antigravity.take() {
            session.close();
        }
    }

    fn close_claude(&mut self) {
        if let Some(mut worker) = self.claude.take() {
            worker.session.close();
        }
    }

    fn close_codex(&mut self) {
        if let Some(mut worker) = self.codex.take() {
            worker.session.close();
        }
    }

    fn handle(&mut self, request: &Request) {
        let started = Instant::now();
        let outcome = match self.unreported.remove(&request.id) {
            Some(outcome) => outcome,
            None => self.answer(request),
        };
        let code = self.report(request, outcome);
        // 요청 내용과 답은 적지 않는다.
        eprintln!("agent: request={} kind={} code={code} ms={}", safe(&request.id), safe(&request.kind), started.elapsed().as_millis());
    }

    /// 결과를 게임에 넣고, 진단에 적을 코드를 돌려준다.
    fn report(&mut self, request: &Request, outcome: Outcome) -> &'static str {
        let (sent, code) = match &outcome {
            Outcome::Done { result, meta } => (self.game.submit(&request.id, result, meta), "ok"),
            Outcome::Failed { code, message } => (self.game.fail(&request.id, code, message), *code),
            Outcome::Dropped(reason) => return reason,
        };
        match sent {
            Ok(()) => code,
            Err(error) if error.is_closed_request() => "closed",
            Err(GameError::Unreachable(_)) => {
                self.unreported.insert(request.id.clone(), outcome);
                "report_pending"
            }
            Err(refused) => {
                // 게임이 답을 받지 않았다. 같은 일을 다시 만들지 않게 실패로 닫고, 그것도 안 되면 건너뛴다.
                let closed = matches!(outcome, Outcome::Done { .. })
                    && self.game.fail(&request.id, GENERATION_FAILED, &format!("The game refused the answer ({}).", refused.describe())).is_ok();
                if !closed {
                    self.skipped.insert(request.id.clone());
                }
                "report_refused"
            }
        }
    }

    /// 일 하나를 처리한다. 종류·옵션·범위가 틀리면 AI 프로그램을 띄우지 않고 그 일만 닫는다.
    fn answer(&mut self, request: &Request) -> Outcome {
        let Some(kind) = self.settings.kind(&request.kind) else {
            return failed(KIND_UNKNOWN, "The agent settings file does not list this kind.");
        };
        let plan = match self.settings.plan(kind, &request.options) {
            Ok(plan) => plan,
            Err(problem) => return failed(OPTIONS_INVALID, problem),
        };
        let folder = match settings::scope_folder(&self.state_root, &request.scope) {
            Ok(folder) => folder,
            Err(problem) => return failed(SCOPE_INVALID, problem),
        };
        let allowed = plan.timeout_seconds as f64;
        let Ok(seconds) = remaining_request_timeout(request.deadline_unix_ms, allowed) else {
            return failed(DEADLINE_EXCEEDED, "The deadline passed before the provider CLI could start.");
        };
        match plan.provider.as_str() {
            CODEX => self.answer_with_codex(request, &plan, &folder, seconds, seconds < allowed),
            GROK => self.answer_with_grok(request, &plan, &folder, seconds, seconds < allowed),
            CLAUDE => self.answer_with_claude(request, &plan, &folder, seconds, seconds < allowed),
            ANTIGRAVITY => self.answer_with_antigravity(request, &plan, &folder, seconds, seconds < allowed),
            other => failed(OPTIONS_INVALID, format!("provider {other} is not available")),
        }
    }

    fn answer_with_codex(&mut self, request: &Request, plan: &Plan, folder: &Path, seconds: f64, deadline_limited: bool) -> Outcome {
        let stop = Rc::new(Cell::new(Stop::None));
        let check = open_check(self.game.clone(), self.watch.clone(), request.id.clone(), stop.clone());
        let observer = progress_sender(self.game.clone(), request.id.clone());
        let session = match self.codex_for(folder) {
            Ok(session) => session,
            Err(failure) => {
                let (code, message) = failure::classify(&failure);
                return failed(code, message);
            }
        };
        session.set_timeout_seconds(seconds);
        session.request_wait_check = Some(check);
        session.on_primary_text = Some(observer);
        let generated = generate(session, plan, &request.content);
        session.request_wait_check = None;
        session.on_primary_text = None;

        match generated {
            Ok(answer) => {
                let mut meta = answer_meta(CODEX, plan, session.session_id());
                if plan.conversation == PRIMARY {
                    meta.set("turnId", Val::str(session.last_completed_turn_id()));
                }
                meta.set("model", Val::str(session.last_requested_model()));
                meta.set("confirmedModel", Val::str(session.last_confirmed_model()));
                done(answer, meta)
            }
            Err(failure) => failure_outcome(stop.get(), &failure, deadline_limited),
        }
    }

    /// Grok에 턴을 보낸다. 범위가 앞의 요청과 다르면 Grok은 그대로 두고 대화만 그 범위의 것으로 바꾼다.
    fn answer_with_grok(&mut self, request: &Request, plan: &Plan, folder: &Path, seconds: f64, deadline_limited: bool) -> Outcome {
        let stop = Rc::new(Cell::new(Stop::None));
        let check = open_check(self.game.clone(), self.watch.clone(), request.id.clone(), stop.clone());
        let session = match self.grok_for(folder) {
            Ok(session) => session,
            Err(failure) => {
                let (code, message) = failure::classify(&failure);
                return failed(code, message);
            }
        };
        session.set_timeout_seconds(seconds);
        // 켜기·대화 열기처럼 턴 앞에 하는 일도 게임이 준 기한 안에서만 기다린다.
        session.request_deadline_unix_ms = request.deadline_unix_ms;
        session.request_wait_check = Some(check);
        let (model, effort, schema) = (plan.model.as_str(), plan.reasoning_effort.as_str(), &plan.output_schema);
        let generated = session.switch_scope(folder).and_then(|()| {
            if plan.conversation == PRIMARY {
                session.generate(&request.content, schema, model, effort)
            } else {
                session.generate_utility(&plan.conversation, &request.content, schema, model, effort)
            }
        });
        session.request_wait_check = None;
        session.request_deadline_unix_ms = 0;

        match generated {
            Ok(answer) => {
                let mut meta = answer_meta(GROK, plan, session.session_id());
                meta.set("model", Val::str(session.last_requested_model()));
                meta.set("confirmedModel", Val::str(session.last_confirmed_model()));
                meta.set("confirmedReasoningEffort", Val::str(session.last_confirmed_reasoning_effort()));
                done(answer, meta)
            }
            Err(failure) => {
                let passed = failure.is_timeout() && remaining_request_timeout(request.deadline_unix_ms, seconds).is_err();
                failure_outcome(stop.get(), &failure, deadline_limited || passed)
            }
        }
    }

    fn answer_with_claude(&mut self, request: &Request, plan: &Plan, folder: &Path, seconds: f64, deadline_limited: bool) -> Outcome {
        let stop = Rc::new(Cell::new(Stop::None));
        let check = open_check(self.game.clone(), self.watch.clone(), request.id.clone(), stop.clone());
        let observer = progress_sender(self.game.clone(), request.id.clone());
        let session = match self.claude_for(folder) {
            Ok(session) => session,
            Err(failure) => {
                let (code, message) = failure::classify(&failure);
                return failed(code, message);
            }
        };
        session.set_timeout_seconds(seconds);
        session.request_wait_check = Some(check);
        session.on_primary_text = Some(observer);
        let (model, effort, schema) = (plan.model.as_str(), plan.reasoning_effort.as_str(), &plan.output_schema);
        let generated = if plan.conversation == PRIMARY {
            session.generate(&request.content, schema, model, effort)
        } else {
            session.generate_utility(&plan.conversation, &request.content, schema, model, effort)
        };
        session.request_wait_check = None;
        session.on_primary_text = None;

        match generated {
            Ok(answer) => {
                let mut meta = answer_meta(CLAUDE, plan, session.session_id());
                meta.set("model", Val::str(session.last_requested_model()));
                meta.set("confirmedModel", Val::str(session.last_confirmed_model()));
                done(answer, meta)
            }
            Err(failure) => failure_outcome(stop.get(), &failure, deadline_limited),
        }
    }

    /// Antigravity에 턴을 보낸다. 범위가 앞의 요청과 다르면 Antigravity는 그대로 두고 대화만 그 범위의 것으로 바꾼다.
    fn answer_with_antigravity(&mut self, request: &Request, plan: &Plan, folder: &Path, seconds: f64, deadline_limited: bool) -> Outcome {
        let stop = Rc::new(Cell::new(Stop::None));
        let check = open_check(self.game.clone(), self.watch.clone(), request.id.clone(), stop.clone());
        let observer = progress_sender(self.game.clone(), request.id.clone());
        let session = match self.antigravity_for(folder) {
            Ok(session) => session,
            Err(failure) => {
                let (code, message) = failure::classify(&failure);
                return failed(code, message);
            }
        };
        session.set_timeout_seconds(seconds);
        // 켜기·대화 열기처럼 턴 앞에 하는 일도 게임이 준 기한 안에서만 기다린다.
        session.request_deadline_unix_ms = request.deadline_unix_ms;
        session.request_wait_check = Some(check);
        session.on_primary_text = Some(observer);
        let (model, effort, schema) = (plan.model.as_str(), plan.reasoning_effort.as_str(), &plan.output_schema);
        let generated = session.switch_scope(folder).and_then(|()| {
            if plan.conversation == PRIMARY {
                session.generate(&request.content, schema, model, effort)
            } else {
                session.generate_utility(&plan.conversation, &request.content, schema, model, effort)
            }
        });
        session.request_wait_check = None;
        session.on_primary_text = None;
        session.request_deadline_unix_ms = 0;

        match generated {
            Ok(answer) => {
                let mut meta = answer_meta(ANTIGRAVITY, plan, session.session_id());
                meta.set("model", Val::str(session.last_requested_model()));
                meta.set("confirmedModel", Val::str(session.last_confirmed_model()));
                meta.set("confirmedReasoningEffort", Val::str(session.last_confirmed_reasoning_effort()));
                done(answer, meta)
            }
            Err(failure) => {
                let passed = failure.is_timeout() && remaining_request_timeout(request.deadline_unix_ms, seconds).is_err();
                failure_outcome(stop.get(), &failure, deadline_limited || passed)
            }
        }
    }

    /// 켜 둘 Antigravity 세션. 처음 부를 때 그 범위 폴더로 만든다. Antigravity는 여기서 띄우지 않는다.
    fn antigravity_for(&mut self, folder: &Path) -> Result<&mut AntigravitySession, Failure> {
        if self.antigravity.is_none() {
            let configured = self.settings.antigravity.as_ref().ok_or_else(|| Failure::Runtime("Antigravity is not configured.".to_string()))?;
            let command = match &configured.command {
                Some(command) => Some(
                    find_program(command, std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                        .ok_or_else(|| Failure::Os("The configured Antigravity CLI command was not found.".to_string()))?,
                ),
                None => None,
            };
            let mut options = AntigravityOptions {
                command,
                model: configured.model.clone(),
                reasoning_effort: configured.reasoning_effort.clone(),
                stateless_utility_channels: self.settings.stateless_conversations.clone(),
                transport_root: Some(self.state_root.join(TRANSPORT_FOLDER)),
                ..AntigravityOptions::default()
            };
            if let Some(system_prompt) = &configured.system_prompt {
                options.system_prompt = system_prompt.clone();
            }
            self.antigravity = Some(AntigravitySession::new(folder, options)?);
        }
        self.antigravity.as_mut().ok_or_else(|| Failure::Runtime("Antigravity is not configured.".to_string()))
    }

    /// 이 범위 폴더를 쓰는 Claude 세션. 범위가 바뀌면 앞의 것을 닫고 새로 만든다.
    /// Claude는 여기서 띄우지 않는다. 첫 턴을 보낼 때 뜬다.
    fn claude_for(&mut self, folder: &Path) -> Result<&mut ClaudeSession, Failure> {
        if self.claude.as_ref().is_some_and(|worker| worker.scope_folder != folder) {
            self.close_claude();
        }
        if self.claude.is_none() {
            let configured = self.settings.claude.as_ref().ok_or_else(|| Failure::Runtime("Claude is not configured.".to_string()))?;
            let command = match &configured.command {
                Some(command) => Some(
                    find_program(command, std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                        .ok_or_else(|| Failure::Os("The configured Claude Code CLI command was not found.".to_string()))?,
                ),
                None => None,
            };
            let mut options = ClaudeOptions {
                command,
                model: configured.model.clone(),
                reasoning_effort: configured.reasoning_effort.clone(),
                stateless_utility_channels: self.settings.stateless_conversations.clone(),
                ..ClaudeOptions::default()
            };
            if let Some(system_prompt) = &configured.system_prompt {
                options.system_prompt = system_prompt.clone();
            }
            let session = ClaudeSession::new(folder, options)?;
            self.claude = Some(ClaudeWorker { scope_folder: folder.to_path_buf(), session });
        }
        match self.claude.as_mut() {
            Some(worker) => Ok(&mut worker.session),
            None => Err(Failure::Runtime("Claude is not configured.".to_string())),
        }
    }

    /// 켜 둘 Grok 세션. 처음 부를 때 그 범위 폴더로 만든다. Grok은 여기서 띄우지 않는다.
    fn grok_for(&mut self, folder: &Path) -> Result<&mut GrokSession, Failure> {
        if self.grok.is_none() {
            let configured = self.settings.grok.as_ref().ok_or_else(|| Failure::Runtime("Grok is not configured.".to_string()))?;
            let command = match &configured.command {
                Some(command) => Some(
                    find_program(command, std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                        .ok_or_else(|| Failure::Os("The configured Grok CLI command was not found.".to_string()))?,
                ),
                None => None,
            };
            let mut options = GrokOptions {
                command,
                transport_root: Some(self.state_root.join(TRANSPORT_FOLDER)),
                ..GrokOptions::default()
            };
            if let Some(system_prompt) = &configured.system_prompt {
                options.system_prompt = system_prompt.clone();
            }
            self.grok = Some(GrokSession::new(folder, options)?);
        }
        self.grok.as_mut().ok_or_else(|| Failure::Runtime("Grok is not configured.".to_string()))
    }

    /// 이 범위 폴더를 쓰는 Codex 세션. 범위가 바뀌면 앞의 것을 닫고 새로 만든다.
    /// Codex는 여기서 띄우지 않는다. 첫 턴을 보낼 때 뜬다.
    fn codex_for(&mut self, folder: &Path) -> Result<&mut CodexSession, Failure> {
        if self.codex.as_ref().is_some_and(|worker| worker.scope_folder != folder) {
            self.close_codex();
        }
        if self.codex.is_none() {
            let configured = self.settings.codex.as_ref().ok_or_else(|| Failure::Runtime("Codex is not configured.".to_string()))?;
            // 설정에 적힌 프로그램은 띄우기 전에 찾아 둔다. 이름만 적혀 있으면 PATH에서 찾는다(`codex` → `codex.cmd`).
            // 없는 `.cmd`를 그대로 띄우면 `cmd.exe`가 대신 떠서 죽으므로 "설치되지 않음"을 알 수 없다.
            let command = match &configured.command {
                Some(command) => Some(
                    find_program(command, std::env::var_os("PATH").as_deref(), std::env::var("PATHEXT").ok().as_deref())
                        .ok_or_else(|| Failure::Os("The configured Codex CLI command was not found.".to_string()))?,
                ),
                None => None,
            };
            let options = CodexOptions {
                command,
                base_instructions: configured.base_instructions.clone(),
                disable_mcp_servers: configured.disable_mcp_servers,
                stateless_utility_channels: self.settings.stateless_conversations.clone(),
                enable_role_history: configured.role_history,
                ..CodexOptions::default()
            };
            let session = CodexSession::new(folder, options)?;
            self.codex = Some(CodexWorker { scope_folder: folder.to_path_buf(), session });
        }
        match self.codex.as_mut() {
            Some(worker) => Ok(&mut worker.session),
            None => Err(Failure::Runtime("Codex is not configured.".to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::safe;

    #[test]
    fn diagnostics_keep_plain_characters_only() {
        assert_eq!(safe("a1b2-c3_d.e:f"), "a1b2-c3_d.e:f");
        assert_eq!(safe("turn\r\nagent: request=x code=ok"), "turn??agent:?request?x?code?ok");
        assert_eq!(safe("가\u{1b}[31m"), "???31m");
        assert_eq!(safe(""), "-");
        assert_eq!(safe(&"a".repeat(100)).len(), 64);
    }
}
