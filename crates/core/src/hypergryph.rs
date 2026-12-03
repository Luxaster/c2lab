//! 鹰角（Hypergryph / GRYPHLINE）启动器协议：版本清单与主页资讯。
//!
//! 和库洛的区别：版本接口一次给全部「1 GB 分卷 zip」的地址与 md5，
//! 下载后按顺序拼成一个 zip 再解压；资讯走 `batch_proxy`，一次拿轮播 / 公告 / 主视觉。

use crate::error::{CoreError, Result};
use serde_json::{json, Value};

/// 启动器 API 根（`launcher.hypergryph.com`）。
pub const LAUNCHER_API: &str = "https://launcher.hypergryph.com";

/// 终末地（Endfield）的 appcode。
///
/// 这是鹰角官方启动器发请求时带的参数（抓包自 `batch_proxy`），不是账号凭据，
/// 也不绑定用户。官方随时可能更换；换了之后把这里改成新值即可，
/// 或者用环境变量 `C2LAB_ENDFIELD_APPCODE` 覆盖（见 `endfield_appcode()`）。
pub const ENDFIELD_APPCODE: &str = "6LL0KJuqHBVz33WK";

/// 允许用环境变量覆盖 appcode，方便官方更换后不改代码就能用。
pub fn endfield_appcode() -> String {
    std::env::var("C2LAB_ENDFIELD_APPCODE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| ENDFIELD_APPCODE.to_string())
}

/// 所有接口共用的渠道参数。
const CHANNEL_QUERY: &str = "channel=1&sub_channel=1&platform=Windows&language=zh-cn&source=launcher";

/// 一个下载分卷（`xxx.zip.001`…）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub url: String,
    pub md5: String,
    pub size: u64,
}

/// `get_latest` 的结果：版本 + 分卷表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    pub version: String,
    /// 解压后的体积（官方给的 total_size），装完占多少磁盘
    pub total_size: u64,
    pub packs: Vec<Pack>,
}

impl Latest {
    /// 需要下载的总字节数。
    pub fn download_size(&self) -> u64 {
        self.packs.iter().map(|pack| pack.size).sum()
    }
}

/// 轮播图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub url: String,
    pub link: String,
}

/// 资讯条目（公告 / 新闻 / 资讯）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub kind: &'static str,
    pub title: String,
    pub link: String,
    pub date: String,
}

/// 主页内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    pub banners: Vec<Banner>,
    pub posts: Vec<Post>,
    /// 主视觉（背景图）
    pub hero: Option<String>,
}

/// 拉最新版本与分卷表。
pub fn fetch_latest(agent: &ureq::Agent, appcode: &str) -> Result<Latest> {
    let url = format!("{LAUNCHER_API}/api/game/get_latest?appcode={appcode}&{CHANNEL_QUERY}");
    let raw = get_text(agent, &url)?;
    parse_latest(&raw)
}

pub fn parse_latest(raw: &str) -> Result<Latest> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("版本清单不是合法 JSON: {err}")))?;
    let version = root
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if version.is_empty() {
        return Err(CoreError::invalid("版本清单里没有 version"));
    }

    let pkg = root
        .get("pkg")
        .filter(|value| value.is_object())
        .ok_or_else(|| CoreError::invalid("版本清单里没有 pkg"))?;

    let mut packs = Vec::new();
    if let Some(items) = pkg.get("packs").and_then(Value::as_array) {
        for item in items {
            let url = item.get("url").and_then(Value::as_str).unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            packs.push(Pack {
                url: url.to_string(),
                md5: item
                    .get("md5")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                // 官方把体积给成字符串，两种都兼容
                size: item
                    .get("package_size")
                    .and_then(as_u64)
                    .unwrap_or(0),
            });
        }
    }
    if packs.is_empty() {
        return Err(CoreError::invalid("版本清单里没有分卷"));
    }

    let total_size = pkg.get("total_size").and_then(as_u64).unwrap_or(0);
    Ok(Latest {
        version,
        total_size,
        packs,
    })
}

/// 拉主页内容：轮播 + 分组资讯 + 主视觉。
pub fn fetch_content(agent: &ureq::Agent, appcode: &str) -> Result<Content> {
    let req = json!({
        "appcode": appcode,
        "language": "zh-cn",
        "channel": "1",
        "sub_channel": "1",
        "platform": "Windows",
        "source": "launcher",
    });
    let body = json!({
        "proxy_reqs": [
            { "kind": "get_banner", "get_banner_req": req },
            { "kind": "get_announcement", "get_announcement_req": req },
            { "kind": "get_main_bg_image", "get_main_bg_image_req": req },
        ]
    });
    let url = format!("{LAUNCHER_API}/api/proxy/web/batch_proxy");
    let response = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|err| CoreError::network(format!("请求失败 {url}: {err}")))?;
    let raw = response
        .into_string()
        .map_err(|err| CoreError::network(format!("读取响应失败: {err}")))?;
    parse_content(&raw)
}

pub fn parse_content(raw: &str) -> Result<Content> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|err| CoreError::invalid(format!("主页内容不是合法 JSON: {err}")))?;
    let responses = root
        .get("proxy_rsps")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::invalid("主页内容缺少 proxy_rsps"))?;

    let mut content = Content::default();
    for item in responses {
        match item.get("kind").and_then(Value::as_str).unwrap_or_default() {
            "get_banner" => {
                let Some(banners) = item
                    .get("get_banner_rsp")
                    .and_then(|value| value.get("banners"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for banner in banners {
                    let url = banner.get("url").and_then(Value::as_str).unwrap_or_default();
                    if url.is_empty() {
                        continue;
                    }
                    content.banners.push(Banner {
                        url: url.to_string(),
                        link: banner
                            .get("jump_url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    });
                }
            }
            "get_announcement" => {
                let Some(tabs) = item
                    .get("get_announcement_rsp")
                    .and_then(|value| value.get("tabs"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for tab in tabs {
                    let kind = post_kind(tab.get("tabName").and_then(Value::as_str).unwrap_or_default());
                    let Some(items) = tab.get("announcements").and_then(Value::as_array) else {
                        continue;
                    };
                    for post in items {
                        let title = post
                            .get("content")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if title.is_empty() {
                            continue;
                        }
                        content.posts.push(Post {
                            kind,
                            title: title.to_string(),
                            link: post
                                .get("jump_url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            date: post
                                .get("start_ts")
                                .and_then(as_u64)
                                .map(|ts| month_day(ts / 1000))
                                .unwrap_or_default(),
                        });
                    }
                }
            }
            "get_main_bg_image" => {
                content.hero = item
                    .get("get_main_bg_image_rsp")
                    .and_then(|value| value.get("main_bg_image"))
                    .and_then(|value| value.get("url"))
                    .and_then(Value::as_str)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned);
            }
            _ => {}
        }
    }
    Ok(content)
}

fn post_kind(tab: &str) -> &'static str {
    match tab {
        "公告" => "announce",
        "新闻" => "info",
        _ => "activity",
    }
}

/// 官方字段有的给数字、有的给字符串。
fn as_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// 把 epoch 秒换成 `MM-DD`（不用引入时间库）。
fn month_day(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let (_, month, day) = civil_from_days(days);
    format!("{month:02}-{day:02}")
}

/// Howard Hinnant 的 civil_from_days：把「1970 起的第几天」换成 (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_latest_with_string_and_number_sizes() {
        let raw = r#"{
            "version": "1.7.2",
            "pkg": {
                "total_size": 139616630895,
                "packs": [
                    {"url": "https://cdn/a.zip.001", "md5": "aa", "package_size": "1073741824"},
                    {"url": "https://cdn/a.zip.002", "md5": "bb", "package_size": 1073741824}
                ]
            }
        }"#;
        let latest = parse_latest(raw).unwrap();
        assert_eq!(latest.version, "1.7.2");
        assert_eq!(latest.packs.len(), 2);
        assert_eq!(latest.download_size(), 2 * 1_073_741_824);
        assert_eq!(latest.total_size, 139_616_630_895);
    }

    #[test]
    fn empty_pack_list_is_rejected() {
        assert!(parse_latest(r#"{"version":"1.0","pkg":{"packs":[]}}"#).is_err());
        assert!(parse_latest(r#"{"pkg":{"packs":[{"url":"x"}]}}"#).is_err());
    }

    #[test]
    fn parses_content_banners_posts_and_hero() {
        let raw = r#"{"proxy_rsps":[
            {"kind":"get_banner","get_banner_rsp":{"banners":[
                {"url":"https://img/1.png","jump_url":"https://endfield.hypergryph.com/news/1"},
                {"url":"","jump_url":""}
            ]}},
            {"kind":"get_announcement","get_announcement_rsp":{"tabs":[
                {"tabName":"公告","announcements":[{"content":"更新说明","jump_url":"https://a","start_ts":"1795748400000"}]},
                {"tabName":"资讯","announcements":[{"content":"版本导览","jump_url":"https://b","start_ts":1795748400000}]}
            ]}},
            {"kind":"get_main_bg_image","get_main_bg_image_rsp":{"main_bg_image":{"url":"https://img/bg.png"}}}
        ]}"#;
        let content = parse_content(raw).unwrap();
        assert_eq!(content.banners.len(), 1, "空 url 要丢掉");
        assert_eq!(content.banners[0].link, "https://endfield.hypergryph.com/news/1");
        assert_eq!(content.posts.len(), 2);
        assert_eq!(content.posts[0].kind, "announce");
        assert_eq!(content.posts[1].kind, "activity");
        assert_eq!(content.posts[0].title, "更新说明");
        // 1795748400 秒 = 2026-11-27（UTC）
        assert_eq!(content.posts[0].date, "11-27");
        assert_eq!(content.hero.as_deref(), Some("https://img/bg.png"));
    }

    #[test]
    fn month_day_matches_known_dates() {
        assert_eq!(month_day(0), "01-01");
        assert_eq!(month_day(1_795_748_400), "11-27");
    }

    #[test]
    #[ignore = "需要访问鹰角启动器接口；仅用于本机联调"]
    fn live_endfield_latest_and_content() {
        let agent = ureq::AgentBuilder::new().build();
        let latest = fetch_latest(&agent, ENDFIELD_APPCODE).unwrap();
        assert!(latest.packs.len() > 10, "分卷数 {}", latest.packs.len());
        assert!(latest.download_size() > 10_000_000_000);

        let content = fetch_content(&agent, ENDFIELD_APPCODE).unwrap();
        assert!(!content.banners.is_empty());
        assert!(!content.posts.is_empty());
        assert!(content.hero.is_some());
        eprintln!(
            "终末地 {}：{} 卷 / {:.1} GB，轮播 {}，资讯 {}",
            latest.version,
            latest.packs.len(),
            latest.download_size() as f64 / 1e9,
            content.banners.len(),
            content.posts.len()
        );
    }
}
