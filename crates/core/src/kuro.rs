//! 库洛（鸣潮 / 战双）启动器协议：清单层。
//!
//! 和米哈游的 Sophon 不同，库洛这边是**文件级**清单：`index.json` 给出当前版本、
//! 候选 CDN 和清单文件地址，清单本身是一份 `{resource:[{dest,md5,size}]}` 的 JSON，
//! 一个 `dest` 就是一个要落盘的文件，没有分块/偏移那一层。
//!
//! 这一层只做「取清单、解析、拼 URL」；下载与落盘在 `task` 里按通用流程走。

use crate::error::{CoreError, Result};
use serde::Deserialize;
use serde_json::Value;

/// `index.json` 解析结果：某个版本的清单入口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroIndex {
    pub version: String,
    /// 整个客户端解压后的体积（字节），用来在磁贴上显示「下载体积」
    pub size: u64,
    /// 候选 CDN 根（按官方给的优先级排）
    pub cdn: Vec<String>,
    /// 文件相对根的父路径（末尾带 `/`）
    pub base_url: String,
    /// 文件清单相对路径（相对 CDN 根）
    pub index_file: String,
    /// 文件清单的 MD5，取回来先校验这一层
    pub index_md5: String,
}

/// 清单里的一个文件。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct KuroFile {
    /// 相对安装根目录的目标路径，例如 `Wuthering Waves.exe`
    pub dest: String,
    pub md5: String,
    pub size: u64,
    /// 这个文件属于哪个包：下载时用它拼 CDN 路径（资源包模型下每个包有各自的 baseUrl）
    #[serde(default)]
    pub base_url: String,
}

impl KuroFile {
    /// 目标路径是否安全：不允许绝对路径、盘符和 `..`。
    pub fn is_safe_dest(&self) -> bool {
        let dest = self.dest.replace('\\', "/");
        !dest.is_empty()
            && !dest.starts_with('/')
            && !dest.contains(':')
            && dest
                .split('/')
                .all(|part| !part.is_empty() && part != ".." && part != ".")
    }
}

/// 解析 `index.json`。部分游戏会把默认分支放在 `default` 下，直接取不到时退回根节点。
pub fn parse_index(raw: &str) -> Result<KuroIndex> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("index.json 不是合法 JSON: {err}")))?;
    let node = root.get("default").filter(|value| value.is_object()).unwrap_or(&root);
    let config = node
        .get("config")
        .filter(|value| value.is_object())
        .ok_or_else(|| CoreError::invalid("index.json 缺少 config"))?;

    let version = string_field(config, "version")?;
    let base_url = string_field(config, "baseUrl")?;
    let index_file = string_field(config, "indexFile")?;
    let index_md5 = string_field(config, "indexFileMd5").unwrap_or_default();
    let size = config
        .get("size")
        .and_then(Value::as_u64)
        .or_else(|| node.get("size").and_then(Value::as_u64))
        .unwrap_or(0);

    let mut cdn = Vec::new();
    if let Some(list) = node.get("cdnList").and_then(Value::as_array) {
        for item in list {
            // 目前是 [{P, K1, K2, url}]；也兼容直接给字符串的老格式
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
                .unwrap_or_default();
            if !url.is_empty() {
                cdn.push(url.trim_end_matches('/').to_string());
            }
        }
    }

    Ok(KuroIndex {
        version,
        size,
        cdn,
        base_url,
        index_file,
        index_md5,
    })
}

fn string_field(node: &Value, key: &str) -> Result<String> {
    node.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| CoreError::invalid(format!("清单缺少字段 {key}")))
}

/// 解析文件清单（`indexFile.json`）。
pub fn parse_files(raw: &str) -> Result<Vec<KuroFile>> {
    #[derive(Deserialize)]
    struct Root {
        #[serde(default)]
        resource: Vec<KuroFile>,
    }

    let root: Root = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("文件清单不是合法 JSON: {err}")))?;
    if root.resource.is_empty() {
        return Err(CoreError::invalid("文件清单为空"));
    }
    Ok(root.resource)
}

/// 清单文件在某个 CDN 上的完整地址。
pub fn index_file_url(index: &KuroIndex, cdn: &str) -> String {
    format!(
        "{}/{}",
        cdn.trim_end_matches('/'),
        encode_path(&index.index_file)
    )
}

/// 单个文件在某个 CDN 上的完整地址。
pub fn file_url(cdn: &str, base_url: &str, dest: &str) -> String {
    format!(
        "{}/{}",
        cdn.trim_end_matches('/'),
        encode_path(&format!(
            "{}{}",
            base_url.trim_start_matches('/'),
            dest.replace('\\', "/")
        ))
    )
}

/// 路径级百分号编码：保留 `/` 和 unreserved 字符，空格等一律转义。
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 官方资源站：启动器用的 appKey 与游戏本体不同，路径里带 G152。
pub const KURO_WUWA_CN_OFFICIAL_APP: &str = "https://prod-cn-alicdn-gamestarter.kurogame.com/launcher/app/10003_oLNgHF1CESo51DGHN2odtp40e3oI1HfZ/G152/official";
pub const KURO_WUWA_CN_OFFICIAL_GAME: &str = "https://prod-cn-alicdn-gamestarter.kurogame.com/launcher/game/10003_oLNgHF1CESo51DGHN2odtp40e3oI1HfZ/G152/official";
/// 背景图那一组资源的版本 hash：启动器换主视觉时会变，取不到就当作没有大图。
pub const KURO_WUWA_CN_BACKGROUND_HASH: &str = "5b3a2442a9fb4927a531069f602d304b";

/// 官方资讯里的一条（活动 / 公告 / 新闻）。`kind` 沿用界面已有的分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialPost {
    pub kind: &'static str,
    pub title: String,
    pub url: String,
    pub date: String,
}

/// 轮播图里的一张：官方主页的 slideshow。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialBanner {
    pub image_url: String,
    pub link: String,
    pub title: String,
}

/// 官方内容：主视觉 + 轮播 + 资讯列表。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Official {
    pub hero: Option<String>,
    pub banners: Vec<OfficialBanner>,
    pub posts: Vec<OfficialPost>,
}

/// 拉一次官方内容：资讯失败算失败，主视觉失败只影响大图。
pub fn fetch_official(agent: &ureq::Agent) -> Result<Official> {
    let information = fetch_information(agent)?;
    let hero = fetch_hero(agent).unwrap_or_else(|err| {
        crate::log_line(&format!("拉取库洛主视觉失败: {err}"));
        None
    });
    Ok(Official {
        hero,
        banners: information.banners,
        posts: information.posts,
    })
}

/// 官方资讯页的完整内容（轮播 + 分组资讯）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Information {
    banners: Vec<OfficialBanner>,
    posts: Vec<OfficialPost>,
}

fn fetch_information(agent: &ureq::Agent) -> Result<Information> {
    let url = format!("{KURO_WUWA_CN_OFFICIAL_APP}/information/zh-Hans.json");
    let raw = get_text(agent, &url)?;
    let posts = parse_posts(&raw)?;
    let banners = parse_slideshow(&raw)?;
    Ok(Information { banners, posts })
}

pub fn fetch_posts(agent: &ureq::Agent) -> Result<Vec<OfficialPost>> {
    let url = format!("{KURO_WUWA_CN_OFFICIAL_APP}/information/zh-Hans.json");
    let raw = get_text(agent, &url)?;
    parse_posts(&raw)
}

/// 解析 `information/zh-Hans.json` 里的 `slideshow`：官方轮播图（图 + 跳转 + 备注）。
pub fn parse_slideshow(raw: &str) -> Result<Vec<OfficialBanner>> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("官方资讯不是合法 JSON: {err}")))?;
    let Some(items) = root.get("slideshow").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut banners = Vec::new();
    for item in items {
        let Some(url) = item.get("url").and_then(Value::as_str) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        banners.push(OfficialBanner {
            image_url: url.to_string(),
            link: item
                .get("jumpUrl")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            title: item
                .get("carouselNotes")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    Ok(banners)
}

pub fn fetch_hero(agent: &ureq::Agent) -> Result<Option<String>> {
    let url = format!(
        "{KURO_WUWA_CN_OFFICIAL_GAME}/background/{KURO_WUWA_CN_BACKGROUND_HASH}/zh-Hans.json"
    );
    let raw = get_text(agent, &url)?;
    Ok(parse_hero(&raw))
}

/// 解析 `information/zh-Hans.json`：`guidance.{activity,notice,news}.contents[]`。
pub fn parse_posts(raw: &str) -> Result<Vec<OfficialPost>> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("官方资讯不是合法 JSON: {err}")))?;
    let guidance = root
        .get("guidance")
        .filter(|value| value.is_object())
        .ok_or_else(|| CoreError::invalid("官方资讯缺少 guidance"))?;

    let mut posts = Vec::new();
    // 官方接口用 sort 决定展示顺序，这里按 sort 依次取
    let mut groups: Vec<(u64, &str, &'static str)> = Vec::new();
    for (name, kind) in [
        ("activity", "activity"),
        ("notice", "announce"),
        ("news", "info"),
    ] {
        let Some(node) = guidance.get(name) else { continue };
        let sort = node.get("sort").and_then(Value::as_u64).unwrap_or(99);
        groups.push((sort, name, kind));
    }
    groups.sort_by_key(|(sort, _, _)| *sort);

    for (_, name, kind) in groups {
        let Some(contents) = guidance
            .get(name)
            .and_then(|node| node.get("contents"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in contents {
            let title = item.get("content").and_then(Value::as_str).unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            posts.push(OfficialPost {
                kind,
                title: title.to_string(),
                url: item
                    .get("jumpUrl")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                date: item
                    .get("time")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
    }
    Ok(posts)
}

/// 解析 `background/<hash>/zh-Hans.json`：优先取首帧图（背景本体是 mp4）。
pub fn parse_hero(raw: &str) -> Option<String> {
    let root: Value = serde_json::from_str(raw).ok()?;
    if root.get("functionSwitch").and_then(Value::as_u64) == Some(0) {
        return None;
    }
    for key in ["firstFrameImage", "backgroundImage", "slogan"] {
        if let Some(url) = root.get(key).and_then(Value::as_str) {
            if !url.is_empty() {
                return Some(url.to_string());
            }
        }
    }
    // 背景本体是图片（type 1）时也能直接用
    if root.get("backgroundFileType").and_then(Value::as_u64) == Some(1) {
        if let Some(url) = root.get("backgroundFile").and_then(Value::as_str) {
            if !url.is_empty() {
                return Some(url.to_string());
            }
        }
    }
    None
}

/// 资源包模型里的一包（common / hd / sd / uhd）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackSpec {
    pub name: String,
    pub version: String,
    /// 相对 CDN 根的文件清单
    pub index_file: String,
    /// 相对 CDN 根的文件父路径
    pub base_url: String,
    /// 官方给的解压后体积
    pub size: u64,
}

/// 官方启动器的 `official/index.json`：当前最新版本 + 资源包 + 包组合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfficialIndex {
    pub version: String,
    pub cdn: Vec<String>,
    /// bundles：显示名 → 包含哪些包（HD = common + hd）
    pub bundles: Vec<(String, Vec<String>)>,
    pub packs: Vec<PackSpec>,
}

impl OfficialIndex {
    /// 默认装哪一组包：HD → SD → UHD → 第一组。HD 是官方推荐的画质档。
    pub fn default_bundle(&self) -> Vec<PackSpec> {
        let wanted = ["HD", "SD", "UHD"];
        let names = wanted
            .iter()
            .find_map(|name| {
                self.bundles
                    .iter()
                    .find(|(bundle, _)| bundle.eq_ignore_ascii_case(name))
                    .map(|(_, packs)| packs.clone())
            })
            .or_else(|| self.bundles.first().map(|(_, packs)| packs.clone()))
            .unwrap_or_default();

        let mut picked: Vec<PackSpec> = names
            .iter()
            .filter_map(|name| {
                self.packs
                    .iter()
                    .find(|pack| pack.name.eq_ignore_ascii_case(name))
                    .cloned()
            })
            .collect();
        // 没有 bundles 信息时至少保证有一包能下
        if picked.is_empty() {
            picked = self.packs.clone();
        }
        picked
    }
}

/// 一次安装要用的东西：版本 + 候选 CDN + 选好的包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroPlan {
    pub version: String,
    pub cdn: Vec<String>,
    pub packs: Vec<PackSpec>,
}

impl KuroPlan {
    pub fn total_size(&self) -> u64 {
        self.packs.iter().map(|pack| pack.size).sum()
    }
}

/// 解析启动器的 `official/index.json`。
pub fn parse_official_index(raw: &str) -> Result<OfficialIndex> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("官方清单不是合法 JSON: {err}")))?;

    let mut cdn = Vec::new();
    if let Some(list) = root.get("cdnList").and_then(Value::as_array) {
        for item in list {
            if let Some(url) = item.get("url").and_then(Value::as_str) {
                if !url.is_empty() {
                    cdn.push(url.trim_end_matches('/').to_string());
                }
            }
        }
    }

    let mut packs = Vec::new();
    if let Some(map) = root.get("resourcePacks").and_then(Value::as_object) {
        for (name, node) in map {
            let Some(index_file) = node.get("indexFile").and_then(Value::as_str) else {
                continue;
            };
            packs.push(PackSpec {
                name: name.clone(),
                version: node
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                index_file: index_file.to_string(),
                base_url: node
                    .get("baseUrl")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                size: node
                    .get("size")
                    .and_then(Value::as_u64)
                    .or_else(|| node.get("unCompressSize").and_then(Value::as_u64))
                    .unwrap_or(0),
            });
        }
    }
    if packs.is_empty() {
        return Err(CoreError::invalid("官方清单里没有资源包"));
    }
    // 版本号：各包一致，取第一个非空的
    let version = packs
        .iter()
        .map(|pack| pack.version.clone())
        .find(|version| !version.is_empty())
        .unwrap_or_default();

    let mut bundles = Vec::new();
    if let Some(map) = root.get("bundles").and_then(Value::as_object) {
        for (name, node) in map {
            let list = node
                .get("resourcePacks")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            bundles.push((name.clone(), list));
        }
    }

    Ok(OfficialIndex {
        version,
        cdn,
        bundles,
        packs,
    })
}

/// 拉官方启动器的资源包清单（实时最新版本）。
pub fn fetch_official_index(agent: &ureq::Agent) -> Result<OfficialIndex> {
    let url = format!("{KURO_WUWA_CN_OFFICIAL_GAME}/index.json");
    let raw = get_text(agent, &url)?;
    parse_official_index(&raw)
}

/// 把选好的包的文件清单全部取回来；CDN 依次回退。
pub fn fetch_pack_files(
    agent: &ureq::Agent,
    index: &OfficialIndex,
    packs: &[PackSpec],
) -> Result<(String, Vec<KuroFile>)> {
    let mut last_error: Option<CoreError> = None;
    for cdn in &index.cdn {
        match fetch_packs_on(agent, cdn, packs) {
            Ok(files) => return Ok((cdn.clone(), files)),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| CoreError::network("清单里没有可用的 CDN")))
}

fn fetch_packs_on(agent: &ureq::Agent, cdn: &str, packs: &[PackSpec]) -> Result<Vec<KuroFile>> {
    let mut all = Vec::new();
    for pack in packs {
        let url = format!("{}/{}", cdn.trim_end_matches('/'), encode_path(&pack.index_file));
        let raw = get_text(agent, &url)?;
        let mut files = parse_files(&raw)?;
        for file in &mut files {
            file.base_url = pack.base_url.clone();
        }
        all.extend(files);
    }
    Ok(all)
}

/// 按 plan 取所有包的文件清单（CDN 依次回退）。
pub fn fetch_plan_files(agent: &ureq::Agent, plan: &KuroPlan) -> Result<(String, Vec<KuroFile>)> {
    let mut last_error: Option<CoreError> = None;
    for cdn in &plan.cdn {
        match fetch_packs_on(agent, cdn, &plan.packs) {
            Ok(files) => return Ok((cdn.clone(), files)),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| CoreError::network("清单里没有可用的 CDN")))
}

/// 抓 `index.json`。
pub fn fetch_index(agent: &ureq::Agent, url: &str) -> Result<KuroIndex> {
    let raw = get_text(agent, url)?;
    parse_index(&raw)
}

/// 抓文件清单：依次试 index 里给的 CDN，第一个成功的就用。
pub fn fetch_files(agent: &ureq::Agent, index: &KuroIndex) -> Result<(String, Vec<KuroFile>)> {
    let mut last_error: Option<CoreError> = None;
    for cdn in &index.cdn {
        let url = index_file_url(index, cdn);
        match get_text(agent, &url) {
            Ok(raw) => {
                let mut files = parse_files(&raw)?;
                for file in &mut files {
                    file.base_url = index.base_url.clone();
                }
                return Ok((cdn.clone(), files));
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| CoreError::network("清单里没有可用的 CDN")))
}

fn get_text(agent: &ureq::Agent, url: &str) -> Result<String> {
    let response = agent
        .get(url)
        .call()
        .map_err(|err| CoreError::network(format!("请求失败 {url}: {err}")))?;
    response
        .into_string()
        .map_err(|err| CoreError::network(format!("读取响应失败 {url}: {err}")))
}

/// 把清单文件落盘前的相对路径校验一遍：任何一条不合法都整体拒绝，避免写到目录外。
pub fn ensure_all_safe(files: &[KuroFile]) -> Result<()> {
    if let Some(bad) = files.iter().find(|file| !file.is_safe_dest()) {
        return Err(CoreError::new(
            "unsafe_path",
            format!("清单里包含不安全的路径: {}", bad.dest),
        ));
    }
    Ok(())
}

/// 把清单里出现的最上层目录列出来：用来判断安装根目录是不是选对了。
pub fn top_level_dirs(files: &[KuroFile]) -> Vec<String> {
    let mut dirs: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let dest = file.dest.replace('\\', "/");
            dest.split_once('/').map(|(head, _)| head.to_string())
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = r#"{
        "default": {
            "version": "3.7.1",
            "cdnList": [
                {"P": 8714, "K1": 1, "K2": 1, "url": "https://pcdownload-aliyun.aki-game.com/"},
                {"url": "https://pcdownload-huoshan.aki-game.com/"}
            ],
            "config": {
                "version": "3.7.1",
                "size": 86458982538,
                "baseUrl": "launcher/game/G152/10003/3.7.1/token/zip/",
                "indexFile": "launcher/game/G152/10003/3.7.1/token/resource/10003/3.7.1/indexFile.json",
                "indexFileMd5": "cec469c5d9095b4850db031c9c457325"
            }
        }
    }"#;

    #[test]
    fn parses_index_and_cdn_list() {
        let index = parse_index(INDEX).unwrap();
        assert_eq!(index.version, "3.7.1");
        assert_eq!(index.size, 86_458_982_538);
        assert_eq!(index.cdn.len(), 2);
        assert_eq!(index.cdn[0], "https://pcdownload-aliyun.aki-game.com");
        assert_eq!(index.index_md5, "cec469c5d9095b4850db031c9c457325");
    }

    #[test]
    fn urls_are_built_from_cdn_and_encoded() {
        let index = parse_index(INDEX).unwrap();
        let cdn = &index.cdn[0];
        assert_eq!(
            file_url(cdn, &index.base_url, "Wuthering Waves.exe"),
            "https://pcdownload-aliyun.aki-game.com/launcher/game/G152/10003/3.7.1/token/zip/Wuthering%20Waves.exe"
        );
        assert!(index_file_url(&index, cdn).ends_with("/indexFile.json"));
    }

    #[test]
    fn parses_file_list_and_rejects_unsafe_paths() {
        let files = parse_files(
            r#"{"resource":[
                {"dest":"Wuthering Waves.exe","md5":"433e46e52bdc67ce2f329da746981f54","size":484040},
                {"dest":"Client/Binaries/Win64/cgsdk.dll","md5":"e9169dbfc85d0d9249d118eca06cc08d","size":791240}
            ]}"#,
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(KuroFile::is_safe_dest));
        assert!(ensure_all_safe(&files).is_ok());

        let bad = parse_files(r#"{"resource":[{"dest":"../evil.dll","md5":"00","size":1}]}"#).unwrap();
        assert!(!bad[0].is_safe_dest());
        assert!(ensure_all_safe(&bad).is_err());

        let abs = parse_files(r#"{"resource":[{"dest":"C:/Windows/x.dll","md5":"00","size":1}]}"#).unwrap();
        assert!(!abs[0].is_safe_dest());
    }

    #[test]
    fn empty_file_list_is_an_error() {
        assert!(parse_files(r#"{"resource":[]}"#).is_err());
        assert!(parse_index("{}").is_err());
    }

    const OFFICIAL_INDEX: &str = r#"{
        "cdnList": [{"url": "https://pcdownload-aliyun.aki-game.com/"}],
        "resourcePacks": {
            "common": {"version": "3.8.0", "indexFile": "launcher/common/indexFile.json",
                       "baseUrl": "launcher/common/zip/", "size": 42602068827},
            "hd": {"version": "3.8.0", "indexFile": "launcher/hd/indexFile.json",
                   "baseUrl": "launcher/hd/zip/", "size": 45786001512},
            "sd": {"version": "3.8.0", "indexFile": "launcher/sd/indexFile.json",
                   "baseUrl": "launcher/sd/zip/", "size": 21286765082}
        },
        "bundles": {
            "HD": {"resourcePacks": ["common", "hd"]},
            "SD": {"resourcePacks": ["common", "sd"]}
        }
    }"#;

    #[test]
    fn official_index_defaults_to_hd_bundle() {
        let index = parse_official_index(OFFICIAL_INDEX).unwrap();
        assert_eq!(index.version, "3.8.0");
        assert_eq!(index.cdn.len(), 1);

        let packs = index.default_bundle();
        assert_eq!(packs.len(), 2);
        assert_eq!(packs[0].name, "common");
        assert_eq!(packs[1].name, "hd");
        let plan = KuroPlan {
            version: index.version.clone(),
            cdn: index.cdn.clone(),
            packs,
        };
        assert_eq!(plan.total_size(), 42_602_068_827 + 45_786_001_512);
    }

    #[test]
    fn official_index_falls_back_to_any_bundle() {
        let raw = r#"{
            "cdnList": [{"url": "https://cdn/"}],
            "resourcePacks": {"x": {"version": "1.0", "indexFile": "x.json", "baseUrl": "x/", "size": 10}},
            "bundles": {"SD": {"resourcePacks": ["x"]}}
        }"#;
        let index = parse_official_index(raw).unwrap();
        let packs = index.default_bundle();
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].name, "x");
        assert!(parse_official_index(r#"{"cdnList":[]}"#).is_err());
    }

    #[test]
    #[ignore = "需要访问库洛 CDN；仅用于本机联调"]
    fn live_pack_file_downloads_and_matches() {
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(40)).build();
        let index = fetch_official_index(&agent).unwrap();
        let packs = index.default_bundle();
        let (cdn, files) = fetch_pack_files(&agent, &index, &packs).unwrap();
        assert!(files.len() > 800, "文件数 {}", files.len());
        ensure_all_safe(&files).unwrap();
        let file = files
            .iter()
            .filter(|file| file.size > 20_000 && file.size < 400_000)
            .min_by_key(|file| file.size)
            .expect("应当有小文件")
            .clone();

        let url = file_url(&cdn, &file.base_url, &file.dest);
        let mut body = Vec::new();
        ureq::get(&url)
            .call()
            .unwrap()
            .into_reader()
            .read_to_end(&mut body)
            .unwrap();
        assert_eq!(body.len() as u64, file.size, "{}", file.dest);
        let mut hasher = md5::Md5::new();
        use std::io::Read as _;
        use md5::Digest;
        hasher.update(&body);
        assert_eq!(format!("{:x}", hasher.finalize()), file.md5, "{}", file.dest);
        eprintln!("下载并校验通过: {} ({} B, 包 {})", file.dest, file.size, file.base_url);
    }

    #[test]
    #[ignore = "需要访问库洛官方资源站；仅用于本机联调"]
    fn live_official_index_is_current() {
        let agent = ureq::AgentBuilder::new().build();
        let index = fetch_official_index(&agent).unwrap();
        assert!(!index.version.is_empty(), "应当有版本号");
        let packs = index.default_bundle();
        assert!(packs.len() >= 2, "HD 至少两包");
        let plan = KuroPlan { version: index.version.clone(), cdn: index.cdn.clone(), packs };
        assert!(plan.total_size() > 50_000_000_000);
        eprintln!("最新版本 {}，{} 个包，共 {:.1} GB", plan.version, plan.packs.len(), plan.total_size() as f64 / 1e9);
    }

    #[test]
    fn parses_official_posts_in_sort_order() {
        let raw = r#"{"guidance":{
            "news":{"title":"新闻","sort":3,"contents":[{"content":"新闻A","jumpUrl":"https://x/1","time":"12-01"}]},
            "activity":{"title":"活动","sort":1,"contents":[{"content":"活动A","jumpUrl":"https://x/2","time":"11-11"},{"content":"","jumpUrl":"","time":""}]},
            "notice":{"title":"公告","sort":2,"contents":[{"content":"公告A","jumpUrl":"https://x/3","time":"12-02"}]}
        }}"#;
        let posts = parse_posts(raw).unwrap();
        assert_eq!(posts.len(), 3, "空标题要丢掉");
        assert_eq!(posts[0].kind, "activity");
        assert_eq!(posts[1].kind, "announce");
        assert_eq!(posts[2].kind, "info");
        assert_eq!(posts[0].title, "活动A");
        assert_eq!(posts[2].url, "https://x/1");
    }

    #[test]
    fn parses_hero_from_first_frame_image() {
        let raw = r#"{"functionSwitch":1,"backgroundFile":"https://cdn/bg.mp4",
            "backgroundFileType":2,"firstFrameImage":"https://cdn/bg.webp"}"#;
        assert_eq!(parse_hero(raw).as_deref(), Some("https://cdn/bg.webp"));

        // 关掉背景时不给图
        assert!(parse_hero(r#"{"functionSwitch":0,"firstFrameImage":"https://cdn/bg.webp"}"#).is_none());
        assert!(parse_hero("{}").is_none());
    }

    #[test]
    #[ignore = "需要访问库洛官方资源站；仅用于本机联调"]
    fn live_official_content_is_available() {
        let agent = ureq::AgentBuilder::new().build();
        let official = fetch_official(&agent).unwrap();
        assert!(official.posts.len() >= 3, "资讯条数 {}", official.posts.len());
        let hero = official.hero.expect("应当有主视觉");
        assert!(hero.starts_with("https://"), "{hero}");
        eprintln!("资讯 {} 条，主视觉 {}", official.posts.len(), hero);
    }

    #[test]
    #[ignore = "需要访问库洛清单接口；仅用于本机联调"]
    fn live_index_and_file_list_are_readable() {
        let agent = ureq::AgentBuilder::new().build();
        let index = fetch_index(&agent, crate::catalog::KURO_WUWA_CN_INDEX).unwrap();
        assert!(index.version.starts_with("3."), "版本 {}", index.version);
        assert!(index.size > 10_000_000_000);
        assert!(!index.cdn.is_empty());

        let (_cdn, files) = fetch_files(&agent, &index).unwrap();
        assert!(files.len() > 800, "文件数 {}", files.len());
        ensure_all_safe(&files).unwrap();
        let exe = files
            .iter()
            .find(|file| file.dest.ends_with(".exe"))
            .expect("清单里应有 exe");
        assert!(!exe.md5.is_empty() && exe.size > 0);
    }

    #[test]
    fn top_level_dirs_are_listed_for_probe() {
        let files = parse_files(
            r#"{"resource":[
                {"dest":"Wuthering Waves.exe","md5":"a","size":1},
                {"dest":"Client/Binaries/x.dll","md5":"b","size":1},
                {"dest":"Client/Binaries/y.dll","md5":"c","size":1}
            ]}"#,
        )
        .unwrap();
        assert_eq!(top_level_dirs(&files), vec!["Client".to_string()]);
    }
}
