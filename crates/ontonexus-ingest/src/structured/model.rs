//! Shared JSON shapes for Dataset Import Package v1.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    #[serde(rename = "ontology.classes")]
    OntologyClasses,
    #[serde(rename = "ontology.relations")]
    OntologyRelations,
    #[serde(rename = "ontology.attributes")]
    OntologyAttributes,
    #[serde(rename = "entities")]
    Entities,
    #[serde(rename = "relation_facts")]
    RelationFacts,
    #[serde(rename = "attribute_facts")]
    AttributeFacts,
    #[serde(rename = "business_rules")]
    BusinessRules,
}

impl Role {
    pub const ALL: [Role; 7] = [
        Role::OntologyClasses,
        Role::OntologyRelations,
        Role::OntologyAttributes,
        Role::Entities,
        Role::RelationFacts,
        Role::AttributeFacts,
        Role::BusinessRules,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::OntologyClasses => "ontology.classes",
            Role::OntologyRelations => "ontology.relations",
            Role::OntologyAttributes => "ontology.attributes",
            Role::Entities => "entities",
            Role::RelationFacts => "relation_facts",
            Role::AttributeFacts => "attribute_facts",
            Role::BusinessRules => "business_rules",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == value)
    }

    pub fn record_type(self) -> &'static str {
        match self {
            Role::OntologyClasses => "entity_type",
            Role::OntologyRelations => "relation_type",
            Role::OntologyAttributes => "attribute_type",
            Role::Entities => "entity",
            Role::RelationFacts => "relation_fact",
            Role::AttributeFacts => "attribute_fact",
            Role::BusinessRules => "rule",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_position: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
}

impl Issue {
    pub fn new(severity: Severity, code: &str, message: impl Into<String>) -> Self {
        Self {
            severity,
            code: code.to_string(),
            message: message.into(),
            file_position: None,
            filename: None,
            resource_key: None,
            sheet_name: None,
            row_number: None,
            column_name: None,
            raw: None,
        }
    }

    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code, message)
    }
    pub fn warning(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code, message)
    }
    pub fn info(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Info, code, message)
    }
    pub fn at(mut self, filename: &str, position: Option<i32>, resource: Option<&str>) -> Self {
        self.filename = Some(filename.to_string());
        self.file_position = position;
        self.resource_key = resource.map(str::to_string);
        self
    }
    pub fn row(mut self, row: i64, column: Option<&str>, raw: Option<Value>) -> Self {
        self.row_number = Some(row);
        self.column_name = column.map(str::to_string);
        self.raw = raw;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadFile {
    pub position: i32,
    pub filename: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Dialect {
    #[serde(default = "default_encoding")]
    pub encoding: String,
    #[serde(default)]
    pub delimiter: Option<String>,
    #[serde(default = "default_quote")]
    pub quote_char: String,
    #[serde(default)]
    pub escape_char: Option<String>,
    #[serde(default = "default_one")]
    pub header_start_row: usize,
    #[serde(default = "default_true")]
    pub skip_empty_rows: bool,
    #[serde(default = "default_true")]
    pub trim_headers: bool,
}

fn default_encoding() -> String {
    "utf-8".into()
}
fn default_quote() -> String {
    "\"".into()
}
fn default_one() -> usize {
    1
}
fn default_true() -> bool {
    true
}

impl Dialect {
    pub fn from_value(value: &Value) -> Result<Self, String> {
        if value.is_null() || value.as_object().is_some_and(|m| m.is_empty()) {
            return Ok(Self {
                encoding: default_encoding(),
                delimiter: None,
                quote_char: default_quote(),
                escape_char: None,
                header_start_row: 1,
                skip_empty_rows: true,
                trim_headers: true,
            });
        }
        let d: Dialect =
            serde_json::from_value(value.clone()).map_err(|e| format!("invalid dialect: {e}"))?;
        if d.header_start_row == 0 {
            return Err("dialect.header_start_row must be >= 1".into());
        }
        if d.quote_char.chars().count() != 1 {
            return Err("dialect.quote_char must be one character".into());
        }
        if d.escape_char
            .as_deref()
            .is_some_and(|s| s.chars().count() != 1 || s.is_empty())
        {
            return Err("dialect.escape_char must be one character".into());
        }
        if d.delimiter
            .as_deref()
            .is_some_and(|s| s.chars().count() != 1 || s.is_empty())
        {
            return Err("dialect.delimiter must be one character".into());
        }
        Ok(d)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    #[default]
    String,
    Number,
    Integer,
    Boolean,
    Date,
    Datetime,
    Json,
    StringArray,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Constraints {
    #[serde(default, rename = "enum")]
    pub enum_values: Option<Vec<Value>>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub unique: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transform {
    Trim,
    Split {
        delimiter: String,
        #[serde(default)]
        escape: Option<String>,
        #[serde(default = "default_true")]
        trim_items: bool,
        #[serde(default = "default_true")]
        drop_empty: bool,
    },
    JsonParse,
    Constant {
        value: Value,
    },
    ValueMap {
        map: BTreeMap<String, Value>,
        #[serde(default = "default_keep")]
        on_unmapped: String,
        #[serde(default)]
        default: Option<Value>,
    },
    FillMerged {
        #[serde(default = "default_down")]
        direction: String,
    },
}

fn default_keep() -> String {
    "keep".into()
}
fn default_down() -> String {
    "down".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TransformInput {
    One(Transform),
    Many(Vec<Transform>),
}
impl Default for TransformInput {
    fn default() -> Self {
        TransformInput::Many(Vec::new())
    }
}

impl TransformInput {
    pub fn list(&self) -> Vec<Transform> {
        match self {
            TransformInput::One(t) => vec![t.clone()],
            TransformInput::Many(v) => v.clone(),
        }
    }
    pub fn is_empty(&self) -> bool {
        match self {
            TransformInput::One(_) => false,
            TransformInput::Many(v) => v.is_empty(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    #[serde(default)]
    pub source_index: usize,
    #[serde(default)]
    pub source_name: String,
    pub target: String,
    #[serde(rename = "type", default)]
    pub field_type: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default = "default_missing")]
    pub missing_values: Vec<String>,
    #[serde(default)]
    pub transform: TransformInput,
    #[serde(default)]
    pub constraints: Constraints,
}
fn default_missing() -> Vec<String> {
    vec!["".into()]
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ForeignRef {
    pub filename: String,
    pub resource_key: String,
    pub fields: Vec<String>,
    #[serde(default = "default_scope")]
    pub scope: String,
}
fn default_scope() -> String {
    "run".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForeignKey {
    pub fields: Vec<String>,
    pub reference: ForeignRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub primary_key: Option<Vec<String>>,
    #[serde(default)]
    pub unique_keys: Vec<Vec<String>>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    #[serde(default = "default_version")]
    pub version: i32,
    #[serde(default)]
    pub constants: BTreeMap<String, Value>,
    #[serde(default)]
    pub qualifiers: BTreeMap<String, Value>,
    #[serde(default)]
    pub evidence: BTreeMap<String, Value>,
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
}
fn default_version() -> i32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceConfig {
    pub filename: String,
    pub format: String,
    pub resource_key: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default = "default_one_i32")]
    pub header_rows: i32,
    #[serde(default)]
    pub dialect: Value,
    #[serde(default)]
    pub schema: Value,
    #[serde(default)]
    pub mapping: Value,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub sheet_index: Option<i32>,
    #[serde(default)]
    pub sheet_state: Option<String>,
    #[serde(default)]
    pub file_position: Option<i32>,
}
fn default_one_i32() -> i32 {
    1
}

impl ResourceConfig {
    pub fn dialect(&self) -> Result<Dialect, String> {
        Dialect::from_value(&self.dialect)
    }
    pub fn schema(&self) -> Result<Schema, String> {
        if self.schema.is_null() || self.schema.as_object().is_some_and(|m| m.is_empty()) {
            return Ok(Schema::default());
        }
        serde_json::from_value(self.schema.clone()).map_err(|e| format!("invalid schema: {e}"))
    }
    pub fn mapping(&self) -> Result<Mapping, String> {
        if self.mapping.is_null() || self.mapping.as_object().is_some_and(|m| m.is_empty()) {
            return Ok(Mapping {
                version: 1,
                ..Default::default()
            });
        }
        serde_json::from_value(self.mapping.clone()).map_err(|e| format!("invalid mapping: {e}"))
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredResource {
    pub resource_key: String,
    pub source_path: Option<String>,
    pub sheet_name: Option<String>,
    pub sheet_index: Option<i32>,
    pub sheet_state: Option<String>,
    pub role: Option<Role>,
    pub ignored: bool,
    pub header_rows: i32,
    pub dialect: Value,
    pub schema: Value,
    pub mapping: Value,
    pub row_count: Option<i64>,
    pub header_guess: Value,
    pub sample: Value,
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub format: String,
    pub resources: Vec<DiscoveredResource>,
    pub issues: Vec<Issue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanonicalRecord {
    pub role: Role,
    pub row_number: i64,
    pub record_key: String,
    pub content_sha256: String,
    pub record: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_matches: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecordStats {
    pub rows_read: usize,
    pub records: usize,
    pub errors: usize,
}

#[derive(Debug, Clone)]
pub struct ValidatedResource {
    pub filename: String,
    pub file_position: i32,
    pub resource_key: String,
    pub role: Option<Role>,
    pub ignored: bool,
    pub row_count: usize,
    pub records: Vec<CanonicalRecord>,
    pub stats: RecordStats,
}

#[derive(Debug, Clone, Default)]
pub struct RunValidation {
    pub issues: Vec<Issue>,
    pub resources: Vec<ValidatedResource>,
    pub rows_read: usize,
    pub bytes_read: usize,
    /// True when configured preview limits were exceeded (HTTP 422).
    pub limit_exceeded: bool,
    /// Detail string for the preview limit failure.
    pub limit_detail: Option<String>,
}
