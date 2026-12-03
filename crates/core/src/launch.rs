//! 启动游戏进程。

use std::path::Path;
use std::process::Command;

use crate::catalog::GameEntry;
use crate::error::{CoreError, Result};
use crate::install::InstallState;

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub args: Vec<String>,
    /// 通过 ShellExecute 的 runas 动词提权启动
    pub as_admin: bool,
}

/// 启动指定区服的游戏。两个区服各自独立的安装目录与 exe，互不影响。
pub fn launch(entry: &GameEntry, state: &InstallState, options: &LaunchOptions) -> Result<()> {
    let exe = state.exe_path();
    if !exe.is_file() {
        return Err(CoreError::not_found(format!(
            "找不到可执行文件: {}",
            exe.display()
        )));
    }
    let work_dir = Path::new(&state.path);
    if !work_dir.is_dir() {
        return Err(CoreError::not_found(format!(
            "安装目录不存在: {}",
            work_dir.display()
        )));
    }

    if options.as_admin {
        return shell_execute(&exe, &state.path, &options.args, "runas");
    }

    match Command::new(&exe)
        .current_dir(work_dir)
        .args(&options.args)
        .spawn()
        .map(|_| ())
    {
        Ok(()) => Ok(()),
        // 游戏清单要求管理员（ERROR_ELEVATION_REQUIRED）：直接走 runas 提权重试，
        // 系统会弹一次 UAC；用户取消就当作启动失败
        Err(err) if err.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) => {
            crate::log_line(&format!(
                "{} 需要管理员权限，改用 runas 启动",
                entry.display_name()
            ));
            shell_execute(&exe, &state.path, &options.args, "runas")
        }
        Err(err) => Err(spawn_error(entry, &err)),
    }
}

/// ERROR_ELEVATION_REQUIRED：exe 的清单要求管理员，普通 CreateProcess 一定失败。
const ERROR_ELEVATION_REQUIRED: i32 = 740;

fn spawn_error(entry: &GameEntry, err: &std::io::Error) -> CoreError {
    if err.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) {
        CoreError::new(
            "elevation_required",
            format!("{} 需要管理员权限才能启动", entry.display_name()),
        )
    } else {
        CoreError::io(format!("启动 {} 失败: {err}", entry.display_name()))
    }
}

#[cfg(windows)]
pub(crate) fn shell_execute(exe: &Path, work_dir: &str, args: &[String], verb: &str) -> Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> isize;
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    let file = wide(exe.as_os_str());
    let operation = wide(std::ffi::OsStr::new(verb));
    let directory = wide(std::ffi::OsStr::new(work_dir));
    let parameters_text = args.join(" ");
    let parameters = wide(std::ffi::OsStr::new(&parameters_text));

    // SAFETY: 四个字符串都以 NUL 结尾且在调用期间存活；返回码 < 32 表示失败。
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            parameters.as_ptr(),
            directory.as_ptr(),
            1,
        )
    };
    if code <= 32 {
        return Err(CoreError::io(format!(
            "以管理员身份启动失败（ShellExecute 返回 {code}）"
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn shell_execute(_exe: &Path, _work_dir: &str, _args: &[String], _verb: &str) -> Result<()> {
    Err(CoreError::new("unsupported", "当前平台不支持提权启动"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn state(path: &str) -> InstallState {
        InstallState {
            path: path.to_string(),
            exe: "YuanShen.exe".into(),
            version: None,
            channel: None,
            sub_channel: None,
            source: "manual",
        }
    }

    #[test]
    fn missing_exe_is_reported_before_spawning() {
        let entry = catalog::find("hk4e_cn").unwrap();
        let error =
            launch(&entry, &state("Z:\\not-exists"), &LaunchOptions::default()).unwrap_err();
        assert_eq!(error.code, "not_found");
    }

    #[test]
    fn missing_work_dir_is_reported() {
        let entry = catalog::find("hk4e_cn").unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("YuanShen.exe"), b"stub").unwrap();
        let mut state = state(&dir.path().to_string_lossy());
        state.path = dir.path().join("gone").to_string_lossy().into_owned();

        let error = launch(&entry, &state, &LaunchOptions::default()).unwrap_err();
        assert_eq!(error.code, "not_found");
    }

    #[test]
    fn elevation_required_is_its_own_error_code() {
        // 原神等 exe 的清单要求管理员，CreateProcess 会返回 740；前端需要靠错误码决定是否提权重试
        let entry = catalog::find("hk4e_global").unwrap();
        let error = spawn_error(&entry, &std::io::Error::from_raw_os_error(740));
        assert_eq!(error.code, "elevation_required");
        assert!(error.message.contains("管理员"));

        let other = spawn_error(&entry, &std::io::Error::from_raw_os_error(2));
        assert_eq!(other.code, "io");
    }
}
