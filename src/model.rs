use chrono::{DateTime, Local};
use serde::{Serialize, Serializer};

fn serialize_opt_dt<S>(dt: &Option<DateTime<Local>>, s: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match dt {
        Some(v) => s.serialize_str(&v.to_rfc3339()),
        None => s.serialize_none(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LimitWindow {
    pub duration_minutes: u64,
    pub remaining_percent: u8,
    #[serde(serialize_with = "serialize_opt_dt")]
    pub resets_at: Option<DateTime<Local>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum UsageStatus {
    Connecting,
    Retrying,
    Stale,
    AuthenticationRequired,
    Authenticating,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UsageSnapshot {
    pub primary: Option<LimitWindow>,
    pub weekly: Option<LimitWindow>,
    pub status: Option<UsageStatus>,
    #[serde(serialize_with = "serialize_opt_dt")]
    pub sampled_at: Option<DateTime<Local>>,
}

impl UsageSnapshot {
    pub fn connecting() -> Self {
        Self {
            primary: None,
            weekly: None,
            status: Some(UsageStatus::Connecting),
            sampled_at: None,
        }
    }

    pub fn retrying() -> Self {
        Self {
            primary: None,
            weekly: None,
            status: Some(UsageStatus::Retrying),
            sampled_at: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TokenBucket {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
    pub requests: u64,
    pub estimated_cost_usd: f64,
}

impl TokenBucket {
    pub fn uncached_input_tokens(&self) -> u64 {
        self.input_tokens.saturating_sub(self.cached_input_tokens)
    }

    pub fn add_delta(
        &mut self,
        input: u64,
        cached: u64,
        output: u64,
        reasoning: u64,
        cost_usd: f64,
    ) {
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.cached_input_tokens = self.cached_input_tokens.saturating_add(cached);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.reasoning_output_tokens = self.reasoning_output_tokens.saturating_add(reasoning);
        self.total_tokens = self.input_tokens.saturating_add(self.output_tokens);
        self.requests = self.requests.saturating_add(1);
        self.estimated_cost_usd += cost_usd;
    }

    pub fn merge(&mut self, other: &TokenBucket) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_output_tokens = self
            .reasoning_output_tokens
            .saturating_add(other.reasoning_output_tokens);
        self.total_tokens = self.input_tokens.saturating_add(self.output_tokens);
        self.requests = self.requests.saturating_add(other.requests);
        self.estimated_cost_usd += other.estimated_cost_usd;
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DailyActivity {
    pub date: String,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub requests: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ModelUsageSummary {
    pub model: String,
    pub bucket: TokenBucket,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub project_name: String,
    pub cwd: String,
    pub model: String,
    pub total_tokens: u64,
    pub cached_input_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub requests: u64,
    pub context_percent: Option<u8>,
    pub context_used: u64,
    pub context_window: u64,
    pub estimated_cost_usd: f64,
    pub last_active: String,
    pub last_active_ts: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AnalyticsSummary {
    pub total: TokenBucket,
    pub today: TokenBucket,
    pub month: TokenBucket,
    pub year: TokenBucket,
    pub active_days: u64,
    pub first_active_date: Option<String>,
    pub cache_hit_rate_percent: f64,
    pub active_context_percent: Option<u8>,
    pub active_context_used: u64,
    pub active_context_window: u64,
    pub active_model: Option<String>,
    pub active_cwd: Option<String>,
    pub recent_tokens_per_sec: Option<f64>,
    pub session_count: u64,
    pub daily: Vec<DailyActivity>,
    pub by_model: Vec<ModelUsageSummary>,
    pub sessions: Vec<SessionSummary>,
    pub scanned_at: Option<String>,
}

pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.1}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}
