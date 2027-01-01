//! Shared zero-dependency streaming byte micro-lexer for AmberVein.
//!
//! Serves four subsystems from a single source of truth:
//! 1. L1 symbol freshness (`symbol_exists_in_source`): strips comments, string literals,
//!    and Rust inline `#[cfg(test)]` blocks so deleted symbols left in comments/strings
//!    never pass as Fresh.
//! 2. L2 forbidden-pattern audit (`CompiledFileL2Matcher`): strips comments while keeping
//!    string literals intact (so `fetch('/api/` or `Command::new("git")` still match code).
//! 3. `guardrails_discover` & `PR-01` light import/symbol extraction: properly skips
//!    top-of-file `#[cfg(test)] mod tests;` declarations without truncating the rest of the file.
//! 4. `v1.1.5` `BACE-Lite` production-line sketching.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceLang {
    Rust,
    JsTs,
    Python,
    CLike,
}

/// Detect supported source language from a file path's extension.
/// Returns `None` for non-code/config/doc files (`.md`, `.toml`, `.json`, `.yaml`, etc.).
pub fn detect_source_lang(path: &str) -> Option<SourceLang> {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some(SourceLang::Rust),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(SourceLang::JsTs),
        "py" | "pyi" => Some(SourceLang::Python),
        "go" | "java" | "kt" | "kts" | "cs" | "swift" | "php" | "c" | "h" | "cpp" | "cc"
        | "cxx" | "hpp" => Some(SourceLang::CLike),
        _ => None,
    }
}

/// Deterministic test-file path classifier shared by L1/L2 audits and AI behavior mining.
pub fn is_test_file_path(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    let trimmed = norm.trim_start_matches("./").trim_start_matches('/');
    if trimmed.is_empty() {
        return false;
    }

    let mut segments = trimmed.split('/').peekable();
    let mut file_name = "";
    while let Some(seg) = segments.next() {
        if segments.peek().is_none() {
            file_name = seg;
        } else if seg == "tests" || seg == "__tests__" {
            return true;
        }
    }

    if file_name.is_empty() {
        return false;
    }
    if file_name == "tests.rs" || file_name == "test.rs" {
        return true;
    }
    if file_name.contains(".test.") || file_name.contains(".spec.") {
        return true;
    }
    if file_name.starts_with("test_") && (file_name.ends_with(".py") || file_name.ends_with(".rs"))
    {
        return true;
    }
    let stem = file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name);
    stem.ends_with("_test") || stem.ends_with("_tests")
}

/// Strip comments and string/char literals (preserving `\n` line boundaries).
/// When `skip_rust_cfg_test` is true on Rust sources, also blanks out `#[cfg(test)]` items
/// (`#[cfg(test)] mod tests;` stops at `;`, while `#[cfg(test)] mod tests { ... }` skips the
/// full balanced block).
pub fn strip_comments_and_strings(
    lang: SourceLang,
    src: &str,
    skip_rust_cfg_test: bool,
) -> String {
    lex_source(lang, src, true, skip_rust_cfg_test)
}

/// Strip comments (and optionally Rust `#[cfg(test)]` items) while keeping string literals intact.
/// Suitable for L2 forbidden-pattern scanning and import/symbol extraction.
pub fn strip_comments_only(lang: SourceLang, src: &str, skip_rust_cfg_test: bool) -> String {
    lex_source(lang, src, false, skip_rust_cfg_test)
}

/// Fast single-line comment stripper for L2 diff `+` line matching.
/// Preserves string literals so patterns like `fetch('/api/` or `Command::new("git")` still match.
pub fn strip_line_comments_for_l2(lang: SourceLang, line: &str) -> String {
    lex_source(lang, line, false, false)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn push_blank(out: &mut Vec<u8>, slice: &[u8]) {
    for &b in slice {
        out.push(if b == b'\n' { b'\n' } else { b' ' });
    }
}

fn emit_slice(out: &mut Vec<u8>, slice: &[u8], blank: bool) {
    if blank {
        push_blank(out, slice);
    } else {
        out.extend_from_slice(slice);
    }
}

/// Check whether `bytes[i..]` starts a Rust `#[cfg(test)]` attribute (allowing whitespace).
/// Returns the byte index immediately past the closing `]`.
fn match_rust_cfg_test_attr(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 2 > bytes.len() || bytes[i] != b'#' || bytes[i + 1] != b'[' {
        return None;
    }
    let mut p = i + 2;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if !bytes[p..].starts_with(b"cfg") {
        return None;
    }
    p += 3;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b'(' {
        return None;
    }
    p += 1;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if !bytes[p..].starts_with(b"test") {
        return None;
    }
    p += 4;
    // Reject `cfg(test_foo)` — must end at non-ident byte
    if p < bytes.len() && is_ident_byte(bytes[p]) {
        return None;
    }
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b')' {
        return None;
    }
    p += 1;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b']' {
        return None;
    }
    Some(p + 1)
}

/// Detect Rust raw string literal start (`r"..."`, `r#"..."#`, `br"..."`, `cr#"..."#`) at `i`.
/// Returns `(opening_quote_end_index, hash_count)`.
fn match_rust_raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    // Must not be part of a longer identifier (e.g. `var"..."` or `str`)
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let mut p = i;
    if bytes[p] == b'b' || bytes[p] == b'c' {
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b'r' {
        return None;
    }
    p += 1;
    let mut hashes = 0usize;
    while p < bytes.len() && bytes[p] == b'#' {
        hashes += 1;
        p += 1;
    }
    if p < bytes.len() && bytes[p] == b'"' {
        Some((p + 1, hashes))
    } else {
        None
    }
}

/// Scan a Rust char literal (`'a'`, `'\''`, `'\u{1234}'`, `b'x'`) without confusing lifetimes (`'a`).
/// Strictly O(1) using `src[p..].chars().next()` (never re-validates UTF-8 to EOF).
/// Returns the byte index immediately past the closing `'`.
fn match_rust_char_literal(src: &str, i: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut p = i;
    if bytes[p] == b'b' {
        if i > 0 && is_ident_byte(bytes[i - 1]) {
            return None;
        }
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b'\'' {
        return None;
    }
    p += 1;
    if p >= bytes.len() || bytes[p] == b'\n' || bytes[p] == b'\r' {
        return None;
    }
    if bytes[p] == b'\\' {
        // Escaped char literal: `\x7f`, `\u{...}`, `\'`, `\n`, etc.
        p += 2;
        let limit = (p + 12).min(bytes.len());
        while p < limit {
            if bytes[p] == b'\'' {
                return Some(p + 1);
            }
            if bytes[p] == b'\n' || bytes[p] == b'\r' {
                return None;
            }
            p += 1;
        }
        None
    } else {
        // Single UTF-8 scalar value followed immediately by `'` (strictly O(1))
        if !src.is_char_boundary(p) {
            return None;
        }
        let ch = src[p..].chars().next()?;
        let next = p + ch.len_utf8();
        if next < bytes.len() && bytes[next] == b'\'' {
            Some(next + 1)
        } else {
            None
        }
    }
}

/// Scan a JS/TS regex literal starting at `slash_pos` (`/`).
/// Handles `\` escapes and `[...]` character classes (where `/`, `'`, `"`, `` ` ``, `/*`
/// do not close or split the regex). Returns the byte index past any trailing flags,
/// or `None` if no closing `/` appears before newline/EOF.
fn scan_jsts_regex_literal(bytes: &[u8], slash_pos: usize) -> Option<usize> {
    if slash_pos + 1 >= bytes.len() {
        return None;
    }
    let next = bytes[slash_pos + 1];
    if next == b'/' || next == b'*' || next == b'\n' || next == b'\r' {
        return None;
    }
    let mut p = slash_pos + 1;
    let mut in_char_class = false;
    while p < bytes.len() {
        let b = bytes[p];
        if b == b'\n' || b == b'\r' {
            return None;
        }
        if b == b'\\' {
            if p + 1 >= bytes.len() || bytes[p + 1] == b'\n' || bytes[p + 1] == b'\r' {
                return None;
            }
            p += 2;
            continue;
        }
        if b == b'[' {
            in_char_class = true;
        } else if b == b']' && in_char_class {
            in_char_class = false;
        } else if b == b'/' && !in_char_class {
            p += 1;
            while p < bytes.len() && bytes[p].is_ascii_alphabetic() {
                p += 1;
            }
            return Some(p);
        }
        p += 1;
    }
    None
}

fn is_jsts_regex_preceding_keyword(word: &[u8]) -> bool {
    matches!(
        word,
        b"return"
            | b"case"
            | b"throw"
            | b"typeof"
            | b"void"
            | b"delete"
            | b"in"
            | b"instanceof"
            | b"new"
            | b"of"
            | b"await"
            | b"yield"
            | b"else"
            | b"do"
    )
}

/// Scan a triple-quoted Python string starting at `quote_start` (pointing to first of 3 quotes).
fn scan_python_triple_quote(bytes: &[u8], quote_start: usize, quote: u8) -> usize {
    let mut p = quote_start + 3;
    while p < bytes.len() {
        if bytes[p] == b'\\' {
            p = (p + 2).min(bytes.len());
            continue;
        }
        if p + 3 <= bytes.len()
            && bytes[p] == quote
            && bytes[p + 1] == quote
            && bytes[p + 2] == quote
        {
            return p + 3;
        }
        p += 1;
    }
    bytes.len()
}

/// Scan a regular single- or double-quoted string with `\` escapes starting at `quote_start`.
fn scan_escaped_string(bytes: &[u8], quote_start: usize, quote: u8, stop_at_newline: bool) -> usize {
    let mut p = quote_start + 1;
    while p < bytes.len() {
        let b = bytes[p];
        if b == b'\\' {
            p = (p + 2).min(bytes.len());
            continue;
        }
        if b == quote {
            return p + 1;
        }
        if stop_at_newline && b == b'\n' {
            return p;
        }
        p += 1;
    }
    bytes.len()
}

/// Core single-pass streaming lexer. Preserves UTF-8 and `\n` line boundaries identically.
fn lex_source(
    lang: SourceLang,
    src: &str,
    strip_strings: bool,
    skip_rust_cfg_test: bool,
) -> String {
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;

    // Rust `#[cfg(test)]` item-skipping state
    let mut skipping_cfg_test = false;
    let mut cfg_brace_depth = 0usize;
    let mut cfg_bracket_depth = 0usize;
    let mut cfg_paren_depth = 0usize;

    // JS/TS template literal nesting stack: each entry tracks `{ ... }` depth inside `${...}`
    let mut template_expr_depths: Vec<usize> = Vec::new();
    let mut in_template_text = false;
    // JS/TS regex literal disambiguation (`true` at expression start / after operator or keyword)
    let mut jsts_regex_allowed = true;

    while i < bytes.len() {
        // Handle JS/TS template literal text mode
        if in_template_text {
            let b = bytes[i];
            if b == b'\\' && i + 1 < bytes.len() {
                emit_slice(&mut out, &bytes[i..i + 2], strip_strings || skipping_cfg_test);
                i += 2;
                continue;
            }
            if b == b'`' {
                emit_slice(&mut out, &bytes[i..i + 1], strip_strings || skipping_cfg_test);
                in_template_text = false;
                jsts_regex_allowed = false;
                i += 1;
                continue;
            }
            if b == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                // Enter `${ ... }` expression — keep code inside intact unless skipping
                emit_slice(&mut out, &bytes[i..i + 2], skipping_cfg_test);
                template_expr_depths.push(0);
                in_template_text = false;
                jsts_regex_allowed = true;
                i += 2;
                continue;
            }
            emit_slice(&mut out, &bytes[i..i + 1], strip_strings || skipping_cfg_test);
            i += 1;
            continue;
        }

        let b = bytes[i];

        // 1. Line comments
        if lang == SourceLang::Python && b == b'#' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            push_blank(&mut out, &bytes[start..i]);
            continue;
        }
        if lang != SourceLang::Python && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            push_blank(&mut out, &bytes[start..i]);
            continue;
        }

        // 2. Block comments (nested for Rust, non-nested for JsTs / CLike)
        if lang != SourceLang::Python && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if lang == SourceLang::Rust
                    && i + 1 < bytes.len()
                    && bytes[i] == b'/'
                    && bytes[i + 1] == b'*'
                {
                    depth += 1;
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            push_blank(&mut out, &bytes[start..i]);
            continue;
        }

        // 3. Rust `#[cfg(test)]` detection (only when not already inside a skipped test item)
        if lang == SourceLang::Rust && skip_rust_cfg_test && !skipping_cfg_test && b == b'#' {
            if let Some(end) = match_rust_cfg_test_attr(bytes, i) {
                push_blank(&mut out, &bytes[i..end]);
                skipping_cfg_test = true;
                cfg_brace_depth = 0;
                cfg_bracket_depth = 0;
                cfg_paren_depth = 0;
                i = end;
                continue;
            }
        }

        // 4. String & character literals
        match lang {
            SourceLang::Rust => {
                if let Some((content_start, hashes)) = match_rust_raw_string_start(bytes, i) {
                    let start = i;
                    let mut p = content_start;
                    let mut end = bytes.len();
                    while p < bytes.len() {
                        if bytes[p] == b'"' {
                            let mut h = 0usize;
                            while h < hashes && p + 1 + h < bytes.len() && bytes[p + 1 + h] == b'#'
                            {
                                h += 1;
                            }
                            if h == hashes {
                                end = p + 1 + hashes;
                                break;
                            }
                        }
                        p += 1;
                    }
                    emit_slice(&mut out, &bytes[start..end], strip_strings || skipping_cfg_test);
                    i = end;
                    continue;
                }
                if (b == b'b' || b == b'c')
                    && i + 1 < bytes.len()
                    && bytes[i + 1] == b'"'
                    && (i == 0 || !is_ident_byte(bytes[i - 1]))
                {
                    let end = scan_escaped_string(bytes, i + 1, b'"', false);
                    emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                    i = end;
                    continue;
                }
                if b == b'"' {
                    let end = scan_escaped_string(bytes, i, b'"', false);
                    emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                    i = end;
                    continue;
                }
                if b == b'\'' || (b == b'b' && i + 1 < bytes.len() && bytes[i + 1] == b'\'') {
                    if let Some(end) = match_rust_char_literal(src, i) {
                        emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                        i = end;
                        continue;
                    }
                }
            }
            SourceLang::JsTs => {
                if b == b'/' && jsts_regex_allowed && !(i > 0 && bytes[i - 1] == b'<') {
                    if let Some(end) = scan_jsts_regex_literal(bytes, i) {
                        emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                        jsts_regex_allowed = false;
                        i = end;
                        continue;
                    }
                }
                if b == b'"' || b == b'\'' {
                    let end = scan_escaped_string(bytes, i, b, true);
                    emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                    jsts_regex_allowed = false;
                    i = end;
                    continue;
                }
                if b == b'`' {
                    emit_slice(&mut out, &bytes[i..i + 1], strip_strings || skipping_cfg_test);
                    in_template_text = true;
                    jsts_regex_allowed = false;
                    i += 1;
                    continue;
                }
                if !template_expr_depths.is_empty() {
                    if b == b'{' {
                        if let Some(top) = template_expr_depths.last_mut() {
                            *top += 1;
                        }
                    } else if b == b'}' {
                        let depth = *template_expr_depths.last().unwrap_or(&0);
                        if depth == 0 {
                            template_expr_depths.pop();
                            emit_slice(&mut out, &bytes[i..i + 1], skipping_cfg_test);
                            in_template_text = true;
                            i += 1;
                            continue;
                        } else if let Some(top) = template_expr_depths.last_mut() {
                            *top -= 1;
                        }
                    }
                }
                // Consume full JS/TS identifier in one step to keep `jsts_regex_allowed` accurate
                if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && is_ident_byte(bytes[i]) {
                        i += 1;
                    }
                    let word = &bytes[start..i];
                    out.extend_from_slice(word);
                    jsts_regex_allowed = is_jsts_regex_preceding_keyword(word);
                    continue;
                }
            }
            SourceLang::Python => {
                if b == b'"' || b == b'\'' {
                    let end = if i + 3 <= bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                        scan_python_triple_quote(bytes, i, b)
                    } else {
                        scan_escaped_string(bytes, i, b, true)
                    };
                    emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                    i = end;
                    continue;
                }
            }
            SourceLang::CLike => {
                if b == b'"' || b == b'\'' {
                    let end = scan_escaped_string(bytes, i, b, true);
                    emit_slice(&mut out, &bytes[i..end], strip_strings || skipping_cfg_test);
                    i = end;
                    continue;
                }
                if b == b'`' {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'`' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    emit_slice(&mut out, &bytes[start..i], strip_strings || skipping_cfg_test);
                    continue;
                }
            }
        }

        // 5. Advance Rust `#[cfg(test)]` item skipping boundaries
        if skipping_cfg_test {
            push_blank(&mut out, &bytes[i..i + 1]);
            match b {
                b'{' => cfg_brace_depth += 1,
                b'}' => {
                    if cfg_brace_depth > 0 {
                        cfg_brace_depth -= 1;
                        if cfg_brace_depth == 0
                            && cfg_bracket_depth == 0
                            && cfg_paren_depth == 0
                        {
                            skipping_cfg_test = false;
                        }
                    }
                }
                b'[' if cfg_brace_depth == 0 => cfg_bracket_depth += 1,
                b']' if cfg_brace_depth == 0 => {
                    cfg_bracket_depth = cfg_bracket_depth.saturating_sub(1);
                }
                b'(' if cfg_brace_depth == 0 => cfg_paren_depth += 1,
                b')' if cfg_brace_depth == 0 => {
                    cfg_paren_depth = cfg_paren_depth.saturating_sub(1);
                }
                b';' if cfg_brace_depth == 0
                    && cfg_bracket_depth == 0
                    && cfg_paren_depth == 0 =>
                {
                    skipping_cfg_test = false;
                }
                _ => {}
            }
            i += 1;
            continue;
        }

        // Regular code byte
        if lang == SourceLang::JsTs && !b.is_ascii_whitespace() {
            jsts_regex_allowed = matches!(
                b,
                b'(' | b'['
                    | b'{'
                    | b','
                    | b';'
                    | b':'
                    | b'='
                    | b'!'
                    | b'&'
                    | b'|'
                    | b'?'
                    | b'+'
                    | b'-'
                    | b'*'
                    | b'%'
                    | b'^'
                    | b'~'
                    | b'<'
                    | b'>'
            );
        }
        out.push(b);
        i += 1;
    }

    // Safety: we only replace ASCII comment/string bytes with ASCII spaces/newlines,
    // preserving all non-ASCII UTF-8 multi-byte sequences intact.
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_top_of_file_cfg_test_mod_declaration_does_not_swallow_prod_code() {
        // Mirrors `crates/ambervein-core/src/store.rs:L9` and `git_ops.rs:L7`
        let src = r#"
mod canvas;
#[cfg(test)]
mod tests;

pub struct ProjectStore {
    pub path: String,
}

#[cfg(test)]
mod inline_tests {
    fn dead_test_only_symbol() {
        let _ = "brace } inside string";
    }
}

pub fn live_after_inline_tests() {}
"#;
        let stripped = strip_comments_and_strings(SourceLang::Rust, src, true);
        assert!(stripped.contains("ProjectStore"));
        assert!(stripped.contains("live_after_inline_tests"));
        assert!(!stripped.contains("dead_test_only_symbol"));
        // Line count preserved 1:1
        assert_eq!(stripped.lines().count(), src.lines().count());
    }

    #[test]
    fn rust_zero_hash_raw_string_and_lifetimes_handled_cleanly() {
        // Mirrors `crates/ambervein-core/src/scanner.rs:L941-L943`
        let src = r#"
pub fn strip_windows_verbatim_prefix<'a>(raw: &'a str) -> &'a str {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return rest;
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return rest;
    }
    // old_removed_sym in comment
    /* nested /* old_nested_sym */ comment */
    let _msg = "old_string_sym";
    raw
}
"#;
        let stripped = strip_comments_and_strings(SourceLang::Rust, src, true);
        assert!(stripped.contains("strip_windows_verbatim_prefix"));
        assert!(stripped.contains("&'a str"));
        assert!(!stripped.contains("old_removed_sym"));
        assert!(!stripped.contains("old_nested_sym"));
        assert!(!stripped.contains("old_string_sym"));
    }

    #[test]
    fn jsts_template_strings_keep_interpolations_and_strip_comments() {
        let src = r#"
// old_comment_fn
/* block old_block_fn */
const placeholder = "fetch('/api/projects')";
const url = `prefix old_template_text ${liveHelper(id)} suffix`;
export function realApi() { return url; }
"#;
        let no_strings = strip_comments_and_strings(SourceLang::JsTs, src, false);
        assert!(no_strings.contains("liveHelper"));
        assert!(no_strings.contains("realApi"));
        assert!(!no_strings.contains("old_comment_fn"));
        assert!(!no_strings.contains("old_block_fn"));
        assert!(!no_strings.contains("old_template_text"));
        assert!(!no_strings.contains("fetch('/api/projects')"));

        // L2 mode keeps string literals but strips comments
        let l2_line = strip_line_comments_for_l2(
            SourceLang::JsTs,
            "const x = fetch('/api/foo'); // window.confirm('ok')",
        );
        assert!(l2_line.contains("fetch('/api/foo')"));
        assert!(!l2_line.contains("window.confirm"));

        // Adversarial JS/TS regex literals (real patterns from AmberVein web/src)
        let regex_l2 = strip_line_comments_for_l2(
            SourceLang::JsTs,
            r#"const ok = /web\//.test(a) && fetch('/api/secret'); // trailing"#,
        );
        assert!(regex_l2.contains("fetch('/api/secret')"));
        assert!(!regex_l2.contains("trailing"));

        let regex_quote_and_backtick = r#"
const a = reviewId.replace(/"/g, '\\"');
const b = /`/;
const c = /[/*]/;
export function stillAliveAfterRegex() { return a + b.source + c.source; }
"#;
        let cleaned_re = strip_comments_and_strings(SourceLang::JsTs, regex_quote_and_backtick, false);
        assert!(cleaned_re.contains("stillAliveAfterRegex"));

        // Division operator `/` after identifier still allows trailing `//` comment stripping
        let div_line = strip_line_comments_for_l2(
            SourceLang::JsTs,
            "const half = total / 2; // window.confirm('nope')",
        );
        assert!(div_line.contains("total / 2"));
        assert!(!div_line.contains("window.confirm"));

        // TSX single-line closing tags `</a>...</b>` must NOT be mistaken for a regex literal
        let tsx_closing = r#"
export const A = () => <a>x</a>; export const B = () => <b>y</b>;
export const Row = () => <span>{firstFn()}</span><span>{secondFn()}</span>;
"#;
        let cleaned_tsx = strip_comments_and_strings(SourceLang::JsTs, tsx_closing, false);
        assert!(cleaned_tsx.contains("const A"));
        assert!(cleaned_tsx.contains("const B"));
        assert!(cleaned_tsx.contains("firstFn"));
        assert!(cleaned_tsx.contains("secondFn"));
    }

    #[test]
    fn rust_cfg_test_nested_braces_inside_brackets_do_not_end_skip_early() {
        let src = r#"
#[cfg(test)]
const ITEMS: &[Item] = &[Item { a: 1 }, Item { a: 2, f: dead_nested_sym }];

#[cfg(test)]
fn helper() -> [u8; { 1 + 1 }] {
    dead_in_const_generic_fn();
}

pub fn live_prod_fn() {}
"#;
        let stripped = strip_comments_and_strings(SourceLang::Rust, src, true);
        assert!(stripped.contains("live_prod_fn"));
        assert!(!stripped.contains("dead_nested_sym"));
        assert!(!stripped.contains("dead_in_const_generic_fn"));
    }

    #[test]
    fn python_triple_quotes_and_hash_comments_stripped() {
        let src = r#"
# legacy_symbol in comment
DOC = """
legacy_docstring_sym
"""
def active_handler():
    return "legacy_str_sym"
"#;
        let stripped = strip_comments_and_strings(SourceLang::Python, src, false);
        assert!(stripped.contains("active_handler"));
        assert!(!stripped.contains("legacy_symbol"));
        assert!(!stripped.contains("legacy_docstring_sym"));
        assert!(!stripped.contains("legacy_str_sym"));
    }

    #[test]
    fn test_file_path_classifier_covers_rust_ts_go_python() {
        assert!(is_test_file_path("crates/ambervein-core/src/store/tests.rs"));
        assert!(is_test_file_path("web/src/utils/linkRouting.test.ts"));
        assert!(is_test_file_path("web/src/__tests__/App.spec.tsx"));
        assert!(is_test_file_path("pkg/service_test.go"));
        assert!(is_test_file_path("tests/test_engine.py"));
        assert!(!is_test_file_path("crates/ambervein-core/src/mcp_runtime.rs"));
        assert!(!is_test_file_path("web/src/api.ts"));
    }
}
