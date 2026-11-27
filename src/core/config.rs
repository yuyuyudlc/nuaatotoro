pub const DEFAULT_MINIPROGRAM_BASE_URL: &str = "https://wxxcx.xtotoro.com";
pub const DEFAULT_MINIPROGRAM_FALLBACK_BASE_URL: &str = "https://app.xtotoro.com";

pub fn miniprogram_base_urls() -> Vec<String> {
    let primary = std::env::var("SUNRUN_MINIPROGRAM_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MINIPROGRAM_BASE_URL.to_string());
    let fallback = std::env::var("SUNRUN_MINIPROGRAM_FALLBACK_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MINIPROGRAM_FALLBACK_BASE_URL.to_string());
    if primary == fallback {
        vec![primary]
    } else {
        vec![primary, fallback]
    }
}
