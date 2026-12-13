use crate::providers::{self, Window};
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

fn ranked(windows: &[Window]) -> Vec<Vec<&Window>> {
    let mut groups: Vec<Vec<&Window>> = Vec::new();
    for w in windows {
        if let Some(group) = groups.iter_mut().find(|g| g[0].provider == w.provider) {
            group.push(w);
        } else {
            groups.push(vec![w]);
        }
    }
    for group in &mut groups {
        group.sort_by_key(|w| (w.reset.is_none(), w.reset));
    }
    groups.sort_by_key(|g| (g[0].reset.is_none(), g[0].reset));
    groups
}

fn reset_color(soonest: Option<i64>, now: i64) -> Option<&'static str> {
    let secs = soonest?.saturating_sub(now);
    if secs < 6 * 3600 {
        Some("31")
    } else if secs < 24 * 3600 {
        Some("33")
    } else {
        None
    }
}

pub(crate) fn quick(windows: &[Window], now: i64) {
    let groups = ranked(windows);
    let provider_width = groups
        .iter()
        .enumerate()
        .map(|(i, group)| format!("#{} {}", i + 1, group[0].provider).chars().count())
        .max()
        .unwrap_or(0)
        .max(12);
    let name_width = windows
        .iter()
        .map(|w| w.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(32);
    let mut rows = Vec::new();
    let mut longest = 0;
    for (i, group) in groups.iter().enumerate() {
        let mut group_rows = Vec::new();
        for (j, w) in group.iter().enumerate() {
            let label = if j == 0 {
                format!("#{} {}", i + 1, w.provider)
            } else {
                String::new()
            };
            let colored_label = if j == 0 {
                reset_color(group[0].reset, now)
                    .map(|code| paint(&label, code))
                    .unwrap_or_else(|| label.clone())
            } else {
                String::new()
            };
            let provider = format!(
                "{}{}",
                colored_label,
                " ".repeat(provider_width.saturating_sub(label.chars().count()))
            );
            let reset = w
                .reset
                .map(|r| format!("resets in {}", duration(r - now)))
                .unwrap_or_else(|| "reset unknown".into());
            let burn = if providers::find(&w.provider).is_some_and(|p| !p.verified()) {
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
                        format!("limit in {} before reset", duration(secs))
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
            let plain = format!(
                "{} {} {} {:5.1}%  {} {} {runway}",
                pad(&label, provider_width),
                pad(&name, name_width),
                bar_text(w.used, 20),
                w.used,
                pad(&reset, 20),
                pad(&burn, 10),
            );
            longest = longest.max(plain.chars().count());
            let runway = runway.replace("before reset", &paint("before reset", "31"));
            group_rows.push(format!(
                "{} {} {} {:5.1}%  {} {} {runway}",
                provider,
                pad(&name, name_width),
                bar(w.used, 20),
                w.used,
                pad(&reset, 20),
                pad(&burn, 10),
            ));
        }
        rows.push(group_rows);
    }
    let separator = paint(&"─".repeat(longest.min(width())), "2");
    for (i, group) in rows.iter().enumerate() {
        if i > 0 {
            println!("{separator}");
        }
        for row in group {
            println!("{row}");
        }
    }
    println!("{}", paint("pulse more · history, value, heatmaps", "2"));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranks_groups_and_windows_stably_by_reset() {
        let rows = [
            ("beta", "unknown", None),
            ("alpha", "late", Some(20)),
            ("unknown-one", "first", None),
            ("beta", "first", Some(10)),
            ("gamma", "first", Some(10)),
            ("alpha", "first", Some(10)),
            ("alpha", "second", Some(10)),
            ("unknown-two", "only", None),
            ("unknown-one", "second", None),
            ("beta", "maximum", Some(i64::MAX)),
        ];
        let windows: Vec<_> = rows
            .into_iter()
            .map(|(provider, name, reset)| Window {
                provider: provider.into(),
                name: name.into(),
                used: 0.0,
                reset,
                rate_per_hour: None,
                runway_hours: None,
                identity: None,
            })
            .collect();
        let groups = ranked(&windows);
        let names: Vec<Vec<(&str, &str)>> = groups
            .iter()
            .map(|group| {
                group
                    .iter()
                    .map(|w| (w.provider.as_str(), w.name.as_str()))
                    .collect()
            })
            .collect();
        assert_eq!(
            names,
            vec![
                vec![("beta", "first"), ("beta", "maximum"), ("beta", "unknown")],
                vec![("alpha", "first"), ("alpha", "second"), ("alpha", "late")],
                vec![("gamma", "first")],
                vec![("unknown-one", "first"), ("unknown-one", "second")],
                vec![("unknown-two", "only")],
            ]
        );
        assert!(ranked(&[]).is_empty());
    }
    #[test]
    fn reset_color_boundaries() {
        let now = 100_000;
        assert_eq!(reset_color(Some(now + 6 * 3600 - 1), now), Some("31"));
        assert_eq!(reset_color(Some(now + 6 * 3600), now), Some("33"));
        assert_eq!(reset_color(Some(now + 24 * 3600 - 1), now), Some("33"));
        assert_eq!(reset_color(Some(now + 24 * 3600), now), None);
        assert_eq!(reset_color(None, now), None);
        assert_eq!(reset_color(Some(now - 1), now), Some("31"));
    }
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
