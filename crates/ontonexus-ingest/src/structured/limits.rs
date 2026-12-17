//! Hard limits from contract §7.1 and the parser/validator constants.

pub const MAX_FILES: usize = 20;
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_FILENAME_BYTES: usize = 255;
pub const MAX_ZIP_ENTRIES: usize = 1024;
pub const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ZIP_RATIO: u64 = 200;
pub const MAX_SHEETS: usize = 200;
pub const MAX_SHEET_ROWS: usize = 200_000;
pub const MAX_SHEET_COLUMNS: usize = 512;
pub const MAX_SHEET_CELLS: usize = 2_000_000;
pub const MAX_CELL_CHARS: usize = 32_768;
pub const MAX_STATEMENT_ITEMS: usize = 200;
pub const MAX_STATEMENTS_BYTES: usize = 64 * 1024;
pub const MAX_ISSUE_ROWS: usize = 5000;
pub const DEFAULT_PREVIEW_MAX_ROWS: usize = 50_000;
pub const DEFAULT_PREVIEW_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SAMPLE_ROWS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewLimits {
    pub max_rows: usize,
    pub max_bytes: usize,
}

impl Default for PreviewLimits {
    fn default() -> Self {
        Self {
            max_rows: DEFAULT_PREVIEW_MAX_ROWS,
            max_bytes: DEFAULT_PREVIEW_MAX_BYTES,
        }
    }
}
