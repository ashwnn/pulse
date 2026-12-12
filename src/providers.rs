use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Window {
    pub(crate) provider: String,
    pub(crate) name: String,
    pub(crate) used: f64,
    pub(crate) reset: Option<i64>,
    pub(crate) rate_per_hour: Option<f64>,
    pub(crate) runway_hours: Option<f64>,
    #[serde(skip)]
    pub(crate) identity: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    time: i64,
    identity: String,
    windows: Vec<Window>,
    #[serde(default)]
    logged: i64,
}
pub(crate) fn home() -> PathBuf {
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
        "opencode" => {
            return env::var("PULSE_OPENCODE_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    env::var("OPENCODE_API_KEY")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    let path = env::var_os("XDG_DATA_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home().join(".local/share"))
                        .join("opencode/auth.json");
                    opencode_token(&file_json(path)?)
                })
                .ok_or_else(|| {
                    "missing OpenCode credentials (connect OpenCode Go or set PULSE_OPENCODE_TOKEN)"
                        .into()
                });
        }
        "devin" => return devin_credentials().map(|(key, _)| key),
        "grok" => {
            if let Some(token) = env::var("PULSE_GROK_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
            {
                return Ok(token);
            }
            let path = env::var_os("GROK_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".grok"))
                .join("auth.json");
            let token = match file_json(path) {
                Some(data) => grok_token(&data, Utc::now().timestamp())?,
                None => None,
            };
            return token.ok_or_else(|| {
                "missing Grok credentials (sign in with Grok Build or set PULSE_GROK_TOKEN)".into()
            });
        }
        _ => return Err("unknown provider".into()),
    };
    if let Some(token) = env::var(var).ok().filter(|s| !s.trim().is_empty()) {
        return Ok(token);
    }
    let data = file_json(path);
    let token = match data.as_ref() {
        Some(data) => file_token(provider, pointer, data, Utc::now().timestamp_millis())?,
        None => None,
    };
    token.ok_or_else(|| format!("missing credentials (set {var})"))
}

fn expiry_message(expires: i64, action: &str) -> String {
    let time = DateTime::from_timestamp(expires, 0)
        .map(|t| {
            t.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string()
        })
        .unwrap_or_else(|| format!("{expires} (Unix time)"));
    format!("token expired {time}; {action}")
}

fn jwt_exp(token: &str) -> Option<i64> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    parts.next()?;
    if header.is_empty() || parts.next().is_some() {
        return None;
    }
    let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice::<Value>(&payload)
        .ok()?
        .get("exp")?
        .as_i64()
}

fn file_token(
    provider: &str,
    pointer: &str,
    data: &Value,
    now_ms: i64,
) -> Result<Option<String>, String> {
    let Some(token) = data.pointer(pointer).and_then(Value::as_str) else {
        return Ok(None);
    };
    if provider == "claude" {
        if let Some(expires) = data
            .pointer("/claudeAiOauth/expiresAt")
            .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
        {
            if expires <= now_ms {
                return Err(expiry_message(
                    expires.div_euclid(1000),
                    "open Claude Code to refresh it (or set CLAUDE_CODE_OAUTH_TOKEN)",
                ));
            }
        }
    } else if provider == "codex" {
        if let Some(expires) = jwt_exp(token).filter(|expires| *expires <= now_ms.div_euclid(1000))
        {
            return Err(expiry_message(expires, "open Codex to refresh it"));
        }
    }
    Ok(Some(token.to_owned()))
}
fn opencode_token(data: &Value) -> Option<String> {
    ["opencode-go", "opencode"].iter().find_map(|name| {
        let entry = &data[*name];
        let key = match entry["type"].as_str()? {
            "api" => entry["key"].as_str(),
            "oauth" => entry["access"].as_str(),
            _ => None,
        }?;
        (!key.trim().is_empty()).then(|| key.to_owned())
    })
}

fn devin_path(
    xdg: Option<&Path>,
    local: &Path,
    local_exists: bool,
    appdata: Option<&Path>,
) -> PathBuf {
    if let Some(root) = xdg {
        root.join("devin/credentials.toml")
    } else if local_exists {
        local.to_owned()
    } else {
        appdata
            .map(|root| root.join("devin/credentials.toml"))
            .unwrap_or_else(|| local.to_owned())
    }
}

fn devin_credentials() -> Result<(String, String), String> {
    let xdg = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let local = home().join(".local/share/devin/credentials.toml");
    #[cfg(windows)]
    let appdata = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let appdata: Option<PathBuf> = None;
    let path = devin_path(xdg.as_deref(), &local, local.exists(), appdata.as_deref());
    let data = fs::read_to_string(path)
        .map_err(|_| "missing Devin CLI credentials; run devin auth login".to_string())?;
    let data: toml::Value = toml::from_str(&data).map_err(|_| "invalid Devin credentials.toml")?;
    let key = data
        .get("windsurf_api_key")
        .and_then(toml::Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or("missing Devin API key in credentials.toml")?
        .to_owned();
    let server = data
        .get("api_server_url")
        .and_then(toml::Value::as_str)
        .unwrap_or("https://server.codeium.com")
        .to_owned();
    let url = reqwest::Url::parse(&server).map_err(|_| "invalid Devin API server")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid Devin HTTPS API server".into());
    }
    Ok((key, server.trim_end_matches('/').to_string()))
}

fn grok_token(data: &Value, now: i64) -> Result<Option<String>, String> {
    // Accept only the official issuer; don't send unrelated stored credentials.
    let Some(entries) = data.as_object() else {
        return Ok(None);
    };
    let mut expired = None;
    let mut unexpired_official = false;
    for (key, entry) in entries {
        let official = entry["oidc_issuer"].as_str() == Some("https://auth.x.ai")
            || key.starts_with("https://auth.x.ai::");
        if !official {
            continue;
        }
        let token = entry["key"].as_str().filter(|s| !s.trim().is_empty());
        if let Some(expires) = reset(&entry["expires_at"]).filter(|expires| *expires <= now) {
            if token.is_some() {
                expired = Some(expired.map_or(expires, |old: i64| old.max(expires)));
            }
            continue;
        }
        unexpired_official = true;
        if let Some(token) = token {
            return Ok(Some(token.to_owned()));
        }
    }
    if !unexpired_official {
        if let Some(expires) = expired {
            return Err(expiry_message(expires, "open Grok Build to refresh it"));
        }
    }
    Ok(None)
}
fn http_error(provider: &str, status: u16) -> String {
    match status {
        401 | 403 => {
            let client = match provider {
                "claude" => "Claude Code",
                "codex" => "Codex",
                "opencode" => "OpenCode (`opencode auth login`, choose OpenCode Go)",
                "grok" => "Grok Build",
                "devin" => "Devin (`devin auth login`)",
                _ => provider,
            };
            format!("credentials rejected (HTTP {status}); sign in again in {client}")
        }
        429 => "rate limited (HTTP 429); try again in a few minutes".into(),
        _ => format!("HTTP {status}"),
    }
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
    if p == "devin" {
        let (_, server) = devin_credentials()?;
        let key = token;
        let version = "3000.11.205";
        let res = client.post(format!("{server}/exa.seat_management_pb.SeatManagementService/GetUserStatus"))
            .header("Connect-Protocol-Version", "1")
            .json(&json!({"metadata":{"apiKey":key,"ideName":"devin","ideVersion":version,"extensionVersion":version,"locale":"en"}}))
            .send().map_err(|_| "request failed".to_string())?;
        if !res.status().is_success() {
            return Err(http_error(p, res.status().as_u16()));
        }
        return res.json().map_err(|_| "invalid provider response".into());
    }
    let mut req = client
        .get(endpoint(p))
        .bearer_auth(token)
        .header("accept", "application/json")
        .header("user-agent", "pulse-quota/0.1");
    if p == "claude" {
        req = req.header("anthropic-beta", "oauth-2025-04-20");
    } else if p == "grok" {
        req = req
            .header("x-grok-client-mode", "cli")
            .header("X-XAI-Token-Auth", "xai-grok-cli");
        let path = env::var_os("GROK_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".grok"))
            .join("auth.json");
        if let Some(data) = file_json(path) {
            if let Some(user_id) = data.as_object().and_then(|entries| {
                entries.iter().find_map(|(name, entry)| {
                    let official = entry["oidc_issuer"].as_str() == Some("https://auth.x.ai")
                        || name.starts_with("https://auth.x.ai::");
                    if official && entry["key"].as_str() == Some(token) {
                        entry["user_id"].as_str()
                    } else {
                        None
                    }
                })
            }) {
                req = req.header("x-userid", user_id);
            }
        }
    }
    let res = req.send().map_err(|_| "request failed".to_string())?;
    if !res.status().is_success() {
        return Err(http_error(p, res.status().as_u16()));
    }
    res.json()
        .map_err(|_| "invalid provider response".to_string())
}
fn reset(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        .or_else(|| {
            v.as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp()))
        })
}
fn parse(p: &str, v: &Value) -> Vec<Window> {
    if p == "devin" {
        let status = &v["userStatus"]["planStatus"];
        return [
            (
                "daily",
                "dailyQuotaRemainingPercent",
                "dailyQuotaResetAtUnix",
            ),
            (
                "weekly",
                "weeklyQuotaRemainingPercent",
                "weeklyQuotaResetAtUnix",
            ),
        ]
        .iter()
        .filter_map(|(name, pct, at)| {
            let reset_at = reset(&status[*at]);
            let remaining = status[*pct].as_f64().or_else(|| {
                if status[*pct].is_null() && reset_at.is_some() {
                    Some(0.0)
                } else {
                    None
                }
            })?;
            if !remaining.is_finite() || !(0.0..=100.0).contains(&remaining) {
                return None;
            }
            Some(Window {
                provider: p.into(),
                name: (*name).into(),
                used: 100.0 - remaining,
                reset: reset_at,
                rate_per_hour: None,
                runway_hours: None,
                identity: None,
            })
        })
        .collect();
    }
    if p == "antigravity" {
        return v
            .pointer("/command/data/groups")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|group| {
                let name = group["name"]
                    .as_str()
                    .or_else(|| group["display_name"].as_str())
                    .or_else(|| group["displayName"].as_str())
                    .unwrap_or("models")
                    .to_owned();
                group["buckets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(move |bucket| {
                        let fraction = bucket["remaining_fraction"]
                            .as_f64()
                            .or_else(|| bucket["remainingFraction"].as_f64())?;
                        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
                            return None;
                        }
                        let window = bucket["window"].as_str()?;
                        Some(Window {
                            provider: p.into(),
                            name: format!("{name} {window}"),
                            used: (1.0 - fraction) * 100.0,
                            reset: reset(&bucket["reset_time"])
                                .or_else(|| reset(&bucket["resetTime"]))
                                .filter(|r| *r > 0),
                            rate_per_hour: None,
                            runway_hours: None,
                            identity: None,
                        })
                    })
            })
            .collect();
    }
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
                    identity: None,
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
                identity: None,
            })
        })
        .collect()
}
pub(crate) fn cache_path(p: &str) -> PathBuf {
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
fn antigravity() -> Result<Vec<Window>, String> {
    let mut child = Command::new("agy")
        .args(["--print", "/usage", "--output-format", "json"])
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Antigravity CLI not found; install agy and sign in".to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(15) => {
                thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Antigravity CLI timed out or failed".into());
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|_| "Antigravity CLI failed")?;
    if !output.status.success() {
        return Err("Antigravity CLI failed; check agy sign-in".into());
    }
    let value: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| "invalid Antigravity CLI response")?;
    let windows = parse("antigravity", &value);
    if windows.is_empty() {
        return Err("no quota windows in Antigravity CLI response".into());
    }
    Ok(windows)
}
fn should_log(previous: Option<&Snapshot>, windows: &[Window], now: i64) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    now - previous.logged >= 1800
        || previous.windows.len() != windows.len()
        || windows.iter().any(|w| {
            !previous
                .windows
                .iter()
                .any(|old| old.name == w.name && old.used == w.used && old.reset == w.reset)
        })
}

pub(crate) fn snapshot(p: &str, cached: bool) -> Result<Vec<Window>, String> {
    let now = Utc::now().timestamp();
    let token = if p == "antigravity" {
        String::new()
    } else {
        credential(p)?
    };
    let identity = if p == "antigravity" {
        "agy-cli".into()
    } else if p == "devin" {
        let (_, server) = devin_credentials()?;
        format!(
            "{:x}",
            Sha256::digest(format!("{server}\0{token}").as_bytes())
        )
    } else {
        format!("{:x}", Sha256::digest(token.as_bytes()))
    };
    let path = cache_path(p);
    let previous: Option<Snapshot> = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|s: &Snapshot| s.identity == identity && s.time <= now);
    if cached && p != "antigravity" {
        if let Some(s) = &previous {
            if now - s.time < 120 && s.windows.iter().all(|w| w.reset.is_none_or(|r| r > now)) {
                let mut windows = s.windows.clone();
                for window in &mut windows {
                    window.identity = Some(identity.clone());
                }
                return Ok(windows);
            }
        }
    }
    let mut windows = if p == "antigravity" {
        antigravity()?
    } else {
        parse(p, &fetch(p, &token)?)
    };
    if windows.is_empty() {
        return Err("no quota windows in response".into());
    }
    if p != "antigravity" {
        if let Some(prev) = &previous {
            calc_rate(now, prev, &mut windows);
        }
    }
    for window in &mut windows {
        window.identity = Some(identity.clone());
    }
    // Do not overwrite a useful baseline during rapid polling.
    if previous.as_ref().is_none_or(|s| now - s.time >= 60) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut logged = previous.as_ref().map_or(0, |s| s.logged);
        if should_log(previous.as_ref(), &windows, now)
            && crate::history::append(p, &identity, now, &windows).is_ok()
        {
            logged = now;
        }
        if let Ok(data) = serde_json::to_vec(&Snapshot {
            time: now,
            identity,
            windows: windows.clone(),
            logged,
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opencode_finds_saved_keys() {
        assert_eq!(opencode_token(&json!({"opencode-go":{"type":"api","key":"go"},"opencode":{"type":"api","key":"zen"}})).as_deref(), Some("go"));
        assert_eq!(
            opencode_token(&json!({"opencode":{"type":"oauth","access":"token"}})).as_deref(),
            Some("token")
        );
        assert!(opencode_token(&json!({"other":{"type":"api","key":"wrong"}})).is_none());
    }
    #[test]
    fn parses_devin_quota_and_omitted_zero() {
        let data = json!({"userStatus":{"planStatus":{"dailyQuotaRemainingPercent":40,"dailyQuotaResetAtUnix":"1900000000","weeklyQuotaResetAtUnix":"1900000100"}}});
        let w = parse("devin", &data);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].used, 60.0);
        assert_eq!(w[1].used, 100.0);
        assert_eq!(w[0].reset, Some(1900000000));
        assert!(parse("devin", &json!({"userStatus":{"planStatus":{}}})).is_empty());
    }
    #[test]
    fn parses_antigravity_groups() {
        let data = json!({"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.25,"reset_time":"2026-12-12T00:00:00Z"}]},{"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":1.0,"reset_time":"1970-01-01T00:00:00Z"}]}]}}});
        let w = parse("antigravity", &data);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].name, "Gemini Models 5h");
        assert_eq!(w[0].used, 75.0);
        assert_eq!(w[1].reset, None);
    }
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
        let now = Utc::now().timestamp();
        assert_eq!(grok_token(&auth, now).unwrap().as_deref(), Some("correct"));
        let expired = json!({"https://auth.x.ai::client":{"key":"expired","expires_at":"2020-01-01T00:00:00Z"}});
        assert!(grok_token(&expired, now)
            .unwrap_err()
            .contains("open Grok Build to refresh it"));
        assert!(grok_token(&json!({"other":{"key":"unrelated"}}), now)
            .unwrap()
            .is_none());
        let mixed = json!({"https://auth.x.ai::old":{"key":"expired","expires_at":"2020-01-01T00:00:00Z"},"https://auth.x.ai::new":{"key":"new","expires_at":"2099-01-01T00:00:00Z"}});
        assert_eq!(grok_token(&mixed, now).unwrap().as_deref(), Some("new"));
    }
    #[test]
    fn selects_devin_credential_path() {
        let local = Path::new("home/.local/share/devin/credentials.toml");
        let xdg = Path::new("xdg");
        let roaming = Path::new("roaming");
        assert_eq!(
            devin_path(Some(xdg), local, true, Some(roaming)),
            xdg.join("devin/credentials.toml")
        );
        assert_eq!(devin_path(None, local, true, Some(roaming)), local);
        assert_eq!(
            devin_path(None, local, false, Some(roaming)),
            roaming.join("devin/credentials.toml")
        );
        assert_eq!(devin_path(None, local, false, None), local);
    }
    #[test]
    fn detects_file_token_expiry_without_decoding_other_tokens() {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":1700000000}"#);
        let token = format!("{header}.{payload}.");
        assert_eq!(jwt_exp(&token), Some(1700000000));
        assert_eq!(jwt_exp("not-a-jwt"), None);
        assert_eq!(jwt_exp("x.not-base64!.y"), None);
        let codex = json!({"tokens":{"access_token":token}});
        let pointer = "/tokens/access_token";
        assert!(file_token("codex", pointer, &codex, 1700000000000)
            .unwrap_err()
            .contains("open Codex to refresh it"));
        assert!(file_token("codex", pointer, &codex, 1699999999000)
            .unwrap()
            .is_some());
        let opaque = json!({"tokens":{"access_token":"opaque"}});
        assert_eq!(
            file_token("codex", pointer, &opaque, 1700000000000)
                .unwrap()
                .as_deref(),
            Some("opaque")
        );
        let claude =
            json!({"claudeAiOauth":{"accessToken":"example","expiresAt":1700000000000_i64}});
        let pointer = "/claudeAiOauth/accessToken";
        let error = file_token("claude", pointer, &claude, 1700000000000).unwrap_err();
        assert!(error.starts_with("token expired "));
        assert!(
            error.ends_with("; open Claude Code to refresh it (or set CLAUDE_CODE_OAUTH_TOKEN)")
        );
        assert!(file_token("claude", pointer, &claude, 1699999999999)
            .unwrap()
            .is_some());
        let malformed_expiry =
            json!({"claudeAiOauth":{"accessToken":"example","expiresAt":"2099-01-01T00:00:00Z"}});
        assert!(
            file_token("claude", pointer, &malformed_expiry, 1700000000000)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn explains_http_failures() {
        assert_eq!(
            http_error("claude", 401),
            "credentials rejected (HTTP 401); sign in again in Claude Code"
        );
        assert_eq!(
            http_error("codex", 403),
            "credentials rejected (HTTP 403); sign in again in Codex"
        );
        assert!(http_error("opencode", 401).contains("opencode auth login"));
        assert!(http_error("grok", 403).contains("Grok Build"));
        assert!(http_error("devin", 401).contains("devin auth login"));
        assert_eq!(
            http_error("claude", 429),
            "rate limited (HTTP 429); try again in a few minutes"
        );
        assert_eq!(http_error("claude", 500), "HTTP 500");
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
            logged: 1000,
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
    #[test]
    fn history_dedupe() {
        let w = parse("claude", &json!({"five_hour":{"utilization":42}}));
        let s = Snapshot {
            time: 100,
            identity: "x".into(),
            windows: w.clone(),
            logged: 100,
        };
        assert!(should_log(None, &w, 200));
        assert!(!should_log(Some(&s), &w, 1899));
        assert!(should_log(Some(&s), &w, 1900));
        let mut changed = w.clone();
        changed[0].used += 1.0;
        assert!(should_log(Some(&s), &changed, 200));
    }
    #[test]
    fn internal_identity_is_not_in_json() {
        let mut w = parse("claude", &json!({"five_hour":{"utilization":42}}));
        w[0].identity = Some("fingerprint".into());
        assert!(serde_json::to_value(&w[0])
            .unwrap()
            .get("identity")
            .is_none());
    }
}
