use crate::providers::{cache_path, Window};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SampleWindow {
    pub name: String,
    pub used: f64,
    pub reset: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub time: i64,
    pub provider: String,
    pub identity: String,
    pub windows: Vec<SampleWindow>,
}

pub(crate) fn append(
    provider: &str,
    identity: &str,
    time: i64,
    windows: &[Window],
) -> io::Result<()> {
    let path = cache_path("history").with_extension("jsonl");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let sample = Sample {
        time,
        provider: provider.into(),
        identity: identity.into(),
        windows: windows
            .iter()
            .map(|w| SampleWindow {
                name: w.name.clone(),
                used: w.used,
                reset: w.reset,
            })
            .collect(),
    };
    let mut line = serde_json::to_vec(&sample)?;
    line.push(b'\n');
    file.write_all(&line)
}
