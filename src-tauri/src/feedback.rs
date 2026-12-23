//! Headless feature-request submission and transparent optional system telemetry helpers.

use crate::commands::CmdResult;
use crate::state::Shared;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

pub const FEATURE_FORM_URL: &str =
    "https://docs.google.com/forms/d/e/1FAIpQLSeMtCFnym2xtMBNciyjAmlghUFEGPhEw3aD5t9p4HYORRe8Zg/formResponse";
pub const FEATURE_FORM_FIELD: &str = "entry.864806109";
pub const COOLDOWN_SECS: i64 = 24 * 60 * 60;
const MAX_FEATURE_CHARS: usize = 8_000;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryMetric {
    pub id: String,
    pub label: String,
    pub value: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRequestStatus {
    pub can_send: bool,
    pub last_sent_at: Option<i64>,
    pub next_allowed_at: Option<i64>,
    pub metrics: Vec<TelemetryMetric>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FeatureRequestState {
    last_sent_at: Option<i64>,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn state_file(st: &crate::state::AppState) -> PathBuf {
    st.paths
        .settings
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("feature-request-state.json")
}

fn read_last_sent(file: &std::path::Path) -> Option<i64> {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<FeatureRequestState>(&b).ok())
        .and_then(|s| s.last_sent_at)
}

fn write_last_sent(file: &std::path::Path, ts: i64) -> CmdResult<()> {
    fast_core::settings::write_json(file, &FeatureRequestState { last_sent_at: Some(ts) })
        .map_err(|e| e.to_string())
}

pub fn cooldown_check(last_sent: Option<i64>, now: i64) -> (bool, Option<i64>) {
    match last_sent {
        Some(prev) if now >= prev && (now - prev) < COOLDOWN_SECS => (false, Some(prev + COOLDOWN_SECS)),
        _ => (true, None),
    }
}

/// Collect exact, anonymous hardware & app metrics shared identically across
/// feature-request opt-in previews and bug-report telemetry previews.
pub fn collect_telemetry_metrics(st: &crate::state::AppState) -> Vec<TelemetryMetric> {
    let ver = env!("CARGO_PKG_VERSION");
    let build_kind = if cfg!(debug_assertions) { "debug" } else { "release" };
    let webview = tauri::webview_version().unwrap_or_else(|_| "System WebView".into());
    let (tier_str, intensity) = {
        let b = st.budget.read();
        (format!("{:?}", b.tier), b.intensity)
    };

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let (os_str, cpu_str, mem_str) = {
        use sysinfo::System;
        let mut sys = st.monitor.lock();
        sys.refresh_memory();
        let cpu_name = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown CPU".into());
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
        let os = format!(
            "{} {} (kernel {})",
            System::name().unwrap_or_else(|| fast_core::platform::os_name().into()),
            System::os_version().unwrap_or_default(),
            System::kernel_version().unwrap_or_default()
        )
        .trim()
        .to_string();
        let cpu = format!("{cpu_name} ({cores} logical cores)");
        let mem = format!("{} total, {} free", gb(sys.total_memory()), gb(sys.available_memory()));
        (os, cpu, mem)
    };

    #[cfg(any(target_os = "android", target_os = "ios"))]
    let (os_str, cpu_str, mem_str) = {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        (
            fast_core::platform::os_name().to_string(),
            format!("{cores} logical cores"),
            "Mobile system memory".to_string(),
        )
    };

    vec![
        TelemetryMetric {
            id: "appVersion".into(),
            label: "App version & build".into(),
            value: format!("FAST File Explorer {ver} ({build_kind})"),
        },
        TelemetryMetric {
            id: "os".into(),
            label: "Operating system & kernel".into(),
            value: os_str,
        },
        TelemetryMetric {
            id: "arch".into(),
            label: "CPU architecture".into(),
            value: std::env::consts::ARCH.into(),
        },
        TelemetryMetric {
            id: "cpu".into(),
            label: "Processor & logical cores".into(),
            value: cpu_str,
        },
        TelemetryMetric {
            id: "memory".into(),
            label: "Memory total & available".into(),
            value: mem_str,
        },
        TelemetryMetric {
            id: "webview".into(),
            label: "WebView runtime".into(),
            value: webview,
        },
        TelemetryMetric {
            id: "performanceMode".into(),
            label: "Performance preset tier".into(),
            value: format!("{tier_str} ({intensity}% budget)"),
        },
    ]
}

pub fn format_feature_payload(
    request_text: &str,
    include_metrics: bool,
    metrics: &[TelemetryMetric],
    excluded_metrics: &[String],
) -> String {
    let trimmed = request_text.trim();
    let mut out = format!("[Feature Request]\n{trimmed}");
    if include_metrics {
        let excluded: HashSet<&str> = excluded_metrics.iter().map(|s| s.as_str()).collect();
        let kept: Vec<&TelemetryMetric> = metrics.iter().filter(|m| !excluded.contains(m.id.as_str())).collect();
        if !kept.is_empty() {
            out.push_str("\n\n--- Optional System Metrics (no personal data) ---\n");
            for m in kept {
                out.push_str(&format!("{}: {}\n", m.label, m.value));
            }
        }
    }
    out
}

#[tauri::command]
pub async fn feature_request_status(state: State<'_, Shared>) -> CmdResult<FeatureRequestStatus> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let file = state_file(&st);
        let last_sent_at = read_last_sent(&file);
        let (can_send, next_allowed_at) = cooldown_check(last_sent_at, now_unix_secs());
        let metrics = collect_telemetry_metrics(&st);
        Ok(FeatureRequestStatus {
            can_send,
            last_sent_at,
            next_allowed_at,
            metrics,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn feature_request_send(
    state: State<'_, Shared>,
    text: String,
    include_metrics: bool,
    excluded_metrics: Vec<String>,
) -> CmdResult<FeatureRequestStatus> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let clean = text.trim();
        if clean.is_empty() {
            return Err("Please write a feature description before sending.".into());
        }
        let file = state_file(&st);
        let now = now_unix_secs();
        let prev = read_last_sent(&file);
        let (can_send, _) = cooldown_check(prev, now);
        if !can_send {
            return Err("Daily limit reached: you can send 1 feature request per day.".into());
        }
        let metrics = collect_telemetry_metrics(&st);
        let payload = format_feature_payload(clean, include_metrics, &metrics, &excluded_metrics);

        crate::crash::post_google_form(
            FEATURE_FORM_URL,
            FEATURE_FORM_FIELD,
            &payload,
            MAX_FEATURE_CHARS,
            "FAST-File-Explorer-feedback",
        )?;
        write_last_sent(&file, now)?;
        let (can_send_after, next_after) = cooldown_check(Some(now), now);
        Ok(FeatureRequestStatus {
            can_send: can_send_after,
            last_sent_at: Some(now),
            next_allowed_at: next_after,
            metrics,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[path = "../../tests/rust/src-tauri/unit/feedback.rs"]
mod tests;
