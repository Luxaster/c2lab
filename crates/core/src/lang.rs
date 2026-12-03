//! 系统语言探测。
//!
//! 官方接口的 `language` 参数直接决定拿到的图标、标题和活动文案语言。中文 Windows
//! 上如果给国际服写死 `en-us`，就会出现「中文界面 + 英文 LOGO」的割裂感，所以这里
//! 读一次系统界面语言，再按区服折算成接口能接受的语言标签。

use crate::catalog::Region;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    /// 用户界面语言（安装时选择的显示语言），返回 LANGID。
    fn GetUserDefaultUILanguage() -> u16;
}

/// HoYoPlay 接口支持的语言标签。
pub const SUPPORTED: &[&str] = &[
    "zh-cn", "zh-tw", "en-us", "ja-jp", "ko-kr", "es-es", "fr-fr", "ru-ru", "th-th", "vi-vn",
    "de-de", "id-id", "pt-pt",
];

/// LANGID → 接口语言标签。拆成纯函数才能用固定输入做单测。
pub fn map_langid(langid: u16) -> &'static str {
    let primary = langid & 0x03ff;
    let sub = langid >> 10;
    match primary {
        // 中文：台湾 / 香港 / 澳门用繁体，其余（含新加坡）走简体
        0x04 => {
            if matches!(sub, 1 | 3) {
                "zh-tw"
            } else {
                "zh-cn"
            }
        }
        0x07 => "de-de",
        0x09 => "en-us",
        0x0a => "es-es",
        0x0c => "fr-fr",
        0x11 => "ja-jp",
        0x12 => "ko-kr",
        0x16 => "pt-pt",
        0x19 => "ru-ru",
        0x1e => "th-th",
        0x21 => "id-id",
        0x2a => "vi-vn",
        _ => "en-us",
    }
}

pub fn system_language() -> &'static str {
    #[cfg(windows)]
    {
        // SAFETY: 无参数、无副作用的系统查询，任何线程都可调用
        let langid = unsafe { GetUserDefaultUILanguage() };
        let mapped = map_langid(langid);
        if SUPPORTED.contains(&mapped) {
            return mapped;
        }
    }
    "en-us"
}

pub fn is_chinese(lang: &str) -> bool {
    lang.starts_with("zh")
}

/// 某个区服实际使用的语言：国服启动器只提供简体中文内容，国际服跟随系统语言。
pub fn for_region(region: Region) -> &'static str {
    match region {
        Region::Cn => "zh-cn",
        Region::Global => system_language(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_variants_split_by_sub_language() {
        assert_eq!(map_langid(0x0804), "zh-cn", "zh-CN");
        assert_eq!(map_langid(0x1004), "zh-cn", "zh-SG 走简体");
        assert_eq!(map_langid(0x0404), "zh-tw", "zh-TW");
        assert_eq!(map_langid(0x0c04), "zh-tw", "zh-HK");
    }

    #[test]
    fn common_languages_map_to_supported_tags() {
        assert_eq!(map_langid(0x0409), "en-us");
        assert_eq!(map_langid(0x0411), "ja-jp");
        assert_eq!(map_langid(0x0412), "ko-kr");
        assert_eq!(map_langid(0x0407), "de-de");
        assert!(SUPPORTED.contains(&map_langid(0x040c)));
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(map_langid(0x9999), "en-us");
        assert_eq!(map_langid(0), "en-us");
    }

    #[test]
    fn cn_region_is_always_simplified_chinese() {
        assert_eq!(for_region(Region::Cn), "zh-cn");
        assert!(SUPPORTED.contains(&for_region(Region::Global)));
    }

    #[test]
    fn chinese_detection_covers_both_variants() {
        assert!(is_chinese("zh-cn"));
        assert!(is_chinese("zh-tw"));
        assert!(!is_chinese("en-us"));
    }
}
