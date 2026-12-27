use std::collections::HashMap;

/// Normalize a BCP-47-like locale tag (e.g. `"zh"`, `"zh-CN"`, `"en-US"`) into a safe trimmed token.
/// Rejects empty, overly long (>32 chars), or non-BCP-47 strings containing unsafe characters.
pub fn normalize_locale_tag(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let normalized = trimmed.replace('_', "-");
    if normalized.starts_with('-') || normalized.ends_with('-') || normalized.contains("--") {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    if lower == "zh"
        || lower == "zh-cn"
        || lower == "zh-sg"
        || lower == "zh-hans"
        || lower.starts_with("zh-hans-")
    {
        return Some("zh-CN".to_string());
    }
    if lower == "zh-tw" || lower == "zh-hk" || lower == "zh-hant" || lower.starts_with("zh-hant-") {
        return Some("zh-TW".to_string());
    }
    if lower == "en" || lower.starts_with("en-") {
        return Some("en".to_string());
    }
    Some(normalized)
}

/// Returns true when the given locale tag selects Chinese built-in UI / canvas dictionaries.
pub fn is_chinese_locale(locale: Option<&str>) -> bool {
    let Some(raw) = locale.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase().replace('_', "-");
    lower == "zh" || lower.starts_with("zh-")
}

/// Built-in engineering & game-dev dictionary for zero-cost Chinese canvas aliases.
pub fn infer_chinese_alias(name: &str, relative_path: &str, is_dir: bool) -> Option<String> {
    let lower = name.to_lowercase();
    let rel_lower = relative_path.to_lowercase();

    // Exact directory / file name dictionary
    let exact: &[(&str, &str)] = &[
        ("archive", "历史归档"),
        ("games", "游戏作品集"),
        ("src", "核心源码"),
        ("core", "核心逻辑"),
        ("data", "数据配置"),
        ("ui", "界面交互"),
        ("scripts", "自动化脚本"),
        ("build", "构建产物"),
        ("dist", "发布产物"),
        ("assets", "美术与媒体资产"),
        ("audio", "音频资源"),
        ("images", "图片资源"),
        ("docs", "项目文档"),
        ("tests", "测试用例"),
        ("config", "配置文件"),
        ("deploy.md", "部署与发版说明"),
        ("roadmap.md", "项目路线图"),
        ("game_design.md", "核心玩法策划案"),
        ("product_brief.md", "产品立项简报"),
        ("concept_brief.md", "概念设计简报"),
        ("handoff.md", "开发交接文档"),
        ("readme.md", "项目说明文档"),
        ("package.json", "前端依赖配置"),
        ("cargo.toml", "Rust 工程配置"),
    ];

    for (k, v) in exact {
        if lower == *k {
            return Some((*v).to_string());
        }
    }

    // Pattern fallbacks
    if is_dir {
        if lower.contains("shader") {
            return Some("着色器".to_string());
        }
        if lower.contains("scene") || lower.contains("level") {
            return Some("关卡场景".to_string());
        }
        if lower.contains("prefab") {
            return Some("预制体".to_string());
        }
        if lower.contains("sprite") || lower.contains("texture") {
            return Some("贴图素材".to_string());
        }
        if lower.contains("sound") || lower.contains("sfx") || lower.contains("music") {
            return Some("音效音乐".to_string());
        }
        if lower.contains("util") || lower.contains("helper") {
            return Some("通用工具".to_string());
        }
    } else {
        if lower.contains("roadmap") {
            return Some("项目路线图".to_string());
        }
        if lower.contains("design") && lower.ends_with(".md") {
            return Some("设计文档".to_string());
        }
        if lower.contains("brief") && lower.ends_with(".md") {
            return Some("项目简报".to_string());
        }
        if lower.contains("deploy") {
            return Some("部署文档".to_string());
        }
        if lower.contains("todo") || lower.contains("task") {
            return Some("任务清单".to_string());
        }
        if lower == "index.html" && (rel_lower.contains("/build/") || rel_lower.contains("/dist/")) {
            return Some("构建入口页".to_string());
        }
    }

    None
}

/// Locale-gated built-in dictionary lookup:
/// - Chinese locales (`zh*`): activates the built-in engineering Chinese alias dictionary.
/// - English & other locales: returns `None` so self-explanatory paths (`src`, `docs`, `tests`,
///   `README.md`) are never forcibly renamed; only explicit human/AI semantic aliases appear.
pub fn infer_builtin_alias_for_locale(
    name: &str,
    relative_path: &str,
    is_dir: bool,
    locale: Option<&str>,
) -> Option<String> {
    if is_chinese_locale(locale) {
        infer_chinese_alias(name, relative_path, is_dir)
    } else {
        None
    }
}

/// Resolve semantic display alias with explicit `locale` gating:
/// 1. Explicit human/AI alias in `custom_aliases` always wins regardless of locale.
/// 2. Built-in fallback dictionary activates only for Chinese locales (`zh*`).
pub fn resolve_display_alias_for_locale(
    custom_aliases: &HashMap<String, String>,
    relative_path: &str,
    name: &str,
    is_dir: bool,
    locale: Option<&str>,
) -> Option<String> {
    if let Some(a) = custom_aliases.get(relative_path) {
        if !a.trim().is_empty() {
            return Some(a.clone());
        }
    }
    infer_builtin_alias_for_locale(name, relative_path, is_dir, locale)
}

/// Legacy compatibility helper (defaults to Chinese dictionary for callers not yet passing locale).
pub fn resolve_display_alias(
    custom_aliases: &HashMap<String, String>,
    relative_path: &str,
    name: &str,
    is_dir: bool,
) -> Option<String> {
    resolve_display_alias_for_locale(custom_aliases, relative_path, name, is_dir, Some("zh-CN"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_gating_only_applies_builtin_dictionary_for_chinese_locales() {
        let mut custom = HashMap::new();
        custom.insert("src/engine.rs".to_string(), "Core State Engine".to_string());

        // Chinese locale uses built-in dictionary for standard paths + custom aliases
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "src", "src", true, Some("zh-CN")).as_deref(),
            Some("核心源码")
        );
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "src/engine.rs", "engine.rs", false, Some("zh-CN")).as_deref(),
            Some("Core State Engine")
        );

        // English locale keeps self-explanatory directories untouched while honoring custom aliases
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "src", "src", true, Some("en")),
            None
        );
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "README.md", "README.md", false, Some("en-US")),
            None
        );
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "src/engine.rs", "engine.rs", false, Some("en")).as_deref(),
            Some("Core State Engine")
        );
        // None defaults to English baseline (no forced Chinese rename)
        assert_eq!(
            resolve_display_alias_for_locale(&custom, "docs", "docs", true, None),
            None
        );
    }

    #[test]
    fn normalize_locale_tag_handles_variants() {
        assert_eq!(normalize_locale_tag(Some("zh_CN")).as_deref(), Some("zh-CN"));
        assert_eq!(normalize_locale_tag(Some("zh-SG")).as_deref(), Some("zh-CN"));
        assert_eq!(normalize_locale_tag(Some("zh_TW")).as_deref(), Some("zh-TW"));
        assert_eq!(normalize_locale_tag(Some("en-US")).as_deref(), Some("en"));
        assert_eq!(normalize_locale_tag(Some("ja_JP")).as_deref(), Some("ja-JP"));
        assert_eq!(normalize_locale_tag(Some("  ")).as_deref(), None);
        assert_eq!(normalize_locale_tag(Some("../evil")).as_deref(), None);
        assert_eq!(normalize_locale_tag(Some("en\nfoo")).as_deref(), None);
        assert_eq!(
            normalize_locale_tag(Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")).as_deref(),
            None
        );
    }
}
