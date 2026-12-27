//! Shared with xtask so the source updater and the editor accept the same
//! recipes. This module only depends on serde_json.
use serde_json::Value;
use std::collections::HashSet;

pub struct Manifest {
    pub release: String,
    pub servers: Vec<Value>,
    pub formatters: Vec<Value>,
}

pub fn parse(text: &str) -> Result<Manifest, String> {
    if text.len() > 2 * 1024 * 1024 {
        return Err("tool catalog exceeds 2 MiB".into());
    }
    let mut value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if value["schema"].as_u64() != Some(1) {
        return Err("unsupported tool catalog schema".into());
    }
    let release = value["release"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("tool catalog has no release")?
        .to_owned();
    Ok(Manifest {
        release,
        servers: recipes(&mut value, "servers")?,
        formatters: recipes(&mut value, "formatters")?,
    })
}

fn recipes(value: &mut Value, kind: &str) -> Result<Vec<Value>, String> {
    let rows = value
        .get_mut(kind)
        .and_then(Value::as_array_mut)
        .filter(|rows| !rows.is_empty())
        .ok_or_else(|| format!("catalog {kind} must be a nonempty list"))?;
    let mut names = HashSet::new();
    for row in rows.iter() {
        let name = row["name"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            })
            .ok_or_else(|| format!("invalid {kind} recipe name"))?;
        if !names.insert(name) {
            return Err(format!("duplicate {kind} recipe {name}"));
        }
        if row["cmd"].as_str().is_none_or(str::is_empty) {
            return Err(format!("{kind}.{name} has no command"));
        }
        for field in ["args", "languages", "roots", "with"] {
            if let Some(v) = row.get(field)
                && v.as_array()
                    .is_none_or(|a| a.iter().any(|v| !v.is_string()))
            {
                return Err(format!("{kind}.{name}.{field} must be a list of strings"));
            }
        }

        if contains_null(row) {
            return Err(format!("{kind}.{name}: catalog values cannot be null"));
        }
    }
    Ok(std::mem::take(rows))
}

fn contains_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(contains_null),
        Value::Object(items) => items.values().any(contains_null),
        _ => false,
    }
}
