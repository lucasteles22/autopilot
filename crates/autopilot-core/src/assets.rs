//! Prompts e rubricas versionados junto com o binário.
use crate::{Res, Stop};
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const ORCHESTRATOR: &str = include_str!("../../../harnesses/claude/orchestrator.md");
pub const CLAUDE_ENTRY: &str = include_str!("../../../harnesses/claude/autopilot.md");
pub const CODEX_SKILL: &str = include_str!("../../../harnesses/codex/SKILL.md");
pub const CODEX_AGENT: &str = include_str!("../../../harnesses/codex/agents/openai.yaml");
pub const ENTRY_GUIDE: &str = include_str!("../../../refs/autopilot-entry.md");
pub const REGRESSION: &str = include_str!("../../../refs/regression-validation.md");

/// Diretório alternativo de rubricas, para experimentar sem recompilar.
pub fn refs_override() -> Option<PathBuf> {
    std::env::var_os("AUTOPILOT_REFS").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Texto de `autopilot-<nome>.md`. Vazio ou ausente é erro do laço.
pub fn rubric(name: &str) -> Res<String> {
    let text = match refs_override() {
        Some(dir) => {
            let path = dir.join(format!("autopilot-{name}.md"));
            std::fs::read_to_string(&path).map_err(|e| Stop::new(format!("{}: {e}", path.display())))?
        }
        None => match name {
            "critic" => include_str!("../../../refs/autopilot-critic.md"),
            "policy" => include_str!("../../../refs/autopilot-policy.md"),
            "reviewer" => include_str!("../../../refs/autopilot-reviewer.md"),
            _ => "",
        }
        .to_string(),
    };
    if text.trim().is_empty() {
        return Err(Stop::new(format!("Rubrica vazia: {name}")));
    }
    Ok(text)
}
