use std::time::Duration;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::core::client::{ClientError, MiniProgramClient};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StudentProfile {
    pub token: String,
    pub sn_code: String,
    pub stu_number: String,
    pub school_code: String,
    pub school_id: String,
    pub school_campus_code: String,
    pub campus_id: String,
    pub stu_name: String,
    pub school_name: String,
    pub campus_name: String,
}

#[derive(Debug, Error)]
pub enum TokenLoginError {
    #[error("请输入有效的小程序 Token")]
    InvalidTokenFormat,
    #[error("小程序业务域名配置有误")]
    InvalidOrigin,
    #[error("服务器连接学生信息接口超时，请稍后重试")]
    Timeout,
    #[error("服务器无法连接学生信息接口，请检查网络连接")]
    Connection,
    #[error("Token 无效或已过期，请重新输入")]
    Unauthorized,
    #[error("学生信息接口暂时不可用，请稍后重试")]
    UpstreamUnavailable,
    #[error("学生信息接口响应异常，请稍后重试")]
    InvalidResponse,
    #[error("Token 验证失败，请确认 Token 和小程序业务域名匹配")]
    BusinessRejected,
    #[error("学生资料缺少学号、学校或校区代码，无法登录")]
    IncompleteProfile,
}

pub fn normalize_token_input(raw: &str) -> Result<String, TokenLoginError> {
    let trimmed = raw.trim();
    let stripped = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("bearer") {
        let rest = &trimmed[6..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            rest.trim_start()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    if stripped.is_empty() || stripped.len() > 16384 || stripped.chars().any(char::is_whitespace) {
        return Err(TokenLoginError::InvalidTokenFormat);
    }
    Ok(stripped.to_string())
}

fn json_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

pub async fn login_with_token(
    client: &MiniProgramClient,
    raw_token: &str,
) -> Result<StudentProfile, TokenLoginError> {
    let token = normalize_token_input(raw_token)?;
    let (resp, _) = client
        .request_json::<Value>(
            Method::GET,
            "/wxxcx/platform/serverlist/GetStudentInfoByToken",
            &token,
            None,
            Duration::from_secs(10),
            None,
        )
        .await
        .map_err(|err| match err {
            ClientError::InvalidOrigin => TokenLoginError::InvalidOrigin,
            ClientError::Timeout => TokenLoginError::Timeout,
            ClientError::Connection => TokenLoginError::Connection,
        })?;

    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(TokenLoginError::Unauthorized);
    }
    if !resp.status().is_success() {
        return Err(TokenLoginError::UpstreamUnavailable);
    }
    let result: Value = resp
        .json()
        .await
        .map_err(|_| TokenLoginError::InvalidResponse)?;

    let code = result.get("code");
    let ok_code = matches!(code, Some(Value::Number(n)) if n.as_i64() == Some(0))
        || matches!(code, Some(Value::String(s)) if s == "0");
    if !ok_code {
        return Err(TokenLoginError::BusinessRejected);
    }

    let obj = result
        .get("obj")
        .and_then(Value::as_object)
        .ok_or(TokenLoginError::IncompleteProfile)?;

    let sn_code = json_text(obj.get("snCode"));
    let school_code = json_text(obj.get("schoolCode"));
    let school_campus_code = json_text(obj.get("schoolCampusCode"));
    if sn_code.is_empty() || school_code.is_empty() || school_campus_code.is_empty() {
        return Err(TokenLoginError::IncompleteProfile);
    }

    let stu_name = {
        let s = json_text(obj.get("studentName"));
        if s.is_empty() {
            json_text(obj.get("name"))
        } else {
            s
        }
    };
    let campus_name = {
        let s = json_text(obj.get("schoolCampusName"));
        if s.is_empty() {
            json_text(obj.get("campusName"))
        } else {
            s
        }
    };

    Ok(StudentProfile {
        token,
        sn_code: sn_code.clone(),
        stu_number: sn_code,
        school_code: school_code.clone(),
        school_id: school_code,
        school_campus_code: school_campus_code.clone(),
        campus_id: school_campus_code,
        stu_name,
        school_name: json_text(obj.get("schoolName")),
        campus_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_normalization_handles_bearer_and_whitespace() {
        assert_eq!(normalize_token_input("  Bearer abc.def  ").unwrap(), "abc.def");
        assert_eq!(normalize_token_input("abc123").unwrap(), "abc123");
        assert!(normalize_token_input("   ").is_err());
        assert!(normalize_token_input("Bearer   ").is_err());
        assert!(normalize_token_input("abc def").is_err());
    }
}
