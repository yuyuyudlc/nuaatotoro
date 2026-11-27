use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Asia::Shanghai;
use rand::Rng;
use serde::Serialize;

use super::device::resolve_device_profile;
use super::metrics::{parse_used_time, stride_for_speed, summarize_metrics, STRIDE_MAX, STRIDE_MIN};
use super::models::{Coordinate, DeviceProfile, RunPlan, RunRoute, RunTask, TrackSummary};

const EARTH_RADIUS_METERS: f64 = 6_371_000.0;
const METERS_PER_LAT_DEG: f64 = 111_320.0;
const OVERSHOOT_MIN: f64 = 1.002;
const OVERSHOOT_MAX: f64 = 1.012;
const SAMPLE_INTERVAL_MIN: f64 = 0.9;
const SAMPLE_INTERVAL_MAX: f64 = 1.15;
const SAMPLE_GAP_MIN: f64 = 2.0;
const SAMPLE_GAP_MAX: f64 = 4.5;
const SAMPLE_GAP_CHANCE: f64 = 0.015;
const GPS_SIGMA_METERS: f64 = 1.6;
const STOP_SECONDS_MIN: f64 = 3.0;
const STOP_SECONDS_MAX: f64 = 15.0;
const DRIFT_METERS_MIN: f64 = 6.0;
const DRIFT_METERS_MAX: f64 = 14.0;

pub const ROUTE_ONE_FALLBACK_POINTS: &[(f64, f64)] = &[
    (118.789377, 31.939196),
    (118.789678, 31.939250),
    (118.790021, 31.939232),
    (118.790257, 31.939123),
    (118.790922, 31.938559),
    (118.791201, 31.937703),
    (118.791716, 31.935809),
    (118.792038, 31.934680),
    (118.789785, 31.934225),
    (118.788970, 31.935791),
    (118.788262, 31.937065),
    (118.788176, 31.938140),
    (118.788648, 31.938832),
    (118.789442, 31.939214),
];

#[derive(Debug, Clone, Copy)]
pub struct LatLon {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackPoint {
    pub latitude: f64,
    pub longitude: f64,
    pub time: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone)]
pub struct RunFixture {
    pub begin: serde_json::Value,
    pub exercise: serde_json::Value,
    pub detail: serde_json::Value,
    pub summary: TrackSummary,
}

#[derive(Debug, Clone)]
pub struct PlanOverrides {
    pub target_meters: f64,
    pub duration_seconds: i64,
}

pub fn parse_plan_overrides(km_text: &str, used_time_text: &str) -> Result<PlanOverrides, String> {
    let km: f64 = km_text
        .trim()
        .parse()
        .map_err(|_| "里程需要在 0.2 到 50 公里之间".to_string())?;
    if !km.is_finite() || km < 0.2 || km > 50.0 {
        return Err("里程需要在 0.2 到 50 公里之间".to_string());
    }
    let hundredths = (km * 100.0).round();
    if (km * 100.0 - hundredths).abs() > 1e-6 {
        return Err("里程最多支持两位小数".to_string());
    }
    let duration_seconds = parse_used_time(used_time_text)
        .ok_or_else(|| "用时格式应为 HH:MM:SS 或 MM:SS".to_string())?;
    if !(60..=6 * 3600).contains(&duration_seconds) {
        return Err("用时需要在 1 分钟到 6 小时之间".to_string());
    }
    Ok(PlanOverrides {
        target_meters: hundredths * 10.0,
        duration_seconds,
    })
}

pub fn haversine_distance(a: LatLon, b: LatLon) -> f64 {
    let lat1 = a.latitude.to_radians();
    let lat2 = b.latitude.to_radians();
    let d_lat = lat2 - lat1;
    let d_lon = (b.longitude - a.longitude).to_radians();
    let val = (d_lat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (d_lon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_METERS * val.sqrt().atan2((1.0 - val).sqrt())
}

pub fn distance_of_track(points: &[LatLon]) -> f64 {
    points
        .windows(2)
        .map(|w| haversine_distance(w[0], w[1]))
        .sum()
}

pub fn calculate_route_similarity(
    track_points: &[LatLon],
    route_points: &[LatLon],
    sample_meters: f64,
    threshold_meters: f64,
) -> f64 {
    if track_points.len() < 2 || route_points.len() < 2 {
        return 0.0;
    }

    let point_to_segment_dist = |p: LatLon, a: LatLon, b: LatLon| -> f64 {
        let d_lat = b.latitude - a.latitude;
        let d_lon = b.longitude - a.longitude;
        let len_sq = d_lat * d_lat + d_lon * d_lon;
        let u = if len_sq != 0.0 {
            ((p.latitude - a.latitude) * d_lat + (p.longitude - a.longitude) * d_lon) / len_sq
        } else {
            -1.0
        };
        let near = if u > 1.0 {
            b
        } else if u > 0.0 {
            LatLon {
                latitude: a.latitude + u * d_lat,
                longitude: a.longitude + u * d_lon,
            }
        } else {
            a
        };
        haversine_distance(p, near)
    };

    let mut matched = 0usize;
    let mut total = 0usize;
    for seg in track_points.windows(2) {
        let seg_dist = haversine_distance(seg[0], seg[1]);
        let steps = ((seg_dist / sample_meters).ceil() as usize).max(1);
        for g in 0..steps {
            let ratio = g as f64 / steps as f64;
            let s = LatLon {
                latitude: seg[0].latitude + (seg[1].latitude - seg[0].latitude) * ratio,
                longitude: seg[0].longitude + (seg[1].longitude - seg[0].longitude) * ratio,
            };
            let mut min_dist = f64::INFINITY;
            for r_seg in route_points.windows(2) {
                let d = point_to_segment_dist(s, r_seg[0], r_seg[1]);
                if d < min_dist {
                    min_dist = d;
                }
                if min_dist <= threshold_meters {
                    break;
                }
            }
            if min_dist <= threshold_meters {
                matched += 1;
            }
            total += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        ((matched as f64 / total as f64) * 100.0).round() / 100.0
    }
}

fn normalized_route(route: &RunRoute) -> Result<Vec<LatLon>, String> {
    let mut points = Vec::new();
    if route.point_list.len() > 1 {
        for p in &route.point_list {
            let lon: f64 = p.longitude.parse().unwrap_or(f64::NAN);
            let lat: f64 = p.latitude.parse().unwrap_or(f64::NAN);
            if !lon.is_finite() || !lat.is_finite() {
                return Err("所选路线缺少可用的经纬度轨迹".into());
            }
            points.push(LatLon {
                latitude: lat,
                longitude: lon,
            });
        }
    } else {
        return Err("所选路线缺少可用的经纬度轨迹".into());
    }
    if points.len() < 2 {
        return Err("所选路线缺少可用的经纬度轨迹".into());
    }
    let closing = haversine_distance(*points.last().unwrap(), points[0]);
    if closing <= 150.0 {
        points.push(points[0]);
    } else {
        let rev: Vec<LatLon> = points[1..points.len() - 1].iter().copied().rev().collect();
        points.extend(rev);
        points.push(points[0]);
    }
    Ok(points)
}

fn random_between(rng: &mut impl Rng, min: f64, max: f64) -> f64 {
    min + (max - min) * rng.gen::<f64>()
}

fn normal_random(rng: &mut impl Rng) -> f64 {
    loop {
        let x = rng.gen::<f64>() * 2.0 - 1.0;
        let y = rng.gen::<f64>() * 2.0 - 1.0;
        let r = x * x + y * y;
        if r > 0.0 && r < 1.0 {
            let val = x * (-2.0 * r.ln() / r).sqrt();
            if val.is_finite() && val.abs() <= 3.0 {
                return val;
            }
        }
    }
}

struct LapMetrics {
    lengths: Vec<f64>,
    cumulative: Vec<f64>,
    total: f64,
}

fn build_lap_metrics(lap: &[LatLon]) -> LapMetrics {
    let lengths: Vec<f64> = lap.windows(2).map(|w| haversine_distance(w[0], w[1])).collect();
    let mut cumulative = Vec::with_capacity(lengths.len() + 1);
    cumulative.push(0.0);
    let mut acc = 0.0;
    for &len in &lengths {
        acc += len;
        cumulative.push(acc);
    }
    LapMetrics {
        lengths,
        cumulative,
        total: acc,
    }
}

fn point_at_distance(lap: &[LatLon], metrics: &LapMetrics, distance: f64) -> LatLon {
    let wrapped = ((distance % metrics.total) + metrics.total) % metrics.total;
    let mut idx = 0usize;
    while idx + 1 < metrics.lengths.len() && wrapped > metrics.cumulative[idx + 1] {
        idx += 1;
    }
    let len = metrics.lengths.get(idx).copied().unwrap_or(0.0);
    let ratio = if len > 0.0 {
        ((wrapped - metrics.cumulative[idx]) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = lap[idx];
    let b = lap[idx + 1];
    LatLon {
        longitude: a.longitude + (b.longitude - a.longitude) * ratio,
        latitude: a.latitude + (b.latitude - a.latitude) * ratio,
    }
}

fn build_intervals(duration_seconds: i64, rng: &mut impl Rng) -> Vec<f64> {
    let mut intervals = Vec::new();
    let mut remaining = duration_seconds as f64;
    while remaining > 1.0 {
        let mut secs = random_between(rng, SAMPLE_INTERVAL_MIN, SAMPLE_INTERVAL_MAX);
        if rng.gen::<f64>() < SAMPLE_GAP_CHANCE {
            secs = random_between(rng, SAMPLE_GAP_MIN, SAMPLE_GAP_MAX);
        }
        secs = secs.min(remaining);
        if remaining - secs < 1.0 {
            secs = remaining;
        }
        intervals.push(secs);
        remaining -= secs;
    }
    if remaining > 0.05 {
        intervals.push(remaining);
    }
    intervals
}

fn build_fractions(intervals: &[f64], rng: &mut impl Rng) -> Vec<f64> {
    let mut stopped = HashSet::new();
    let stop_count = 1 + rng.gen_range(0..3);
    let max_start = intervals.len().saturating_sub(3).max(1);
    for _ in 0..stop_count {
        let start = rng.gen_range(0..max_start);
        let mut secs = random_between(rng, STOP_SECONDS_MIN, STOP_SECONDS_MAX);
        let mut idx = start;
        while secs > 0.0 && idx < intervals.len() {
            stopped.insert(idx);
            secs -= intervals[idx];
            idx += 1;
        }
    }
    let mut drift = 0.0;
    let weights: Vec<f64> = intervals
        .iter()
        .enumerate()
        .map(|(idx, &secs)| {
            if stopped.contains(&idx) {
                random_between(rng, 0.05, 0.4) * secs
            } else {
                drift = drift * 0.9 + (rng.gen::<f64>() - 0.5) * 0.08;
                let pace = (1.0 + drift + (rng.gen::<f64>() - 0.5) * 0.12).clamp(0.55, 1.55);
                pace * secs
            }
        })
        .collect();
    let total: f64 = weights.iter().sum();
    weights.into_iter().map(|w| w / total).collect()
}

struct NoisePoint {
    north: f64,
    east: f64,
    drift_north: f64,
    drift_east: f64,
}

fn build_gps_noise(point_count: usize, rng: &mut impl Rng) -> Vec<NoisePoint> {
    let mut noise = Vec::with_capacity(point_count);
    let mut north = normal_random(rng) * GPS_SIGMA_METERS;
    let mut east = normal_random(rng) * GPS_SIGMA_METERS;
    for _ in 0..point_count {
        north = north * 0.9 + normal_random(rng) * GPS_SIGMA_METERS * 0.44;
        east = east * 0.9 + normal_random(rng) * GPS_SIGMA_METERS * 0.44;
        noise.push(NoisePoint {
            north,
            east,
            drift_north: 0.0,
            drift_east: 0.0,
        });
    }
    let windows = 1 + rng.gen_range(0..2);
    for _ in 0..windows {
        let length = 20 + rng.gen_range(0..25);
        let max_start = point_count.saturating_sub(length).max(1);
        let start = rng.gen_range(0..max_start);
        let amplitude = random_between(rng, DRIFT_METERS_MIN, DRIFT_METERS_MAX);
        let angle = rng.gen::<f64>() * std::f64::consts::TAU;
        for offset in 0..length {
            if start + offset >= point_count {
                break;
            }
            let ratio = (((offset + 1) as f64 / (length + 1) as f64) * std::f64::consts::PI).sin();
            let p = &mut noise[start + offset];
            p.drift_north += angle.sin() * amplitude * ratio;
            p.drift_east += angle.cos() * amplitude * ratio;
            let mag = p.drift_north.hypot(p.drift_east);
            if mag > DRIFT_METERS_MAX {
                p.drift_north *= DRIFT_METERS_MAX / mag;
                p.drift_east *= DRIFT_METERS_MAX / mag;
            }
        }
    }
    noise
}

fn build_timestamps(start: DateTime<Utc>, intervals: &[f64], duration_seconds: i64) -> Vec<i64> {
    let start_ms = start.timestamp_millis();
    let mut timestamps = Vec::with_capacity(intervals.len() + 1);
    timestamps.push(start_ms);
    let mut elapsed = 0.0;
    for (idx, &secs) in intervals.iter().enumerate() {
        elapsed += secs;
        let val = if idx + 1 == intervals.len() {
            start_ms + duration_seconds * 1000
        } else {
            start_ms + (elapsed * 1000.0).round() as i64
        };
        let prev = *timestamps.last().unwrap();
        timestamps.push(val.max(prev + 100));
    }
    timestamps
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn build_track(
    route: &RunRoute,
    target_meters: f64,
    duration_seconds: i64,
    start: DateTime<Utc>,
    rng: &mut impl Rng,
) -> Result<(Vec<LatLon>, Vec<i64>), String> {
    let lap = normalized_route(route)?;
    let metrics = build_lap_metrics(&lap);
    if !(metrics.total >= 20.0) {
        return Err("所选路线轨迹长度不足".into());
    }
    let intervals = build_intervals(duration_seconds, rng);
    let fractions = build_fractions(&intervals, rng);
    let noise = build_gps_noise(fractions.len() + 1, rng);
    let timestamps = build_timestamps(start, &intervals, duration_seconds);
    let origin = rng.gen::<f64>() * metrics.total;

    let materialize = |scale: f64| -> Vec<LatLon> {
        let mut points: Vec<LatLon> = Vec::with_capacity(fractions.len() + 1);
        let mut travelled = 0.0;
        for idx in 0..=fractions.len() {
            let base = point_at_distance(&lap, &metrics, origin + travelled);
            let jitter = &noise[idx];
            let north = jitter.north + jitter.drift_north;
            let east = jitter.east + jitter.drift_east;
            let lat = base.latitude + north / METERS_PER_LAT_DEG;
            let lon = base.longitude
                + east / (METERS_PER_LAT_DEG * (base.latitude.to_radians().cos()).max(0.01));
            let mut rounded = LatLon {
                latitude: round6(lat),
                longitude: round6(lon),
            };
            if let Some(prev) = points.last() {
                if prev.latitude == rounded.latitude && prev.longitude == rounded.longitude {
                    rounded.longitude = round6(rounded.longitude + 0.000002);
                }
            }
            points.push(rounded);
            if idx < fractions.len() {
                travelled += fractions[idx] * target_meters * scale;
            }
        }
        points
    };

    let mut along = 1.0;
    let mut points = materialize(along);
    for _ in 0..2 {
        let excess = distance_of_track(&points) - target_meters * along;
        let next = ((target_meters - excess) / target_meters).clamp(0.6, 1.2);
        if (next - along).abs() < 0.001 {
            break;
        }
        along = next;
        points = materialize(along);
    }
    Ok((points, timestamps))
}

pub fn create_run_plan(
    task: &RunTask,
    device: DeviceProfile,
    overrides: Option<PlanOverrides>,
) -> RunPlan {
    let mut rng = rand::thread_rng();
    let mileage_km: f64 = task.mileage.parse::<f64>().unwrap_or(3.2).max(0.2);
    let requested_meters = mileage_km * 1000.0;
    let min_secs = (task.min_time.parse::<f64>().unwrap_or(10.0) * 60.0).round().max(60.0);
    let max_secs = (task.max_time.parse::<f64>().unwrap_or(25.0) * 60.0).round().max(min_secs);
    let lower_dur = min_secs + (max_secs - min_secs) * 0.15;
    let upper_dur = min_secs + (max_secs - min_secs) * 0.85;

    let (target_meters, duration_seconds, customized) = match overrides {
        Some(ov) => (ov.target_meters, ov.duration_seconds, true),
        None => (
            (requested_meters * random_between(&mut rng, OVERSHOOT_MIN, OVERSHOOT_MAX)).round(),
            random_between(&mut rng, lower_dur, upper_dur).round() as i64,
            false,
        ),
    };

    let speed = target_meters / duration_seconds as f64;
    let stride_meters = stride_for_speed(speed);
    let fit_estimate = (random_between(&mut rng, 0.93, 0.99) * 100.0).round() / 100.0;

    RunPlan {
        target_meters,
        duration_seconds,
        stride_meters,
        device,
        customized,
        fit_estimate,
    }
}

pub fn validate_plan(plan: &RunPlan) -> Result<(), String> {
    if !plan.target_meters.is_finite()
        || plan.target_meters < 200.0
        || plan.target_meters > 50_000.0
        || plan.duration_seconds < 60
        || plan.duration_seconds > 6 * 3600
        || !plan.stride_meters.is_finite()
        || plan.stride_meters < STRIDE_MIN
        || plan.stride_meters > STRIDE_MAX
    {
        return Err("跑步预览数据无效".into());
    }
    Ok(())
}

pub fn summarize_run_plan(route: Option<&RunRoute>, plan: &RunPlan) -> Result<TrackSummary, String> {
    validate_plan(plan)?;
    let metrics = summarize_metrics(plan.target_meters, plan.duration_seconds);
    let has_route = route.map(|r| r.point_list.len() > 1).unwrap_or(false);
    let route_name = route
        .map(|r| {
            if !r.point_name.is_empty() {
                r.point_name.clone()
            } else if !r.point_id.is_empty() {
                r.point_id.clone()
            } else {
                "无固定路线".to_string()
            }
        })
        .unwrap_or_else(|| "无固定路线".to_string());

    Ok(TrackSummary {
        route_name,
        km: metrics.km,
        used_time: metrics.used_time,
        avg_speed: metrics.avg_speed,
        steps: metrics.steps,
        device_model: plan.device.device_model.clone(),
        fit_degree: if has_route {
            format!("{:.2}", plan.fit_estimate)
        } else {
            "0.00".to_string()
        },
    })
}

fn format_shanghai(dt: DateTime<Utc>, fmt: &str) -> String {
    dt.with_timezone(&Shanghai).format(fmt).to_string()
}

pub fn build_run_fixture(
    task: &RunTask,
    route: Option<&RunRoute>,
    token: &str,
    stu_number: &str,
    school_code: &str,
    plan: &RunPlan,
    now: DateTime<Utc>,
) -> Result<RunFixture, String> {
    if task.task_id.is_empty() {
        return Err("缺少跑步任务".into());
    }
    validate_plan(plan)?;

    let is_route_free = route.map(|r| r.point_id.is_empty()).unwrap_or(true);
    let effective_route = if is_route_free {
        RunRoute {
            task_id: task.task_id.clone(),
            point_id: "route-free".into(),
            point_name: "无固定路线".into(),
            longitude: String::new(),
            latitude: String::new(),
            point_list: ROUTE_ONE_FALLBACK_POINTS
                .iter()
                .map(|&(lon, lat)| Coordinate {
                    longitude: lon.to_string(),
                    latitude: lat.to_string(),
                })
                .collect(),
        }
    } else {
        route.unwrap().clone()
    };

    let mut rng = rand::thread_rng();
    let end = now + Duration::seconds(plan.duration_seconds);
    let (points, timestamps) = build_track(
        &effective_route,
        plan.target_meters,
        plan.duration_seconds,
        now,
        &mut rng,
    )?;

    let point_list: Vec<TrackPoint> = points
        .iter()
        .zip(timestamps.iter())
        .map(|(pt, &ts)| {
            let dt = DateTime::from_timestamp_millis(ts).unwrap_or(now);
            TrackPoint {
                latitude: pt.latitude,
                longitude: pt.longitude,
                time: format_shanghai(dt, "%Y-%m-%d %H:%M:%S"),
                timestamp: ts,
            }
        })
        .collect();

    let route_lat_lons: Vec<LatLon> = effective_route
        .point_list
        .iter()
        .filter_map(|p| {
            Some(LatLon {
                latitude: p.latitude.parse().ok()?,
                longitude: p.longitude.parse().ok()?,
            })
        })
        .collect();

    let fit_degree = if is_route_free {
        "0.00".to_string()
    } else {
        format!(
            "{:.2}",
            calculate_route_similarity(&points, &route_lat_lons, 5.0, 25.0)
        )
    };

    let metrics = summarize_metrics(plan.target_meters, plan.duration_seconds);
    let device = resolve_device_profile(Some(&plan.device.id), None, Some(school_code), Some(stu_number));
    let version = if plan.device.version.is_empty() {
        device.version
    } else {
        plan.device.version.clone()
    };
    let phone_info = if plan.device.phone_info.is_empty() {
        device.phone_info
    } else {
        plan.device.phone_info.clone()
    };

    let line_id = if is_route_free {
        ""
    } else {
        effective_route.point_id.as_str()
    };
    let route_name = if is_route_free {
        "无固定路线".to_string()
    } else if !effective_route.point_name.is_empty() {
        effective_route.point_name.clone()
    } else {
        effective_route.point_id.clone()
    };

    let sunrun_path_points = if is_route_free {
        Vec::new()
    } else {
        effective_route.point_list.clone()
    };

    let begin = serde_json::json!({
        "runType": 0,
        "version": version,
        "phoneInfo": phone_info,
        "paperId": task.task_id,
        "lineId": line_id,
        "faceBase64": "",
    });

    let exercise = serde_json::json!({
        "scantronId": "",
        "stuNumber": stu_number,
        "schoolCode": school_code,
        "runType": 0,
        "km": metrics.km,
        "usedTime": metrics.used_time,
        "fitDegree": fit_degree,
        "avgSpeed": metrics.avg_speed,
        "steps": metrics.steps,
        "token": token,
        "version": version,
        "phoneInfo": phone_info,
        "evaluateDate": format_shanghai(now, "%Y-%m-%d"),
        "endTime": format_shanghai(end, "%H:%M:%S"),
        "startTime": format_shanghai(now, "%H:%M:%S"),
        "taskId": task.task_id,
        "sunrunPathPointList": sunrun_path_points,
        "flag": "1",
    });

    let detail = serde_json::json!({
        "pointList": point_list,
        "gyroscope": [],
        "accelerometer": [],
        "cheatCode": "正常跑步",
        "stopReason": "",
        "offsiteDistance": 0,
        "forceStop": "0",
        "scantronId": "",
        "token": token,
    });

    let summary = TrackSummary {
        route_name,
        km: metrics.km,
        used_time: metrics.used_time,
        avg_speed: metrics.avg_speed,
        steps: metrics.steps,
        device_model: plan.device.device_model.clone(),
        fit_degree,
    };

    Ok(RunFixture {
        begin,
        exercise,
        detail,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sunrun::device::resolve_device_profile;

    #[test]
    fn builds_fixture_with_shanghai_dates_and_realistic_similarity() {
        let task = RunTask {
            task_id: "paper-1".into(),
            name: "测试任务".into(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-20".into(),
            mileage: "3.20".into(),
            min_time: "15".into(),
            max_time: "25".into(),
            fit_degree: "0.9".into(),
            offset_range: "50".into(),
            run_time_rule_list: vec![],
            run_point_list: vec![],
        };
        let route = RunRoute {
            task_id: "paper-1".into(),
            point_id: "line-1".into(),
            point_name: "操场".into(),
            longitude: String::new(),
            latitude: String::new(),
            point_list: ROUTE_ONE_FALLBACK_POINTS
                .iter()
                .map(|&(lon, lat)| Coordinate {
                    longitude: lon.to_string(),
                    latitude: lat.to_string(),
                })
                .collect(),
        };
        let device = resolve_device_profile(Some("iphone-14-pro"), None, Some("school-1"), Some("stu-1"));
        let plan = create_run_plan(&task, device, Some(PlanOverrides { target_meters: 3200.0, duration_seconds: 1200 }));
        let now: DateTime<Utc> = "2026-09-14T23:00:00Z".parse().unwrap(); // 07:00+08 on 2026-09-15
        let fixture = build_run_fixture(&task, Some(&route), "tok", "stu-1", "school-1", &plan, now).unwrap();
        assert_eq!(fixture.exercise["evaluateDate"], "2026-09-15");
        assert_eq!(fixture.exercise["startTime"], "07:00:00");
        assert_eq!(fixture.exercise["endTime"], "07:20:00");
        assert_eq!(fixture.exercise["km"], "3.20");
    }
}
