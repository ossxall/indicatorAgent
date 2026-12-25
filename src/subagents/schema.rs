use anyhow::{Context, Result};
use schemars::JsonSchema;

pub(crate) fn json_schema<T: JsonSchema>() -> Result<String> {
    let schema = schemars::schema_for!(T);
    serde_json::to_string_pretty(&schema).context("could not serialize JSON Schema")
}
