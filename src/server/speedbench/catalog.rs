use super::Task;
use crate::inputs::{Origin, no_tests, origin_dirs, sorted_entries};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(in crate::server) struct Catalog {
    pub tasks: Vec<Task>,
    pub groups: BTreeMap<String, Vec<usize>>,
}

impl Catalog {
    /// Reads every `*.json` task array in `generated/` and then `human/` under
    /// `dir`, files in name order and tasks in file order.
    pub(super) async fn load(dir: &Path) -> Result<Self, String> {
        let mut tasks: Vec<Task> = Vec::new();
        let mut files: HashMap<String, PathBuf> = HashMap::new();
        for (origin, folder) in origin_dirs(dir) {
            let paths = sorted_entries(&folder)
                .await
                .map_err(|e| format!("SpeedBench tasks {}: {e}", folder.display()))?;
            for path in paths
                .into_iter()
                .filter(|p| p.extension().is_some_and(|ext| ext == "json") && p.is_file())
            {
                let context =
                    |error: &str| format!("SpeedBench task file {}: {error}", path.display());
                let data = tokio::fs::read(&path)
                    .await
                    .map_err(|e| context(&e.to_string()))?;
                let entries: Vec<Value> =
                    serde_json::from_slice(&data).map_err(|e| context(&e.to_string()))?;
                for (index, entry) in entries.into_iter().enumerate() {
                    if entry.get("origin").is_some() {
                        return Err(context(&format!(
                            "Task {} sets an origin. Remove it: the folder (generated/ or human/) sets the origin.",
                            index + 1
                        )));
                    }
                    let mut task: Task =
                        serde_json::from_value(entry).map_err(|e| context(&e.to_string()))?;
                    if task.id.trim().is_empty()
                        || task.title.trim().is_empty()
                        || task.prompt.trim().is_empty()
                    {
                        return Err(context(&format!(
                            "Task {} needs an id, title and prompt.",
                            index + 1
                        )));
                    }
                    if let Some(first) = files.insert(task.id.clone(), path.clone()) {
                        return Err(format!(
                            "Duplicate SpeedBench task ID '{}' in {} and {}.",
                            task.id,
                            first.display(),
                            path.display()
                        ));
                    }
                    for group in &mut task.groups {
                        *group = group.trim().to_owned();
                        if group.is_empty() {
                            return Err(context(&format!(
                                "Empty group name on task '{}'.",
                                task.id
                            )));
                        }
                        if Origin::parse(group).is_some() {
                            return Err(context(&format!(
                                "Task '{}' lists '{group}' in its groups. Remove it: the folder (generated/ or human/) sets the origin.",
                                task.id
                            )));
                        }
                    }
                    task.groups.sort();
                    task.groups.dedup();
                    task.origin = origin;
                    tasks.push(task);
                }
            }
        }
        if tasks.is_empty() {
            return Err(no_tests("SpeedBench tasks", dir));
        }
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, task) in tasks.iter().enumerate() {
            let origin = task.origin.name().to_owned();
            for group in task.groups.iter().cloned().chain([origin]) {
                groups.entry(group).or_default().push(index);
            }
        }
        Ok(Self { tasks, groups })
    }

    pub fn default_count(&self) -> usize {
        self.groups.get("lite").map_or(self.tasks.len(), Vec::len)
    }

    pub fn select(self, fields: &HashMap<String, String>) -> Result<Vec<Task>, String> {
        let mut selected = vec![fields.contains_key("all_tasks"); self.tasks.len()];
        for group in fields.keys().filter_map(|key| key.strip_prefix("group:")) {
            let members = self
                .groups
                .get(group)
                .ok_or_else(|| format!("Unknown group '{group}'. Refresh the task list."))?;
            for &index in members {
                selected[index] = true;
            }
        }
        let mut ids: HashSet<_> = fields
            .keys()
            .filter_map(|key| key.strip_prefix("task:"))
            .collect();
        let mut tasks = Vec::new();
        for (task, included) in self.tasks.into_iter().zip(selected) {
            if ids.remove(task.id.as_str()) || included {
                tasks.push(task);
            }
        }
        if !ids.is_empty() {
            return Err("Unknown task. Refresh the task list.".into());
        }
        if tasks.is_empty() {
            return Err("Select at least one group or task.".into());
        }
        Ok(tasks)
    }
}
