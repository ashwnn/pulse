use super::{common::*, Provider, Session, Window};
use chrono::Utc;
use serde_json::Value;
use std::{env, path::PathBuf};

pub(super) struct Claude;

fn file_token(data: &Value, now_ms: i64) -> Result<Option<String>, String> {
    let Some(token) = data
        .pointer("/claudeAiOauth/accessToken")
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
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
    Ok(Some(token.to_owned()))
}

pub(super) fn parse(v: &Value) -> Vec<Window> {
    parse_table(
        v,
        &[
            ("five_hour", "5h", "utilization", "resets_at"),
            ("seven_day", "7d", "utilization", "resets_at"),
            ("seven_day_sonnet", "7d sonnet", "utilization", "resets_at"),
        ],
    )
}

impl Provider for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn name(&self) -> &'static str {
        "Claude"
    }
    fn sign_in(&self) -> &'static str {
        "Claude Code"
    }
    fn session(&self) -> Result<Session, String> {
        if let Some(token) = env_token(&["CLAUDE_CODE_OAUTH_TOKEN"]) {
            return Ok(Session::bearer(token));
        }
        let path = env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".claude"))
            .join(".credentials.json");
        let token = match file_json(path) {
            Some(data) => file_token(&data, Utc::now().timestamp_millis())?,
            None => None,
        };
        token
            .map(Session::bearer)
            .ok_or_else(|| "missing credentials (set CLAUDE_CODE_OAUTH_TOKEN)".into())
    }
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String> {
        let client = client()?;
        let req = get(
            &client,
            "https://api.anthropic.com/api/oauth/usage",
            &session.token,
        )
        .header("anthropic-beta", "oauth-2025-04-20");
        Ok(parse(&send(req, self.sign_in())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn parses_quota_and_rejects_invalid_percentages() {
        assert_eq!(
            parse(&json!({"five_hour":{"utilization":42,"resets_at":"2026-12-05T00:00:00Z"}}))[0]
                .used,
            42.0
        );
        assert!(parse(&json!({"five_hour":{"utilization":101}})).is_empty());
    }
    #[test]
    fn detects_file_token_expiry() {
        let claude =
            json!({"claudeAiOauth":{"accessToken":"example","expiresAt":1700000000000_i64}});
        let error = file_token(&claude, 1700000000000).unwrap_err();
        assert!(error.starts_with("token expired "));
        assert!(
            error.ends_with("; open Claude Code to refresh it (or set CLAUDE_CODE_OAUTH_TOKEN)")
        );
        assert!(file_token(&claude, 1699999999999).unwrap().is_some());
        let malformed_expiry =
            json!({"claudeAiOauth":{"accessToken":"example","expiresAt":"2099-01-01T00:00:00Z"}});
        assert!(file_token(&malformed_expiry, 1700000000000)
            .unwrap()
            .is_some());
    }
}
