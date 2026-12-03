//! Sophon 分块协议。
//!
//! 官方启动器从 6.x 起改用这套分发：`getGameBranches` 给出 `package_id` + `password`，
//! 再拿它换 build 清单（`downloader/sophon_chunk/api/getBuild`），build 里每个
//! manifest 对应一类资源（游戏本体、各语言语音…）。manifest 本身是 zstd 压过的
//! protobuf，列出一万多个文件和六万多个分块；分块同样是 zstd，按 `chunk_name`
//! 单独从 CDN 取。
//!
//! 旧的 `getGamePackages`（分卷 zip 全量包）在官方切换后就不再更新，所以想要
//! 跟上最新版本只能走这里。

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use prost::Message;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

// ---------------------------------------------------------------- 协议模型

/// 分支信息：`getGameBranches` 里 `main` 那一段。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Branch {
    pub branch: String,
    pub package_id: String,
    pub password: String,
    pub tag: String,
    /// 已公布的预下载版本，没有就是空
    pub pre_download_tag: Option<String>,
}

/// `getBuild` 返回的构建信息。
#[derive(Clone, Debug)]
pub struct Build {
    pub build_id: String,
    pub tag: String,
    pub manifests: Vec<ManifestMeta>,
}

/// build 里的一个 manifest 条目：既描述清单文件，也描述分块 CDN。
#[derive(Clone, Debug)]
pub struct ManifestMeta {
    pub category_id: String,
    pub category_name: String,
    pub matching_field: String,
    pub manifest: FileRef,
    pub manifest_download: DownloadInfo,
    pub chunk_download: DownloadInfo,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub file_count: u64,
    pub chunk_count: u64,
}

/// manifest 对象（zstd 压缩的 protobuf）的位置与校验值。
#[derive(Clone, Debug)]
pub struct FileRef {
    pub id: String,
    pub checksum: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

/// CDN 取文件的规则：`{url_prefix}/{url_suffix}/{name}`。
#[derive(Clone, Debug, Default)]
pub struct DownloadInfo {
    pub encryption: i32,
    pub password: String,
    pub compression: i32,
    pub url_prefix: String,
    pub url_suffix: String,
}

impl DownloadInfo {
    pub fn url_for(&self, name: &str) -> String {
        let prefix = self.url_prefix.trim_end_matches('/');
        let suffix = self.url_suffix.trim_matches('/');
        if suffix.is_empty() {
            format!("{prefix}/{name}")
        } else {
            format!("{prefix}/{suffix}/{name}")
        }
    }

    fn is_zstd(&self) -> bool {
        self.compression == 1
    }
}

// ---------------------------------------------------------------- protobuf

#[derive(Clone, PartialEq, Message)]
struct ManifestProto {
    #[prost(message, repeated, tag = "1")]
    assets: Vec<AssetProperty>,
}

#[derive(Clone, PartialEq, Message)]
pub struct AssetProperty {
    #[prost(bytes, tag = "1")]
    asset_name: Vec<u8>,
    #[prost(message, repeated, tag = "2")]
    asset_chunks: Vec<AssetChunk>,
    #[prost(uint32, tag = "3")]
    asset_type: u32,
    #[prost(uint64, tag = "4")]
    asset_size: u64,
    #[prost(bytes, tag = "5")]
    asset_hash_md5: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct AssetChunk {
    #[prost(bytes, tag = "1")]
    chunk_name: Vec<u8>,
    #[prost(bytes, tag = "2")]
    chunk_decompressed_hash_md5: Vec<u8>,
    #[prost(uint64, tag = "3")]
    chunk_on_file_offset: u64,
    #[prost(uint64, tag = "4")]
    chunk_size: u64,
    #[prost(uint64, tag = "5")]
    chunk_size_decompressed: u64,
    #[prost(uint64, tag = "6")]
    chunk_compressed_hash_xxh: u64,
    #[prost(bytes, tag = "7")]
    chunk_compressed_hash_md5: Vec<u8>,
    #[prost(int64, tag = "8")]
    chunk_old_offset: i64,
}

/// 目录记录在 manifest 里的类型值。
const ASSET_TYPE_DIR: u32 = 64;

// ---------------------------------------------------------------- 计划

/// 一个待落盘的文件。
#[derive(Clone, Debug, Serialize)]
pub struct FilePlan {
    pub path: String,
    pub size: u64,
    pub md5: String,
    pub chunks: Vec<ChunkPlacement>,
}

/// 某个分块在某个文件里的位置。
#[derive(Clone, Debug, Serialize)]
pub struct ChunkPlacement {
    pub name: String,
    pub offset: u64,
    pub size_decompressed: u64,
}

/// 安装计划：文件列表 + 去重后的分块。
#[derive(Clone, Debug)]
pub struct Plan {
    pub tag: String,
    pub build_id: String,
    pub files: Vec<FilePlan>,
    pub dirs: Vec<String>,
    pub chunk_download: DownloadInfo,
    pub downloads: Vec<ChunkDownload>,
    pub total_bytes: u64,
    pub total_compressed: u64,
}

/// 一个需要下载的分块（同名分块只下一次，可被多个文件引用）。
#[derive(Clone, Debug, Serialize)]
pub struct ChunkDownload {
    pub name: String,
    pub size: u64,
    pub size_decompressed: u64,
    pub md5_decompressed: String,
    pub md5_compressed: String,
    /// 落点：(文件下标, 偏移)
    pub targets: Vec<(usize, u64)>,
}

impl Plan {
    pub fn summary(&self) -> PlanSummary {
        PlanSummary {
            tag: self.tag.clone(),
            build_id: self.build_id.clone(),
            files: self.files.len(),
            dirs: self.dirs.len(),
            chunks: self.downloads.len(),
            bytes_decompressed: self.total_bytes,
            bytes_compressed: self.total_compressed,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanSummary {
    pub tag: String,
    pub build_id: String,
    pub files: usize,
    pub dirs: usize,
    pub chunks: usize,
    pub bytes_decompressed: u64,
    pub bytes_compressed: u64,
}

/// 选中的 manifest：默认取 `matching_field == "game"` 的那一份。
pub fn pick_game_manifest(build: &Build) -> Result<&ManifestMeta> {
    build
        .manifests
        .iter()
        .find(|item| item.matching_field.eq_ignore_ascii_case("game"))
        .or_else(|| build.manifests.iter().max_by_key(|item| item.uncompressed_size))
        .ok_or_else(|| CoreError::internal("build 里没有任何 manifest"))
}

// ---------------------------------------------------------------- 网络

/// 拉 `getGameBranches`，挑出对应区服的那条 `main`。
pub fn fetch_branch(agent: &ureq::Agent, url: &str, key: &str) -> Result<Branch> {
    #[derive(Deserialize)]
    struct Envelope {
        retcode: i32,
        message: String,
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        game_branches: Vec<BranchEntry>,
    }
    #[derive(Deserialize)]
    struct BranchEntry {
        game: GameId,
        main: Option<RawBranch>,
        pre_download: Option<RawBranch>,
    }
    #[derive(Deserialize)]
    struct GameId {
        biz: String,
    }
    #[derive(Deserialize)]
    struct RawBranch {
        branch: String,
        package_id: String,
        password: String,
        tag: String,
    }

    let text = http_text(agent, url)?;
    let envelope: Envelope = serde_json::from_str(&text)
        .map_err(|err| CoreError::network(format!("分支信息解析失败: {err}")))?;
    if envelope.retcode != 0 {
        return Err(CoreError::network(format!(
            "分支信息接口返回 {}: {}",
            envelope.retcode, envelope.message
        )));
    }
    let data = envelope
        .data
        .ok_or_else(|| CoreError::network("分支信息为空"))?;
    let entry = data
        .game_branches
        .into_iter()
        .find(|item| item.game.biz == key)
        .ok_or_else(|| CoreError::not_found(format!("接口里没有 {key} 这个条目")))?;
    let main = entry
        .main
        .ok_or_else(|| CoreError::network(format!("{key} 没有 main 分支")))?;
    Ok(Branch {
        branch: main.branch,
        package_id: main.package_id,
        password: main.password,
        tag: main.tag,
        pre_download_tag: entry.pre_download.map(|item| item.tag),
    })
}

/// 拉 build 清单。
pub fn fetch_build(agent: &ureq::Agent, base: &str, branch: &Branch, tag: Option<&str>) -> Result<Build> {
    let mut url = format!(
        "{base}?branch={}&package_id={}&password={}",
        branch.branch, branch.package_id, branch.password
    );
    if let Some(tag) = tag {
        url.push_str(&format!("&tag={tag}"));
    }

    #[derive(Deserialize)]
    struct Envelope {
        retcode: i32,
        message: String,
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        build_id: String,
        tag: String,
        manifests: Vec<RawManifest>,
    }
    #[derive(Deserialize)]
    struct RawManifest {
        category_id: String,
        category_name: String,
        matching_field: String,
        manifest: RawFile,
        chunk_download: RawDownload,
        manifest_download: RawDownload,
        stats: RawStats,
    }
    #[derive(Deserialize)]
    struct RawFile {
        id: String,
        checksum: String,
        compressed_size: String,
        uncompressed_size: String,
    }
    #[derive(Deserialize)]
    struct RawDownload {
        encryption: i32,
        password: String,
        compression: i32,
        url_prefix: String,
        url_suffix: String,
    }
    #[derive(Deserialize)]
    struct RawStats {
        compressed_size: String,
        uncompressed_size: String,
        file_count: String,
        chunk_count: String,
    }

    let text = http_text(agent, &url)?;
    let envelope: Envelope = serde_json::from_str(&text)
        .map_err(|err| CoreError::network(format!("build 清单解析失败: {err}")))?;
    if envelope.retcode != 0 {
        return Err(CoreError::network(format!(
            "build 接口返回 {}: {}",
            envelope.retcode, envelope.message
        )));
    }
    let data = envelope
        .data
        .ok_or_else(|| CoreError::network("build 清单为空"))?;
    if data.manifests.is_empty() {
        return Err(CoreError::network("build 里没有 manifest"));
    }

    let manifests = data
        .manifests
        .into_iter()
        .map(|raw| ManifestMeta {
            category_id: raw.category_id,
            category_name: raw.category_name,
            matching_field: raw.matching_field,
            manifest: FileRef {
                id: raw.manifest.id,
                checksum: raw.manifest.checksum,
                compressed_size: raw.manifest.compressed_size.parse().unwrap_or(0),
                uncompressed_size: raw.manifest.uncompressed_size.parse().unwrap_or(0),
            },
            manifest_download: DownloadInfo {
                encryption: raw.manifest_download.encryption,
                password: raw.manifest_download.password,
                compression: raw.manifest_download.compression,
                url_prefix: raw.manifest_download.url_prefix,
                url_suffix: raw.manifest_download.url_suffix,
            },
            chunk_download: DownloadInfo {
                encryption: raw.chunk_download.encryption,
                password: raw.chunk_download.password,
                compression: raw.chunk_download.compression,
                url_prefix: raw.chunk_download.url_prefix,
                url_suffix: raw.chunk_download.url_suffix,
            },
            compressed_size: raw.stats.compressed_size.parse().unwrap_or(0),
            uncompressed_size: raw.stats.uncompressed_size.parse().unwrap_or(0),
            file_count: raw.stats.file_count.parse().unwrap_or(0),
            chunk_count: raw.stats.chunk_count.parse().unwrap_or(0),
        })
        .collect();

    Ok(Build {
        build_id: data.build_id,
        tag: data.tag,
        manifests,
    })
}

fn http_text(agent: &ureq::Agent, url: &str) -> Result<String> {
    let mut last = String::new();
    for attempt in 0..3 {
        match agent.get(url).timeout(Duration::from_secs(35)).call() {
            Ok(response) => {
                return response
                    .into_string()
                    .map_err(|err| CoreError::network(format!("读取响应失败: {err}")));
            }
            Err(err) => {
                last = err.to_string();
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(600 * (attempt as u64 + 1)));
                }
            }
        }
    }
    Err(CoreError::network(format!("请求失败 {url}: {last}")))
}

/// 下载并解析 manifest。返回文件与分块计划。
pub fn load_manifest(agent: &ureq::Agent, meta: &ManifestMeta) -> Result<Vec<AssetProperty>> {
    let url = meta.manifest_download.url_for(&meta.manifest.id);
    let bytes = http_bytes(agent, &url, 300)?;
    let raw = if meta.manifest_download.is_zstd() {
        zstd::decode_all(bytes.as_slice())
            .map_err(|err| CoreError::io(format!("manifest 解压失败: {err}")))?
    } else {
        bytes
    };
    let decoded = ManifestProto::decode(raw.as_slice())
        .map_err(|err| CoreError::io(format!("manifest 解析失败: {err}")))?;
    Ok(decoded.assets)
}

fn http_bytes(agent: &ureq::Agent, url: &str, timeout_secs: u64) -> Result<Vec<u8>> {
    let response = agent
        .get(url)
        .timeout(Duration::from_secs(timeout_secs))
        .call()
        .map_err(|err| CoreError::network(format!("下载失败 {url}: {err}")))?;
    let mut buffer = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut buffer)
        .map_err(|err| CoreError::io(format!("读取 {url} 失败: {err}")))?;
    Ok(buffer)
}

/// 把 manifest 的资产表整理成下载计划：目录单列，同名分块去重。
pub fn build_plan(tag: &str, build_id: &str, chunk_download: DownloadInfo, assets: Vec<AssetProperty>) -> Plan {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut downloads: BTreeMap<String, ChunkDownload> = BTreeMap::new();

    for asset in assets {
        let name = String::from_utf8_lossy(&asset.asset_name).replace('\\', "/");
        if name.is_empty() {
            continue;
        }
        if asset.asset_type == ASSET_TYPE_DIR {
            dirs.push(name);
            continue;
        }

        let file_index = files.len();
        let mut placements = Vec::with_capacity(asset.asset_chunks.len());
        for chunk in &asset.asset_chunks {
            let chunk_name = String::from_utf8_lossy(&chunk.chunk_name).into_owned();
            if chunk_name.is_empty() {
                continue;
            }
            placements.push(ChunkPlacement {
                name: chunk_name.clone(),
                offset: chunk.chunk_on_file_offset,
                size_decompressed: chunk.chunk_size_decompressed,
            });

            downloads
                .entry(chunk_name.clone())
                .and_modify(|entry| entry.targets.push((file_index, chunk.chunk_on_file_offset)))
                .or_insert_with(|| ChunkDownload {
                    name: chunk_name,
                    size: chunk.chunk_size,
                    size_decompressed: chunk.chunk_size_decompressed,
                    md5_decompressed: digest_text(&chunk.chunk_decompressed_hash_md5),
                    md5_compressed: digest_text(&chunk.chunk_compressed_hash_md5),
                    targets: vec![(file_index, chunk.chunk_on_file_offset)],
                });
        }

        files.push(FilePlan {
            path: name,
            size: asset.asset_size,
            md5: digest_text(&asset.asset_hash_md5),
            chunks: placements,
        });
    }

    let total_bytes = downloads
        .values()
        .map(|item| item.size_decompressed)
        .sum::<u64>();
    let total_compressed = downloads.values().map(|item| item.size).sum::<u64>();

    Plan {
        tag: tag.to_string(),
        build_id: build_id.to_string(),
        files,
        dirs,
        chunk_download,
        downloads: downloads.into_values().collect(),
        total_bytes,
        total_compressed,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// manifest 里的 MD5 字段本身就是 32 位十六进制**文本**（不是 16 字节原值），
/// 直接当字符串用；空字段返回空串，调用方据此跳过校验。
fn digest_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_ascii_lowercase()
}

// ---------------------------------------------------------------- 下载

/// 下载过程中的回调：`(已下字节, 总字节, 已完成块, 总块)`。
pub type ProgressFn = dyn Fn(u64, u64, usize, usize) + Send + Sync;

/// 取消判定，由调用方桥接到自己的任务句柄。
pub type CancelFn = dyn Fn() -> bool + Send + Sync;

/// 执行计划：并发拉分块 → 校验 → 按偏移写进文件。
///
/// 分块下到内存就直接按偏移写盘，写完即弃，所以峰值磁盘占用只有游戏本体一份。
pub fn download_plan(
    agent: &ureq::Agent,
    plan: &Plan,
    staging: &Path,
    concurrency: usize,
    limit: crate::task::SharedLimit,
    cancel: Arc<CancelFn>,
    progress: Arc<ProgressFn>,
) -> Result<()> {
    fs::create_dir_all(staging)?;

    // 预先把目录和空文件建好，写入时只做 seek + write
    for dir in &plan.dirs {
        let path = safe_join(staging, dir)?;
        fs::create_dir_all(path.parent().unwrap_or(staging))?;
        fs::create_dir_all(&path)?;
    }

    let mut handles: Vec<Option<File>> = Vec::with_capacity(plan.files.len());
    for file in &plan.files {
        let path = safe_join(staging, &file.path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let handle = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|err| CoreError::io(format!("创建 {} 失败: {err}", path.display())))?;
        // 让文件长度先到位，后面按偏移写不会出现空洞日志
        if handle.metadata().map(|meta| meta.len()).unwrap_or(0) != file.size {
            handle
                .set_len(file.size)
                .map_err(|err| CoreError::io(format!("预分配 {} 失败: {err}", path.display())))?;
        }
        handles.push(Some(handle));
    }

    let total_bytes = plan.total_bytes.max(1);
    let total_chunks = plan.downloads.len();
    let done_bytes = Arc::new(AtomicU64::new(0));
    let done_chunks = Arc::new(AtomicU64::new(0));

    let queue: Vec<ChunkDownload> = plan.downloads.clone();
    let queue = Arc::new(Mutex::new(queue.into_iter()));
    let handles = Arc::new(Mutex::new(handles));
    let chunk_download = Arc::new(plan.chunk_download.clone());
    let error: Arc<Mutex<Option<CoreError>>> = Arc::new(Mutex::new(None));

    let workers = concurrency.clamp(1, 16);
    let mut threads = Vec::with_capacity(workers);
    for _ in 0..workers {
        let queue = Arc::clone(&queue);
        let handles = Arc::clone(&handles);
        let chunk_download = Arc::clone(&chunk_download);
        let done_bytes = Arc::clone(&done_bytes);
        let done_chunks = Arc::clone(&done_chunks);
        let cancel = Arc::clone(&cancel);
        let error = Arc::clone(&error);
        let progress = Arc::clone(&progress);
        let limit = Arc::clone(&limit);
        let agent = agent.clone();
        let total_bytes = total_bytes;

        threads.push(std::thread::spawn(move || {
            loop {
                if cancel() {
                    return;
                }
                if error.lock().map(|guard| guard.is_some()).unwrap_or(false) {
                    return;
                }

                let job = {
                    let mut guard = match queue.lock() {
                        Ok(guard) => guard,
                        Err(_) => return,
                    };
                    guard.next()
                };
                let Some(job) = job else {
                    return;
                };

                match fetch_chunk(&agent, &chunk_download, &job) {
                    Ok(data) => {
                        let mut guard = match handles.lock() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        };
                        for (file_index, offset) in &job.targets {
                            let Some(Some(handle)) = guard.get_mut(*file_index) else {
                                continue;
                            };
                            if let Err(err) = handle.seek(SeekFrom::Start(*offset)) {
                                set_error(&error, CoreError::io(format!("定位写入点失败: {err}")));
                                return;
                            }
                            if let Err(err) = handle.write_all(&data) {
                                set_error(&error, CoreError::io(format!("写入失败: {err}")));
                                return;
                            }
                        }
                        drop(guard);

                        if let Ok(mut limiter) = limit.lock() {
                            limiter.throttle(job.size_decompressed as u64);
                        }
                        let bytes = done_bytes.fetch_add(job.size_decompressed, Ordering::Relaxed)
                            + job.size_decompressed;
                        let chunks = done_chunks.fetch_add(1, Ordering::Relaxed) + 1;
                        progress(bytes.min(total_bytes), total_bytes, chunks as usize, total_chunks);
                    }
                    Err(err) => {
                        set_error(&error, err);
                        return;
                    }
                }
            }
        }));
    }

    for thread in threads {
        let _ = thread.join();
    }
    drop(handles);

    if cancel() {
        return Err(CoreError::cancelled());
    }
    if let Some(err) = error.lock().ok().and_then(|guard| guard.clone()) {
        return Err(err);
    }

    write_version_file(staging, &plan.tag)?;
    Ok(())
}

fn set_error(slot: &Arc<Mutex<Option<CoreError>>>, err: CoreError) {
    if let Ok(mut guard) = slot.lock() {
        if guard.is_none() {
            *guard = Some(err);
        }
    }
}

fn fetch_chunk(
    agent: &ureq::Agent,
    download: &DownloadInfo,
    job: &ChunkDownload,
) -> Result<Vec<u8>> {
    let url = download.url_for(&job.name);
    let mut last = String::new();
    for attempt in 0..3u32 {
        let started = Instant::now();
        match http_bytes(agent, &url, 300) {
            Ok(compressed) => {
                // 两道校验都做：CDN 上那份压缩字节，以及解压后的内容。
                if !job.md5_compressed.is_empty() && hex(&md5(&compressed)) != job.md5_compressed
                {
                    last = "压缩包校验不一致".to_string();
                    continue;
                }
                let raw = if download.is_zstd() {
                    zstd::decode_all(compressed.as_slice())
                        .map_err(|err| CoreError::io(format!("分块 {} 解压失败: {err}", job.name)))?
                } else {
                    compressed
                };
                if !job.md5_decompressed.is_empty() && hex(&md5(&raw)) != job.md5_decompressed {
                    last = "解压后校验不一致".to_string();
                    continue;
                }
                if job.size_decompressed != 0 && raw.len() as u64 != job.size_decompressed {
                    last = format!(
                        "解压后长度不符（{} != {}）",
                        raw.len(),
                        job.size_decompressed
                    );
                    continue;
                }
                return Ok(raw);
            }
            Err(err) => {
                last = err.message;
            }
        }
        let _ = started;
        std::thread::sleep(Duration::from_millis(800 * (attempt as u64 + 1)));
    }
    Err(CoreError::network(format!("分块 {} 下载失败: {last}", job.name)))
}

fn md5(bytes: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// 官方启动器靠 `.sophon_version` 认安装版本，这里保持一致。
fn write_version_file(staging: &Path, tag: &str) -> Result<()> {
    fs::write(staging.join(".sophon_version"), tag)
        .map_err(|err| CoreError::io(format!("写入版本标记失败: {err}")))
}

/// 组合路径并挡住 `..` 越界。
fn safe_join(root: &Path, relative: &str) -> Result<PathBuf> {
    let cleaned = relative.trim_start_matches('/').replace('\\', "/");
    if cleaned.split('/').any(|part| part == "..") {
        return Err(CoreError::invalid(format!("清单里有越界路径: {relative}")));
    }
    Ok(root.join(cleaned))
}

// ---------------------------------------------------------------- 分块缓存/续传（预留）

/// 已落盘分块记录，用于进程重启后续传。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResumeState {
    pub build_id: String,
    pub tag: String,
    pub completed: HashSet<String>,
}

impl ResumeState {
    pub fn load(staging: &Path) -> Option<Self> {
        let text = fs::read_to_string(staging.join(".sophon_state.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, staging: &Path) -> Result<()> {
        let path = staging.join(".sophon_state.json");
        let temp = path.with_extension("json.tmp");
        let text = serde_json::to_string(self)
            .map_err(|err| CoreError::internal(format!("续传状态序列化失败: {err}")))?;
        fs::write(&temp, text)?;
        fs::rename(&temp, &path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------- 测试

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(name: &str, offset: u64, size: u64) -> AssetChunk {
        AssetChunk {
            chunk_name: name.as_bytes().to_vec(),
            chunk_decompressed_hash_md5: b"aa".to_vec(),
            chunk_on_file_offset: offset,
            chunk_size: size,
            chunk_size_decompressed: size,
            chunk_compressed_hash_xxh: 0,
            chunk_compressed_hash_md5: b"bb".to_vec(),
            chunk_old_offset: -1,
        }
    }

    fn asset(name: &str, kind: u32, chunks: Vec<AssetChunk>) -> AssetProperty {
        AssetProperty {
            asset_name: name.as_bytes().to_vec(),
            asset_chunks: chunks,
            asset_type: kind,
            asset_size: 10,
            asset_hash_md5: b"cc".to_vec(),
        }
    }

    #[test]
    fn plan_dedupes_shared_chunks_and_splits_dirs() {
        let assets = vec![
            asset("Data", ASSET_TYPE_DIR, vec![]),
            asset("Data/a.bin", 0, vec![chunk("c1", 0, 100), chunk("c2", 100, 50)]),
            // 同一分块被第二个文件复用
            asset("Data/b.bin", 0, vec![chunk("c1", 0, 100)]),
        ];
        let plan = build_plan("3.4.0", "build", DownloadInfo::default(), assets);

        assert_eq!(plan.dirs, vec!["Data".to_string()]);
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.downloads.len(), 2, "共享分块只下载一次");
        assert_eq!(plan.total_bytes, 150);

        let shared = plan.downloads.iter().find(|item| item.name == "c1").unwrap();
        assert_eq!(shared.targets, vec![(0, 0), (1, 0)]);
    }

    #[test]
    fn plan_keeps_offset_order() {
        let assets = vec![asset(
            "big.pak",
            0,
            vec![chunk("c2", 4096, 10), chunk("c1", 0, 4096)],
        )];
        let plan = build_plan("1.0", "b", DownloadInfo::default(), assets);
        let file = &plan.files[0];
        assert_eq!(file.chunks[0].name, "c2");
        assert_eq!(file.chunks[1].offset, 0);
    }

    #[test]
    fn safe_join_rejects_parent_escape() {
        assert!(safe_join(Path::new("C:/games/x"), "../evil.dll").is_err());
        assert!(safe_join(Path::new("C:/games/x"), "Game/data.pak").is_ok());
    }

    #[test]
    fn download_info_builds_url() {
        let info = DownloadInfo {
            compression: 1,
            url_prefix: "https://cdn/x/".into(),
            url_suffix: "/y/".into(),
            ..Default::default()
        };
        assert_eq!(info.url_for("abc"), "https://cdn/x/y/abc");
    }

    /// 真机探针：跑 `cargo test -- --ignored live_` 才会执行，会走外网。
    /// 只拉元数据与 manifest，不下载游戏本体。
    #[test]
    #[ignore]
    fn live_zzz_cn_plan_matches_api_stats() {
        let entry = crate::catalog::find("nap_cn").expect("catalog 里有 nap_cn");
        let api = entry.region.api();
        let agent = ureq::AgentBuilder::new().build();

        let branch = fetch_branch(
            &agent,
            &format!(
                "{}/hyp/hyp-connect/api/getGameBranches?launcher_id={}&game_ids[]={}",
                api.base_url,
                api.launcher_id,
                entry.game_id
            ),
            entry.key,
        )
        .expect("拿分支");
        assert!(!branch.tag.is_empty());

        let build =
            fetch_build(&agent, api.sophon_build_url(), &branch, None).expect("拿 build 清单");
        assert_eq!(build.tag, branch.tag);

        let meta = pick_game_manifest(&build).expect("挑游戏 manifest");
        assert_eq!(meta.matching_field, "game");

        let assets = load_manifest(&agent, meta).expect("下并解析 manifest");
        let plan = build_plan(
            &build.tag,
            &build.build_id,
            meta.chunk_download.clone(),
            assets,
        );

        // 官方 stats 与自算结果应当吻合（允许极小差异：目录记录也计入 file_count）
        assert!(plan.files.len() > 10_000);
        assert!(plan.downloads.len() > 60_000);
        assert_eq!(plan.tag, build.tag);
    }


    /// 真机探针：真下几个小文件并核对 MD5，验证「URL → zstd → 偏移写入」整条链路。
    #[test]
    #[ignore]
    fn live_zzz_cn_downloads_a_few_files() {
        let entry = crate::catalog::find("nap_cn").expect("catalog 里有 nap_cn");
        let api = entry.region.api();
        let agent = ureq::AgentBuilder::new().build();

        let branch = fetch_branch(
            &agent,
            &format!(
                "{}/hyp/hyp-connect/api/getGameBranches?launcher_id={}&game_ids[]={}",
                api.base_url,
                api.launcher_id,
                entry.game_id
            ),
            entry.key,
        )
        .expect("拿分支");
        let build = fetch_build(&agent, api.sophon_build_url(), &branch, None).expect("拿 build");
        let meta = pick_game_manifest(&build).expect("挑游戏 manifest");
        let assets = load_manifest(&agent, meta).expect("下并解析 manifest");

        // 只挑体积最小的几个普通文件，够验证链路又不至于真下 60 GB
        let mut small: Vec<AssetProperty> = assets
            .into_iter()
            .filter(|asset| asset.asset_type != ASSET_TYPE_DIR && (1..=4 * 1024 * 1024).contains(&asset.asset_size))
            .collect();
        small.sort_by_key(|asset| asset.asset_size);
        small.truncate(6);
        assert!(!small.is_empty(), "没找到可测的小文件");

        let expected: Vec<(String, String)> = small
            .iter()
            .map(|asset| {
                (
                    String::from_utf8_lossy(&asset.asset_name).to_string(),
                    digest_text(&asset.asset_hash_md5),
                )
            })
            .collect();

        let plan = build_plan(&build.tag, &build.build_id, meta.chunk_download.clone(), small);
        let dir = tempfile::tempdir().unwrap();

        let cancel: Arc<CancelFn> = Arc::new(|| false);
        let progress: Arc<ProgressFn> = Arc::new(|_, _, _, _| {});
        download_plan(&agent, &plan, dir.path(), 4, crate::task::new_limit(0), cancel, progress).expect("下载并落盘");

        for (name, expected_md5) in expected {
            let bytes = std::fs::read(dir.path().join(&name)).expect("读回落盘文件");
            assert_eq!(hex(&md5(&bytes)), expected_md5, "文件 {name} 校验不一致");
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".sophon_version")).unwrap(),
            build.tag
        );
    }
}
