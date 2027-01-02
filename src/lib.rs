//! Filesystem primitives for Neruvik projects.
use neruvik_watch::Exclusions;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A project rooted at an existing directory.
#[derive(Debug)]
pub struct Project {
    root: PathBuf,
    moved_legacy_folder: bool,
}

/// Directories no listing enters: version control, build output, dependencies and
/// Neruvik's own data. Changes in them are not watched either.
pub const HIDDEN_DIRECTORIES: [&str; 6] = [
    ".git",
    "target",
    "node_modules",
    "vendor",
    DATA_DIR,
    LEGACY_DATA_DIR,
];

fn is_hidden_directory(name: &std::ffi::OsStr) -> bool {
    HIDDEN_DIRECTORIES.iter().any(|hidden| name == *hidden)
}

/// What the project tree shows, as [`Project::scan`] found it.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    /// Files in path order, relative to the project root.
    pub files: Vec<PathBuf>,
    /// Files the person left out, which the tree still shows.
    pub excluded_files: Vec<PathBuf>,
    pub directories: Vec<Directory>,
}

/// A directory of the project, relative to its root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    pub path: PathBuf,
    /// Marked by the person as left out: listed, but nothing in it is.
    pub excluded: bool,
    /// The system refused to list it.
    pub unreadable: bool,
}

/// The project-local folder for Neruvik's data.
pub const DATA_DIR: &str = ".neruvik";
/// The same folder under the name it had before the rename.
pub const LEGACY_DATA_DIR: &str = ".kern";

impl Project {
    /// The root of the project that opening `path` would give, and the folder with its data, which
    /// can still have its old name or be missing. Nothing is written.
    ///
    /// # Errors
    ///
    /// Fails when the path is not a directory, or when its data folder is not a real one.
    pub fn look(path: impl AsRef<Path>) -> io::Result<(PathBuf, PathBuf)> {
        let root = real_directory(path.as_ref())?;
        let kind = |path: &Path| match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(metadata.is_dir())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        };
        let (data, legacy) = (root.join(DATA_DIR), root.join(LEGACY_DATA_DIR));
        let folder = match kind(&data)? {
            None if kind(&legacy)? == Some(true) => legacy,
            _ => data,
        };
        for directory in [folder.clone(), folder.join("scratches")] {
            if kind(&directory)? == Some(false) {
                return Err(not_a_folder());
            }
        }
        Ok((root, folder))
    }

    /// Open a directory and initialize the project-local scratch directory.
    ///
    /// # Errors
    ///
    /// A `.kern` folder from before the rename becomes `.neruvik` when there is no
    /// `.neruvik` yet.
    ///
    /// Fails when the path is not a directory, when `.neruvik` or `.neruvik/scratches` exists
    /// but is not a real directory, or when they cannot be created or the old folder moved.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let root = real_directory(path.as_ref())?;
        let moved_legacy_folder = move_legacy_folder(&root)?;
        let config = root.join(DATA_DIR);
        for directory in [config.clone(), config.join("scratches")] {
            match fs::symlink_metadata(&directory) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(not_a_folder());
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
        Ok(Self {
            root,
            moved_legacy_folder,
        })
    }

    /// Whether opening moved the `.kern` folder to `.neruvik`, so paths that pointed
    /// into it, such as git worktrees, need repairing.
    pub fn moved_legacy_folder(&self) -> bool {
        self.moved_legacy_folder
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
                    if !is_hidden_directory(&entry.file_name()) {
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

    /// List what the project tree shows: the files and every directory, including the
    /// empty ones. An excluded directory is listed but not entered, so what is in it is
    /// neither listed nor searched. An excluded file is listed apart from the others.
    ///
    /// # Errors
    ///
    /// Fails when the project root cannot be read. A directory further down that cannot
    /// be read is listed as unreadable instead, so one locked folder does not hide the rest.
    pub fn scan(&self, excluded: &Exclusions) -> io::Result<Scan> {
        self.scan_from(&self.root, excluded)
    }

    /// List what is in one directory of the project and below it, as [`Project::scan`] does
    /// for the whole project. Paths stay relative to the project root. This is how the
    /// contents of an excluded directory are read when they are asked for.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be read.
    pub fn scan_directory(&self, directory: &Path) -> io::Result<Scan> {
        self.scan_from(&self.root.join(directory), &Exclusions::default())
    }

    fn scan_from(&self, start: &Path, excluded: &Exclusions) -> io::Result<Scan> {
        let mut scan = Scan::default();
        let mut pending = vec![start.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) if dir != start => {
                    if let Some(entry) = scan
                        .directories
                        .iter_mut()
                        .find(|entry| self.root.join(&entry.path) == dir)
                    {
                        entry.unreadable = error.kind() == io::ErrorKind::PermissionDenied;
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            for entry in entries {
                let entry = entry?;
                let kind = entry.file_type()?;
                let path = entry.path();
                let relative = path
                    .strip_prefix(&self.root)
                    .map_err(io::Error::other)?
                    .to_path_buf();
                if kind.is_dir() {
                    if is_hidden_directory(&entry.file_name()) {
                        continue;
                    }
                    let skipped = excluded.names(&relative);
                    scan.directories.push(Directory {
                        path: relative,
                        excluded: skipped,
                        unreadable: false,
                    });
                    if !skipped {
                        pending.push(path);
                    }
                } else if kind.is_file() {
                    if excluded.names(&relative) {
                        scan.excluded_files.push(relative);
                    } else {
                        scan.files.push(relative);
                    }
                }
            }
        }
        scan.files.sort();
        scan.excluded_files.sort();
        scan.directories.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(scan)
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
        Ok(self.root.join(".neruvik").join("scratches").join(name))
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

fn real_directory(path: &Path) -> io::Result<PathBuf> {
    let root = dunce::canonicalize(path)?;
    if root.is_dir() {
        return Ok(root);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "project is not a directory",
    ))
}

fn not_a_folder() -> io::Error {
    io::Error::other("Neruvik requires a real configuration directory")
}

/// Rename `.kern` to `.neruvik` when only the old folder exists. Returns whether it moved.
fn move_legacy_folder(root: &Path) -> io::Result<bool> {
    let legacy = root.join(LEGACY_DATA_DIR);
    match fs::symlink_metadata(root.join(DATA_DIR)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(_) => return Ok(false),
    }
    match fs::symlink_metadata(&legacy) {
        Ok(metadata) if metadata.is_dir() => {
            fs::rename(legacy, root.join(DATA_DIR))?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_search_and_scratch_storage() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("neruvik-test-{}", std::process::id()));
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
            fs::read_to_string(root.join(".neruvik/scratches/notes.rs"))?,
            "let x = 1;"
        );
        assert!(project.save_scratch("../escape", "bad").is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn the_folder_from_before_the_rename_moves_once() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("neruvik-legacy-test-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join(".kern/prompts"))?;
        fs::write(root.join(".kern/config.json"), "{}")?;
        let project = Project::open(&root)?;
        assert!(project.moved_legacy_folder());
        assert!(!root.join(".kern").exists());
        assert_eq!(fs::read_to_string(root.join(".neruvik/config.json"))?, "{}");
        assert!(root.join(".neruvik/prompts").is_dir());

        // With both folders present, the new one wins and the old one is left alone.
        fs::create_dir(root.join(".kern"))?;
        assert!(!Project::open(&root)?.moved_legacy_folder());
        assert!(root.join(".kern").is_dir());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn scan_lists_empty_and_excluded_directories_but_not_what_is_in_the_excluded_ones()
    -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("neruvik-scan-test-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("src/ui"))?;
        fs::create_dir_all(root.join("empty"))?;
        fs::create_dir_all(root.join("dist/deep"))?;
        fs::create_dir_all(root.join("target/debug"))?;
        fs::write(root.join("src/main.rs"), "")?;
        fs::write(root.join("src/seed.sql"), "")?;
        fs::write(root.join("src/ui/today.log"), "")?;
        fs::write(root.join("dist/bundle.js"), "")?;
        fs::write(root.join("dist/deep/map.js"), "")?;
        let project = Project::open(&root)?;
        let scan = project.scan(&Exclusions {
            paths: vec!["dist".into(), "src/seed.sql".into()],
            patterns: vec!["*.log".into()],
        })?;
        // Compared as paths, not as text: Windows separates the components with `\`.
        let listed: Vec<_> = scan
            .directories
            .iter()
            .map(|directory| (directory.path.clone(), directory.excluded))
            .collect();
        assert_eq!(
            listed,
            [
                (PathBuf::from("dist"), true),
                (PathBuf::from("empty"), false),
                (PathBuf::from("src"), false),
                (Path::new("src").join("ui"), false),
            ]
        );
        assert_eq!(scan.files, vec![PathBuf::from("src/main.rs")]);
        assert_eq!(
            scan.excluded_files,
            [PathBuf::from("src/seed.sql"), "src/ui/today.log".into()]
        );
        let everything = project.scan(&Exclusions::default())?;
        assert!(
            everything
                .files
                .contains(&PathBuf::from("dist/deep/map.js"))
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn scan_directory_reads_one_directory_with_paths_from_the_project_root() -> io::Result<()> {
        let root =
            std::env::temp_dir().join(format!("neruvik-dirscan-test-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("dist/deep"))?;
        fs::write(root.join("dist/a.js"), "")?;
        fs::write(root.join("dist/deep/b.js"), "")?;
        fs::write(root.join("other.txt"), "")?;
        let project = Project::open(&root)?;
        let scan = project.scan_directory(Path::new("dist"))?;
        assert_eq!(
            scan.files,
            vec![PathBuf::from("dist/a.js"), PathBuf::from("dist/deep/b.js")]
        );
        assert_eq!(scan.directories.len(), 1);
        assert_eq!(scan.directories[0].path, PathBuf::from("dist/deep"));
        assert!(project.scan_directory(Path::new("missing")).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
