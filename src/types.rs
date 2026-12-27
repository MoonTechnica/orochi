use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Who is behind the model. A name, and an open set: an ACP agent may be driven by a vendor
/// nobody here has written a policy for, and making it claim to be one of three would put its
/// runs in another vendor's learning strata and price them by another vendor's tiers. The name
/// is held inline so the type stays `Copy` -- it is threaded through every candidate, record,
/// closure and map key there is -- and short, because it is an identifier and nothing else. It
/// serializes as the plain string it always was, so records written before the set opened
/// deserialize unchanged.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Provider([u8; Provider::MAX]);

impl Provider {
    pub const MAX: usize = 24;
    pub const OPENAI: Self = Self::literal("openai");
    pub const ANTHROPIC: Self = Self::literal("anthropic");
    pub const GOOGLE: Self = Self::literal("google");
    pub const OPENCODE: Self = Self::literal("opencode");
    /// A name written in this source; invalid ones fail to compile.
    const fn literal(name: &str) -> Self {
        let bytes = name.as_bytes();
        assert!(
            !bytes.is_empty() && bytes.len() <= Self::MAX,
            "provider name"
        );
        let mut out = [0u8; Self::MAX];
        let mut i = 0;
        while i < bytes.len() {
            assert!(valid(bytes[i], i == 0), "provider name");
            out[i] = bytes[i];
            i += 1;
        }
        Self(out)
    }
    /// A name from config, a stored record or an agent: lowercase ASCII, starting with a letter.
    pub fn new(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes.len() > Self::MAX {
            return None;
        }
        let mut out = [0u8; Self::MAX];
        for (index, byte) in bytes.iter().enumerate() {
            if !valid(*byte, index == 0) {
                return None;
            }
            out[index] = *byte;
        }
        Some(Self(out))
    }
    pub fn as_str(&self) -> &str {
        let len = self.0.iter().position(|b| *b == 0).unwrap_or(Self::MAX);
        std::str::from_utf8(&self.0[..len]).unwrap_or_default()
    }
}
const fn valid(byte: u8, first: bool) -> bool {
    byte.is_ascii_lowercase() || !first && (byte.is_ascii_digit() || byte == b'-' || byte == b'_')
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl Serialize for Provider {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::new(&name).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid provider name (lowercase ASCII, at most {} characters): {name}",
                Self::MAX
            ))
        })
    }
}

/// What an agent can do that ACP says nothing about: drive a browser, reach the open internet,
/// make an image. The protocol advertises none of the three -- `promptCapabilities` says only
/// what a *prompt* may carry, which is whether an image can be sent to the agent and not
/// whether one can be asked of it -- so they come from what the user configured for the agent
/// and from what the agent itself declares in `_meta["orochi.dev/capabilities"]` on
/// `initialize`, in the shape Orochi's other extensions already use. Undeclared is not the same
/// as absent: where nobody claims a capability the requirement is dropped rather than left to
/// empty the field in silence (`scorer::candidates`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Abilities {
    pub browser: bool,
    pub web: bool,
    pub image: bool,
    /// Drive an iOS Simulator or an Android emulator: Orochi's own tools, wherever they reach the agent.
    pub simulator: bool,
}
impl Abilities {
    pub fn or(self, other: Self) -> Self {
        Self {
            browser: self.browser || other.browser,
            web: self.web || other.web,
            image: self.image || other.image,
            simulator: self.simulator || other.simulator,
        }
    }
    /// Everything this task needs is here.
    pub fn covers(self, task: &TaskDescriptor) -> bool {
        (!task.requires_browser || self.browser)
            && (!task.requires_web || self.web)
            && (!task.requires_image || self.image)
            && (!task.requires_simulator || self.simulator)
    }
    /// What this task needs and nothing else, for saying which requirement stood in the way.
    pub fn needed(task: &TaskDescriptor) -> Self {
        Self {
            browser: task.requires_browser,
            web: task.requires_web,
            image: task.requires_image,
            simulator: task.requires_simulator,
        }
    }
    pub fn names(self) -> Vec<&'static str> {
        [
            (self.browser, "browser"),
            (self.web, "web"),
            (self.image, "image"),
            (self.simulator, "simulator"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect()
    }
}

/// Ordered: `Ord` is what lets the classifier raise a complexity and never lower it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Complexity {
    Simple,
    Normal,
    Complex,
    Extreme,
}
/// How far Orochi goes with a request, chosen by the person (the user's request 2026-12-17, in
/// the shape of Codex's own reasoning picker): how much machinery a turn gets, and whether the
/// team keeps going until everything it was given is done. For any kind of work, not code only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// One agent, one pass: no phases, no second seat.
    Light,
    /// What the work calls for, as read: phases and seats by its size.
    #[default]
    Standard,
    /// Plan, do and review every time, with a reviewer beside the one doing it.
    Thorough,
    /// The team keeps working until every item of its plan is done or blocked.
    Persistent,
}

impl Level {
    pub const ALL: [Level; 4] = [
        Self::Light,
        Self::Standard,
        Self::Thorough,
        Self::Persistent,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Standard => "standard",
            Self::Thorough => "thorough",
            Self::Persistent => "persistent",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Standard => "Auto",
            Self::Thorough => "Thorough",
            Self::Persistent => "Persistent",
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            Self::Light => "One agent, one pass: quick answers and small changes",
            Self::Standard => "What the request calls for, to its end if large",
            Self::Thorough => "Always plan, do and review, with a reviewer alongside",
            Self::Persistent => "Keep the team working until everything asked is done",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        if let Ok(n) = text.parse::<usize>() {
            return Self::ALL.get(n.checked_sub(1)?).copied();
        }
        Self::ALL
            .into_iter()
            .find(|l| l.key() == text || l.label().eq_ignore_ascii_case(&text))
    }
}

/// Which way a message asks the work to move: more thought, or less time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    Deeper,
    Faster,
}

impl Pace {
    pub fn key(self) -> &'static str {
        match self {
            Self::Deeper => "deeper",
            Self::Faster => "faster",
        }
    }
}

impl Complexity {
    pub fn key(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Normal => "normal",
            Self::Complex => "complex",
            Self::Extreme => "extreme",
        }
    }
    /// One step less to ask of a model, for the part of a task that is not where the thinking
    /// is. It never goes below Normal: carrying out a plan for cross-cutting work is still
    /// not a one-line edit, and Simple has nothing left to give up.
    pub fn eased(self) -> Self {
        match self {
            Self::Extreme => Self::Complex,
            Self::Complex => Self::Normal,
            other => other,
        }
    }
    /// One step either way, for a message that asks for more thought or for less time.
    pub fn paced(self, pace: Pace) -> Self {
        match (pace, self) {
            (Pace::Deeper, Self::Simple) => Self::Normal,
            (Pace::Deeper, Self::Normal) => Self::Complex,
            (Pace::Deeper, _) => Self::Extreme,
            (Pace::Faster, Self::Extreme) => Self::Complex,
            (Pace::Faster, Self::Complex) => Self::Normal,
            (Pace::Faster, _) => Self::Simple,
        }
    }
    pub fn index(self) -> usize {
        match self {
            Self::Simple => 0,
            Self::Normal => 1,
            Self::Complex => 2,
            Self::Extreme => 3,
        }
    }
}

/// How big a piece of work looks before anything has run: the context it would carry plus a
/// constant for each place it is expected to touch. A heuristic, and the only measure of this
/// task's own size that is in hand before an agent is asked anything about it.
pub fn size_prior(context: u64, scope: usize) -> f64 {
    context as f64 + 1500.0 * scope as f64
}
/// What work of a kind has cost here, beside how big that work looked before it ran.
#[derive(Debug, Clone, Copy)]
pub struct Typical {
    pub tokens: f64,
    pub size: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDescriptor {
    pub task_type: String,
    pub language: String,
    pub framework: Option<String>,
    pub repo_size: usize,
    pub candidate_files: Vec<String>,
    pub estimated_scope: usize,
    pub estimated_context: u64,
    pub complexity: Complexity,
    pub requires_architecture_change: bool,
    pub requires_browser: bool,
    pub requires_web: bool,
    #[serde(default)]
    pub requires_image: bool,
    /// The work is an iOS app that has to be run and looked at in the Simulator.
    #[serde(default)]
    pub requires_simulator: bool,
    /// The user asked for the agents themselves to work together on this.
    #[serde(default)]
    pub collaborative: bool,
    /// How many agents the user asked for, when they said.
    #[serde(default)]
    pub seats: Option<usize>,
    pub tests_available: bool,
    pub ambiguity: f64,
    pub long_horizon: bool,
    /// An agent or model the user said they want for this kind of work, as the classifier read
    /// it from what is remembered: a name fragment matched against discovered IDs, never used
    /// to make one up. It lowers a candidate's cost; it never lets one past a gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred: Option<String>,
    /// The agent the decision model picked to carry this work on after another ran out of
    /// quota. It comes first among the candidates that pass every gate; where none of them
    /// does, the scheduler chooses as it would have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<String>,
    /// The model the classifier judged this kind of work suits, read from what each model
    /// says it is for. It is the one thing the numbers cannot carry: two models of one tier,
    /// with the same prior and the same price, still differ in what they are good at. Like
    /// `preferred` it only reorders candidates that already passed every gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suited: Option<String>,
    /// The mirror of `preferred`: a name fragment of what the user said they would rather not
    /// use for work like this, read by the classifier from memory. A tilt, never a gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avoided: Option<String>,
    /// The message asks whoever is doing the work to think harder or to go faster, as the
    /// decision model reads it. A conversation already under way moves its reasoning one rung
    /// that way; it says nothing about the task, so it never reaches a learning stratum.
    #[serde(default, skip_serializing)]
    pub pace: Option<Pace>,
    /// How hard the work has to be thought about, apart from how much of it there is, as the
    /// decision model reads it: it raises the rung the reasoning level is chosen (and priced)
    /// at, where nothing more specific — a phase's or a pace's difficulty — says otherwise,
    /// and never lowers it. It never moves the success prior or the learning strata, which
    /// stay on `complexity`.
    #[serde(default, skip_serializing)]
    pub effort: Option<Complexity>,
    /// How far the request says to take the work, as the decision model screened it; the
    /// console has an agent confirm it before the conversation's level moves.
    #[serde(default, skip_serializing)]
    pub level: Option<Level>,
    /// A whole product or system to build, or to grow into a finished one, as the decision model
    /// read it: hours of work, carried through to its end without anyone choosing that.
    #[serde(default, skip_serializing)]
    pub whole: bool,
}
impl TaskDescriptor {
    /// Work read as needing ordinary care, however much of it there is: nothing subtle, nothing
    /// structural to decide and little left to guess. Unread work is not plain.
    pub fn plain(&self) -> bool {
        self.effort.is_some_and(|e| e < Complexity::Complex)
            && !self.requires_architecture_change
            && self.ambiguity < 0.5
    }

    /// A descriptor for a decision that is not a task: what an adviser's or a proposal's own
    /// session is recorded under. Nothing in it is read from a repository.
    pub fn synthetic(task_type: &str, complexity: Complexity) -> Self {
        Self {
            handover: None,
            pace: None,
            effort: None,
            level: None,
            whole: false,
            task_type: task_type.into(),
            language: "none".into(),
            framework: None,
            repo_size: 0,
            candidate_files: vec![],
            estimated_scope: 1,
            estimated_context: 2000,
            complexity,
            requires_architecture_change: false,
            requires_browser: false,
            requires_web: false,
            requires_image: false,
            requires_simulator: false,
            collaborative: false,
            seats: None,
            tests_available: false,
            ambiguity: 0.0,
            long_horizon: false,
            preferred: None,
            suited: None,
            avoided: None,
        }
    }
    pub fn is_coding(&self) -> bool {
        matches!(
            self.task_type.as_str(),
            "implementation"
                | "architecture"
                | "migration"
                | "refactor"
                | "bug_fix"
                | "test"
                | "small_edit"
        )
    }

    pub fn size_prior(&self) -> f64 {
        size_prior(self.estimated_context, self.estimated_scope)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub total_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    /// Tokens written to the cache this run. The dearest kind there is, and until it had a
    /// field of its own it was only an unexplained residual inside `total_tokens`. Records
    /// written before it existed have none.
    #[serde(default)]
    pub cache_creation_tokens: Option<u64>,
    /// How many `usage_update` notifications the agent sent while the turn ran — roughly one
    /// per model request, for both adapters measured. It is not part of any total and nothing
    /// is estimated from it. It is here because **what a reported total covers is the
    /// adapter's choice, and the two disagree**: `claude-agent-acp` accumulates every assistant
    /// message into the turn's figure, while `codex-acp` reports `tokenUsage.last` — the final
    /// model request alone — and keeps the turn's `total` for its own `/status` (read from
    /// 1.10.0 and from the latest, 1.13.1, on 2026-09-25). A turn that made one request and a
    /// turn that made seventeen are then not comparable, and nothing in the record said which
    /// this was. Now it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u32>,
    /// The adapter only reported the last request of a turn whose total is unknown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub final_request_only: bool,
}
/// What a token of each kind costs, against one fresh input token. Cache reads are the cheap
/// ones, a cache write costs more than the input it stores, and output is the dear one. The
/// exact ratio is a provider's and a model's -- that is `ModelRule::price_premium`'s job --
/// but the shape holds wherever there is a cache, and counting all four as one token does not:
/// measured on one Anthropic run, 93% of the total was cache reads.
const CACHE_READ: f64 = 0.1;
const CACHE_WRITE: f64 = 1.25;
const OUTPUT: f64 = 5.0;
impl Usage {
    // Input includes cache reads, output includes reasoning: never double count them.
    pub fn total(&self) -> Option<u64> {
        self.total_tokens
            .or_else(|| Some(self.input_tokens?.saturating_add(self.output_tokens?)))
    }
    /// Full-turn cost evidence. Older Codex records may only show the request count.
    pub(crate) fn weighted_turn(&self, agent: &str) -> Option<f64> {
        if self.final_request_only
            || (self.requests.is_some_and(|count| count > 1)
                && agent
                    .split(['-', '_'])
                    .any(|word| word.eq_ignore_ascii_case("codex")))
        {
            return None;
        }
        self.weighted()
    }

    /// The same run counted by what it costs rather than by how many tokens passed. This is
    /// what ranks one seat against another; `total()` stays what a run is *reported* as, so
    /// `orochi runs` and the views keep showing what was actually spent.
    pub fn weighted(&self) -> Option<f64> {
        let total = self.total()? as f64;
        // Without the cache breakdown there is nothing to weigh by, and guessing one would
        // make an old record dearer than the same run recorded today: it reads as its total.
        let Some(cached) = self.cached_tokens else {
            return Some(total);
        };
        let cached = cached as f64;
        let output = self.output_tokens.unwrap_or(0) as f64;
        let created = self.cache_creation_tokens.unwrap_or(0) as f64;
        let fresh = (total - output - cached - created).max(0.0);
        Some(fresh + created * CACHE_WRITE + cached * CACHE_READ + output * OUTPUT)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    Available,
    SoftLimit,
    Cooldown,
    Probe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeState {
    pub agent: String,
    /// `*` denotes an agent/account-wide failure.
    pub model: String,
    pub status: RuntimeStatus,
    pub quota_estimate: Option<f64>,
    #[serde(default, deserialize_with = "crate::agents::quota_time::stored")]
    pub reset_at: Option<i64>,
    #[serde(default, deserialize_with = "crate::agents::quota_time::stored")]
    pub cooldown_until: Option<i64>,
    /// An outage and a usage limit can have the same retry time. Only the
    /// latter should queue a request to wake when quota returns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_reason: Option<crate::agents::ErrorKind>,
    pub last_success_at: Option<i64>,
    pub last_failure_at: Option<i64>,
    pub consecutive_failures: u32,
    pub rate_limit_count: u32,
    /// The durable state before a quota snapshot was overlaid for routing.
    #[doc(hidden)]
    #[serde(skip)]
    pub before_quota_snapshot: Option<QuotaRuntime>,
}

#[derive(Debug, Clone)]
pub struct QuotaRuntime {
    pub(crate) status: RuntimeStatus,
    pub(crate) remaining: Option<f64>,
    pub(crate) reset_at: Option<i64>,
    pub(crate) cooldown_until: Option<i64>,
    pub(crate) cooldown_reason: Option<crate::agents::ErrorKind>,
}

impl RuntimeState {
    pub fn new(agent: &str, model: &str) -> Self {
        Self {
            agent: agent.into(),
            model: model.into(),
            status: RuntimeStatus::Available,
            quota_estimate: None,
            reset_at: None,
            cooldown_until: None,
            cooldown_reason: None,
            last_success_at: None,
            last_failure_at: None,
            consecutive_failures: 0,
            rate_limit_count: 0,
            before_quota_snapshot: None,
        }
    }

    pub(crate) fn clear_quota_snapshot(&mut self) {
        if let Some(previous) = self.before_quota_snapshot.take() {
            self.status = previous.status;
            self.quota_estimate = previous.remaining;
            self.reset_at = previous.reset_at;
            self.cooldown_until = previous.cooldown_until;
            self.cooldown_reason = previous.cooldown_reason;
        }
    }

    pub fn effective_status(&self, time: i64) -> RuntimeStatus {
        if self.status == RuntimeStatus::Cooldown && self.cooldown_until.is_some_and(|t| t <= time)
        {
            RuntimeStatus::Probe
        } else if self.status == RuntimeStatus::SoftLimit
            && self.reset_at.is_some_and(|t| t <= time)
        {
            RuntimeStatus::Available
        } else {
            self.status
        }
    }
    pub fn available(&self, time: i64) -> bool {
        self.effective_status(time) != RuntimeStatus::Cooldown
    }
    pub fn shadow_price(&self, time: i64) -> f64 {
        if self.reset_at.is_some_and(|t| t <= time) {
            return 1.0;
        }
        let Some(remaining) = self.quota_estimate else {
            return 1.0;
        };
        let urgency = self
            .reset_at
            .map(|t| ((t - time).max(0) as f64 / 14_400.0).min(1.0))
            .unwrap_or(0.5);
        1.0 + (1.0 - remaining.clamp(0.0, 1.0)).powi(3) * 8.0 * urgency
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionCandidate {
    pub id: String,
    pub agent: String,
    pub provider: Provider,
    pub model: String,
    pub reasoning_level: Option<String>,
    pub mode: Option<String>,
    pub session_strategy: String,
    pub context_strategy: String,
    pub success_probability: f64,
    pub expected_tokens: f64,
    pub expected_cost: f64,
    pub confidence: f64,
    pub reasons: Vec<String>,
    #[serde(default)]
    pub prediction: Option<Prediction>,
    /// The classifier named this model as suited and the user had written what it is for:
    /// their word, so it goes before price. Still within the capable field, and still one
    /// candidate among the rest should it fail.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoken_for: bool,
}

/// A file a chat message carries: an image or a document the agent should look at.
#[derive(Debug, Clone)]
pub struct Attachment {
    pub tag: String,
    pub path: std::path::PathBuf,
    pub name: String,
    pub bytes: u64,
    pub image: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Overrides {
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    PartialSuccess,
    Failure,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub passed: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub timed_out: bool,
    /// The check could not be started, so it says nothing about the work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
}
impl CheckResult {
    /// Whether it ran and found something wrong. One stopped at the time limit found nothing
    /// either way: a workspace whose tests take longer than the limit had 795 passing tests
    /// recorded as a failure (2026-12-27).
    pub fn failed(&self) -> bool {
        !self.passed && !self.unavailable && !self.timed_out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub task_id: String,
    pub repository_id: String,
    pub task_type: String,
    pub language: String,
    pub framework: Option<String>,
    pub scope: usize,
    pub context_size: u64,
    pub candidate: ExecutionCandidate,
    pub usage: Usage,
    pub duration_ms: u64,
    pub attempt: usize,
    pub outcome: Outcome,
    pub checks: Vec<CheckResult>,
    pub error_kind: Option<String>,
    pub started_at: i64,
    pub purpose: String,
    #[serde(default)]
    pub complexity: Option<Complexity>,
    /// Frozen predictions made before execution; actual model changes never rewrite these.
    #[serde(default)]
    pub prediction: Option<Prediction>,
    /// What the user did next, added after the run (`Store::feedback`); the only part of a
    /// record ever written later. It labels a run nothing verified, and only weakly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Feedback>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Feedback {
    /// `continued` or `rerouted`.
    pub signal: String,
    pub success: bool,
    /// How much this counts against a verified outcome's 1.0.
    pub evidence: f64,
    pub at: i64,
}
impl Feedback {
    /// The weights are Orochi heuristics, not measured; `orochi calibrate` shows how predictions
    /// fare against them next to verified outcomes.
    pub fn continued() -> Self {
        Self::new("continued", true, 0.2)
    }
    /// Also after an interruption: stopping a turn alone is no verdict, stopping it and asking
    /// for another agent is.
    pub fn rerouted() -> Self {
        Self::new("rerouted", false, 0.3)
    }
    fn new(signal: &str, success: bool, evidence: f64) -> Self {
        Self {
            signal: signal.into(),
            success,
            evidence,
            at: now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prediction {
    pub candidate_id: String,
    pub model: String,
    pub reasoning: Option<String>,
    pub mode: Option<String>,
    pub prior_success: f64,
    pub prior_tokens: f64,
    pub success: f64,
    pub tokens: f64,
    pub strategy: String,
    pub selection_probability: Option<f64>,
    #[serde(default)]
    pub cost_features: Option<CostFeatures>,
    /// What `prior_tokens` is made of. `learning` reads a run's token ratio only against a
    /// prior made the same way; records from before this existed carry `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_basis: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostFeatures {
    pub cache_discount: f64,
    pub context_restore_tokens: f64,
    pub quota_multiplier: f64,
    /// What opening a session on this seat costs before any work: measured, never discounted,
    /// and 0.0 where nothing has been measured yet. Records written before it existed have none.
    #[serde(default)]
    pub session_tokens: f64,
    /// What a token on this model costs relative to the provider's baseline. Price is not a
    /// token count: it belongs to what a candidate costs and never to `Prediction::tokens`,
    /// which calibration compares against. Records written before it existed read as 1.0.
    #[serde(default = "unit")]
    pub price_multiplier: f64,
}
fn unit() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub repository_id: String,
    pub agent: String,
    pub model: String,
    pub reasoning: Option<String>,
    pub mode: Option<String>,
    pub cache_key: String,
    pub updated_at: i64,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    pub samples: usize,
    pub successes: usize,
    pub token_samples: usize,
    pub total_tokens: u64,
    pub duration_ms: u64,
}

pub type RuntimeMap = BTreeMap<(String, String), RuntimeState>;
