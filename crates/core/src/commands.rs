//! 命令层：C# 前端能调用的所有操作的唯一实现。
//!
//! 每个命令都是 `args: &Value -> Result<Value>`，返回值直接序列化给前端。
//! 这里不做任何 UI 相关决策，只负责「按 key 找到记录 → 读/写状态 → 返回最新记录」。

use md5::Digest as _;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{self, GameContent, HttpClient, MajorPackages};
use crate::catalog::{self, GameEntry, GameKind, Region};
use crate::config::{self, Settings};
use crate::error::{CoreError, Result};
use crate::install::{self, Detection, InstallState};
use crate::launch::{self, LaunchOptions};
use crate::task::{self, EventSink, InstallPlan, TaskManager};

const ART_SET_VERSION: u32 = 1;
/// 清单缓存有效期：15 分钟
const CACHE_TTL_SECS: u64 = 15 * 60;
/// 单张官方图片的大小上限，防止异常响应把磁盘写满
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

pub struct AppState {
    http: HttpClient,
    /// 下载线程共用同一个 Agent，复用连接池
    agent: ureq::Agent,
    settings: Mutex<Settings>,
    tasks: Arc<TaskManager>,
    packages: Mutex<HashMap<String, CachedPackages>>,
    /// 首页内容（轮播 / 帖子 / 入口）
    contents: Mutex<HashMap<String, CachedContent>>,
    sink: Mutex<Option<EventSink>>,
}

#[derive(Clone)]
struct CachedContent {
    value: GameContent,
    fetched_at: u64,
}

#[derive(Clone)]
struct CachedPackages {
    major: MajorPackages,
    fetched_at: u64,
    /// 官方分支里的最新版本（`getGameBranches` 的 `main.tag`），拿不到时为空
    latest_tag: Option<String>,
    /// 预下载版本（`pre_download.tag`）
    pre_download_tag: Option<String>,
    /// Sophon 清单里的真实下载体积（压缩后），比旧接口的全量包体积更贴近实际
    sophon_size: Option<u64>,
    /// 这套包能不能由本启动器真的下下来：外部厂商的下载协议还没接完前是 false，
    /// 只用来在磁贴上显示「官方版本」，不提供内建下载。
    download_supported: bool,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

static STATE: OnceLock<AppState> = OnceLock::new();

fn state() -> &'static AppState {
    STATE.get_or_init(|| AppState {
        http: HttpClient::new(),
        agent: ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(20))
            .build(),
        settings: Mutex::new(config::load()),
        tasks: Arc::new(TaskManager::new()),
        packages: Mutex::new(HashMap::new()),
        contents: Mutex::new(HashMap::new()),
        sink: Mutex::new(None),
    })
}

pub fn set_event_sink(sink: Option<EventSink>) {
    if let Ok(mut slot) = state().sink.lock() {
        *slot = sink;
    }
}

fn sink() -> EventSink {
    state()
        .sink
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .unwrap_or_else(|| Arc::new(|_| {}))
}

fn settings() -> Settings {
    state()
        .settings
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

fn store_settings(next: Settings) -> Result<Settings> {
    let mut next = next;
    next.sanitize();
    config::save(&next)?;
    if let Ok(mut guard) = state().settings.lock() {
        *guard = next.clone();
    }
    Ok(next)
}

/// 安装成功后记住落点：内存与磁盘一起更新，下一次探测立刻命中，
/// 国服 / 国际服共用 exe 名的游戏也不会再被要求手动确认归属。
pub fn remember_install(key: &str, path: &std::path::Path) {
    let mut settings = settings();
    settings
        .paths
        .insert(key.to_string(), path.display().to_string());
    if let Err(err) = store_settings(settings) {
        crate::log_line(&format!("记录安装目录失败({key}): {err}"));
    }
}

fn entry(key: &str) -> Result<&'static GameEntry> {
    catalog::find(key).ok_or_else(|| CoreError::not_found(format!("未知的游戏条目: {key}")))
}

fn accent_for(game: GameKind) -> &'static str {
    match game {
        GameKind::Genshin => "#4C8FD1",
        GameKind::StarRail => "#7A6BE0",
        GameKind::Zzz => "#E4B23C",
        GameKind::Hi3 => "#E4677B",
        GameKind::PetitPlanet => "#7FB77E",
        GameKind::WutheringWaves => "#4FA3D9",
        GameKind::Endfield => "#D8A93B",
        GameKind::Nte => "#8B5CF6",
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TileDto {
    pub key: String,
    pub game: GameKind,
    pub region: Region,
    pub region_label: &'static str,
    pub name: &'static str,
    pub name_en: &'static str,
    pub exe_name: &'static str,
    pub accent: &'static str,
    pub installed: bool,
    pub install_path: Option<String>,
    pub local_version: Option<String>,
    pub install_source: Option<String>,
    pub latest_version: Option<String>,
    /// 我们手上能真正下到的全量包版本（官方 `getGamePackages` 的 major）；通常落后于 `latest_version`
    pub download_version: Option<String>,
    pub package_size: u64,
    /// 官方有比本地更新的版本（红点看这个）
    pub update_available: bool,
    /// 这个更新我们真的装得上（手上全量包就是最新版）；false 时只能如实说明差距
    pub update_applicable: bool,
    pub running: bool,
    /// 能不能走 HoYoPlay 同步版本与素材；false 时界面只做展示、探测与启动
    pub sync_supported: bool,
    /// 本启动器能不能装/更新这个条目（米哈游或已接入外部清单的厂商）
    pub download_supported: bool,
    pub error: Option<String>,
    /// 目录同时可被另一个区服认领时，记下对方的显示名；此时不宣布「已安装」
    pub conflict: Option<String>,
    /// 小版本号（预下载），仅作展示
    pub pre_download_version: Option<String>,
}

fn build_tile(
    entry: &'static GameEntry,
    detection: &Detection,
    running: bool,
    cached: Option<&CachedPackages>,
) -> TileDto {
    let installed: Option<&InstallState> = detection.installed();
    // 能真正下到的版本：Sophon 的 build 与分支同 tag，所以有分支就用它；
    // 只有分支拿不到时才退回旧接口的全量包基线。
    let fallback = cached.map(|cache| cache.major.version.clone());
    // 官方当前最新版本：不管能不能下，能拿到就显示
    let latest = cached
        .and_then(|cache| cache.latest_tag.clone())
        .or_else(|| fallback.clone());
    // 「能下的版本」只有本启动器真的支持下载时才有值；外部厂商条目先留空，
    // 这样红点会出现（有新版本），但不会给出一个点了没反应的下载按钮。
    let supported = cached.map_or(true, |cache| cache.download_supported);
    let download = if supported { latest.clone() } else { None };
    // 官方有新版：红点只表达这件事
    let update_available = match (latest.as_deref(), installed) {
        (Some(latest), Some(state)) => {
            crate::version::is_newer(latest, state.version.as_deref())
        }
        // 未安装时「可安装」由前端根据 installed 判断，这里不算作更新
        _ => false,
    };
    // 这次更新我们真的能落地：手上的全量包比本地新，而且它本身就是最新版
    let update_applicable = match (download.as_deref(), installed) {
        (Some(download), Some(state)) => {
            crate::version::is_newer(download, state.version.as_deref())
                && !latest
                    .as_deref()
                    .is_some_and(|latest| crate::version::is_newer(latest, Some(download)))
        }
        _ => false,
    };

    TileDto {
        key: entry.key.to_string(),
        game: entry.game,
        region: entry.region,
        region_label: entry.region.label(),
        name: entry.localized_name(crate::lang::for_region(entry.region)),
        name_en: entry.game.name_en(),
        exe_name: entry.exe_name,
        accent: accent_for(entry.game),
        installed: installed.is_some(),
        install_path: installed.map(|state| state.path.clone()),
        local_version: installed.and_then(|state| state.version.clone()),
        install_source: installed.map(|state| state.source.to_string()),
        latest_version: latest,
        download_version: download,
        package_size: cached
            .and_then(|cache| cache.sophon_size)
            .unwrap_or_else(|| cached.map(|cache| cache.major.total_size).unwrap_or(0)),
        update_available,
        update_applicable,
        running,
        sync_supported: entry.syncs_with_hoyoplay(),
        download_supported: entry.syncs_with_hoyoplay() || catalog::has_manifest(entry.game),
        error: None,
        conflict: detection
            .conflict
            .and_then(catalog::find)
            .map(|other| other.display_name().to_string()),
        pre_download_version: cached.and_then(|cache| cache.pre_download_tag.clone()),
    }
}

fn cached_for(key: &str) -> Option<CachedPackages> {
    state()
        .packages
        .lock()
        .ok()
        .and_then(|cache| cache.get(key).cloned())
}

/// 只接受足够新的缓存，避免拿着过期清单去下载已下架的地址
fn cached_fresh(key: &str) -> Option<CachedPackages> {
    cached_for(key).filter(|cache| now_epoch().saturating_sub(cache.fetched_at) < CACHE_TTL_SECS)
}

fn tiles() -> Vec<TileDto> {
    let settings = settings();
    // 进程快照与注册表枚举各做一次，8 个条目共用
    let running = crate::process::running_names();
    install::probe_all(&settings)
        .into_iter()
        .map(|(entry, detection)| {
            let is_running = running.contains(&entry.exe_name.to_ascii_lowercase());
            build_tile(
                entry,
                &detection,
                is_running,
                cached_for(entry.key).as_ref(),
            )
        })
        .collect()
}

fn tile(key: &str) -> Result<TileDto> {
    let entry = entry(key)?;
    let settings = settings();
    let detection = install::probe(entry, &settings);
    let running = crate::process::is_process_running(entry.exe_name);
    Ok(build_tile(
        entry,
        &detection,
        running,
        cached_for(key).as_ref(),
    ))
}

/// 拉取一个条目的最新清单（加锁网络调用，失败只影响该条目）
fn refresh_entry(entry: &'static GameEntry) -> Result<CachedPackages> {
    if catalog::has_manifest(entry.game) {
        return refresh_manifest(entry);
    }
    let api = entry.region.api();
    let agent = state().agent.clone();

    // 主路径：Sophon 分支 + build。它能同时给出版本号、预下载版本和真实下载体积
    let branch = crate::sophon::fetch_branch(
        &agent,
        &api.branches_url(crate::lang::for_region(entry.region), entry.game_id),
        entry.key,
    )
    .ok();

    let (latest_tag, pre_download_tag, sophon_size) = match &branch {
        Some(branch) => {
            let build = crate::sophon::fetch_build(&agent, api.sophon_build_url(), branch, None).ok();
            let size = build
                .as_ref()
                .and_then(|build| crate::sophon::pick_game_manifest(build).ok())
                .map(|meta| meta.compressed_size);
            (
                build.as_ref().map(|build| build.tag.clone()).or(Some(branch.tag.clone())),
                branch.pre_download_tag.clone(),
                size,
            )
        }
        None => (None, None, None),
    };

    // 旧接口只用来兜底：Sophon 全挂时至少还能给出一个可下的全量包
    let major = api::fetch_packages(&state().http, entry.region, entry.game_id)
        .ok()
        .and_then(|packages| packages.major)
        .or_else(|| {
            latest_tag.as_ref().map(|tag| MajorPackages {
                version: tag.clone(),
                chunks: Vec::new(),
                total_size: sophon_size.unwrap_or(0),
                audio: Vec::new(),
                res_list_url: None,
            })
        })
        .ok_or_else(|| CoreError::new("decode", "官方接口暂时都没有返回版本信息"))?;

    let cached = CachedPackages {
        major,
        fetched_at: now_epoch(),
        latest_tag,
        pre_download_tag,
        sophon_size,
        download_supported: true,
    };
    if let Ok(mut cache) = state().packages.lock() {
        cache.insert(entry.key.to_string(), cached.clone());
    }
    Ok(cached)
}

fn require_install_root(settings: &Settings) -> Result<std::path::PathBuf> {
    settings
        .install_root
        .as_ref()
        .map(std::path::PathBuf::from)
        .ok_or_else(|| CoreError::new("install_root_required", "请先选择安装目录"))
}

fn target_dir(entry: &'static GameEntry, settings: &Settings) -> Result<std::path::PathBuf> {
    let detection = install::probe(entry, settings);
    if let Some(state) = detection.installed() {
        return Ok(std::path::PathBuf::from(&state.path));
    }
    if detection.conflict.is_some() {
        return Err(region_conflict_error(entry));
    }
    let root = require_install_root(settings)?;
    Ok(root.join(entry.installed_dir_hint()))
}

fn region_conflict_error(entry: &GameEntry) -> CoreError {
    CoreError::new(
        "region_conflict",
        format!(
            "{} 的目录同时可能是国服或国际服，先用「指定目录」确认归属",
            entry.display_name()
        ),
    )
}

/// 归属明确的安装状态；有冲突或未安装都返回错误。
fn installed_state(entry: &'static GameEntry, settings: &Settings) -> Result<InstallState> {
    let detection = install::probe(entry, settings);
    match (detection.installed(), detection.conflict) {
        (Some(state), _) => Ok(state.clone()),
        (None, Some(_)) => Err(region_conflict_error(entry)),
        (None, None) => Err(CoreError::not_found(format!(
            "{} 尚未安装",
            entry.display_name()
        ))),
    }
}

/// 目标目录已存在时，只允许「本游戏的旧安装」或「空目录」——否则安装流程会整目录替换，
/// 可能删掉用户放在那里的其他文件。
fn ensure_target_is_safe(entry: &GameEntry, target: &std::path::Path) -> Result<()> {
    if !target.exists() {
        return Ok(());
    }
    if install::validate_dir(entry, target, "manual").is_some() {
        return Ok(());
    }
    let empty = fs::read_dir(target)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if empty {
        return Ok(());
    }
    Err(CoreError::invalid(format!(
        "{} 不是空目录，也不像是 {} 的安装目录；请换一个安装根目录，避免误删已有文件",
        target.display(),
        entry.display_name()
    )))
}

pub fn dispatch(command: &str, args: &Value) -> Result<Value> {
    match command {
        "core.info" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "dataDir": config::data_dir().to_string_lossy(),
            "artSetVersion": ART_SET_VERSION,
            "language": crate::lang::system_language(),
        })),
        "settings.get" => Ok(serde_json::to_value(settings())?),
        "settings.update" => {
            let mut current = settings();
            if let Some(patch) = args.get("patch") {
                merge_settings(&mut current, patch)?;
            }
            Ok(serde_json::to_value(store_settings(current)?)?)
        }
        "catalog.list" => Ok(serde_json::to_value(tiles())?),
        "catalog.refresh" => refresh(args),
        "assets.ensure" => ensure_assets(),
        // 启动时先读本地清单：不联网、不等待，图标 / 字标 / 大图直接上屏
        "assets.local" => local_assets(),
        "game.content" => content(args),
        "game.bannerImage" => banner_image(args),
        "shell.openLink" => open_link(args),
        "library.setPath" => set_path(args),
        "library.clearPath" => clear_path(args),
        "game.launch" => launch_game(args),
        "game.running" => {
            let key = string_arg(args, "key")?;
            let entry = entry(&key)?;
            Ok(json!({ "running": crate::process::is_process_running(entry.exe_name) }))
        }
        // 一次进程快照回答全部磁贴，避免前端轮询时打 8 次快照
        "game.runningAll" => {
            let names = crate::process::running_names();
            let mut map = serde_json::Map::with_capacity(catalog::ENTRIES.len());
            for entry in catalog::ENTRIES {
                let running = names.contains(&entry.exe_name.to_ascii_lowercase());
                map.insert(entry.key.to_string(), Value::Bool(running));
            }
            Ok(Value::Object(map))
        }
        "task.install" => start_install(args),
        "task.cancel" => cancel_task(args),
        "game.uninstall" => uninstall_game(args),
        "app.uninstall" => uninstall_app(),
        "cache.info" => cache_info(),
        "cache.clear" => cache_clear(),
        "task.list" => Ok(serde_json::to_value(state().tasks.list())?),
        "shell.reveal" => reveal(args),
        other => Err(CoreError::invalid(format!("未知命令: {other}"))),
    }
}

fn merge_settings(current: &mut Settings, patch: &Value) -> Result<()> {
    if let Some(root) = patch.get("installRoot") {
        current.install_root = root
            .as_str()
            .map(str::to_owned)
            .filter(|text| !text.trim().is_empty());
    }
    if let Some(value) = patch.get("concurrency").and_then(Value::as_u64) {
        current.concurrency = value as u32;
    }
    if let Some(value) = patch.get("downloadLimitKbps").and_then(Value::as_u64) {
        current.download_limit_kbps = value.min(u32::MAX as u64) as u32;
    }
    if let Some(value) = patch.get("lastTile").and_then(Value::as_str) {
        current.last_tile = Some(value.to_string());
    }
    if let Some(map) = patch.get("extraArgs").and_then(Value::as_object) {
        for (key, value) in map {
            match value.as_str() {
                Some(text) if !text.trim().is_empty() => {
                    current.extra_args.insert(key.clone(), text.to_string());
                }
                _ => {
                    current.extra_args.remove(key);
                }
            }
        }
    }
    Ok(())
}

fn string_arg(args: &Value, name: &str) -> Result<String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CoreError::invalid(format!("缺少参数 {name}")))
}

fn refresh(args: &Value) -> Result<Value> {
    let requested: Vec<&'static GameEntry> = match args.get("keys").and_then(Value::as_array) {
        Some(keys) => keys
            .iter()
            .filter_map(Value::as_str)
            .filter_map(catalog::find)
            .filter(|entry| entry.has_official_sync())
            .collect(),
        None => catalog::ENTRIES
            .iter()
            .filter(|entry| entry.has_official_sync())
            .collect(),
    };

    let failures: Mutex<Vec<Value>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for entry in requested {
            let failures = &failures;
            scope.spawn(move || {
                if let Err(err) = refresh_entry(entry) {
                    crate::log_line(&format!("刷新 {} 失败: {err}", entry.key));
                    if let Ok(mut list) = failures.lock() {
                        list.push(json!({ "key": entry.key, "message": err.message }));
                    }
                }
            });
        }
    });

    let mut list = tiles();
    // 把失败信息挂到对应磁贴上，前端可以在磁贴里显示「版本未知」
    if let Ok(failures) = failures.lock() {
        for failure in failures.iter() {
            let key = failure
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(tile) = list.iter_mut().find(|tile| tile.key == key) {
                tile.error = failure
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
        }
    }
    Ok(serde_json::to_value(list)?)
}

fn set_path(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let path = string_arg(args, "path")?;
    let entry = entry(&key)?;

    let directory = std::path::Path::new(&path);
    let state = install::validate_dir(entry, directory, "manual").ok_or_else(|| {
        CoreError::not_found(format!(
            "{} 里没有找到 {}",
            directory.display(),
            entry.exe_name
        ))
    })?;

    let mut settings = settings();
    settings.paths.insert(key.clone(), state.path.clone());
    store_settings(settings)?;
    Ok(json!({ "tile": tile(&key)? }))
}

fn clear_path(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let mut settings = settings();
    settings.paths.remove(&key);
    store_settings(settings)?;
    Ok(json!({ "tile": tile(&key)? }))
}

fn launch_game(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let entry = entry(&key)?;
    let settings = settings();
    let state = installed_state(entry, &settings)?;

    let extra = settings.extra_args.get(&key).cloned().unwrap_or_default();
    let options = LaunchOptions {
        args: shell_split(&extra),
        as_admin: args
            .get("asAdmin")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    launch::launch(entry, &state, &options)?;
    crate::log_line(&format!("启动 {}（{}）", entry.key, state.path));
    Ok(json!({ "running": true }))
}

/// 目标目录所在磁盘的可用空间（字节）。拿不到就返回 None，调用方不拦截。
#[cfg(windows)]
fn free_space_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_bytes_available: *mut u64,
            total_bytes: *mut u64,
            total_free_bytes: *mut u64,
        ) -> i32;
    }

    // 路径可能还不存在：向上找到第一个存在的目录再问
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return None;
        }
    }

    let mut wide: Vec<u16> = probe.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space_bytes(_path: &Path) -> Option<u64> {
    None
}

/// 装机前确认磁盘放得下（留 10% 余量）。拿不到可用空间时放行，不让探测能力决定能不能装。
fn ensure_disk_space(target: &Path, need: u64) -> Result<()> {
    let Some(free) = free_space_bytes(target) else {
        return Ok(());
    };
    let required = need.saturating_add(need / 10);
    if free < required {
        return Err(CoreError::new(
            "disk_space",
            format!(
                "磁盘空间不足：这次需要约 {:.1} GB，目标盘可用 {:.1} GB（已按 10% 余量估算），请清理空间或换一个安装目录。",
                required as f64 / 1_000_000_000.0,
                free as f64 / 1_000_000_000.0
            ),
        ));
    }
    Ok(())
}

/// 极简参数拆分：支持双引号包住带空格的参数
pub fn shell_split(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn start_install(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let entry = entry(&key)?;
    let settings = settings();
    let target = target_dir(entry, &settings)?;
    ensure_target_is_safe(entry, &target)?;

    let kind = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("install")
        .to_string();
    let concurrency = settings.concurrency as usize;
    // 0 = 不限；下载器内部按平均速率算差额睡眠
    let limit = task::new_limit(settings.download_limit_kbps);

    state().tasks.cancel_key(&key);

    // 有外部厂商清单的（目前是库洛）走文件级安装：清单自带每个文件的大小与 md5
    if entry.game == catalog::GameKind::Endfield {
        let latest = crate::hypergryph::fetch_latest(
            &state().agent,
            crate::hypergryph::ENDFIELD_APPCODE,
        )?;
        // 峰值占用 = 分卷缓存 + 解压后的文件（装完才删缓存）
        ensure_disk_space(
            &target,
            latest.total_size.saturating_add(latest.download_size()),
        )?;
        let version = latest.version.clone();
        let handle = state().tasks.create(&key, &kind);
        let task_id = handle.id;
        let manager = state().tasks.clone();
        let agent = state().agent.clone();
        let sink = sink();
        let target = target.clone();
        std::thread::Builder::new()
            .name(format!("hg-{key}"))
            .spawn(move || {
                task::run_hypergryph_install(
                    manager, handle, latest, target, agent, concurrency, limit, sink,
                )
            })
            .map_err(|err| CoreError::internal(format!("创建安装线程失败: {err}")))?;
        return Ok(json!({ "taskId": task_id, "version": version, "engine": "hypergryph" }));
    }

    if catalog::manifest_url(entry.game).is_some() {
        let official = crate::kuro::fetch_official_index(&state().agent)?;
        let plan = crate::kuro::KuroPlan {
            version: official.version.clone(),
            cdn: official.cdn.clone(),
            packs: official.default_bundle(),
        };
        // 整包动辄几十 GB：先把磁盘空间问清楚，别下到一半才失败
        ensure_disk_space(&target, plan.total_size())?;
        let version = plan.version.clone();
        let handle = state().tasks.create(&key, &kind);
        let task_id = handle.id;
        let manager = state().tasks.clone();
        let agent = state().agent.clone();
        let sink = sink();
        let target = target.clone();
        std::thread::Builder::new()
            .name(format!("kuro-{key}"))
            .spawn(move || {
                task::run_kuro_install(manager, handle, plan, target, agent, concurrency, limit, sink)
            })
            .map_err(|err| CoreError::internal(format!("创建安装线程失败: {err}")))?;
        return Ok(json!({ "taskId": task_id, "version": version, "engine": "kuro" }));
    }

    // 优先走 Sophon：只有它能装到官方当前版本。旧的分卷 zip 接口已经停更，
    // 留作兜底（比如 Sophon 服务临时不可用）。
    match sophon_plan(entry) {
        Ok(plan) => {
            let version = plan.tag.clone();
            let handle = state().tasks.create(&key, &kind);
            let task_id = handle.id;
            let manager = state().tasks.clone();
            let agent = state().agent.clone();
            let sink = sink();

            std::thread::Builder::new()
                .name(format!("sophon-{key}"))
                .spawn(move || {
                    task::run_sophon_install(manager, handle, plan, target, agent, concurrency, limit, sink)
                })
                .map_err(|err| CoreError::internal(format!("创建安装线程失败: {err}")))?;

            return Ok(json!({ "taskId": task_id, "version": version, "engine": "sophon" }));
        }
        Err(err) => {
            crate::log_line(&format!("{key} 的 Sophon 计划不可用，回退分卷包: {err}"));
        }
    }

    let cached = match cached_fresh(&key) {
        Some(cached) => cached,
        // 缓存过期：优先拉新清单，网络失败时退回旧缓存，至少还能续传
        None => match refresh_entry(entry) {
            Ok(cached) => cached,
            Err(err) => cached_for(&key).ok_or(err)?,
        },
    };

    let handle = state().tasks.create(&key, &kind);
    let plan = InstallPlan {
        key: key.clone(),
        kind: kind.clone(),
        version: cached.major.version.clone(),
        chunks: cached.major.chunks.clone(),
        target_dir: target,
        download_dir: config::download_dir(),
        concurrency,
    };
    let manager = state().tasks.clone();
    let agent = state().agent.clone();
    let sink = sink();
    let task_id = handle.id;

    std::thread::Builder::new()
        .name(format!("install-{key}"))
        .spawn(move || task::run_install(manager, handle, plan, agent, limit, sink))
        .map_err(|err| CoreError::internal(format!("创建安装线程失败: {err}")))?;

    Ok(json!({ "taskId": task_id, "version": cached.major.version, "engine": "legacy" }))
}

/// 用官方 Sophon 接口算出「装到最新版」的完整计划：分支 → build → manifest → 分块表。
///
/// 注意这条链路没有任何缓存：manifest 只有几 MB，每次现拉反而能保证拿到的是
/// 当前版本；分块本身才是大头。
fn sophon_plan(entry: &'static GameEntry) -> Result<crate::sophon::Plan> {
    let api = entry.region.api();
    let agent = state().agent.clone();
    let branch_url = api.branches_url(crate::lang::for_region(entry.region), entry.game_id);
    let branch = crate::sophon::fetch_branch(&agent, &branch_url, entry.key)?;
    let build = crate::sophon::fetch_build(&agent, api.sophon_build_url(), &branch, None)?;
    let meta = crate::sophon::pick_game_manifest(&build)?;
    let assets = crate::sophon::load_manifest(&agent, meta)?;
    Ok(crate::sophon::build_plan(
        &build.tag,
        &build.build_id,
        meta.chunk_download.clone(),
        assets,
    ))
}

/// 卸载一款游戏：删掉安装目录，并清掉「这条记录装在这里」的记忆。
fn uninstall_game(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let entry = entry(&key)?;
    let mut settings = settings();
    let target = target_dir(entry, &settings)?;
    // 只允许删已经确认属于这款游戏、且不是盘根 / 用户目录的位置
    ensure_target_is_safe(entry, &target)?;
    if !target.exists() {
        settings.paths.remove(&key);
        store_settings(settings)?;
        return Ok(json!({ "removed": false, "path": target.to_string_lossy() }));
    }

    // 官方卸载程序优先：厂商自己的清理逻辑比我们删目录干净（注册表、反作弊、存档）
    if let Some(uninstaller) = find_uninstaller(&target) {
        crate::launch::shell_execute(&uninstaller, &target.to_string_lossy(), &[], "runas")?;
        crate::log_line(&format!("已启动 {key} 的官方卸载程序: {}", uninstaller.display()));
        return Ok(json!({
            "removed": false,
            "via": "uninstaller",
            "path": uninstaller.to_string_lossy(),
        }));
    }
    state().tasks.cancel_key(&key);

    // 直接删；遇到只读/占用就先清属性，再交给 rmdir 兜底
    let mut failure = None;
    if let Err(err) = fs::remove_dir_all(&target) {
        crate::log_line(&format!("remove_dir_all 失败，改用 rmdir: {err}"));
        let script = format!("rmdir /s /q \"{}\"", target.display());
        let output = std::process::Command::new("cmd").args(["/c", &script]).output();
        match output {
            Ok(out) if out.status.success() => {}
            Ok(out) => failure = Some(String::from_utf8_lossy(&out.stderr).trim().to_string()),
            Err(err) => failure = Some(err.to_string()),
        }
    }

    let leftover = target.exists();
    if !leftover {
        settings.paths.remove(&key);
        store_settings(settings)?;
    }
    crate::log_line(&format!(
        "卸载 {key}: 目录 {}，剩余 {}",
        if leftover { "未删净" } else { "已删除" },
        target.display()
    ));
    Ok(json!({
        "removed": !leftover,
        "path": target.to_string_lossy(),
        "leftover": leftover,
        "failure": failure,
    }))
}

/// 找游戏自带的卸载程序（各家命名不一样，按常见名字挨个试）。
fn find_uninstaller(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    const NAMES: [&str; 6] = [
        "uninstall.exe",
        "Uninstall.exe",
        "unins000.exe",
        "uninst.exe",
        "Uninstaller.exe",
        "卸载.exe",
    ];
    // 先看根目录，再看一层子目录（有的游戏把卸载器放在 Binaries / launcher 下面）
    for name in NAMES {
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        for name in NAMES {
            let candidate = path.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 删除启动器：立刻清数据目录，并起一个延迟脚本删掉程序目录（本进程还占着文件）。
fn uninstall_app() -> Result<Value> {
    let data = config::data_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
    let _ = fs::remove_dir_all(&data);

    if let Some(dir) = exe_dir {
        // 等本进程退出后再删：先删 exe，再删整个程序目录；删不掉也不报错
        let exe = std::env::current_exe().unwrap_or_else(|_| dir.join("c2Lab.exe"));
        let script = format!(
            "timeout /t 2 /nobreak >nul & del /f /q \"{}\" & rmdir /s /q \"{}\"",
            exe.display(),
            dir.display()
        );
        let _ = std::process::Command::new("cmd")
            .args(["/c", &script])
            .spawn();
        crate::log_line(&format!("已请求删除启动器目录: {}", dir.display()));
    }
    Ok(json!({ "removed": true }))
}

/// 下载缓存（分卷/临时文件）的占用。设置里用它显示「缓存 12.3 GB」。
fn cache_info() -> Result<Value> {
    let dir = config::download_dir();
    let (bytes, files) = dir_usage(&dir);
    Ok(json!({
        "path": dir.to_string_lossy(),
        "bytes": bytes,
        "files": files,
    }))
}

/// 清空下载缓存。有任务在跑时拒绝——否则会把正在下的分卷删掉。
fn cache_clear() -> Result<Value> {
    if !state().tasks.list().is_empty() {
        return Err(CoreError::new(
            "task_running",
            "还有下载任务在跑，先取消再清理缓存",
        ));
    }
    let dir = config::download_dir();
    let (bytes, files) = clear_dir(&dir)?;
    crate::log_line(&format!(
        "清理下载缓存: {files} 个文件，释放 {bytes} 字节"
    ));
    Ok(json!({ "freedBytes": bytes, "files": files }))
}

/// 递归统计一个目录的 (字节数, 文件数)。
fn dir_usage(dir: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let (sub_bytes, sub_files) = dir_usage(&path);
            bytes += sub_bytes;
            files += sub_files;
        } else if let Ok(meta) = entry.metadata() {
            bytes += meta.len();
            files += 1;
        }
    }
    (bytes, files)
}

/// 删掉目录内容并保留目录本身；返回释放的 (字节数, 文件数)。
fn clear_dir(dir: &Path) -> Result<(u64, u64)> {
    let (bytes, files) = dir_usage(dir);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir_all(dir)?;
    Ok((bytes, files))
}

fn cancel_task(args: &Value) -> Result<Value> {
    if let Some(id) = args.get("taskId").and_then(Value::as_u64) {
        return Ok(json!({ "cancelled": state().tasks.cancel(id) }));
    }
    let key = string_arg(args, "key")?;
    state().tasks.cancel_key(&key);
    Ok(json!({ "cancelled": true }))
}

fn reveal(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let entry = entry(&key)?;
    let settings = settings();
    let state = installed_state(entry, &settings)?;

    std::process::Command::new("explorer.exe")
        .arg(&state.path)
        .spawn()
        .map_err(|err| CoreError::io(format!("打开目录失败: {err}")))?;
    Ok(json!({ "opened": state.path }))
}

/// 用系统默认浏览器打开官方活动 / 公告页。只接受 http(s)，避免执行任意协议。
fn open_link(args: &Value) -> Result<Value> {
    let url = string_arg(args, "url")?;
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(CoreError::invalid("只允许 http(s) 链接"));
    }
    std::process::Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn()
        .map_err(|err| CoreError::io(format!("打开链接失败: {err}")))?;
    Ok(json!({ "opened": url }))
}

fn content_cache(key: &str) -> Option<CachedContent> {
    state()
        .contents
        .lock()
        .ok()
        .and_then(|cache| cache.get(key).cloned())
}

/// 官方首页内容。15 分钟内存缓存；失败时回退旧缓存，避免网络抖动导致界面空白。
/// 外部厂商条目的「内容」：鸣潮接了官方资讯与主视觉，其余条目给空内容。
fn external_content(key: &str, entry: &'static GameEntry, force: bool) -> Result<Value> {
    if !force {
        if let Some(cached) = content_cache(key) {
            if now_epoch().saturating_sub(cached.fetched_at) < CACHE_TTL_SECS {
                return Ok(serde_json::to_value(&cached.value)?);
            }
        }
    }

    let mut content = api::GameContent::default();
    if entry.game == catalog::GameKind::Endfield {
        match crate::hypergryph::fetch_content(
            &state().agent,
            crate::hypergryph::ENDFIELD_APPCODE,
        ) {
            Ok(official) => {
                content.banners = official
                    .banners
                    .into_iter()
                    .map(|banner| api::ContentBanner {
                        image_url: banner.url,
                        link: banner.link,
                    })
                    .collect();
                content.posts = official
                    .posts
                    .into_iter()
                    .map(|post| api::ContentPost {
                        kind: post.kind.to_string(),
                        title: post.title,
                        link: post.link,
                        date: post.date,
                    })
                    .collect();
            }
            Err(err) => crate::log_line(&format!("{key} 拉取官方资讯失败: {err}")),
        }
    } else if entry.game == catalog::GameKind::WutheringWaves {
        match crate::kuro::fetch_official(&state().agent) {
            Ok(official) => {
                // 官方首页的 slideshow 才是轮播；背景图只用作大图
                content.banners = official
                    .banners
                    .into_iter()
                    .map(|banner| api::ContentBanner {
                        image_url: banner.image_url,
                        link: banner.link,
                    })
                    .collect();
                content.posts = official
                    .posts
                    .into_iter()
                    .map(|post| api::ContentPost {
                        kind: post.kind.to_string(),
                        title: post.title,
                        link: post.url,
                        date: post.date,
                    })
                    .collect();
            }
            Err(err) => crate::log_line(&format!("{key} 拉取官方资讯失败: {err}")),
        }
    }

    if let Ok(mut cache) = state().contents.lock() {
        cache.insert(
            key.to_string(),
            CachedContent {
                value: content.clone(),
                fetched_at: now_epoch(),
            },
        );
    }
    Ok(serde_json::to_value(&content)?)
}

fn content(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    let entry = entry(&key)?;
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);

    // 外部厂商条目没有 HoYoPlay 的活动/资讯接口，走各家自己的官方资源；没有就给空。
    if !entry.syncs_with_hoyoplay() {
        return external_content(&key, entry, force);
    }

    if !force {
        if let Some(cached) = content_cache(&key) {
            if now_epoch().saturating_sub(cached.fetched_at) < CACHE_TTL_SECS {
                return Ok(serde_json::to_value(&cached.value)?);
            }
        }
    }

    match api::fetch_content(&state().http, entry.region, entry.game_id) {
        Ok(value) => {
            if let Ok(mut cache) = state().contents.lock() {
                cache.insert(
                    key.clone(),
                    CachedContent {
                        value: value.clone(),
                        fetched_at: now_epoch(),
                    },
                );
            }
            Ok(serde_json::to_value(&value)?)
        }
        Err(err) => match content_cache(&key) {
            Some(cached) => Ok(serde_json::to_value(&cached.value)?),
            None => Err(err),
        },
    }
}

/// 走外部厂商清单：取官方启动器的最新版本与下载体积。
fn refresh_manifest(entry: &'static GameEntry) -> Result<CachedPackages> {
    let (version, total) = match entry.game {
        catalog::GameKind::Endfield => {
            let latest = crate::hypergryph::fetch_latest(
                &state().agent,
                crate::hypergryph::ENDFIELD_APPCODE,
            )?;
            (latest.version.clone(), latest.download_size())
        }
        _ => {
            let official = crate::kuro::fetch_official_index(&state().agent)?;
            let packs = official.default_bundle();
            let total: u64 = packs.iter().map(|pack| pack.size).sum();
            (official.version.clone(), total)
        }
    };
    let cached = CachedPackages {
        major: MajorPackages {
            version: version.clone(),
            chunks: Vec::new(),
            total_size: total,
            audio: Vec::new(),
            res_list_url: None,
        },
        fetched_at: now_epoch(),
        latest_tag: Some(version),
        pre_download_tag: None,
        sophon_size: Some(total),
        download_supported: true,
    };
    if let Ok(mut cache) = state().packages.lock() {
        cache.insert(entry.key.to_string(), cached.clone());
    }
    Ok(cached)
}

/// 把官方图片存到本地缓存，前端用文件路径加载，不必跨 FFI 传字节流。
///
/// 先写 `.part` 再改名：启动时本地缓存会被当作可信来源直接显示，
/// 写了一半的图绝不能以最终文件名留在磁盘上。
fn materialize_image(agent: &ureq::Agent, url: &str, dir: &Path, name: &str) -> Result<PathBuf> {
    let body = agent
        .get(url)
        .call()
        .map_err(|err| CoreError::network(format!("拉取图片失败: {err}")))?
        .into_reader();
    fs::create_dir_all(dir)?;
    let mut bytes = Vec::new();
    body.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| CoreError::io(format!("读取图片失败: {err}")))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(CoreError::new("too_large", "图片超过大小上限"));
    }
    let path = dir.join(name);
    let tmp = dir.join(format!("{name}.part"));
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, &path).map_err(|err| CoreError::io(format!("写入图片缓存失败: {err}")))?;
    Ok(path)
}

/// 同一张图只下一次：文件名带 URL 的 MD5，官方换图会自然落到新文件。
fn cache_image(
    agent: &ureq::Agent,
    url: &str,
    dir: &Path,
    key: &str,
    extension: &str,
) -> Result<PathBuf> {
    let digest = md5::Md5::digest(url.as_bytes());
    let name = format!("{key}-{digest:x}.{extension}");
    let path = dir.join(&name);
    if path.is_file() {
        return Ok(path);
    }
    materialize_image(agent, url, dir, &name)
}

/// 本地素材清单：`%LOCALAPPDATA%\c2Lab\cache\assets.json`。
///
/// [`local_assets`] 启动时直接读它，不联网就能把图标 / 字标 / 大图铺上；
/// [`ensure_assets`] 联网刷新成功后重写它。没有清单的老机器（v0.16.1 及以前）
/// 由 [`scan_assets`] 从缓存目录的文件名反推。
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AssetsManifest {
    language: String,
    logos: BTreeMap<String, String>,
    backgrounds: BTreeMap<String, String>,
    icons: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    synced_at: u64,
}

fn assets_manifest_path(cache: &Path) -> PathBuf {
    cache.join("assets.json")
}

fn read_assets_manifest(cache: &Path) -> Option<AssetsManifest> {
    let text = fs::read_to_string(assets_manifest_path(cache)).ok()?;
    serde_json::from_str(&text).ok()
}

/// 原子写清单：与 `config::save` 同一套「写 .tmp → rename」约定。
fn write_assets_manifest(cache: &Path, manifest: &AssetsManifest) -> Result<()> {
    fs::create_dir_all(cache)?;
    let text = serde_json::to_string_pretty(manifest)?;
    let tmp = cache.join("assets.json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, assets_manifest_path(cache))
        .map_err(|err| CoreError::io(format!("写入素材清单失败: {err}")))
}

/// 清单里的路径可能被用户清缓存删掉：只保留文件还在的条目。
fn retain_existing(map: BTreeMap<String, String>) -> BTreeMap<String, String> {
    map.into_iter()
        .filter(|(_, path)| Path::new(path).is_file())
        .collect()
}

/// 从缓存目录反推素材，返回 (logos, backgrounds, icons)。
fn scan_assets(
    cache: &Path,
) -> (
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
) {
    (
        scan_asset_dir(&cache.join("logos")),
        scan_asset_dir(&cache.join("backgrounds")),
        scan_asset_dir(&cache.join("icons")),
    )
}

/// 文件名是 `{catalog key}-{urlMd5}.{ext}`；同一 key 有多个版本时取文件时间最新的那张。
fn scan_asset_dir(dir: &Path) -> BTreeMap<String, String> {
    let mut newest: BTreeMap<String, (SystemTime, String)> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeMap::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some((key, rest)) = name.rsplit_once('-') else {
            continue;
        };
        let Some((digest, extension)) = rest.rsplit_once('.') else {
            continue;
        };
        // 只认我们自己写出来的命名，避免把别的文件当素材
        if catalog::find(key).is_none()
            || digest.len() != 32
            || !digest.chars().all(|char| char.is_ascii_hexdigit())
            || extension.is_empty()
        {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(UNIX_EPOCH);
        let path_text = path.to_string_lossy().into_owned();
        match newest.get(key) {
            Some((best, _)) if *best >= modified => {}
            _ => {
                newest.insert(key.to_string(), (modified, path_text));
            }
        }
    }
    newest
        .into_iter()
        .map(|(key, (_, path))| (key, path))
        .collect()
}

fn fill_gaps(target: &mut BTreeMap<String, String>, extra: BTreeMap<String, String>) {
    for (key, path) in extra {
        target.entry(key).or_insert(path);
    }
}

/// 本地已有素材：清单为准，文件缺失或清单缺条目时用缓存目录补齐。
fn local_asset_maps(
    cache: &Path,
    manifest: Option<&AssetsManifest>,
) -> (
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
) {
    let Some(found) = manifest else {
        return scan_assets(cache);
    };
    let mut logos = retain_existing(found.logos.clone());
    let mut backgrounds = retain_existing(found.backgrounds.clone());
    let mut icons = retain_existing(found.icons.clone());
    let (scan_logos, scan_backgrounds, scan_icons) = scan_assets(cache);
    fill_gaps(&mut logos, scan_logos);
    fill_gaps(&mut backgrounds, scan_backgrounds);
    fill_gaps(&mut icons, scan_icons);
    (logos, backgrounds, icons)
}

/// 本地素材，纯磁盘读取、不联网。
fn local_assets_in(cache: &Path) -> Value {
    let manifest = read_assets_manifest(cache);
    let (logos, backgrounds, icons) = local_asset_maps(cache, manifest.as_ref());
    let language = manifest
        .as_ref()
        .map(|found| found.language.clone())
        .filter(|language| !language.is_empty())
        .unwrap_or_else(|| crate::lang::system_language().to_string());
    let names = manifest
        .as_ref()
        .map(|found| found.names.clone())
        .unwrap_or_default();
    let synced_at = manifest.map(|found| found.synced_at).unwrap_or(0);
    json!({
        "language": language,
        "logos": logos,
        "backgrounds": backgrounds,
        "icons": icons,
        "names": names,
        "failures": [],
        "syncedAt": synced_at,
        "source": "cache",
    })
}

/// `assets.local`：把本地缓存里的素材清单直接交给前端，启动时不等网络。
fn local_assets() -> Result<Value> {
    Ok(local_assets_in(&config::cache_dir()))
}

/// 按当前界面语言同步官方游戏 LOGO、方形图标与主视觉，并把结果写成一份本地清单。
///
/// `getGames` 的 `display.logo` 是带语言的字标：中文环境拿到「原神」，英文环境拿到
/// 「GENSHIN IMPACT」。文件名带 URL 的 MD5，换语言或官方换图都会自然落到新文件，
/// 旧缓存不会被串用。**以本地已有素材为底**：某个区服或某张图拉取失败时保留旧文件，
/// 启动时前端也能靠 [`local_assets`] 不联网直接显示。
fn ensure_assets() -> Result<Value> {
    let cache = config::cache_dir();
    let logo_dir = cache.join("logos");
    let hero_dir = cache.join("backgrounds");
    let icon_dir = cache.join("icons");
    let previous = read_assets_manifest(&cache);
    let (mut logos, mut backgrounds, mut icons) = local_asset_maps(&cache, previous.as_ref());
    let mut names = previous
        .as_ref()
        .map(|found| found.names.clone())
        .unwrap_or_default();
    let mut failures = Vec::new();

    for region in [Region::Cn, Region::Global] {
        let language = crate::lang::for_region(region);
        let games = match api::fetch_games(&state().http, region) {
            Ok(list) => list,
            Err(err) => {
                crate::log_line(&format!("同步 {language} 游戏展示信息失败: {err}"));
                failures.push(json!({ "region": region, "message": err.message }));
                continue;
            }
        };
        for game in games {
            if catalog::find(&game.key).is_none() {
                continue; // 接口里还有未接入启动器的游戏
            }
            if !game.name.is_empty() {
                names.insert(game.key.clone(), game.name.clone());
            }
            if let Some(url) = &game.logo {
                match cache_image(&state().agent, url, &logo_dir, &game.key, image_extension(url)) {
                    Ok(path) => {
                        logos.insert(game.key.clone(), path.to_string_lossy().into_owned());
                    }
                    Err(err) => {
                        crate::log_line(&format!("下载 {} LOGO 失败，继续用本地缓存: {err}", game.key));
                    }
                }
            }
            if let Some(url) = &game.icon {
                match cache_image(&state().agent, url, &icon_dir, &game.key, image_extension(url)) {
                    Ok(path) => {
                        icons.insert(game.key.clone(), path.to_string_lossy().into_owned());
                    }
                    Err(err) => {
                        crate::log_line(&format!("下载 {} 图标失败，继续用本地缓存: {err}", game.key));
                    }
                }
            }
            if let Some(url) = &game.background {
                match cache_image(&state().agent, url, &hero_dir, &game.key, image_extension(url)) {
                    Ok(path) => {
                        backgrounds.insert(game.key.clone(), path.to_string_lossy().into_owned());
                    }
                    Err(err) => {
                        crate::log_line(&format!("下载 {} 主视觉失败，继续用本地缓存: {err}", game.key));
                    }
                }
            }
        }
    }

    // 非米哈游条目：没有 HoYoPlay 接口，素材只能按目录里的固定地址取。
    // 地址还空着的（还没找到稳定 CDN）直接跳过，前端会退回文字标题，不会整块消失。
    for entry in catalog::ENTRIES
        .iter()
        .filter(|entry| !entry.syncs_with_hoyoplay())
    {
        names.insert(
            entry.key.to_string(),
            entry
                .localized_name(crate::lang::for_region(entry.region))
                .to_string(),
        );
        let Some(assets) = entry.game.assets() else {
            continue;
        };
        // 库洛的主视觉由启动器下发（背景 JSON 里带首帧图），地址跟着版本走：
        // 现取现用，取不到就沿用上一次缓存下来的那张。
        let dynamic_hero = if entry.game == catalog::GameKind::Endfield {
            match crate::hypergryph::fetch_content(
                &state().agent,
                crate::hypergryph::ENDFIELD_APPCODE,
            ) {
                Ok(content) => content.hero,
                Err(err) => {
                    crate::log_line(&format!("{} 主视觉接口不可用: {err}", entry.key));
                    None
                }
            }
        } else if entry.game == catalog::GameKind::WutheringWaves {
            match crate::kuro::fetch_hero(&state().agent) {
                Ok(url) => url,
                Err(err) => {
                    crate::log_line(&format!("{} 主视觉接口不可用: {err}", entry.key));
                    None
                }
            }
        } else {
            None
        };
        let hero_url = dynamic_hero.as_deref().unwrap_or(assets.background);
        for (url, dir, map) in [
            (assets.logo, &logo_dir, &mut logos),
            (assets.icon, &icon_dir, &mut icons),
            (hero_url, &hero_dir, &mut backgrounds),
        ] {
            if url.is_empty() {
                continue;
            }
            match cache_image(&state().agent, url, dir, entry.key, image_extension(url)) {
                Ok(path) => {
                    map.insert(entry.key.to_string(), path.to_string_lossy().into_owned());
                }
                Err(err) => crate::log_line(&format!("下载 {} 素材失败: {err}", entry.key)),
            }
        }
    }

    let manifest = AssetsManifest {
        language: crate::lang::system_language().to_string(),
        logos,
        backgrounds,
        icons,
        names,
        synced_at: now_epoch(),
    };
    // 清单写失败只影响下次启动的「秒开」，本次仍把路径返回给前端
    if let Err(err) = write_assets_manifest(&cache, &manifest) {
        crate::log_line(&format!("写入素材清单失败: {err}"));
    }
    Ok(json!({
        "language": manifest.language,
        "logos": manifest.logos,
        "backgrounds": manifest.backgrounds,
        "icons": manifest.icons,
        "names": manifest.names,
        "failures": failures,
        "syncedAt": manifest.synced_at,
    }))
}

/// 官方主视觉是 webp / png / jpg 混发，扩展名只用于落盘，前端按内容解码。
fn image_extension(url: &str) -> &'static str {
    let path = url.split('?').next().unwrap_or(url);
    if path.ends_with(".webp") {
        "webp"
    } else if path.ends_with(".png") {
        "png"
    } else {
        "jpg"
    }
}

/// 拉一张轮播图到本地缓存。官方图是 png / jpg / webp 混合，webp 由前端自行处理。
fn banner_image(args: &Value) -> Result<Value> {
    let key = string_arg(args, "key")?;
    entry(&key)?;
    let url = string_arg(args, "url")?;
    let index = args.get("index").and_then(Value::as_u64).unwrap_or(0);
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(CoreError::invalid("图片地址必须是 http(s)"));
    }
    let extension = if url.contains(".webp") {
        "webp"
    } else if url.contains(".png") {
        "png"
    } else {
        "jpg"
    };
    let digest = md5::Md5::digest(url.as_bytes());
    let path = config::cache_dir()
        .join("banners")
        .join(&key)
        .join(format!("{index:02}-{digest:x}.{extension}"));
    // URL 参与文件名：官方换活动图后不会命中旧序号的缓存。
    if path.is_file() {
        return Ok(json!({ "path": path.to_string_lossy() }));
    }
    let path = materialize_image(
        &state().agent,
        &url,
        path.parent()
            .ok_or_else(|| CoreError::invalid("无效的图片缓存路径"))?,
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| CoreError::invalid("无效的图片缓存文件名"))?,
    )?;
    Ok(json!({ "path": path.to_string_lossy() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_split_respects_quotes() {
        assert_eq!(
            shell_split("-window-mode exclusive"),
            vec!["-window-mode", "exclusive"]
        );
        assert_eq!(
            shell_split("-logFile \"D:\\my logs\\a.log\""),
            vec!["-logFile", "D:\\my logs\\a.log"]
        );
        assert!(shell_split("   ").is_empty());
    }

    #[test]
    fn unknown_command_is_rejected() {
        let error = dispatch("nope", &json!({})).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
    }

    #[test]
    #[ignore = "需要访问官方接口；仅用于本机联调"]
    fn live_assets_resolve_language_matched_logos() {
        let value = ensure_assets().unwrap();
        let logos = value["logos"].as_object().unwrap();
        let backgrounds = value["backgrounds"].as_object().unwrap();
        let icons = value["icons"].as_object().unwrap();
        println!(
            "language={} logos={} backgrounds={} icons={} failures={}",
            value["language"],
            logos.len(),
            backgrounds.len(),
            icons.len(),
            value["failures"]
        );
        assert!(logos.len() >= 4, "{value}");
        for (key, path) in logos {
            let path = path.as_str().unwrap();
            assert!(std::path::Path::new(path).is_file(), "{key} -> {path}");
        }
        assert!(icons.len() >= 4, "{value}");
        for (key, path) in icons {
            let path = path.as_str().unwrap();
            assert!(std::path::Path::new(path).is_file(), "{key} -> {path}");
        }
        assert!(backgrounds.len() >= 4, "{value}");
        for (key, path) in backgrounds {
            let path = path.as_str().unwrap();
            assert!(std::path::Path::new(path).is_file(), "{key} -> {path}");
        }
    }

    /// 联调：确认「官方最新版本 / 可下载版本 / 体积」都来自 Sophon。
    #[test]
    #[ignore = "需要访问官方接口；仅用于本机联调"]
    fn live_sophon_versions_land_on_tiles() {
        for entry in catalog::ENTRIES {
            let _ = refresh_entry(entry);
        }

        for tile in tiles() {
            println!(
                "{} local={:?} latest={:?} download={:?} size={} upd={} applicable={}",
                tile.key,
                tile.local_version,
                tile.latest_version,
                tile.download_version,
                tile.package_size,
                tile.update_available,
                tile.update_applicable
            );
        }

        let zzz = tiles().into_iter().find(|tile| tile.key == "nap_cn").unwrap();
        assert!(zzz.latest_version.is_some(), "应该拿到官方最新版本");
        assert_eq!(zzz.latest_version, zzz.download_version, "Sophon 下两者同源");
        assert!(zzz.package_size > 10_000_000_000, "体积应来自 Sophon 清单");
    }

    #[test]
    fn cache_usage_and_clear_work_on_a_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("downloads");
        fs::create_dir_all(root.join("wuwa_cn")).unwrap();
        fs::write(root.join("wuwa_cn").join("a.bin"), vec![0u8; 1024]).unwrap();
        fs::write(root.join("wuwa_cn").join("b.bin"), vec![0u8; 512]).unwrap();
        fs::write(root.join("top.part"), vec![0u8; 64]).unwrap();

        let (bytes, files) = dir_usage(&root);
        assert_eq!(files, 3);
        assert_eq!(bytes, 1024 + 512 + 64);

        let (freed, cleared) = clear_dir(&root).unwrap();
        assert_eq!((freed, cleared), (bytes, files));
        assert!(root.is_dir(), "目录本身要留着");
        assert_eq!(dir_usage(&root), (0, 0));
    }

    #[test]
    fn cache_usage_on_missing_dir_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(dir_usage(&dir.path().join("nope")), (0, 0));
    }

    #[test]
    fn disk_space_guard_rejects_impossible_sizes_and_allows_zero() {
        let dir = tempfile::tempdir().unwrap();
        // 0 字节永远放得下
        assert!(ensure_disk_space(dir.path(), 0).is_ok());
        // 把需要的空间放大到 2^63 量级：任何真实磁盘都不够
        let err = ensure_disk_space(dir.path(), u64::MAX / 2).unwrap_err();
        assert_eq!(err.code, "disk_space");
        assert!(err.message.contains("磁盘空间不足"), "{}", err.message);
    }

    #[test]
    fn disk_space_guard_probes_nearest_existing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a").join("b").join("c");
        // 目标目录还不存在也能问到所在盘的空间（拿不到时也只放行）
        assert!(ensure_disk_space(&missing, 0).is_ok());
    }

    #[test]
    fn every_catalog_entry_maps_to_a_tile() {        let list = tiles();
        assert_eq!(list.len(), 12);
        assert!(list.iter().all(|tile| !tile.name.is_empty()));
    }

    #[test]
    fn accent_colors_are_hex() {        for game in [
            GameKind::Genshin,
            GameKind::StarRail,
            GameKind::Zzz,
            GameKind::Hi3,
            GameKind::PetitPlanet,
            GameKind::WutheringWaves,
            GameKind::Endfield,
            GameKind::Nte,
        ] {
            let color = accent_for(game);
            assert!(color.starts_with('#') && color.len() == 7, "{color}");
        }
    }

    #[test]
    fn missing_install_root_blocks_install() {
        let settings = Settings::default();
        let entry = catalog::find("hk4e_cn").unwrap();
        let error = target_dir(entry, &settings).unwrap_err();
        assert_eq!(error.code, "install_root_required");
    }

    #[test]
    fn target_dir_uses_settings_root() {
        let mut settings = Settings::default();
        settings.install_root = Some(r"D:\Games".into());
        let entry = catalog::find("hkrpg_cn").unwrap();
        let target = target_dir(entry, &settings).unwrap();
        // 星铁的 exe 在 "Star Rail\Game" 下，安装目标必须落到同一层
        assert_eq!(target, std::path::PathBuf::from(r"D:\Games\Star Rail\Game"));
    }

    fn write_asset(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn local_assets_reads_manifest_and_drops_missing_files() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path();
        let icon = write_asset(
            &cache.join("icons"),
            "hk4e_cn-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d.png",
            b"png",
        );
        let missing = cache
            .join("icons")
            .join("nap_cn-deadbeefdeadbeefdeadbeefdeadbeef.png");
        let manifest = AssetsManifest {
            language: "zh-cn".into(),
            icons: BTreeMap::from([
                ("hk4e_cn".to_string(), icon.to_string_lossy().into_owned()),
                ("nap_cn".to_string(), missing.to_string_lossy().into_owned()),
            ]),
            names: BTreeMap::from([("hk4e_cn".to_string(), "原神".to_string())]),
            synced_at: 42,
            ..AssetsManifest::default()
        };
        write_assets_manifest(cache, &manifest).unwrap();

        let value = local_assets_in(cache);
        assert_eq!(value["language"], "zh-cn");
        assert_eq!(value["syncedAt"], 42);
        assert_eq!(value["source"], "cache");
        let icons = value["icons"].as_object().unwrap();
        assert_eq!(icons.len(), 1, "{value}");
        assert!(icons.contains_key("hk4e_cn"), "{value}");
        assert_eq!(value["names"]["hk4e_cn"], "原神");
        // 清单是原子写的：不能留下 .tmp
        assert!(!cache.join("assets.json.tmp").exists());
    }

    #[test]
    fn local_assets_scans_cache_without_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path();
        write_asset(
            &cache.join("icons"),
            "hk4e_cn-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d.png",
            b"png",
        );
        write_asset(
            &cache.join("logos"),
            "hkrpg_global-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d.png",
            b"png",
        );
        write_asset(
            &cache.join("backgrounds"),
            "nap_cn-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d.webp",
            b"webp",
        );
        // 不是 `{catalog key}-{32 位十六进制}.{扩展名}` 的文件不能被当成素材
        write_asset(
            &cache.join("icons"),
            "2026-12-02-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d.png",
            b"png",
        );
        write_asset(&cache.join("icons"), "hk4e_cn.png", b"png");

        let value = local_assets_in(cache);
        assert!(value["icons"].get("hk4e_cn").is_some(), "{value}");
        assert!(value["logos"].get("hkrpg_global").is_some(), "{value}");
        assert!(value["backgrounds"].get("nap_cn").is_some(), "{value}");
        assert_eq!(value["icons"].as_object().unwrap().len(), 1, "{value}");
    }

    #[test]
    fn local_assets_scan_prefers_newest_version() {
        let temp = tempfile::tempdir().unwrap();
        let icons = temp.path().join("icons");
        let old = write_asset(
            &icons,
            "hk4e_cn-11111111111111111111111111111111.png",
            b"old",
        );
        let new = write_asset(
            &icons,
            "hk4e_cn-22222222222222222222222222222222.png",
            b"new",
        );
        // 官方换图后同一 key 会留下多个 MD5 版本：显示时必须取最新落盘的那张
        let past = SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&new)
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();

        let value = local_assets_in(temp.path());
        let expected = new.to_string_lossy().into_owned();
        assert_eq!(
            value["icons"]["hk4e_cn"].as_str(),
            Some(expected.as_str()),
            "{value}"
        );
    }
}
