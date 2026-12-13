use super::{common::*, Provider, Session, Window};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub(super) struct Devin;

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

fn parse(v: &Value) -> Vec<Window> {
    let status = &v["userStatus"]["planStatus"];
    [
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
        window(*name, 100.0 - remaining, reset_at)
    })
    .collect()
}

impl Provider for Devin {
    fn id(&self) -> &'static str {
        "devin"
    }
    fn name(&self) -> &'static str {
        "Devin"
    }
    fn sign_in(&self) -> &'static str {
        "Devin (`devin auth login`)"
    }
    fn session(&self) -> Result<Session, String> {
        let (token, server) = devin_credentials()?;
        let identity = format!(
            "{:x}",
            Sha256::digest(format!("{server}\0{token}").as_bytes())
        );
        Ok(Session {
            token,
            identity,
            base_url: Some(server),
        })
    }
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String> {
        let client = client()?;
        let server = session
            .base_url
            .as_deref()
            .expect("Devin session has an API server");
        let version = "3000.11.205";
        let req = client.post(format!("{server}/exa.seat_management_pb.SeatManagementService/GetUserStatus"))
            .header("Connect-Protocol-Version", "1")
            .json(&json!({"metadata":{"apiKey":session.token,"ideName":"devin","ideVersion":version,"extensionVersion":version,"locale":"en"}}));
        Ok(parse(&send(req, self.sign_in())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_devin_quota_and_omitted_zero() {
        let data = json!({"userStatus":{"planStatus":{"dailyQuotaRemainingPercent":40,"dailyQuotaResetAtUnix":"1900000000","weeklyQuotaResetAtUnix":"1900000100"}}});
        let w = parse(&data);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].used, 60.0);
        assert_eq!(w[1].used, 100.0);
        assert_eq!(w[0].reset, Some(1900000000));
        assert!(parse(&json!({"userStatus":{"planStatus":{}}})).is_empty());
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
}
