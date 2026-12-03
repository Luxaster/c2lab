//! 进程存活检测（Toolhelp 快照），不依赖 WMI，冷启动开销小。

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    pub const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    pub const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    #[repr(C)]
    pub struct ProcessEntry32W {
        pub dw_size: u32,
        pub cnt_usage: u32,
        pub th32_process_id: u32,
        pub th32_default_heap_id: usize,
        pub th32_module_id: u32,
        pub cnt_threads: u32,
        pub th32_parent_process_id: u32,
        pub pc_pri_class_base: i32,
        pub dw_flags: u32,
        pub sz_exe_file: [u16; 260],
    }

    extern "system" {
        pub fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        pub fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        pub fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }
}

/// 当前所有进程的可执行文件名（小写）。一次快照可以回答所有游戏的运行态。
#[cfg(windows)]
pub fn running_names() -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    // SAFETY: 快照句柄在每条返回路径上都会关闭；缓冲区的结构与系统 ABI 一致。
    unsafe {
        let snapshot = win::CreateToolhelp32Snapshot(win::TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == win::INVALID_HANDLE_VALUE {
            return names;
        }

        let mut entry: win::ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<win::ProcessEntry32W>() as u32;

        let mut has_entry = win::Process32FirstW(snapshot, &mut entry) != 0;
        while has_entry {
            let end = entry
                .sz_exe_file
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(entry.sz_exe_file.len());
            names.insert(String::from_utf16_lossy(&entry.sz_exe_file[..end]).to_ascii_lowercase());
            has_entry = win::Process32NextW(snapshot, &mut entry) != 0;
        }
        win::CloseHandle(snapshot);
    }
    names
}

#[cfg(not(windows))]
pub fn running_names() -> std::collections::HashSet<String> {
    std::collections::HashSet::new()
}

/// 是否有同名进程在跑。只比较文件名，不比较完整路径——游戏可能从别的目录被拉起。
pub fn is_process_running(exe_name: &str) -> bool {
    if exe_name.is_empty() {
        return false;
    }
    running_names().contains(&exe_name.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_name_never_matches() {
        assert!(!is_process_running(""));
    }

    #[cfg(windows)]
    #[test]
    fn detects_self_by_executable_name() {
        let exe = std::env::current_exe().expect("当前测试进程应有路径");
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        assert!(is_process_running(&name), "应能枚举到测试进程自身");
        assert!(!is_process_running(
            "definitely-not-a-real-process-9f3a.exe"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn snapshot_contains_self_and_is_case_insensitive() {
        let names = running_names();
        let exe = std::env::current_exe().unwrap();
        let name = exe
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        assert!(names.contains(&name), "快照应包含当前进程 {name}");
        assert!(
            is_process_running(&name.to_ascii_uppercase()),
            "匹配应忽略大小写"
        );
    }
}
