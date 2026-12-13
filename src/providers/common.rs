use super::Window;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Local};
use reqwest::blocking::{Client, RequestBuilder};
use serde_json::Value;
use std::{env, fs, path::PathBuf, time::Duration};

pub(crate) fn home() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

pub(super) fn file_json(p: PathBuf) -> Option<Value> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}

pub(super) fn env_token(vars: &[&str]) -> Option<String> {
    vars.iter()
        .find_map(|var| env::var(var).ok().filter(|s| !s.trim().is_empty()))
}

pub(super) fn expiry_message(expires: i64, action: &str) -> String {
    let time = DateTime::from_timestamp(expires, 0)
        .map(|t| {
            t.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string()
        })
        .unwrap_or_else(|| format!("{expires} (Unix time)"));
    format!("token expired {time}; {action}")
}

pub(super) fn jwt_exp(token: &str) -> Option<i64> {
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

pub(super) fn reset(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        .or_else(|| {
            v.as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp()))
        })
}

pub(super) fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "could not initialize HTTP client".to_string())
}

pub(super) fn get(client: &Client, endpoint: &str, token: &str) -> RequestBuilder {
    client
        .get(endpoint)
        .bearer_auth(token)
        .header("accept", "application/json")
        .header("user-agent", "pulse-quota/0.1")
}

pub(super) fn http_error(sign_in: &str, status: u16) -> String {
    match status {
        401 | 403 => format!("credentials rejected (HTTP {status}); sign in again in {sign_in}"),
        429 => "rate limited (HTTP 429); try again in a few minutes".into(),
        _ => format!("HTTP {status}"),
    }
}

pub(super) fn send(req: RequestBuilder, sign_in: &str) -> Result<Value, String> {
    let res = req.send().map_err(|_| "request failed".to_string())?;
    if !res.status().is_success() {
        return Err(http_error(sign_in, res.status().as_u16()));
    }
    res.json()
        .map_err(|_| "invalid provider response".to_string())
}

pub(super) fn window(name: impl Into<String>, used: f64, reset: Option<i64>) -> Option<Window> {
    if !used.is_finite() || !(0.0..=100.0).contains(&used) {
        return None;
    }
    Some(Window {
        provider: String::new(),
        name: name.into(),
        used,
        reset,
        rate_per_hour: None,
        runway_hours: None,
        identity: None,
    })
}

pub(super) fn parse_table(root: &Value, keys: &[(&str, &str, &str, &str)]) -> Vec<Window> {
    keys.iter()
        .filter_map(|(key, name, pct, at)| {
            let w = &root[*key];
            window(*name, w[*pct].as_f64()?, reset(&w[*at]))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::find;
    #[test]
    fn explains_http_failures() {
        let sign_in = |id| find(id).unwrap().sign_in();
        assert_eq!(
            http_error(sign_in("claude"), 401),
            "credentials rejected (HTTP 401); sign in again in Claude Code"
        );
        assert_eq!(
            http_error(sign_in("codex"), 403),
            "credentials rejected (HTTP 403); sign in again in Codex"
        );
        assert!(http_error(sign_in("opencode"), 401).contains("opencode auth login"));
        assert!(http_error(sign_in("grok"), 403).contains("Grok Build"));
        assert!(http_error(sign_in("devin"), 401).contains("devin auth login"));
        assert_eq!(
            http_error(sign_in("claude"), 429),
            "rate limited (HTTP 429); try again in a few minutes"
        );
        assert_eq!(http_error(sign_in("claude"), 500), "HTTP 500");
    }
    #[test]
    fn decodes_jwt_expiry() {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":1700000000}"#);
        assert_eq!(jwt_exp(&format!("{header}.{payload}.")), Some(1700000000));
        assert_eq!(jwt_exp("not-a-jwt"), None);
        assert_eq!(jwt_exp("x.not-base64!.y"), None);
    }
}
