//! Filesystem primitives for Neruvik projects.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A project rooted at an existing directory.
#[derive(Debug)]
pub struct Project {
    root: PathBuf,
}

impl Project {
    /// Open a directory and initialize the project-local scratch directory.
    ///
    /// # Errors
    ///
    /// Fails when the path is not a directory, when `.kern` or `.kern/scratches` exists
    /// but is not a real directory, or when they cannot be created.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let root = path.as_ref().canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "project is not a directory",
            ));
        }
        let config = root.join(".kern");
        for directory in [config.clone(), config.join("scratches")] {
            match fs::symlink_metadata(&directory) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(io::Error::other(
                        "Neruvik requires a real configuration directory",
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match fs::create_dir(&directory) {
                        Ok(()) => {}
                        Err(error)
                            if error.kind() == io::ErrorKind::AlreadyExists
                                && fs::symlink_metadata(&directory)?.is_dir() => {}
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// List matching paths, without following symlinks or indexing generated directories.
    ///
    /// # Errors
    ///
    /// Fails when a directory of the project cannot be read.
    pub fn find_files(&self, query: &str) -> io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut directories = vec![self.root.clone()];
        let query = query.to_lowercase();
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let path = entry.path();
                if kind.is_dir() {
                    if !matches!(
                        entry.file_name().to_str(),
                        Some(".git" | "target" | "node_modules" | "vendor" | ".kern")
                    ) {
                        directories.push(path);
                    }
                } else if kind.is_file() {
                    let relative = path.strip_prefix(&self.root).map_err(io::Error::other)?;
                    if relative.to_string_lossy().to_lowercase().contains(&query) {
                        files.push(relative.to_path_buf());
                    }
                }
            }
        }
        files.sort();
        Ok(files)
    }

    /// Write a named scratch without allowing path traversal.
    ///
    /// # Errors
    ///
    /// Fails for a name that is empty or leaves the scratch directory, or when writing fails.
    pub fn save_scratch(&self, name: &str, content: &str) -> io::Result<()> {
        let path = self.scratch_path(name)?;
        if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
            return Err(io::Error::other("Scratch must be a regular file"));
        }
        fs::write(path, content)
    }

    /// The path of a scratch, refusing names that could leave the scratch directory.
    fn scratch_path(&self, name: &str) -> io::Result<PathBuf> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid scratch name",
            ));
        }
        Ok(self.root.join(".kern").join("scratches").join(name))
    }

    /// Create a scratch without replacing an existing file.
    ///
    /// # Errors
    ///
    /// Fails for an invalid name, when the file already exists, or when creating it fails.
    pub fn create_scratch(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.scratch_path(name)?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_search_and_scratch_storage() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("kern-test-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("src"))?;
        fs::write(root.join("src/main.rs"), "fn main() {}")?;
        let project = Project::open(&root)?;
        project.save_scratch("notes.rs", "let x = 1;")?;
        assert_eq!(
            project.find_files("MAIN")?,
            vec![PathBuf::from("src/main.rs")]
        );
        assert_eq!(
            fs::read_to_string(root.join(".kern/scratches/notes.rs"))?,
            "let x = 1;"
        );
        assert!(project.save_scratch("../escape", "bad").is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
