//! Typed calls between the IDE's database panel and an engine plugin.
use crate::{Kind, Source, driver::Row};
use neruvik_plugin_api::Identity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CONNECT: &str = "database/connect";
pub const QUERY: &str = "database/query";
pub const MORE: &str = "database/more";
pub const STOP: &str = "database/stop";
pub const CANCEL: &str = "database/cancel";
pub const CLOSE: &str = "database/close";
pub const CAPABILITY: &str = "neruvik.database.v1";

impl Kind {
    pub const ENGINES: [Self; 3] = [Self::Sqlite, Self::Postgres, Self::Mysql];

    pub fn from_plugin(id: &str) -> Option<Self> {
        Self::ENGINES
            .into_iter()
            .find(|kind| kind.plugin_id() == id)
    }

    pub fn plugin_id(self) -> &'static str {
        match self {
            Self::Postgres => "neruvik.database.postgres",
            Self::Mysql => "neruvik.database.mysql",
            Self::Sqlite => "neruvik.database.sqlite",
        }
    }

    pub fn executable(self) -> &'static str {
        match self {
            Self::Postgres => "neruvik-postgres",
            Self::Mysql => "neruvik-mysql",
            Self::Sqlite => "neruvik-sqlite",
        }
    }

    pub fn identity(self) -> Identity {
        Identity {
            id: self.plugin_id().into(),
            protocol_version: neruvik_plugin_api::VERSION,
            capabilities: vec![CAPABILITY.into()],
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    pub session: u64,
    pub root: PathBuf,
    pub source: Source,
    pub password: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Connected {
    pub version: Option<String>,
    pub reusable_after_cancel: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub session: u64,
    pub operation: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub cursor: Cursor,
    pub sql: String,
    pub rows: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct More {
    pub cursor: Cursor,
    pub rows: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Page {
        columns: Vec<String>,
        rows: Vec<Row>,
        last: bool,
    },
    End {
        usable: bool,
    },
    Failed {
        message: String,
        usable: bool,
    },
}

pub const MYSQL_WORKSPACE: &str = "database/mysql-workspace";

#[derive(Deserialize, Serialize)]
pub struct MysqlWorkspace {
    pub source: Source,
    pub password: Option<String>,
    pub operation: MysqlOperation,
}

#[derive(Deserialize, Serialize)]
pub enum MysqlOperation {
    Read(Vec<String>),
    Statement(String),
    Edit {
        schema: String,
        table: String,
        cells: Vec<CellChange>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CellChange {
    pub key: Vec<(String, String)>,
    pub column: String,
    pub original: Option<String>,
    pub value: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct MysqlResult {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
    pub truncated: bool,
}

#[derive(Deserialize, Serialize)]
pub enum MysqlReply {
    Results(Vec<MysqlResult>),
    Conflict {
        cell: usize,
        current: Option<String>,
    },
    MissingRow,
}
