use crate::providers::{self, cache_path, Window};
use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, Write},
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

pub(crate) fn load(now: i64, days: i64, provider: &str) -> io::Result<Vec<Sample>> {
    let path = cache_path("history").with_extension("jsonl");
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Sample>(&line).ok())
        .filter(|s| {
            s.time >= now - 2 * days * 86400
                && s.time <= now
                && (provider == "all" || provider == s.provider)
        })
        .collect())
}

#[derive(Clone, Debug)]
struct Point {
    time: i64,
    used: f64,
    reset: Option<i64>,
}
#[derive(Clone, Debug)]
struct Cycle {
    points: Vec<Point>,
    end: i64,
    peak: f64,
    completed: bool,
}

fn same_cycle(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.abs_diff(b) <= 300,
        (None, None) => true,
        _ => false,
    }
}

fn cycles(points: &[Point], now: i64) -> Vec<Cycle> {
    let mut groups: Vec<Vec<Point>> = Vec::new();
    for point in points {
        if groups
            .last()
            .and_then(|g| g.last())
            .is_none_or(|last| !same_cycle(last.reset, point.reset))
        {
            groups.push(Vec::new());
        }
        if let Some(group) = groups.last_mut() {
            group.push(point.clone());
        }
    }
    let len = groups.len();
    groups
        .into_iter()
        .enumerate()
        .map(|(i, points)| {
            let last = &points[points.len() - 1];
            let end = last.reset.unwrap_or(last.time);
            let peak = points.iter().map(|p| p.used).fold(0.0, f64::max);
            Cycle {
                completed: last.reset.is_some_and(|r| r <= now) || i + 1 < len,
                end,
                peak,
                points,
            }
        })
        .collect()
}

fn class(name: &str) -> u32 {
    let name = name.to_lowercase();
    if ["5h", "rolling", "primary"]
        .iter()
        .any(|s| name.contains(s))
    {
        5
    } else if name.contains("daily") {
        24
    } else if ["7d", "weekly", "secondary"]
        .iter()
        .any(|s| name.contains(s))
    {
        168
    } else if ["monthly", "credits"].iter().any(|s| name.contains(s)) {
        720
    } else {
        168
    }
}

fn utilization(cycles: &[Cycle], start: i64, now: i64) -> Option<(f64, bool)> {
    let completed: Vec<_> = cycles
        .iter()
        .filter(|c| c.completed && c.end >= start && c.end <= now)
        .collect();
    if !completed.is_empty() {
        Some((
            completed.iter().map(|c| c.peak).sum::<f64>() / completed.len() as f64,
            false,
        ))
    } else {
        let current: Vec<_> = cycles
            .iter()
            .filter(|c| !c.completed && c.points.last().is_some_and(|p| p.time >= start))
            .collect();
        (!current.is_empty()).then(|| {
            (
                current.iter().map(|c| c.peak).sum::<f64>() / current.len() as f64,
                true,
            )
        })
    }
}

#[derive(Serialize)]
pub(crate) struct Coverage {
    pub provider: String,
    pub samples: usize,
    pub days: usize,
}
#[derive(Serialize)]
pub(crate) struct Utilization {
    pub provider: String,
    pub window: String,
    pub percent: f64,
    pub partial: bool,
    pub limit_hits: usize,
}
#[derive(Serialize)]
pub(crate) struct Daily {
    pub provider: String,
    pub date: NaiveDate,
    pub activity: f64,
}
#[derive(Serialize)]
pub(crate) struct Trend {
    pub provider: String,
    pub percent: Option<f64>,
}
#[derive(Serialize)]
pub(crate) struct Weekly {
    pub week: NaiveDate,
    pub provider: String,
    pub utilization: Option<f64>,
    pub activity: f64,
}
#[derive(Serialize)]
pub(crate) struct Forecast {
    pub provider: String,
    pub identity: String,
    pub window: String,
    pub used: f64,
    pub reset: Option<i64>,
    pub instant_eta: Option<i64>,
    pub average_eta: Option<i64>,
    pub instant_before_reset: bool,
    pub average_before_reset: bool,
}
#[derive(Serialize)]
pub(crate) struct Analysis {
    pub sample_count: usize,
    pub coverage: Vec<Coverage>,
    pub utilization: Vec<Utilization>,
    pub daily_activity: Vec<Daily>,
    pub weekday_hour: Vec<Vec<f64>>,
    pub weekly: Vec<Weekly>,
    pub forecasts: Vec<Forecast>,
    pub trends: Vec<Trend>,
}

fn local(time: i64) -> chrono::DateTime<Local> {
    Local
        .timestamp_opt(time, 0)
        .single()
        .expect("sample timestamp in range")
}

fn add_activity(
    buckets: &mut Vec<(i64, f64)>,
    prev: i64,
    time: i64,
    delta: f64,
    boundaries: &[i64],
) {
    if delta <= 0.0 {
        return;
    }
    if time <= prev || time - prev > 6 * 3600 {
        buckets.push((time, delta));
        return;
    }
    let mut cursor = prev;
    while cursor < time {
        let dt = local(cursor);
        let mut next = (cursor + i64::from(3600 - dt.minute() * 60 - dt.second())).min(time);
        for boundary in boundaries {
            if *boundary > cursor && *boundary < next {
                next = *boundary;
            }
        }
        buckets.push((
            cursor,
            delta * (next - cursor) as f64 / (time - prev) as f64,
        ));
        cursor = next;
    }
}

pub(crate) fn analyze(samples: &[Sample], now: i64, days: i64, live: &[Window]) -> Analysis {
    let start = now - days * 86400;
    let previous_start = start - days * 86400;
    let mut grouped: BTreeMap<(String, String, String), Vec<Point>> = BTreeMap::new();
    let mut counts: BTreeMap<String, (usize, BTreeSet<NaiveDate>)> = BTreeMap::new();
    let mut previous_dates: BTreeMap<String, BTreeSet<NaiveDate>> = BTreeMap::new();
    for s in samples.iter().filter(|s| {
        s.time >= previous_start
            && s.time <= now
            && chrono::DateTime::from_timestamp(s.time, 0).is_some()
    }) {
        if s.time >= start {
            let count = counts.entry(s.provider.clone()).or_default();
            count.0 += 1;
            count.1.insert(local(s.time).date_naive());
        } else {
            previous_dates
                .entry(s.provider.clone())
                .or_default()
                .insert(local(s.time).date_naive());
        }
        for w in &s.windows {
            if w.used.is_finite() && (0.0..=100.0).contains(&w.used) {
                grouped
                    .entry((s.provider.clone(), s.identity.clone(), w.name.clone()))
                    .or_default()
                    .push(Point {
                        time: s.time,
                        used: w.used,
                        reset: w.reset,
                    });
            }
        }
    }
    let mut series: BTreeMap<(String, String, String), Vec<Cycle>> = BTreeMap::new();
    for (key, mut points) in grouped {
        points.sort_by_key(|p| p.time);
        series.insert(key, cycles(&points, now));
    }
    let mut result = Analysis {
        sample_count: counts.values().map(|v| v.0).sum(),
        coverage: Vec::new(),
        utilization: Vec::new(),
        daily_activity: Vec::new(),
        weekday_hour: vec![vec![0.0; 24]; 7],
        weekly: Vec::new(),
        forecasts: Vec::new(),
        trends: Vec::new(),
    };
    for (provider, (count, dates)) in &counts {
        result.coverage.push(Coverage {
            provider: provider.clone(),
            samples: *count,
            days: dates.len(),
        });
        let names: BTreeSet<_> = series
            .keys()
            .filter(|k| &k.0 == provider)
            .map(|k| k.2.clone())
            .collect();
        let for_name = |name: &str| -> Vec<Cycle> {
            series
                .iter()
                .filter(|(k, _)| &k.0 == provider && k.2 == name)
                .flat_map(|(_, c)| c.iter().cloned())
                .collect()
        };
        let primary = names.iter().max_by(|a, b| {
            class(a).cmp(&class(b)).then_with(|| {
                utilization(&for_name(a), start, now)
                    .map_or(0.0, |v| v.0)
                    .total_cmp(&utilization(&for_name(b), start, now).map_or(0.0, |v| v.0))
            })
        });
        let activity_name = names.iter().min_by_key(|n| class(n));
        let hits = series
            .iter()
            .filter(|(k, _)| &k.0 == provider)
            .flat_map(|(_, c)| c)
            .filter(|c| c.peak >= 95.0 && c.points.last().is_some_and(|p| p.time >= start))
            .count();
        if let Some(name) = primary {
            if let Some((percent, partial)) = utilization(&for_name(name), start, now) {
                result.utilization.push(Utilization {
                    provider: provider.clone(),
                    window: name.clone(),
                    percent,
                    partial,
                    limit_hits: hits,
                });
            }
        }
        let mut buckets = Vec::new();
        if let Some(name) = activity_name {
            for (_, cs) in series
                .iter()
                .filter(|(k, _)| &k.0 == provider && &k.2 == name)
            {
                for (index, cycle) in cs.iter().enumerate() {
                    if index > 0 && cs[index - 1].completed {
                        let first = &cycle.points[0];
                        add_activity(
                            &mut buckets,
                            first.time,
                            first.time,
                            first.used,
                            &[previous_start, start],
                        );
                    }
                    for pair in cycle.points.windows(2) {
                        add_activity(
                            &mut buckets,
                            pair[0].time,
                            pair[1].time,
                            (pair[1].used - pair[0].used).max(0.0),
                            &[previous_start, start],
                        );
                    }
                }
            }
        }
        let mut daily: BTreeMap<NaiveDate, f64> = BTreeMap::new();
        let mut week_activity: BTreeMap<NaiveDate, f64> = BTreeMap::new();
        let mut current_total = 0.0;
        let mut previous_total = 0.0;
        for (time, amount) in buckets {
            if time >= start && time <= now {
                let dt = local(time);
                *daily.entry(dt.date_naive()).or_default() += amount;
                *week_activity
                    .entry(
                        dt.date_naive()
                            - chrono::Duration::days(i64::from(
                                dt.weekday().num_days_from_monday(),
                            )),
                    )
                    .or_default() += amount;
                result.weekday_hour[dt.weekday().num_days_from_monday() as usize]
                    [dt.hour() as usize] += amount;
                current_total += amount;
            } else if time >= previous_start && time < start {
                previous_total += amount;
            }
        }
        result
            .daily_activity
            .extend(daily.into_iter().map(|(date, activity)| Daily {
                provider: provider.clone(),
                date,
                activity,
            }));
        let previous_days = previous_dates.get(provider).map_or(0, BTreeSet::len);
        result.trends.push(Trend {
            provider: provider.clone(),
            percent: if previous_days >= 3 && previous_total > 0.0 {
                let current_daily = current_total / dates.len() as f64;
                let previous_daily = previous_total / previous_days as f64;
                Some((current_daily - previous_daily) / previous_daily * 100.0)
            } else {
                None
            },
        });
        let first_date = local(start).date_naive();
        let mut week = first_date
            - chrono::Duration::days(i64::from(first_date.weekday().num_days_from_monday()));
        let end_date = local(now).date_naive();
        let primary_cycles = primary.map(|name| for_name(name)).unwrap_or_default();
        while week <= end_date {
            let peaks: Vec<_> = primary_cycles
                .iter()
                .filter(|c| {
                    c.completed
                        && c.end >= start
                        && c.end <= now
                        && local(c.end).date_naive() >= week
                        && local(c.end).date_naive() < week + chrono::Duration::days(7)
                })
                .map(|c| c.peak)
                .collect();
            result.weekly.push(Weekly {
                week,
                provider: provider.clone(),
                utilization: (!peaks.is_empty())
                    .then(|| peaks.iter().sum::<f64>() / peaks.len() as f64),
                activity: *week_activity.get(&week).unwrap_or(&0.0),
            });
            week += chrono::Duration::days(7);
        }
        for (key, cs) in series.iter().filter(|(k, _)| &k.0 == provider) {
            if providers::find(provider).is_some_and(|p| !p.verified()) {
                continue;
            }
            if let Some(c) = cs.last().filter(|c| !c.completed) {
                let first = &c.points[0];
                let last = &c.points[c.points.len() - 1];
                let reading = live.iter().find(|w| {
                    w.provider == *provider
                        && w.name == key.2
                        && same_cycle(w.reset, last.reset)
                        && w.identity.as_deref() == Some(key.1.as_str())
                });
                let used = reading.map_or(last.used, |w| w.used);
                let observed_at = if reading.is_some() { now } else { last.time };
                if used <= 0.0 || observed_at < start {
                    continue;
                }
                let reset = reading.map_or(last.reset, |w| w.reset);
                let average = if (c.points.len() >= 2 || (reading.is_some() && now > first.time))
                    && observed_at - first.time > 600
                {
                    Some((used - first.used).max(0.0) * 3600.0 / (observed_at - first.time) as f64)
                } else {
                    None
                };
                let instant = reading.and_then(|w| w.rate_per_hour);
                let eta = |rate: Option<f64>| {
                    rate.filter(|r| *r > 0.0)
                        .map(|r| now.saturating_add(((100.0 - used) / r * 3600.0) as i64))
                };
                let instant_eta = eta(instant);
                let average_eta = eta(average);
                result.forecasts.push(Forecast {
                    provider: provider.clone(),
                    identity: key.1.clone(),
                    window: key.2.clone(),
                    used,
                    reset,
                    instant_eta,
                    average_eta,
                    instant_before_reset: instant_eta.zip(reset).is_some_and(|(e, r)| e < r),
                    average_before_reset: average_eta.zip(reset).is_some_and(|(e, r)| e < r),
                });
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(time: i64, used: f64, reset: Option<i64>) -> Point {
        Point { time, used, reset }
    }
    #[test]
    fn splits_cycles_and_calculates_utilization() {
        let cs = cycles(
            &[
                p(0, 20., Some(1000)),
                p(100, 60., Some(1300)),
                p(200, 10., Some(2000)),
                p(300, 80., Some(2000)),
            ],
            1500,
        );
        assert_eq!(cs.len(), 2);
        assert_eq!(utilization(&cs, 0, 1500), Some((60., false)));
        assert_eq!(utilization(&cs, 1400, 1500), None);
        assert_eq!(cycles(&[p(0, 1., None), p(1, 2., None)], 2).len(), 1);
        let cs = cycles(&[p(10, 20., Some(2000)), p(20, 50., Some(2000))], 100);
        assert_eq!(utilization(&cs, 0, 100), Some((50., true)));
    }
    #[test]
    fn activity_spreads_and_ignores_nonpositive() {
        let mut b = Vec::new();
        add_activity(&mut b, 0, 7200, 20., &[]);
        add_activity(&mut b, 7200, 7300, -10., &[]);
        assert!((b.iter().map(|v| v.1).sum::<f64>() - 20.).abs() < 1e-8);
        assert!(b.len() >= 2);
    }
    #[test]
    fn trend_normalizes_by_covered_days() {
        let end_date = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        let at = |date: NaiveDate, hour| {
            Local
                .from_local_datetime(&date.and_hms_opt(hour, 0, 0).unwrap())
                .single()
                .unwrap()
                .timestamp()
        };
        let now = at(end_date, 23);
        let mut samples = Vec::new();
        for offset in (0..10).chain(15..20) {
            let date = end_date - chrono::Duration::days(offset);
            for (hour, used) in [(10, 0.0), (11, 10.0)] {
                samples.push(Sample {
                    time: at(date, hour),
                    provider: "claude".into(),
                    identity: "x".into(),
                    windows: vec![SampleWindow {
                        name: "5h".into(),
                        used,
                        reset: Some(at(date, 12)),
                    }],
                });
            }
        }
        let analysis = analyze(&samples, now, 10, &[]);
        assert_eq!(analysis.coverage[0].days, 10);
        assert!(analysis.trends[0].percent.unwrap().abs() < 1e-8);
        samples.retain(|s| {
            s.time >= now - 10 * 86400 || s.time >= at(end_date - chrono::Duration::days(16), 0)
        });
        assert!(analyze(&samples, now, 10, &[]).trends[0].percent.is_none());
    }
    #[test]
    fn primary_prefers_longest_then_highest() {
        assert_eq!(class("weekly credits"), 168);
        assert_eq!(class("5h credits"), 5);
        assert_eq!(class("monthly credits"), 720);
        let make = |name: &str, used| SampleWindow {
            name: name.into(),
            used,
            reset: Some(100000),
        };
        let samples = vec![Sample {
            time: 90000,
            provider: "claude".into(),
            identity: "x".into(),
            windows: vec![make("5h", 95.), make("7d", 20.), make("7d sonnet", 50.)],
        }];
        assert_eq!(
            analyze(&samples, 91000, 1, &[]).utilization[0].window,
            "7d sonnet"
        );
    }
    #[test]
    fn new_cycle_activity_and_completed_mean() {
        let sample = |time, used, reset| Sample {
            time,
            provider: "claude".into(),
            identity: "x".into(),
            windows: vec![SampleWindow {
                name: "5h".into(),
                used,
                reset: Some(reset),
            }],
        };
        let samples = vec![
            sample(1000, 10., 3000),
            sample(2000, 30., 3000),
            sample(3100, 5., 5000),
            sample(3200, 2., 5000),
            sample(4000, 60., 5000),
            sample(5100, 10., 9000),
        ];
        let analysis = analyze(&samples, 6000, 1, &[]);
        assert!((analysis.utilization[0].percent - 45.).abs() < 1e-8);
        let activity: f64 = analysis.daily_activity.iter().map(|d| d.activity).sum();
        assert!((activity - 93.).abs() < 1e-8);
    }
    #[test]
    fn forecast_live_rate_does_not_cross_accounts() {
        let samples: Vec<_> = ["old", "current"]
            .iter()
            .map(|identity| Sample {
                time: 6000,
                provider: "claude".into(),
                identity: (*identity).into(),
                windows: vec![SampleWindow {
                    name: "5h".into(),
                    used: 20.0,
                    reset: Some(20000),
                }],
            })
            .collect();
        let live = vec![Window {
            provider: "claude".into(),
            name: "5h".into(),
            used: 40.0,
            reset: Some(20000),
            rate_per_hour: Some(10.0),
            runway_hours: Some(8.0),
            identity: Some("current".into()),
        }];
        let analysis = analyze(&samples, 7200, 1, &live);
        assert!(analysis
            .forecasts
            .iter()
            .find(|f| f.identity == "current")
            .unwrap()
            .instant_eta
            .is_some());
        assert!(analysis
            .forecasts
            .iter()
            .find(|f| f.identity == "old")
            .unwrap()
            .instant_eta
            .is_none());
        let current = analysis
            .forecasts
            .iter()
            .find(|f| f.identity == "current")
            .unwrap();
        assert_eq!(current.used, 40.0);
        assert_eq!(current.instant_eta, Some(7200 + 6 * 3600));
        assert!(current.average_eta.is_some());
    }
}
