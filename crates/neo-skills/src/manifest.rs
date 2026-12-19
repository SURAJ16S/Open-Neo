//! Skill manifest format (master plan §22): one TOML file per skill folder, read by the
//! permission system, the router and the UI alike.

use std::path::{Path, PathBuf};

use neo_core::Tier;
use serde::Deserialize;
use serde_json::Value;

use crate::ToolSpec;

#[derive(Debug, Clone, Deserialize)]
pub struct SkillManifest {
    pub skill: SkillInfo,
    #[serde(default, rename = "tool")]
    pub tools: Vec<ManifestTool>,
    #[serde(default)]
    pub permissions: Permissions,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManifestTool {
    pub name: String,
    pub description: String,
    pub tier: Tier,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub undoable: bool,
    /// Path to a JSON schema file, relative to the manifest.
    pub schema: Option<String>,
    #[serde(default)]
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub fs_read: Vec<String>,
    #[serde(default)]
    pub fs_write: Vec<String>,
    #[serde(default)]
    pub network: bool,
}

impl SkillManifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let m: SkillManifest = toml::from_str(text).map_err(|e| e.to_string())?;
        for t in &m.tools {
            if !t.name.starts_with(&format!("{}.", m.skill.name)) {
                return Err(format!(
                    "tool `{}` must be namespaced as `{}.<name>`",
                    t.name, m.skill.name
                ));
            }
        }
        Ok(m)
    }

    /// Load a manifest and resolve its schema files into [`ToolSpec`]s.
    pub fn load(path: &Path) -> Result<(Self, Vec<ToolSpec>), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let m = Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir: PathBuf = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut specs = Vec::new();
        for t in &m.tools {
            let schema = match &t.schema {
                Some(rel) => {
                    let p = dir.join(rel);
                    let s =
                        std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?
                }
                None => serde_json::json!({"type": "object", "properties": {}}),
            };
            specs.push(m.spec_for(t, schema));
        }
        Ok((m, specs))
    }

    fn spec_for(&self, t: &ManifestTool, schema: Value) -> ToolSpec {
        let mut examples = t.examples.clone();
        examples.extend(self.skill.examples.iter().cloned());
        ToolSpec {
            name: t.name.clone(),
            description: t.description.clone(),
            tier: t.tier,
            timeout_ms: t.timeout_ms.unwrap_or(10_000),
            undoable: t.undoable,
            schema,
            examples,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &str = r#"
        [skill]
        name = "files"
        version = "0.1.0"
        description = "Find, open, move and organize files"
        examples = ["find my latest PDF about taxes"]

        [[tool]]
        name = "files.search"
        description = "Search indexed folders by name"
        tier = 1
        timeout_ms = 5000
        schema = "schemas/search.json"

        [[tool]]
        name = "files.move"
        description = "Move files; reversible"
        tier = 3
        undoable = true

        [permissions]
        fs_read = ["~/Documents"]
        network = false
    "#;

    #[test]
    fn parses_plan_example() {
        let m = SkillManifest::parse(FILES).unwrap();
        assert_eq!(m.tools.len(), 2);
        assert_eq!(m.tools[1].tier, Tier::Destructive);
        assert!(m.tools[1].undoable);
        assert_eq!(m.permissions.fs_read, vec!["~/Documents"]);
    }

    #[test]
    fn rejects_bad_tier_and_namespace() {
        assert!(SkillManifest::parse(&FILES.replace("tier = 3", "tier = 7")).is_err());
        assert!(
            SkillManifest::parse(&FILES.replace("\"files.move\"", "\"rm\""))
                .unwrap_err()
                .contains("namespaced")
        );
    }

    #[test]
    fn load_resolves_schema_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("schemas")).unwrap();
        std::fs::write(
            dir.path().join("schemas/search.json"),
            r#"{"type":"object","required":["query"]}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("manifest.toml"), FILES).unwrap();
        let (_, specs) = SkillManifest::load(&dir.path().join("manifest.toml")).unwrap();
        assert_eq!(specs[0].schema["required"][0], "query");
        assert_eq!(specs[0].timeout_ms, 5000);
        assert_eq!(specs[1].schema["type"], "object");
        assert!(specs[0].examples.iter().any(|e| e.contains("taxes")));
    }
}
