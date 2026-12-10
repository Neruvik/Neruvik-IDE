//! CSV the way `psql --csv` writes it: `NULL` is an empty field and an empty string
//! is `""`, so the two stay apart after a round trip.

use super::driver::Row;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use tempfile::NamedTempFile;

const OPEN: u8 = 0;
const CANCELLED: u8 = 1;
const COMMITTED: u8 = 2;

/// Who ends an export: a cancel before the file is put in place, or the commit. The
/// first to claim it wins, so a cancel that loses the race finds a finished export, and
/// a commit that loses leaves the destination as it was.
#[derive(Debug, Default)]
pub struct Fate(AtomicU8);

impl Fate {
    /// Cancels the export unless it has been put in place already.
    pub fn cancel(&self) {
        let _ = self
            .0
            .compare_exchange(OPEN, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == CANCELLED
    }

    /// Claims the commit; false when the export was cancelled first.
    fn commit(&self) -> bool {
        self.0
            .compare_exchange(OPEN, COMMITTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

fn field(out: &mut impl Write, value: Option<&str>) -> io::Result<()> {
    let Some(text) = value else {
        return Ok(());
    };
    // A bare `\.` line ends the data of PostgreSQL's CSV import, so psql quotes it.
    let quoted = text.is_empty() || text == "\\." || text.contains([',', '"', '\n', '\r']);
    if !quoted {
        return out.write_all(text.as_bytes());
    }
    out.write_all(b"\"")?;
    out.write_all(text.replace('"', "\"\"").as_bytes())?;
    out.write_all(b"\"")
}

fn record<'a>(
    out: &mut impl Write,
    values: impl Iterator<Item = Option<&'a str>>,
) -> io::Result<()> {
    for (index, value) in values.enumerate() {
        if index > 0 {
            out.write_all(b",")?;
        }
        field(out, value)?;
    }
    out.write_all(b"\r\n")
}

/// A CSV file being written. The rows go to a temporary file next to `path`, which
/// takes the place of `path` only when the export finishes; an unfinished export
/// leaves `path`, and whatever file was there before, untouched.
pub struct Export {
    out: Option<BufWriter<NamedTempFile>>,
    path: PathBuf,
    rows: u64,
}

impl Export {
    /// Creates the temporary file and writes the header.
    pub fn create(path: &Path, columns: &[String]) -> Result<Self, String> {
        let error = |error: io::Error| format!("{}: {error}", path.display());
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        let file = tempfile::Builder::new()
            .prefix(".neruvik-export-")
            .suffix(".csv.part")
            .tempfile_in(dir)
            .map_err(error)?;
        let mut export = Self {
            out: Some(BufWriter::new(file)),
            path: path.to_path_buf(),
            rows: 0,
        };
        export.write(columns.iter().map(|column| Some(column.as_str())))?;
        export.rows = 0;
        Ok(export)
    }

    fn write<'a>(&mut self, values: impl Iterator<Item = Option<&'a str>>) -> Result<(), String> {
        let out = self
            .out
            .as_mut()
            .ok_or_else(|| t!("database.error.csv_closed").into_owned())?;
        record(out, values).map_err(|error| format!("{}: {error}", self.path.display()))?;
        self.rows += 1;
        Ok(())
    }

    pub fn rows(&mut self, rows: &[Row]) -> Result<(), String> {
        for row in rows {
            self.write(row.iter().map(Option::as_deref))?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Flushes the file and puts it in place of `path`; gives the number of rows written.
    /// A cancel that wins `fate` before the file is put in place abandons the export.
    pub fn finish(mut self, fate: &Fate) -> Result<u64, String> {
        let out = self
            .out
            .take()
            .ok_or_else(|| t!("database.error.csv_closed").into_owned())?;
        let error = |error: io::Error| format!("{}: {error}", self.path.display());
        let file = out.into_inner().map_err(|error| error.to_string())?;
        file.as_file().sync_all().map_err(error)?;
        if !fate.commit() {
            // Dropping the temporary file removes it.
            return Err(t!("database.error.interrupted").into_owned());
        }
        file.persist(&self.path)
            .map_err(|persist| error(persist.error))?;
        Ok(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nulls_empty_strings_and_special_characters_are_written_like_psql() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("out.csv");
        let mut export = Export::create(&path, &["id".into(), "note".into()]).expect("create");
        let text = |value: &str| Some(value.to_owned());
        export
            .rows(&[
                vec![text("1"), None],
                vec![text("2"), text("")],
                vec![text("3"), text("a, \"b\"\nc")],
            ])
            .expect("rows");
        assert_eq!(export.finish(&Fate::default()), Ok(3));
        assert_eq!(
            std::fs::read_to_string(&path).expect("file"),
            "id,note\r\n1,\r\n2,\"\"\r\n3,\"a, \"\"b\"\"\nc\"\r\n"
        );
    }

    /// PR #45 review: a lone `\.` would end a PostgreSQL CSV import early.
    #[test]
    fn the_end_of_data_marker_is_quoted() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("out.csv");
        let mut export = Export::create(&path, &["value".into()]).expect("create");
        let text = |value: &str| Some(value.to_owned());
        export
            .rows(&[
                vec![text("\\.")],
                vec![text("next")],
                vec![None],
                vec![text("")],
            ])
            .expect("rows");
        assert_eq!(export.finish(&Fate::default()), Ok(4));
        assert_eq!(
            std::fs::read_to_string(&path).expect("file"),
            "value\r\n\"\\.\"\r\nnext\r\n\r\n\"\"\r\n"
        );
    }

    /// The temporary file of an unfinished export is removed with it.
    #[test]
    fn an_unfinished_export_leaves_no_file() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("out.csv");
        let export = Export::create(&path, &["id".into()]).expect("create");
        assert!(
            !path.exists(),
            "the file appears only when the export finishes"
        );
        drop(export);
        let left = std::fs::read_dir(temp.path()).expect("directory").count();
        assert_eq!(left, 0);
    }

    /// PR #45 review: an interrupted export must not destroy a file that was
    /// there before it started.
    #[test]
    fn an_unfinished_export_keeps_the_file_it_would_replace() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("out.csv");
        std::fs::write(&path, "kept\r\n").expect("existing file");
        let export = Export::create(&path, &["id".into()]).expect("create");
        drop(export);
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("kept\r\n"),
            "the file from before the export is gone or overwritten"
        );
    }
}
