//! c2Lab 核心库。
//!
//! 面向 C# 前端的入口是 [`ffi`]，业务实现分散在下面这些模块里。库本身不依赖 UI，
//! 因此可以被集成测试与命令行工具直接调用。

pub mod api;
pub mod catalog;
pub mod commands;
pub mod config;
pub mod error;
pub mod ffi;
pub mod hypergryph;
pub mod install;
pub mod kuro;
pub mod lang;
pub mod launch;
pub mod process;
pub mod sophon;
pub mod split;
pub mod task;
pub mod version;

use std::fs::OpenOptions;
use std::io::Write;

const LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// 追加一行日志。日志失败绝不影响主流程，所以错误被静默忽略。
pub fn log_line(message: &str) {
    let dir = config::log_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("c2lab.log");
    if std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) > LOG_MAX_BYTES {
        let _ = std::fs::rename(&path, dir.join("c2lab.old.log"));
    }
    let stamp = timestamp();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{stamp}] {message}");
    }
}

fn timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let (hours, minutes, secs) = ((seconds / 3600) % 24, (seconds / 60) % 60, seconds % 60);
    format!("{hours:02}:{minutes:02}:{secs:02}Z")
}
