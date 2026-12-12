use crate::providers::Window;
use std::io::IsTerminal;

pub(crate) fn color_enabled() -> bool {
    if !std::io::stdout().is_terminal() || std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    #[cfg(windows)]
    if enable_ansi_support::enable_ansi_support().is_err() {
        return false;
    }
    true
}

pub(crate) fn paint(text: &str, code: &str) -> String {
    if color_enabled() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.into()
    }
}
pub(crate) fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(100)
}
pub(crate) fn pad(text: &str, width: usize) -> String {
    format!(
        "{text}{}",
        " ".repeat(width.saturating_sub(text.chars().count()))
    )
}
pub(crate) fn bar_text(pct: f64, width: usize) -> String {
    let filled = (pct.clamp(0.0, 100.0) * width as f64 / 100.0).round() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}
pub(crate) fn quota_color(pct: f64) -> &'static str {
    if pct < 60.0 {
        "32"
    } else if pct < 80.0 {
        "33"
    } else {
        "31"
    }
}
pub(crate) fn bar(pct: f64, width: usize) -> String {
    paint(&bar_text(pct, width), quota_color(pct))
}
#[allow(dead_code)]
pub(crate) fn sparkline(values: &[f64]) -> String {
    if values.is_empty() {
        return String::new();
    }
    let max = values.iter().copied().fold(0.0, f64::max);
    let glyphs: Vec<char> = "▁▂▃▄▅▆▇█".chars().collect();
    values
        .iter()
        .map(|v| {
            glyphs[if max <= 0.0 {
                0
            } else {
                (v.max(0.0) / max * 7.0).round().clamp(0.0, 7.0) as usize
            }]
        })
        .collect()
}
pub(crate) fn heat(value: f64, max: f64) -> String {
    let index = if max <= 0.0 || value <= 0.0 {
        0
    } else {
        (value / max * 5.0).ceil().clamp(1.0, 5.0) as usize
    };
    let glyph = [" ", "·", "░", "▒", "▓", "█"][index];
    paint(glyph, &format!("38;5;{}", [238, 24, 30, 36, 42, 46][index]))
}
pub(crate) fn duration(secs: i64) -> String {
    let minutes = secs.max(0) / 60;
    let days = minutes / 1440;
    let hours = minutes % 1440 / 60;
    let mins = minutes % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}
pub(crate) fn money(amount: f64, currency: &str) -> String {
    let amount = amount + 0.0;
    match currency {
        "CAD" => format!("CA${amount:.2}"),
        "USD" => format!("US${amount:.2}"),
        _ => format!("{amount:.2} {currency}"),
    }
}

pub(crate) fn quick(windows: &[Window], now: i64) {
    let mut last = "";
    let name_width = windows
        .iter()
        .map(|w| w.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(32);
    for w in windows {
        let provider = if last == w.provider { "" } else { &w.provider };
        last = &w.provider;
        let reset = w
            .reset
            .map(|r| format!("resets in {}", duration(r - now)))
            .unwrap_or_else(|| "reset unknown".into());
        let burn = if w.provider == "antigravity" {
            "—".into()
        } else {
            w.rate_per_hour
                .map(|r| format!("+{r:.1}/h"))
                .unwrap_or_else(|| "collecting".into())
        };
        let runway = w
            .runway_hours
            .map(|h| {
                let secs = (h * 3600.0) as i64;
                if w.reset.is_some_and(|r| now.saturating_add(secs) < r) {
                    format!(
                        "limit in {} {}",
                        duration(secs),
                        paint("before reset", "31")
                    )
                } else {
                    "ok until reset".into()
                }
            })
            .unwrap_or_default();
        let name = if w.name.chars().count() > name_width {
            format!(
                "{}…",
                w.name
                    .chars()
                    .take(name_width.saturating_sub(1))
                    .collect::<String>()
            )
        } else {
            w.name.clone()
        };
        println!(
            "{} {} {} {:5.1}%  {} {} {runway}",
            pad(provider, 12),
            pad(&name, name_width),
            bar(w.used, 20),
            w.used,
            pad(&reset, 20),
            pad(&burn, 10),
        );
    }
    println!("{}", paint("pulse more · history, value, heatmaps", "2"));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendering() {
        assert_eq!(pad("é█", 4), "é█  ");
        assert_eq!(pad("long", 2), "long");
        assert_eq!(pad("", 3), "   ");
        let b = bar(25., 20);
        assert_eq!(b.chars().count(), 20);
        assert_eq!(b.chars().filter(|c| *c == '█').count(), 5);
        assert_eq!(sparkline(&[0., 1., 2.]), "▁▅█");
        assert_eq!(duration(7800), "2h 10m");
        assert_eq!(duration(356400), "4d 3h");
        assert_eq!(duration(2700), "45m");
        assert_eq!(money(140., "CAD"), "CA$140.00");
        assert_eq!(money(2., "USD"), "US$2.00");
        assert_eq!(money(2., "EUR"), "2.00 EUR");
        assert_eq!(money(-0.0, "CAD"), "CA$0.00");
    }
}
