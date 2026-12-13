use super::{common::*, Provider, Session, Window};
use chrono::Utc;
use serde_json::Value;
use std::{env, path::PathBuf};

pub(super) struct Codex;

fn file_token(data: &Value, now_ms: i64) -> Result<Option<String>, String> {
    let Some(token) = data.pointer("/tokens/access_token").and_then(Value::as_str) else {
        return Ok(None);
    };
    if let Some(expires) = jwt_exp(token).filter(|expires| *expires <= now_ms.div_euclid(1000)) {
        return Err(expiry_message(expires, "open Codex to refresh it"));
    }
    Ok(Some(token.to_owned()))
}

pub(super) fn parse(v: &Value) -> Vec<Window> {
    parse_table(
        &v["rate_limit"],
        &[
            ("primary_window", "primary", "used_percent", "reset_at"),
            ("secondary_window", "secondary", "used_percent", "reset_at"),
        ],
    )
}

impl Provider for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn name(&self) -> &'static str {
        "Codex"
    }
    fn sign_in(&self) -> &'static str {
        "Codex"
    }
    fn session(&self) -> Result<Session, String> {
        if let Some(token) = env_token(&["PULSE_CODEX_TOKEN"]) {
            return Ok(Session::bearer(token));
        }
        let path = env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".codex"))
            .join("auth.json");
        let token = match file_json(path) {
            Some(data) => file_token(&data, Utc::now().timestamp_millis())?,
            None => None,
        };
        token
            .map(Session::bearer)
            .ok_or_else(|| "missing credentials (set PULSE_CODEX_TOKEN)".into())
    }
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String> {
        let client = client()?;
        Ok(parse(&send(
            get(
                &client,
                "https://chatgpt.com/backend-api/wham/usage",
                &session.token,
            ),
            self.sign_in(),
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use serde_json::json;
    #[test]
    fn parses_quota() {
        assert_eq!(
            parse(&json!({"rate_limit":{"primary_window":{"used_percent":20,"reset_at":42}}}))[0]
                .reset,
            Some(42)
        );
    }
    #[test]
    fn detects_file_token_expiry_without_decoding_other_tokens() {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":1700000000}"#);
        let codex = json!({"tokens":{"access_token":format!("{header}.{payload}.")}});
        assert!(file_token(&codex, 1700000000000)
            .unwrap_err()
            .contains("open Codex to refresh it"));
        assert!(file_token(&codex, 1699999999000).unwrap().is_some());
        let opaque = json!({"tokens":{"access_token":"opaque"}});
        assert_eq!(
            file_token(&opaque, 1700000000000).unwrap().as_deref(),
            Some("opaque")
        );
    }
}
