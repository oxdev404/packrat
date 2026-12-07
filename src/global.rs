use serde::{Deserialize, Deserializer};
use std::{collections::BTreeMap, fs, sync::Mutex, time::SystemTime};

static GLOBAL_CACHE: Mutex<Option<(SystemTime, GlobalConfig)>> = Mutex::new(None);

pub fn deserialize_dll_overrides<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    let map = BTreeMap::<String, String>::deserialize(deserializer)?;
    Ok(map
        .into_iter()
        .map(|(k, v)| {
            let normalized = match v.as_str() {
                "n" | "b" | "d" | "n,b" => v,
                _ => "n,b".to_string(),
            };
            (k, normalized)
        })
        .collect())
}

fn deserialize_default_proton() -> String {
    "GE-Proton".to_string()
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    pub no_network: bool,
    pub tor_proxy: bool,
    #[serde(default = "deserialize_default_proton")]
    pub proton: String,
    #[serde(rename = "env")]
    pub env_vars: BTreeMap<String, String>,
    #[serde(rename = "dll_overrides", deserialize_with = "deserialize_dll_overrides")]
    pub dll_overrides: BTreeMap<String, String>,
}

impl GlobalConfig {
    pub fn load() -> Self {
        let path = dirs::config_dir()
            .map(|d| d.join("Packrat/_global.toml"))
            .unwrap();

        let mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Some(mtime) = mtime {
            if let Ok(cache) = GLOBAL_CACHE.lock() {
                if let Some((cached_mtime, ref cfg)) = *cache {
                    if cached_mtime == mtime {
                        return cfg.clone();
                    }
                }
            }
        }

        let cfg = if path.is_file() && path.extension().is_some_and(|ext| ext == "toml") {
            let contents = fs::read_to_string(&path).unwrap_or_default();
            toml::from_str::<GlobalConfig>(&contents).unwrap_or_default()
        } else {
            GlobalConfig::default()
        };

        if let Some(mtime) = mtime {
            if let Ok(mut cache) = GLOBAL_CACHE.lock() {
                *cache = Some((mtime, cfg.clone()));
            }
        }

        cfg
    }
}

pub fn default_no_network() -> bool { GlobalConfig::load().no_network }
pub fn default_tor_proxy() -> bool { GlobalConfig::load().tor_proxy }
pub fn default_proton() -> String { GlobalConfig::load().proton }
pub fn default_inherit_global_env() -> bool { true }
pub fn default_inherit_global_dll_overrides() -> bool { true }
