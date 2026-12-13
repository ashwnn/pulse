use crate::{config::Config, history::Analysis, providers, render};
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone, Weekday};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
struct ValueRow {
    provider: String,
    plan: Option<String>,
    monthly: Option<f64>,
    window: Option<String>,
    utilization: Option<f64>,
    partial: bool,
    limit_hits: usize,
    period_cost: Option<f64>,
    unused_period: Option<f64>,
    unused_monthly: Option<f64>,
    verdict: String,
}
#[derive(Serialize)]
struct Summary {
    monthly_spend: f64,
    weighted_utilization: Option<f64>,
    unused_monthly: f64,
    what_to_cancel: Vec<String>,
}
#[derive(Serialize)]
struct Report {
    period_days: i64,
    currency: String,
    value: Vec<ValueRow>,
    summary: Summary,
    #[serde(flatten)]
    analysis: Analysis,
    errors: Vec<serde_json::Value>,
}

fn verdict(price: Option<f64>, days: usize, utilization: Option<f64>, hits: usize) -> String {
    if price.is_none() {
        "set a price with `pulse config`".into()
    } else if days < 2 || utilization.is_none() {
        "collecting data".into()
    } else if utilization.unwrap_or_default() >= 80.0 || hits >= 2 {
        if hits >= 2 {
            "at capacity — full value; upgrade if limits block you".into()
        } else {
            "at capacity — full value".into()
        }
    } else if utilization.unwrap_or_default() >= 40.0 {
        "good value".into()
    } else if utilization.unwrap_or_default() >= 15.0 {
        "underused — consider a cheaper plan".into()
    } else {
        "cancel candidate".into()
    }
}

fn build(
    analysis: Analysis,
    config: &Config,
    days: i64,
    providers: &[&str],
    errors: Vec<serde_json::Value>,
) -> Report {
    let names: BTreeSet<_> = analysis
        .coverage
        .iter()
        .map(|c| c.provider.clone())
        .chain(
            config
                .subscriptions
                .keys()
                .filter(|p| providers.contains(&p.as_str()))
                .cloned(),
        )
        .collect();
    let mut rows = Vec::new();
    for name in names {
        let subscription = config.subscriptions.get(&name);
        let monthly = subscription.and_then(|s| s.monthly);
        let usage = analysis.utilization.iter().find(|u| u.provider == name);
        let covered = analysis
            .coverage
            .iter()
            .find(|c| c.provider == name)
            .map_or(0, |c| c.days);
        let u = usage.map(|u| u.percent);
        let hits = usage.map_or(0, |u| u.limit_hits);
        let period_cost = monthly.map(|m| m * days as f64 / 30.44);
        let valued = u.filter(|_| covered >= 2);
        rows.push(ValueRow {
            provider: name,
            plan: subscription.and_then(|s| s.plan.clone()),
            monthly,
            window: usage.map(|u| u.window.clone()),
            utilization: u,
            partial: usage.is_some_and(|u| u.partial),
            limit_hits: hits,
            period_cost,
            unused_period: period_cost.zip(valued).map(|(c, u)| c * (1.0 - u / 100.0)),
            unused_monthly: monthly.zip(valued).map(|(c, u)| c * (1.0 - u / 100.0)),
            verdict: verdict(monthly, covered, u, hits),
        });
    }
    let monthly_spend = rows.iter().filter_map(|r| r.monthly).sum();
    let priced_with_data: Vec<_> = rows
        .iter()
        .filter(|r| r.unused_monthly.is_some())
        .filter_map(|r| r.monthly.zip(r.utilization))
        .collect();
    let denominator: f64 = priced_with_data.iter().map(|p| p.0).sum();
    let weighted_utilization = (denominator > 0.0)
        .then(|| priced_with_data.iter().map(|(m, u)| m * u).sum::<f64>() / denominator);
    let unused_monthly = rows.iter().filter_map(|r| r.unused_monthly).sum();
    let mut candidates: Vec<_> = rows
        .iter()
        .filter(|r| r.verdict == "cancel candidate" || r.verdict.starts_with("underused"))
        .collect();
    candidates.sort_by(|a, b| {
        b.unused_monthly
            .unwrap_or(0.0)
            .total_cmp(&a.unused_monthly.unwrap_or(0.0))
    });
    let mut what_to_cancel: Vec<_> = candidates
        .iter()
        .map(|r| {
            if r.verdict == "cancel candidate" {
                format!(
                    "{}: save {}/mo",
                    r.provider,
                    render::money(r.monthly.unwrap_or(0.0), &config.currency)
                )
            } else {
                format!(
                    "{}: consider a cheaper plan ({} unused/mo)",
                    r.provider,
                    render::money(r.unused_monthly.unwrap_or(0.0), &config.currency)
                )
            }
        })
        .collect();
    if candidates.len() >= 2 {
        if let Some(best) = rows
            .iter()
            .filter(|r| r.utilization.is_some())
            .max_by(|a, b| {
                a.utilization
                    .unwrap_or(0.0)
                    .total_cmp(&b.utilization.unwrap_or(0.0))
            })
        {
            what_to_cancel.push(format!("Consider consolidating onto {}.", best.provider));
        }
    }
    Report {
        period_days: days,
        currency: config.currency.clone(),
        value: rows,
        summary: Summary {
            monthly_spend,
            weighted_utilization,
            unused_monthly,
            what_to_cancel,
        },
        analysis,
        errors,
    }
}

fn header(text: &str) {
    println!("\n{}", render::paint(text, "1"));
}
fn eta(value: Option<i64>, reset: Option<i64>, before: bool, now: i64) -> String {
    match value {
        Some(_) if reset.is_some() && !before => "resets first".into(),
        Some(t) => format!(
            "limit in {}{}",
            render::duration(t - now),
            if before { " before reset" } else { "" }
        ),
        None => "collecting".into(),
    }
}

fn axis(start: NaiveDate, end: NaiveDate, bucket_days: usize) -> String {
    let mut labels = String::new();
    let mut day = start;
    while day <= end {
        if day.weekday() == Weekday::Mon {
            let column = (day - start).num_days() as usize / bucket_days;
            if labels.is_empty() || column > labels.chars().count() {
                labels = render::pad(&labels, column);
                labels.push_str(&day.format("%b %d").to_string());
            }
        }
        day += Duration::days(1);
    }
    labels
}

pub(crate) fn show(
    analysis: Analysis,
    now: i64,
    days: i64,
    config: &Config,
    providers: &[&str],
    errors: Vec<serde_json::Value>,
    json: bool,
) {
    let report = build(analysis, config, days, providers, errors);
    if json {
        println!(
            "{}",
            serde_json::to_string(&report).expect("report is serializable")
        );
        return;
    }
    let end = Local.timestamp_opt(now, 0).single().expect("current time");
    let start = Local
        .timestamp_opt(now - days * 86400, 0)
        .single()
        .expect("period start");
    println!(
        "{}",
        render::paint(
            &format!(
                "Pulse report · last {days} days ({} – {}) · {} samples",
                start.format("%b %d"),
                end.format("%b %d"),
                report.analysis.sample_count
            ),
            "1"
        )
    );
    header("Value");
    let value_headers = [
        "Provider",
        "Plan",
        "Price/mo",
        "Window",
        "Used",
        "Limit hits",
        "Unused (period)",
    ];
    let cells: Vec<Vec<String>> = report
        .value
        .iter()
        .map(|row| {
            let price = row
                .monthly
                .map(|n| render::money(n, &report.currency))
                .unwrap_or_else(|| "no price".into());
            let usage = row
                .utilization
                .map(|n| format!("{:.0}%{}", n, if row.partial { " partial" } else { "" }))
                .unwrap_or_else(|| "—".into());
            let unused = row
                .unused_period
                .map(|n| render::money(n, &report.currency))
                .unwrap_or_else(|| "—".into());
            vec![
                if providers::find(&row.provider).is_some_and(|p| !p.verified()) {
                    format!("{}*", row.provider)
                } else {
                    row.provider.clone()
                },
                row.plan.clone().unwrap_or_default(),
                price,
                row.window.clone().unwrap_or_else(|| "—".into()),
                usage,
                row.limit_hits.to_string(),
                unused,
            ]
        })
        .collect();
    let widths: Vec<usize> = value_headers
        .iter()
        .enumerate()
        .map(|(i, title)| {
            cells
                .iter()
                .map(|row| row[i].chars().count())
                .max()
                .unwrap_or(0)
                .max(title.chars().count())
                + 2
        })
        .collect();
    let heading = value_headers
        .iter()
        .zip(&widths)
        .map(|(text, width)| render::pad(text, *width))
        .collect::<String>()
        + "Verdict";
    println!("{}", render::paint(&heading, "2"));
    for (row, fields) in report.value.iter().zip(&cells) {
        let color = if row.verdict.starts_with("at capacity") || row.verdict == "good value" {
            "32"
        } else if row.verdict.starts_with("underused") {
            "33"
        } else if row.verdict == "cancel candidate" {
            "31"
        } else {
            "2"
        };
        let prefix: String = fields
            .iter()
            .zip(&widths)
            .map(|(text, width)| render::pad(text, *width))
            .collect();
        println!("{prefix}{}", render::paint(&row.verdict, color));
    }
    println!(
        "Monthly spend: {} · weighted utilization: {} · unused: {}/mo",
        render::money(report.summary.monthly_spend, &report.currency),
        report
            .summary
            .weighted_utilization
            .map(|n| format!("{n:.0}%"))
            .unwrap_or_else(|| "—".into()),
        render::money(report.summary.unused_monthly, &report.currency)
    );
    println!("What to cancel:");
    if report.summary.what_to_cancel.is_empty() {
        println!("  No recommendations yet.");
    }
    for item in &report.summary.what_to_cancel {
        println!("  {item}");
    }
    header("Usage heatmap");
    let end_date = end.date_naive();
    let start_date = start.date_naive();
    let date_count = (end_date - start_date).num_days() as usize + 1;
    let available = render::width().saturating_sub(32).max(1);
    let bucket_days = date_count.div_ceil(available);
    for coverage in &report.analysis.coverage {
        let mut amounts = vec![0.0; date_count.div_ceil(bucket_days)];
        for d in report.analysis.daily_activity.iter().filter(|d| {
            d.provider == coverage.provider && d.date >= start_date && d.date <= end_date
        }) {
            amounts[(d.date - start_date).num_days() as usize / bucket_days] += d.activity;
        }
        let max = amounts.iter().copied().fold(0.0, f64::max);
        let cells: String = amounts.iter().map(|v| render::heat(*v, max)).collect();
        let trend = report
            .analysis
            .trends
            .iter()
            .find(|t| t.provider == coverage.provider)
            .and_then(|t| t.percent)
            .map(|p| {
                format!(
                    "{} {:.0}% vs prev",
                    if p > 0.5 {
                        "↑"
                    } else if p < -0.5 {
                        "↓"
                    } else {
                        "→"
                    },
                    p.abs()
                )
            })
            .unwrap_or_else(|| "new".into());
        println!("{} {cells}  {trend}", render::pad(&coverage.provider, 12));
    }
    println!(
        "{}{}{}",
        render::pad("", 13),
        axis(start_date, end_date, bucket_days),
        if bucket_days > 1 {
            format!(" ({bucket_days}d/cell)")
        } else {
            String::new()
        }
    );
    header("When you code");
    println!("     00    03    06    09    12    15    18    21");
    let max = report
        .analysis
        .weekday_hour
        .iter()
        .flatten()
        .copied()
        .fold(0.0, f64::max);
    for (day, row) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .iter()
        .zip(&report.analysis.weekday_hour)
    {
        let cells: String = row
            .iter()
            .map(|v| format!("{} ", render::heat(*v, max)))
            .collect();
        println!("{day}  {cells}");
    }
    header("Weekly utilization");
    println!(
        "{}",
        render::paint("peak quota used in each week's primary window", "2")
    );
    let weeks: BTreeSet<_> = report.analysis.weekly.iter().map(|w| w.week).collect();
    let providers: Vec<_> = report
        .analysis
        .coverage
        .iter()
        .map(|c| &c.provider)
        .collect();
    let week_width = providers
        .iter()
        .map(|p| p.chars().count())
        .max()
        .unwrap_or(0)
        .max(10)
        + 2;
    println!(
        "{}{}",
        render::pad("Week", 9),
        providers
            .iter()
            .map(|p| render::pad(p, week_width))
            .collect::<String>()
    );
    for week in weeks {
        print!("{}", render::pad(&week.format("%b %d").to_string(), 9));
        for provider in &providers {
            let utilization = report
                .analysis
                .weekly
                .iter()
                .find(|w| w.week == week && &w.provider == *provider)
                .and_then(|w| w.utilization);
            if let Some(u) = utilization {
                let cell = render::pad(
                    &format!("{} {:3.0}%", render::bar_text(u, 5), u),
                    week_width,
                );
                print!("{}", render::paint(&cell, render::quota_color(u)));
            } else {
                print!("{}", render::pad("—", week_width));
            }
        }
        println!();
    }
    header("Exhaustion forecast");
    if report.analysis.forecasts.is_empty() {
        println!("  No in-progress cycles to forecast.");
    }
    let forecasts: Vec<_> = report
        .analysis
        .forecasts
        .iter()
        .map(|f| {
            let reset = f
                .reset
                .map(|r| format!("resets in {}", render::duration(r - now)))
                .unwrap_or_else(|| "reset unknown".into());
            (
                f,
                reset,
                eta(f.instant_eta, f.reset, f.instant_before_reset, now),
                eta(f.average_eta, f.reset, f.average_before_reset, now),
            )
        })
        .collect();
    let provider_width = forecasts
        .iter()
        .map(|(f, _, _, _)| f.provider.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let window_width = forecasts
        .iter()
        .map(|(f, _, _, _)| f.window.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let reset_width = forecasts
        .iter()
        .map(|(_, reset, _, _)| reset.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let now_width = forecasts
        .iter()
        .map(|(_, _, instant, _)| instant.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    for (f, reset, instant, average) in forecasts {
        let instant = render::pad(&instant, now_width)
            .replace(" before reset", &render::paint(" before reset", "31"));
        let average = average.replace(" before reset", &render::paint(" before reset", "31"));
        println!(
            "{}{}{}{}now: {instant}cycle pace: {average}",
            render::pad(&f.provider, provider_width),
            render::pad(&f.window, window_width),
            render::pad(&format!("{:.0}%", f.used), 6),
            render::pad(&reset, reset_width),
        );
    }
    header("Notes");
    for c in &report.analysis.coverage {
        println!(
            "{}",
            render::paint(
                &format!(
                    "{}: {} samples, {} days covered",
                    c.provider, c.samples, c.days
                ),
                "2"
            )
        );
    }
    for p in providers::ALL.iter().filter(|p| {
        !p.verified()
            && report
                .analysis
                .coverage
                .iter()
                .any(|c| c.provider == p.id())
    }) {
        println!(
            "{}",
            render::paint(&format!("* {}: account unverified", p.name()), "2")
        );
    }
    println!("{}", render::paint("Peaks are lower bounds between samples; schedule `pulse record` (cron / Task Scheduler) for better coverage.", "2"));
    for error in &report.errors {
        println!(
            "{}",
            render::paint(
                &format!(
                    "{}: {}",
                    error["provider"].as_str().unwrap_or("?"),
                    error["error"].as_str().unwrap_or("unknown")
                ),
                "2"
            )
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verdict_thresholds() {
        assert!(verdict(None, 4, Some(90.), 3).starts_with("set a price"));
        assert_eq!(verdict(Some(10.), 1, Some(90.), 0), "collecting data");
        assert_eq!(verdict(Some(10.), 2, None, 0), "collecting data");
        assert!(verdict(Some(10.), 2, Some(10.), 2).contains("upgrade"));
        assert_eq!(
            verdict(Some(10.), 2, Some(80.), 0),
            "at capacity — full value"
        );
        assert_eq!(verdict(Some(10.), 2, Some(40.), 0), "good value");
        assert!(verdict(Some(10.), 2, Some(15.), 0).starts_with("underused"));
        assert_eq!(verdict(Some(10.), 2, Some(14.9), 0), "cancel candidate");
    }
    #[test]
    fn configured_selection_limits_priced_report_rows() {
        let config: Config = toml::from_str(
            "[subscriptions.claude]\nmonthly=28.0\n[subscriptions.grok]\nmonthly=40.0",
        )
        .unwrap();
        let analysis = Analysis {
            sample_count: 0,
            coverage: Vec::new(),
            utilization: Vec::new(),
            daily_activity: Vec::new(),
            weekday_hour: vec![vec![0.0; 24]; 7],
            weekly: Vec::new(),
            forecasts: Vec::new(),
            trends: Vec::new(),
        };
        let report = build(analysis, &config, 30, &["claude"], Vec::new());
        assert_eq!(report.value.len(), 1);
        assert_eq!(report.value[0].provider, "claude");
        assert_eq!(report.summary.monthly_spend, 28.0);
    }
    #[test]
    fn forecast_wording_and_monday_ticks() {
        assert_eq!(eta(Some(7200), Some(3600), false, 0), "resets first");
        assert_eq!(
            eta(Some(7200), Some(8000), true, 0),
            "limit in 2h 0m before reset"
        );
        assert_eq!(eta(Some(7200), None, false, 0), "limit in 2h 0m");
        assert_eq!(eta(None, Some(8000), false, 0), "collecting");
        let start = NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
        let end = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let ticks = axis(start, end, 1);
        assert_eq!(ticks.find("Nov 16"), Some(4));
        assert_eq!(ticks.find("Nov 23"), Some(11));
        let bucketed = axis(start, end, 2);
        assert_eq!(bucketed.find("Nov 16"), Some(2));
        assert!(!bucketed.contains("Nov 23"));
    }
}
