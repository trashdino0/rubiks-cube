//! Default per-user directory and file names for on-disk caches.
//!
//! Both the CLI and the app share [`default_data_dir`]. Set
//! `RUBIKS_CUBE_DATA_DIR` to relocate the pruning-table cache and the app's
//! saved-session history (useful for tests and throwaway demos).

use std::path::PathBuf;

/// Per-user directory for caches and saved data.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUBIKS_CUBE_DATA_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("APPDATA") {
        return PathBuf::from(dir).join("rubiks-cube-solver");
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("rubiks-cube-solver");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("rubiks-cube-solver");
    }
    std::env::temp_dir().join("rubiks-cube-solver")
}

/// Path of the serialized pruning-table cache file.
pub fn pruning_cache_path() -> PathBuf {
    default_data_dir().join("pruning-tables.bin")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_path_lives_in_the_data_directory() {
        let data_dir = default_data_dir();
        assert_eq!(pruning_cache_path(), data_dir.join("pruning-tables.bin"));
    }
}
