use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, time::Duration};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Window {
    provider: String,
    name: String,
    used: f64,
    reset: Option<i64>,
    rate_per_hour: Option<f64>,
    runway_hours: Option<f64>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    time: i64,
    identity: String,
    windows: Vec<Window>,
}
fn home() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}
fn file_json(p: PathBuf) -> Option<Value> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}
fn credential(provider: &str) -> Result<String, String> {
    let (var, path, pointer) = match provider {
        "claude" => (
            "CLAUDE_CODE_OAUTH_TOKEN",
            env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".claude"))
                .join(".credentials.json"),
            "/claudeAiOauth/accessToken",
        ),
        "codex" => (
            "PULSE_CODEX_TOKEN",
            env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".codex"))
                .join("auth.json"),
            "/tokens/access_token",
        ),
        "opencode" => ("PULSE_OPENCODE_TOKEN", PathBuf::new(), ""),
        "grok" => {
            return env::var("PULSE_GROK_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    let path = env::var_os("GROK_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home().join(".grok"))
                        .join("auth.json");
                    let data = file_json(path)?;
                    grok_token(&data)
                })
                .ok_or_else(|| {
                    "missing Grok credentials (sign in with Grok Build or set PULSE_GROK_TOKEN)"
                        .into()
                });
        }
        _ => return Err("unknown provider".into()),
    };
    env::var(var)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| file_json(path).and_then(|v| v.pointer(pointer)?.as_str().map(str::to_owned)))
        .ok_or_else(|| format!("missing credentials (set {var})"))
}
fn grok_token(data: &Value) -> Option<String> {
    // Accept only the official issuer; don't send unrelated stored credentials.
    data.as_object()?.iter().find_map(|(key, entry)| {
        let official = entry["oidc_issuer"].as_str() == Some("https://auth.x.ai")
            || key.starts_with("https://auth.x.ai::");
        if !official {
            return None;
        }
        if let Some(expires) = reset(&entry["expires_at"]) {
            if expires <= Utc::now().timestamp() {
                return None;
            }
        }
        entry["key"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    })
}
fn endpoint(p: &str) -> &'static str {
    match p {
        "claude" => "https://api.anthropic.com/api/oauth/usage",
        "codex" => "https://chatgpt.com/backend-api/wham/usage",
        "grok" => "https://cli-chat-proxy.grok.com/v1/billing?format=credits",
        _ => "https://opencode.ai/zen/go/v1/usage",
    }
}
fn fetch(p: &str, token: &str) -> Result<Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "could not initialize HTTP client".to_string())?;
    let mut req = client
        .get(endpoint(p))
        .bearer_auth(token)
        .header("accept", "application/json")
        .header("user-agent", "pulse-quota/0.1");
    if p == "claude" {
        req = req.header("anthropic-beta", "oauth-2025-04-20");
    } else if p == "grok" {
        req = req.header("x-grok-client-mode", "cli");
    }
    let res = req.send().map_err(|_| "request failed".to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    res.json()
        .map_err(|_| "invalid provider response".to_string())
}
fn reset(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| {
        v.as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp()))
    })
}
fn parse(p: &str, v: &Value) -> Vec<Window> {
    if p == "grok" {
        let config = &v["config"];
        let used = config["creditUsagePercent"].as_f64();
        return used
            .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
            .map(|used| {
                let period = &config["currentPeriod"];
                let name = match period["type"].as_str() {
                    Some("USAGE_PERIOD_TYPE_WEEKLY") => "weekly",
                    Some("USAGE_PERIOD_TYPE_MONTHLY") => "monthly",
                    _ => "credits",
                };
                vec![Window {
                    provider: p.into(),
                    name: name.into(),
                    used,
                    reset: reset(&period["end"]).or_else(|| reset(&config["billingPeriodEnd"])),
                    rate_per_hour: None,
                    runway_hours: None,
                }]
            })
            .unwrap_or_default();
    }
    let keys: &[(&str, &str, &str, &str)] = match p {
        "claude" => &[
            ("five_hour", "5h", "utilization", "resets_at"),
            ("seven_day", "7d", "utilization", "resets_at"),
            ("seven_day_sonnet", "7d sonnet", "utilization", "resets_at"),
        ],
        "codex" => &[
            ("primary_window", "primary", "used_percent", "reset_at"),
            ("secondary_window", "secondary", "used_percent", "reset_at"),
        ],
        _ => &[
            ("rolling", "rolling", "percent", "resetsAt"),
            ("weekly", "weekly", "percent", "resetsAt"),
            ("monthly", "monthly", "percent", "resetsAt"),
        ],
    };
    let root = match p {
        "codex" => &v["rate_limit"],
        "opencode" => &v["usage"],
        _ => v,
    };
    keys.iter()
        .filter_map(|(key, name, pct, at)| {
            let w = &root[*key];
            let used = w[*pct].as_f64()?;
            if !used.is_finite() || !(0.0..=100.0).contains(&used) {
                return None;
            }
            Some(Window {
                provider: p.into(),
                name: (*name).into(),
                used,
                reset: reset(&w[*at]),
                rate_per_hour: None,
                runway_hours: None,
            })
        })
        .collect()
}
fn cache_path(p: &str) -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".cache"))
        .join("pulse")
        .join(format!("{p}.json"))
}
fn calc_rate(now: i64, old: &Snapshot, current: &mut [Window]) {
    let elapsed = now - old.time;
    if elapsed < 60 {
        return;
    }
    for w in current {
        if let Some(prev) = old
            .windows
            .iter()
            .find(|x| x.name == w.name && x.reset.is_some() && x.reset == w.reset)
        {
            if w.used >= prev.used {
                let rate = (w.used - prev.used) * 3600.0 / elapsed as f64;
                w.rate_per_hour = Some(rate);
                if rate > 0.0 {
                    w.runway_hours = Some((100.0 - w.used) / rate);
                }
            }
        }
    }
}
fn snapshot(p: &str, token: &str, cached: bool) -> Result<Vec<Window>, String> {
    let now = Utc::now().timestamp();
    let identity = format!("{:x}", Sha256::digest(token.as_bytes()));
    let path = cache_path(p);
    let previous: Option<Snapshot> = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|s: &Snapshot| s.identity == identity && s.time <= now);
    if cached {
        if let Some(s) = &previous {
            if now - s.time < 120 && s.windows.iter().all(|w| w.reset.map_or(true, |r| r > now)) {
                return Ok(s.windows.clone());
            }
        }
    }
    let mut windows = parse(p, &fetch(p, token)?);
    if windows.is_empty() {
        return Err("no quota windows in response".into());
    }
    if let Some(prev) = &previous {
        calc_rate(now, prev, &mut windows);
    }
    // Do not overwrite a useful baseline during rapid polling.
    if previous.as_ref().map_or(true, |s| now - s.time >= 60) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(data) = serde_json::to_vec(&Snapshot {
            time: now,
            identity,
            windows: windows.clone(),
        }) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                if let Ok(mut f) = fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&path)
                {
                    use std::io::Write;
                    let _ = f.write_all(&data);
                }
            }
            #[cfg(not(unix))]
            {
                let _ = fs::write(&path, data);
            }
        }
    }
    Ok(windows)
}
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|x| x == "--help" || x == "-h") {
        println!("pulse [claude|codex|opencode|grok|all] [--json] [--alert] [--threshold 80]\n\nShows subscription quota, observed burn rate, and estimated runway.\n--alert prints only windows at or above the threshold and fails open.");
        return;
    }
    if args.iter().any(|x| x == "--version" || x == "-V") {
        println!("pulse {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut provider = "all";
    let mut threshold = 80.0;
    let mut alert = false;
    let mut json_out = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "claude" | "codex" | "opencode" | "grok" | "all" => provider = &args[i],
            "--alert" => alert = true,
            "--json" => json_out = true,
            "--threshold" => {
                i += 1;
                threshold = args
                    .get(i)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
                    .unwrap_or_else(|| {
                        eprintln!("threshold must be 0 to 100");
                        std::process::exit(2)
                    });
            }
            _ => {
                eprintln!("unknown argument: {}", args[i]);
                std::process::exit(2);
            }
        }
        i += 1;
    }
    let providers: Vec<&str> = if provider == "all" {
        vec!["claude", "codex", "opencode", "grok"]
    } else {
        vec![provider]
    };
    let mut windows = Vec::new();
    let mut errors = Vec::new();
    let mut succeeded = 0;
    for p in providers {
        match credential(p).and_then(|t| snapshot(p, &t, alert)) {
            Ok(mut ws) => {
                succeeded += 1;
                windows.append(&mut ws);
            }
            Err(e) => errors.push(json!({"provider":p,"error":e})),
        }
    }
    if alert {
        windows.retain(|w| w.used >= threshold);
        errors.clear();
    }
    if alert && !json_out && !windows.is_empty() {
        println!("Pulse quota warning: usage is approaching a limit. Account for the remaining quota when planning work.");
    }
    if json_out {
        println!("{}", json!({"windows":windows,"errors":errors}));
    } else {
        for w in &windows {
            let when = w
                .reset
                .and_then(|r| DateTime::from_timestamp(r, 0))
                .map(|d| d.to_rfc3339())
                .unwrap_or_else(|| "unknown".into());
            let pace = w
                .rate_per_hour
                .map(|n| format!("{n:.1} percentage points/hour"))
                .unwrap_or_else(|| "collecting samples".into());
            let runway = w
                .runway_hours
                .map(|n| format!(", runway {n:.1}h"))
                .unwrap_or_default();
            println!(
                "{} {}: {:.1}% used, resets {}, burn {}{}",
                w.provider, w.name, w.used, when, pace, runway
            );
        }
        for e in &errors {
            eprintln!(
                "{}: {}",
                e["provider"].as_str().unwrap_or("?"),
                e["error"].as_str().unwrap_or("unknown")
            );
        }
    }
    if !alert && succeeded == 0 {
        std::process::exit(1);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_all_providers() {
        assert_eq!(
            parse(
                "claude",
                &json!({"five_hour":{"utilization":42,"resets_at":"2026-12-05T00:00:00Z"}})
            )[0]
            .used,
            42.0
        );
        assert_eq!(
            parse(
                "codex",
                &json!({"rate_limit":{"primary_window":{"used_percent":20,"reset_at":42}}})
            )[0]
            .reset,
            Some(42)
        );
        assert_eq!(
            parse("opencode", &json!({"usage":{"weekly":{"percent":90}}}))[0].used,
            90.0
        );
    }
    #[test]
    fn parses_grok_shared_usage_without_guessing() {
        let reading = json!({"config":{"creditUsagePercent":42.5,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-12-12T00:00:00Z"},"productUsage":[{"product":"GrokBuild","usagePercent":90.0}]}});
        let windows = parse("grok", &reading);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].name, "weekly");
        assert_eq!(windows[0].used, 42.5);
        assert!(windows[0].reset.is_some());
        assert!(parse(
            "grok",
            &json!({"config":{"productUsage":[{"product":"GrokBuild","usagePercent":90.0}]}})
        )
        .is_empty());
        assert!(parse("grok", &json!({"config":{"creditUsagePercent":101}})).is_empty());
    }
    #[test]
    fn selects_only_official_unexpired_grok_credentials() {
        let auth = json!({"unrelated":{"oidc_issuer":"https://example.com","key":"wrong"},"https://auth.x.ai::client":{"key":"correct","expires_at":"2099-01-01T00:00:00Z"}});
        assert_eq!(grok_token(&auth).as_deref(), Some("correct"));
        assert!(grok_token(&json!({"https://auth.x.ai::client":{"key":"expired","expires_at":"2020-01-01T00:00:00Z"}})).is_none());
        assert!(grok_token(&json!({"other":{"key":"unrelated"}})).is_none());
    }
    #[test]
    fn rate_requires_same_window_and_time() {
        let mut w = parse(
            "codex",
            &json!({"rate_limit":{"primary_window":{"used_percent":30,"reset_at":20000}}}),
        );
        let mut old = w.clone();
        old[0].used = 20.0;
        let s = Snapshot {
            time: 1000,
            identity: String::new(),
            windows: old,
        };
        calc_rate(4600, &s, &mut w);
        assert_eq!(w[0].rate_per_hour, Some(10.0));
        assert_eq!(w[0].runway_hours, Some(7.0));
        w[0].reset = Some(30000);
        calc_rate(4600, &s, &mut w);
        assert!(w[0].rate_per_hour.is_some());
        let mut fresh = w.clone();
        fresh[0].rate_per_hour = None;
        calc_rate(4600, &s, &mut fresh);
        assert_eq!(fresh[0].rate_per_hour, None);
    }
    #[test]
    fn rejects_invalid_percentages() {
        assert!(parse("claude", &json!({"five_hour":{"utilization":101}})).is_empty());
    }
}
