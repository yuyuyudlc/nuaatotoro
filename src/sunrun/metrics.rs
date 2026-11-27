pub const STRIDE_MIN: f64 = 0.75;
pub const STRIDE_MAX: f64 = 1.7;
pub const CADENCE_MIN: f64 = 138.0;
pub const CADENCE_MAX: f64 = 188.0;

#[derive(Debug, Clone, PartialEq)]
pub struct MetricsSummary {
    pub km: String,
    pub used_time: String,
    pub avg_speed: String,
    pub steps: String,
    pub stride_meters: f64,
}

pub fn parse_used_time(value: &str) -> Option<i64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<i64> = trimmed
        .split(':')
        .map(|s| s.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if parts.len() < 2 || parts.len() > 3 || parts.iter().any(|&p| p < 0) {
        return None;
    }
    let (hours, minutes, seconds) = if parts.len() == 3 {
        (parts[0], parts[1], parts[2])
    } else {
        (0, parts[0], parts[1])
    };
    if minutes > 59 || seconds > 59 || hours > 6 {
        return None;
    }
    Some(hours * 3600 + minutes * 60 + seconds)
}

pub fn sanitize_mileage_input(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = cleaned.split('.');
    let whole = parts.next().unwrap_or("");
    let rest: String = parts.collect();
    if !cleaned.contains('.') {
        whole.to_string()
    } else {
        let dec: String = rest.chars().take(2).collect();
        format!("{whole}.{dec}")
    }
}

pub fn format_duration(seconds: i64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    format!("{hours:02}:{minutes:02}:{secs:02}")
}

pub fn format_pace(seconds: i64, km: f64) -> String {
    let pace = (seconds as f64 / km).round() as i64;
    format!("{}'{:02}\"", pace / 60, pace % 60)
}

pub fn cadence_for_speed(speed: f64) -> f64 {
    if speed > 0.0 {
        (152.0 + (speed - 2.6) * 16.0).clamp(CADENCE_MIN, CADENCE_MAX)
    } else {
        CADENCE_MIN
    }
}

pub fn stride_for_speed(speed: f64) -> f64 {
    if !(speed > 0.0) {
        return STRIDE_MIN;
    }
    let raw = (speed * 60.0 / cadence_for_speed(speed)).clamp(STRIDE_MIN, STRIDE_MAX);
    (raw * 1000.0).round() / 1000.0
}

pub fn summarize_metrics(meters: f64, duration_seconds: i64) -> MetricsSummary {
    let km = meters / 1000.0;
    let stride_meters = stride_for_speed(meters / duration_seconds as f64);
    let steps = (meters / stride_meters).round() as i64;
    MetricsSummary {
        km: format!("{km:.2}"),
        used_time: format_duration(duration_seconds),
        avg_speed: format_pace(duration_seconds, km),
        steps: steps.to_string(),
        stride_meters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_sanitizes_inputs() {
        assert_eq!(parse_used_time("20:00"), Some(1200));
        assert_eq!(parse_used_time("01:05:09"), Some(3909));
        assert_eq!(parse_used_time("abc"), None);
        assert_eq!(parse_used_time("07:00:00"), None);
        assert_eq!(sanitize_mileage_input("3.456a"), "3.45");
        assert_eq!(sanitize_mileage_input("12"), "12");
    }

    #[test]
    fn summarizes_metrics_consistently() {
        let s = summarize_metrics(3200.0, 1200);
        assert_eq!(s.km, "3.20");
        assert_eq!(s.used_time, "00:20:00");
        assert_eq!(s.avg_speed, "6'15\"");
        assert!(!s.steps.is_empty());
    }
}
