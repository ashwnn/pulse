use super::{
    common::{reset, window},
    Provider, Session, Window,
};
use serde_json::Value;
use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Antigravity;

fn parse(v: &Value) -> Vec<Window> {
    v.pointer("/command/data/groups")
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
                    let label = bucket["window"].as_str()?;
                    window(
                        format!("{name} {label}"),
                        (1.0 - fraction) * 100.0,
                        reset(&bucket["reset_time"])
                            .or_else(|| reset(&bucket["resetTime"]))
                            .filter(|r| *r > 0),
                    )
                })
        })
        .collect()
}

impl Provider for Antigravity {
    fn id(&self) -> &'static str {
        "antigravity"
    }
    fn name(&self) -> &'static str {
        "Antigravity"
    }
    fn sign_in(&self) -> &'static str {
        "Antigravity CLI (`agy`)"
    }
    fn session(&self) -> Result<Session, String> {
        Ok(Session {
            token: String::new(),
            identity: "agy-cli".into(),
            base_url: None,
        })
    }
    fn verified(&self) -> bool {
        false
    }
    fn fetch(&self, _session: &Session) -> Result<Vec<Window>, String> {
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
        let value: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| "invalid Antigravity CLI response")?;
        let windows = parse(&value);
        if windows.is_empty() {
            return Err("no quota windows in Antigravity CLI response".into());
        }
        Ok(windows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn parses_antigravity_groups() {
        let data = json!({"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.25,"reset_time":"2026-12-12T00:00:00Z"}]},{"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":1.0,"reset_time":"1970-01-01T00:00:00Z"}]}]}}});
        let w = parse(&data);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].name, "Gemini Models 5h");
        assert_eq!(w[0].used, 75.0);
        assert_eq!(w[1].reset, None);
    }
}
