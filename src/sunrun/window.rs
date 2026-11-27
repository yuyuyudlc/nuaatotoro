use chrono::{DateTime, Duration, Timelike, Utc};
use chrono_tz::Asia::Shanghai;
use thiserror::Error;

use super::models::{RunRoute, RunTask};

#[derive(Debug, Error)]
#[error("{0}")]
pub struct WindowError(pub String);

fn parse_minutes(value: &str) -> Option<u32> {
    let mut parts = value.trim().split(':');
    let hours: u32 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hours > 23 || minutes > 59 {
        return None;
    }
    Some(hours * 60 + minutes)
}

fn parse_date(value: &str) -> Option<String> {
    let text: String = value.trim().chars().take(10).collect();
    if text.len() == 10
        && text.as_bytes()[4] == b'-'
        && text.as_bytes()[7] == b'-'
        && text[..4].chars().all(|c| c.is_ascii_digit())
        && text[5..7].chars().all(|c| c.is_ascii_digit())
        && text[8..10].chars().all(|c| c.is_ascii_digit())
    {
        Some(text)
    } else {
        None
    }
}

fn format_minutes(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn assert_moment_in_window(
    task: &RunTask,
    moment: DateTime<Utc>,
    label: &str,
) -> Result<(), WindowError> {
    let shanghai = moment.with_timezone(&Shanghai);
    let date = shanghai.format("%Y-%m-%d").to_string();
    let minutes = shanghai.hour() * 60 + shanghai.minute();

    let start_date = parse_date(&task.start_date);
    let end_date = parse_date(&task.end_date);

    if let Some(ref start) = start_date {
        if date < *start {
            let end_display = end_date.as_deref().unwrap_or(start);
            return Err(WindowError(format!(
                "{label}日期 {date} 不在任务有效期 {start} 至 {end_display} 内"
            )));
        }
    }
    if let Some(ref end) = end_date {
        if date > *end {
            let start_display = start_date.as_deref().unwrap_or(end);
            return Err(WindowError(format!(
                "{label}日期 {date} 不在任务有效期 {start_display} 至 {end} 内"
            )));
        }
    }

    let windows: Vec<(u32, u32)> = task
        .run_time_rule_list
        .iter()
        .filter_map(|rule| {
            let start = parse_minutes(&rule.start_time)?;
            let end = parse_minutes(&rule.end_time)?;
            Some((start, end))
        })
        .collect();

    if windows.is_empty() {
        return Ok(());
    }

    let inside = windows.iter().any(|&(start, end)| {
        if start <= end {
            minutes >= start && minutes <= end
        } else {
            minutes >= start || minutes <= end
        }
    });

    if !inside {
        let text = windows
            .iter()
            .map(|&(s, e)| format!("{}-{}", format_minutes(s), format_minutes(e)))
            .collect::<Vec<_>>()
            .join(" / ");
        return Err(WindowError(format!(
            "{label}时间 {} 不在跑步时段 {text} 内",
            format_minutes(minutes)
        )));
    }
    Ok(())
}

pub fn assert_run_window(
    task: &RunTask,
    now: DateTime<Utc>,
    duration_seconds: Option<i64>,
) -> Result<(), WindowError> {
    assert_moment_in_window(task, now, "当前")?;
    if let Some(secs) = duration_seconds.filter(|&s| s > 0) {
        let expected_end = now + Duration::seconds(secs);
        assert_moment_in_window(task, expected_end, "预计完成")?;
    }
    Ok(())
}

pub fn assert_route_selection(task: &RunTask, route: Option<&RunRoute>) -> Result<(), WindowError> {
    let routes: Vec<&RunRoute> = task
        .run_point_list
        .iter()
        .filter(|p| !p.point_id.is_empty())
        .collect();
    if routes.is_empty() {
        return Ok(());
    }
    let selected = route.filter(|r| !r.point_id.is_empty()).ok_or_else(|| {
        WindowError("任务已配置固定路线，请选择路线后再开始".to_string())
    })?;
    if !routes.iter().any(|r| r.point_id == selected.point_id) {
        return Err(WindowError("所选路线不属于当前任务".to_string()));
    }
    Ok(())
}

pub fn assert_runnable_selection(
    task: &RunTask,
    route: Option<&RunRoute>,
    now: DateTime<Utc>,
    duration_seconds: Option<i64>,
) -> Result<(), WindowError> {
    assert_route_selection(task, route)?;
    assert_run_window(task, now, duration_seconds)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sunrun::models::RunTimeRule;

    fn sample_task() -> RunTask {
        RunTask {
            task_id: "paper-1".into(),
            name: "测试".into(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-20".into(),
            mileage: "3.20".into(),
            min_time: "10".into(),
            max_time: "25".into(),
            fit_degree: "0.9".into(),
            offset_range: "50".into(),
            run_time_rule_list: vec![
                RunTimeRule { start_time: "06:00".into(), end_time: "08:00".into() },
                RunTimeRule { start_time: "17:30".into(), end_time: "19:00".into() },
            ],
            run_point_list: vec![RunRoute {
                task_id: "paper-1".into(),
                point_id: "line-1".into(),
                point_name: "测试路线".into(),
                longitude: String::new(),
                latitude: String::new(),
                point_list: vec![],
            }],
        }
    }

    #[test]
    fn validates_start_and_expected_completion() {
        let task = sample_task();
        let ok_time: DateTime<Utc> = "2026-09-14T07:35:00+08:00".parse().unwrap();
        assert!(assert_run_window(&task, ok_time, Some(1200)).is_ok());

        let cross_slot: DateTime<Utc> = "2026-09-14T07:50:00+08:00".parse().unwrap();
        let err = assert_run_window(&task, cross_slot, Some(1200)).unwrap_err();
        assert!(err.0.contains("预计完成时间 08:10"));
    }
}
