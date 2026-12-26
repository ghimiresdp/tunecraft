use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unknown setting `{0}`")]
    UnknownSetting(String),

    #[error("invalid value for `{key}`: {reason}")]
    InvalidValue { key: String, reason: String },

    #[error("expected KEY=VALUE, got `{0}`")]
    BadAssignment(String),

    #[error("module `{module}` cannot be changed here: {reason}")]
    Unsupported { module: String, reason: String },

    #[error("no backend for the `{0}` init system yet, so settings can be read but not changed")]
    NoBackend(String),

    #[error("refusing to touch {}: outside the paths Tunecraft may change", .0.display())]
    Forbidden(PathBuf),

    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("`{cmd}` failed: {reason}")]
    Command { cmd: String, reason: String },

    #[error("apply failed and was rolled back from snapshot {snapshot}: {reason}")]
    RolledBack { reason: String, snapshot: String },

    #[error("zram: {0}")]
    Zram(String),

    #[error("{0}")]
    Service(String),

    #[error("snapshot `{0}` not found")]
    SnapshotNotFound(String),

    #[error("state file: {0}")]
    State(String),
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
