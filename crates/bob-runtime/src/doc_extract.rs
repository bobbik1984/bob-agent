//! Pure-Rust document content extractor for PDF, Word (.docx), Excel (.xlsx/.xls/.ods),
//! PowerPoint (.pptx), and plain text files.
//!
//! Zero external native DLLs/binaries required — runs identically on Linux VPS (`bob-online`),
//! Windows Desktop, and Android ARM64, and works from either file paths or base64 uploads.

use base64::Engine;
use calamine::{open_workbook_auto_from_rs, Data, Reader};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::Path;

pub const DEFAULT_MAX_EXTRACT_CHARS: usize = 24_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedDocument {
    pub format: String,
    pub filename: String,
    pub char_count: usize,
    pub truncated: bool,
    pub content: String,
}

fn extension_lower(filename: &str) -> String {
    Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn detect_document_format(filename: &str, mime_type: &str) -> Option<&'static str> {
    let ext = extension_lower(filename);
    let mime = mime_type.trim().to_ascii_lowercase();
    if ext == "pdf" || mime == "application/pdf" {
        return Some("pdf");
    }
    if ext == "docx"
        || mime == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    {
        return Some("docx");
    }
    if ext == "pptx"
        || mime == "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    {
        return Some("pptx");
    }
    if matches!(ext.as_str(), "xlsx" | "xls" | "xlsb" | "ods")
        || mime == "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        || mime == "application/vnd.ms-excel"
        || mime == "application/vnd.oasis.opendocument.spreadsheet"
    {
        return Some("spreadsheet");
    }
    if matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "csv"
            | "tsv"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "html"
            | "htm"
            | "log"
            | "ini"
            | "cfg"
            | "sql"
    ) || mime.starts_with("text/")
    {
        return Some("text");
    }
    None
}

pub fn is_supported_document_attachment(filename: &str, mime_type: &str) -> bool {
    matches!(
        detect_document_format(filename, mime_type),
        Some("pdf" | "docx" | "pptx" | "spreadsheet")
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, usize, bool) {
    let normalized = text
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    let mut collapsed = String::with_capacity(normalized.len());
    let mut blank_run = 0usize;
    for line in normalized.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 2 {
                collapsed.push('\n');
            }
        } else {
            blank_run = 0;
            if !collapsed.is_empty() && !collapsed.ends_with('\n') {
                collapsed.push('\n');
            }
            collapsed.push_str(line);
            collapsed.push('\n');
        }
    }
    let clean = collapsed.trim().to_string();
    let total_chars = clean.chars().count();
    if total_chars > max_chars && max_chars > 0 {
        let clipped: String = clean.chars().take(max_chars).collect();
        (clipped, total_chars, true)
    } else {
        (clean, total_chars, false)
    }
}

fn extract_docx_xml_text(xml: &str) -> Result<String, String> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut in_text = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "w:t" || name.ends_with(":t") {
                    in_text = true;
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "w:tab" || name.ends_with(":tab") {
                    out.push('\t');
                } else if name == "w:br" || name.ends_with(":br") {
                    out.push('\n');
                }
            }
            Ok(Event::Text(e)) => {
                if in_text {
                    if let Ok(t) = e.unescape() {
                        out.push_str(&t);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "w:t" || name.ends_with(":t") {
                    in_text = false;
                } else if name == "w:tc" || name.ends_with(":tc") {
                    if !out.ends_with('\t') && !out.ends_with('\n') {
                        out.push('\t');
                    }
                } else if name == "w:p"
                    || name == "w:tr"
                    || name.ends_with(":p")
                    || name.ends_with(":tr")
                {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("XML_PARSE_ERROR: {e}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn extract_docx_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("DOCX_ZIP_ERROR: {e}"))?;
    let mut doc_file = archive
        .by_name("word/document.xml")
        .map_err(|_| "DOCX_MISSING_DOCUMENT_XML".to_string())?;
    let mut xml = String::new();
    doc_file
        .read_to_string(&mut xml)
        .map_err(|e| format!("DOCX_READ_ERROR: {e}"))?;
    extract_docx_xml_text(&xml)
}

fn slide_sort_key(name: &str) -> (u32, String) {
    let num = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .trim_start_matches("slide")
        .trim_end_matches(".xml")
        .parse::<u32>()
        .unwrap_or(u32::MAX);
    (num, name.to_string())
}

fn extract_pptx_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("PPTX_ZIP_ERROR: {e}"))?;
    let mut slides: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            archive.by_index(i).ok().and_then(|f| {
                let name = f.name().to_string();
                if name.starts_with("ppt/slides/slide") && name.ends_with(".xml") {
                    Some(name)
                } else {
                    None
                }
            })
        })
        .collect();
    slides.sort_by_key(|s| slide_sort_key(s));

    let mut out = String::new();
    for (idx, slide_name) in slides.iter().enumerate() {
        if let Ok(mut file) = archive.by_name(slide_name) {
            let mut xml = String::new();
            if file.read_to_string(&mut xml).is_ok() {
                if let Ok(text) = extract_docx_xml_text(&xml) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        out.push_str(&format!("\n--- Slide {} ---\n{}\n", idx + 1, trimmed));
                    }
                }
            }
        }
    }
    if out.trim().is_empty() {
        Err("PPTX_NO_TEXT_FOUND".to_string())
    } else {
        Ok(out)
    }
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.replace(['\r', '\n'], " ").trim().to_string(),
        Data::Float(f) => {
            if (f.fract()).abs() < 1e-9 {
                format!("{:.0}", f)
            } else {
                format!("{f}")
            }
        }
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => format!("{dt}"),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn extract_spreadsheet_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec()))
        .map_err(|e| format!("SPREADSHEET_OPEN_ERROR: {e}"))?;
    let sheet_names: Vec<String> = wb.sheet_names().to_vec();
    let mut out = String::new();
    for name in sheet_names {
        if let Ok(range) = wb.worksheet_range(&name) {
            out.push_str(&format!("\n## Sheet: {name}\n"));
            let mut row_count = 0usize;
            for row in range.rows() {
                let cells: Vec<String> = row.iter().map(format_cell).collect();
                if cells.iter().all(|c| c.is_empty()) {
                    continue;
                }
                row_count += 1;
                if row_count <= 400 {
                    out.push_str("| ");
                    out.push_str(&cells.join(" | "));
                    out.push_str(" |\n");
                }
            }
            if row_count > 400 {
                out.push_str(&format!("... ({} rows total, truncated at 400)\n", row_count));
            }
        }
    }
    if out.trim().is_empty() {
        Err("SPREADSHEET_NO_DATA_FOUND".to_string())
    } else {
        Ok(out)
    }
}

fn extract_pdf_bytes(bytes: &[u8]) -> Result<String, String> {
    let owned = bytes.to_vec();
    match std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&owned)) {
        Ok(Ok(text)) => {
            if text.trim().is_empty() {
                Err("PDF_NO_TEXT_LAYER_SCANNED_IMAGE".to_string())
            } else {
                Ok(text)
            }
        }
        Ok(Err(e)) => Err(format!("PDF_EXTRACT_ERROR: {e}")),
        Err(_) => Err("PDF_EXTRACT_PANICKED".to_string()),
    }
}

pub fn extract_document_from_bytes(
    bytes: &[u8],
    filename: &str,
    mime_type: &str,
    max_chars: usize,
) -> Result<ExtractedDocument, String> {
    let fmt = detect_document_format(filename, mime_type)
        .ok_or_else(|| format!("UNSUPPORTED_DOCUMENT_FORMAT: {filename}"))?;
    let raw_text = match fmt {
        "pdf" => extract_pdf_bytes(bytes)?,
        "docx" => extract_docx_bytes(bytes)?,
        "pptx" => extract_pptx_bytes(bytes)?,
        "spreadsheet" => extract_spreadsheet_bytes(bytes)?,
        "text" => String::from_utf8_lossy(bytes).to_string(),
        _ => return Err(format!("UNSUPPORTED_DOCUMENT_FORMAT: {filename}")),
    };
    let limit = if max_chars == 0 {
        DEFAULT_MAX_EXTRACT_CHARS
    } else {
        max_chars
    };
    let (content, char_count, truncated) = truncate_chars(&raw_text, limit);
    Ok(ExtractedDocument {
        format: fmt.to_string(),
        filename: filename.to_string(),
        char_count,
        truncated,
        content,
    })
}

pub fn extract_document_from_base64(
    base64_or_data_url: &str,
    filename: &str,
    mime_type: &str,
    max_chars: usize,
) -> Result<ExtractedDocument, String> {
    let trimmed = base64_or_data_url.trim();
    let (detected_mime, pure_b64) = if let Some(rest) = trimmed.strip_prefix("data:") {
        if let Some((meta, b64)) = rest.split_once(";base64,") {
            (meta.trim(), b64.trim())
        } else {
            (mime_type, trimmed)
        }
    } else {
        (mime_type, trimmed)
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(pure_b64)
        .map_err(|e| format!("BASE64_DECODE_ERROR: {e}"))?;
    let effective_mime = if mime_type.trim().is_empty() {
        detected_mime
    } else {
        mime_type
    };
    extract_document_from_bytes(&bytes, filename, effective_mime, max_chars)
}

pub fn extract_document_from_path(path: &Path, max_chars: usize) -> Result<ExtractedDocument, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("DOCUMENT_READ_ERROR: {e}"))?;
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    extract_document_from_bytes(&bytes, filename, "", max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, body) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(body.as_bytes()).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn extracts_docx_paragraphs_and_tables_with_cjk() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body>
            <w:p><w:r><w:t>万象龙华屋面设备遮蔽评审纪要</w:t></w:r></w:p>
            <w:tbl>
              <w:tr>
                <w:tc><w:p><w:r><w:t>楼层</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>结论</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:p><w:r><w:t>L8</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>增设双层百叶</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
          </w:body>
        </w:document>"#;
        let bytes = build_zip(&[("word/document.xml", xml)]);
        let doc = extract_document_from_bytes(&bytes, "review.docx", "", 0).unwrap();
        assert_eq!(doc.format, "docx");
        assert!(doc.content.contains("万象龙华屋面设备遮蔽评审纪要"));
        assert!(doc.content.contains("L8"));
        assert!(doc.content.contains("增设双层百叶"));
    }

    #[test]
    fn extracts_pptx_slides_in_numeric_order() {
        let s2 = r#"<p:sld xmlns:p="x" xmlns:a="y"><a:p><a:r><a:t>第二页总结</a:t></a:r></a:p></p:sld>"#;
        let s1 = r#"<p:sld xmlns:p="x" xmlns:a="y"><a:p><a:r><a:t>第一页封面</a:t></a:r></a:p></p:sld>"#;
        let s10 = r#"<p:sld xmlns:p="x" xmlns:a="y"><a:p><a:r><a:t>第十页附录</a:t></a:r></a:p></p:sld>"#;
        let bytes = build_zip(&[
            ("ppt/slides/slide10.xml", s10),
            ("ppt/slides/slide2.xml", s2),
            ("ppt/slides/slide1.xml", s1),
        ]);
        let doc = extract_document_from_bytes(&bytes, "deck.pptx", "", 0).unwrap();
        assert_eq!(doc.format, "pptx");
        let p1 = doc.content.find("第一页封面").unwrap();
        let p2 = doc.content.find("第二页总结").unwrap();
        let p10 = doc.content.find("第十页附录").unwrap();
        assert!(p1 < p2 && p2 < p10);
    }
}
