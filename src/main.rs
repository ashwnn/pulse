mod config;
mod history;
mod providers;
mod render;
mod report;

use chrono::{DateTime, Utc};
use serde_json::json;
use std::env;

fn selected_providers(provider: Option<&str>, configured: &[String]) -> Vec<&'static str> {
    let mut selected = Vec::new();
    for name in configured {
        if let Some(provider) = providers::find(name).map(|p| p.id()) {
            if !selected.contains(&provider) {
                selected.push(provider);
            }
        } else {
            eprintln!("unknown configured provider: {name}");
        }
    }
    if let Some(provider) = provider {
        providers::ALL
            .iter()
            .map(|p| p.id())
            .filter(|p| provider == "all" || *p == provider)
            .collect()
    } else if configured.is_empty() {
        providers::ALL.iter().map(|p| p.id()).collect()
    } else {
        selected
    }
}

fn period(input: &str) -> Option<i64> {
    let unit = input.chars().last()?;
    let number = input.strip_suffix(unit)?;
    let n = number.parse::<i64>().ok()?;
    let days = match unit {
        'd' => n,
        'w' => n.checked_mul(7)?,
        _ => return None,
    };
    (1..=365).contains(&days).then_some(days)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|x| x == "--help" || x == "-h") {
        let providers = providers::ALL
            .iter()
            .map(|p| p.id())
            .collect::<Vec<_>>()
            .join(", ");
        println!("pulse [provider] [--json] [--alert] [--threshold N]\npulse more|report [provider] [--period Nd|Nw] [--json]\npulse record [provider] [--json]\npulse config [provider] [--json]\n\nProviders: {providers}, all\n--alert prints only windows at or above the threshold (default 80) and fails open.\nmore reports history and subscription value; record quietly samples providers.");
        return;
    }
    if args.iter().any(|x| x == "--version" || x == "-V") {
        println!("pulse {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut command = "quick";
    let mut provider = None;
    let mut threshold = 80.0;
    let mut alert = false;
    let mut json_out = false;
    let mut days = 30;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "more" | "report" | "record" | "config" if command == "quick" => command = &args[i],
            s if s == "all" || providers::find(s).is_some() => provider = Some(args[i].as_str()),
            "--alert" => alert = true,
            "--json" => json_out = true,
            "--threshold" => {
                i += 1;
                threshold = args
                    .get(i)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
                    .unwrap_or_else(|| {
                        eprintln!("threshold must be 0 to 100");
                        std::process::exit(2)
                    });
            }
            "--period" if command == "more" || command == "report" => {
                i += 1;
                days = args.get(i).and_then(|s| period(s)).unwrap_or_else(|| {
                    eprintln!("period must be 1 to 365 days (e.g. 30d or 4w)");
                    std::process::exit(2)
                });
            }
            _ => {
                eprintln!("unknown argument: {}", args[i]);
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if command == "config" {
        if let Err(e) = config::show(json_out) {
            eprintln!("cannot open Pulse config: {e}");
            std::process::exit(1);
        }
        let _ = config::load();
        return;
    }
    if command != "quick" && alert {
        eprintln!("--alert is only available on the quick view");
        std::process::exit(2);
    }
    let config = config::load();
    let selected = selected_providers(provider, &config.providers);
    let mut windows = Vec::new();
    let mut errors = Vec::new();
    let mut succeeded = 0;
    for &p in &selected {
        match providers::snapshot(
            providers::find(p).expect("selected provider is registered"),
            alert,
        ) {
            Ok(mut ws) => {
                succeeded += 1;
                windows.append(&mut ws);
            }
            Err(e) => errors.push(json!({"provider":p,"error":e})),
        }
    }
    if command == "more" || command == "report" {
        let now = Utc::now().timestamp();
        let mut samples = match history::load(now, days, provider.unwrap_or("all")) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cannot read Pulse history: {e}");
                std::process::exit(1);
            }
        };
        samples.retain(|s| selected.contains(&s.provider.as_str()));
        if samples.is_empty() && !json_out {
            println!(
                "No history yet. History builds as pulse, harness hooks, or pulse record run."
            );
            return;
        }
        let analysis = history::analyze(&samples, now, days, &windows);
        report::show(analysis, now, days, &config, &selected, errors, json_out);
        return;
    }
    if alert {
        windows.retain(|w| w.used >= threshold);
        errors.clear();
    }
    if command == "record" {
        if json_out {
            println!("{}", json!({"windows":windows,"errors":errors}));
        }
        for e in &errors {
            eprintln!(
                "{}: {}",
                e["provider"].as_str().unwrap_or("?"),
                e["error"].as_str().unwrap_or("unknown")
            );
        }
        if succeeded == 0 {
            std::process::exit(1);
        }
        return;
    }
    if alert && !json_out && !windows.is_empty() {
        println!("Pulse quota warning: usage is approaching a limit. Account for the remaining quota when planning work.");
    }
    if json_out {
        println!("{}", json!({"windows":windows,"errors":errors}));
    } else if alert {
        for w in &windows {
            let when = w
                .reset
                .and_then(|r| DateTime::from_timestamp(r, 0))
                .map(|d| d.to_rfc3339())
                .unwrap_or_else(|| "unknown".into());
            let pace = w
                .rate_per_hour
                .map(|n| format!("{n:.1} percentage points/hour"))
                .unwrap_or_else(|| "collecting samples".into());
            let runway = w
                .runway_hours
                .map(|n| format!(", runway {n:.1}h"))
                .unwrap_or_default();
            println!(
                "{} {}: {:.1}% used, resets {}, burn {}{}",
                w.provider, w.name, w.used, when, pace, runway
            );
        }
    } else {
        render::quick(&windows, Utc::now().timestamp());
        for e in &errors {
            eprintln!(
                "{}",
                render::paint(
                    &format!(
                        "{}: {}",
                        e["provider"].as_str().unwrap_or("?"),
                        e["error"].as_str().unwrap_or("unknown")
                    ),
                    "2"
                )
            );
        }
    }
    if !alert && succeeded == 0 {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn periods() {
        assert_eq!(period("7d"), Some(7));
        assert_eq!(period("4w"), Some(28));
        for s in ["0d", "400d", "junk", "", "☃"] {
            assert_eq!(period(s), None);
        }
    }
    #[test]
    fn configured_providers_and_explicit_overrides() {
        let configured = vec![
            "codex".into(),
            "unknown".into(),
            "claude".into(),
            "codex".into(),
        ];
        assert_eq!(selected_providers(None, &configured), ["codex", "claude"]);
        assert_eq!(selected_providers(Some("grok"), &configured), ["grok"]);
        let ids: Vec<_> = providers::ALL.iter().map(|p| p.id()).collect();
        assert_eq!(selected_providers(Some("all"), &configured), ids);
        assert_eq!(selected_providers(None, &[]), ids);
        assert!(selected_providers(None, &["unknown".into()]).is_empty());
    }
}
