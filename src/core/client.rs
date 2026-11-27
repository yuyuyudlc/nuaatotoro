use std::time::Duration;

use reqwest::{Client, Method, Response, Url};
use serde::Serialize;
use thiserror::Error;

use super::config::miniprogram_base_urls;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("SUNRUN_MINIPROGRAM_BASE_URL 必须是无路径、无凭据的 HTTPS origin")]
    InvalidOrigin,
    #[error("连接小程序接口超时")]
    Timeout,
    #[error("无法连接小程序接口")]
    Connection,
}

#[derive(Clone)]
pub struct MiniProgramClient {
    http: Client,
    origins: Vec<Url>,
}

impl MiniProgramClient {
    pub fn new(base_urls: Option<Vec<String>>) -> Result<Self, ClientError> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ClientError::Connection)?;
        let raw_urls = base_urls.unwrap_or_else(miniprogram_base_urls);
        let mut origins = Vec::new();
        for raw in raw_urls {
            let parsed = validate_origin(&raw)?;
            if !origins.iter().any(|existing: &Url| existing.as_str() == parsed.as_str()) {
                origins.push(parsed);
            }
        }
        Ok(Self { http, origins })
    }

    pub fn ordered_origins(&self, preferred: Option<&str>) -> Vec<Url> {
        let mut list = self.origins.clone();
        if let Some(pref) = preferred.and_then(|v| Url::parse(v).ok()) {
            if let Some(pos) = list.iter().position(|u| u.as_str() == pref.as_str()) {
                let item = list.remove(pos);
                list.insert(0, item);
            }
        }
        list
    }

    pub async fn request_json<T: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&T>,
        timeout: Duration,
        preferred_origin: Option<&str>,
    ) -> Result<(Response, String), ClientError> {
        let mut timed_out = false;
        for origin in self.ordered_origins(preferred_origin) {
            let url = origin.join(path).map_err(|_| ClientError::InvalidOrigin)?;
            let mut req = self
                .http
                .request(method.clone(), url)
                .timeout(timeout)
                .header("Content-Type", "application/json;charset=UTF-8")
                .header("Authorization", format!("Bearer {token}"));
            if let Some(payload) = body {
                req = req.json(payload);
            }
            match req.send().await {
                Ok(resp) => return Ok((resp, origin.to_string())),
                Err(err) => {
                    if err.is_timeout() {
                        timed_out = true;
                    }
                }
            }
        }
        if timed_out {
            Err(ClientError::Timeout)
        } else {
            Err(ClientError::Connection)
        }
    }
}

pub fn validate_origin(value: &str) -> Result<Url, ClientError> {
    let url = Url::parse(value).map_err(|_| ClientError::InvalidOrigin)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(ClientError::InvalidOrigin);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_https_origins_without_paths_or_credentials() {
        assert!(validate_origin("https://wxxcx.xtotoro.com").is_ok());
        assert!(validate_origin("http://wxxcx.xtotoro.com").is_err());
        assert!(validate_origin("https://wxxcx.xtotoro.com/api").is_err());
        assert!(validate_origin("https://user:pass@wxxcx.xtotoro.com").is_err());
    }
}
