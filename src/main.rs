mod history;
mod providers;

use chrono::DateTime;
use serde_json::json;
use std::env;

const PROVIDERS: [&str; 6] = [
    "claude",
    "codex",
    "opencode",
    "grok",
    "antigravity",
    "devin",
];

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|x| x == "--help" || x == "-h") {
        println!("pulse [provider] [--json] [--alert] [--threshold N]\npulse record [provider] [--json]\n\nProviders: claude, codex, opencode, grok, antigravity, devin, all\n--alert prints only windows at or above the threshold (default 80) and fails open.\nrecord quietly samples providers.");
        return;
    }
    if args.iter().any(|x| x == "--version" || x == "-V") {
        println!("pulse {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut command = "quick";
    let mut provider = "all";
    let mut threshold = 80.0;
    let mut alert = false;
    let mut json_out = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "record" if command == "quick" => command = &args[i],
            "claude" | "codex" | "opencode" | "grok" | "antigravity" | "devin" | "all" => {
                provider = &args[i]
            }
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
            _ => {
                eprintln!("unknown argument: {}", args[i]);
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if command != "quick" && alert {
        eprintln!("--alert is only available on the quick view");
        std::process::exit(2);
    }
    let selected: Vec<_> = PROVIDERS
        .iter()
        .copied()
        .filter(|p| provider == "all" || *p == provider)
        .collect();
    let mut windows = Vec::new();
    let mut errors = Vec::new();
    let mut succeeded = 0;
    for &p in &selected {
        match providers::snapshot(p, alert) {
            Ok(mut ws) => {
                succeeded += 1;
                windows.append(&mut ws);
            }
            Err(e) => errors.push(json!({"provider":p,"error":e})),
        }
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
    } else {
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
        for e in &errors {
            eprintln!(
                "{}: {}",
                e["provider"].as_str().unwrap_or("?"),
                e["error"].as_str().unwrap_or("unknown")
            );
        }
    }
    if !alert && succeeded == 0 {
        std::process::exit(1);
    }
}
