use crate::error::ModuleError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

/// Input descriptor for dependency, conflict, and file-collision resolution (F-32).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleNode {
    pub id: String,
    pub dependencies: Vec<String>,
    pub conflicts: Vec<String>,
    pub enabled: bool,
    /// Relative paths under `system/` (e.g., `etc/hosts`, `bin/busybox`).
    pub system_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Unvisited,
    Visiting,
    Visited,
}

/// Validates dependencies, cycles, explicit conflicts, and file-level `system/` collisions
/// across all enabled modules. Returns enabled module IDs in topological dependency order.
pub fn resolve_modules(modules: &[ModuleNode]) -> Result<Vec<String>, ModuleError> {
    let mut by_id: BTreeMap<&str, &ModuleNode> = BTreeMap::new();
    for m in modules {
        if by_id.insert(m.id.as_str(), m).is_some() {
            return Err(ModuleError::DependencyOrCollision(format!(
                "duplicate module id '{}' in profile",
                m.id
            )));
        }
    }

    let enabled_ids: BTreeSet<&str> = modules
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.id.as_str())
        .collect();

    // 1. Check missing dependencies and explicit conflicts among enabled modules.
    for &id in &enabled_ids {
        let node = by_id[id];
        for dep in &node.dependencies {
            if dep == id {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "module '{id}' cannot depend on itself"
                )));
            }
            if !enabled_ids.contains(dep.as_str()) {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "module '{id}' requires missing or disabled dependency '{dep}'"
                )));
            }
        }
        for conflict in &node.conflicts {
            if conflict == id {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "module '{id}' lists itself in conflicts"
                )));
            }
            if enabled_ids.contains(conflict.as_str()) {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "module '{id}' conflicts with enabled module '{conflict}'"
                )));
            }
        }
    }

    // 2. File-level `system/` collision detection across enabled modules.
    let mut file_owners: HashMap<&PathBuf, &str> = HashMap::new();
    for &id in &enabled_ids {
        let node = by_id[id];
        for rel_path in &node.system_files {
            if let Some(&owner) = file_owners.get(rel_path) {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "system/ file collision on '{}': claimed by both '{}' and '{}'",
                    rel_path.display(),
                    owner,
                    id
                )));
            }
            file_owners.insert(rel_path, id);
        }
    }

    // 3. Cycle detection & deterministic topological sort (dependencies before dependents).
    let mut state: BTreeMap<&str, VisitState> = enabled_ids
        .iter()
        .map(|&id| (id, VisitState::Unvisited))
        .collect();
    let mut order = Vec::with_capacity(enabled_ids.len());

    for &id in &enabled_ids {
        if state[id] == VisitState::Unvisited {
            dfs_visit(id, &by_id, &mut state, &mut order)?;
        }
    }

    Ok(order)
}

fn dfs_visit<'a>(
    id: &'a str,
    by_id: &BTreeMap<&'a str, &'a ModuleNode>,
    state: &mut BTreeMap<&'a str, VisitState>,
    order: &mut Vec<String>,
) -> Result<(), ModuleError> {
    state.insert(id, VisitState::Visiting);
    let node = by_id[id];
    let mut deps: Vec<&str> = node.dependencies.iter().map(|s| s.as_str()).collect();
    deps.sort_unstable();

    for dep in deps {
        match state.get(dep).copied() {
            Some(VisitState::Visiting) => {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "dependency cycle detected involving '{id}' -> '{dep}'"
                )));
            }
            Some(VisitState::Unvisited) => {
                dfs_visit(dep, by_id, state, order)?;
            }
            Some(VisitState::Visited) => {}
            None => {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "module '{id}' requires missing dependency '{dep}'"
                )));
            }
        }
    }

    state.insert(id, VisitState::Visited);
    order.push(id.to_string());
    Ok(())
}
