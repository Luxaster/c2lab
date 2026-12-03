//! 版本号比较。官方版本形如 `5.5.0`，也可能带后缀（`5.5.0_12345`）。

use std::cmp::Ordering;

/// 只取每段的数字前缀，非数字后缀忽略：`5.5.0_123` → [5, 5, 0]
fn segments(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .map(|digits| digits.parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn compare(left: &str, right: &str) -> Ordering {
    let left = segments(left);
    let right = segments(right);
    let len = left.len().max(right.len());
    for index in 0..len {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// 本地未安装（或版本未知）时，远端版本一律视为需要安装
pub fn is_newer(remote: &str, local: Option<&str>) -> bool {
    match local {
        None => true,
        Some(local) if local.trim().is_empty() => true,
        Some(local) => compare(remote, local) == Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_numeric_segments() {
        assert!(is_newer("5.5.0", Some("5.4.9")));
        assert!(!is_newer("5.5.0", Some("5.5.0")));
        assert!(!is_newer("5.4.0", Some("5.5.0")));
        assert!(is_newer("6.0.0", Some("5.99.99")));
    }

    #[test]
    fn tolerates_suffixes_and_short_versions() {
        assert!(is_newer("5.5.0_12345", Some("5.5.0")) == false);
        assert!(is_newer("5.5.1", Some("5.5")));
        assert!(is_newer("v6.1.0", Some("6.0.9")));
    }

    #[test]
    fn unknown_local_version_means_install() {
        assert!(is_newer("5.5.0", None));
        assert!(is_newer("5.5.0", Some("")));
    }

    #[test]
    fn garbage_input_does_not_panic() {
        assert_eq!(compare("abc", "def"), Ordering::Equal);
        assert!(is_newer("5.5.0", Some("abc")));
    }
}
