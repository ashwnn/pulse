use crate::providers::home;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, fs, io, path::PathBuf};

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Subscription {
    pub plan: Option<String>,
    pub monthly: Option<f64>,
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Config {
    pub currency: String,
    pub providers: Vec<String>,
    pub subscriptions: BTreeMap<String, Subscription>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            currency: "CAD".into(),
            providers: Vec::new(),
            subscriptions: BTreeMap::new(),
        }
    }
}

pub(crate) fn path() -> PathBuf {
    env::var_os("PULSE_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".config"))
                .join("pulse/config.toml")
        })
}

pub(crate) fn load() -> Config {
    match fs::read_to_string(path()) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(config)
                if config
                    .subscriptions
                    .values()
                    .all(|s| s.monthly.is_none_or(|n| n.is_finite() && n >= 0.0)) =>
            {
                config
            }
            Ok(_) => {
                eprintln!("invalid Pulse config: monthly prices must be nonnegative and finite");
                Config::default()
            }
            Err(e) => {
                eprintln!("invalid Pulse config: {e}");
                Config::default()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Config::default(),
        Err(e) => {
            eprintln!("cannot read Pulse config: {e}");
            Config::default()
        }
    }
}

pub(crate) fn show(json: bool) -> io::Result<()> {
    let path = path();
    if !path.exists() {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        use std::io::Write;
        let mut file = options.open(&path)?;
        file.write_all(b"# currency = \"CAD\"\n# providers = [\"claude\", \"codex\", \"opencode\", \"antigravity\"]\n\n# [subscriptions.claude]\n# plan = \"Max 5x\"\n# monthly = 140.0\n\n# [subscriptions.codex]\n# monthly = 0.0\n\n# [subscriptions.opencode]\n# monthly = 0.0\n\n# [subscriptions.grok]\n# monthly = 0.0\n\n# [subscriptions.antigravity]\n# monthly = 0.0\n\n# [subscriptions.devin]\n# monthly = 0.0\n")?;
    }
    let contents = fs::read_to_string(&path)?;
    if json {
        println!("{}", serde_json::json!({"path":path,"contents":contents}));
    } else {
        println!("{}\n{}", path.display(), contents);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_prices() {
        let c: Config = toml::from_str("").unwrap();
        assert_eq!(c.currency, "CAD");
        assert!(c.subscriptions.is_empty());
        let c: Config =
            toml::from_str("[subscriptions.claude]\nmonthly = 140.0\nplan = 'Max 5x'").unwrap();
        assert_eq!(c.subscriptions["claude"].monthly, Some(140.0));
    }
}
