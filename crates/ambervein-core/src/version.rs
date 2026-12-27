use regex::Regex;
use std::cmp::Ordering;
use std::sync::OnceLock;

/// Natural alphanumeric comparison so `doc_v2.md` sorts before `doc_v10.md`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    while let (Some(&ac), Some(&bc)) = (ai.peek(), bi.peek()) {
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let mut a_num = String::new();
            while let Some(&c) = ai.peek() {
                if c.is_ascii_digit() {
                    a_num.push(c);
                    ai.next();
                } else {
                    break;
                }
            }
            let mut b_num = String::new();
            while let Some(&c) = bi.peek() {
                if c.is_ascii_digit() {
                    b_num.push(c);
                    bi.next();
                } else {
                    break;
                }
            }
            let an = a_num.trim_start_matches('0');
            let bn = b_num.trim_start_matches('0');
            let ord = an
                .len()
                .cmp(&bn.len())
                .then_with(|| an.cmp(bn))
                .then_with(|| a_num.len().cmp(&b_num.len()));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ac
                .to_lowercase()
                .cmp(bc.to_lowercase())
                .then_with(|| ac.cmp(&bc));
            if ord != Ordering::Equal {
                return ord;
            }
            ai.next();
            bi.next();
        }
    }
    ai.count().cmp(&bi.count())
}

#[derive(Debug, Clone)]
pub struct ParsedVersion {
    pub base_name: String,
    pub version_tag: String,
    pub looks_final: bool,
}

fn suffix_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?P<base>.+?)[_\-\s\.]+(?P<tag>v\d+(?:\.\d+)*|r\d+|rev\d+|final|draft|wip|beta|alpha|定稿|最终版|终稿|修改稿\d*|初稿|\d{8})$",
        )
        .expect("valid suffix version regex")
    })
}

fn paren_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<base>.+?)\s*\((?P<tag>\d+|final|定稿|最终版)\)$")
            .expect("valid paren version regex")
    })
}

fn prefix_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?P<tag>v\d+(?:\.\d+)*)[_\-\s]+(?P<rest>.+)$")
            .expect("valid prefix version regex")
    })
}

/// Extract version grouping metadata from a file or directory name.
pub fn parse_version_info(name: &str, is_dir: bool) -> Option<ParsedVersion> {
    let (stem, ext) = if is_dir {
        (name, "")
    } else {
        match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, e),
            _ => (name, ""),
        }
    };

    if let Some(caps) = suffix_regex().captures(stem) {
        let base_raw = caps.name("base")?.as_str().trim();
        let tag = caps.name("tag")?.as_str().trim().to_string();
        let looks_final = is_final_tag(&tag);
        let base_name = if ext.is_empty() {
            base_raw.to_string()
        } else {
            format!("{}.{}", base_raw, ext)
        };
        return Some(ParsedVersion {
            base_name,
            version_tag: tag,
            looks_final,
        });
    }

    if let Some(caps) = paren_regex().captures(stem) {
        let base_raw = caps.name("base")?.as_str().trim();
        let tag = format!("({})", caps.name("tag")?.as_str().trim());
        let looks_final = is_final_tag(&tag);
        let base_name = if ext.is_empty() {
            base_raw.to_string()
        } else {
            format!("{}.{}", base_raw, ext)
        };
        return Some(ParsedVersion {
            base_name,
            version_tag: tag,
            looks_final,
        });
    }

    // Detect versioned prefix folders/files like `v1_design`, `v2_design`, `v1.2_release`
    // Group by the trailing base stem so unrelated `v1_alpha` and `v2_beta` are not merged together,
    // while single-word version folders (e.g. `v1`, `v2`) still fall under a shared archive group.
    if let Some(caps) = prefix_regex().captures(stem) {
        let tag = caps.name("tag")?.as_str().trim().to_string();
        let rest = caps.name("rest")?.as_str().trim();
        let base_stem = if rest.is_empty() { "版本归档" } else { rest };
        let base_name = if ext.is_empty() {
            base_stem.to_string()
        } else {
            format!("{}.{}", base_stem, ext)
        };
        return Some(ParsedVersion {
            base_name,
            version_tag: tag,
            looks_final: false,
        });
    }

    None
}

fn is_final_tag(tag: &str) -> bool {
    let lower = tag.to_lowercase();
    lower.contains("final") || lower.contains("定稿") || lower.contains("最终版") || lower.contains("终稿")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_suffix_and_prefix_versions() {
        let a = parse_version_info("GAME_DESIGN_v2.md", false).unwrap();
        assert_eq!(a.base_name, "GAME_DESIGN.md");
        assert_eq!(a.version_tag, "v2");
        assert!(!a.looks_final);

        let b = parse_version_info("角色设定_定稿.png", false).unwrap();
        assert_eq!(b.base_name, "角色设定.png");
        assert!(b.looks_final);

        let c = parse_version_info("v1.2_release_candidate", true).unwrap();
        assert_eq!(c.version_tag, "v1.2");
        assert_eq!(c.base_name, "release_candidate");

        // Natural sort puts v2 before v10
        assert_eq!(natural_cmp("doc_v2.md", "doc_v10.md"), Ordering::Less);
        assert_eq!(natural_cmp("doc_v10.md", "doc_v2.md"), Ordering::Greater);
    }
}
