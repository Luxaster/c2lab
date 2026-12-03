# 架构说明

## 分层

```
┌──────────────────────────────────────────────┐
│ c2Lab.App  (C# / WinUI 3, 自包含非打包)     │
│  View  ──  MainWindow（格子游戏框 + 大图）/ DetailPane（信息栏）│
│  VM    ──  Main / Tile / GameGroup / Content   │
│  Svc   ──  CoreClient（异步 + UI 线程编组）     │
└───────────────────┬──────────────────────────┘
                    │ P/Invoke：JSON 字符串 + 事件回调
┌───────────────────▼──────────────────────────┐
│ c2lab_core.dll  (Rust, cdylib)             │
│  ffi      ── 单入口分发、panic 兜底            │
│  commands ── 命令实现（catalog/scan/launch…）  │
│  api      ── HoYoPlay 接口 + 容错解析          │
│  install  ── 注册表 / 目录 / config.ini 探测    │
│  task     ── 下载·校验·解包（多线程）           │
│  launch   ── 进程启动与存活检测                 │
│  config   ── 设置持久化（原子写）               │
└──────────────────────────────────────────────┘
```

前端不持有任何业务状态：所有状态以 JSON 从 Rust 取回，前端只做渲染与交互。这样「国服 / 国际服」的差异全部收敛在 Rust 的 `catalog` 表里，加一个区服只需要加一行数据。

## 为什么用 JSON 字符串做 FFI

结构体跨语言映射需要 `[StructLayout]` + 手写封送，字段一改两边都要改。JSON 单入口 (`ml_call`) 的代价是一次序列化，换来的是：

- ABI 只有 3 个符号，稳定；
- 新增命令不需要改 ABI；
- 错误、可选字段用 JSON 天然表达；
- 前端可以直接看到原始报文，排查问题快。

代价是需要 `ml_free` 严格配对释放，且 C# 侧必须在复制后立即释放（见 `NativeCore.Invoke`）。

## 关键数据模型

`(game, region)` 是最小单位，`biz` 作为主键：

| key | 游戏 | 区服 | exe |
| --- | --- | --- | --- |
| hk4e_cn / hk4e_global | 原神 | 国服 / 国际服 | YuanShen.exe / GenshinImpact.exe |
| hkrpg_cn / hkrpg_global | 崩坏：星穹铁道 | 国服 / 国际服 | StarRail.exe |
| nap_cn / nap_global | 绝区零 | 国服 / 国际服 | ZenlessZoneZero.exe |
| bh3_cn / bh3_global | 崩坏3 | 国服 / 国际服 | BH3.exe |
| hyg_cn / hyg_global | 星布谷地 | 国服 / 国际服 | PetitPlanet.exe |

同一游戏的两个服是两条完全独立的记录：独立安装目录、独立版本、独立进程。这就是「无需切换启动器」的实现方式——不是切换，而是并存。

## 单页布局：格子游戏框 + 右侧信息栏

UI 展示层用 `GameGroupViewModel` 把同一 `game` 的两个 `TileViewModel` 组成一块游戏框；底层状态仍只存在 `Tiles` 中，不复制第二份安装状态。`ActiveTile` 是这块框当前显示的那一服，`TileViewModel` 只被引用、不被复制。

主界面只有一页，两列（全部直角，无 `CornerRadius`）：

| 区域 | 内容 |
| --- | --- |
| 左 `*` | 两段。上段是 `Canvas` 图标区：列数 = 面板宽 / 84 取整（6～16），格边长 = 面板宽 / 列数，框内缩 3、相邻框缝 6——于是 3 个小图标并排正好等于一块大图标（2 格）。每块框带格坐标 `SlotColumn/SlotRow`，默认行优先、从左往右横着排，一行排满再换下一行，可按住拖动换位（落点必须与另一块图标共边、且不许压住最右端的活动框），位置存 `ui-state.json`。**小图活动框**（原轮播图）高 = 一块大图标边长、宽按活动图比例，摆在图标栏最右端、与图标同一条带子；翻页横向滑动（两张 `Image` 叠放，合成层 `Offset.X` 动画滑 360 ms，`Clip` 裁在框内；新图未解码就先等它出来再滑，避免滑进空白），6 秒自动轮播与左右方按钮走同一条路径，图片先读磁盘缓存再换新。下段是**大图显示框**：按主视觉比例在可用区域里取最大、居中，图下不垫任何压暗层，未加载时整块隐藏 |
| 右 `340` | **信息栏**：头部游戏名（22 号 SemiBold）+ 主色竖条 + 区服名 + 区服切换按钮；中间活动 / 公告 / 资讯 / 常用入口是平铺行（悬停一层淡底），本地安装用分割线隔开；底部是一个独立方框「下载、设置、更新栏」（主按钮 + 42×42 方形更新按钮 + 42×42 方形设置按钮，再一行打开/指定目录） |

标题栏只剩品牌、当前游戏和刷新按钮：切服与设置都进了信息栏，主界面上不再有第二个页面。

交互集中在 `MainViewModel`：

1. 点游戏框 → `SelectGroup`，把 `SelectedTile` 换成该框记着的 `ActiveTile`。
2. 点信息栏头部的切换按钮 → `ToggleRegion`，`group.NextRegion()` 取另一服，同时更新 `ActiveTile` 与 `SelectedTile`。
3. 右键游戏框 → `SetTileSize(group, size)`，改 `TileSize` 后重建一次面板（跨格尺寸要重算）。
4. 按住游戏框拖动 → 松手按落点算格坐标，`CanDrop` 要求「不压住别的图标 + 至少有一边紧挨着另一块」，成立才写 `GameGroupViewModel.SlotColumn/SlotRow` 并 `UiStateStore.RememberSlot`，否则弹回原处。
5. `OnSelectedTileChanged` 负责三件副作用：同步各框 `IsActive`/`ActiveTile`、写 `UiStateStore`、按新条目重算大图与信息栏。
6. 启动落点由 `ResolveStartTile` 决定：`UiStateStore` 里记着的键 → 任一已安装条目 → 第一条。
7. 游戏框在 `MainWindow.xaml.cs` 里建：`VariableSizedWrapGrid` 摆不出手绘形状、也做不了自由拖动，所以图标区改用 `Canvas` 绝对定位，按 `ViewModel.Groups` 直接建 `Button` 并 `Canvas.SetLeft/SetTop`；`Groups.CollectionChanged` 一到就重铺（异步加载，先到的只能是空面板）。框里的图标 / 选中描边 / 状态字都用 classic `Binding` 绑到 `GameGroupViewModel`，重建也不会丢状态。面板尺寸变化（`CanvasHost.SizeChanged`）时重算列数与格边长并重铺，`HeroHost.SizeChanged` 时重算大图尺寸。

### 三档尺寸

`GameTileSize { Large, Medium, Small }` 决定跨格：大 2×2、中 1×2 竖长、小 1×1；图标边长按真实格算（跨格数 × 格边长 − 内缩）。**默认全部小图标**，右键菜单三项单选（当前项打勾），尺寸不落盘（摆放位置落盘）。

`--screenshot`（主界面）、`--screenshot-mixed`（大 / 中 / 小混排）、`--screenshot-second`（选第二款游戏）、`--screenshot-picker`（切服后）是自检入口；取景前会等 `Groups`、`Content.HasContent`、全部图标与主视觉都真正到位（最多 150 秒）再拍。

`UiStateStore` 把「上次看的是哪款游戏、哪个区服、图标摆在哪一格」写到 `%LOCALAPPDATA%\c2Lab\ui-state.json`（`{ LastGame, Regions: { game: tileKey }, Slots: { game: "列,行" } }`），读写异常一律吞掉：它只影响落点与摆放，不该让启动失败。

轮播图另有一层界面侧缓存 `BannerCacheStore`（`cache/banners/index.json`）：记每个区服上一次成功显示的图（本地路径 + 链接 + 顺序）。切服 / 刷新 / 冷启动时先用它把画面铺上，新图落盘后原地替换同一格（路径相同就跳过），因此不会出现「先空一片再闪一下」。

## 语言与官方字标

`lang.rs` 用 `GetUserDefaultUILanguage` 拿 LANGID，`map_langid` 纯函数映射到 HoYoPlay 语言标签（`zh-cn` / `zh-tw` / `en-us` / `ja-jp` / `ko-kr` / `es-es` / `fr-fr` / `ru-ru` / `th-th` / `vi-vn` / `de-de` / `id-id` / `pt-pt`）。`for_region` 决定实际语言：国服固定 `zh-cn`，国际服跟随系统。

`ApiEndpoint` 不再写死 `language`，三个 URL 构造函数都改为接收语言参数，`fetch_basic_info` / `fetch_packages` / `fetch_content` 内部统一走 `lang::for_region`。

字标与版本大图都来自 `getGames`（`display.logo` / `display.name` / `display.background`），不是 `getAllGameBasicInfo` 的 `backgrounds[].icon`——后者实测是活动 CTA 按钮图（「版本资讯」「查看热点」）。`assets.ensure` 对 CN/Global 各调一次 `getGames`，把 `display.logo` 落到 `%LOCALAPPDATA%\c2Lab\cache\logos\{key}-{urlMd5}.png`、`display.background` 落到 `cache\backgrounds\{key}-{urlMd5}.{ext}`（按 `Content-Type` 判 png / jpg / webp），单图上限 16 MiB。

前端按「界面语言优先、官方缺失则用国服字标代位」的规则给磁贴挂图：中文界面下四块磁贴都是中文 LOGO，国际服原神官方没有中文字标，用国服「原神」顶上，区服差异由切换条表达。状态栏显示当前素材语言，便于核对。

大图是 webp，靠系统 `Microsoft.WebpImageExtension` 解码；`BitmapImage.ImageFailed` 会被记进日志，中间的视觉由 `Hero` 为空时露出的主色渐变兜底，所以缺扩展的机器上只是少一张图，不会空白或崩溃。

前端有一个 XAML 坑值得记住：`x:Bind` 对「先 null 后赋值」的嵌套路径不会补订阅子属性。主界面上的大图与右栏都挂在 `SelectedTile`/`Tile` 这类「启动时先为 null」的路径上，因此一律改为「依赖属性或 `PropertyChanged` 变化后由代码/`ObservableProperty` 重新赋值」：`Hero`、`HeroName`、`HeroRegion`、`HeroMeta`、`HeroFacts` 全部由 `MainViewModel.ApplyHero` 一次性算好，视图只绑扁平的 VM 属性。

## 官方活动内容

`game.content` 调用 `getGameContent`，把官方响应归一化为：

- `banners[]`：本地可缓存的活动图与跳转链接；
- `posts[]`：`POST_TYPE_ACTIVITY / ANNOUNCE / INFO` 归一化为 `activity / announce / info`；
- `media[]`：米游社、充值中心等常用入口。

内容在核心侧缓存 15 分钟，网络失败时回退旧缓存；手动刷新传 `force: true` 绕过缓存。`game.bannerImage` 以「序号 + URL MD5」为文件名缓存，换活动图不会误用旧图，单图限制 16 MiB；前端最多展示 6 张并用代次号丢弃慢请求，避免快速切换区服时旧内容覆盖新选择。`shell.openLink` 仅允许 HTTP(S)，用系统默认浏览器打开链接。

## 安装目录探测顺序

1. 用户手动指定（`settings.paths[key]`，最高优先级）
2. 注册表：`HKLM/HKCU\SOFTWARE\miHoYo\<游戏>` 等候选键的 `InstallPath` / `GameInstallPath`，以及枚举 `SOFTWARE\miHoYo` / `SOFTWARE\Cognosphere` 下所有子键的值
3. 常见目录：`<root>\<游戏文件夹>`、`<root>\<游戏文件夹>\Game`，root 取自设置与 `Program Files` 下的 HoYoPlay / miHoYo Launcher
4. 校验：目录内存在对应 exe 才算命中，并读取 `config.ini` 的 `game_version`

探测是 best-effort：官方改注册表结构时只会「探测不到」，不会崩，用户可以手动指定。

### 区服归属（同一目录不能算两次）

星铁 / 绝区零 / 崩 3 的国服与国际服**共用一个 exe 名**，光看 exe 无法区分，所以探测结果不是 `Option<InstallState>` 而是：

```rust
Detection { state: Option<InstallState>, conflict: Option<&'static str> }
```

判定分三档：

| 来源 | 归属依据 | 是否可信 |
| --- | --- | --- |
| 手动指定 | 用户自己选的 | 永远可信，不报冲突 |
| 注册表 | 键名：`SOFTWARE\Cognosphere\*` = 国际服，`SOFTWARE\miHoYo\*` = 国服 | 可信 |
| 目录扫描 | 无 | 若另一个区服的同名 exe 也命中该目录（或对方已绑定该目录），报 `conflict` |

`Detection::installed()` 在 `conflict` 非空时返回 `None`：**两张磁贴都不会显示「已安装」**，界面提示「区服待确认」，启动与安装按钮禁用，用户点「指定目录」确认归属后，该目录写进 `settings.paths`，从此优先级最高。

这样做的理由：宁可让用户多点一次，也不能让国际服磁贴把国服的目录当成自己的——后者会直接破坏「两个服互不干扰」这个产品前提。

## 下载与安装

主路径是 Sophon 分块（`crates/core/src/sophon.rs`），旧的分卷 zip 只在 Sophon 不可用时兜底。

- 版本：`getGameBranches` 的 `main.tag`（关系 `package_id`、`password`、`branch`）
- 清单：`downloader/sophon_chunk/api/getBuild?branch=&package_id=&password=[&tag=]`，按 `matching_field == "game"` 取游戏本体那一份
- manifest：`{manifest_download.url_prefix}/{url_suffix}/{id}`，zstd 解压后是 protobuf（`SophonManifestProto`），给出资产表：路径、类型（0 文件 / 64 目录）、大小、MD5、以及每个分块的名称 / 偏移 / 压缩与解压长度 / 两个 MD5
- 分块：`{chunk_download.url_prefix}/{url_suffix}/{chunk_name}`，zstd 解压；**MD5 字段是 32 位十六进制文本，不是 16 字节原值**，直接按字符串比对
- 落盘：先按 manifest 建目录、把文件 `set_len` 到目标大小，然后每个分块下到内存、校验、再按 `chunk_on_file_offset` 写进所有引用它的文件；写完即弃，不缓存整包
- 去重：同名分块只下一次，被多个文件引用时按各自偏移各写一份（原神的重复资源就靠这个省流量）
- 并发：`concurrency` 个下载线程从同一个队列取块，任一块失败即整体中止并保留已写内容
- 安全：`safe_join` 挡住 manifest 里的 `..`，防止清单被篡改时写到目标目录之外
- 落地：先写 `<target>.staging`；替换时旧目录先改名成 `<target>.old`，staging 到位后再删备份，改名失败则回滚
- 取消：协作式，`AtomicBool` 在每个分块边界检查

旧路径（兜底）：`getGamePackages` → `main.major.game_pkgs[]` 分卷 → 每卷一个 `.part` 文件、HTTP Range 续传 → 单卷 MD5 校验 → `SplitReader` 依次拼接后交给 `zip` 顺序解压。

## 线程模型

- FFI 调用在 C# 的线程池线程上同步执行，命令本身不做长耗时操作
- 规划阶段（分支 → build → manifest → 计划表）在命令线程里同步跑，约 1–2 秒；下载在后台线程 + 有限并发（默认 4）分块线程里
- 进度通过全局回调（`ml_set_event_callback`）推给 C#，C# 用 `DispatcherQueue.TryEnqueue` 回到 UI 线程
- 回调是 `extern "C"` 函数指针，Rust 侧捕获 panic，绝不把异常抛回 C#

## 已知限制

- 不做差分补丁：按新版本 manifest 全量重下，diff 分支未接
- 升级需要额外一份磁盘：`.staging` 与旧目录并存，绝区零约需 65 GB 空闲
- 崩坏3 只覆盖 CN / Global 两个主服，不含 SEA / JP / TW
- 磁贴字标为官方 `getGames` 图，首次启动联网缓存到 `cache/logos`；活动轮播同理，首次显示需要联网
