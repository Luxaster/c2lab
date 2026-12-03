# c2Lab

**国服 / 国际服同屏共存** 的 Windows 游戏启动器。界面 WinUI 3，下载与安装引擎 Rust。

同一款游戏的两个区服共用一块游戏框，点一下就地换服——素材、活动、公告、版本一起切，不用为了换区服再装第二个启动器。

[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![.NET](https://img.shields.io/badge/.NET-8-512BD4)](https://dotnet.microsoft.com/)
[![Rust](https://img.shields.io/badge/Rust-2021-000000?logo=rust)](https://www.rust-lang.org/)
[![WinUI 3](https://img.shields.io/badge/UI-WinUI%203-0067B8)](https://learn.microsoft.com/windows/apps/winui/winui3/)

> **预览版 v0.0.1**：功能并不完善，体验可能较差。

![界面](docs/screenshot.png)

## 支持的游戏

| 厂商 | 游戏 | 区服 |
|---|---|---|
| 米哈游 | 原神 / 崩坏：星穹铁道 / 绝区零 / 崩坏 3 / 星布谷地 | 国服 · 国际服 |
| 库洛 | 鸣潮 | 国服 |
| 鹰角 | 明日方舟：终末地 | 国服 |

只读取各厂商**官方启动器 / 官网**公开的接口：不修改游戏文件、不注入进程、不做任何破解。

> **区服切换不会「变身」**：切服只是切换「指向哪个已安装的版本」。国服与国际服是两份独立安装，**需要各自下载**；c2Lab 不做注入或改文件那种「一个客户端切所有服」。

## 功能

- **区服切换**：下载两个区服的游戏后，可以切换启动
- **检查更新**：显示官方最新版本，可一键更新
- **下载安装**：从官方源下载、校验并安装
- **官方资讯**：轮播与公告，点开直达官网



## 架构

```
┌─ 界面层 · C# / WinUI 3 ─────────────────────────────────┐
│                                                          │
│  MainWindow ──┬── 磁贴带（Canvas 按格摆放，可拖拽）        │
│               ├── 信息栏 DetailPane（标题/轮播/资讯/安装） │
│               └── 设置 · 对话框                            │
│                                                          │
│  ViewModels：磁贴 · 分组 · 内容 · 主视图                   │
│  Services：FFI 客户端 · 素材缓存                           │
└───────────────────────┬──────────────────────────────────┘
                        │ JSON 命令 ↑↓ 事件回调
┌───────────────────────▼──────────────────────────────────┐
│ 核心层 · Rust cdylib（c2lab_core.dll）                    │
│                                                          │
│  commands.rs ──┬── catalog      游戏目录 / 区服 / 版本     │
│                ├── hoyoplay     米哈游 HoYoPlay 协议       │
│                ├── kuro         库洛静态清单（鸣潮）        │
│                ├── hypergryph   鹰角启动器 API（终末地）    │
│                ├── task         下载 / 校验 / 解压 / 限速   │
│                ├── install      安装探测 / 目录校验         │
│                └── launch       启动游戏（需要时提权）      │
└──────────────────────────────────────────────────────────┘

一次安装：检查更新 → 拉清单 → 磁盘预检 → 并发下载 → MD5 校验 → 解压到 .staging → 换名落盘
```

模块职责与数据流：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)　·　FFI 命令与错误码：[docs/ffi.md](docs/ffi.md)

## 技术栈

| 层 | 技术 |
|---|---|
| 界面 | [WinUI 3](https://learn.microsoft.com/windows/apps/winui/winui3/)（Windows App SDK 2.7）、.NET 8、C# 12、XAML |
| MVVM | CommunityToolkit.Mvvm 8.4 |
| 核心 | Rust 2021（cdylib `c2lab_core.dll`），C ABI + JSON 命令 |
| 网络 | ureq、serde / serde_json |
| 打包校验 | zip、zstd、md-5 |
| 系统集成 | winreg |
| 构建 | cargo + `dotnet publish`（自包含 win-x64） |

## 构建

前置：

- Windows 10 1809+ 或 Windows 11
- [.NET 8 SDK](https://dotnet.microsoft.com/download/dotnet/8.0)
- [Rust](https://rustup.rs/) 1.80+（`stable-x86_64-pc-windows-msvc`）

```powershell
git clone https://github.com/Luxaster/c2lab.git
cd c2Lab

.\build.ps1              # Debug
.\build.ps1 -Release     # Release
.\build.ps1 -Publish     # 自包含发布到 dist\c2Lab
.\build.ps1 -Test        # 顺带跑 Rust 测试
```

顺序固定为「先 cargo 后 dotnet」：csproj 在编译期就要把 `crates\core\target\{Debug,Release}\c2lab_core.dll` 拷进输出目录，反过来会 `DllNotFoundException`。

产物：`dist\c2Lab\c2Lab.exe`，自包含，不需要预装 .NET 运行时。

## 项目结构

```
crates/core/              Rust 核心
  src/catalog.rs          游戏目录（区服、安装探测、版本接口）
  src/install.rs          安装状态探测与目录校验
  src/task.rs             任务与下载（并发、限速、校验、解压）
  src/hoyoplay.rs         米哈游 HoYoPlay 协议
  src/kuro.rs             库洛启动器静态清单（鸣潮）
  src/hypergryph.rs       鹰角启动器 API（终末地）
  src/launch.rs           启动游戏（需要时自动提权）
  src/commands.rs         FFI 命令分发
src/C2Lab.App/        WinUI 3 前端
  Controls/DetailPane     右侧信息栏
  ViewModels/             磁贴、分组、内容、主视图
  Services/               FFI 客户端、素材缓存
docs/                    架构、FFI 契约、厂商接口说明
```

## 数据来源

| 游戏 | 来源 |
|---|---|
| 米哈游 | HoYoPlay 官方接口（版本、资源包、活动） |
| 鸣潮 | 库洛启动器的 `launcher/.../official/*.json` 静态清单 |
| 终末地 | 鹰角启动器 `launcher.hypergryph.com` 的 `get_latest` 与 `batch_proxy` |

接口细节（路径、参数、返回结构）见 [docs/vendor-apis.md](docs/vendor-apis.md)。

终末地的请求需要官方启动器携带的 `appcode`。它**不是账号凭据**、不绑定用户，官方随时可能更换；换了之后用环境变量 `C2LAB_ENDFIELD_APPCODE` 覆盖即可，不必改代码。

## 已知限制

- 仅 **Windows x64**
- 鹰角分卷下载（63 个约 1 GB 的分卷）只验证到单分卷与解压逻辑，**没有跑过完整 66 GB**
- 各家接口随时可能变化；失效时对应游戏会退化为「只能启动、不能更新」
- 只支持已适配的区服；《异环》等更多游戏会在后续版本逐步推出
- 卡池、抽卡记录等需要登录的功能**没有**实现

## 反馈

项目还在完善中，欢迎在 [Issue](../../issues) 里反馈问题或提建议。

遇到崩溃或下载失败时，附上 `%LOCALAPPDATA%\c2Lab\logs` 里的日志，会更容易定位问题。

## 免责声明

本项目与米哈游 / HoYoverse、库洛游戏、鹰角网络均无关联。项目**不提供、不修改、不分发**任何游戏内容，所有素材与版本信息都来自各厂商公开的官方接口。请自行确认使用方式符合你所在地区的法律法规与游戏用户协议。

游戏名称、图标、主视觉与美术资源的版权归各自厂商所有。

## 初衷

国产二游出新和扩张的速度很快，很多玩家会同时被几款不同厂商的游戏吸引；但各家都有自己的启动器，桌面因此被切得很碎。正是在这种分散里，我萌生了「把各家游戏整合到一个入口」的想法——c2Lab 由此诞生。

## 许可

代码以 [MIT](LICENSE) 许可发布。第三方组件见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。
