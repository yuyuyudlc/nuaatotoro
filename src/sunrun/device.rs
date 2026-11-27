use rand::Rng;
use sha2::{Digest, Sha256};

use super::models::DeviceProfile;

pub struct RawDeviceProfile {
    pub id: &'static str,
    pub brand: &'static str,
    pub model: &'static str,
    pub system: &'static str,
    pub version: &'static str,
}

pub const REAL_DEVICE_PROFILES: &[RawDeviceProfile] = &[
    RawDeviceProfile {
        id: "iphone-14-pro",
        brand: "iPhone",
        model: "iPhone 14 Pro<iPhone15,2>",
        system: "iOS 17.5.1",
        version: "8.0.50",
    },
    RawDeviceProfile {
        id: "iphone-13",
        brand: "iPhone",
        model: "iPhone 13<iPhone14,5>",
        system: "iOS 16.6.1",
        version: "8.0.49",
    },
    RawDeviceProfile {
        id: "iphone-15",
        brand: "iPhone",
        model: "iPhone 15<iPhone15,4>",
        system: "iOS 17.4.1",
        version: "8.0.50",
    },
    RawDeviceProfile {
        id: "xiaomi-23049rad8c",
        brand: "Xiaomi",
        model: "23049RAD8C",
        system: "Android 14",
        version: "8.0.49",
    },
    RawDeviceProfile {
        id: "xiaomi-22011211c",
        brand: "Xiaomi",
        model: "22011211C",
        system: "Android 13",
        version: "8.0.48",
    },
    RawDeviceProfile {
        id: "vivo-v2307a",
        brand: "vivo",
        model: "V2307A",
        system: "Android 14",
        version: "8.0.48",
    },
    RawDeviceProfile {
        id: "honor-any-an00",
        brand: "HONOR",
        model: "ANY-AN00",
        system: "Android 13",
        version: "8.0.47",
    },
];

pub fn format_device_profile(profile: &RawDeviceProfile) -> DeviceProfile {
    let model_short = profile.model.split('<').next().unwrap_or(profile.model);
    let display_name = if model_short.starts_with(profile.brand) {
        model_short.to_string()
    } else {
        format!("{} {}", profile.brand, model_short)
    };
    DeviceProfile {
        id: profile.id.to_string(),
        version: profile.version.to_string(),
        phone_info: format!("{}&{}&{}", profile.brand, profile.model, profile.system),
        device_model: format!("{} ({})", display_name, profile.system),
    }
}

pub fn find_device_profile(device_id: &str) -> Option<DeviceProfile> {
    let trimmed = device_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    REAL_DEVICE_PROFILES
        .iter()
        .find(|profile| profile.id == trimmed)
        .map(format_device_profile)
}

pub fn random_device_profile() -> DeviceProfile {
    let idx = rand::thread_rng().gen_range(0..REAL_DEVICE_PROFILES.len());
    format_device_profile(&REAL_DEVICE_PROFILES[idx])
}

pub fn resolve_device_profile(
    device_id: Option<&str>,
    school_code: Option<&str>,
    stu_number: Option<&str>,
) -> DeviceProfile {
    if let Some(id) = device_id.and_then(find_device_profile) {
        return id;
    }
    let stu = stu_number.map(str::trim).unwrap_or("");
    if !stu.is_empty() {
        let school = school_code.map(str::trim).unwrap_or("");
        let mut hasher = Sha256::new();
        hasher.update(format!("{school}\0{stu}").as_bytes());
        let digest = hasher.finalize();
        let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
        let idx = (num as usize) % REAL_DEVICE_PROFILES.len();
        return format_device_profile(&REAL_DEVICE_PROFILES[idx]);
    }
    random_device_profile()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_device_deterministically_for_student() {
        let a = resolve_device_profile(None, Some("school-1"), Some("student-1"));
        let b = resolve_device_profile(None, Some("school-1"), Some("student-1"));
        assert_eq!(a, b);
    }

    #[test]
    fn explicit_device_id_overrides_default() {
        let dev = resolve_device_profile(Some("xiaomi-23049rad8c"), Some("school-1"), Some("student-1"));
        assert_eq!(dev.device_model, "Xiaomi 23049RAD8C (Android 14)");
        assert_eq!(dev.phone_info, "Xiaomi&23049RAD8C&Android 14");
    }
}
