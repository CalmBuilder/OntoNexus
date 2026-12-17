//! Deterministic structured dataset import parser, mapping and validation.
//!
//! This module has no dependency on store/reason/extract crates: it is pure table /
//! schema / canonical-record machinery used by the server preview/commit pipeline.

pub mod canonical;
pub mod discovery;
pub mod limits;
pub mod model;
pub mod parser;
pub mod schema;
pub mod validate;

pub use canonical::{canonical_json, canonical_sha256, normalize_entity_name, value_sha256};
pub use discovery::discover_file;
pub use limits::*;
pub use model::*;
pub use parser::detect_format;
pub use schema::{auto_schema, target_for_header, target_specs};
pub use validate::{validate_run, validate_run_with_foreign_lookups, ForeignKeyLookups};
