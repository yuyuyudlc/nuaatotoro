use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::Utc;
use chrono_tz::Asia::Shanghai;
use reqwest::Method;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Encrypt, RsaPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::client::MiniProgramClient;

const TASK_PATH: &str = "/wxxcx/platform/mornSign/getMornSignPaper";
const SUBMIT_PATH: &str = "/wxxcx/platform/mornSign/morningExercises";
const PUBLIC_KEY_B64: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQC/dTvkr4EMAVX2Op39VYwufkOG1X6bDIXY8SPwOAujssdHuj/AbJKKAPAHYfNKFSt6IsPKNJcQRd94B1cc1Qb+AHOR+Zj4QnfGU7JLw0W2NrobGX3i6wBJCgxmvXqKDp+7fXs/r1zo76krrIj+bEEHKo3hPbLKaI1Xw9B1mFPUEQIDAQAB";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorningSignPoint {
    pub task_id: String,
    pub point_id: String,
    pub point_name: String,
    pub longitude: String,
    pub latitude: String,
    pub qr_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorningSignTask {
    pub sign_type: String,
    pub start_date: String,
    pub end_date: String,
    pub start_time: String,
    pub end_time: String,
    pub offset_range: String,
    pub day_need_sign_count: String,
    pub day_comp_sign_count: String,
    pub min_time_interval: String,
    pub sign_point_list: Vec<MorningSignPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorningSignResult {
    pub accepted: bool,
    pub status: String,
    pub code: String,
    pub message: String,
    pub submitted_at: String,
}

fn split_utf8_chunks(value: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut byte_len = 0usize;
    for (idx, ch) in value.char_indices() {
        let ch_len = ch.len_utf8();
        if byte_len + ch_len > max_bytes {
            chunks.push(&value[start..idx]);
            start = idx;
            byte_len = ch_len;
        } else {
            byte_len += ch_len;
        }
    }
    if start < value.len() {
        chunks.push(&value[start..]);
    }
    chunks
}

pub fn encrypt_morning_payload(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Err("早操签到参数不能为空".into());
    }
    let der = BASE64
        .decode(PUBLIC_KEY_B64)
        .map_err(|e| format!("公钥解码失败: {e}"))?;
    let pub_key =
        RsaPublicKey::from_public_key_der(&der).map_err(|e| format!("解析 RSA 公钥失败: {e}"))?;
    let mut rng = rand::thread_rng();
    let mut encrypted = Vec::new();
    for chunk in split_utf8_chunks(value, 117) {
        let block = pub_key
            .encrypt(&mut rng, Pkcs1v15Encrypt, chunk.as_bytes())
            .map_err(|e| format!("RSA 加密失败: {e}"))?;
        encrypted.extend_from_slice(&block);
    }
    Ok(BASE64.encode(&encrypted))
}

fn as_text(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

async fn post_morning(
    client: &MiniProgramClient,
    token: &str,
    endpoint: &str,
    body: Value,
) -> Result<Value, String> {
    let (resp, _) = client
        .request_json(
            Method::POST,
            endpoint,
            token,
            Some(&body),
            Duration::from_secs(30),
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("早操接口请求失败: HTTP {}", resp.status().as_u16()));
    }
    resp.json()
        .await
        .map_err(|_| "早操接口未返回有效 JSON".to_string())
}

pub async fn get_morning_task(
    client: &MiniProgramClient,
    token: &str,
    stu_number: &str,
) -> Result<MorningSignTask, String> {
    let result = post_morning(
        client,
        token,
        TASK_PATH,
        json!({ "stuNumber": stu_number, "token": token }),
    )
    .await?;

    if as_text(result.get("status")) != "00" {
        let msg = as_text(result.get("message").or_else(|| result.get("msg")));
        return Err(if msg.is_empty() {
            "获取早操任务失败".into()
        } else {
            msg
        });
    }

    let points = result
        .get("signPointList")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| {
                    let point_name = as_text(p.get("pointName"));
                    MorningSignPoint {
                        task_id: as_text(p.get("taskId")),
                        point_id: as_text(p.get("pointId")),
                        point_name: if point_name.is_empty() {
                            "未命名点位".into()
                        } else {
                            point_name
                        },
                        longitude: as_text(p.get("longitude")),
                        latitude: as_text(p.get("latitude")),
                        qr_code: as_text(p.get("qrCode")),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let sign_type = as_text(result.get("signType"));
    let need = as_text(result.get("dayNeedSignCount"));
    let comp = as_text(result.get("dayCompSignCount"));
    let interval = as_text(result.get("minTimeInterval"));

    Ok(MorningSignTask {
        sign_type: if sign_type.is_empty() { "0".into() } else { sign_type },
        start_date: as_text(result.get("startDate")),
        end_date: as_text(result.get("endDate")),
        start_time: as_text(result.get("startTime")),
        end_time: as_text(result.get("endTime")),
        offset_range: as_text(result.get("offsetRange")),
        day_need_sign_count: if need.is_empty() { "0".into() } else { need },
        day_comp_sign_count: if comp.is_empty() { "0".into() } else { comp },
        min_time_interval: if interval.is_empty() { "0".into() } else { interval },
        sign_point_list: points,
    })
}

pub async fn submit_morning_sign(
    client: &MiniProgramClient,
    token: &str,
    stu_number: &str,
    point_id: &str,
    phone_info: &str,
) -> Result<MorningSignResult, String> {
    let selected = point_id.trim();
    if selected.is_empty() {
        return Err("请选择早操点位".into());
    }
    let task = get_morning_task(client, token, stu_number).await?;
    let point = task
        .sign_point_list
        .iter()
        .find(|p| p.point_id == selected)
        .ok_or_else(|| "所选点位不在当前早操任务中".to_string())?;
    if point.task_id.is_empty()
        || point.latitude.is_empty()
        || point.longitude.is_empty()
        || point.qr_code.is_empty()
    {
        return Err("当前早操点位资料不完整，无法提交".into());
    }

    let sign_date = Utc::now()
        .with_timezone(&Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();

    let payload = json!({
        "taskId": point.task_id,
        "iLocalSubmit": "0",
        "signDate": sign_date,
        "stuNumber": stu_number,
        "token": token,
        "phoneNumber": "",
        "qrCode": point.qr_code,
        "headImage": "",
        "baseStation": "",
        "longitude": point.longitude,
        "latitude": point.latitude,
        "phoneInfo": phone_info,
        "mac": "",
        "pointId": point.point_id,
        "appVersion": "1.0.0",
        "signType": if task.sign_type.is_empty() { "0" } else { task.sign_type.as_str() },
    });

    let encrypted = encrypt_morning_payload(&payload.to_string())?;
    let result = post_morning(
        client,
        token,
        SUBMIT_PATH,
        json!({ "encryptParams": encrypted }),
    )
    .await?;

    let code = as_text(result.get("code"));
    let status = as_text(result.get("status"));
    let accepted = code == "0";
    let msg = as_text(result.get("message").or_else(|| result.get("msg")));
    let message = if msg.is_empty() {
        if accepted {
            "打卡成功".into()
        } else {
            "早操签到失败".into()
        }
    } else {
        msg
    };

    Ok(MorningSignResult {
        accepted,
        status,
        code,
        message,
        submitted_at: sign_date,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsa_encrypt_produces_128_byte_blocks_per_117_utf8_bytes() {
        let short = encrypt_morning_payload("{\"hello\":\"world\"}").unwrap();
        assert_eq!(BASE64.decode(short).unwrap().len(), 128);

        let long_payload = "测".repeat(50); // 150 UTF-8 bytes -> 2 blocks -> 256 bytes
        let long_enc = encrypt_morning_payload(&long_payload).unwrap();
        assert_eq!(BASE64.decode(long_enc).unwrap().len(), 256);
    }
}
