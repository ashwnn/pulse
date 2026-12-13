//! Add a provider by implementing `Provider` in a new file, adding it to the
//! registry below, and adding parser tests with a sample response.

mod common;

use chrono::Utc;
pub(crate) use common::home;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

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

pub(crate) struct Session {
    pub(crate) token: String,
    /// Stable, non-secret account fingerprint keying cache and history.
    pub(crate) identity: String,
    /// Overrides the provider's default API base (Devin reads it from credentials).
    pub(crate) base_url: Option<String>,
}

impl Session {
    /// Bearer-token session fingerprinted by the SHA-256 of the token.
    pub(crate) fn bearer(token: String) -> Self {
        let identity = format!("{:x}", Sha256::digest(token.as_bytes()));
        Self {
            token,
            identity,
            base_url: None,
        }
    }
}

pub(crate) trait Provider: Sync {
    /// Identifier used on the command line, in config and in history ("claude").
    fn id(&self) -> &'static str;
    /// Human-readable name ("Antigravity").
    fn name(&self) -> &'static str;
    /// Where to sign in again when credentials are rejected ("Claude Code").
    fn sign_in(&self) -> &'static str;
    /// Reads existing local credentials without refreshing or modifying them.
    fn session(&self) -> Result<Session, String>;
    /// Fetches and parses the current quota windows.
    fn fetch(&self, session: &Session) -> Result<Vec<Window>, String>;
    /// Whether readings are tied to a verified account. Unverified providers are always
    /// fetched live, get no burn rate or forecast, and are marked in reports.
    fn verified(&self) -> bool {
        true
    }
}

macro_rules! registry {
    ($($module:ident::$provider:ident),+ $(,)?) => {
        $(mod $module;)+
        pub(crate) const ALL: &[&dyn Provider] = &[$(&$module::$provider),+];
    };
}

registry! {
    claude::Claude,
    codex::Codex,
    opencode::OpenCode,
    grok::Grok,
    antigravity::Antigravity,
    devin::Devin,
}

pub(crate) fn find(id: &str) -> Option<&'static dyn Provider> {
    ALL.iter().copied().find(|p| p.id() == id)
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    time: i64,
    identity: String,
    windows: Vec<Window>,
    #[serde(default)]
    logged: i64,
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

pub(crate) fn snapshot(p: &dyn Provider, cached: bool) -> Result<Vec<Window>, String> {
    let now = Utc::now().timestamp();
    let session = p.session()?;
    let identity = session.identity.clone();
    let path = cache_path(p.id());
    let previous: Option<Snapshot> = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|s: &Snapshot| s.identity == identity && s.time <= now);
    if cached && p.verified() {
        if let Some(s) = &previous {
            if now - s.time < 120 && s.windows.iter().all(|w| w.reset.is_none_or(|r| r > now)) {
                let mut windows = s.windows.clone();
                for window in &mut windows {
                    window.provider = p.id().into();
                    window.identity = Some(identity.clone());
                }
                return Ok(windows);
            }
        }
    }
    let mut windows = p.fetch(&session)?;
    if windows.is_empty() {
        return Err("no quota windows in response".into());
    }
    if p.verified() {
        if let Some(prev) = &previous {
            calc_rate(now, prev, &mut windows);
        }
    }
    for window in &mut windows {
        window.provider = p.id().into();
        window.identity = Some(identity.clone());
    }
    // Do not overwrite a useful baseline during rapid polling.
    if previous.as_ref().is_none_or(|s| now - s.time >= 60) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut logged = previous.as_ref().map_or(0, |s| s.logged);
        if should_log(previous.as_ref(), &windows, now)
            && crate::history::append(p.id(), &identity, now, &windows).is_ok()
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
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn registry_ids_are_unique_and_unreserved() {
        let mut ids = HashSet::new();
        for p in ALL {
            let id = p.id();
            assert!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase()));
            assert!(!["all", "more", "report", "record", "config"].contains(&id));
            assert!(ids.insert(id));
            assert_eq!(find(id).unwrap().id(), id);
        }
        assert!(find("all").is_none());
    }
    #[test]
    fn sessions_and_parsers_keep_identity_separate() {
        let session = Session::bearer("abc".into());
        assert_eq!(
            session.identity,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(session.base_url.is_none());
        let w = claude::parse(&json!({"five_hour":{"utilization":42}}));
        assert_eq!(w[0].provider, "");
        assert!(w[0].identity.is_none());
        let p = find("antigravity").unwrap();
        assert!(!p.verified());
        assert_eq!(p.session().unwrap().identity, "agy-cli");
    }
    #[test]
    fn snapshot_respects_verification_and_stamps_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Fake {
            id: &'static str,
            verified: bool,
            calls: AtomicUsize,
            reset: i64,
        }
        impl Provider for Fake {
            fn id(&self) -> &'static str {
                self.id
            }
            fn name(&self) -> &'static str {
                self.id
            }
            fn sign_in(&self) -> &'static str {
                self.id
            }
            fn session(&self) -> Result<Session, String> {
                Ok(Session::bearer("fake".into()))
            }
            fn fetch(&self, _: &Session) -> Result<Vec<Window>, String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    common::window("daily", 30.0, Some(self.reset)).unwrap()
                ])
            }
            fn verified(&self) -> bool {
                self.verified
            }
        }

        if env::var_os("PULSE_SNAPSHOT_TEST_CHILD").is_none() {
            let dir = env::temp_dir().join(format!(
                "pulse-snapshot-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let output = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "providers::tests::snapshot_respects_verification_and_stamps_windows",
                ])
                .env("PULSE_SNAPSHOT_TEST_CHILD", "1")
                .env("XDG_CACHE_HOME", &dir)
                .output()
                .unwrap();
            let _ = fs::remove_dir_all(&dir);
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        for verified in [true, false] {
            let now = Utc::now().timestamp();
            let p = Fake {
                id: if verified {
                    "fakeverified"
                } else {
                    "fakeunverified"
                },
                verified,
                calls: AtomicUsize::new(0),
                reset: now + 86400,
            };
            let identity = p.session().unwrap().identity;
            let mut old = common::window("daily", 20.0, Some(p.reset)).unwrap();
            old.provider = p.id().into();
            let previous = Snapshot {
                time: now - 3600,
                identity: identity.clone(),
                windows: vec![old],
                logged: now - 3600,
            };
            let path = cache_path(p.id());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, serde_json::to_vec(&previous).unwrap()).unwrap();
            let first = snapshot(&p, true).unwrap();
            assert_eq!(first[0].provider, p.id());
            assert_eq!(first[0].identity.as_deref(), Some(identity.as_str()));
            assert_eq!(first[0].rate_per_hour.is_some(), verified);
            assert_eq!(first[0].runway_hours.is_some(), verified);
            let second = snapshot(&p, true).unwrap();
            assert_eq!(second[0].provider, p.id());
            assert_eq!(second[0].identity.as_deref(), Some(identity.as_str()));
            assert_eq!(p.calls.load(Ordering::SeqCst), if verified { 1 } else { 2 });
        }
    }
    #[test]
    fn rate_requires_same_window_and_time() {
        let mut w = codex::parse(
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
    fn history_dedupe() {
        let w = claude::parse(&json!({"five_hour":{"utilization":42}}));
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
        let mut w = claude::parse(&json!({"five_hour":{"utilization":42}}));
        w[0].identity = Some("fingerprint".into());
        assert!(serde_json::to_value(&w[0])
            .unwrap()
            .get("identity")
            .is_none());
    }
}
