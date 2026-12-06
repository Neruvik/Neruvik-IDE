//! CSV the way `psql --csv` writes it: `NULL` is an empty field and an empty string
//! is `""`, so the two stay apart after a round trip.

use super::driver::Row;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

fn field(out: &mut impl Write, value: Option<&str>) -> io::Result<()> {
    let Some(text) = value else {
        return Ok(());
    };
    let quoted = text.is_empty() || text.contains([',', '"', '\n', '\r']);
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

/// A CSV file being written, removed again unless it is finished.
pub struct Export {
    out: Option<BufWriter<File>>,
    path: PathBuf,
    rows: u64,
}

impl Export {
    /// Creates the file and writes the header.
    pub fn create(path: &Path, columns: &[String]) -> Result<Self, String> {
        let file = File::create(path).map_err(|error| format!("{}: {error}", path.display()))?;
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

    /// Flushes the file; gives the number of rows written.
    pub fn finish(mut self) -> Result<u64, String> {
        let out = self
            .out
            .take()
            .ok_or_else(|| t!("database.error.csv_closed").into_owned())?;
        out.into_inner()
            .map_err(|error| error.to_string())?
            .sync_all()
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        Ok(self.rows)
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        if self.out.take().is_some() {
            // An unfinished export would pass for the whole result.
            let _ = std::fs::remove_file(&self.path);
        }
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
        assert_eq!(export.finish(), Ok(3));
        assert_eq!(
            std::fs::read_to_string(&path).expect("file"),
            "id,note\r\n1,\r\n2,\"\"\r\n3,\"a, \"\"b\"\"\nc\"\r\n"
        );
    }

    #[test]
    fn an_unfinished_export_leaves_no_file() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("out.csv");
        let export = Export::create(&path, &["id".into()]).expect("create");
        assert!(path.exists());
        drop(export);
        assert!(!path.exists());
    }
}
