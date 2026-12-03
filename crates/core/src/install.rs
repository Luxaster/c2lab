//! 本地安装探测。
//!
//! 顺序：用户手动指定 → 注册表 → 常见目录扫描。每一步都必须实际找到对应 exe 才算命中，
//! 避免把「同系列另一个游戏」的目录误认成本游戏。
//!
//! 区服归属：星铁 / 绝区零 / 崩 3 的国服与国际服用的是同一个 exe 名，光看 exe 无法区分。
//! 因此探测结果带上 `conflict`：扫描命中且另一个区服也会命中同一目录时，不宣布「已安装」，
//! 而是要求用户指定归属，避免一个目录在两张磁贴上同时变成「已安装」。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::catalog::{self, GameEntry, Region};
use crate::config::Settings;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    /// 含 exe 的游戏目录
    pub path: String,
    pub exe: String,
    /// 来自 config.ini 的本地版本
    pub version: Option<String>,
    pub channel: Option<String>,
    pub sub_channel: Option<String>,
    /// 探测来源：manual / registry / scan
    pub source: &'static str,
}

impl InstallState {
    pub fn exe_path(&self) -> PathBuf {
        PathBuf::from(&self.path).join(&self.exe)
    }
}

/// 一次探测的完整结论。
#[derive(Debug, Clone)]
pub struct Detection {
    /// 命中的目录（即使有冲突也保留，供界面展示）
    pub state: Option<InstallState>,
    /// 同一目录被另一个区服的条目认领时的对方 key
    pub conflict: Option<&'static str>,
}

impl Detection {
    pub fn none() -> Self {
        Self {
            state: None,
            conflict: None,
        }
    }

    /// 只有归属明确时才算「已安装」。
    pub fn installed(&self) -> Option<&InstallState> {
        if self.conflict.is_none() {
            self.state.as_ref()
        } else {
            None
        }
    }
}

/// 极简 INI 解析：返回 `section(lower) -> key(lower) -> value`
pub fn parse_ini(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current = String::from("general");

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            current = name.trim().to_ascii_lowercase();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            sections
                .entry(current.clone())
                .or_default()
                .insert(key, value.trim().to_string());
        }
    }
    sections
}

fn read_local_config(dir: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let text = match fs::read(dir.join("config.ini")) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => return (None, None, None),
    };
    let sections = parse_ini(&text);
    let general = sections.get("general");
    let pick = |key: &str| {
        general
            .and_then(|section| section.get(key))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    (pick("game_version"), pick("channel"), pick("sub_channel"))
}

/// 目录是否就是这个游戏的安装目录（exe 直接位于其下）
fn is_game_dir(entry: &GameEntry, dir: &Path) -> bool {
    dir.join(entry.exe_name).is_file()
}

fn build_state(entry: &GameEntry, dir: &Path, source: &'static str) -> InstallState {
    let (version, channel, sub_channel) = read_local_config(dir);
    InstallState {
        path: dir.to_string_lossy().into_owned(),
        exe: entry.exe_name.to_string(),
        version,
        channel,
        sub_channel,
        source,
    }
}

/// 校验一个候选目录：可能是游戏目录本身，也可能是它的上一级
pub fn validate_dir(entry: &GameEntry, dir: &Path, source: &'static str) -> Option<InstallState> {
    if is_game_dir(entry, dir) {
        return Some(build_state(entry, dir, source));
    }
    for candidate in entry.folder_candidates {
        let nested = dir.join(candidate);
        if is_game_dir(entry, &nested) {
            return Some(build_state(entry, &nested, source));
        }
    }
    None
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// 需要扫描的根目录，去重后返回
pub fn candidate_roots(settings: &Settings) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(root) = &settings.install_root {
        roots.push(PathBuf::from(root));
    }
    let launcher_suffixes = ["HoYoPlay\\games", "miHoYo Launcher\\games", "HoYoPlay"];
    for base_key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(base) = env_path(base_key) {
            for suffix in launcher_suffixes {
                roots.push(base.join(suffix));
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// 注册表里所有「像是安装路径」的字符串值，按父键归属到区服，只枚举一次供 8 个条目共用。
#[derive(Default)]
pub struct RegistryScan {
    values: Vec<(Region, String)>,
}

impl RegistryScan {
    #[cfg(windows)]
    pub fn collect() -> Self {
        use winreg::enums::{
            HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        };
        use winreg::RegKey;

        let mut values = Vec::new();
        let roots = [
            RegKey::predef(HKEY_LOCAL_MACHINE),
            RegKey::predef(HKEY_CURRENT_USER),
        ];

        for root in roots.iter() {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                for parent in catalog::REGISTRY_PARENTS {
                    let region = catalog::region_of_registry_key(parent);
                    let Ok(parent_key) = root.open_subkey_with_flags(parent, KEY_READ | view)
                    else {
                        continue;
                    };
                    for subkey_name in parent_key.enum_keys().flatten() {
                        let Ok(child) = parent_key.open_subkey_with_flags(&subkey_name, KEY_READ)
                        else {
                            continue;
                        };
                        // 按名字重新取一遍字符串值：RegValue 的 Display 对二进制值会返回错误
                        for (name, _) in child.enum_values().flatten() {
                            if let Ok(text) = child.get_value::<String, _>(&name) {
                                values.push((region, text));
                            }
                        }
                    }
                }
            }
        }
        Self { values }
    }

    #[cfg(not(windows))]
    pub fn collect() -> Self {
        Self::default()
    }

    /// 该条目区服下、以本游戏 exe 结尾的候选路径
    fn paths_for(&self, entry: &GameEntry) -> Vec<PathBuf> {
        let exe = entry.exe_name.to_ascii_lowercase();
        self.values
            .iter()
            .filter(|(region, _)| *region == entry.region)
            .filter(|(_, text)| text.to_ascii_lowercase().ends_with(&exe))
            .map(|(_, text)| PathBuf::from(text))
            .collect()
    }
}

/// 已知键名里的字符串值（键名本身带区服信息，可信任）
fn known_key_paths(entry: &GameEntry) -> Vec<PathBuf> {
    #[cfg(not(windows))]
    {
        let _ = entry;
        Vec::new()
    }
    #[cfg(windows)]
    {
        use winreg::enums::{
            HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        };
        use winreg::RegKey;

        const VALUE_NAMES: [&str; 4] = [
            "InstallPath",
            "GameInstallPath",
            "InstallLocation",
            "GamePath",
        ];

        let mut found = Vec::new();
        for root in [
            RegKey::predef(HKEY_LOCAL_MACHINE),
            RegKey::predef(HKEY_CURRENT_USER),
        ] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                for subkey in entry.registry_keys {
                    // 键名不属于本条目区服的，直接跳过（例如国际服的 Cognosphere 键）
                    if catalog::region_of_registry_key(subkey) != entry.region {
                        continue;
                    }
                    let Ok(key) = root.open_subkey_with_flags(subkey, KEY_READ | view) else {
                        continue;
                    };
                    for name in VALUE_NAMES {
                        if let Ok(value) = key.get_value::<String, _>(name) {
                            found.push(PathBuf::from(value));
                        }
                    }
                }
            }
        }
        found
    }
}

/// 注册表条目可能直接指向 exe，也可能指向目录本身或它的上一级
fn state_from_hint(entry: &GameEntry, hint: &Path) -> Option<InstallState> {
    let dir = if hint.is_file() {
        hint.parent().map(Path::to_path_buf)?
    } else {
        hint.to_path_buf()
    };
    if let Some(state) = validate_dir(entry, &dir, "registry") {
        return Some(state);
    }
    let parent = dir.parent()?;
    validate_dir(entry, parent, "registry")
}

/// 另一个区服的条目是否也认领了这个目录（同 exe 名，磁盘上无法区分）
fn claimed_by_other_region(
    entry: &GameEntry,
    settings: &Settings,
    path: &str,
) -> Option<&'static str> {
    catalog::ENTRIES
        .iter()
        .filter(|other| other.key != entry.key)
        .filter(|other| other.region != entry.region)
        .filter(|other| other.exe_name.eq_ignore_ascii_case(entry.exe_name))
        .find(|other| {
            is_game_dir(other, Path::new(path))
                || settings
                    .paths
                    .get(other.key)
                    .and_then(|manual| validate_dir(other, Path::new(manual), "manual"))
                    .map(|state| state.path == path)
                    .unwrap_or(false)
        })
        .map(|other| other.key)
}

/// 完整探测（自带一次注册表枚举，适合单条目场景）。
pub fn probe(entry: &'static GameEntry, settings: &Settings) -> Detection {
    let scan = RegistryScan::collect();
    probe_with(entry, settings, &scan)
}

/// 复用调用方预先枚举好的注册表结果。
pub fn probe_with(
    entry: &'static GameEntry,
    settings: &Settings,
    scan: &RegistryScan,
) -> Detection {
    // 1) 用户手动指定：优先级最高，视为用户已完成归属判断
    if let Some(manual) = settings.paths.get(entry.key) {
        if let Some(state) = validate_dir(entry, Path::new(manual), "manual") {
            return Detection {
                state: Some(state),
                conflict: None,
            };
        }
    }

    // 2) 注册表：键名自带区服信息，命中即归属明确
    for hint in known_key_paths(entry) {
        if let Some(state) = state_from_hint(entry, &hint) {
            return Detection {
                state: Some(state),
                conflict: None,
            };
        }
    }
    for hint in scan.paths_for(entry) {
        if let Some(state) = state_from_hint(entry, &hint) {
            return Detection {
                state: Some(state),
                conflict: None,
            };
        }
    }

    // 3) 常见目录扫描：可能两个区服都命中，需要用户确认
    for root in candidate_roots(settings) {
        for folder in entry.folder_candidates {
            if let Some(state) = validate_dir(entry, &root.join(folder), "scan") {
                let conflict = claimed_by_other_region(entry, settings, &state.path);
                return Detection {
                    state: Some(state),
                    conflict,
                };
            }
        }
    }

    Detection::none()
}

/// 批量探测：注册表只枚举一次，供全部 8 个条目共用。
pub fn probe_all(settings: &Settings) -> Vec<(&'static GameEntry, Detection)> {
    let scan = RegistryScan::collect();
    catalog::ENTRIES
        .iter()
        .map(|entry| (entry, probe_with(entry, settings, &scan)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_game(entry: &GameEntry) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(entry.folder_candidates[0]);
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(game_dir.join(entry.exe_name), b"stub").unwrap();
        fs::write(
            game_dir.join("config.ini"),
            "[General]\r\ngame_version=5.5.0\r\nchannel=1\r\nsub_channel=0\r\ncps=mihoyo\r\n",
        )
        .unwrap();
        (dir, game_dir)
    }

    fn scan_free_settings(root: &Path) -> Settings {
        let mut settings = Settings::default();
        settings.install_root = Some(root.to_string_lossy().into_owned());
        settings
    }

    #[test]
    fn parses_ini_sections_and_values() {
        let ini =
            parse_ini("[General]\ngame_version=5.5.0\nChannel = 1\n; comment\n[other]\nk=v\n");
        assert_eq!(ini["general"]["game_version"], "5.5.0");
        assert_eq!(ini["general"]["channel"], "1");
        assert_eq!(ini["other"]["k"], "v");
    }

    #[test]
    fn parses_ini_with_bom_and_crlf() {
        let ini = parse_ini("\u{feff}[General]\r\ngame_version=6.0.0\r\n");
        assert_eq!(ini["general"]["game_version"], "6.0.0");
    }

    #[test]
    fn detects_game_dir_and_nested_candidate() {
        let entry = catalog::find("hkrpg_cn").unwrap();
        let (temp, game_dir) = temp_game(entry);

        // 直接给出游戏目录
        let state = validate_dir(entry, &game_dir, "manual").expect("应命中");
        assert_eq!(state.version.as_deref(), Some("5.5.0"));
        assert_eq!(state.channel.as_deref(), Some("1"));

        // 给出上一级（Star Rail → Star Rail\Game）
        let parent = temp.path();
        let state = validate_dir(entry, parent, "manual").expect("上级目录也应命中");
        assert_eq!(PathBuf::from(state.path), game_dir);
    }

    #[test]
    fn rejects_dir_of_a_different_game() {
        let entry = catalog::find("hk4e_cn").unwrap();
        let other = catalog::find("hkrpg_cn").unwrap();
        let (_temp, star_rail_dir) = temp_game(other);
        assert!(validate_dir(entry, &star_rail_dir, "manual").is_none());
    }

    #[test]
    fn manual_path_wins_over_scan() {
        let entry = catalog::find("hk4e_global").unwrap();
        let (temp, _game_dir) = temp_game(entry);
        let mut settings = Settings::default();
        settings.paths.insert(
            entry.key.to_string(),
            temp.path().to_string_lossy().into_owned(),
        );
        let detection = probe(entry, &settings);
        let state = detection.installed().expect("手动路径应命中");
        assert_eq!(state.source, "manual");
        assert_eq!(entry.region, Region::Global);
    }

    #[test]
    fn missing_install_returns_none() {
        let entry = catalog::find("nap_cn").unwrap();
        let settings = Settings::default();
        assert!(probe(entry, &settings).installed().is_none());
    }

    #[test]
    fn shared_exe_dir_without_binding_is_ambiguous() {
        // 星铁国服/国际服同 exe 名：一个目录不能同时算两个区服已安装
        let cn = catalog::find("hkrpg_cn").unwrap();
        let global = catalog::find("hkrpg_global").unwrap();
        let (temp, game_dir) = temp_game(cn);
        let settings = scan_free_settings(temp.path());

        let cn_hit = probe(cn, &settings);
        assert_eq!(
            cn_hit.state.as_ref().map(|s| s.path.as_str()),
            Some(game_dir.to_string_lossy().as_ref())
        );
        assert_eq!(cn_hit.conflict, Some("hkrpg_global"), "国服磁贴应报冲突");
        assert!(cn_hit.installed().is_none(), "冲突时不得宣布已安装");

        let global_hit = probe(global, &settings);
        assert_eq!(global_hit.conflict, Some("hkrpg_cn"));
        assert!(global_hit.installed().is_none());
    }

    #[test]
    fn manual_binding_resolves_ambiguity() {
        let cn = catalog::find("hkrpg_cn").unwrap();
        let global = catalog::find("hkrpg_global").unwrap();
        let (temp, game_dir) = temp_game(cn);
        let mut settings = scan_free_settings(temp.path());
        settings
            .paths
            .insert("hkrpg_cn".into(), game_dir.to_string_lossy().into_owned());

        let cn_hit = probe(cn, &settings);
        assert!(cn_hit.conflict.is_none(), "已绑定归属的磁贴不应报冲突");
        assert_eq!(cn_hit.installed().unwrap().source, "manual");

        // 绑定之后，另一个区服即使扫到同一目录也必须让位
        let global_hit = probe(global, &settings);
        assert_eq!(global_hit.conflict, Some("hkrpg_cn"));
        assert!(global_hit.installed().is_none());
    }

    #[test]
    fn distinct_exe_names_never_conflict() {
        // 原神国服用 YuanShen.exe、国际服用 GenshinImpact.exe，各自独立
        let entry = catalog::find("hk4e_cn").unwrap();
        let (temp, _game_dir) = temp_game(entry);
        let settings = scan_free_settings(temp.path());
        let detection = probe(entry, &settings);
        assert!(detection.conflict.is_none());
        assert!(detection.installed().is_some());
    }

    #[test]
    fn probe_all_shares_registry_pass_and_covers_every_entry() {
        let settings = Settings::default();
        let all = probe_all(&settings);
        assert_eq!(all.len(), 12);
        assert!(all
            .iter()
            .all(|(entry, detection)| detection.state.is_none()
                || catalog::find(entry.key).is_some()));
    }
}
