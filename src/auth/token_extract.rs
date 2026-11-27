use std::collections::HashSet;

pub const TOKEN_MIN_LEN: usize = 80;

pub fn order_candidates(window_pids: &[u32], all_wechatappex_pids: &[u32]) -> Vec<u32> {
    let mut ordered = Vec::new();
    let mut seen = HashSet::new();
    for &pid in window_pids {
        if seen.insert(pid) {
            ordered.push(pid);
        }
    }
    for &pid in all_wechatappex_pids {
        if seen.insert(pid) {
            ordered.push(pid);
        }
    }
    ordered
}

pub fn scan_wxxcx_tokens(data: &[u8], seen: &mut HashSet<String>, out: &mut Vec<String>) {
    const NEEDLE: &[u8] = b"WXXCX";
    let mut idx = 0usize;
    while idx + NEEDLE.len() <= data.len() {
        let Some(pos) = data[idx..].windows(NEEDLE.len()).position(|w| w == NEEDLE) else {
            break;
        };
        let start = idx + pos;
        let mut end = start + NEEDLE.len();
        while end < data.len()
            && (data[end].is_ascii_alphanumeric() || matches!(data[end], b'+' | b'/' | b'='))
        {
            end += 1;
        }
        if end - start >= TOKEN_MIN_LEN {
            if let Ok(token) = std::str::from_utf8(&data[start..end]) {
                if seen.insert(token.to_string()) {
                    out.push(token.to_string());
                }
            }
        }
        idx = end;
    }
}

#[cfg(windows)]
mod win {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Memory::{
        VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE,
        PAGE_GUARD,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    };

    use super::{order_candidates, scan_wxxcx_tokens};

    const CHUNK_SIZE: usize = 1024 * 1024;
    const CHUNK_OVERLAP: usize = 4096;
    const MAX_REGION_SIZE: usize = 512 * 1024 * 1024;

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn utf16_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn proc_name(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return String::new();
        }
        let _guard = HandleGuard(handle);
        let mut buf = [0u16; 260];
        let mut size = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
        if ok == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        full.rsplit('\\').next().unwrap_or("").to_lowercase()
    }

    fn all_pids_by_name(target: &str) -> Vec<u32> {
        let target_lower = target.to_lowercase();
        let mut out = Vec::new();
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let _guard = HandleGuard(snap);
        let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if unsafe { Process32FirstW(snap, &mut entry) } == 0 {
            return out;
        }
        loop {
            if utf16_to_string(&entry.szExeFile).to_lowercase() == target_lower {
                out.push(entry.th32ProcessID);
            }
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }
        out
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let hits = &mut *(lparam as *mut Vec<u32>);
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied > 0 {
                let title = String::from_utf16_lossy(&buf[..copied as usize]);
                if title.contains("龙猫") {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    if pid != 0 && proc_name(pid) == "wechatappex.exe" {
                        hits.push(pid);
                    }
                }
            }
        }
        1
    }

    fn find_candidate_pids() -> Vec<u32> {
        let mut window_pids = Vec::new();
        unsafe {
            EnumWindows(
                Some(enum_windows_cb),
                (&mut window_pids as *mut Vec<u32>) as LPARAM,
            );
        }
        let all_pids = all_pids_by_name("WeChatAppEx.exe");
        order_candidates(&window_pids, &all_pids)
    }

    fn extract_tokens_from_pid(pid: u32) -> Vec<String> {
        let handle = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle.is_null() {
            return Vec::new();
        }
        let _guard = HandleGuard(handle);

        let mut tokens = Vec::new();
        let mut seen = HashSet::new();
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();
        let mut address: usize = 0;

        while address < 0x7FFFFFFFFFFF {
            let ret = unsafe { VirtualQueryEx(handle, address as *const c_void, &mut mbi, mbi_size) };
            if ret == 0 {
                break;
            }
            let region_size = mbi.RegionSize;
            if region_size == 0 {
                break;
            }
            let readable_type = matches!(mbi.Type, MEM_PRIVATE | MEM_MAPPED | MEM_IMAGE);
            if mbi.State == MEM_COMMIT
                && region_size <= MAX_REGION_SIZE
                && readable_type
                && (mbi.Protect & PAGE_GUARD) == 0
            {
                let base = mbi.BaseAddress as usize;
                let mut offset = 0usize;
                while offset < region_size {
                    let read_size = CHUNK_SIZE.min(region_size - offset);
                    let mut buf = vec![0u8; read_size];
                    let mut bytes_read = 0usize;
                    let ok = unsafe {
                        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
                            handle,
                            (base + offset) as *const c_void,
                            buf.as_mut_ptr() as *mut c_void,
                            read_size,
                            &mut bytes_read,
                        )
                    };
                    if ok != 0 && bytes_read > 0 {
                        scan_wxxcx_tokens(&buf[..bytes_read], &mut seen, &mut tokens);
                    }
                    if offset + read_size >= region_size {
                        break;
                    }
                    offset += read_size - CHUNK_OVERLAP;
                }
            }
            address = address.saturating_add(region_size);
        }
        tokens
    }

    pub fn extract_token() -> Result<String, String> {
        let pids = find_candidate_pids();
        if pids.is_empty() {
            return Err(
                "未找到龙猫体育锻炼小程序进程，请先在微信中打开并登录龙猫体育锻炼小程序。"
                    .to_string(),
            );
        }
        for pid in pids {
            let tokens = extract_tokens_from_pid(pid);
            if let Some(first) = tokens.into_iter().next() {
                return Ok(first);
            }
        }
        Err("未读取到登录信息，请确认已在小程序内登录后重试。".to_string())
    }
}

#[cfg(not(windows))]
mod win {
    pub fn extract_token() -> Result<String, String> {
        Err("当前仅支持在 Windows 上自动读取微信小程序 Token".to_string())
    }
}

pub use win::extract_token;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_valid_wxxcx_tokens_and_deduplicates() {
        let valid = format!("WXXCX{}", "AbCd123+/=".repeat(8)); // 5 + 80 = 85 chars
        let short = "WXXCXshort123";
        let blob = format!("junk {short} middle {valid} tail {valid} end");
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        scan_wxxcx_tokens(blob.as_bytes(), &mut seen, &mut out);
        assert_eq!(out, vec![valid]);
    }

    #[test]
    fn orders_window_matched_pids_first_without_duplicates() {
        assert_eq!(
            order_candidates(&[200, 100], &[100, 300, 200, 400]),
            vec![200, 100, 300, 400]
        );
    }
}
