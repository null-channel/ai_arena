use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Path, PathBuf},
};

/// The directory benchmark inputs are read from.
///
/// `ARENA_INPUTS_DIR` wins. Otherwise Arena uses the private `test_data`
/// submodule when it is checked out and falls back to the public `examples`.
/// Each is looked up in the working directory first and then in the checkout,
/// so the binary also works when launched from elsewhere.
///
/// Tests always read the public examples, so they pass without the submodule.
pub(crate) fn root() -> PathBuf {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
    if cfg!(test) {
        return checkout.join("examples");
    }
    if let Some(dir) = env::var_os("ARENA_INPUTS_DIR") {
        return dir.into();
    }
    ["test_data", "examples"]
        .into_iter()
        .flat_map(|name| [PathBuf::from(name), checkout.join(name)])
        .find(|dir| populated(dir))
        .unwrap_or_else(|| checkout.join("examples"))
}

/// A submodule that has not been fetched is an empty directory.
fn populated(dir: &Path) -> bool {
    dir.read_dir()
        .is_ok_and(|mut entries| entries.next().is_some())
}

pub(crate) fn path(relative: &str) -> PathBuf {
    root().join(relative)
}

/// A per-tool setting takes precedence over the input root, except in tests.
pub(crate) fn configured(variable: &str, relative: &str) -> PathBuf {
    env::var_os(variable)
        .filter(|_| !cfg!(test))
        .map(PathBuf::from)
        .unwrap_or_else(|| path(relative))
}

/// Where a test came from. The folder a test file sits in decides it, never a
/// field in the file: `generated/` holds tests produced by a tool or a model,
/// `human/` tests a person wrote by hand.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Origin {
    /// Saved results from before origins existed were all generated.
    #[default]
    Generated,
    Human,
}

impl Origin {
    /// In load order.
    pub(crate) const ALL: [Self; 2] = [Self::Generated, Self::Human];

    /// The folder name, also used in forms and on the command line.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Generated => "generated",
            Self::Human => "human",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Generated => "Generated",
            Self::Human => "Human",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|origin| origin.name() == name)
    }
}

/// The origin folders of a benchmark directory, in load order.
pub(crate) fn origin_dirs(dir: &Path) -> [(Origin, PathBuf); 2] {
    Origin::ALL.map(|origin| (origin, dir.join(origin.name())))
}

/// The error for a benchmark directory where neither origin folder has a test.
pub(crate) fn no_tests(what: &str, dir: &Path) -> String {
    format!(
        "No {what} found in {}. It should contain generated/ and/or human/.",
        dir.display()
    )
}

/// The entries of `dir` in name order. A missing directory has none.
pub(crate) async fn sorted_entries(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut paths = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}
