//! 安装 / 更新任务：分段并发下载、断点续传、单卷校验、分卷解包。
//!
//! 设计约束：
//! - 任务在后台线程执行，`task.start` 立刻拿到 `taskId`；
//! - 进度通过回调推送，回调由调用方保证线程安全；
//! - 取消是协作式的，检查点放在每次读写循环之间；
//! - 解包先落 `.staging`，成功后再换名，避免留下半个游戏目录。

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use serde::Serialize;

use crate::api::PackageChunk;
use crate::error::{CoreError, Result};
use crate::split::SplitReader;

const READ_BUFFER: usize = 64 * 1024;
const MAX_ATTEMPTS: u32 = 3;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

pub const PHASE_PENDING: &str = "pending";
pub const PHASE_DOWNLOADING: &str = "downloading";
pub const PHASE_EXTRACTING: &str = "extracting";
pub const PHASE_COMPLETED: &str = "completed";
pub const PHASE_CANCELLED: &str = "cancelled";
pub const PHASE_FAILED: &str = "failed";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub task_id: u64,
    pub key: String,
    pub kind: String,
    pub phase: &'static str,
    pub message: String,
    pub done: u64,
    pub total: u64,
    /// 字节/秒，非下载阶段为 0
    pub speed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

pub type EventSink = Arc<dyn Fn(TaskEvent) + Send + Sync>;

/// 简单的平均速率限制：0 = 不限。跨线程共享，锁内 sleep 保证总量不超。
pub struct RateLimit {
    bytes_per_sec: u64,
    started: Option<Instant>,
    sent: u64,
}

impl RateLimit {
    pub fn new(kbps: u32) -> Self {
        Self {
            bytes_per_sec: kbps as u64 * 1024,
            started: None,
            sent: 0,
        }
    }

    /// 记下刚写入的字节数，必要时睡够差额。第一次调用才开始计时。
    pub fn throttle(&mut self, bytes: u64) {
        if self.bytes_per_sec == 0 || bytes == 0 {
            return;
        }
        self.sent = self.sent.saturating_add(bytes);
        let started = *self.started.get_or_insert_with(Instant::now);
        let expected = Duration::from_secs_f64(self.sent as f64 / self.bytes_per_sec as f64);
        let elapsed = started.elapsed();
        if expected > elapsed {
            std::thread::sleep(expected - elapsed);
        }
    }
}

/// 共享的限速器：0 表示不限，各下载器传同一个实例。
pub type SharedLimit = Arc<Mutex<RateLimit>>;

pub fn new_limit(kbps: u32) -> SharedLimit {
    Arc::new(Mutex::new(RateLimit::new(kbps)))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    pub task_id: u64,
    pub key: String,
    pub kind: String,
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
}

pub struct TaskHandle {
    pub id: u64,
    pub key: String,
    pub kind: String,
    cancelled: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
    phase: Mutex<&'static str>,
    current: Mutex<Option<String>>,
}

impl TaskHandle {
    fn new(id: u64, key: String, kind: String) -> Self {
        Self {
            id,
            key,
            kind,
            cancelled: AtomicBool::new(false),
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
            phase: Mutex::new(PHASE_PENDING),
            current: Mutex::new(None),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// 进入新阶段：清零进度并设定本阶段总量
    fn begin_phase(&self, phase: &'static str, total: u64) {
        *self.lock_phase() = phase;
        self.done.store(0, Ordering::SeqCst);
        self.total.store(total, Ordering::SeqCst);
    }

    /// 结束阶段：保留已完成量，只切状态
    fn end_phase(&self, phase: &'static str) {
        *self.lock_phase() = phase;
        self.total
            .store(self.done.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    fn lock_phase(&self) -> std::sync::MutexGuard<'_, &'static str> {
        self.phase.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn phase(&self) -> &'static str {
        *self.lock_phase()
    }

    fn set_current(&self, current: Option<String>) {
        *self.current.lock().unwrap_or_else(|err| err.into_inner()) = current;
    }

    fn event(&self, message: &str, speed: u64) -> TaskEvent {
        TaskEvent {
            task_id: self.id,
            key: self.key.clone(),
            kind: self.kind.clone(),
            phase: self.phase(),
            message: message.to_string(),
            done: self.done.load(Ordering::SeqCst),
            total: self.total.load(Ordering::SeqCst),
            speed,
            current: self
                .current
                .lock()
                .map(|guard| guard.clone())
                .unwrap_or(None),
        }
    }
}

#[derive(Default)]
pub struct TaskManager {
    tasks: Mutex<HashMap<u64, Arc<TaskHandle>>>,
    next_id: AtomicU64,
}

impl TaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&self, key: &str, kind: &str) -> Arc<TaskHandle> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let handle = Arc::new(TaskHandle::new(id, key.to_string(), kind.to_string()));
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.insert(id, handle.clone());
        }
        handle
    }

    pub fn cancel(&self, id: u64) -> bool {
        let handle = self
            .tasks
            .lock()
            .ok()
            .and_then(|tasks| tasks.get(&id).cloned());
        match handle {
            Some(handle) => {
                handle.cancel();
                true
            }
            None => false,
        }
    }

    /// 同一磁贴只允许一个任务：开始新任务前先取消旧的
    pub fn cancel_key(&self, key: &str) {
        if let Ok(tasks) = self.tasks.lock() {
            for handle in tasks.values().filter(|handle| handle.key == key) {
                handle.cancel();
            }
        }
    }

    pub fn list(&self) -> Vec<TaskSummary> {
        let tasks = match self.tasks.lock() {
            Ok(tasks) => tasks,
            Err(err) => err.into_inner(),
        };
        tasks
            .values()
            .map(|handle| TaskSummary {
                task_id: handle.id,
                key: handle.key.clone(),
                kind: handle.kind.clone(),
                phase: handle.phase(),
                done: handle.done.load(Ordering::SeqCst),
                total: handle.total.load(Ordering::SeqCst),
            })
            .collect()
    }

    fn remove(&self, id: u64) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.remove(&id);
        }
    }
}

pub struct InstallPlan {
    pub key: String,
    pub kind: String,
    pub version: String,
    pub chunks: Vec<PackageChunk>,
    pub target_dir: PathBuf,
    pub download_dir: PathBuf,
    pub concurrency: usize,
}

/// 执行整包安装：下载 → 校验 → 解包 → 落盘。阻塞调用，由调用方放到后台线程。
pub fn run_install(
    manager: Arc<TaskManager>,
    handle: Arc<TaskHandle>,
    plan: InstallPlan,
    agent: ureq::Agent,
    limit: SharedLimit,
    sink: EventSink,
) {
    let result = install_inner(&handle, &plan, &agent, &limit, &sink);

    match &result {
        Ok(()) => {
            handle.end_phase(PHASE_COMPLETED);
            let _ = sink(handle.event(&format!("{} 已就绪", plan.version), 0));
        }
        Err(err) if err.code == "cancelled" => {
            handle.end_phase(PHASE_CANCELLED);
            let _ = sink(handle.event(&err.message, 0));
        }
        Err(err) => {
            handle.end_phase(PHASE_FAILED);
            let _ = sink(handle.event(&err.message, 0));
            crate::log_line(&format!("安装 {} 失败: {err}", plan.key));
        }
    }
    manager.remove(handle.id);
}

fn install_inner(
    handle: &Arc<TaskHandle>,
    plan: &InstallPlan,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    if plan.chunks.is_empty() {
        return Err(CoreError::invalid("清单里没有可下载的分卷"));
    }

    let key_dir = plan.download_dir.join(&plan.key);
    fs::create_dir_all(&key_dir)?;

    let total: u64 = plan.chunks.iter().map(|chunk| chunk.size).sum();
    handle.begin_phase(PHASE_DOWNLOADING, total);
    let _ = sink(handle.event("开始下载", 0));

    let parts = download_all(handle, plan, agent, &key_dir, limit, sink)?;
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }

    handle.begin_phase(PHASE_EXTRACTING, plan.chunks.len() as u64);
    let _ = sink(handle.event("正在解包", 0));

    let staging = staging_dir(&plan.target_dir);
    extract_archive(handle, &parts, &staging)?;

    swap_into_place(&staging, &plan.target_dir)?;
    // 装完就把「这条记录装在这个目录」记下来：下次探测直接命中，
    // 国服 / 国际服共用 exe 名的情况也不会再被要求手动确认归属
    remember_install(&plan.key, &plan.target_dir);

    crate::log_line(&format!(
        "{} 安装完成，版本 {}，目标 {}",
        plan.key,
        plan.version,
        plan.target_dir.display()
    ));
    Ok(())
}

/// 把「这条记录装在这个目录」写进 settings：安装失败或目录被移走时会自然失效。
fn remember_install(key: &str, target: &Path) {
    // 走 commands 的写入通道，内存缓存与磁盘一起更新，探测端立刻就能读到
    crate::commands::remember_install(key, target);
}

/// 用 Sophon 分块协议装最新版：先落 `.staging`，全部写完再换名。
///
/// 与旧的分卷 zip 路径的区别：不下载整包 zip，而是按 manifest 逐块取、按偏移
/// 直接写进目标文件，所以既要下载的字节少一半，也不需要额外一倍磁盘做解包。
pub fn run_sophon_install(
    manager: Arc<TaskManager>,
    handle: Arc<TaskHandle>,
    plan: crate::sophon::Plan,
    target_dir: PathBuf,
    agent: ureq::Agent,
    concurrency: usize,
    limit: SharedLimit,
    sink: EventSink,
) {
    let key = handle.key.clone();
    let result =
        sophon_install_inner(&handle, &plan, &target_dir, &agent, concurrency, &limit, &sink);

    match &result {
        Ok(()) => {
            handle.end_phase(PHASE_COMPLETED);
            let _ = sink(handle.event(&format!("{} 已就绪", plan.tag), 0));
        }
        Err(err) if err.code == "cancelled" => {
            handle.end_phase(PHASE_CANCELLED);
            let _ = sink(handle.event(&err.message, 0));
        }
        Err(err) => {
            handle.end_phase(PHASE_FAILED);
            let _ = sink(handle.event(&err.message, 0));
            crate::log_line(&format!("安装 {key} 失败: {err}"));
        }
    }
    manager.remove(handle.id);
}

fn sophon_install_inner(
    handle: &Arc<TaskHandle>,
    plan: &crate::sophon::Plan,
    target_dir: &Path,
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    if plan.downloads.is_empty() {
        return Err(CoreError::invalid("清单里没有可下载的分块"));
    }

    let staging = staging_dir(target_dir);
    if staging.exists() {
        // 上一次没走完的产物一律作废：分块是按偏移写的，半成品目录没有复用价值
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;

    handle.begin_phase(PHASE_DOWNLOADING, plan.total_bytes);
    let _ = sink(handle.event(&format!("开始下载 {}", plan.tag), 0));

    let started = Instant::now();
    let last_emit = Mutex::new(Instant::now());
    let handle_for_progress = Arc::clone(handle);
    let sink_for_progress = Arc::clone(sink);
    let progress = Arc::new(move |done: u64, _total: u64, chunks: usize, chunk_total: usize| {
        handle_for_progress.done.store(done, Ordering::SeqCst);
        // 回调来自多个下载线程，节流窗口要加锁；拿不到锁就直接跳过这次上报
        let Ok(mut last) = last_emit.lock() else {
            return;
        };
        if last.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        *last = Instant::now();
        drop(last);

        let elapsed = started.elapsed().as_secs().max(1);
        let speed = done / elapsed;
        let message = format!("{chunks}/{chunk_total} 块");
        let _ = sink_for_progress(handle_for_progress.event(&message, speed));
    });

    let handle_for_cancel = Arc::clone(handle);
    let cancel = Arc::new(move || handle_for_cancel.is_cancelled());

    crate::sophon::download_plan(
        agent,
        plan,
        &staging,
        concurrency,
        Arc::clone(limit),
        cancel,
        progress,
    )?;

    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }

    handle.begin_phase(PHASE_EXTRACTING, 1);
    let _ = sink(handle.event("正在落盘", 0));
    swap_into_place(&staging, target_dir)?;
    remember_install(&handle.key, target_dir);

    crate::log_line(&format!(
        "{} 安装完成（Sophon {}），目标 {}",
        handle.key,
        plan.tag,
        target_dir.display()
    ));
    Ok(())
}

fn staging_dir(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "game".to_string());
    name.push_str(".staging");
    target.with_file_name(name)
}

fn backup_dir(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "game".to_string());
    name.push_str(".old");
    target.with_file_name(name)
}

/// 用解好的 staging 替换目标目录。
///
/// 先把旧目录改名成 `.old` 再换新目录：直接删除旧目录的话，一旦 rename 失败就是
/// 「旧的没了、新的没换上」，用户的安装彻底丢失。
fn swap_into_place(staging: &Path, target: &Path) -> Result<()> {
    let backup = backup_dir(target);
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    let had_old = target.exists();
    if had_old {
        fs::rename(target, &backup).map_err(|err| {
            CoreError::io(format!(
                "无法移动旧目录 {}: {err}（请先关闭游戏）",
                target.display()
            ))
        })?;
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Err(err) = fs::rename(staging, target) {
        if had_old {
            // 回滚：把旧目录放回去，至少保持可玩
            let _ = fs::rename(&backup, target);
        }
        return Err(CoreError::io(format!(
            "安装目录改名失败 {} -> {}: {err}",
            staging.display(),
            target.display()
        )));
    }
    if had_old {
        if let Err(err) = fs::remove_dir_all(&backup) {
            crate::log_line(&format!("清理旧目录 {} 失败: {err}", backup.display()));
        }
    }
    Ok(())
}

fn part_path(dir: &Path, index: usize, md5: &str) -> PathBuf {
    dir.join(format!("{index:03}-{md5}.part"))
}

fn download_all(
    handle: &Arc<TaskHandle>,
    plan: &InstallPlan,
    agent: &ureq::Agent,
    key_dir: &Path,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<Vec<PathBuf>> {
    let parts: Vec<PathBuf> = plan
        .chunks
        .iter()
        .enumerate()
        .map(|(index, chunk)| part_path(key_dir, index, &chunk.md5))
        .collect();

    // 已下完的分卷直接计入进度，续传时进度从实际起点开始
    let complete: Vec<bool> = plan
        .chunks
        .iter()
        .zip(&parts)
        .map(|(chunk, part)| {
            fs::metadata(part)
                .map(|meta| meta.len() == chunk.size)
                .unwrap_or(false)
        })
        .collect();
    let already: u64 = plan
        .chunks
        .iter()
        .zip(&complete)
        .filter(|(_, done)| **done)
        .map(|(chunk, _)| chunk.size)
        .sum();
    handle.done.store(already, Ordering::SeqCst);

    let finished = Arc::new(AtomicBool::new(false));
    let reporter = spawn_reporter(handle.clone(), sink.clone(), finished.clone());

    let next = AtomicUsize::new(0);
    let failure: Mutex<Option<CoreError>> = Mutex::new(None);
    let workers = plan.concurrency.clamp(1, plan.chunks.len());

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let already_failed = failure.lock().map(|guard| guard.is_some()).unwrap_or(true);
                if handle.is_cancelled() || already_failed {
                    break;
                }
                let index = next.fetch_add(1, Ordering::SeqCst);
                if index >= plan.chunks.len() {
                    break;
                }
                let chunk = &plan.chunks[index];
                if let Err(err) =
                    download_chunk(handle, agent, chunk, &parts[index], complete[index], limit)
                {
                    if let Ok(mut guard) = failure.lock() {
                        *guard = Some(err);
                    }
                    break;
                }
            });
        }
    });

    finished.store(true, Ordering::SeqCst);
    let _ = reporter.join();

    if let Some(err) = failure.lock().map(|mut guard| guard.take()).unwrap_or(None) {
        return Err(err);
    }
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    Ok(parts)
}

fn spawn_reporter(
    handle: Arc<TaskHandle>,
    sink: EventSink,
    finished: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut last_bytes = handle.done.load(Ordering::SeqCst);
        let mut last_at = Instant::now();
        while !finished.load(Ordering::SeqCst) {
            std::thread::sleep(PROGRESS_INTERVAL);
            let done = handle.done.load(Ordering::SeqCst);
            let elapsed = last_at.elapsed().as_secs_f64().max(0.001);
            let speed = ((done.saturating_sub(last_bytes)) as f64 / elapsed) as u64;
            let _ = sink(handle.event("", speed));
            last_bytes = done;
            last_at = Instant::now();
        }
    })
}

fn download_chunk(
    handle: &TaskHandle,
    agent: &ureq::Agent,
    chunk: &PackageChunk,
    part: &Path,
    precounted: bool,
    limit: &SharedLimit,
) -> Result<()> {
    // 本会话为这个分卷贡献过的字节数。进度回退只能扣自己那部分：
    // 用全局 done 做减法会把其他分卷（含上一次会话留下的残卷）的进度一起扣掉。
    let mut counted: u64 = 0;
    let mut last_error: Option<CoreError> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        if handle.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        match transfer_chunk(handle, agent, chunk, part, &mut counted, limit) {
            Ok(()) => return verify_chunk(handle, chunk, part, counted, precounted),
            Err(err) if err.code == "cancelled" => return Err(err),
            Err(err) => {
                crate::log_line(&format!("分卷 {part:?} 第 {attempt} 次下载失败: {err}"));
                last_error = Some(err);
                std::thread::sleep(Duration::from_millis(800 * attempt as u64));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| CoreError::network("下载失败")))
}

fn transfer_chunk(
    handle: &TaskHandle,
    agent: &ureq::Agent,
    chunk: &PackageChunk,
    part: &Path,
    counted: &mut u64,
    limit: &SharedLimit,
) -> Result<()> {
    let existing = fs::metadata(part).map(|meta| meta.len()).unwrap_or(0);
    if existing > chunk.size {
        fs::remove_file(part)?;
    }
    let existing = fs::metadata(part).map(|meta| meta.len()).unwrap_or(0);
    if existing == chunk.size {
        return Ok(());
    }

    let mut request = agent.get(&chunk.url);
    if existing > 0 {
        request = request.set("Range", &format!("bytes={existing}-"));
    }
    let response = request.call()?;

    // 服务器不支持 Range 会返回 200 全量，此时必须从头写，并把本会话为它记的进度退回去
    let resumed = response.status() == 206;
    let mut file = if existing > 0 && resumed {
        OpenOptions::new().append(true).open(part)?
    } else {
        if *counted > 0 {
            handle.done.fetch_sub(*counted, Ordering::SeqCst);
            *counted = 0;
        } else if existing > 0 {
            // 残卷来自上一次会话，没有计入本次进度，只需清空文件
        }
        File::create(part)?
    };

    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; READ_BUFFER];
    loop {
        if handle.is_cancelled() {
            file.flush()?;
            return Err(CoreError::cancelled());
        }
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        handle.done.fetch_add(read as u64, Ordering::SeqCst);
        *counted += read as u64;
        if let Ok(mut limiter) = limit.lock() {
            limiter.throttle(read as u64);
        }
    }
    file.flush()?;
    Ok(())
}

fn verify_chunk(
    handle: &TaskHandle,
    chunk: &PackageChunk,
    part: &Path,
    counted: u64,
    precounted: bool,
) -> Result<()> {
    let actual = md5_file(part)?;
    if actual.eq_ignore_ascii_case(&chunk.md5) {
        return Ok(());
    }

    // 校验失败：丢弃残卷，进度回退到本次会话的起点，让下一次尝试从头下载。
    // 预计入进度的完整分卷（上次会话下完的）要扣掉整卷，否则进度永远偏高。
    let rollback = if precounted { chunk.size } else { counted };
    if rollback > 0 {
        handle.done.fetch_sub(rollback, Ordering::SeqCst);
    }
    let _ = fs::remove_file(part);
    Err(CoreError::new(
        "checksum",
        format!("分卷校验失败（期望 {} 实际 {actual}）", chunk.md5),
    ))
}

pub fn md5_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buffer = vec![0u8; READ_BUFFER];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn extract_archive(handle: &TaskHandle, parts: &[PathBuf], staging: &Path) -> Result<()> {
    if staging.exists() {
        fs::remove_dir_all(staging)?;
    }
    fs::create_dir_all(staging)?;

    let reader = SplitReader::open(parts)?;
    let mut archive = zip::ZipArchive::new(reader)?;
    let entries = archive.len() as u64;
    handle.total.store(entries, Ordering::SeqCst);
    handle.done.store(0, Ordering::SeqCst);

    let mut out_buffer = vec![0u8; READ_BUFFER];
    for index in 0..archive.len() {
        if handle.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let mut entry = archive.by_index(index)?;
        handle.done.store(index as u64 + 1, Ordering::SeqCst);

        // enclosed_name 拒绝 `..` 与绝对路径，避免 zip slip
        let Some(relative) = entry.enclosed_name() else {
            crate::log_line(&format!("跳过可疑路径: {}", entry.name()));
            continue;
        };
        let destination = staging.join(&relative);

        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        handle.set_current(Some(relative.to_string_lossy().into_owned()));

        let mut out = File::create(&destination)?;
        loop {
            if handle.is_cancelled() {
                return Err(CoreError::cancelled());
            }
            let read = entry.read(&mut out_buffer[..])?;
            if read == 0 {
                break;
            }
            out.write_all(&out_buffer[..read])?;
        }
        out.flush()?;
    }

    handle.set_current(None);
    Ok(())
}


// ---------------- 库洛（文件级清单）安装 ----------------

/// 用库洛的文件级清单装/修游戏：逐文件下载 → 校验 md5+size → 就地落盘。
///
/// 与 Sophon 分块协议的区别：这里没有分块和偏移，一个 `dest` 就是一个完整文件，
/// 所以不需要 `.staging` 换名那一套。每个文件先写 `.part` 再改名，
/// 目标文件已存在且大小对得上就跳过 —— 断点续传、校验修复、覆盖更新都是同一条路径。
pub fn run_kuro_install(
    manager: Arc<TaskManager>,
    handle: Arc<TaskHandle>,
    plan: crate::kuro::KuroPlan,
    target_dir: PathBuf,
    agent: ureq::Agent,
    concurrency: usize,
    limit: SharedLimit,
    sink: EventSink,
) {
    let key = handle.key.clone();
    let result = kuro_install_inner(&handle, &plan, &target_dir, &agent, concurrency, &limit, &sink);

    match &result {
        Ok(()) => {
            handle.end_phase(PHASE_COMPLETED);
            let _ = sink(handle.event(&format!("{} 已就绪", plan.version), 0));
        }
        Err(err) if err.code == "cancelled" => {
            handle.end_phase(PHASE_CANCELLED);
            let _ = sink(handle.event(&err.message, 0));
        }
        Err(err) => {
            handle.end_phase(PHASE_FAILED);
            let _ = sink(handle.event(&err.message, 0));
            crate::log_line(&format!("安装 {key} 失败: {err}"));
        }
    }
    manager.remove(handle.id);
}

fn kuro_install_inner(
    handle: &Arc<TaskHandle>,
    plan: &crate::kuro::KuroPlan,
    target: &Path,
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    kuro_sync_files(handle, plan, target, agent, concurrency, limit, sink)?;
    remember_install(&handle.key, target);
    crate::log_line(&format!(
        "{} 安装完成，版本 {}，目标 {}",
        handle.key,
        plan.version,
        target.display()
    ));
    Ok(())
}

/// 下载 + 校验 + 落盘，不写 settings：单独拆出来便于测试与「只修复不记录」的场景。
fn kuro_sync_files(
    handle: &Arc<TaskHandle>,
    plan: &crate::kuro::KuroPlan,
    target: &Path,
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    fs::create_dir_all(target)?;
    let (cdn, files) = crate::kuro::fetch_plan_files(agent, plan)?;
    crate::kuro::ensure_all_safe(&files)?;

    let total: u64 = files.iter().map(|file| file.size).sum();
    handle.begin_phase(PHASE_DOWNLOADING, total);
    let _ = sink(handle.event("开始下载", 0));

    // 已经就绪的文件不重下：按大小判断（全量 md5 要扫几十 GB，只在真下载时校验）
    let mut pending = Vec::new();
    for file in files {
        let path = kuro_target_path(target, &file.dest);
        if path.is_file() && fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) == file.size {
            handle.done.fetch_add(file.size, Ordering::SeqCst);
            continue;
        }
        pending.push(file);
    }

    if !pending.is_empty() {
        download_kuro_files(handle, &cdn, &pending, target, agent, concurrency, limit, sink)?;
    }
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    Ok(())
}

fn download_kuro_files(
    handle: &Arc<TaskHandle>,
    cdn: &str,
    files: &[crate::kuro::KuroFile],
    target: &Path,
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    let cursor = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let first_error: Mutex<Option<CoreError>> = Mutex::new(None);
    let workers = concurrency.clamp(1, 8);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if stop.load(Ordering::SeqCst) || handle.is_cancelled() {
                    break;
                }
                let next = cursor.fetch_add(1, Ordering::SeqCst);
                let Some(file) = files.get(next) else {
                    break;
                };
                if let Err(err) = download_kuro_file(handle, cdn, file, target, agent, limit, sink) {
                    let mut slot = first_error.lock().unwrap_or_else(|err| err.into_inner());
                    if slot.is_none() {
                        *slot = Some(err);
                    }
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().unwrap_or_else(|err| err.into_inner()) {
        return Err(err);
    }
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    Ok(())
}

fn download_kuro_file(
    handle: &Arc<TaskHandle>,
    cdn: &str,
    file: &crate::kuro::KuroFile,
    target: &Path,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    let path = kuro_target_path(target, &file.dest);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = path.with_file_name(format!(
        "{}.part",
        path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_string())
    ));

    // 空文件：直接落盘，别为了 0 字节发请求
    if file.size == 0 {
        fs::write(&path, [])?;
        return Ok(());
    }

    let url = crate::kuro::file_url(cdn, &file.base_url, &file.dest);
    let mut last_error: Option<CoreError> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match fetch_kuro_file(handle, &url, &part, file, agent, limit, sink) {
            Ok(()) => {
                let _ = fs::remove_file(&path);
                fs::rename(&part, &path).map_err(|err| {
                    CoreError::io(format!("落盘失败 {}: {err}", path.display()))
                })?;
                return Ok(());
            }
            Err(err) if err.code == "cancelled" => {
                let _ = fs::remove_file(&part);
                return Err(err);
            }
            Err(err) => {
                let _ = fs::remove_file(&part);
                last_error = Some(err);
                if attempt < MAX_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(300 * attempt as u64));
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| CoreError::network(format!("下载失败 {url}"))))
}

/// 下载单个文件到 `.part` 并校验大小与 md5；失败时把已经计入的进度退回去。
fn fetch_kuro_file(
    handle: &Arc<TaskHandle>,
    url: &str,
    part: &Path,
    file: &crate::kuro::KuroFile,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    let mut read_total = 0u64;
    let result = fetch_kuro_file_inner(handle, url, part, agent, limit, sink, &mut read_total);
    if result.is_err() {
        // 这次没成：把中途加进去的字节数扣回来，进度条才不会越走越远
        handle
            .done
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |done| {
                Some(done.saturating_sub(read_total))
            })
            .ok();
    }
    let _ = result?;

    if read_total != file.size {
        return Err(CoreError::network(format!(
            "{} 大小不符：期望 {}，实际 {read_total}",
            file.dest, file.size
        )));
    }
    let digest = md5_file(part)?;
    if !file.md5.is_empty() && !digest.eq_ignore_ascii_case(&file.md5) {
        return Err(CoreError::network(format!(
            "{} 校验失败：期望 {}，实际 {digest}",
            file.dest, file.md5
        )));
    }
    Ok(())
}

fn fetch_kuro_file_inner(
    handle: &Arc<TaskHandle>,
    url: &str,
    part: &Path,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
    read_total: &mut u64,
) -> Result<()> {
    let response = agent
        .get(url)
        .call()
        .map_err(|err| CoreError::network(format!("请求失败 {url}: {err}")))?;
    let mut reader = response.into_reader();
    let mut sink_file = File::create(part)?;
    let mut buffer = vec![0u8; READ_BUFFER];
    let mut last_at = Instant::now();
    let mut last_done = handle.done.load(Ordering::SeqCst);

    loop {
        if handle.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|err| CoreError::network(format!("读取 {url} 失败: {err}")))?;
        if read == 0 {
            break;
        }
        sink_file.write_all(&buffer[..read])?;
        *read_total += read as u64;
        handle.done.fetch_add(read as u64, Ordering::SeqCst);
        if let Ok(mut limiter) = limit.lock() {
            limiter.throttle(read as u64);
        }

        if last_at.elapsed() >= PROGRESS_INTERVAL {
            let done = handle.done.load(Ordering::SeqCst);
            let seconds = last_at.elapsed().as_secs_f64().max(0.001);
            let speed = (done.saturating_sub(last_done)) as f64 / seconds;
            let _ = sink(handle.event("", speed as u64));
            last_at = Instant::now();
            last_done = done;
        }
    }
    sink_file.flush()?;
    Ok(())
}

/// 清单里的 `dest` 是相对安装根的路径，统一成平台路径；`..` 已在进入前挡掉。
fn kuro_target_path(target: &Path, dest: &str) -> PathBuf {
    let mut path = target.to_path_buf();
    for part in dest.replace('\\', "/").split('/') {
        if !part.is_empty() && part != "." && part != ".." {
            path.push(part);
        }
    }
    path
}


// ---------------- 鹰角（分卷 zip）安装 ----------------

/// 鹰角的整包是若干个 `*.zip.001…NNN` 分卷：先全部下下来，再拼成一个 zip 解压。
/// 下载走分卷缓存目录，装完就把缓存删掉（几十 GB，留着没意义）。
pub fn run_hypergryph_install(
    manager: Arc<TaskManager>,
    handle: Arc<TaskHandle>,
    latest: crate::hypergryph::Latest,
    target_dir: PathBuf,
    agent: ureq::Agent,
    concurrency: usize,
    limit: SharedLimit,
    sink: EventSink,
) {
    let key = handle.key.clone();
    let result = hypergryph_install_inner(
        &handle, &latest, &target_dir, &agent, concurrency, &limit, &sink,
    );

    match &result {
        Ok(()) => {
            handle.end_phase(PHASE_COMPLETED);
            let _ = sink(handle.event(&format!("{} 已就绪", latest.version), 0));
        }
        Err(err) if err.code == "cancelled" => {
            handle.end_phase(PHASE_CANCELLED);
            let _ = sink(handle.event(&err.message, 0));
        }
        Err(err) => {
            handle.end_phase(PHASE_FAILED);
            let _ = sink(handle.event(&err.message, 0));
            crate::log_line(&format!("安装 {key} 失败: {err}"));
        }
    }
    manager.remove(handle.id);
}

fn hypergryph_install_inner(
    handle: &Arc<TaskHandle>,
    latest: &crate::hypergryph::Latest,
    target_dir: &Path,
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    let total = latest.download_size();
    handle.begin_phase(PHASE_DOWNLOADING, total);
    let _ = sink(handle.event("开始下载", 0));

    let dir = crate::config::download_dir()
        .join(&handle.key)
        .join(format!("hg-{}", latest.version));
    fs::create_dir_all(&dir)?;
    let parts: Vec<PathBuf> = (0..latest.packs.len())
        .map(|index| dir.join(format!("part_{index:03}.zip.part")))
        .collect();
    download_packs(handle, &latest.packs, &parts, agent, concurrency, limit, sink)?;
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }

    handle.begin_phase(PHASE_EXTRACTING, 1);
    let _ = sink(handle.event("正在解压", 0));
    let staging = staging_dir(target_dir);
    extract_archive(handle, &parts, &staging)?;

    swap_into_place(&staging, target_dir)?;
    remember_install(&handle.key, target_dir);
    // 分卷缓存用完就删：这是几十 GB
    let _ = fs::remove_dir_all(&dir);

    crate::log_line(&format!(
        "{} 安装完成（鹰角 {}），目标 {}",
        handle.key,
        latest.version,
        target_dir.display()
    ));
    Ok(())
}

fn download_packs(
    handle: &Arc<TaskHandle>,
    packs: &[crate::hypergryph::Pack],
    parts: &[PathBuf],
    agent: &ureq::Agent,
    concurrency: usize,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    let cursor = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let first_error: Mutex<Option<CoreError>> = Mutex::new(None);
    let workers = concurrency.clamp(1, 8);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if stop.load(Ordering::SeqCst) || handle.is_cancelled() {
                    break;
                }
                let index = cursor.fetch_add(1, Ordering::SeqCst);
                let Some(pack) = packs.get(index) else {
                    break;
                };
                if let Err(err) = download_one_pack(handle, pack, &parts[index], agent, limit, sink) {
                    let mut slot = first_error.lock().unwrap_or_else(|err| err.into_inner());
                    if slot.is_none() {
                        *slot = Some(err);
                    }
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().unwrap_or_else(|err| err.into_inner()) {
        return Err(err);
    }
    if handle.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    Ok(())
}

fn download_one_pack(
    handle: &Arc<TaskHandle>,
    pack: &crate::hypergryph::Pack,
    path: &Path,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
) -> Result<()> {
    // 已经下好且大小对得上：算进进度直接跳过（断点续传）
    if path.is_file() && fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) == pack.size {
        handle.done.fetch_add(pack.size, Ordering::SeqCst);
        return Ok(());
    }
    // 用固定后缀，别用 with_extension：分卷路径本身就以 .part 结尾
    let part = path.with_file_name(format!(
        "{}.download",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pack".to_string())
    ));
    let mut last_error: Option<CoreError> = None;

    for attempt in 1..=MAX_ATTEMPTS {
        if handle.is_cancelled() {
            let _ = fs::remove_file(&part);
            return Err(CoreError::cancelled());
        }
        let mut read_total = 0u64;
        match transfer_pack(handle, &pack.url, &part, agent, limit, sink, &mut read_total) {
            Ok(()) => {
                if read_total == pack.size {
                    let digest = md5_file(&part)?;
                    if pack.md5.is_empty() || digest.eq_ignore_ascii_case(&pack.md5) {
                        let _ = fs::remove_file(path);
                        fs::rename(&part, path)?;
                        return Ok(());
                    }
                    last_error = Some(CoreError::network(format!(
                        "{} 校验失败：期望 {}，实际 {digest}",
                        path.display(),
                        pack.md5
                    )));
                } else {
                    last_error = Some(CoreError::network(format!(
                        "{} 大小不符：期望 {}，实际 {read_total}",
                        path.display(),
                        pack.size
                    )));
                }
                let _ = fs::remove_file(&part);
            }
            Err(err) if err.code == "cancelled" => {
                let _ = fs::remove_file(&part);
                return Err(err);
            }
            Err(err) => {
                last_error = Some(err);
                let _ = fs::remove_file(&part);
                // 这次读到的字节已经算进进度，退回去
                handle
                    .done
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |done| {
                        Some(done.saturating_sub(read_total))
                    })
                    .ok();
                std::thread::sleep(Duration::from_millis(800 * attempt as u64));
            }
        }
    }

    Err(last_error.unwrap_or_else(|| CoreError::network("分卷下载失败")))
}

fn transfer_pack(
    handle: &Arc<TaskHandle>,
    url: &str,
    part: &Path,
    agent: &ureq::Agent,
    limit: &SharedLimit,
    sink: &EventSink,
    read_total: &mut u64,
) -> Result<()> {
    let response = agent
        .get(url)
        .call()
        .map_err(|err| CoreError::network(format!("请求失败 {url}: {err}")))?;
    let mut reader = response.into_reader();
    let mut file = File::create(part)?;
    let mut buffer = vec![0u8; READ_BUFFER];
    let mut last_at = Instant::now();
    let mut last_done = handle.done.load(Ordering::SeqCst);

    loop {
        if handle.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|err| CoreError::network(format!("读取 {url} 失败: {err}")))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        *read_total += read as u64;
        handle.done.fetch_add(read as u64, Ordering::SeqCst);
        if let Ok(mut limiter) = limit.lock() {
            limiter.throttle(read as u64);
        }
        if last_at.elapsed() >= PROGRESS_INTERVAL {
            let done = handle.done.load(Ordering::SeqCst);
            let seconds = last_at.elapsed().as_secs_f64().max(0.001);
            let speed = (done.saturating_sub(last_done)) as f64 / seconds;
            let _ = sink(handle.event("", speed as u64));
            last_at = Instant::now();
            last_done = done;
        }
    }
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod hypergryph_tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;

    fn serve(routes: HashMap<String, Vec<u8>>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line == "\r\n" || line == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let raw = request_line.split_whitespace().nth(1).unwrap_or("/");
                let path = raw.split('?').next().unwrap_or("/").trim_start_matches('/');
                match routes.get(path) {
                    Some(body) => {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
            }
        });
        port
    }

    #[test]
    fn pack_download_verifies_md5_and_skips_when_ready() {
        let body: Vec<u8> = (0..=255u8).cycle().take(300_000).collect();
        let mut routes = HashMap::new();
        routes.insert("part001".to_string(), body.clone());
        let port = serve(routes);

        let mut hasher = Md5::new();
        hasher.update(&body);
        let md5 = hex_lower(&hasher.finalize());

        let pack = crate::hypergryph::Pack {
            url: format!("http://127.0.0.1:{port}/part001"),
            md5,
            size: body.len() as u64,
        };
        let agent = ureq::AgentBuilder::new().build();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("part_000.zip");
        let sink: EventSink = Arc::new(|_| {});
        let handle = Arc::new(TaskHandle::new(1, "endfield_cn".to_string(), "install".to_string()));

        download_one_pack(&handle, &pack, &path, &agent, &new_limit(0), &sink).unwrap();
        assert_eq!(fs::read(&path).unwrap(), body);

        // 第二次：大小对得上，直接跳过（不会重复下载）
        let before = handle.done.load(Ordering::SeqCst);
        let handle2 = Arc::new(TaskHandle::new(2, "endfield_cn".to_string(), "install".to_string()));
        download_one_pack(&handle2, &pack, &path, &agent, &new_limit(0), &sink).unwrap();
        assert_eq!(handle2.done.load(Ordering::SeqCst), before);
    }
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    #[test]
    fn zero_means_unlimited() {
        let mut limit = RateLimit::new(0);
        let started = Instant::now();
        limit.throttle(16 * 1024 * 1024);
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn throttle_holds_the_average_rate() {
        let mut limit = RateLimit::new(1024); // 1 MB/s
        let started = Instant::now();
        limit.throttle(256 * 1024); // 256 KB 应该等 ~250ms
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(180), "{elapsed:?}");
        assert!(elapsed <= Duration::from_millis(900), "{elapsed:?}");
    }
}

#[cfg(test)]
mod kuro_tests {
    use super::*;

    #[test]
    fn kuro_target_path_joins_relative_dest() {
        let root = PathBuf::from(r"D:\games\Wuthering Waves");
        assert_eq!(
            kuro_target_path(&root, "Client/Binaries/Win64/cgsdk.dll"),
            root.join("Client").join("Binaries").join("Win64").join("cgsdk.dll")
        );
        assert_eq!(kuro_target_path(&root, "Wuthering Waves.exe"), root.join("Wuthering Waves.exe"));
    }

    #[test]
    #[ignore = "需要访问库洛 CDN；仅用于本机联调"]
    fn live_download_smallest_kuro_file_matches_manifest() {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build();
        let index = crate::kuro::fetch_index(&agent, crate::catalog::KURO_WUWA_CN_INDEX).unwrap();
        let (cdn, files) = crate::kuro::fetch_files(&agent, &index).unwrap();
        let file = files
            .iter()
            .filter(|file| file.size > 20_000)
            .min_by_key(|file| file.size)
            .expect("应当有可下载文件")
            .clone();

        let dir = tempfile::tempdir().unwrap();
        let handle = Arc::new(TaskHandle::new(1, "wuwa_cn".to_string(), "install".to_string()));
        let sink: EventSink = Arc::new(|_| {});
        let path = kuro_target_path(dir.path(), &file.dest);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let part = path.with_file_name(format!(
            "{}.part",
            path.file_name().unwrap().to_string_lossy()
        ));

        let url = crate::kuro::file_url(&cdn, &file.base_url, &file.dest);
        fetch_kuro_file(&handle, &url, &part, &file, &agent, &new_limit(0), &sink).unwrap();
        assert_eq!(md5_file(&part).unwrap(), file.md5);
        assert_eq!(fs::metadata(&part).unwrap().len(), file.size);
    }
}


#[cfg(test)]
mod kuro_e2e_tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;

    /// 极简静态文件服务：只认 GET；顺便统计每个路径被请求了几次（用来验证「已就绪就跳过」）。
    fn serve(routes: HashMap<String, Vec<u8>>) -> (u16, Arc<Mutex<HashMap<String, usize>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
        let hits_in_thread = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line == "\r\n" || line == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let raw_path = request_line.split_whitespace().nth(1).unwrap_or("/");
                let path = raw_path.split('?').next().unwrap_or("/").trim_start_matches('/');
                *hits_in_thread
                    .lock()
                    .unwrap()
                    .entry(path.to_string())
                    .or_insert(0) += 1;

                match routes.get(path) {
                    Some(body) => {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
            }
        });
        (port, hits)
    }

    fn md5_hex(bytes: &[u8]) -> String {
        let mut hasher = Md5::new();
        hasher.update(bytes);
        hex_lower(&hasher.finalize())
    }

    #[test]
    fn cancel_aborts_the_sync_before_writing_anything() {
        let body = vec![7u8; 512 * 1024];
        let manifest = format!(
            r#"{{"resource":[{{"dest":"a.bin","md5":"{}","size":{}}}]}}"#,
            md5_hex(&body),
            body.len()
        );
        let mut routes = HashMap::new();
        routes.insert("indexFile.json".to_string(), manifest.into_bytes());
        routes.insert("zip/a.bin".to_string(), body);
        let (port, _hits) = serve(routes);

        let plan = crate::kuro::KuroPlan {
            version: "9.9.9".to_string(),
            cdn: vec![format!("http://127.0.0.1:{port}")],
            packs: vec![crate::kuro::PackSpec {
                name: "common".to_string(),
                version: "9.9.9".to_string(),
                index_file: "indexFile.json".to_string(),
                base_url: "zip/".to_string(),
                size: 512 * 1024,
            }],
        };
        let agent = ureq::AgentBuilder::new().build();
        let dir = tempfile::tempdir().unwrap();
        let sink: EventSink = Arc::new(|_| {});
        let handle = Arc::new(TaskHandle::new(7, "wuwa_cn".to_string(), "install".to_string()));
        handle.cancel();

        let err = kuro_sync_files(&handle, &plan, dir.path(), &agent, 2, &new_limit(0), &sink)
            .unwrap_err();
        assert_eq!(err.code, "cancelled");
        assert!(!dir.path().join("a.bin").exists(), "取消后不应该落盘");
    }

    #[test]
    fn kuro_sync_downloads_verifies_and_skips_ready_files() {
        let a = b"hello kuro".to_vec();
        let b: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();

        let manifest = format!(
            r#"{{"resource":[
                {{"dest":"a.txt","md5":"{}","size":{}}},
                {{"dest":"sub/b.bin","md5":"{}","size":{}}}
            ]}}"#,
            md5_hex(&a),
            a.len(),
            md5_hex(&b),
            b.len()
        );

        let mut routes = HashMap::new();
        routes.insert("indexFile.json".to_string(), manifest.into_bytes());
        routes.insert("zip/a.txt".to_string(), a.clone());
        routes.insert("zip/sub/b.bin".to_string(), b.clone());

        let (port, hits) = serve(routes);
        let plan = crate::kuro::KuroPlan {
            version: "9.9.9".to_string(),
            cdn: vec![format!("http://127.0.0.1:{port}")],
            packs: vec![crate::kuro::PackSpec {
                name: "common".to_string(),
                version: "9.9.9".to_string(),
                index_file: "indexFile.json".to_string(),
                base_url: "zip/".to_string(),
                size: (a.len() + b.len()) as u64,
            }],
        };
        let agent = ureq::AgentBuilder::new().build();
        let dir = tempfile::tempdir().unwrap();
        let sink: EventSink = Arc::new(|_| {});

        // 第一次：两个文件都该下下来并校验通过
        let handle = Arc::new(TaskHandle::new(1, "wuwa_cn".to_string(), "install".to_string()));
        kuro_sync_files(&handle, &plan, dir.path(), &agent, 2, &new_limit(0), &sink).unwrap();
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), a);
        assert_eq!(fs::read(dir.path().join("sub").join("b.bin")).unwrap(), b);
        assert_eq!(hits.lock().unwrap().get("zip/a.txt").copied(), Some(1));

        // 第二次：大小对得上，直接跳过，不再请求文件本身
        let handle2 = Arc::new(TaskHandle::new(2, "wuwa_cn".to_string(), "install".to_string()));
        kuro_sync_files(&handle2, &plan, dir.path(), &agent, 2, &new_limit(0), &sink).unwrap();
        assert_eq!(hits.lock().unwrap().get("zip/a.txt").copied(), Some(1));

        // 把文件改坏（大小不符）：下一次应该重下并恢复
        fs::write(dir.path().join("a.txt"), b"broken").unwrap();
        let handle3 = Arc::new(TaskHandle::new(3, "wuwa_cn".to_string(), "install".to_string()));
        kuro_sync_files(&handle3, &plan, dir.path(), &agent, 2, &new_limit(0), &sink).unwrap();
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), a);
        assert_eq!(hits.lock().unwrap().get("zip/a.txt").copied(), Some(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk_for(bytes: &[u8], name: &str, dir: &Path) -> (PackageChunk, PathBuf) {
        let part = dir.join(name);
        fs::write(&part, bytes).unwrap();
        let md5 = md5_file(&part).unwrap();
        (
            PackageChunk {
                url: "https://invalid.local/none".into(),
                md5,
                size: bytes.len() as u64,
            },
            part,
        )
    }

    #[test]
    fn md5_matches_known_vector() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.bin");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(md5_file(&path).unwrap(), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn verify_accepts_matching_and_deletes_mismatching() {
        let dir = tempfile::tempdir().unwrap();
        let handle = TaskHandle::new(1, "hk4e_cn".into(), "install".into());
        let (chunk, part) = chunk_for(b"payload", "1.part", dir.path());
        assert!(verify_chunk(&handle, &chunk, &part, 7, false).is_ok());
        assert!(part.exists());

        let bad = PackageChunk {
            md5: "00000000000000000000000000000000".into(),
            ..chunk
        };
        assert_eq!(
            verify_chunk(&handle, &bad, &part, 7, false)
                .unwrap_err()
                .code,
            "checksum"
        );
        assert!(!part.exists(), "校验失败必须删除残卷");
    }

    #[test]
    fn failed_verification_only_rolls_back_its_own_bytes() {
        // 另一个分卷已经下了 1000 字节，本卷只贡献了 7 字节
        let dir = tempfile::tempdir().unwrap();
        let handle = TaskHandle::new(4, "hk4e_cn".into(), "install".into());
        handle.done.store(1007, Ordering::SeqCst);
        let (chunk, part) = chunk_for(b"payload", "1.part", dir.path());
        let bad = PackageChunk {
            md5: "00000000000000000000000000000000".into(),
            ..chunk
        };
        assert_eq!(
            verify_chunk(&handle, &bad, &part, 7, false)
                .unwrap_err()
                .code,
            "checksum"
        );
        assert_eq!(
            handle.done.load(Ordering::SeqCst),
            1000,
            "不得扣掉其他分卷的进度"
        );
    }

    #[test]
    fn precounted_chunk_rolls_back_whole_size() {
        // 上次会话下完的整卷如果校验失败，要扣掉整卷，否则进度永久偏高
        let dir = tempfile::tempdir().unwrap();
        let handle = TaskHandle::new(5, "hk4e_cn".into(), "install".into());
        handle.done.store(700, Ordering::SeqCst);
        let (chunk, part) = chunk_for(&vec![0u8; 700], "1.part", dir.path());
        let bad = PackageChunk {
            md5: "00000000000000000000000000000000".into(),
            ..chunk
        };
        assert_eq!(
            verify_chunk(&handle, &bad, &part, 0, true)
                .unwrap_err()
                .code,
            "checksum"
        );
        assert_eq!(handle.done.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn swap_replaces_old_install_and_clears_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Genshin Impact Game");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("old.txt"), b"old").unwrap();
        let staging = staging_dir(&target);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("new.txt"), b"new").unwrap();

        swap_into_place(&staging, &target).unwrap();

        assert!(target.join("new.txt").exists(), "新目录应就位");
        assert!(!target.join("old.txt").exists(), "旧文件不应残留");
        assert!(!backup_dir(&target).exists(), "备份目录应被清理");
        assert!(!staging.exists());
    }

    #[test]
    fn swap_into_missing_target_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nap_game");
        let staging = staging_dir(&target);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("a.txt"), b"a").unwrap();

        swap_into_place(&staging, &target).unwrap();
        assert!(target.join("a.txt").exists());
        assert!(!backup_dir(&target).exists());
    }

    #[test]
    fn staging_dir_sits_next_to_target() {
        let target = PathBuf::from(r"D:\games\Genshin Impact Game");
        assert_eq!(
            staging_dir(&target),
            PathBuf::from(r"D:\games\Genshin Impact Game.staging")
        );
    }

    #[test]
    fn extract_rejects_zip_slip_paths() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("evil.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"pwned").unwrap();
            writer.finish().unwrap();
        }

        let handle = TaskHandle::new(2, "hk4e_cn".into(), "install".into());
        let staging = dir.path().join("staging");
        extract_archive(&handle, &[zip_path], &staging).unwrap();

        assert!(!staging.join("../escaped.txt").exists());
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[test]
    fn extract_writes_files_and_nested_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("ok.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("a/b.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"hello").unwrap();
            writer.finish().unwrap();
        }

        let handle = TaskHandle::new(3, "hk4e_cn".into(), "install".into());
        let staging = dir.path().join("staging");
        extract_archive(&handle, &[zip_path], &staging).unwrap();

        let mut text = String::new();
        File::open(staging.join("a/b.txt"))
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");
        assert_eq!(handle.done.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cancel_stops_download_phase_early() {
        let manager = Arc::new(TaskManager::new());
        let handle = manager.create("hk4e_cn", "install");
        handle.cancel();
        assert!(handle.is_cancelled());
        assert!(manager.cancel(handle.id));
        assert!(!manager.cancel(999));
    }
}
