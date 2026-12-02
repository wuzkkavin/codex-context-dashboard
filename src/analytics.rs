use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, UNIX_EPOCH},
};

use chrono::{DateTime, Datelike, Local};
use serde_json::Value;

use crate::model::{
    AnalyticsSummary, DailyActivity, ModelUsageSummary, SessionSummary, TokenBucket,
};

const SCAN_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
struct FileParseState {
    offset: u64,
    modified_secs: u64,
    session_id: String,
    cwd: String,
    current_model: String,
    last_total_input: u64,
    last_total_cached: u64,
    last_total_output: u64,
    last_total_reasoning: u64,
    last_context_used: u64,
    last_context_window: u64,
    last_event_ts_ms: Option<i64>,
    last_speed_tps: Option<f64>,
    last_active_ts: i64,
    last_active_label: String,
    session_bucket: TokenBucket,
    daily: BTreeMap<String, TokenBucket>,
    by_model: HashMap<String, TokenBucket>,
}

struct ScannerEngine {
    files: HashMap<PathBuf, FileParseState>,
    latest: AnalyticsSummary,
}

impl Default for ScannerEngine {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
            latest: AnalyticsSummary::default(),
        }
    }
}

static ENGINE: OnceLock<Mutex<ScannerEngine>> = OnceLock::new();

fn engine() -> &'static Mutex<ScannerEngine> {
    ENGINE.get_or_init(|| Mutex::new(ScannerEngine::default()))
}

pub fn start_worker() {
    thread::spawn(|| {
        loop {
            let summary = refresh_now();
            crate::native::update_analytics(summary);
            thread::sleep(SCAN_INTERVAL);
        }
    });
}

pub fn current_summary() -> AnalyticsSummary {
    engine()
        .lock()
        .map(|g| g.latest.clone())
        .unwrap_or_default()
}

pub fn refresh_now() -> AnalyticsSummary {
    let mut guard = match engine().lock() {
        Ok(g) => g,
        Err(_) => return AnalyticsSummary::default(),
    };
    let paths = discover_session_files();
    let existing_set: std::collections::HashSet<PathBuf> = paths.iter().cloned().collect();
    guard.files.retain(|k, _| existing_set.contains(k));

    for path in paths {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let len = meta.len();
        let mod_secs = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let entry = guard.files.entry(path.clone()).or_default();
        if entry.offset == len && entry.modified_secs == mod_secs && len > 0 {
            continue;
        }
        if len < entry.offset {
            *entry = FileParseState::default();
        }
        parse_file_incremental(&path, entry, mod_secs);
    }

    let summary = aggregate_summary(&guard.files);
    guard.latest = summary.clone();
    summary
}

fn codex_root_dir() -> Option<PathBuf> {
    if let Some(home) = env::var_os("CODEX_HOME") {
        return Some(PathBuf::from(home));
    }
    env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".codex"))
}

fn discover_session_files() -> Vec<PathBuf> {
    let Some(root) = codex_root_dir() else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for sub in ["sessions", "archived_sessions"] {
        let dir = root.join(sub);
        if dir.is_dir() {
            collect_jsonl_recursive(&dir, &mut results);
        }
    }
    results
}

fn collect_jsonl_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_jsonl_recursive(&path, out);
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
        {
            out.push(path);
        }
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn parse_file_incremental(path: &Path, state: &mut FileParseState, mod_secs: u64) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    if state.offset > 0 && file.seek(SeekFrom::Start(state.offset)).is_err() {
        return;
    }
    if state.session_id.is_empty() {
        state.session_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("session")
            .to_string();
    }

    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut buf = Vec::with_capacity(8192);
    let mut consumed = state.offset;

    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        // Only consume complete lines ending in '\n' (avoid reading half-written trailing line)
        if !buf.ends_with(b"\n") {
            break;
        }
        consumed = consumed.saturating_add(n as u64);

        let is_token = contains_bytes(&buf, b"\"token_count\"");
        let is_turn = !is_token && contains_bytes(&buf, b"\"turn_context\"");
        let is_meta = !is_token && !is_turn && contains_bytes(&buf, b"\"session_meta\"");
        if !is_token && !is_turn && !is_meta {
            continue;
        }

        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };

        if is_meta {
            if let Some(id) = v
                .pointer("/payload/session_id")
                .or_else(|| v.pointer("/payload/id"))
                .and_then(Value::as_str)
            {
                state.session_id = id.to_string();
            }
            if let Some(cwd) = v.pointer("/payload/cwd").and_then(Value::as_str) {
                if !cwd.is_empty() {
                    state.cwd = cwd.to_string();
                }
            }
            continue;
        }

        if is_turn {
            if let Some(model) = v.pointer("/payload/model").and_then(Value::as_str) {
                if !model.is_empty() {
                    state.current_model = model.to_string();
                }
            }
            if let Some(cwd) = v.pointer("/payload/cwd").and_then(Value::as_str) {
                if !cwd.is_empty() {
                    state.cwd = cwd.to_string();
                }
            }
            continue;
        }

        // token_count event
        let Some(info) = v.pointer("/payload/info") else {
            continue;
        };
        if info.is_null() {
            continue;
        }

        let ts_local = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Local));

        let ts_ms = ts_local.as_ref().map(|dt| dt.timestamp_millis());
        if let Some(dt) = ts_local.as_ref() {
            let ts = dt.timestamp();
            if ts >= state.last_active_ts {
                state.last_active_ts = ts;
                state.last_active_label = dt.format("%Y-%m-%d %H:%M").to_string();
            }
        }

        if let Some(win) = info.get("model_context_window").and_then(Value::as_u64) {
            if win > 0 {
                state.last_context_window = win;
            }
        }
        if let Some(last_usage) = info.get("last_token_usage") {
            let last_in = last_usage
                .get("input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if last_in > 0 {
                state.last_context_used = last_in;
            }
        }

        let Some(tot) = info.get("total_token_usage") else {
            continue;
        };
        let t_in = tot.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        let t_cached = tot
            .get("cached_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let t_out = tot
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let t_reason = tot
            .get("reasoning_output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        // Compute delta against previous cumulative total to avoid duplicate snapshots
        let (d_in, d_cached, d_out, d_reason) = if t_in > state.last_total_input
            || t_out > state.last_total_output
        {
            let di = t_in.saturating_sub(state.last_total_input);
            let dc = t_cached.saturating_sub(state.last_total_cached).min(di);
            let do_ = t_out.saturating_sub(state.last_total_output);
            let dr = t_reason.saturating_sub(state.last_total_reasoning).min(do_);
            state.last_total_input = t_in;
            state.last_total_cached = t_cached;
            state.last_total_output = t_out;
            state.last_total_reasoning = t_reason;
            (di, dc, do_, dr)
        } else {
            continue;
        };

        // Estimate tok/s if we have two consecutive turn timestamps within 1..120s
        if let (Some(prev_ms), Some(curr_ms)) = (state.last_event_ts_ms, ts_ms) {
            let delta_ms = curr_ms - prev_ms;
            if delta_ms >= 300 && delta_ms <= 120_000 && d_out >= 15 {
                let tps = (d_out as f64) / (delta_ms as f64 / 1000.0);
                if tps.is_finite() && tps >= 1.0 && tps <= 2000.0 {
                    state.last_speed_tps = Some(tps);
                }
            }
        }
        if ts_ms.is_some() {
            state.last_event_ts_ms = ts_ms;
        }

        let model_name = if state.current_model.is_empty() {
            "codex".to_string()
        } else {
            state.current_model.clone()
        };
        let cost = estimate_cost_usd(&model_name, d_in, d_cached, d_out);

        state
            .session_bucket
            .add_delta(d_in, d_cached, d_out, d_reason, cost);

        let date_key = ts_local
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
        state
            .daily
            .entry(date_key)
            .or_default()
            .add_delta(d_in, d_cached, d_out, d_reason, cost);

        state
            .by_model
            .entry(model_name)
            .or_default()
            .add_delta(d_in, d_cached, d_out, d_reason, cost);
    }

    state.offset = consumed;
    state.modified_secs = mod_secs;
    if state.last_active_ts == 0 {
        state.last_active_ts = mod_secs as i64;
    }
}

pub fn estimate_cost_usd(model: &str, input: u64, cached_input: u64, output: u64) -> f64 {
    let m = model.to_ascii_lowercase();
    let (in_per_m, cache_per_m, out_per_m) = if m.contains("mini") || m.contains("nano") {
        (0.25, 0.025, 2.0)
    } else if m.contains("gpt-6") || m.contains("gpt-5.4") || m.contains("pro") {
        (2.50, 0.25, 15.0)
    } else if m.contains("codex") || m.contains("gpt-5") {
        (1.75, 0.175, 14.0)
    } else {
        (2.00, 0.20, 12.0)
    };
    let uncached = input.saturating_sub(cached_input) as f64;
    let cached = cached_input.min(input) as f64;
    let out = output as f64;
    (uncached * in_per_m + cached * cache_per_m + out * out_per_m) / 1_000_000.0
}

fn project_name_from_cwd(cwd: &str, fallback_id: &str) -> String {
    if !cwd.is_empty() {
        if let Some(name) = Path::new(cwd).file_name().and_then(|s| s.to_str()) {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    let short: String = fallback_id.chars().take(12).collect();
    if short.is_empty() {
        "Codex 會話".to_string()
    } else {
        short
    }
}

fn aggregate_summary(files: &HashMap<PathBuf, FileParseState>) -> AnalyticsSummary {
    let now = Local::now();
    let today_key = now.format("%Y-%m-%d").to_string();
    let month_prefix = format!("{:04}-{:02}-", now.year(), now.month());
    let year_prefix = format!("{:04}-", now.year());

    let mut total = TokenBucket::default();
    let mut today = TokenBucket::default();
    let mut month = TokenBucket::default();
    let mut year = TokenBucket::default();
    let mut daily_map: BTreeMap<String, TokenBucket> = BTreeMap::new();
    let mut model_map: HashMap<String, TokenBucket> = HashMap::new();
    let mut sessions = Vec::new();

    let mut freshest_ts: i64 = -1;
    let mut active_context_percent = None;
    let mut active_context_used = 0;
    let mut active_context_window = 0;
    let mut active_model = None;
    let mut active_cwd = None;
    let mut recent_tokens_per_sec = None;

    for state in files.values() {
        if state.session_bucket.total_tokens == 0 && state.last_context_used == 0 {
            continue;
        }
        total.merge(&state.session_bucket);

        for (day, bucket) in &state.daily {
            daily_map.entry(day.clone()).or_default().merge(bucket);
            if day == &today_key {
                today.merge(bucket);
            }
            if day.starts_with(&month_prefix) {
                month.merge(bucket);
            }
            if day.starts_with(&year_prefix) {
                year.merge(bucket);
            }
        }

        for (model, bucket) in &state.by_model {
            model_map.entry(model.clone()).or_default().merge(bucket);
        }

        let ctx_pct = if state.last_context_window > 0 && state.last_context_used > 0 {
            Some(
                ((state.last_context_used as f64 / state.last_context_window as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8,
            )
        } else {
            None
        };

        if state.last_active_ts > freshest_ts {
            freshest_ts = state.last_active_ts;
            active_context_percent = ctx_pct;
            active_context_used = state.last_context_used;
            active_context_window = state.last_context_window;
            if !state.current_model.is_empty() {
                active_model = Some(state.current_model.clone());
            }
            if !state.cwd.is_empty() {
                active_cwd = Some(state.cwd.clone());
            }
            if state.last_speed_tps.is_some() {
                recent_tokens_per_sec = state.last_speed_tps;
            }
        }

        sessions.push(SessionSummary {
            id: state.session_id.clone(),
            project_name: project_name_from_cwd(&state.cwd, &state.session_id),
            cwd: state.cwd.clone(),
            model: if state.current_model.is_empty() {
                "codex".to_string()
            } else {
                state.current_model.clone()
            },
            total_tokens: state.session_bucket.total_tokens,
            cached_input_tokens: state.session_bucket.cached_input_tokens,
            input_tokens: state.session_bucket.input_tokens,
            output_tokens: state.session_bucket.output_tokens,
            requests: state.session_bucket.requests,
            context_percent: ctx_pct,
            context_used: state.last_context_used,
            context_window: state.last_context_window,
            estimated_cost_usd: state.session_bucket.estimated_cost_usd,
            last_active: state.last_active_label.clone(),
            last_active_ts: state.last_active_ts,
        });
    }

    sessions.sort_by(|a, b| b.last_active_ts.cmp(&a.last_active_ts));

    let first_active_date = daily_map.keys().next().cloned();
    let active_days = daily_map.len() as u64;
    let daily: Vec<DailyActivity> = daily_map
        .into_iter()
        .map(|(date, b)| DailyActivity {
            date,
            total_tokens: b.total_tokens,
            input_tokens: b.input_tokens,
            cached_input_tokens: b.cached_input_tokens,
            output_tokens: b.output_tokens,
            reasoning_output_tokens: b.reasoning_output_tokens,
            requests: b.requests,
            estimated_cost_usd: b.estimated_cost_usd,
        })
        .collect();

    let mut by_model: Vec<ModelUsageSummary> = model_map
        .into_iter()
        .map(|(model, bucket)| ModelUsageSummary { model, bucket })
        .collect();
    by_model.sort_by(|a, b| b.bucket.total_tokens.cmp(&a.bucket.total_tokens));

    let cache_hit_rate_percent = if total.input_tokens > 0 {
        (total.cached_input_tokens as f64 / total.input_tokens as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    AnalyticsSummary {
        total,
        today,
        month,
        year,
        active_days,
        first_active_date,
        cache_hit_rate_percent,
        active_context_percent,
        active_context_used,
        active_context_window,
        active_model,
        active_cwd,
        recent_tokens_per_sec,
        session_count: sessions.len() as u64,
        daily,
        by_model,
        sessions,
        scanned_at: Some(now.format("%Y-%m-%d %H:%M:%S").to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_cost_with_cached_discount() {
        let cost = estimate_cost_usd("gpt-6-sol", 1_000_000, 900_000, 100_000);
        // 0.1M * 2.50 + 0.9M * 0.25 + 0.1M * 15.0 = 0.25 + 0.225 + 1.5 = 1.975
        assert!((cost - 1.975).abs() < 1e-6);
    }

    #[test]
    fn extracts_project_name_from_windows_cwd() {
        assert_eq!(
            project_name_from_cwd(r"C:\Users\demo\Documents\MyProject", "abc"),
            "MyProject"
        );
    }
}
