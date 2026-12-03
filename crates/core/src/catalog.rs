//! 游戏与区服目录。
//!
//! `(game, region)` 是启动器的最小单位，`biz` 是跨接口、跨文件系统的主键。
//! 新增一个区服只需要在 `ENTRIES` 里加一行，前端不需要改动。

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    Cn,
    Global,
}

impl Region {
    pub fn as_str(self) -> &'static str {
        match self {
            Region::Cn => "cn",
            Region::Global => "global",
        }
    }

    /// 磁贴上的区域角标
    pub fn label(self) -> &'static str {
        match self {
            Region::Cn => "国服",
            Region::Global => "国际服",
        }
    }

    pub fn api(self) -> ApiEndpoint {
        match self {
            Region::Cn => CN_API,
            Region::Global => GLOBAL_API,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum GameKind {
    #[serde(rename = "genshin")]
    Genshin,
    #[serde(rename = "starRail")]
    StarRail,
    #[serde(rename = "zzz")]
    Zzz,
    #[serde(rename = "hi3")]
    Hi3,
    #[serde(rename = "petitPlanet")]
    PetitPlanet,
    #[serde(rename = "wuwa")]
    WutheringWaves,
    #[serde(rename = "endfield")]
    Endfield,
    #[serde(rename = "nte")]
    Nte,
}

/// 发行商：决定素材从哪来、版本与下载走哪套协议。
///
/// 目前只有米哈游能走 HoYoPlay 同步；其余厂商的条目先只做「展示 + 探测 + 启动」，
/// 它们的清单/下载协议按厂商单独接（见 catalog 里各条的 `game_id` 为空即为非米哈游）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Vendor {
    MiHoYo,
    Kuro,
    Hypergryph,
    PerfectWorld,
}

/// 非米哈游条目的官方素材：这些游戏没有 HoYoPlay 接口，图只能按固定地址取。
/// 留空表示还没找到稳定地址，前端会退回文字标题而不是隐藏整块。
#[derive(Clone, Copy, Debug)]
pub struct EntryAssets {
    pub logo: &'static str,
    pub icon: &'static str,
    pub background: &'static str,
}

impl GameKind {
    pub fn name_cn(self) -> &'static str {
        match self {
            GameKind::Genshin => "原神",
            GameKind::StarRail => "崩坏：星穹铁道",
            GameKind::Zzz => "绝区零",
            GameKind::Hi3 => "崩坏3",
            GameKind::PetitPlanet => "星布谷地",
            GameKind::WutheringWaves => "鸣潮",
            GameKind::Endfield => "明日方舟：终末地",
            GameKind::Nte => "异环",
        }
    }

    pub fn name_en(self) -> &'static str {
        match self {
            GameKind::Genshin => "Genshin Impact",
            GameKind::StarRail => "Honkai: Star Rail",
            GameKind::Zzz => "Zenless Zone Zero",
            GameKind::Hi3 => "Honkai Impact 3rd",
            GameKind::PetitPlanet => "Petit Planet",
            GameKind::WutheringWaves => "Wuthering Waves",
            GameKind::Endfield => "Arknights: Endfield",
            GameKind::Nte => "Neverness to Everness",
        }
    }

    pub fn vendor(self) -> Vendor {
        match self {
            GameKind::Genshin
            | GameKind::StarRail
            | GameKind::Zzz
            | GameKind::Hi3
            | GameKind::PetitPlanet => Vendor::MiHoYo,
            GameKind::WutheringWaves => Vendor::Kuro,
            GameKind::Endfield => Vendor::Hypergryph,
            GameKind::Nte => Vendor::PerfectWorld,
        }
    }

    /// 官方素材地址；米哈游条目走 `getGames`，这里返回 None。
    ///
    /// 图标取自发行商在 App Store 上架时自己上传的 512×512 图（Apple CDN，地址稳定）；
    /// 主视觉/字标取自官网 CDN。拿不到的那一项留空串，前端会跳过它（图标缺失时退回文字标题）。
    pub fn assets(self) -> Option<EntryAssets> {
        match self {
            GameKind::WutheringWaves => Some(EntryAssets {
                logo: "",
                icon: "https://is1-ssl.mzstatic.com/image/thumb/Purple211/v4/21/b5/e7/21b5e794-b277-cbaa-406e-f93535bec0de/AppIcon-0-0-1x_U007emarketing-0-8-0-85-220.png/512x512bb.jpg",
                background: "",
            }),
            GameKind::Endfield => Some(EntryAssets {
                logo: "https://web-static.hg-cdn.com/endfield/official-v4/_next/static/media/title.885fec59.png",
                icon: "https://is1-ssl.mzstatic.com/image/thumb/Purple211/v4/27/37/a1/2737a1b0-5428-64a6-0c4e-6fb34fc02e05/AppIcon-0-0-1x_U007emarketing-0-8-0-85-220.png/512x512bb.jpg",
                background: "https://web-static.hg-cdn.com/upload/image/20261006/7fd952a677f430df10417ac5e2199bed.jpg",
            }),
            GameKind::Nte => Some(EntryAssets {
                logo: "",
                icon: "https://is1-ssl.mzstatic.com/image/thumb/Purple221/v4/39/62/a3/3962a3e8-cfd6-ba1a-0c56-970e7efd8f20/AppIcon-0-0-1x_U007emarketing-0-8-0-85-220.png/512x512bb.jpg",
                background: "https://nte.perfectworld.com/public/images/share.jpg",
            }),
            _ => None,
        }
    }
}

/// HoYoPlay 接口端点。国服与国际服是两套独立域名 + launcher_id。
///
/// 语言不写死在这里：同一台机器上系统语言可能变化，语言要由 [`crate::lang`] 运行时决定。
#[derive(Clone, Copy, Debug)]
pub struct ApiEndpoint {
    pub base_url: &'static str,
    pub launcher_id: &'static str,
    /// Sophon 构建清单服务（与 `base_url` 不同域）
    pub sophon_build: &'static str,
}

pub const CN_API: ApiEndpoint = ApiEndpoint {
    base_url: "https://hyp-api.mihoyo.com",
    launcher_id: "jGHBHlcOq1",
    sophon_build: "https://downloader-api.mihoyo.com/downloader/sophon_chunk/api/getBuild",
};

pub const GLOBAL_API: ApiEndpoint = ApiEndpoint {
    base_url: "https://sg-hyp-api.hoyoverse.com",
    launcher_id: "VYTpXlbWo8",
    sophon_build: "https://sg-public-api.hoyoverse.com/downloader/sophon_chunk/api/getBuild",
};

impl ApiEndpoint {
    pub fn basic_info_url(&self, language: &str) -> String {
        format!(
            "{}/hyp/hyp-connect/api/getAllGameBasicInfo?launcher_id={}&language={}",
            self.base_url, self.launcher_id, language
        )
    }

    pub fn packages_url(&self, language: &str, game_id: &str) -> String {
        format!(
            "{}/hyp/hyp-connect/api/getGamePackages?launcher_id={}&game_ids[]={}&language={}",
            self.base_url, self.launcher_id, game_id, language
        )
    }

    /// 轮播图 / 资讯：注意这里是 `game_id`（单数），用 `game_ids[]` 会 404
    pub fn content_url(&self, language: &str, game_id: &str) -> String {
        format!(
            "{}/hyp/hyp-connect/api/getGameContent?launcher_id={}&language={}&game_id={}",
            self.base_url, self.launcher_id, language, game_id
        )
    }

    /// 分支信息：「官方当前最新版本」（`main.tag`）与增量包 id 只在这里，
    /// `getGamePackages` 给的是全量包基线，常年落后于最新版本。
    pub fn branches_url(&self, language: &str, game_id: &str) -> String {
        format!(
            "{}/hyp/hyp-connect/api/getGameBranches?launcher_id={}&game_ids[]={}&language={}",
            self.base_url, self.launcher_id, game_id, language
        )
    }

    /// Sophon 构建清单：新版游戏只在这里发，`getGamePackages` 已经停更。
    /// 注意它不在 `hyp-api` 域名下，国服 / 国际服各有自己的下载服务主机。
    pub fn sophon_build_url(&self) -> &'static str {
        self.sophon_build
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GameEntry {
    /// 稳定主键，等于 `biz`
    pub key: &'static str,
    /// HoYoPlay 接口里的游戏 id
    pub game_id: &'static str,
    pub game: GameKind,
    pub region: Region,
    pub exe_name: &'static str,
    /// 安装根目录下的候选相对路径，可能是多层
    pub folder_candidates: &'static [&'static str],
    /// 注册表候选键（完整路径）
    pub registry_keys: &'static [&'static str],
}

impl GameEntry {
    pub fn api(&self) -> ApiEndpoint {
        self.region.api()
    }

    pub fn display_name(&self) -> &'static str {
        match self.region {
            Region::Cn => self.game.name_cn(),
            Region::Global => self.game.name_en(),
        }
    }

    /// 按界面语言取显示名：中文界面统一用中文名，其它语言用官方英文名。
    /// 国服条目在英文界面下仍用官方中文名，因为国服客户端没有英文名。
    pub fn localized_name(&self, language: &str) -> &'static str {
        if crate::lang::is_chinese(language) || self.region == Region::Cn {
            self.game.name_cn()
        } else {
            self.game.name_en()
        }
    }

    pub fn installed_dir_hint(&self) -> &'static str {
        self.folder_candidates.first().copied().unwrap_or(self.key)
    }

    /// 能不能走 HoYoPlay 同步版本与素材：只有米哈游条目有 `game_id`。
    /// 其余厂商的版本/下载要按自家协议单独接，在那之前界面只做展示、探测与启动。
    pub fn syncs_with_hoyoplay(&self) -> bool {
        self.game.vendor() == Vendor::MiHoYo
    }

    /// 有没有任何官方清单可同步版本：HoYoPlay 或者已经接入的外部厂商清单。
    /// 刷新版本时用这个判断，素材/活动仍然只走 HoYoPlay。
    pub fn has_official_sync(&self) -> bool {
        self.syncs_with_hoyoplay() || has_manifest(self.game)
    }
}

/// 4 款游戏 × 2 个区服 = 8 个磁贴。两个服是彼此独立的记录。
pub const ENTRIES: &[GameEntry] = &[
    GameEntry {
        key: "hk4e_cn",
        game_id: "1Z8W5NHUQb",
        game: GameKind::Genshin,
        region: Region::Cn,
        exe_name: "YuanShen.exe",
        folder_candidates: &["Genshin Impact Game", "原神"],
        registry_keys: &["SOFTWARE\\miHoYo\\原神", "SOFTWARE\\miHoYo\\Genshin Impact"],
    },
    GameEntry {
        key: "hk4e_global",
        game_id: "gopR6Cufr3",
        game: GameKind::Genshin,
        region: Region::Global,
        exe_name: "GenshinImpact.exe",
        folder_candidates: &["Genshin Impact game", "Genshin Impact Game"],
        registry_keys: &[
            "SOFTWARE\\miHoYo\\Genshin Impact",
            "SOFTWARE\\Cognosphere\\Genshin Impact",
        ],
    },
    GameEntry {
        key: "hkrpg_cn",
        game_id: "64kMb5iAWu",
        game: GameKind::StarRail,
        region: Region::Cn,
        exe_name: "StarRail.exe",
        folder_candidates: &["Star Rail\\Game", "Star Rail"],
        registry_keys: &[
            "SOFTWARE\\miHoYo\\崩坏：星穹铁道",
            "SOFTWARE\\miHoYo\\Star Rail",
        ],
    },
    GameEntry {
        key: "hkrpg_global",
        game_id: "4ziysqXOQ8",
        game: GameKind::StarRail,
        region: Region::Global,
        exe_name: "StarRail.exe",
        folder_candidates: &["Star Rail\\Game", "Star Rail"],
        registry_keys: &[
            "SOFTWARE\\Cognosphere\\Star Rail",
            "SOFTWARE\\miHoYo\\Star Rail",
        ],
    },
    GameEntry {
        key: "nap_cn",
        game_id: "x6znKlJ0xK",
        game: GameKind::Zzz,
        region: Region::Cn,
        exe_name: "ZenlessZoneZero.exe",
        folder_candidates: &["ZenlessZoneZero Game", "绝区零"],
        registry_keys: &[
            "SOFTWARE\\miHoYo\\绝区零",
            "SOFTWARE\\miHoYo\\ZenlessZoneZero",
        ],
    },
    GameEntry {
        key: "nap_global",
        game_id: "U5hbdsT9W7",
        game: GameKind::Zzz,
        region: Region::Global,
        exe_name: "ZenlessZoneZero.exe",
        folder_candidates: &["ZenlessZoneZero Game"],
        registry_keys: &[
            "SOFTWARE\\Cognosphere\\ZenlessZoneZero",
            "SOFTWARE\\miHoYo\\ZenlessZoneZero",
        ],
    },
    GameEntry {
        key: "bh3_cn",
        game_id: "osvnlOc0S8",
        game: GameKind::Hi3,
        region: Region::Cn,
        exe_name: "BH3.exe",
        folder_candidates: &["Honkai Impact 3rd", "崩坏3"],
        registry_keys: &[
            "SOFTWARE\\miHoYo\\崩坏3",
            "SOFTWARE\\miHoYo\\Honkai Impact 3rd",
        ],
    },
    GameEntry {
        key: "bh3_global",
        game_id: "5TIVvvcwtM",
        game: GameKind::Hi3,
        region: Region::Global,
        exe_name: "BH3.exe",
        folder_candidates: &["Honkai Impact 3rd"],
        registry_keys: &[
            "SOFTWARE\\Cognosphere\\Honkai Impact 3rd",
            "SOFTWARE\\miHoYo\\Honkai Impact 3rd",
        ],
    },
    GameEntry {
        key: "hyg_cn",
        game_id: "ERYDdvf0w8",
        game: GameKind::PetitPlanet,
        region: Region::Cn,
        exe_name: "PetitPlanet.exe",
        folder_candidates: &["Petit Planet", "星布谷地"],
        registry_keys: &["SOFTWARE\\miHoYo\\星布谷地", "SOFTWARE\\miHoYo\\Petit Planet"],
    },
    GameEntry {
        key: "hyg_global",
        game_id: "viiywh5G2H",
        game: GameKind::PetitPlanet,
        region: Region::Global,
        exe_name: "PetitPlanet.exe",
        folder_candidates: &["Petit Planet"],
        registry_keys: &["SOFTWARE\\Cognosphere\\Petit Planet"],
    },
    // ---- 以下三款不是米哈游的：只走一家「国服」，没有 HoYoPlay 的 game_id ----
    // 客户端文件名与目录按各行启动器的常见安装形态写，换版本可能变；
    // 自动探测不到时可以在设置里给这一条手工指定目录。
    GameEntry {
        key: "wuwa_cn",
        game_id: "",
        game: GameKind::WutheringWaves,
        region: Region::Cn,
        exe_name: "Wuthering Waves.exe",
        folder_candidates: &["Wuthering Waves", "Wuthering Waves Game"],
        registry_keys: &[],
    },
    GameEntry {
        key: "endfield_cn",
        game_id: "",
        game: GameKind::Endfield,
        region: Region::Cn,
        exe_name: "Endfield.exe",
        folder_candidates: &["Endfield", "明日方舟：终末地"],
        registry_keys: &[],
    },
    // 异环（NTE）：协议还没接，先不放进清单。
    // 接口与素材地址都留着（GameKind::Nte / assets()），要做的时候把这九行取消注释即可。
    // GameEntry {
    //     key: "nte_cn",
    //     game_id: "",
    //     game: GameKind::Nte,
    //     region: Region::Cn,
    //     exe_name: "NTE.exe",
    //     folder_candidates: &["NTE", "异环"],
    //     registry_keys: &[],
    // },
];

/// 库洛启动器清单（国服）。目前只接鸣潮：战双的 index token 要运行时换取，暂不接入。
pub const KURO_WUWA_CN_INDEX: &str =
    "https://prod-cn-alicdn-gamestarter.kurogame.com/launcher/game/G152/10003_Y8xXrXk65DqFHEDgApn3cpK5lfczpFx5/index.json";

/// 某款游戏走哪套官方清单；None 表示还没接。
pub fn manifest_url(game: GameKind) -> Option<&'static str> {
    match game {
        GameKind::WutheringWaves => Some(KURO_WUWA_CN_INDEX),
        _ => None,
    }
}

/// 这款游戏有没有我们可以直接用的官方清单（库洛 / 鹰角）。
pub fn has_manifest(game: GameKind) -> bool {
    matches!(game, GameKind::WutheringWaves | GameKind::Endfield)
}

pub fn find(key: &str) -> Option<&'static GameEntry> {
    ENTRIES.iter().find(|entry| entry.key == key)
}

/// 探测注册表时枚举的父键：官方启动器会在这些父键下按游戏名建子键。
pub const REGISTRY_PARENTS: &[&str] = &["SOFTWARE\\miHoYo", "SOFTWARE\\Cognosphere"];

/// 注册表键名本身就带区服信息：Cognosphere 由国际服客户端写入，miHoYo 由国服写入。
pub fn region_of_registry_key(key: &str) -> Region {
    let lower = key.to_ascii_lowercase();
    if lower.starts_with("software\\cognosphere") {
        Region::Global
    } else {
        Region::Cn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_unique_and_resolvable() {
        let mut keys: Vec<_> = ENTRIES.iter().map(|entry| entry.key).collect();
        let total = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), total, "key 必须唯一");
        assert_eq!(total, 12, "米哈游 5 × 2 + 其它厂商 2 条单区服（异环暂未接入）");
        for entry in ENTRIES {
            assert!(find(entry.key).is_some());
        }
    }

    #[test]
    fn both_regions_exist_for_every_mihoyo_game() {
        for game in [
            GameKind::Genshin,
            GameKind::StarRail,
            GameKind::Zzz,
            GameKind::Hi3,
            GameKind::PetitPlanet,
        ] {
            for region in [Region::Cn, Region::Global] {
                assert!(
                    ENTRIES
                        .iter()
                        .any(|entry| entry.game == game && entry.region == region),
                    "{game:?} 缺少 {region:?}"
                );
            }
        }
    }

    #[test]
    fn other_publishers_have_no_hoyoplay_sync() {
        for entry in ENTRIES.iter().filter(|entry| !entry.syncs_with_hoyoplay()) {
            assert!(entry.game_id.is_empty(), "{} 不应带 game_id", entry.key);
            assert!(entry.game.vendor() != Vendor::MiHoYo);
            assert!(!entry.folder_candidates.is_empty(), "{} 需要探测目录", entry.key);
        }
        // 两款外部游戏各自一条，且都是国服（异环注释掉了，见 ENTRIES）
        let external: Vec<_> = ENTRIES
            .iter()
            .filter(|entry| !entry.syncs_with_hoyoplay())
            .collect();
        assert_eq!(external.len(), 2);
        assert!(external.iter().all(|entry| entry.region == Region::Cn));
    }

    #[test]
    fn urls_point_at_matching_region_hosts() {
        assert!(CN_API.basic_info_url("zh-cn").contains("hyp-api.mihoyo.com"));
        assert!(GLOBAL_API.basic_info_url("en-us").contains("hoyoverse.com"));
        assert!(CN_API
            .packages_url("zh-cn", "1Z8W5NHUQb")
            .contains("game_ids[]=1Z8W5NHUQb"));
    }

    #[test]
    fn content_url_keeps_language_and_game_id_in_the_right_slots() {
        let url = GLOBAL_API.content_url("en-us", "gopR6Cufr3");
        assert!(url.contains("language=en-us"), "{url}");
        assert!(url.ends_with("game_id=gopR6Cufr3"), "{url}");
        assert!(!url.contains("language=gopR6Cufr3"), "{url}");
    }

    #[test]
    fn localized_name_follows_interface_language() {
        let global = find("hk4e_global").unwrap();
        let cn = find("hk4e_cn").unwrap();
        assert_eq!(global.localized_name("zh-cn"), "原神");
        assert_eq!(global.localized_name("en-us"), "Genshin Impact");
        // 国服客户端只有官方中文名，英文界面下也不编造英文名
        assert_eq!(cn.localized_name("en-us"), "原神");
    }

    #[test]
    fn registry_key_maps_to_owning_region() {
        assert_eq!(
            region_of_registry_key("SOFTWARE\\Cognosphere\\Star Rail"),
            Region::Global
        );
        assert_eq!(
            region_of_registry_key("SOFTWARE\\miHoYo\\崩坏3"),
            Region::Cn
        );
        assert_eq!(
            region_of_registry_key("SOFTWARE\\miHoYo\\Star Rail"),
            Region::Cn
        );
    }
}
