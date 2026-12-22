//! Language metadata from bundled plugins. Commenting needs no worker or project code.

use serde::Deserialize;
use std::{path::Path, sync::LazyLock};

static DOCKERFILE: LazyLock<Plugin> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/plugins/dockerfile.json"))
        .expect("the bundled Dockerfile plugin must have a valid language declaration")
});

#[derive(Deserialize)]
pub(crate) struct Plugin {
    pub id: String,
    pub name_key: String,
    filenames: Vec<String>,
    extensions: Vec<String>,
    line_comment: String,
}

pub(crate) fn bundled() -> impl Iterator<Item = &'static Plugin> {
    std::iter::once(&*DOCKERFILE)
}

pub(crate) fn comment_prefix(path: &Path, disabled: &[String]) -> Option<&'static str> {
    bundled()
        .filter(|plugin| !disabled.contains(&plugin.id))
        .find_map(|plugin| plugin.comment_prefix(path))
}

impl Plugin {
    fn comment_prefix(&self, path: &Path) -> Option<&str> {
        let filename = path.file_name()?.to_str()?;
        let matches_extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                self.extensions
                    .iter()
                    .any(|entry| entry.eq_ignore_ascii_case(ext))
            });
        (self.filenames.iter().any(|entry| entry == filename) || matches_extension)
            .then_some(self.line_comment.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::{DOCKERFILE, Path, comment_prefix};

    #[test]
    fn dockerfile_comments_follow_the_bundled_declaration_and_project_setting() {
        let disabled = [DOCKERFILE.id.clone()];
        for filename in ["docker/Dockerfile", "examples/dev.Dockerfile"] {
            let path = Path::new(filename);
            assert_eq!(comment_prefix(path, &[]), Some("#"));
            assert_eq!(comment_prefix(path, &disabled), None);
        }
        assert_eq!(comment_prefix(Path::new("compose.yml"), &[]), None);
    }
}
