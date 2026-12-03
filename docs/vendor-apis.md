# 厂商接口说明

c2Lab 只读取各厂商**官方启动器 / 官网**公开的接口：不修改游戏文件、不注入进程。

## 米哈游（HoYoPlay）

| 用途 | 接口 |
|---|---|
| 版本与分支 | `getGamePackages` / `getGameBranches` |
| 资源清单 | 分支的 `package_id` + `password` → 清单接口 |
| 活动与公告 | HoYoPlay 资讯接口 |

- 请求头带 `User-Agent: c2Lab/<version>` 与语言参数
- 5 款游戏 × 国服/国际服，游戏与区服参数集中在 `crates/core/src/catalog.rs`

## 库洛（鸣潮）

启动器 appKey：`10003_oLNgHF1CESo51DGHN2odtp40e3oI1HfZ`

| 用途 | 路径 |
|---|---|
| 版本索引 | `https://prod-cn-alicdn-gamestarter.kurogame.com/launcher/app/<appKey>/G152/official/...` |
| 资源包 | `.../launcher/game/<appKey>/G152/official/...` |
| 轮播 | `official/information` → `slideshow[]` |
| 公告/活动 | `official/information` → `guidance.{activity,notice,news}` |

- 资源包分 SD / HD / UHD，默认取 HD（common + hd）
- 每个包自带 `baseUrl`；文件列表为 `{resource:[{dest, md5, size}]}`
- 文件地址 = `cdn + baseUrl + encode_path(dest)`

## 鹰角（终末地）

| 用途 | 接口 |
|---|---|
| 版本 / 分卷 | `GET https://launcher.hypergryph.com/api/game/get_latest?appcode=<app>&channel=1&sub_channel=1&platform=Windows&language=zh-cn&source=launcher` |
| 轮播 / 公告 / 大图 | `POST https://launcher.hypergryph.com/api/proxy/web/batch_proxy` |

**appcode**

| 游戏 | appcode |
|---|---|
| 终末地 | `6LL0KJuqHBVz33WK` |
| 明日方舟 | `GzD1CpaWgmSq1wew` |
| 泡姆泡姆 | `Vp2jukCCSUGztqli` |
| 启动器 | `abYeZZ16BPluCFyT` |

- `get_latest` 返回 `{version, pkg:{total_size, packs:[{url, md5, package_size}]}}`，分卷是 `*.zip.001..NNN`
- `batch_proxy` 请求体：

```json
{"proxy_reqs":[
  {"kind":"get_banner","get_banner_req":{"appcode":"...","language":"zh-cn","channel":"1","sub_channel":"1","platform":"Windows","source":"launcher"}},
  {"kind":"get_announcement","get_announcement_req":{...}},
  {"kind":"get_main_bg_image","get_main_bg_image_req":{...}}
]}
```

- 响应为 `proxy_rsps[]`，按 `kind` 分发：`banners[]`、`tabs[{tabName, announcements[]}]`、`main_bg_image{url, video_url}`
- appcode 不是账号凭据，可用环境变量 `C2LAB_ENDFIELD_APPCODE` 覆盖

## 注意

- 三家接口都可能随时变更；失效时对应游戏退化为「只能启动、不能更新」
- 米哈游升级目前是**全量重下**，峰值磁盘 ≈ 下载量 + 安装体积
- 鹰角分卷约 66 GB，解压后约 139 GB，尚未做完整端到端验证
- 泡姆泡姆需要登录验证，未接入
