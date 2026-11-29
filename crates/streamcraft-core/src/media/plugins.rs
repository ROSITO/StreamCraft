//! Declarative plugins: TOML/JSON rule files mapping URL patterns to a media kind
//! (or "ignore"). No third-party code is ever executed.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::Deserialize;

use super::models::MediaClassification;

pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginHint {
    Kind(MediaClassification),
    Ignore,
}

#[derive(Deserialize)]
struct RawPlugin {
    name: String,
    api_version: u32,
    #[serde(default)]
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    pattern: String,
    /// "substring" (default) or "regex".
    #[serde(rename = "match", default)]
    mode: Option<String>,
    /// "hls" | "dash" | "progressive" | "ignore".
    kind: String,
}

enum Matcher {
    Substring(String),
    Regex(Regex),
}

struct Rule {
    matcher: Matcher,
    hint: PluginHint,
}

pub struct Plugin {
    pub name: String,
    rules: Vec<Rule>,
}

#[derive(Default)]
pub struct PluginManager {
    pub plugins: Vec<Plugin>,
    /// `(file, reason)` for every plugin skipped.
    pub errors: Vec<(String, String)>,
}

impl Plugin {
    pub fn parse(text: &str, is_json: bool) -> Result<Plugin, String> {
        let raw: RawPlugin = if is_json {
            serde_json::from_str(text).map_err(|e| e.to_string())?
        } else {
            toml::from_str(text).map_err(|e| e.to_string())?
        };
        if raw.api_version != API_VERSION {
            return Err(format!(
                "unsupported api_version {} (expected {API_VERSION})",
                raw.api_version
            ));
        }
        if raw.name.trim().is_empty() {
            return Err("empty name".into());
        }
        let mut rules = Vec::new();
        for r in raw.rules {
            let hint = match r.kind.as_str() {
                "hls" => PluginHint::Kind(MediaClassification::Hls),
                "dash" => PluginHint::Kind(MediaClassification::Dash),
                "progressive" => PluginHint::Kind(MediaClassification::Progressive),
                "ignore" => PluginHint::Ignore,
                k => return Err(format!("unknown kind '{k}'")),
            };
            let matcher = match r.mode.as_deref().unwrap_or("substring") {
                "substring" => Matcher::Substring(r.pattern),
                "regex" => Matcher::Regex(
                    Regex::new(&r.pattern).map_err(|e| format!("invalid regex '{}': {e}", r.pattern))?,
                ),
                m => return Err(format!("unknown match mode '{m}'")),
            };
            rules.push(Rule { matcher, hint });
        }
        Ok(Plugin { name: raw.name, rules })
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }
}

pub fn plugins_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("StreamCraft")
        .join("plugins")
}

impl PluginManager {
    /// Load every `*.toml` / `*.json` in `dir`; bad files are skipped with a warning.
    pub fn load_dir(dir: &Path) -> Self {
        let mut m = PluginManager::default();
        let Ok(rd) = std::fs::read_dir(dir) else { return m };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let is_json = match path.extension().and_then(|e| e.to_str()) {
                Some("toml") => false,
                Some("json") => true,
                _ => continue,
            };
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // Hidden files (macOS `._foo.toml` AppleDouble, editor swap files) are not plugins.
            if file.starts_with('.') {
                continue;
            }
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| Plugin::parse(&t, is_json))
            {
                Ok(p) => m.plugins.push(p),
                Err(e) => {
                    tracing::warn!("plugin {file} skipped: {e}");
                    m.errors.push((file, e));
                }
            }
        }
        m
    }

    /// `Ignore` rules are checked before kind rules; first match wins.
    pub fn hint(&self, url: &str) -> Option<PluginHint> {
        let hit = |want_ignore: bool| {
            self.plugins.iter().flat_map(|p| &p.rules).find(|r| {
                (r.hint == PluginHint::Ignore) == want_ignore
                    && match &r.matcher {
                        Matcher::Substring(s) => url.contains(s.as_str()),
                        Matcher::Regex(re) => re.is_match(url),
                    }
            })
        };
        hit(true).or_else(|| hit(false)).map(|r| r.hint)
    }
}

/// Process-wide manager, loaded once from `plugins_dir()`.
// ponytail: loaded once per process; restart to pick up new plugins.
pub fn global() -> &'static PluginManager {
    static G: OnceLock<PluginManager> = OnceLock::new();
    G.get_or_init(|| PluginManager::load_dir(&plugins_dir()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::detector::MediaDetector;
    use crate::media::heuristics::MediaURLHeuristics;
    use url::Url;

    fn example() -> PluginManager {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugins");
        PluginManager::load_dir(&dir)
    }

    #[test]
    fn example_plugin_detects_what_core_ignores() {
        let m = example();
        assert!(m.errors.is_empty(), "{:?}", m.errors);
        let u = Url::parse("https://host.example/__streamcraft_media__/abc").unwrap();
        assert!(!MediaURLHeuristics::looks_like_media_core(&u, None));
        assert_eq!(MediaDetector::classify(&u, None), MediaClassification::Unknown);
        assert!(MediaURLHeuristics::looks_like_media_with(&m, &u, None));
        assert_eq!(MediaDetector::classify_with(&m, &u, None), MediaClassification::Hls);
        let d = Url::parse("https://cdn.example.org/dash/deadbeef/manifest").unwrap();
        assert_eq!(MediaDetector::classify_with(&m, &d, None), MediaClassification::Dash);
    }

    #[test]
    fn ignore_rule_beats_core() {
        let m = example();
        let u = Url::parse("https://x.example/ads/preroll/a.m3u8").unwrap();
        assert!(MediaURLHeuristics::looks_like_media_core(&u, None));
        assert!(!MediaURLHeuristics::looks_like_media_with(&m, &u, None));
    }

    #[test]
    fn invalid_plugins_rejected() {
        let bad_ver = "name=\"a\"\napi_version=2\n";
        assert!(Plugin::parse(bad_ver, false).err().unwrap().contains("api_version"));
        let bad_re = "name=\"a\"\napi_version=1\n[[rules]]\nmatch=\"regex\"\npattern=\"(\"\nkind=\"hls\"\n";
        assert!(Plugin::parse(bad_re, false).err().unwrap().contains("regex"));
        let ok_json = r#"{"name":"j","api_version":1,"rules":[{"pattern":"x","kind":"ignore"}]}"#;
        assert_eq!(Plugin::parse(ok_json, true).ok().unwrap().rule_count(), 1);
    }

    #[test]
    fn bad_files_skipped_with_error() {
        let dir = std::env::temp_dir().join(format!("sc_plugins_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.toml"), "name=\"b\"\napi_version=9\n").unwrap();
        std::fs::write(dir.join("good.toml"), "name=\"g\"\napi_version=1\n").unwrap();
        let m = PluginManager::load_dir(&dir);
        assert_eq!((m.plugins.len(), m.errors.len()), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
