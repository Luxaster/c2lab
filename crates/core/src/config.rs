//! 设置与本地路径。设置以 JSON 存在 `%LOCALAPPDATA%\c2Lab\settings.json`。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const APP_DIR_NAME: &str = "c2Lab";
/// 改名前的数据目录：首次启动时整体搬过来（设置、素材缓存、安装记录都在里面）
const LEGACY_DIR_NAME: &str = "HoyoDeck";
const CONCURRENCY_MIN: u32 = 1;
const CONCURRENCY_MAX: u32 = 8;
/// 下载限速上限（KB/s）。100 MB/s 已经远超实际带宽，留着只是为了挡住脏值。
const DOWNLOAD_LIMIT_MAX_KBPS: u32 = 102_400;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// 新装游戏的默认根目录；为空时安装前必须由用户选择
    pub install_root: Option<String>,
    /// 同时下载的分卷数
    pub concurrency: u32,
    /// 下载限速（KB/s）；0 表示不限速
    pub download_limit_kbps: u32,
    /// 每个磁贴额外的启动参数
    pub extra_args: BTreeMap<String, String>,
    /// 用户手动指定的安装目录（优先级最高）
    pub paths: BTreeMap<String, String>,
    pub last_tile: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            install_root: None,
            concurrency: 4,
            download_limit_kbps: 0,
            extra_args: BTreeMap::new(),
            paths: BTreeMap::new(),
            last_tile: None,
        }
    }
}

impl Settings {
    /// 修正越界与非法值，避免脏设置传到下载器
    pub fn sanitize(&mut self) {
        self.concurrency = self.concurrency.clamp(CONCURRENCY_MIN, CONCURRENCY_MAX);
        self.download_limit_kbps = self.download_limit_kbps.min(DOWNLOAD_LIMIT_MAX_KBPS);
        if let Some(root) = &self.install_root {
            if root.trim().is_empty() {
                self.install_root = None;
            }
        }
        self.paths.retain(|_, path| !path.trim().is_empty());
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(APP_DIR_NAME);
    // 从 c2Lab 改名过来：新目录还不存在就整体搬一次，别让用户重配
    if !dir.exists() {
        let legacy = base.join(LEGACY_DIR_NAME);
        if legacy.exists() {
            let _ = std::fs::rename(&legacy, &dir);
        }
    }
    dir
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn cache_dir() -> PathBuf {
    data_dir().join("cache")
}

pub fn download_dir() -> PathBuf {
    data_dir().join("downloads")
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn load() -> Settings {
    let path = settings_path();
    let mut settings = match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Settings>(&text).unwrap_or_else(|err| {
            crate::log_line(&format!("settings.json 解析失败，回退默认值: {err}"));
            Settings::default()
        }),
        Err(_) => Settings::default(),
    };
    settings.sanitize();
    settings
}

/// 原子写：先写临时文件再替换，避免中途掉电留下半个 JSON。
pub fn save(settings: &Settings) -> Result<()> {
    let mut settings = settings.clone();
    settings.sanitize();

    let dir = data_dir();
    fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(&settings)?;
    let tmp = dir.join("settings.json.tmp");
    fs::write(&tmp, text)?;
    // Windows 上 rename 会覆盖已存在的目标文件，因此不需要先删除——
    // 先删会让设置文件在一小段时间里彻底不存在，掉电就丢配置。
    fs::rename(&tmp, settings_path()).map_err(|err| CoreError::io(format!("写入设置失败: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_clamps_and_drops_blank_paths() {
        let mut settings = Settings {
            concurrency: 999,
            install_root: Some("  ".into()),
            ..Settings::default()
        };
        settings.paths.insert("hk4e_cn".into(), "".into());
        settings.paths.insert("hkrpg_cn".into(), "D:\\Games".into());
        settings.sanitize();

        assert_eq!(settings.concurrency, CONCURRENCY_MAX);
        assert_eq!(settings.download_limit_kbps, 0, "默认不限速");
        assert!(settings.install_root.is_none());
        assert_eq!(settings.paths.len(), 1);
    }

    #[test]
    fn unknown_fields_and_missing_fields_both_load() {
        let text = r#"{"concurrency": 2, "futureField": true}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        assert_eq!(settings.concurrency, 2);
        assert!(settings.install_root.is_none());
    }
}
