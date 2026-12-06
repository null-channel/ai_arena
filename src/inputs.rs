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
