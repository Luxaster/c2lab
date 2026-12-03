//! HoYoPlay 接口调用与解析。
//!
//! 网络层与解析层分开：`fetch_*` 负责取回 JSON，`parse_*` 是纯函数，可以用固定
//! 报文做单元测试，接口字段变动时测试会先红。

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::catalog::{self, Region};
use crate::error::{CoreError, Result};

const USER_AGENT: &str = concat!("c2Lab/", env!("CARGO_PKG_VERSION"));

pub struct HttpClient {
    agent: ureq::Agent,
}

impl HttpClient {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .user_agent(USER_AGENT)
            .build();
        Self { agent }
    }

    pub fn get_json(&self, url: &str) -> Result<Value> {
        let response = self.agent.get(url).call()?;
        let body: Value = response.into_json()?;
        check_retcode(&body)?;
        Ok(body)
    }
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

fn check_retcode(body: &Value) -> Result<()> {
    match body.get("retcode").and_then(Value::as_i64) {
        Some(0) | None => Ok(()),
        Some(code) => {
            let message = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误");
            Err(CoreError::network(format!("接口返回 {code}: {message}")))
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GameBasic {
    pub key: String,
    pub background: Option<String>,
    pub icon: Option<String>,
}

/// `getGames` 里的一个游戏展示信息。`logo` 是带语言的字标（中文界面拿到中文 LOGO），
/// `icon` 是方形图标，`name` 是官方译名。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameDisplay {
    pub key: String,
    pub name: String,
    pub logo: Option<String>,
    pub icon: Option<String>,
    pub background: Option<String>,
}

pub fn parse_games(body: &Value) -> Result<Vec<GameDisplay>> {
    let list = body
        .pointer("/data/games")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::new("decode", "缺少 data.games"))?;

    let mut result = Vec::with_capacity(list.len());
    for item in list {
        let Some(key) = as_str(item.get("biz")) else {
            continue;
        };
        result.push(GameDisplay {
            key,
            name: as_str(item.pointer("/display/name")).unwrap_or_default(),
            logo: as_str(item.pointer("/display/logo/url")).filter(|url| !url.is_empty()),
            icon: as_str(item.pointer("/display/icon/url")).filter(|url| !url.is_empty()),
            background: as_str(item.pointer("/display/background/url"))
                .filter(|url| !url.is_empty()),
        });
    }
    Ok(result)
}

pub fn fetch_games(client: &HttpClient, region: Region) -> Result<Vec<GameDisplay>> {
    let language = crate::lang::for_region(region);
    let url = format!(
        "{}/hyp/hyp-connect/api/getGames?launcher_id={}&language={}",
        region.api().base_url,
        region.api().launcher_id,
        language
    );
    let body = client.get_json(&url)?;
    parse_games(&body)
}

// ---------- 轮播图 / 活动 / 公告 / 资讯 ----------

/// 轮播图。`link` 为空时是纯展示图。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentBanner {
    pub image_url: String,
    pub link: String,
}

/// 帖子条目。`kind` 归一化成 activity / announce / info，前端不用理解官方枚举。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentPost {
    pub kind: String,
    pub title: String,
    pub link: String,
    pub date: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMediaLink {
    pub title: String,
    pub link: String,
}

/// 社媒入口（米游社、充值中心等）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMedia {
    pub title: String,
    pub link: String,
    pub icon_url: String,
    pub qr_url: String,
    pub qr_desc: String,
    pub links: Vec<ContentMediaLink>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameContent {
    pub banners: Vec<ContentBanner>,
    pub posts: Vec<ContentPost>,
    pub media: Vec<ContentMedia>,
}

fn node_url(node: Option<&Value>) -> String {
    node.and_then(|value| value.get("url"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn node_link(node: Option<&Value>) -> String {
    node.and_then(|value| value.get("link"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn post_kind(raw: &str) -> &'static str {
    match raw {
        "POST_TYPE_ACTIVITY" => "activity",
        "POST_TYPE_ANNOUNCE" => "announce",
        _ => "info",
    }
}

pub fn parse_content(body: &Value) -> Result<GameContent> {
    let content = body
        .pointer("/data/content")
        .ok_or_else(|| CoreError::new("decode", "缺少 data.content"))?;

    let mut banners = Vec::new();
    for item in content
        .get("banners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(12)
    {
        let image_url = node_url(item.get("image"));
        if image_url.is_empty() {
            continue;
        }
        banners.push(ContentBanner {
            image_url,
            link: node_link(item.get("image")),
        });
    }

    let mut posts = Vec::new();
    for item in content
        .get("posts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(40)
    {
        let Some(title) = as_str(item.get("title")) else {
            continue;
        };
        posts.push(ContentPost {
            kind: item
                .get("type")
                .and_then(Value::as_str)
                .map(post_kind)
                .unwrap_or("info")
                .to_string(),
            title,
            link: item
                .get("link")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            date: item
                .get("date")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }

    let mut media = Vec::new();
    for item in content
        .get("social_media_list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(16)
    {
        let icon = item.get("icon");
        let link = node_link(icon);
        if link.is_empty() {
            continue;
        }
        let links = item
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let title = entry.get("title")?.as_str()?.to_string();
                let link = entry.get("link")?.as_str()?.to_string();
                Some(ContentMediaLink { title, link })
            })
            .collect();
        media.push(ContentMedia {
            // 官方字段没有显式标题，用二维码描述兜底（例如「扫码下载官方社区」）
            title: item
                .get("qr_desc")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            link,
            icon_url: node_url(icon),
            qr_url: node_url(item.get("qr_image")),
            qr_desc: item
                .get("qr_desc")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            links,
        });
    }

    Ok(GameContent {
        banners,
        posts,
        media,
    })
}

pub fn fetch_content(client: &HttpClient, region: Region, game_id: &str) -> Result<GameContent> {
    let language = crate::lang::for_region(region);
    let body = client.get_json(&region.api().content_url(language, game_id))?;
    parse_content(&body)
}

/// 单卷分发包
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageChunk {
    pub url: String,
    pub md5: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPack {
    pub language: String,
    pub url: String,
    pub md5: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MajorPackages {
    pub version: String,
    pub chunks: Vec<PackageChunk>,
    pub audio: Vec<AudioPack>,
    pub res_list_url: Option<String>,
    pub total_size: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GamePackages {
    pub biz: String,
    pub major: Option<MajorPackages>,
    pub pre_download: Option<MajorPackages>,
}

fn parse_size(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::String(text)) => text.trim().parse::<u64>().unwrap_or(0),
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0),
        _ => 0,
    }
}

fn as_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// `getAllGameBasicInfo` 的解析：只取美术资源地址，游戏名用本地表，避免被接口的
/// 多语言文案左右。
pub fn parse_basic_info(body: &Value) -> Result<Vec<GameBasic>> {
    let list = body
        .pointer("/data/game_info_list")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::new("decode", "缺少 data.game_info_list"))?;

    let mut result = Vec::with_capacity(list.len());
    for item in list {
        let key = match as_str(item.pointer("/game/biz")) {
            Some(key) => key,
            None => continue,
        };
        let background = item
            .pointer("/backgrounds/0/background/url")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let icon = item
            .pointer("/backgrounds/0/icon/url")
            .and_then(Value::as_str)
            .map(str::to_owned);
        result.push(GameBasic {
            key,
            background,
            icon,
        });
    }
    Ok(result)
}

fn parse_major(value: Option<&Value>) -> Option<MajorPackages> {
    let node = value?;
    let version = as_str(node.get("version"))?;

    let mut chunks = Vec::new();
    if let Some(list) = node.get("game_pkgs").and_then(Value::as_array) {
        for item in list {
            let (Some(url), Some(md5)) = (as_str(item.get("url")), as_str(item.get("md5"))) else {
                continue;
            };
            chunks.push(PackageChunk {
                url,
                md5,
                size: parse_size(item.get("size")),
            });
        }
    }

    let mut audio = Vec::new();
    if let Some(list) = node.get("audio_pkgs").and_then(Value::as_array) {
        for item in list {
            let (Some(url), Some(md5), Some(language)) = (
                as_str(item.get("url")),
                as_str(item.get("md5")),
                as_str(item.get("language")),
            ) else {
                continue;
            };
            audio.push(AudioPack {
                language,
                url,
                md5,
                size: parse_size(item.get("size")),
            });
        }
    }

    let total_size = chunks.iter().map(|chunk| chunk.size).sum();
    Some(MajorPackages {
        version,
        chunks,
        audio,
        res_list_url: as_str(node.get("res_list_url")),
        total_size,
    })
}

pub fn parse_packages(body: &Value) -> Result<GamePackages> {
    let packages = body
        .pointer("/data/game_packages")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::new("decode", "缺少 data.game_packages"))?;

    let first = packages
        .first()
        .ok_or_else(|| CoreError::new("decode", "game_packages 为空"))?;

    Ok(GamePackages {
        biz: as_str(first.pointer("/game/biz")).unwrap_or_default(),
        major: parse_major(first.pointer("/main/major")),
        // 预下载与 main 平级，不是 main 的子节点
        pre_download: parse_major(first.pointer("/pre_download/major")),
    })
}

pub fn fetch_basic_info(client: &HttpClient, region: Region) -> Result<Vec<GameBasic>> {
    let language = crate::lang::for_region(region);
    let body = client.get_json(&region.api().basic_info_url(language))?;
    parse_basic_info(&body)
}

pub fn fetch_packages(client: &HttpClient, region: Region, game_id: &str) -> Result<GamePackages> {
    let language = crate::lang::for_region(region);
    let body = client.get_json(&region.api().packages_url(language, game_id))?;
    parse_packages(&body)
}

/// 官方分支信息：`main.tag` 是当前最新版本，`pre_download.tag` 是预下载版本。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameBranches {
    pub biz: String,
    /// 线上最新版本号（形如 `7.2.0`）
    pub latest_tag: Option<String>,
    /// 预下载版本号（没开预下载时为空）
    pub pre_download_tag: Option<String>,
    /// 主分支的增量包 id：真做 Sophon 增量下载时靠它 + password 取清单
    pub package_id: Option<String>,
}

pub fn parse_branches(body: &Value) -> Result<Vec<GameBranches>> {
    let list = body
        .pointer("/data/game_branches")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::new("decode", "缺少 data.game_branches"))?;

    let mut result = Vec::with_capacity(list.len());
    for item in list {
        let biz = as_str(item.pointer("/game/biz")).unwrap_or_default();
        let tag = as_str(item.pointer("/main/tag"));
        // tag 全是数字点时才算版本号，避免把 "main" 这类分支名当版本
        let is_version = |text: &str| text.chars().next().is_some_and(|c| c.is_ascii_digit());
        result.push(GameBranches {
            biz,
            latest_tag: tag.filter(|text| is_version(text)),
            pre_download_tag: as_str(item.pointer("/pre_download/tag"))
                .filter(|text| is_version(text)),
            package_id: as_str(item.pointer("/main/package_id")),
        });
    }
    Ok(result)
}

pub fn fetch_branches(client: &HttpClient, region: Region, game_id: &str) -> Result<Vec<GameBranches>> {
    let language = crate::lang::for_region(region);
    let body = client.get_json(&region.api().branches_url(language, game_id))?;
    parse_branches(&body)
}

/// 按 `biz` 找对应的目录条目，用于把接口数据挂回本地记录。
pub fn entry_for_key(key: &str) -> Option<&'static catalog::GameEntry> {
    catalog::find(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASIC_FIXTURE: &str = r#"{
        "retcode": 0,
        "message": "OK",
        "data": {
            "game_info_list": [
                {
                    "game": { "id": "1Z8W5NHUQb", "biz": "hk4e_cn" },
                    "backgrounds": [
                        {
                            "background": { "url": "https://example.com/bg.webp" },
                            "icon": { "url": "https://example.com/icon.png" }
                        }
                    ]
                },
                { "game": { "id": "x", "biz": "" } }
            ]
        }
    }"#;

    const PACKAGE_FIXTURE: &str = r#"{
        "retcode": 0,
        "message": "OK",
        "data": {
            "game_packages": [
                {
                    "game": { "id": "1Z8W5NHUQb", "biz": "hk4e_cn" },
                    "main": {
                        "major": {
                            "version": "5.5.0",
                            "game_pkgs": [
                                { "url": "https://cdn/part1", "md5": "aaa", "size": "10737418240" },
                                { "url": "https://cdn/part2", "md5": "bbb", "size": "4954655471" }
                            ],
                            "audio_pkgs": [
                                { "language": "zh-cn", "url": "https://cdn/zh", "md5": "ccc", "size": "100" }
                            ],
                            "res_list_url": "https://cdn/scattered"
                        },
                        "patches": []
                    },
                    "pre_download": {
                        "major": { "version": "5.6.0", "game_pkgs": [], "audio_pkgs": [] }
                    }
                }
            ]
        }
    }"#;

    #[test]
    fn parses_basic_info_and_skips_blank_keys() {
        let body: Value = serde_json::from_str(BASIC_FIXTURE).unwrap();
        let games = parse_basic_info(&body).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].key, "hk4e_cn");
        assert_eq!(
            games[0].background.as_deref(),
            Some("https://example.com/bg.webp")
        );
        assert_eq!(
            games[0].icon.as_deref(),
            Some("https://example.com/icon.png")
        );
    }

    #[test]
    fn parses_branches_taking_tag_as_latest_version() {
        let body: Value = serde_json::from_str(
            r#"{
                "retcode": 0,
                "data": { "game_branches": [ {
                    "game": { "id": "gopR6Cufr3", "biz": "hk4e_global" },
                    "main": { "package_id": "ScSYQBFhu9", "branch": "main", "password": "p", "tag": "7.2.0" },
                    "pre_download": { "tag": "" }
                } ] }
            }"#,
        )
        .unwrap();

        let list = parse_branches(&body).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].biz, "hk4e_global");
        assert_eq!(list[0].latest_tag.as_deref(), Some("7.2.0"));
        assert_eq!(list[0].package_id.as_deref(), Some("ScSYQBFhu9"));
        // 空 tag 不能当成预下载版本
        assert!(list[0].pre_download_tag.is_none());
    }

    #[test]
    fn branches_without_tag_stay_empty() {
        let body: Value = serde_json::from_str(
            r#"{ "data": { "game_branches": [ { "game": { "biz": "x" }, "main": { "branch": "main" } } ] } }"#,
        )
        .unwrap();
        let list = parse_branches(&body).unwrap();
        assert!(list[0].latest_tag.is_none());
    }

    #[test]
    fn parses_packages_with_sizes_and_totals() {
        let body: Value = serde_json::from_str(PACKAGE_FIXTURE).unwrap();
        let packages = parse_packages(&body).unwrap();
        assert_eq!(packages.biz, "hk4e_cn");
        let major = packages.major.expect("main.major 应存在");
        assert_eq!(major.version, "5.5.0");
        assert_eq!(major.chunks.len(), 2);
        assert_eq!(major.chunks[1].size, 4_954_655_471);
        assert_eq!(major.total_size, 10_737_418_240 + 4_954_655_471);
        assert_eq!(major.audio[0].language, "zh-cn");
        assert_eq!(packages.pre_download.unwrap().version, "5.6.0");
    }

    #[test]
    fn missing_optional_fields_degrade_instead_of_failing() {
        let body: Value = serde_json::json!({
            "retcode": 0,
            "data": { "game_packages": [ { "game": { "biz": "hkrpg_cn" }, "main": {} } ] }
        });
        let packages = parse_packages(&body).unwrap();
        assert!(packages.major.is_none());
        assert!(packages.pre_download.is_none());
    }

    #[test]
    fn retcode_error_is_reported() {
        let body: Value = serde_json::json!({ "retcode": -1, "message": "boom" });
        let error = check_retcode(&body).unwrap_err();
        assert_eq!(error.code, "network");
        assert!(error.message.contains("boom"));
    }

    #[test]
    fn malformed_payload_returns_decode_error() {
        let body: Value = serde_json::json!({ "retcode": 0, "data": {} });
        assert_eq!(parse_packages(&body).unwrap_err().code, "decode");
        assert_eq!(parse_basic_info(&body).unwrap_err().code, "decode");
        assert_eq!(parse_content(&body).unwrap_err().code, "decode");
    }

    #[test]
    #[ignore = "需要访问官方接口；仅用于本机联调"]
    fn live_content_endpoints() {
        let client = HttpClient::new();
        for (region, game_id) in [
            (catalog::Region::Cn, "1Z8W5NHUQb"),
            (catalog::Region::Global, "gopR6Cufr3"),
        ] {
            let url = region.api().content_url(crate::lang::for_region(region), game_id);
            let body = client
                .get_json(&url)
                .unwrap_or_else(|err| panic!("{url}: {err}"));
            let content = parse_content(&body).unwrap();
            assert!(!content.posts.is_empty(), "{url}");
            println!(
                "{url}: {} banners / {} posts",
                content.banners.len(),
                content.posts.len()
            );
        }
    }

    const CONTENT_FIXTURE: &str = r#"{
        "retcode": 0,
        "data": { "content": {
            "game": { "biz": "hk4e_cn" },
            "banners": [
                { "image": { "url": "https://cdn/banner.png", "link": "https://act/1" } },
                { "image": { "url": "", "link": "https://act/skip-me" } }
            ],
            "posts": [
                { "type": "POST_TYPE_ACTIVITY", "title": "活动一", "link": "https://post/1", "date": "12/01" },
                { "type": "POST_TYPE_ANNOUNCE", "title": "公告一", "link": "https://post/2", "date": "11/30" },
                { "type": "POST_TYPE_INFO", "title": "资讯一", "link": "https://post/3", "date": "11/29" },
                { "title": "", "link": "https://post/skip" }
            ],
            "social_media_list": [
                {
                    "icon": { "url": "https://cdn/icon.png", "link": "https://miyoushe/" },
                    "qr_image": { "url": "https://cdn/qr.png" },
                    "qr_desc": "扫码下载官方社区",
                    "links": [
                        { "title": "访问米游社网页", "link": "https://miyoushe/" },
                        { "title": "充值中心", "link": "https://payment/" }
                    ]
                },
                { "icon": { "url": "https://cdn/no-link.png", "link": "" }, "links": [] }
            ]
        } }
    }"#;

    #[test]
    fn parses_banners_posts_and_media() {
        let body: Value = serde_json::from_str(CONTENT_FIXTURE).unwrap();
        let content = parse_content(&body).unwrap();

        assert_eq!(content.banners.len(), 1, "空图片地址的轮播应被跳过");
        assert_eq!(content.banners[0].link, "https://act/1");

        assert_eq!(content.posts.len(), 3, "空标题的帖子应被跳过");
        assert_eq!(content.posts[0].kind, "activity");
        assert_eq!(content.posts[1].kind, "announce");
        assert_eq!(content.posts[2].kind, "info");
        assert_eq!(content.posts[0].date, "12/01");

        assert_eq!(content.media.len(), 1, "没有链接的入口不应显示");
        assert_eq!(content.media[0].icon_url, "https://cdn/icon.png");
        assert_eq!(content.media[0].links.len(), 2);
        assert_eq!(content.media[0].links[1].title, "充值中心");
    }

    #[test]
    fn unknown_post_type_falls_back_to_info() {
        let body = serde_json::json!({
            "retcode": 0,
            "data": { "content": {
                "posts": [ { "type": "POST_TYPE_SOMETHING_NEW", "title": "未知类型", "link": "https://x" } ]
            } }
        });
        let content = parse_content(&body).unwrap();
        assert_eq!(content.posts[0].kind, "info");
    }

    #[test]
    fn missing_optional_content_sections_are_empty() {
        let body = serde_json::json!({ "retcode": 0, "data": { "content": {} } });
        let content = parse_content(&body).unwrap();
        assert!(content.banners.is_empty());
        assert!(content.posts.is_empty());
        assert!(content.media.is_empty());
    }
}
