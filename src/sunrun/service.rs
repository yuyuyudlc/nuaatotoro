use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::Method;
use serde_json::{json, Value};

use crate::core::client::MiniProgramClient;

use super::models::{
    Coordinate, RunPlan, RunRoute, RunSession, RunTask, RunTimeRule, TrackSummary,
};
use super::track::build_run_fixture;

const PATH_TASKS: &str = "/wxxcx/sunrun/getSunrunPaper";
const PATH_TIME: &str = "/wxxcx/platform/camera/currentTimeMillis";
const PATH_CONFIG: &str = "/wxxcx/platform/sunrunFace/selectSunRunStartConfiguration";
const PATH_CAMERA: &str = "/wxxcx/platform/camera/getCameraConfig";
const PATH_RANDOM: &str = "/wxxcx/platform/sunrunFace/selectSunRunRandomConfiguration";
const PATH_CHECK: &str = "/wxxcx/platform/sunrunFace/startUpNote";
const PATH_BEGIN: &str = "/wxxcx/sunrun/getRunBegin";
const PATH_POINTS: &str = "/wxxcx/sunrun/getRunPointList";
const PATH_ABNORMAL: &str = "/wxxcx/sunrun/getRunPointListAbnormal";
const PATH_EXERCISE: &str = "/wxxcx/sunrun/sunRunExercises";
const PATH_DETAIL: &str = "/wxxcx/platform/recrecord/sunRunExercisesDetail";

fn as_text(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn assert_mini_response(result: &Value, endpoint: &str) -> Result<(), String> {
    let obj = result
        .as_object()
        .ok_or_else(|| format!("{endpoint} 未返回 JSON 对象"))?;
    if let Some(status) = obj.get("status").filter(|v| !v.is_null()) {
        if as_text(Some(status)) != "00" {
            let msg = as_text(obj.get("msg").or_else(|| obj.get("message")));
            return Err(if msg.is_empty() {
                format!("{endpoint} 返回失败")
            } else {
                msg
            });
        }
    }
    if let Some(code) = obj.get("code").filter(|v| !v.is_null()) {
        if as_text(Some(code)) != "0" {
            let msg = as_text(obj.get("msg").or_else(|| obj.get("message")));
            return Err(if msg.is_empty() {
                format!("{endpoint} 返回失败")
            } else {
                msg
            });
        }
    }
    Ok(())
}

async fn post_endpoint(
    client: &MiniProgramClient,
    token: &str,
    endpoint: &str,
    payload: Value,
    preferred_origin: &mut Option<String>,
) -> Result<Value, String> {
    let mut body = payload.as_object().cloned().unwrap_or_default();
    body.insert("token".into(), Value::String(token.to_string()));
    let (resp, origin) = client
        .request_json(
            Method::POST,
            endpoint,
            token,
            Some(&Value::Object(body)),
            Duration::from_secs(30),
            preferred_origin.as_deref(),
        )
        .await
        .map_err(|e| e.to_string())?;
    *preferred_origin = Some(origin);
    if !resp.status().is_success() {
        return Err(format!("{endpoint} HTTP {}", resp.status().as_u16()));
    }
    let result: Value = resp
        .json()
        .await
        .map_err(|_| format!("{endpoint} 未返回有效 JSON"))?;
    assert_mini_response(&result, endpoint)?;
    Ok(result)
}

pub async fn get_sunrun_tasks(
    client: &MiniProgramClient,
    token: &str,
    stu_number: &str,
    campus_id: &str,
) -> Result<Vec<RunTask>, String> {
    let mut preferred = None;
    let result = post_endpoint(
        client,
        token,
        PATH_TASKS,
        json!({ "stuNumber": stu_number, "campusId": campus_id }),
        &mut preferred,
    )
    .await?;

    let list = result
        .get("getSunrunPaperResponseList")
        .and_then(Value::as_array)
        .ok_or_else(|| "任务响应缺少 getSunrunPaperResponseList".to_string())?;

    Ok(list
        .iter()
        .enumerate()
        .map(|(index, paper)| {
            let run_points = paper
                .get("runPointList")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let first_point_task_id = run_points
                .first()
                .and_then(|p| p.get("taskId"))
                .map(|v| as_text(Some(v)))
                .unwrap_or_default();
            let task_id = {
                let t = as_text(paper.get("taskId").or_else(|| paper.get("paperId")));
                if t.is_empty() { first_point_task_id } else { t }
            };
            let name = {
                let n = as_text(
                    paper
                        .get("name")
                        .or_else(|| paper.get("taskName"))
                        .or_else(|| paper.get("paperName")),
                );
                if n.is_empty() {
                    format!("任务 {}", index + 1)
                } else {
                    n
                }
            };
            let run_time_rule_list = paper
                .get("runTimeRuleList")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|r| RunTimeRule {
                            start_time: as_text(r.get("startTime")),
                            end_time: as_text(r.get("endTime")),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let run_point_list = run_points
                .iter()
                .map(|pt| {
                    let pt_task_id = as_text(pt.get("taskId"));
                    let point_list = pt
                        .get("pointList")
                        .and_then(Value::as_array)
                        .map(|coords| {
                            coords
                                .iter()
                                .map(|c| Coordinate {
                                    longitude: as_text(c.get("longitude")),
                                    latitude: as_text(c.get("latitude")),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    RunRoute {
                        task_id: if pt_task_id.is_empty() {
                            task_id.clone()
                        } else {
                            pt_task_id
                        },
                        point_id: as_text(pt.get("pointId")),
                        point_name: as_text(pt.get("pointName")),
                        longitude: as_text(pt.get("longitude")),
                        latitude: as_text(pt.get("latitude")),
                        point_list,
                    }
                })
                .collect();

            RunTask {
                task_id,
                name,
                start_date: as_text(paper.get("startDate")),
                end_date: as_text(paper.get("endDate")),
                mileage: as_text(paper.get("mileage")),
                min_time: as_text(paper.get("minTime")),
                max_time: as_text(paper.get("maxTime")),
                fit_degree: as_text(paper.get("fitDegree")),
                offset_range: as_text(paper.get("offsetRange")),
                run_time_rule_list,
                run_point_list,
            }
        })
        .collect())
}

pub async fn prepare_run(
    client: &MiniProgramClient,
    token: &str,
    stu_number: &str,
    school_code: &str,
    task: &RunTask,
    route: Option<&RunRoute>,
    plan: &RunPlan,
) -> Result<(RunSession, TrackSummary), String> {
    let mut preferred = None;
    let time_res = post_endpoint(client, token, PATH_TIME, json!({}), &mut preferred).await?;
    let mut time_offset_ms: i64 = 0;
    if let Some(server_ms) = time_res
        .get("body")
        .and_then(|v| v.as_i64().or_else(|| as_text(Some(v)).parse().ok()))
    {
        time_offset_ms = server_ms - Utc::now().timestamp_millis();
    }

    let config = post_endpoint(
        client,
        token,
        PATH_CONFIG,
        json!({ "snCode": stu_number }),
        &mut preferred,
    )
    .await?;

    let has_route = route.map(|r| !r.point_id.is_empty()).unwrap_or(false);
    let mut camera = None;
    if has_route {
        let line_id = &route.unwrap().point_id;
        camera = Some(
            post_endpoint(client, token, PATH_CAMERA, json!({ "lineId": line_id }), &mut preferred)
                .await?,
        );
        post_endpoint(client, token, PATH_RANDOM, json!({ "lineId": line_id }), &mut preferred)
            .await?;
    }
    post_endpoint(client, token, PATH_CHECK, json!({}), &mut preferred).await?;

    if as_text(config.pointer("/body/sunrunStartFace")) == "1" {
        return Err("学校要求开跑人脸校验，当前桌面端无法完成真实人脸采集".into());
    }
    if as_text(config.pointer("/body/sunrunPointRandom")) == "1" {
        return Err("学校启用了随机人脸抽检，当前桌面端无法完成真实抽检".into());
    }
    if camera
        .as_ref()
        .and_then(|c| c.pointer("/body/flag"))
        .map(|f| matches!(f, Value::Bool(true)) || as_text(Some(f)) == "1")
        .unwrap_or(false)
    {
        return Err("学校启用了路线摄像头校验，当前桌面端无法完成真实拍摄".into());
    }

    let run_started_at = Utc::now() + chrono::Duration::milliseconds(time_offset_ms);
    let fixture = build_run_fixture(task, route, token, stu_number, school_code, plan, run_started_at)?;

    let begin = post_endpoint(client, token, PATH_BEGIN, fixture.begin, &mut preferred).await?;
    let scantron_id = as_text(begin.get("scantronId"));
    if scantron_id.is_empty() {
        return Err("创建场次成功响应缺少 scantronId".into());
    }

    post_endpoint(client, token, PATH_POINTS, json!({ "scantronId": scantron_id }), &mut preferred)
        .await?;
    post_endpoint(
        client,
        token,
        PATH_ABNORMAL,
        json!({ "scantronId": scantron_id }),
        &mut preferred,
    )
    .await?;

    Ok((
        RunSession {
            scantron_id,
            run_started_at,
            preferred_base_url: preferred,
        },
        fixture.summary,
    ))
}

pub async fn complete_run(
    client: &MiniProgramClient,
    token: &str,
    stu_number: &str,
    school_code: &str,
    task: &RunTask,
    route: Option<&RunRoute>,
    plan: &RunPlan,
    session: &RunSession,
) -> Result<TrackSummary, String> {
    let run_started_at: DateTime<Utc> = session.run_started_at;
    let fixture = build_run_fixture(task, route, token, stu_number, school_code, plan, run_started_at)?;
    let mut preferred = session.preferred_base_url.clone();

    let mut exercise = fixture.exercise.as_object().cloned().unwrap_or_default();
    exercise.insert("scantronId".into(), Value::String(session.scantron_id.clone()));
    post_endpoint(
        client,
        token,
        PATH_EXERCISE,
        Value::Object(exercise),
        &mut preferred,
    )
    .await?;

    let mut detail = fixture.detail.as_object().cloned().unwrap_or_default();
    detail.insert("scantronId".into(), Value::String(session.scantron_id.clone()));
    post_endpoint(
        client,
        token,
        PATH_DETAIL,
        Value::Object(detail),
        &mut preferred,
    )
    .await?;

    Ok(fixture.summary)
}
