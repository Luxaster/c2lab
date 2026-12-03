# FFI 契约（C# ↔ Rust）

C# 与 Rust 编译期互不校验，字段改动只能靠这份文档保持两边同步。

## 调用通道

```
C#  CoreClient.CallAsync(cmd, args)
        │  NativeCore.Call(string json) → IntPtr
        ▼
Rust  #[no_mangle] extern "C" fn ml_call(ptr: *const c_char) -> *mut c_char
```

- 入参出参都是 UTF-8 C 字符串，内容是 JSON
- 每次调用独立；会话状态在 Rust 的全局 `state()` 里
- C# 拿到指针后立刻转字符串并 `ml_free`，不能长期持有
- 导出函数三个：`ml_call`、`ml_free`、`ml_set_event_callback`

## 包络

请求：

```json
{"cmd": "game.launch", "args": {"key": "hk4e_cn"}}
```

成功：

```json
{"ok": true, "data": { ... }}
```

失败：

```json
{"ok": false, "error": {"code": "install_root_required", "message": "请先选择安装目录"}}
```

## 错误码

`code` 机器可读且稳定；`message` 只给人看，不要用它做分支。

| code | 含义 |
|---|---|
| `invalid_argument` | 参数缺失、类型不对、未知 key |
| `not_found` | 找不到条目、路径或文件 |
| `network` | 请求失败、超时、非 2xx |
| `io` | 读写磁盘失败、权限不足 |
| `internal` | 内部矛盾 |
| `cancelled` | 用户取消（前端应静默处理） |
| `decode` | JSON / protobuf 解析失败 |
| `archive` | zip 处理失败 |
| `install_root_required` | 没配安装根目录 |
| `region_conflict` | 目录被另一区服占用 |
| `elevation_required` | 需要管理员权限 |
| `task_running` | 有下载任务在跑，拒绝操作 |
| `disk_space` | 磁盘空间不足 |
| `panic` | FFI 兜底捕获的 panic |

## 命令表

23 条。`args` 为空表示可以省略整个字段。

| 命令 | 参数 | 返回 |
|---|---|---|
| `core.info` | — | `{version, dataDir, artSetVersion, language}` |
| `settings.get` | — | `Settings` |
| `settings.update` | `{patch: Partial<Settings>}` | 合并后的 `Settings` |
| `catalog.list` | — | `TileDto[]` |
| `catalog.refresh` | `{keys?: string[]}` | 刷新后的 `TileDto[]`，单条失败挂在 `error` |
| `assets.ensure` | — | `{logos, backgrounds, icons, names, failures, syncedAt}` |
| `assets.local` | — | 与 `assets.ensure` 同形，只读本地缓存，不联网 |
| `game.content` | `{key, force?: bool}` | `{banners[], posts[], media[]}` |
| `game.bannerImage` | `{key, url, index?: number}` | `{path}` |
| `game.launch` | `{key}` | `{running: bool}` |
| `game.running` | `{key}` | `{running: bool}` |
| `game.runningAll` | — | `{ "<key>": bool, ... }` |
| `game.uninstall` | `{key}` | `{removed, via?, path, leftover?, failure?}` |
| `library.setPath` | `{key, path}` | 更新后的 `TileDto` |
| `library.clearPath` | `{key}` | 更新后的 `TileDto` |
| `shell.openLink` | `{url}` | `null` |
| `shell.reveal` | `{key}` | `null` |
| `task.install` | `{key}` | `{taskId, version, engine?}`（异步） |
| `task.cancel` | `{taskId}` 或 `{key}` | `null` |
| `task.list` | — | `TaskSummaryDto[]` |
| `cache.info` | — | `{path, bytes, files}` |
| `cache.clear` | — | `{freedBytes, files}` |
| `app.uninstall` | — | `{removed: true}` |

## 约定

1. **命令名不设别名**，改名即破坏性变更，需同步 `CoreClient`、本文档。
2. **返回结构只增不减**：新增字段安全（C# 忽略多余字段），删字段要先清掉 C# 引用。
3. **`task.install` 是异步的**：立即返回 `taskId`，进度通过事件回调推送。
4. **panic 不跨边界**：`ffi.rs` 用 `catch_unwind` 兜底，改动时不要删。

## 素材加载顺序

1. C# 调 `assets.local`：读 `cache/assets.json`（没有清单就扫 `cache/icons|logos|backgrounds`），当场铺图，不联网。
2. C# 再调 `assets.ensure`：联网刷新，成功时重写清单；单张失败保留旧路径。

素材文件名固定为 `cache/{icons|logos|backgrounds}/{catalog key}-{urlMd5}.{ext}`，否则第 1 步扫不到。清单文件走 `.tmp` → rename 原子写。

## 进度回调

Rust 通过函数指针推送 `TaskEvent`，C# 注册后在 `DispatcherQueue` 上转 UI 线程。

进度上报做了时间片节流（约 100 ms 或跨 1% 才发一次），改这个会直接影响 UI 流畅度。
