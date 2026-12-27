//! Release data shared by language-server and formatter defaults. The host
//! selects a refreshed catalog; the engine always has an offline snapshot.

mod manifest;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::Setting;

pub const BUNDLED: &str = include_str!("../../kawoosh/tools/manifest.json");

#[derive(Clone, Debug)]
pub struct Catalog {
    pub release: String,
    pub servers: Vec<Setting>,
    pub formatters: Vec<(String, Setting)>,
}

fn setting(value: &serde_json::Value) -> Result<Setting, String> {
    use serde_json::Value;
    Ok(match value {
        Value::Bool(v) => Setting::Bool(*v),
        Value::Number(v) => match v.as_i64() {
            Some(v) => Setting::Int(v),
            None => Setting::Float(v.as_f64().ok_or("invalid number")?),
        },
        Value::String(v) => Setting::Str(v.clone()),
        Value::Array(v) => Setting::List(v.iter().map(setting).collect::<Result<_, _>>()?),
        Value::Object(v) => Setting::Table(
            v.iter()
                .map(|(k, v)| Ok((k.clone(), setting(v)?)))
                .collect::<Result<BTreeMap<_, _>, String>>()?,
        ),
        Value::Null => return Err("catalog values cannot be null".into()),
    })
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, String> {
        let data = manifest::parse(text)?;
        let servers = data.servers.iter().map(setting).collect::<Result<_, _>>()?;
        let formatters = data
            .formatters
            .iter()
            .map(|row| {
                let name = row["name"]
                    .as_str()
                    .ok_or("missing formatter name")?
                    .to_owned();
                let mut definition = setting(row)?;
                definition.remove("name");
                Ok((name, definition))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            release: data.release,
            servers,
            formatters,
        })
    }

    pub fn bundled() -> &'static Self {
        static CATALOG: OnceLock<Catalog> = OnceLock::new();
        CATALOG.get_or_init(|| Self::parse(BUNDLED).expect("bundled tool catalog is valid"))
    }

    pub fn apply_formatters(&self, defaults: &mut Setting) {
        for (name, definition) in &self.formatters {
            defaults.set(&format!("format.{name}"), definition.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_recipes_are_valid_and_duplicate_or_future_schemas_are_rejected() {
        let catalog = Catalog::parse(BUNDLED).unwrap();
        assert!(catalog.servers.len() >= 54 && catalog.formatters.len() >= 10);
        let mut value: serde_json::Value = serde_json::from_str(BUNDLED).unwrap();
        value["schema"] = 2.into();
        assert!(
            Catalog::parse(&value.to_string())
                .unwrap_err()
                .contains("schema")
        );
        value["schema"] = 1.into();
        let row = value["servers"][0].clone();
        value["servers"].as_array_mut().unwrap().push(row);
        assert!(
            Catalog::parse(&value.to_string())
                .unwrap_err()
                .contains("duplicate")
        );
    }
}
