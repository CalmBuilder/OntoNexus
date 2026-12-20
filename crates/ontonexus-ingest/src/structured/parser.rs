//! File format checks, decoding, tabular/JSON/workbook reading for structured import.

#![expect(
    clippy::result_large_err,
    reason = "Structured imports expose Issue with row, column and raw value in the public API"
)]

use super::limits::*;
use super::model::*;
use calamine::{Data, Reader, SheetVisible, Sheets};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatKind {
    Json,
    Jsonl,
    Csv,
    Tsv,
    Xlsx,
    Xls,
    Ods,
}

impl FormatKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FormatKind::Json => "json",
            FormatKind::Jsonl => "jsonl",
            FormatKind::Csv => "csv",
            FormatKind::Tsv => "tsv",
            FormatKind::Xlsx => "xlsx",
            FormatKind::Xls => "xls",
            FormatKind::Ods => "ods",
        }
    }
    pub fn from_stored(s: &str) -> Option<Self> {
        Some(match s {
            "json" => FormatKind::Json,
            "jsonl" | "ndjson" => FormatKind::Jsonl,
            "csv" => FormatKind::Csv,
            "tsv" => FormatKind::Tsv,
            "xlsx" => FormatKind::Xlsx,
            "xls" => FormatKind::Xls,
            "ods" => FormatKind::Ods,
            _ => return None,
        })
    }
    pub fn is_workbook(self) -> bool {
        matches!(self, FormatKind::Xlsx | FormatKind::Xls | FormatKind::Ods)
    }
    pub fn is_objects(self) -> bool {
        matches!(self, FormatKind::Json | FormatKind::Jsonl)
    }
}

#[derive(Debug, Clone)]
pub struct RawRow {
    pub row_number: i64,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub struct MergeRange {
    /// Zero-based inclusive coordinates.
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
}

impl MergeRange {
    pub fn a1(&self) -> String {
        format!(
            "{}{}:{}{}",
            col_name(self.start_col),
            self.start_row + 1,
            col_name(self.end_col),
            self.end_row + 1
        )
    }
}

pub fn col_name(mut idx: u32) -> String {
    let mut out = String::new();
    loop {
        out.insert(0, (b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    out
}

#[derive(Debug, Clone)]
pub struct ParsedResource {
    pub headers: Vec<String>,
    pub rows: Vec<RawRow>,
    pub issues: Vec<Issue>,
    pub merges: Vec<MergeRange>,
    pub is_objects: bool,
    pub bytes_read: usize,
    pub header_row_number: i64,
}

pub fn validate_filename(name: &str) -> Result<(), Issue> {
    if name.is_empty()
        || name.len() > MAX_FILENAME_BYTES
        || name.contains('/')
        || name.contains('\\')
        || name.bytes().any(|b| b < 0x20 || b == 0x7f)
        || name == "."
        || name == ".."
    {
        return Err(
            Issue::error("bad_filename", format!("invalid filename: {name:?}"))
                .at(name, None, None),
        );
    }
    Ok(())
}

pub fn detect_format(filename: &str, bytes: &[u8]) -> Result<(FormatKind, Vec<Issue>), Issue> {
    validate_filename(filename)?;
    if bytes.is_empty() {
        return Err(Issue::error("file_empty", "file is empty"));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Issue::error(
            "file_too_large",
            format!("file exceeds {} bytes", MAX_FILE_BYTES),
        ));
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let format = match ext.as_str() {
        "json" => FormatKind::Json,
        "jsonl" | "ndjson" => FormatKind::Jsonl,
        "csv" => FormatKind::Csv,
        "tsv" => FormatKind::Tsv,
        "xlsx" => FormatKind::Xlsx,
        "xls" => FormatKind::Xls,
        "ods" => FormatKind::Ods,
        _ => {
            return Err(Issue::error(
                "file_unsupported_format",
                format!("unsupported file format: .{ext}"),
            ))
        }
    };
    let mut issues = Vec::new();
    let zip_magic = bytes.starts_with(b"PK\x03\x04");
    let ole_magic = bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    match format {
        FormatKind::Json | FormatKind::Jsonl => {
            let text =
                std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
                    .map_err(|_| {
                        Issue::error("json_parse_error", "JSON/JSONL must be valid UTF-8")
                    })?;
            let first = text.chars().find(|c| !c.is_whitespace());
            if !matches!(first, Some('{') | Some('[')) {
                return Err(Issue::error(
                    "file_magic_mismatch",
                    "JSON/JSONL must start with { or [",
                ));
            }
        }
        FormatKind::Csv | FormatKind::Tsv => {
            let utf16_bom = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
            if zip_magic || ole_magic || (!utf16_bom && bytes.iter().take(4096).any(|b| *b == 0)) {
                return Err(Issue::error(
                    "file_magic_mismatch",
                    "CSV/TSV content looks binary",
                ));
            }
        }
        FormatKind::Xlsx => {
            if !zip_magic {
                return Err(Issue::error("file_magic_mismatch", "not a zip/xlsx file"));
            }
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec()))
                .map_err(|_| Issue::error("workbook_corrupt", "bad xlsx zip"))?;
            let macro_present = (0..archive.len()).any(|i| {
                archive
                    .by_index(i)
                    .map(|f| {
                        let n = f.name().to_ascii_lowercase();
                        n == "xl/vbaproject.bin" || n.ends_with("/vbaproject.bin")
                    })
                    .unwrap_or(false)
            });
            if macro_present {
                return Err(Issue::error(
                    "macro_not_allowed",
                    "macro-enabled workbooks are not accepted",
                ));
            }
            if archive.by_name("xl/workbook.xml").is_err() {
                return Err(Issue::error(
                    "file_magic_mismatch",
                    "xlsx is missing xl/workbook.xml",
                ));
            }
            let zip_issues = check_zip(&mut archive)?;
            issues.extend(zip_issues);
            if (0..archive.len()).any(|i| {
                archive
                    .by_index(i)
                    .map(|f| f.name().contains("externalLinks"))
                    .unwrap_or(false)
            }) {
                issues.push(Issue::warning(
                    "external_links_ignored",
                    "external workbook links are ignored",
                ));
            }
        }
        FormatKind::Ods => {
            if !zip_magic {
                return Err(Issue::error("file_magic_mismatch", "not a zip/ods file"));
            }
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec()))
                .map_err(|_| Issue::error("workbook_corrupt", "bad ods zip"))?;
            let mut mimetype = String::new();
            if let Ok(mut f) = archive.by_name("mimetype") {
                let _ = f.read_to_string(&mut mimetype);
            }
            if !mimetype.contains("opendocument.spreadsheet")
                && archive.by_name("content.xml").is_err()
            {
                return Err(Issue::error(
                    "file_magic_mismatch",
                    "not an OpenDocument spreadsheet",
                ));
            }
            let zip_issues = check_zip(&mut archive)?;
            issues.extend(zip_issues);
        }
        FormatKind::Xls => {
            if !ole_magic {
                return Err(Issue::error("file_magic_mismatch", "not an OLE/xls file"));
            }
        }
    }
    Ok((format, issues))
}

fn check_zip(archive: &mut zip::ZipArchive<Cursor<Vec<u8>>>) -> Result<Vec<Issue>, Issue> {
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(Issue::error(
            "zip_entry_limit_exceeded",
            format!("zip has {} entries, limit {MAX_ZIP_ENTRIES}", archive.len()),
        ));
    }
    let mut total: u64 = 0;
    let mut compressed: u64 = 0;
    let mut declared: Vec<(u64, u64)> = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let f = archive
            .by_index(i)
            .map_err(|_| Issue::error("workbook_corrupt", "cannot read zip entry"))?;
        let size = f.size();
        let comp = f.compressed_size().max(1);
        declared.push((size, comp));
        total = total.saturating_add(size);
        compressed = compressed.saturating_add(comp);
    }
    if total > MAX_ZIP_UNCOMPRESSED_BYTES {
        return Err(Issue::error(
            "zip_uncompressed_limit_exceeded",
            format!("zip uncompressed bytes {total} exceed limit"),
        ));
    }
    if total / compressed.max(1) > MAX_ZIP_RATIO {
        return Err(Issue::error(
            "zip_ratio_limit_exceeded",
            "zip compression ratio exceeds limit",
        ));
    }
    // Contract §7.3: metadata checks are not enough; read every entry through a
    // bounded reader so a header that lies about its size cannot bypass limits.
    let mut actual_total: u64 = 0;
    for (i, (declared_size, comp)) in declared.into_iter().enumerate() {
        let mut f = archive
            .by_index(i)
            .map_err(|_| Issue::error("workbook_corrupt", "cannot read zip entry"))?;
        let mut entry_actual: u64 = 0;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let remaining = MAX_ZIP_UNCOMPRESSED_BYTES
                .saturating_sub(actual_total)
                .saturating_add(1);
            let cap = remaining.min(buf.len() as u64) as usize;
            if cap == 0 {
                return Err(Issue::error(
                    "zip_uncompressed_limit_exceeded",
                    "zip uncompressed bytes exceed limit",
                ));
            }
            let n = f
                .read(&mut buf[..cap])
                .map_err(|_| Issue::error("workbook_corrupt", "cannot read zip entry"))?;
            if n == 0 {
                break;
            }
            entry_actual = entry_actual.saturating_add(n as u64);
            actual_total = actual_total.saturating_add(n as u64);
            if actual_total > MAX_ZIP_UNCOMPRESSED_BYTES {
                return Err(Issue::error(
                    "zip_uncompressed_limit_exceeded",
                    format!("zip uncompressed bytes exceed limit {MAX_ZIP_UNCOMPRESSED_BYTES}"),
                ));
            }
            if entry_actual > declared_size {
                return Err(Issue::error(
                    "zip_uncompressed_limit_exceeded",
                    "zip entry is larger than its declared uncompressed size",
                ));
            }
            if entry_actual > comp.saturating_mul(MAX_ZIP_RATIO) {
                return Err(Issue::error(
                    "zip_ratio_limit_exceeded",
                    "zip compression ratio exceeds limit",
                ));
            }
        }
    }
    if actual_total > compressed.max(1).saturating_mul(MAX_ZIP_RATIO) {
        return Err(Issue::error(
            "zip_ratio_limit_exceeded",
            "zip compression ratio exceeds limit",
        ));
    }
    Ok(Vec::new())
}

pub fn decode_text(
    bytes: &[u8],
    encoding_hint: &str,
    allow_detect: bool,
) -> Result<(String, bool, Option<Issue>), Issue> {
    let (decoded, assumed) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (
            String::from_utf8(rest.to_vec())
                .map_err(|_| Issue::error("json_parse_error", "invalid UTF-8"))?,
            false,
        )
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (encoding_rs::UTF_16LE.decode(rest).0.into_owned(), true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (encoding_rs::UTF_16BE.decode(rest).0.into_owned(), true)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        (s.to_string(), false)
    } else if allow_detect {
        use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
        let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
        det.feed(bytes, true);
        let enc = det.guess(None, Utf8Detection::Allow);
        let hint = encoding_hint.trim().to_ascii_lowercase();
        let chosen = if !hint.is_empty() && hint != "utf-8" {
            encoding_rs::Encoding::for_label(hint.as_bytes()).unwrap_or(enc)
        } else {
            enc
        };
        (chosen.decode(bytes).0.into_owned(), true)
    } else {
        return Err(Issue::error("json_parse_error", "invalid UTF-8"));
    };
    let issue = if assumed {
        let label = if bytes.starts_with(&[0xFF, 0xFE]) {
            "UTF-16LE"
        } else if bytes.starts_with(&[0xFE, 0xFF]) {
            "UTF-16BE"
        } else {
            use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
            let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
            det.feed(bytes, true);
            let enc = det.guess(None, Utf8Detection::Allow);
            enc.name()
        };
        Some(Issue::warning(
            "encoding_assumed",
            format!("decoded text using {label}"),
        ))
    } else {
        None
    };
    Ok((decoded, assumed, issue))
}

fn detect_delimiter(text: &str, default: char) -> (char, bool) {
    let candidates = [',', ';', '\t', '|'];
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(20)
        .collect();
    if lines.is_empty() {
        return (default, false);
    }
    let mut scored: Vec<(char, usize)> = Vec::new();
    for c in candidates {
        let counts: Vec<usize> = lines.iter().map(|l| l.matches(c).count()).collect();
        let first = counts[0];
        let consistent = first > 0 && counts.iter().all(|n| *n == first);
        if consistent {
            scored.push((c, first));
        }
    }
    if scored.is_empty() {
        return (default, true);
    }
    let best_score = scored.iter().map(|(_, n)| *n).max().unwrap_or(0);
    let winners: Vec<char> = scored
        .iter()
        .filter(|(_, n)| *n == best_score)
        .map(|(c, _)| *c)
        .collect();
    // 多个候选同样成立时视为歧义：回退默认分隔符并给出提示（契约 §1.4.1）。
    if winners.len() > 1 {
        return (default, true);
    }
    let winner = winners[0];
    (winner, false)
}

pub fn read_tabular(
    bytes: &[u8],
    format: FormatKind,
    dialect: &Dialect,
    filename: &str,
    file_position: i32,
    resource_key: &str,
) -> Result<ParsedResource, Issue> {
    let allow_detect = matches!(format, FormatKind::Csv | FormatKind::Tsv);
    let (text, _assumed, enc_issue) =
        decode_text(bytes, &dialect.encoding, allow_detect).map_err(|mut e| {
            e.file_position = Some(file_position);
            e.filename = Some(filename.into());
            e.resource_key = Some(resource_key.into());
            e
        })?;
    let mut issues = Vec::new();
    if let Some(mut i) = enc_issue {
        i.file_position = Some(file_position);
        i.filename = Some(filename.into());
        i.resource_key = Some(resource_key.into());
        issues.push(i);
    }
    let default_delim = if format == FormatKind::Tsv { '\t' } else { ',' };
    let (delimiter, guessed) = match dialect.delimiter.as_ref().and_then(|s| s.chars().next()) {
        Some(c) => (c, false),
        None => detect_delimiter(&text, default_delim),
    };
    if guessed {
        let mut i = Issue::info(
            "delimiter_guessed",
            format!("delimiter fallback to {delimiter:?}"),
        );
        i.file_position = Some(file_position);
        i.filename = Some(filename.into());
        i.resource_key = Some(resource_key.into());
        issues.push(i);
    }
    let quote = dialect.quote_char.chars().next().unwrap_or('"') as u8;
    let escape = dialect
        .escape_char
        .as_ref()
        .and_then(|s| s.chars().next())
        .map(|c| c as u8);
    let mut builder = csv::ReaderBuilder::new();
    builder
        .delimiter(delimiter as u8)
        .quote(quote)
        .has_headers(false)
        .flexible(true);
    if let Some(e) = escape {
        builder.escape(Some(e));
    }
    let mut reader = builder.from_reader(text.as_bytes());
    let mut records: Vec<(i64, Vec<String>)> = Vec::new();
    let mut seq = 0i64;
    for rec in reader.records() {
        let rec = rec.map_err(|e| {
            Issue::error("csv_parse_error", format!("CSV parse error: {e}")).at(
                filename,
                Some(file_position),
                Some(resource_key),
            )
        })?;
        seq += 1;
        let line = rec
            .position()
            .map(|p| p.line() as i64)
            .filter(|n| *n > 0)
            .unwrap_or(seq);
        records.push((line, rec.iter().map(str::to_string).collect()));
    }
    let header_idx = dialect.header_start_row.saturating_sub(1);
    if records.len() <= header_idx {
        let mut i = Issue::error("header_missing", "CSV/TSV header row is missing");
        i.file_position = Some(file_position);
        i.filename = Some(filename.into());
        i.resource_key = Some(resource_key.into());
        return Err(i);
    }
    let header_line = records[header_idx].0;
    let headers: Vec<String> = records[header_idx]
        .1
        .iter()
        .map(|h| {
            if dialect.trim_headers {
                h.trim().to_string()
            } else {
                h.clone()
            }
        })
        .collect();
    if headers.len() > MAX_SHEET_COLUMNS {
        return Err(Issue::error(
            "sheet_too_many_columns",
            format!("{} columns exceed limit", headers.len()),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    let mut max_width = headers.len();
    for (line, cells) in records.iter().skip(header_idx + 1) {
        max_width = max_width.max(cells.len());
        if max_width > MAX_SHEET_COLUMNS {
            return Err(Issue::error(
                "sheet_too_many_columns",
                format!("{} columns exceed limit", max_width),
            )
            .at(filename, Some(file_position), Some(resource_key))
            .row(*line, None, None));
        }
    }
    let data_row_count = records.len().saturating_sub(header_idx + 1);
    if data_row_count > MAX_SHEET_ROWS {
        return Err(Issue::error(
            "sheet_too_many_rows",
            format!("rows exceed limit {MAX_SHEET_ROWS}"),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    if data_row_count.saturating_mul(max_width) > MAX_SHEET_CELLS {
        return Err(Issue::error(
            "sheet_too_many_cells",
            format!(
                "sheet has {} cells, limit {MAX_SHEET_CELLS}",
                data_row_count * max_width
            ),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    let mut rows = Vec::new();
    for (line, cells) in records.into_iter().skip(header_idx + 1) {
        let width = headers.len().max(cells.len());
        let mut values: Vec<Value> = Vec::with_capacity(width);
        for (c, cell) in cells.into_iter().enumerate() {
            if cell.chars().count() > MAX_CELL_CHARS {
                issues.push(
                    Issue::error(
                        "cell_too_long",
                        format!("cell exceeds {MAX_CELL_CHARS} characters"),
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(
                        line,
                        headers.get(c).map(String::as_str),
                        Some(Value::String(cell.clone())),
                    ),
                );
            }
            values.push(Value::String(cell));
        }
        while values.len() < width {
            values.push(Value::String(String::new()));
        }
        if dialect.skip_empty_rows
            && values
                .iter()
                .all(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            continue;
        }
        rows.push(RawRow {
            row_number: line,
            value: Value::Array(values),
        });
        if rows.len() > MAX_SHEET_ROWS {
            return Err(Issue::error(
                "sheet_too_many_rows",
                format!("rows exceed limit {MAX_SHEET_ROWS}"),
            )
            .at(filename, Some(file_position), Some(resource_key)));
        }
    }
    Ok(ParsedResource {
        headers,
        rows,
        issues,
        merges: Vec::new(),
        is_objects: false,
        bytes_read: bytes.len(),
        header_row_number: header_line,
    })
}

pub fn read_json_resource(
    bytes: &[u8],
    format: FormatKind,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    source_path: Option<&str>,
) -> Result<ParsedResource, Issue> {
    let text = std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
        .map_err(|_| {
            Issue::error("json_parse_error", "JSON/JSONL must be UTF-8").at(
                filename,
                Some(file_position),
                Some(resource_key),
            )
        })?;
    let mut issues = Vec::new();
    let mut rows: Vec<RawRow> = Vec::new();
    let mut headers: Vec<String> = Vec::new();
    match format {
        FormatKind::Jsonl => {
            for (idx, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let row_number = (idx + 1) as i64;
                match serde_json::from_str::<Value>(line) {
                    Ok(Value::Object(obj)) => {
                        for key in obj.keys() {
                            if !headers.contains(key) {
                                headers.push(key.clone());
                            }
                        }
                        rows.push(RawRow {
                            row_number,
                            value: Value::Object(obj),
                        });
                    }
                    Ok(_) => issues.push(
                        Issue::error("json_unsupported_shape", "JSONL row must be a JSON object")
                            .at(filename, Some(file_position), Some(resource_key))
                            .row(row_number, None, Some(Value::String(line.to_string()))),
                    ),
                    Err(e) => issues.push(
                        Issue::error("json_parse_error", format!("invalid JSONL: {e}"))
                            .at(filename, Some(file_position), Some(resource_key))
                            .row(row_number, None, None),
                    ),
                }
            }
        }
        FormatKind::Json => {
            let value: Value = serde_json::from_str(text).map_err(|e| {
                Issue::error("json_parse_error", format!("invalid JSON: {e}")).at(
                    filename,
                    Some(file_position),
                    Some(resource_key),
                )
            })?;
            if let Some(path) = source_path.filter(|p| !p.is_empty() && *p != "/") {
                if let Some(Value::Array(items)) = value.pointer(path) {
                    if items.len() > MAX_SHEET_ROWS {
                        return Err(Issue::error(
                            "sheet_too_many_rows",
                            format!("rows exceed limit {MAX_SHEET_ROWS}"),
                        )
                        .at(
                            filename,
                            Some(file_position),
                            Some(resource_key),
                        ));
                    }
                }
            } else if let Value::Array(items) = &value {
                if items.len() > MAX_SHEET_ROWS {
                    return Err(Issue::error(
                        "sheet_too_many_rows",
                        format!("rows exceed limit {MAX_SHEET_ROWS}"),
                    )
                    .at(filename, Some(file_position), Some(resource_key)));
                }
            }
            let target = if let Some(path) = source_path.filter(|p| !p.is_empty() && *p != "/") {
                value.pointer(path).cloned().ok_or_else(|| {
                    Issue::error(
                        "json_unsupported_shape",
                        format!("JSON path {path} not found"),
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                })?
            } else {
                value
            };
            match target {
                Value::Array(items) => {
                    for (i, item) in items.into_iter().enumerate() {
                        let row_number = (i + 1) as i64;
                        match item {
                            Value::Object(obj) => {
                                for key in obj.keys() {
                                    if !headers.contains(key) {
                                        headers.push(key.clone());
                                    }
                                }
                                rows.push(RawRow {
                                    row_number,
                                    value: Value::Object(obj),
                                });
                            }
                            _ => issues.push(
                                Issue::error(
                                    "json_unsupported_shape",
                                    "JSON table item must be an object",
                                )
                                .at(filename, Some(file_position), Some(resource_key))
                                .row(row_number, None, Some(item)),
                            ),
                        }
                    }
                }
                Value::Object(obj) => {
                    headers = obj.keys().cloned().collect();
                    rows.push(RawRow {
                        row_number: 1,
                        value: Value::Object(obj),
                    });
                }
                _ => issues.push(
                    Issue::error(
                        "json_unsupported_shape",
                        "JSON resource must be an array of objects or an object",
                    )
                    .at(filename, Some(file_position), Some(resource_key)),
                ),
            }
        }
        _ => unreachable!("not a JSON format"),
    }
    if rows.len() > MAX_SHEET_ROWS {
        return Err(Issue::error(
            "sheet_too_many_rows",
            format!("rows exceed limit {MAX_SHEET_ROWS}"),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    let mut all_keys: std::collections::BTreeSet<String> = headers.iter().cloned().collect();
    for row in &rows {
        if let Some(obj) = row.value.as_object() {
            for key in obj.keys() {
                all_keys.insert(key.clone());
            }
        }
    }
    if all_keys.len() > MAX_SHEET_COLUMNS {
        return Err(Issue::error(
            "sheet_too_many_columns",
            format!("{} columns exceed limit", all_keys.len()),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    if rows.len().saturating_mul(all_keys.len()) > MAX_SHEET_CELLS {
        return Err(Issue::error(
            "sheet_too_many_cells",
            format!(
                "sheet has {} cells, limit {MAX_SHEET_CELLS}",
                rows.len() * all_keys.len()
            ),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    if headers.is_empty() {
        headers = all_keys.into_iter().collect();
    }
    // Hard cell limit applies to raw JSON/JSONL string values too.
    for row in &rows {
        if let Some(obj) = row.value.as_object() {
            for (k, v) in obj {
                check_json_cell_len(
                    v,
                    k,
                    &mut issues,
                    filename,
                    file_position,
                    resource_key,
                    row.row_number,
                );
            }
        }
    }
    Ok(ParsedResource {
        headers,
        rows,
        issues,
        merges: Vec::new(),
        is_objects: true,
        bytes_read: bytes.len(),
        header_row_number: 1,
    })
}

fn check_json_cell_len(
    value: &Value,
    column: &str,
    issues: &mut Vec<Issue>,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
) {
    match value {
        Value::String(s) => {
            if s.chars().count() > MAX_CELL_CHARS {
                issues.push(
                    Issue::error(
                        "cell_too_long",
                        format!("cell exceeds {MAX_CELL_CHARS} characters"),
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(
                        row_number,
                        Some(column),
                        Some(Value::String(s.clone())),
                    ),
                );
            }
        }
        Value::Array(items) => {
            for item in items {
                check_json_cell_len(
                    item,
                    column,
                    issues,
                    filename,
                    file_position,
                    resource_key,
                    row_number,
                );
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                let nested = if column.is_empty() {
                    k.clone()
                } else {
                    format!("{column}.{k}")
                };
                check_json_cell_len(
                    v,
                    &nested,
                    issues,
                    filename,
                    file_position,
                    resource_key,
                    row_number,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Workbook reading (calamine 0.37)
// ---------------------------------------------------------------------------

pub struct WorkbookMeta {
    pub sheets: Vec<SheetMeta>,
}

pub struct SheetMeta {
    pub name: String,
    pub index: usize,
    pub visible: String,
    pub ignored_default: bool,
}

/// Decompressed XML bytes read for one selected worksheet entry (contract §7.1
/// preview byte definition for XLSX/ODS). Returns `None` when the entry cannot
/// be resolved from the archive metadata.
pub fn workbook_sheet_bytes(bytes: &[u8], format: FormatKind, sheet_name: &str) -> Option<u64> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).ok()?;
    match format {
        FormatKind::Ods => archive.by_name("content.xml").ok().map(|f| f.size()),
        FormatKind::Xlsx => {
            let mut workbook = String::new();
            archive
                .by_name("xl/workbook.xml")
                .ok()?
                .read_to_string(&mut workbook)
                .ok()?;
            let mut rels = String::new();
            let _ = archive
                .by_name("xl/_rels/workbook.xml.rels")
                .ok()
                .and_then(|mut f| f.read_to_string(&mut rels).ok());
            let mut rel_map: HashMap<String, String> = HashMap::new();
            let mut reader = quick_xml::Reader::from_str(&rels);
            let mut buf = Vec::new();
            loop {
                match reader.read_event_into(&mut buf) {
                    Ok(quick_xml::events::Event::Start(e))
                    | Ok(quick_xml::events::Event::Empty(e)) => {
                        let local = e
                            .name()
                            .as_ref()
                            .rsplit(':')
                            .next()
                            .unwrap_or("")
                            .to_string();
                        if local == "Relationship" {
                            let mut id = String::new();
                            let mut target = String::new();
                            for attr in e.attributes().flatten() {
                                let key_name = attr.key.as_ref().to_string();
                                let key = key_name.rsplit(':').next().unwrap_or(&key_name);
                                let value = attr.value.to_string();
                                if key == "Id" {
                                    id = value;
                                } else if key == "Target" {
                                    target = value;
                                }
                            }
                            if !id.is_empty() && !target.is_empty() {
                                rel_map.insert(id, target);
                            }
                        }
                    }
                    Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                    _ => {}
                }
                buf.clear();
            }
            let mut reader = quick_xml::Reader::from_str(&workbook);
            let mut buf = Vec::new();
            let mut rid = None;
            loop {
                match reader.read_event_into(&mut buf) {
                    Ok(quick_xml::events::Event::Start(e))
                    | Ok(quick_xml::events::Event::Empty(e)) => {
                        let local = e
                            .name()
                            .as_ref()
                            .rsplit(':')
                            .next()
                            .unwrap_or("")
                            .to_string();
                        if local == "sheet" {
                            let mut name = String::new();
                            let mut id = String::new();
                            for attr in e.attributes().flatten() {
                                let key_name = attr.key.as_ref().to_string();
                                let key = key_name.rsplit(':').next().unwrap_or(&key_name);
                                let value = quick_xml::escape::unescape(&attr.value)
                                    .map(|s| s.into_owned())
                                    .unwrap_or_else(|_| attr.value.to_string());
                                if key == "name" {
                                    name = value;
                                } else if key == "id" {
                                    id = value;
                                }
                            }
                            if name == sheet_name {
                                rid = Some(id);
                                break;
                            }
                        }
                    }
                    Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                    _ => {}
                }
                buf.clear();
            }
            let target = rel_map.get(&rid?)?;
            let path = if let Some(stripped) = target.strip_prefix('/') {
                stripped.to_string()
            } else if target.starts_with("xl/") {
                target.clone()
            } else {
                format!("xl/{}", target.trim_start_matches("./"))
            };
            if let Ok(f) = archive.by_name(&path) {
                return Some(f.size());
            }
            // Fallback: if the relationship target cannot be matched, use the
            // serialized size of all worksheet XML entries (still bounded).
            let names: Vec<String> = (0..archive.len())
                .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
                .filter(|n| n.starts_with("xl/worksheets/") && n.ends_with(".xml"))
                .collect();
            let mut total = 0u64;
            for name in names {
                if let Ok(f) = archive.by_name(&name) {
                    total = total.saturating_add(f.size());
                }
            }
            (total > 0).then_some(total)
        }
        _ => None,
    }
}

pub fn workbook_meta(bytes: &[u8], format: FormatKind) -> Result<WorkbookMeta, Issue> {
    let wb = calamine::open_workbook_auto_from_rs(Cursor::new(bytes.to_vec()))
        .map_err(|e| Issue::error("workbook_corrupt", format!("cannot open workbook: {e:?}")))?;
    let names = wb.sheet_names();
    if names.len() > MAX_SHEETS {
        return Err(Issue::error(
            "workbook_sheet_limit_exceeded",
            format!("workbook has {} sheets, limit {MAX_SHEETS}", names.len()),
        ));
    }
    let meta_sheets = wb.sheets_metadata().to_vec();
    let mut sheets = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let vis = meta_sheets
            .get(index)
            .map(|s| s.visible)
            .unwrap_or(SheetVisible::Visible);
        let (visible, ignored_default) = match vis {
            SheetVisible::Visible => ("visible", false),
            SheetVisible::Hidden => ("hidden", true),
            SheetVisible::VeryHidden => ("very_hidden", true),
        };
        sheets.push(SheetMeta {
            name: name.clone(),
            index,
            visible: visible.to_string(),
            ignored_default,
        });
    }
    let _ = format;
    Ok(WorkbookMeta { sheets })
}

fn excel_date(d: &calamine::ExcelDateTime) -> String {
    let value = d.as_f64();
    if d.is_duration() {
        let seconds = (value.abs() * 86_400.0).round() as u64;
        let sign = if value < 0.0 { "-" } else { "" };
        return format!(
            "{sign}{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        );
    }
    if !(0.0..2_958_466.0).contains(&value) {
        return value.to_string();
    }
    let (year, month, day, hour, minute, second, _) = d.to_ymd_hms_milli();
    let time = if second == 0 {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{hour:02}:{minute:02}:{second:02}")
    };
    if value < 1.0 {
        return time;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    if (hour, minute, second) == (0, 0, 0) {
        date
    } else {
        format!("{date} {time}")
    }
}

fn ods_time(iso: &str) -> Option<String> {
    let iso = iso.trim();
    let (sign, body) = match iso.strip_prefix('-') {
        Some(rest) => ("-", rest.strip_prefix('P')?),
        None => ("", iso.strip_prefix('P')?),
    };
    let (days, mut clock) = body.split_once('T').unwrap_or((body, ""));
    let mut seconds = match days.strip_suffix('D') {
        Some(n) => n.parse::<f64>().ok()? * 86_400.0,
        None if days.is_empty() => 0.0,
        None => return None,
    };
    for (unit, scale) in [('H', 3_600.0), ('M', 60.0), ('S', 1.0)] {
        if let Some((n, tail)) = clock.split_once(unit) {
            seconds += n.parse::<f64>().ok()? * scale;
            clock = tail;
        }
    }
    if !clock.is_empty() || !seconds.is_finite() {
        return None;
    }
    let seconds = seconds.round() as u64;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    Some(if h >= 24 || !sign.is_empty() {
        format!("{sign}{h}:{m:02}:{s:02}")
    } else if s == 0 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    })
}

fn data_to_value(d: &Data) -> Result<Option<Value>, String> {
    match d {
        Data::Empty => Ok(None),
        Data::String(s) => Ok(Some(Value::String(s.clone()))),
        Data::Float(f) => Ok(Some(Value::Number(
            serde_json::Number::from_f64(*f).ok_or_else(|| "non-finite number".to_string())?,
        ))),
        Data::Int(i) => Ok(Some(Value::Number((*i).into()))),
        Data::Bool(b) => Ok(Some(Value::Bool(*b))),
        Data::DateTime(d) => Ok(Some(Value::String(excel_date(d)))),
        Data::DateTimeIso(s) => Ok(Some(Value::String(s.clone()))),
        Data::DurationIso(s) => Ok(Some(Value::String(
            ods_time(s).unwrap_or_else(|| s.clone()),
        ))),
        Data::Error(e) => Err(format!("{e:?}")),
    }
}

/// True when `content.xml` contains a readable table whose merged-cell markup
/// could be inspected. False means the ODS merge scan must be reported as unverified.
pub fn ods_merge_scan_ok(bytes: &[u8]) -> bool {
    ods_merges(bytes).is_some()
}

fn ods_merges(bytes: &[u8]) -> Option<HashMap<String, Vec<MergeRange>>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).ok()?;
    let mut content = String::new();
    zip.by_name("content.xml")
        .ok()?
        .read_to_string(&mut content)
        .ok()?;
    let mut reader = quick_xml::Reader::from_str(&content);
    let mut buf = Vec::new();
    let mut out: HashMap<String, Vec<MergeRange>> = HashMap::new();
    let mut table: Option<String> = None;
    let mut row: u32 = 0;
    let mut col: u32 = 0;
    let mut saw_table = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e)) | Ok(quick_xml::events::Event::Empty(e)) => {
                let name = e.name().as_ref().to_string();
                let local = name.rsplit(':').next().unwrap_or(&name);
                if local == "table" {
                    let mut name_val = String::new();
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref().to_string();
                        if k.ends_with("name") {
                            name_val = attr.value.to_string();
                        }
                    }
                    if name == "table:table" || name.ends_with(":table") {
                        table = Some(name_val);
                        row = 0;
                        col = 0;
                        saw_table = true;
                    }
                } else if local == "table-row" && table.is_some() {
                    col = 0;
                } else if local == "table-cell" && table.is_some() {
                    let mut row_span = 1u32;
                    let mut col_span = 1u32;
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref().to_string();
                        let v = attr.value.to_string();
                        if k.ends_with("number-rows-spanned") {
                            row_span = v.parse().unwrap_or(1);
                        } else if k.ends_with("number-columns-spanned") {
                            col_span = v.parse().unwrap_or(1);
                        }
                    }
                    if row_span > 1 || col_span > 1 {
                        if let Some(t) = &table {
                            out.entry(t.clone()).or_default().push(MergeRange {
                                start_row: row,
                                start_col: col,
                                end_row: row + row_span - 1,
                                end_col: col + col_span - 1,
                            });
                        }
                    }
                    let mut repeated = 1u32;
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref().to_string();
                        if k.ends_with("number-columns-repeated") {
                            repeated = attr.value.to_string().parse().unwrap_or(1);
                        }
                    }
                    col += repeated;
                } else if local == "covered-table-cell" && table.is_some() {
                    col += 1;
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                let name = e.name().as_ref().to_string();
                let local = name.rsplit(':').next().unwrap_or(&name);
                if local == "table-row" && table.is_some() {
                    row += 1;
                } else if local == "table" {
                    table = None;
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
    if saw_table {
        Some(out)
    } else {
        None
    }
}

pub fn read_workbook_sheet(
    bytes: &[u8],
    format: FormatKind,
    sheet_name: &str,
    dialect: &Dialect,
    filename: &str,
    file_position: i32,
    resource_key: &str,
) -> Result<ParsedResource, Issue> {
    let mut issues = Vec::new();
    let mut wb =
        calamine::open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|e| {
            Issue::error("workbook_corrupt", format!("cannot open workbook: {e:?}")).at(
                filename,
                Some(file_position),
                Some(resource_key),
            )
        })?;
    let range = wb.worksheet_range(sheet_name).map_err(|e| {
        Issue::error("workbook_corrupt", format!("cannot read sheet: {e:?}")).at(
            filename,
            Some(file_position),
            Some(resource_key),
        )
    })?;
    let formulas = wb.worksheet_formula(sheet_name).ok();
    let merges = match &mut wb {
        Sheets::Xlsx(book) => book
            .merge_cells_by_sheet_name(sheet_name)
            .unwrap_or_default()
            .into_iter()
            .map(|d| MergeRange {
                start_row: d.start.0,
                start_col: d.start.1,
                end_row: d.end.0,
                end_col: d.end.1,
            })
            .collect::<Vec<_>>(),
        Sheets::Xls(book) => book
            .merge_cells_by_sheet_name(sheet_name)
            .unwrap_or_default()
            .into_iter()
            .map(|d| MergeRange {
                start_row: d.start.0,
                start_col: d.start.1,
                end_row: d.end.0,
                end_col: d.end.1,
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut merges = merges;
    let mut ods_unverified = false;
    if format == FormatKind::Ods {
        match ods_merges(bytes) {
            Some(mut map) => {
                if let Some(m) = map.remove(sheet_name) {
                    merges = m;
                } else {
                    merges.clear();
                }
            }
            None => {
                merges.clear();
                ods_unverified = true;
            }
        }
    }
    if ods_unverified {
        issues.push(
            Issue::warning(
                "merged_cells_unverified",
                "ODS merged-cell markup could not be inspected",
            )
            .at(filename, Some(file_position), Some(resource_key)),
        );
    }
    let (height, width) = (range.height(), range.width());
    let (start_row, start_col) = range.start().unwrap_or((0, 0));
    let max_row = start_row as usize + height;
    let max_col = start_col as usize + width;
    let header_idx0_usize = dialect.header_start_row.saturating_sub(1);
    let data_height = max_row.saturating_sub(header_idx0_usize + 1);
    if data_height > MAX_SHEET_ROWS {
        return Err(Issue::error(
            "sheet_too_many_rows",
            format!("sheet has {data_height} data rows, limit {MAX_SHEET_ROWS}"),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    if width > MAX_SHEET_COLUMNS {
        return Err(Issue::error(
            "sheet_too_many_columns",
            format!("sheet has {width} columns, limit {MAX_SHEET_COLUMNS}"),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    if height.saturating_mul(width) > MAX_SHEET_CELLS {
        return Err(Issue::error(
            "sheet_too_many_cells",
            format!(
                "sheet has {} cells, limit {MAX_SHEET_CELLS}",
                height * width
            ),
        )
        .at(filename, Some(file_position), Some(resource_key)));
    }
    let mut grid: HashMap<(u32, u32), Value> = HashMap::new();
    let mut error_cells: Vec<((u32, u32), String)> = Vec::new();
    for (r, row) in range.rows().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            let pos = (start_row + r as u32, start_col + c as u32);
            match data_to_value(cell) {
                Ok(Some(v)) => {
                    if let Value::String(s) = &v {
                        if s.chars().count() > MAX_CELL_CHARS {
                            issues.push(
                                Issue::error(
                                    "cell_too_long",
                                    format!("cell exceeds {MAX_CELL_CHARS} characters"),
                                )
                                .at(filename, Some(file_position), Some(resource_key))
                                .row(
                                    pos.0 as i64 + 1,
                                    Some(&col_name(pos.1)),
                                    Some(v.clone()),
                                ),
                            );
                            continue;
                        }
                    }
                    grid.insert(pos, v);
                }
                Ok(None) => {}
                Err(label) => error_cells.push((pos, label)),
            }
        }
    }
    if let Some(fr) = formulas {
        let (f_start_row, f_start_col) = fr.start().unwrap_or((0, 0));
        for (r, row) in fr.rows().enumerate() {
            for (c, f) in row.iter().enumerate() {
                if f.trim().is_empty() {
                    continue;
                }
                let pos = (f_start_row + r as u32, f_start_col + c as u32);
                if grid.contains_key(&pos) {
                    let cached = grid.get(&pos).cloned().unwrap_or(Value::Null);
                    issues.push(
                        Issue::warning(
                            "formula_cached_value",
                            "formula cell used its cached value; formulas are not evaluated",
                        )
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(
                            pos.0 as i64 + 1,
                            Some(&col_name(pos.1)),
                            Some(serde_json::json!({"formula": f, "cached": cached})),
                        ),
                    );
                } else {
                    issues.push(
                        Issue::warning(
                            "formula_without_cached_value",
                            "formula cell has no cached value",
                        )
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(
                            pos.0 as i64 + 1,
                            Some(&col_name(pos.1)),
                            Some(serde_json::json!({"formula": f})),
                        ),
                    );
                }
            }
        }
    }
    for (pos, label) in error_cells {
        issues.push(
            Issue::error("cell_error", format!("cell error {label}"))
                .at(filename, Some(file_position), Some(resource_key))
                .row(
                    pos.0 as i64 + 1,
                    Some(&col_name(pos.1)),
                    Some(Value::String(label)),
                ),
        );
    }
    // Covered cells are empty unless an explicit fill_merged transform fills them.
    for m in &merges {
        for rr in m.start_row..=m.end_row {
            for cc in m.start_col..=m.end_col {
                if (rr, cc) != (m.start_row, m.start_col) {
                    grid.remove(&(rr, cc));
                }
            }
        }
    }
    let header_physical = dialect.header_start_row as u32;
    let header_idx0 = header_physical.saturating_sub(1);
    if max_row < header_physical as usize + 1 && grid.is_empty() {
        return Err(
            Issue::error("header_missing", "worksheet header row is missing").at(
                filename,
                Some(file_position),
                Some(resource_key),
            ),
        );
    }
    let mut headers = Vec::new();
    for c in 0..max_col as u32 {
        let v = grid.get(&(header_idx0, c));
        let s = v
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        headers.push(if dialect.trim_headers {
            s.trim().into()
        } else {
            s
        });
    }
    let mut rows = Vec::new();
    let first_data = header_idx0 + 1;
    let merge_covered = |r: u32| {
        merges.iter().any(|m| {
            r >= m.start_row && r <= m.end_row && !(r == m.start_row && m.start_col == m.end_col)
        })
    };
    for r in first_data..max_row as u32 {
        let mut values = Vec::with_capacity(max_col);
        for c in 0..max_col as u32 {
            values.push(grid.get(&(r, c)).cloned().unwrap_or(Value::Null));
        }
        if dialect.skip_empty_rows
            && !merge_covered(r)
            && values
                .iter()
                .all(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
        {
            continue;
        }
        rows.push(RawRow {
            row_number: r as i64 + 1,
            value: Value::Array(values),
        });
    }
    Ok(ParsedResource {
        headers,
        rows,
        issues,
        merges,
        is_objects: false,
        bytes_read: bytes.len(),
        header_row_number: header_physical as i64,
    })
}

/// Fill covered merged cells for a field that requested `fill_merged`.
pub fn merged_fill_lookup(
    row: &RawRow,
    col: usize,
    merges: &[MergeRange],
    direction: &str,
    grid: &HashMap<(i64, usize), Value>,
) -> Option<Value> {
    let r0 = row.row_number - 1;
    for m in merges {
        if (m.start_row as i64..=m.end_row as i64).contains(&r0)
            && (m.start_col as usize..=m.end_col as usize).contains(&col)
            && !((r0 == m.start_row as i64) && (col == m.start_col as usize))
        {
            let applies = match direction {
                "down" => col == m.start_col as usize,
                "right" => r0 == m.start_row as i64,
                _ => true,
            };
            if applies {
                if let Some(v) = grid.get(&(m.start_row as i64 + 1, m.start_col as usize)) {
                    // grid key uses physical 1-based row number; anchor lookup done by caller
                    return Some(v.clone());
                }
                let _ = r0;
                return None;
            }
        }
    }
    None
}

pub fn json_pointer_get<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(value);
    }
    let mut cur = value;
    for part in path.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

pub fn value_missing(value: Option<&Value>, missing_values: &[String]) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => missing_values.iter().any(|m| m == s),
        _ => false,
    }
}

pub fn header_warnings(
    headers: &[String],
    filename: &str,
    file_position: i32,
    resource_key: &str,
) -> Vec<Issue> {
    let mut out = Vec::new();
    for (i, h) in headers.iter().enumerate() {
        if h.trim().is_empty() {
            out.push(
                Issue::error("header_blank", "header cell is blank")
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(1, Some(&col_name(i as u32)), None),
            );
        }
    }
    let mut seen = HashSet::new();
    for h in headers.iter() {
        if h.trim().is_empty() {
            continue;
        }
        if !seen.insert(h.clone()) {
            out.push(
                Issue::error("header_duplicate", format!("duplicate header {h:?}"))
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(1, Some(h), None),
            );
        }
    }
    out
}
