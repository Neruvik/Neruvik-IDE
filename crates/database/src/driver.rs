//! What every database driver offers the worker thread: an open connection that runs
//! a script and hands the rows of its first result set over in pages.

use std::sync::Arc;
use std::time::Duration;

/// How long a driver waits for the server to accept a connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a driver waits for TLS, authentication and the first answer of a new
/// connection, which the interface cannot cancel. Queries have no time limit.
pub const SETUP_TIMEOUT: Duration = Duration::from_secs(30);

/// One row of a result; `None` is SQL `NULL`.
pub type Row = Vec<Option<String>>;

/// Stops the statement a connection is running, from any thread.
pub type Canceller = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// The answer to a page: how many more rows to read, or to stop reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    More(usize),
    Stop,
}

/// Rows read since the previous page; `last` when the result has no more.
#[derive(Debug)]
pub struct Page<'a> {
    pub columns: &'a [String],
    pub rows: Vec<Row>,
    pub last: bool,
}

/// An open connection to one data source.
pub trait Connection {
    /// The server version, shortened to its number.
    fn version(&mut self) -> Option<String>;

    /// A handle that interrupts the statement this connection is running.
    fn canceller(&self) -> Canceller;

    /// Runs every statement of `sql` and gives the rows of the first statement that
    /// returns columns to `pager`. The statements after it run once those rows are
    /// read to the end; when the pager stops, the driver abandons the script. A page
    /// that is not the last one goes out once the row after it has been read.
    ///
    /// # Errors
    ///
    /// The server's message when a statement fails or the connection breaks.
    fn stream(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String>;

    /// Whether the connection can still run statements after an error.
    fn alive(&mut self) -> bool;

    /// Called before each operation, ahead of any cancel request meant for it: clears
    /// what a request for an earlier operation left behind.
    fn begin(&mut self) {}

    /// Whether the connection may run the next statement after it was asked to
    /// interrupt one: true only when a late interruption cannot reach that statement.
    fn reusable_after_cancel(&self) -> bool {
        false
    }

    /// The connection abandoned a statement midway and must not be reused.
    fn retired(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// No statement has returned columns yet.
    Waiting,
    Reading,
    /// The shown result set has ended; the rest of the script runs unseen.
    Read,
    Stopped,
}

/// Collects the rows of the shown result set into pages of the size the sink asks for.
pub struct Pager<'s> {
    sink: &'s mut dyn FnMut(Page<'_>) -> Next,
    want: usize,
    columns: Vec<String>,
    rows: Vec<Row>,
    state: State,
}

impl<'s> Pager<'s> {
    /// A pager whose first page holds up to `want` rows.
    pub fn new(want: usize, sink: &'s mut dyn FnMut(Page<'_>) -> Next) -> Self {
        Self {
            sink,
            want: want.max(1),
            columns: Vec::new(),
            rows: Vec::new(),
            state: State::Waiting,
        }
    }

    /// The number of rows requested by the paging consumer.
    pub fn requested(&self) -> usize {
        self.want
    }

    /// Delivers a page already assembled by a remote connection.
    pub fn deliver(&mut self, page: Page<'_>) -> Next {
        (self.sink)(page)
    }

    /// A statement starts returning rows; true when they are the shown result.
    pub fn begin(&mut self, columns: Vec<String>) -> bool {
        if self.state != State::Waiting || columns.is_empty() {
            return false;
        }
        self.columns = columns;
        self.state = State::Reading;
        true
    }

    /// Takes one row of the shown result; false when the driver should stop reading.
    pub fn row(&mut self, row: Row) -> bool {
        if self.state != State::Reading {
            return self.state != State::Stopped;
        }
        // A full page goes out only when a row after it shows that the result goes on,
        // so a result that ends exactly at a page boundary arrives with `last` set. The
        // row read ahead opens the next page.
        if self.rows.len() >= self.want {
            let page = Page {
                columns: &self.columns,
                rows: std::mem::take(&mut self.rows),
                last: false,
            };
            match (self.sink)(page) {
                Next::More(count) => self.want = count.max(1),
                Next::Stop => {
                    self.state = State::Stopped;
                    return false;
                }
            }
        }
        self.rows.push(row);
        true
    }

    /// The shown result set has no more rows.
    pub fn end(&mut self) {
        if self.state == State::Reading {
            self.state = State::Read;
        }
    }

    /// The script ended: hands over the rows that did not fill a page.
    pub fn finish(&mut self) {
        if self.state == State::Stopped {
            return;
        }
        let page = Page {
            columns: &self.columns,
            rows: std::mem::take(&mut self.rows),
            last: true,
        };
        (self.sink)(page);
        self.state = State::Stopped;
    }
}

/// The login of the user running Neruvik, the default user of database clients.
pub fn system_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
}

/// A port typed in the form, or the default one when it is empty.
/// # Errors
/// Rejects a non-numeric port or a number outside the port range.
pub fn port(text: &str, default: u16) -> Result<u16, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(default);
    }
    text.parse()
        .map_err(|_| t!("database.error.port", port = text).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(value: &str) -> Row {
        vec![Some(value.to_owned())]
    }

    #[test]
    fn pages_follow_the_sizes_the_sink_asks_for() {
        let mut pages = Vec::new();
        let mut sink = |page: Page<'_>| {
            pages.push((page.columns.to_vec(), page.rows.len(), page.last));
            Next::More(3)
        };
        let mut pager = Pager::new(2, &mut sink);
        assert!(!pager.begin(Vec::new()), "a statement without columns");
        assert!(pager.begin(vec!["id".into()]));
        for value in ["1", "2", "3", "4", "5", "6"] {
            assert!(pager.row(row(value)));
        }
        pager.end();
        assert!(
            !pager.begin(vec!["other".into()]),
            "only the first set is shown"
        );
        assert!(pager.row(row("ignored")));
        pager.finish();
        let id = vec!["id".to_owned()];
        assert_eq!(
            pages,
            [
                (id.clone(), 2, false),
                (id.clone(), 3, false),
                (id, 1, true)
            ]
        );
    }

    #[test]
    fn a_stopped_pager_tells_the_driver_and_sends_nothing_more() {
        let mut calls = 0;
        let mut sink = |_: Page<'_>| {
            calls += 1;
            Next::Stop
        };
        let mut pager = Pager::new(1, &mut sink);
        pager.begin(vec!["id".into()]);
        assert!(
            pager.row(row("1")),
            "a full page waits for the row after it"
        );
        assert!(!pager.row(row("2")));
        assert!(!pager.row(row("3")), "stays stopped");
        pager.finish();
        assert_eq!(calls, 1);
    }

    /// PR #45 review: a result of exactly one page must arrive as the last one, or
    /// the grid offers no way to find out that nothing is left.
    #[test]
    fn a_result_ending_at_a_page_boundary_is_the_last_page() {
        let mut pages = Vec::new();
        let mut sink = |page: Page<'_>| {
            pages.push((page.rows.len(), page.last));
            Next::More(2)
        };
        let mut pager = Pager::new(2, &mut sink);
        pager.begin(vec!["id".into()]);
        for value in ["1", "2", "3", "4"] {
            assert!(pager.row(row(value)));
        }
        pager.end();
        pager.finish();
        assert_eq!(pages, [(2, false), (2, true)]);
    }

    #[test]
    fn a_script_without_rows_ends_with_an_empty_page() {
        let mut last = None;
        let mut sink = |page: Page<'_>| {
            last = Some((page.columns.len(), page.rows.len(), page.last));
            Next::Stop
        };
        let mut pager = Pager::new(10, &mut sink);
        pager.finish();
        assert_eq!(last, Some((0, 0, true)));
    }

    #[test]
    fn ports_default_and_are_checked() {
        assert_eq!(port(" ", 5432), Ok(5432));
        assert_eq!(port("5433", 5432), Ok(5433));
        assert!(port("abc", 5432).is_err());
    }
}
