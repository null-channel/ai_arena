use super::{state::AppState, toolbench::catalog};
use crate::agent_config::AIAgentConfig;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) type Agents = BTreeMap<String, AIAgentConfig>;

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Library {
    agents: Agents,
}

pub(super) fn path() -> PathBuf {
    std::env::var_os("ARENA_AGENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::config_dir()
                .unwrap_or_else(|| PathBuf::from(".config"))
                .join("ai_arena/agents.toml")
        })
}

fn decode(result: io::Result<String>) -> io::Result<Library> {
    match result {
        Ok(data) => toml::from_str(&data).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Library::default()),
        Err(e) => Err(e),
    }
}

pub(super) struct AgentChoices {
    pub keys: Vec<String>,
    pub models: Vec<String>,
    pub agents: Agents,
    pub errors: Vec<String>,
}

impl AppState {
    pub(super) async fn agent_choices(&self) -> AgentChoices {
        let model_path = catalog::path();
        let (models, file) = tokio::join!(
            catalog::list_ordered(&model_path),
            tokio::fs::read_to_string(&self.agents_path)
        );
        let mut errors = Vec::new();
        let models = models.unwrap_or_else(|e| {
            errors.push(format!("Could not read model catalog: {e}"));
            Vec::new()
        });
        let agents = decode(file)
            .unwrap_or_else(|e| {
                errors.push(format!("Could not read saved agents: {e}"));
                Library::default()
            })
            .agents;
        AgentChoices {
            keys: self.secrets.lock().await.key_names(),
            models,
            agents,
            errors,
        }
    }
}

pub(super) async fn create(path: PathBuf, name: String, config: AIAgentConfig) -> io::Result<()> {
    tokio::task::spawn_blocking(move || {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_added_extension("lock"))?;
        lock.lock()?;
        let mut library = decode(fs::read_to_string(&path))?;
        if library
            .agents
            .keys()
            .any(|key| key.eq_ignore_ascii_case(&name))
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "An agent with this name already exists.",
            ));
        }
        library.agents.insert(name, config);
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(
            toml::to_string_pretty(&library)
                .map_err(io::Error::other)?
                .as_bytes(),
        )?;
        temp.persist(path)?;
        Ok(())
    })
    .await
    .map_err(io::Error::other)?
}
