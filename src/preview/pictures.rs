//! The pictures of a rendered file. Each is read in the background once it is in view, and
//! only from the project: nothing here reaches the network.

use super::Target;
use egui::{ColorImage, Context, TextureHandle, TextureId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// A larger file is not read.
const FILE_LIMIT: u64 = 20 * 1024 * 1024;

/// Decoding a picture takes at most this many bytes.
const DECODING_LIMIT: u64 = 128 * 1024 * 1024;

/// The pictures of one file that are kept take at most this many bytes, unless more are in view.
const KEPT_LIMIT: usize = 128 * 1024 * 1024;

/// Where the pictures of a file are.
#[derive(Clone, Copy)]
pub(in crate::preview) struct Files<'a> {
    /// The root of the project, without symbolic links.
    pub(in crate::preview) root: Option<&'a Path>,
    /// The rendered file, which addresses are relative to.
    pub(in crate::preview) from: &'a Path,
}

/// What can be shown of a picture now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shown {
    /// The picture, with its size in the file.
    Picture(TextureId, [u32; 2]),
    /// Room for a picture that is read again.
    Room([u32; 2]),
    /// Its description: it is not read yet, or cannot be shown.
    Description,
}

type Decoded = Result<(ColorImage, [u32; 2]), String>;

pub(super) struct Pictures {
    known: HashMap<PathBuf, Known>,
    /// The one that is being read.
    loading: Option<(PathBuf, Receiver<Decoded>)>,
    /// How many bytes to keep.
    limit: usize,
}

/// A picture that was read.
struct Known {
    /// None if it cannot be shown.
    size: Option<[u32; 2]>,
    /// None if it was dropped to make room for others.
    texture: Option<TextureHandle>,
    /// The frame it was last in view.
    seen: u64,
}

impl Known {
    fn bytes(&self) -> usize {
        self.texture.as_ref().map_or(0, TextureHandle::byte_size)
    }
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            known: HashMap::new(),
            loading: None,
            limit: KEPT_LIMIT,
        }
    }
}

impl Pictures {
    pub(super) fn look(&self, files: Files<'_>, address: &str) -> Shown {
        let Some(known) = path(files, address).and_then(|path| self.known.get(&path)) else {
            return Shown::Description;
        };
        match (known.size, &known.texture) {
            (Some(size), Some(texture)) => Shown::Picture(texture.id(), size),
            (Some(size), None) => Shown::Room(size),
            (None, _) => Shown::Description,
        }
    }

    /// Takes over a picture that was read, and returns its path.
    pub(super) fn receive(&mut self, ctx: &Context) -> Option<PathBuf> {
        let (_, receiver) = self.loading.as_ref()?;
        let decoded = match receiver.try_recv() {
            Ok(decoded) => decoded.ok(),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => return None,
        };
        let (path, _) = self.loading.take()?;
        let seen = ctx.cumulative_pass_nr();
        let known = match decoded {
            Some((picture, size)) => Known {
                size: Some(size),
                texture: Some(ctx.load_texture(
                    "markdown-picture",
                    picture,
                    egui::TextureOptions::LINEAR,
                )),
                seen,
            },
            None => Known {
                size: None,
                texture: None,
                seen,
            },
        };
        self.known.insert(path.clone(), known);
        self.make_room(seen);
        Some(path)
    }

    /// Notes that the picture is in view, and reads it if it has to be and no other is read.
    pub(super) fn want(&mut self, ctx: &Context, files: Files<'_>, address: &str) {
        let (Some(root), Some(path)) = (files.root, path(files, address)) else {
            return;
        };
        if let Some(known) = self.known.get_mut(&path) {
            known.seen = ctx.cumulative_pass_nr();
            if known.size.is_none() || known.texture.is_some() {
                return;
            }
        }
        if self.loading.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (root, file, ctx) = (root.to_path_buf(), path.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Nobody waits for it once the tab is closed.
            let _ = sender.send(read(&root, &file));
            ctx.request_repaint();
        });
        self.loading = Some((path, receiver));
    }

    /// Lets the pictures that could not be shown be read again.
    pub(super) fn retry(&mut self) {
        self.known.retain(|_, known| known.size.is_some());
    }

    /// Drops the pictures that were not in view for longest until the others fit. Those seen in
    /// the frame `now` or the one before stay.
    fn make_room(&mut self, now: u64) {
        let mut kept: usize = self.known.values().map(Known::bytes).sum();
        while kept > self.limit {
            let oldest = self
                .known
                .values_mut()
                .filter(|known| known.texture.is_some() && known.seen + 1 < now)
                .min_by_key(|known| known.seen);
            let Some(oldest) = oldest else { return };
            kept -= oldest.bytes();
            oldest.texture = None;
        }
    }
}

/// The path in the project that an address names; none for the web and places outside.
pub(super) fn path(files: Files<'_>, address: &str) -> Option<PathBuf> {
    match Target::of(files.from, address) {
        Target::File(path) => Some(path),
        Target::Heading | Target::Unsupported => None,
    }
}

/// Reads a picture of the project whose root is `root`.
fn read(root: &Path, file: &Path) -> Decoded {
    let path = dunce::canonicalize(root.join(file)).map_err(|error| error.to_string())?;
    if !path.starts_with(root) {
        return Err("outside the project".to_owned());
    }
    // Reading a pipe or a device could go on for ever.
    let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > FILE_LIMIT {
        return Err("not a file, or too large".to_owned());
    }
    crate::picture::decode(&path, DECODING_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn png(path: &Path, size: [u32; 2]) {
        image::RgbaImage::from_pixel(size[0], size[1], image::Rgba([9, 9, 9, 255]))
            .save(path)
            .expect("a png");
    }

    fn wait(pictures: &mut Pictures, ctx: &Context) -> PathBuf {
        for _ in 0..1000 {
            if let Some(path) = pictures.receive(ctx) {
                return path;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the picture was not read");
    }

    #[test]
    fn addresses_are_read_as_those_of_links() {
        let files = Files {
            root: None,
            from: Path::new("docs/a.md"),
        };
        for (address, file) in [
            ("b.png", "docs/b.png"),
            ("my%20logo.png?raw=true", "docs/my logo.png"),
            ("/assets/b.png", "assets/b.png"),
            ("../b.png", "b.png"),
        ] {
            assert_eq!(path(files, address), Some(file.into()), "{address}");
        }
        for address in [
            "https://a.b/c.png",
            "HTTP://a.b/c.png",
            "//a.b/../../../c.png",
            "../../c.png",
            "%2e%2e/%2e%2e/c.png",
            "file:///c.png",
            "data:image/png;base64,AAAA",
            "#a",
            "",
        ] {
            assert_eq!(path(files, address), None, "{address}");
        }
    }

    #[test]
    fn only_picture_files_of_the_project_are_read() {
        let outside = tempfile::tempdir().expect("a folder");
        png(&outside.path().join("secret.png"), [2, 2]);
        let project = tempfile::tempdir().expect("a folder");
        let root = dunce::canonicalize(project.path()).expect("the root");
        png(&root.join("a.png"), [3, 2]);
        fs::create_dir(root.join("folder.png")).expect("a folder");
        fs::write(root.join("text.png"), "text").expect("a file");
        let large = fs::File::create(root.join("large.png")).expect("a file");
        large.set_len(FILE_LIMIT + 1).expect("a size");
        let size = |file: &str| read(&root, Path::new(file)).map(|(_, size)| size);
        assert_eq!(size("a.png"), Ok([3, 2]));
        for file in ["missing.png", "folder.png", "text.png", "large.png"] {
            assert!(size(file).is_err(), "{file}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.join("a.png"), root.join("inside.png")).expect("a link");
            symlink(outside.path().join("secret.png"), root.join("out.png")).expect("a link");
            assert_eq!(size("inside.png"), Ok([3, 2]));
            assert_eq!(size("out.png"), Err("outside the project".to_owned()));
            let pipe = root.join("pipe.png");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.expect("mkfifo").success());
            assert!(size("pipe.png").is_err());
        }
    }

    #[test]
    fn pictures_are_read_one_by_one_and_dropped_when_they_take_too_much() {
        let project = tempfile::tempdir().expect("a folder");
        let root = dunce::canonicalize(project.path()).expect("the root");
        for name in ["a.png", "b.png"] {
            png(&root.join(name), [10, 10]);
        }
        let files = Files {
            root: Some(&root),
            from: Path::new("notes.md"),
        };
        let ctx = Context::default();
        let frame = || {
            crate::RunUiQuiet::run_ui_quiet(&ctx, egui::RawInput::default(), |_| {});
        };
        let mut pictures = Pictures {
            limit: 500,
            ..Pictures::default()
        };
        assert_eq!(pictures.look(files, "a.png"), Shown::Description);
        for address in ["a.png", "b.png", "https://a.b/c.png", "missing.png"] {
            pictures.want(&ctx, files, address);
        }
        assert_eq!(wait(&mut pictures, &ctx), Path::new("a.png"));
        assert!(
            pictures.loading.is_none(),
            "the others wait for the next frame"
        );
        assert!(matches!(
            pictures.look(files, "a.png"),
            Shown::Picture(_, [10, 10])
        ));
        for _ in 0..3 {
            frame();
        }
        pictures.want(&ctx, files, "b.png");
        assert_eq!(wait(&mut pictures, &ctx), Path::new("b.png"));
        // 400 bytes each: the first made room, and its size is still known.
        assert_eq!(pictures.look(files, "a.png"), Shown::Room([10, 10]));
        assert!(matches!(pictures.look(files, "b.png"), Shown::Picture(..)));
        // Both are in view now, so both stay in spite of the limit.
        frame();
        pictures.want(&ctx, files, "b.png");
        pictures.want(&ctx, files, "a.png");
        wait(&mut pictures, &ctx);
        for address in ["a.png", "b.png"] {
            assert!(matches!(pictures.look(files, address), Shown::Picture(..)));
        }
    }

    #[test]
    fn a_missing_picture_is_looked_for_again_after_an_edit() {
        let project = tempfile::tempdir().expect("a folder");
        let root = dunce::canonicalize(project.path()).expect("the root");
        let files = Files {
            root: Some(&root),
            from: Path::new("notes.md"),
        };
        let ctx = Context::default();
        let mut pictures = Pictures::default();
        pictures.want(&ctx, files, "a.png");
        wait(&mut pictures, &ctx);
        png(&root.join("a.png"), [1, 1]);
        pictures.want(&ctx, files, "a.png");
        assert!(pictures.loading.is_none());
        pictures.retry();
        pictures.want(&ctx, files, "a.png");
        wait(&mut pictures, &ctx);
        assert!(matches!(pictures.look(files, "a.png"), Shown::Picture(..)));
    }
}
