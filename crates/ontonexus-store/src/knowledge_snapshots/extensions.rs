//! Rule formats opt in by an explicit versioned marker. Plain rules never
//! inherit the vocabulary, applicability or actions of an extension.
use super::*;
use ontonexus_reason::rules::BusinessRule;

pub(crate) type Sources<'a> = BTreeSet<(Uuid, &'a str, &'a str, &'a str, &'a str)>;

pub(crate) trait RuleExtension {
    fn prefix(&self) -> &'static str;
    fn verify(&self, value: &Value, rule: &BusinessRule, sources: &Sources<'_>) -> AppResult<()>;
    fn apply(
        &self,
        value: &Value,
        detail: &mut Value,
        finding: &mut Finding,
        at: Option<DateTime<Utc>>,
    ) -> AppResult<()>;
}

pub(super) fn resolve(value: &Value) -> Option<&'static dyn RuleExtension> {
    let text = value.as_str()?;
    let formats: [&'static dyn RuleExtension; 1] = [&crate::virtual_profiles::package::ReviewOnly];
    formats
        .into_iter()
        .find(|format| text.starts_with(format.prefix()))
}

// Historical releases do not contain an explicit dictionary.
pub(super) fn choices<'a>(vocabulary: &'a Value, unit: &str) -> Option<&'a [Value]> {
    static LEGACY: std::sync::LazyLock<Value> =
        std::sync::LazyLock::new(|| json!(["idle", "running", "fault"]));
    let values = if unit == "state_v1" {
        &*LEGACY
    } else {
        &vocabulary[unit]
    };
    values.as_array().map(Vec::as_slice)
}
