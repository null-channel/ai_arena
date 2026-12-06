use super::Task;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Default)]
pub(in crate::server) struct Catalog {
    pub tasks: Vec<Task>,
    pub groups: BTreeMap<String, Vec<usize>>,
}

impl Catalog {
    pub(super) async fn load(path: &Path) -> Result<Self, String> {
        let context = |error: &str| format!("SpeedBench task file {}: {error}", path.display());
        let data = tokio::fs::read(path)
            .await
            .map_err(|e| context(&e.to_string()))?;
        let mut tasks: Vec<Task> =
            serde_json::from_slice(&data).map_err(|e| context(&e.to_string()))?;
        let mut ids = HashSet::new();
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, task) in tasks.iter_mut().enumerate() {
            if task.id.trim().is_empty()
                || task.title.trim().is_empty()
                || task.prompt.trim().is_empty()
            {
                return Err(context(&format!(
                    "Task {} needs an id, title and prompt.",
                    index + 1
                )));
            }
            if !ids.insert(&task.id) {
                return Err(context(&format!("Duplicate task ID '{}'.", task.id)));
            }
            for group in &mut task.groups {
                *group = group.trim().to_owned();
                if group.is_empty() {
                    return Err(context(&format!("Empty group name on task '{}'.", task.id)));
                }
            }
            task.groups.sort();
            task.groups.dedup();
            for group in &task.groups {
                groups.entry(group.clone()).or_default().push(index);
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
