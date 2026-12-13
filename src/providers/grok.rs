use super::{common::*, Provider, Session, Window};
use chrono::Utc;
use serde_json::Value;
use std::{env, path::PathBuf};

pub(super) struct Grok;

fn auth_path() -> PathBuf {
    env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".grok"))
        .join("auth.json")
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

fn parse(v: &Value) -> Vec<Window> {
    let config = &v["config"];
    let period = &config["currentPeriod"];
    let name = match period["type"].as_str() {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "weekly",
        Some("USAGE_PERIOD_TYPE_MONTHLY") => "monthly",
        _ => "credits",
    };
    config["creditUsagePercent"]
        .as_f64()
        .and_then(|used| {
            window(
                name,
                used,
                reset(&period["end"]).or_else(|| reset(&config["billingPeriodEnd"])),
            )
        })
        .into_iter()
        .collect()
}

impl Provider for Grok {
    fn id(&self) -> &'static str {
        "grok"
    }
    fn name(&self) -> &'static str {
        "Grok Build"
    }
    fn sign_in(&self) -> &'static str {
        "Grok Build"
    }
    fn session(&self) -> Result<Session, String> {
        if let Some(token) = env_token(&["PULSE_GROK_TOKEN"]) {
            return Ok(Session::bearer(token));
        }
        let token = match file_json(auth_path()) {
            Some(data) => grok_token(&data, Utc::now().timestamp())?,
            None => None,
        };
        token.map(Session::bearer).ok_or_else(|| {
            "missing Grok credentials (sign in with Grok Build or set PULSE_GROK_TOKEN)".into()
        })
    }
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String> {
        let client = client()?;
        let mut req = get(
            &client,
            "https://cli-chat-proxy.grok.com/v1/billing?format=credits",
            &session.token,
        )
        .header("x-grok-client-mode", "cli")
        .header("X-XAI-Token-Auth", "xai-grok-cli");
        if let Some(data) = file_json(auth_path()) {
            if let Some(user_id) = data.as_object().and_then(|entries| {
                entries.iter().find_map(|(name, entry)| {
                    let official = entry["oidc_issuer"].as_str() == Some("https://auth.x.ai")
                        || name.starts_with("https://auth.x.ai::");
                    if official && entry["key"].as_str() == Some(&session.token) {
                        entry["user_id"].as_str()
                    } else {
                        None
                    }
                })
            }) {
                req = req.header("x-userid", user_id);
            }
        }
        Ok(parse(&send(req, self.sign_in())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn parses_grok_shared_usage_without_guessing() {
        let reading = json!({"config":{"creditUsagePercent":42.5,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-12-12T00:00:00Z"},"productUsage":[{"product":"GrokBuild","usagePercent":90.0}]}});
        let windows = parse(&reading);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].name, "weekly");
        assert_eq!(windows[0].used, 42.5);
        assert!(windows[0].reset.is_some());
        assert!(parse(
            &json!({"config":{"productUsage":[{"product":"GrokBuild","usagePercent":90.0}]}})
        )
        .is_empty());
        assert!(parse(&json!({"config":{"creditUsagePercent":101}})).is_empty());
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
}
