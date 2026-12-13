use super::{common::*, Provider, Session, Window};
use serde_json::Value;
use std::{env, path::PathBuf};

pub(super) struct OpenCode;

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

fn parse(v: &Value) -> Vec<Window> {
    parse_table(
        &v["usage"],
        &[
            ("rolling", "rolling", "percent", "resetsAt"),
            ("weekly", "weekly", "percent", "resetsAt"),
            ("monthly", "monthly", "percent", "resetsAt"),
        ],
    )
}

impl Provider for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }
    fn name(&self) -> &'static str {
        "OpenCode Go"
    }
    fn sign_in(&self) -> &'static str {
        "OpenCode (`opencode auth login`, choose OpenCode Go)"
    }
    fn session(&self) -> Result<Session, String> {
        let token = env_token(&["PULSE_OPENCODE_TOKEN", "OPENCODE_API_KEY"])
            .or_else(|| {
                let path = env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home().join(".local/share"))
                    .join("opencode/auth.json");
                opencode_token(&file_json(path)?)
            })
            .ok_or_else(|| {
                "missing OpenCode credentials (connect OpenCode Go or set PULSE_OPENCODE_TOKEN)"
                    .to_string()
            })?;
        Ok(Session::bearer(token))
    }
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String> {
        let client = client()?;
        Ok(parse(&send(
            get(
                &client,
                "https://opencode.ai/zen/go/v1/usage",
                &session.token,
            ),
            self.sign_in(),
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
    fn parses_quota() {
        assert_eq!(
            parse(&json!({"usage":{"weekly":{"percent":90}}}))[0].used,
            90.0
        );
    }
}
