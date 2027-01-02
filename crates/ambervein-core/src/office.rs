use crate::models::{SheetPreview, SlidePreview};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

/// Guard against ZIP bomb / oversized Office XML payloads (16 MB uncompressed XML cap per entry).
const MAX_OFFICE_XML_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum raw Office file size (`.docx`/`.xlsx`/`.pptx`) accepted for in-app preview (50 MiB).
pub(crate) const MAX_OFFICE_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum number of entries allowed in an Office ZIP central directory.
const MAX_ZIP_ENTRIES: usize = 4_096;
/// Maximum characters retained per spreadsheet cell.
const MAX_XLSX_CELL_CHARS: usize = 2_048;
/// Maximum columns retained per spreadsheet row.
const MAX_XLSX_COLS: usize = 256;
/// Maximum rows retained per worksheet.
const MAX_XLSX_ROWS: usize = 120;
/// Maximum text bytes retained per worksheet (2 MiB).
const MAX_XLSX_SHEET_BYTES: usize = 2 * 1024 * 1024;
/// Maximum combined preview text bytes across an entire Office document (4 MiB).
const MAX_OFFICE_TOTAL_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum total bytes buffered in the XLSX shared-string table (8 MiB).
const MAX_XLSX_SHARED_STRINGS_BYTES: usize = 8 * 1024 * 1024;

fn open_office_zip_checked(path: &Path) -> Result<ZipArchive<File>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len > MAX_OFFICE_FILE_BYTES {
        return Err("Office 文档体积超过 50MB 预览安全上限，请使用系统程序打开".to_string());
    }
    let archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "Office 压缩包条目数（{}）超过 {} 安全上限，已中止解析",
            archive.len(),
            MAX_ZIP_ENTRIES
        ));
    }
    Ok(archive)
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        raw.to_string()
    } else {
        let mut s: String = raw.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn read_zip_xml_bounded<R: Read>(entry: R) -> Result<String, String> {
    let mut bytes = Vec::new();
    entry
        .take(MAX_OFFICE_XML_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_OFFICE_XML_BYTES {
        return Err("Office 文档内部 XML 体积超过 16MB 安全上限，已中止解析".to_string());
    }
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn local_xml_name(raw: &str) -> &str {
    match raw.rfind(':') {
        Some(idx) => &raw[idx + 1..],
        None => raw,
    }
}

fn resolve_xml_general_ref(r: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        return Some(ch.to_string());
    }
    match r.as_ref() {
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "amp" => Some("&".to_string()),
        "apos" => Some("'".to_string()),
        "quot" => Some("\"".to_string()),
        _ => None,
    }
}

/// Convert an Excel cell coordinate like `"C12"` or `"AA5"` into a 0-based column index (`"A" -> 0`, `"C" -> 2`, `"AA" -> 26`).
fn parse_xlsx_col_index(cell_ref: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut found = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            found = true;
            let digit = (b.to_ascii_uppercase() - b'A') as usize + 1;
            col = col.checked_mul(26)?.checked_add(digit)?;
        } else {
            break;
        }
    }
    if found && col > 0 {
        Some(col - 1)
    } else {
        None
    }
}

/// Extract plain paragraphs from a `.docx` file (`word/document.xml`).
pub fn extract_docx_text(path: &Path) -> Result<String, String> {
    let mut archive = open_office_zip_checked(path)?;
    let doc = archive
        .by_name("word/document.xml")
        .map_err(|e| format!("无法读取 DOCX 正文: {}", e))?;
    let xml = read_zip_xml_bounded(doc)?;

    let mut reader = Reader::from_str(&xml);
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current_para = String::new();
    let mut total_bytes = 0usize;
    let mut in_text = false;

    loop {
        if total_bytes >= MAX_OFFICE_TOTAL_OUTPUT_BYTES {
            break;
        }
        match reader.read_event() {
            Ok(Event::Start(e)) => match local_xml_name(e.name().as_ref()) {
                "t" => in_text = true,
                "tab" => current_para.push('\t'),
                "br" => current_para.push('\n'),
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_xml_name(e.name().as_ref()) {
                "tab" => current_para.push('\t'),
                "br" | "cr" => current_para.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text => {
                let t = e.xml10_content();
                if current_para.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes) {
                    current_para.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(e)) if in_text => {
                if let Some(t) = resolve_xml_general_ref(&e) {
                    if current_para.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes)
                    {
                        current_para.push_str(&t);
                    }
                }
            }
            Ok(Event::CData(e)) if in_text => {
                if current_para.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes) {
                    current_para.push_str(e.as_ref());
                }
            }
            Ok(Event::End(e)) => match local_xml_name(e.name().as_ref()) {
                "t" => in_text = false,
                "p" => {
                    let trimmed = current_para.trim().to_string();
                    if !trimmed.is_empty() {
                        total_bytes = total_bytes.saturating_add(trimmed.len() + 2);
                        paragraphs.push(trimmed);
                    }
                    current_para.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(e.to_string()),
            _ => {}
        }
    }

    Ok(paragraphs.join("\n\n"))
}

/// Extract slide text cards from a `.pptx` file (`ppt/slides/slide*.xml`).
pub fn extract_pptx_slides(path: &Path) -> Result<Vec<SlidePreview>, String> {
    let mut archive = open_office_zip_checked(path)?;

    let mut slide_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else {
                continue;
            };
            let name = name.into_owned();
            if name.starts_with("ppt/slides/slide") && name.ends_with(".xml") {
                let num_str = name
                    .trim_start_matches("ppt/slides/slide")
                    .trim_end_matches(".xml");
                if let Ok(idx) = num_str.parse::<usize>() {
                    slide_entries.push((idx, name));
                }
            }
        }
    }
    slide_entries.sort_by_key(|(idx, _)| *idx);

    let mut slides = Vec::new();
    let mut total_bytes = 0usize;
    for (idx, entry_name) in slide_entries.into_iter().take(40) {
        if total_bytes >= MAX_OFFICE_TOTAL_OUTPUT_BYTES {
            break;
        }
        let entry = archive.by_name(&entry_name).map_err(|e| e.to_string())?;
        let xml = read_zip_xml_bounded(entry)?;

        let mut reader = Reader::from_str(&xml);
        let mut lines = Vec::new();
        let mut cur = String::new();
        let mut in_t = false;

        loop {
            if total_bytes >= MAX_OFFICE_TOTAL_OUTPUT_BYTES {
                break;
            }
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    if local_xml_name(e.name().as_ref()) == "t" {
                        in_t = true;
                    }
                }
                Ok(Event::Text(e)) if in_t => {
                    let t = e.xml10_content();
                    if cur.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes) {
                        cur.push_str(&t);
                    }
                }
                Ok(Event::GeneralRef(e)) if in_t => {
                    if let Some(t) = resolve_xml_general_ref(&e) {
                        if cur.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes) {
                            cur.push_str(&t);
                        }
                    }
                }
                Ok(Event::CData(e)) if in_t => {
                    if cur.len() < MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_bytes) {
                        cur.push_str(e.as_ref());
                    }
                }
                Ok(Event::End(e)) => match local_xml_name(e.name().as_ref()) {
                    "t" => in_t = false,
                    "p" => {
                        let s = cur.trim().to_string();
                        if !s.is_empty() {
                            total_bytes = total_bytes.saturating_add(s.len());
                            lines.push(s);
                        }
                        cur.clear();
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
        }
        slides.push(SlidePreview { index: idx, lines });
    }
    Ok(slides)
}

fn read_xlsx_sheet_names(archive: &mut ZipArchive<File>) -> Vec<String> {
    let Ok(wb) = archive.by_name("xl/workbook.xml") else {
        return Vec::new();
    };
    let Ok(xml) = read_zip_xml_bounded(wb) else {
        return Vec::new();
    };
    let mut reader = Reader::from_str(&xml);
    let mut names = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Empty(e)) | Ok(Event::Start(e))
                if local_xml_name(e.name().as_ref()) == "sheet" =>
            {
                for attr in e.attributes().flatten() {
                    if local_xml_name(attr.key.as_ref()) == "name" {
                        if let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) {
                            names.push(val.to_string());
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    names
}

/// Extract worksheet tables from an `.xlsx` file with proper column coordinate alignment and real sheet names.
pub fn extract_xlsx_sheets(path: &Path) -> Result<Vec<SheetPreview>, String> {
    let mut archive = open_office_zip_checked(path)?;

    let workbook_names = read_xlsx_sheet_names(&mut archive);

    // 1. Parse shared strings if present (bounded per-entry and total table budget)
    let mut shared_strings: Vec<String> = Vec::new();
    let mut shared_strings_bytes = 0usize;
    if let Ok(ss) = archive.by_name("xl/sharedStrings.xml") {
        if let Ok(xml) = read_zip_xml_bounded(ss) {
            let mut reader = Reader::from_str(&xml);
            let mut in_t = false;
            let mut cur = String::new();
            loop {
                if shared_strings_bytes >= MAX_XLSX_SHARED_STRINGS_BYTES {
                    break;
                }
                match reader.read_event() {
                    Ok(Event::Start(e)) if local_xml_name(e.name().as_ref()) == "t" => {
                        in_t = true;
                    }
                    Ok(Event::Text(e)) if in_t => {
                        let t = e.xml10_content();
                        if cur.chars().count() <= MAX_XLSX_CELL_CHARS {
                            cur.push_str(&t);
                        }
                    }
                    Ok(Event::GeneralRef(e)) if in_t => {
                        if let Some(t) = resolve_xml_general_ref(&e) {
                            if cur.chars().count() <= MAX_XLSX_CELL_CHARS {
                                cur.push_str(&t);
                            }
                        }
                    }
                    Ok(Event::CData(e)) if in_t => {
                        if cur.chars().count() <= MAX_XLSX_CELL_CHARS {
                            cur.push_str(e.as_ref());
                        }
                    }
                    Ok(Event::End(e)) if local_xml_name(e.name().as_ref()) == "t" => {
                        in_t = false;
                    }
                    Ok(Event::End(e)) if local_xml_name(e.name().as_ref()) == "si" => {
                        let bounded = truncate_chars(&cur, MAX_XLSX_CELL_CHARS);
                        shared_strings_bytes = shared_strings_bytes.saturating_add(bounded.len());
                        shared_strings.push(bounded);
                        cur.clear();
                    }
                    Ok(Event::Eof) => break,
                    Err(_) => break,
                    _ => {}
                }
            }
        }
    }

    // 2. Collect worksheet XML files
    let mut sheet_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else {
                continue;
            };
            let name = name.into_owned();
            if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
                let num_str = name
                    .trim_start_matches("xl/worksheets/sheet")
                    .trim_end_matches(".xml");
                if let Ok(idx) = num_str.parse::<usize>() {
                    sheet_entries.push((idx, name));
                }
            }
        }
    }
    sheet_entries.sort_by_key(|(idx, _)| *idx);

    let mut sheets = Vec::new();
    let mut total_output_bytes = 0usize;
    for (sheet_pos, (idx, entry_name)) in sheet_entries.into_iter().take(6).enumerate() {
        if total_output_bytes >= MAX_OFFICE_TOTAL_OUTPUT_BYTES {
            break;
        }
        let entry = archive.by_name(&entry_name).map_err(|e| e.to_string())?;
        let xml = read_zip_xml_bounded(entry)?;

        let mut reader = Reader::from_str(&xml);
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut current_row: Vec<String> = Vec::new();
        let mut cell_type = String::new();
        let mut cell_col: Option<usize> = None;
        let mut in_v = false;
        let mut in_t = false;
        let mut val_buf = String::new();
        let mut sheet_bytes = 0usize;

        loop {
            if rows.len() >= MAX_XLSX_ROWS
                || sheet_bytes >= MAX_XLSX_SHEET_BYTES
                || total_output_bytes >= MAX_OFFICE_TOTAL_OUTPUT_BYTES
            {
                break;
            }
            match reader.read_event() {
                Ok(Event::Start(e)) => match local_xml_name(e.name().as_ref()) {
                    "row" => current_row.clear(),
                    "c" => {
                        cell_type.clear();
                        cell_col = None;
                        val_buf.clear();
                        for attr in e.attributes().flatten() {
                            match local_xml_name(attr.key.as_ref()) {
                                "t" => {
                                    cell_type = attr.value.into_owned();
                                }
                                "r" => {
                                    cell_col = parse_xlsx_col_index(attr.value.as_ref());
                                }
                                _ => {}
                            }
                        }
                    }
                    "v" => in_v = true,
                    "t" => in_t = true,
                    _ => {}
                },
                Ok(Event::Text(e)) if in_v || in_t => {
                    let t = e.xml10_content();
                    if val_buf.chars().count() <= MAX_XLSX_CELL_CHARS {
                        val_buf.push_str(&t);
                    }
                }
                Ok(Event::GeneralRef(e)) if in_v || in_t => {
                    if let Some(t) = resolve_xml_general_ref(&e) {
                        if val_buf.chars().count() <= MAX_XLSX_CELL_CHARS {
                            val_buf.push_str(&t);
                        }
                    }
                }
                Ok(Event::CData(e)) if in_v || in_t => {
                    if val_buf.chars().count() <= MAX_XLSX_CELL_CHARS {
                        val_buf.push_str(e.as_ref());
                    }
                }
                Ok(Event::End(e)) => match local_xml_name(e.name().as_ref()) {
                    "v" => in_v = false,
                    "t" => in_t = false,
                    "c" => {
                        let resolved_raw = if cell_type == "s" {
                            val_buf
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared_strings.get(i).cloned())
                                .unwrap_or_else(|| val_buf.clone())
                        } else {
                            val_buf.clone()
                        };
                        let resolved = truncate_chars(&resolved_raw, MAX_XLSX_CELL_CHARS);
                        let remaining_sheet = MAX_XLSX_SHEET_BYTES.saturating_sub(sheet_bytes);
                        let remaining_total =
                            MAX_OFFICE_TOTAL_OUTPUT_BYTES.saturating_sub(total_output_bytes);
                        let remaining_budget = remaining_sheet.min(remaining_total);

                        if resolved.len() <= remaining_budget {
                            if let Some(col_idx) = cell_col {
                                // Cap runaway sparse column references at MAX_XLSX_COLS for preview safety
                                let capped = col_idx.min(MAX_XLSX_COLS - 1);
                                if current_row.len() <= capped {
                                    current_row.resize(capped + 1, String::new());
                                }
                                let old_len = current_row[capped].len();
                                let new_len = resolved.len();
                                current_row[capped] = resolved;
                                sheet_bytes = sheet_bytes.saturating_sub(old_len).saturating_add(new_len);
                                total_output_bytes = total_output_bytes
                                    .saturating_sub(old_len)
                                    .saturating_add(new_len);
                            } else if current_row.len() < MAX_XLSX_COLS {
                                sheet_bytes = sheet_bytes.saturating_add(resolved.len());
                                total_output_bytes = total_output_bytes.saturating_add(resolved.len());
                                current_row.push(resolved);
                            }
                        } else {
                            // Hit memory budget: flush current partial row and stop parsing this sheet
                            if !current_row.is_empty() && rows.len() < MAX_XLSX_ROWS {
                                rows.push(std::mem::take(&mut current_row));
                            }
                            sheet_bytes = MAX_XLSX_SHEET_BYTES;
                        }
                        val_buf.clear();
                    }
                    "row" => {
                        if !current_row.is_empty() && rows.len() < MAX_XLSX_ROWS {
                            rows.push(std::mem::take(&mut current_row));
                        } else {
                            current_row.clear();
                        }
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
        }

        // Normalize rectangular width across rows for clean table rendering
        let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_XLSX_COLS);
        for row in &mut rows {
            if row.len() < max_cols {
                row.resize(max_cols, String::new());
            } else if row.len() > max_cols {
                row.truncate(max_cols);
            }
        }

        let sheet_name = workbook_names
            .get(sheet_pos)
            .cloned()
            .unwrap_or_else(|| format!("Sheet{}", idx));
        sheets.push(SheetPreview {
            name: sheet_name,
            rows,
        });
    }

    Ok(sheets)
}

/// RFC-4180 aware CSV/TSV parser into a SheetPreview table (handles quoted commas, escaped `""`, and multiline cells; up to 150 rows).
pub fn parse_csv_preview(text: &str, delimiter: char, name: &str) -> SheetPreview {
    let cleaned = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = cleaned.chars().peekable();

    while let Some(ch) = chars.next() {
        if rows.len() >= 150 {
            break;
        }
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            current_row.push(field.trim().to_string());
            field.clear();
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            current_row.push(field.trim().to_string());
            field.clear();
            if current_row.iter().any(|c| !c.is_empty()) {
                rows.push(std::mem::take(&mut current_row));
            } else {
                current_row.clear();
            }
        } else {
            field.push(ch);
        }
    }

    if rows.len() < 150 && (!field.is_empty() || !current_row.is_empty()) {
        current_row.push(field.trim().to_string());
        if current_row.iter().any(|c| !c.is_empty()) {
            rows.push(current_row);
        }
    }

    SheetPreview {
        name: name.to_string(),
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_preview_handles_quoted_commas_escaped_quotes_and_multiline() {
        let csv = "\u{FEFF}类型,标题,备注\n待办,\"修复 A, B 冲突\",\"包含 \"\"引号\"\" 与\n换行\"\n";
        let sheet = parse_csv_preview(csv, ',', "ledger.csv");
        assert_eq!(sheet.rows.len(), 2);
        assert_eq!(sheet.rows[0], vec!["类型", "标题", "备注"]);
        assert_eq!(sheet.rows[1][0], "待办");
        assert_eq!(sheet.rows[1][1], "修复 A, B 冲突");
        assert_eq!(sheet.rows[1][2], "包含 \"引号\" 与\n换行");
    }

    #[test]
    fn xlsx_col_index_parses_letters() {
        assert_eq!(parse_xlsx_col_index("A1"), Some(0));
        assert_eq!(parse_xlsx_col_index("C12"), Some(2));
        assert_eq!(parse_xlsx_col_index("Z5"), Some(25));
        assert_eq!(parse_xlsx_col_index("AA1"), Some(26));
    }

    #[test]
    fn extract_xlsx_sheets_caps_shared_string_amplification_and_omitted_r_columns() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = std::env::temp_dir().join(format!(
            "ambervein_xlsx_bomb_{}.xlsx",
            uuid::Uuid::new_v4()
        ));
        {
            let f = File::create(&tmp).unwrap();
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();

            zw.start_file("xl/workbook.xml", opts).unwrap();
            zw.write_all(br#"<workbook><sheets><sheet name="Bomb"/></sheets></workbook>"#)
                .unwrap();

            // 4,096-char shared string referenced 280 times per row x 130 rows without `r` attribute
            let huge_str = "A".repeat(4_096);
            zw.start_file("xl/sharedStrings.xml", opts).unwrap();
            zw.write_all(format!("<sst><si><t>{}</t></si></sst>", huge_str).as_bytes())
                .unwrap();

            zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            let row_xml = format!(
                "<row>{}</row>",
                "<c t=\"s\"><v>0</v></c>".repeat(280)
            );
            let sheet_xml = format!(
                "<worksheet><sheetData>{}</sheetData></worksheet>",
                row_xml.repeat(130)
            );
            zw.write_all(sheet_xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }

        let sheets = extract_xlsx_sheets(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(sheets.len(), 1);
        let sheet = &sheets[0];
        assert!(sheet.rows.len() <= 120, "row count exceeded 120");
        let max_cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
        assert!(
            max_cols <= 256,
            "omitted `r` attribute bypassed 256-col cap: got {}",
            max_cols
        );
        let mut total_bytes = 0usize;
        for row in &sheet.rows {
            for cell in row {
                assert!(
                    cell.chars().count() <= 2_050,
                    "cell length must be bounded (got {} chars)",
                    cell.chars().count()
                );
                total_bytes += cell.len();
            }
        }
        assert!(
            total_bytes <= 2 * 1024 * 1024 + 4096,
            "worksheet total bytes must stay within 2 MiB budget, got {}",
            total_bytes
        );
    }

    #[test]
    fn extract_docx_text_decodes_xml_entities_and_char_refs() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = std::env::temp_dir().join(format!(
            "ambervein_docx_entities_{}.docx",
            uuid::Uuid::new_v4()
        ));
        {
            let f = File::create(&tmp).unwrap();
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();

            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>A &amp; B &lt;C&gt; &quot;&#x4E2D;&#25991;&quot;</w:t></w:r></w:p>
  </w:body>
</w:document>"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }

        let text = extract_docx_text(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(text, "A & B <C> \"中文\"");
    }
}
