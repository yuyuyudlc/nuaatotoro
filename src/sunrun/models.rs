use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Coordinate {
    pub longitude: String,
    pub latitude: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunTimeRule {
    pub start_time: String,
    pub end_time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunRoute {
    pub task_id: String,
    pub point_id: String,
    pub point_name: String,
    pub longitude: String,
    pub latitude: String,
    pub point_list: Vec<Coordinate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunTask {
    pub task_id: String,
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    pub mileage: String,
    pub min_time: String,
    pub max_time: String,
    pub fit_degree: String,
    pub offset_range: String,
    pub run_time_rule_list: Vec<RunTimeRule>,
    pub run_point_list: Vec<RunRoute>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceProfile {
    pub id: String,
    pub version: String,
    pub phone_info: String,
    pub device_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunPlan {
    pub target_meters: f64,
    pub duration_seconds: i64,
    pub stride_meters: f64,
    pub device: DeviceProfile,
    pub customized: bool,
    pub fit_estimate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackSummary {
    pub route_name: String,
    pub km: String,
    pub used_time: String,
    pub avg_speed: String,
    pub steps: String,
    pub device_model: String,
    pub fit_degree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSession {
    pub scantron_id: String,
    pub run_started_at: DateTime<Utc>,
    pub preferred_base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Delayed,
    Active,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRunJob {
    pub job_id: String,
    pub identity_fingerprint: String,
    pub state: JobState,
    pub scheduled_at: DateTime<Utc>,
    pub track: TrackSummary,
    pub token: String,
    pub stu_number: String,
    pub school_code: String,
    pub task: RunTask,
    pub route: Option<RunRoute>,
    pub plan: RunPlan,
    pub session: RunSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCompletedResult {
    pub job_id: String,
    pub scantron_id: String,
    pub track: TrackSummary,
}
