use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs::{self, File};
use std::io::{self, Seek};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{Entry, Index};

pub(super) fn root() -> Option<PathBuf> {
    ["RGV_CACHE_DIR", "JV_CACHE_DIR"]
        .into_iter()
        .filter_map(env::var_os)
        .find(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_CACHE_HOME")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .or_else(|| env::home_dir().map(|home| home.join(".cache")))
                .map(|dir| {
                    let current = dir.join("rgv");
                    let legacy = dir.join("jv");
                    if !current.exists() && legacy.is_dir() {
                        legacy
                    } else {
                        current
                    }
                })
        })
}

pub(super) fn fingerprint(file: &mut File) -> io::Result<String> {
    let mut digest = Sha256::new();
    io::copy(file, &mut digest)?;
    file.rewind()?;
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) struct Snapshot(Connection);

impl Snapshot {
    pub(super) fn open(path: &Path) -> rusqlite::Result<(Self, Index)> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let (name, uuid) = db.query_row("SELECT name, uuid FROM registry", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        let packages = {
            let mut statement =
                db.prepare("SELECT uuid, name, path FROM packages ORDER BY uuid")?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        Entry {
                            name: row.get(1)?,
                            path: PathBuf::from(row.get::<_, String>(2)?),
                        },
                    ))
                })?
                .collect::<Result<BTreeMap<_, _>, _>>()?
        };
        Ok((
            Self(db),
            Index {
                name,
                uuid,
                packages,
            },
        ))
    }

    pub(super) fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let path = path.as_os_str().as_encoded_bytes();
        self.0
            .prepare_cached("SELECT data FROM files WHERE path = ?1")
            .and_then(|mut stmt| stmt.query_row([path], |row| row.get(0)).optional())
            .map_err(io::Error::other)?
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

pub(super) fn publish(
    path: &Path,
    files: &HashMap<PathBuf, Vec<u8>>,
    index: &Index,
) -> io::Result<()> {
    let parent = path
        .parent()
        .expect("snapshot cache has a parent directory");
    fs::create_dir_all(parent)?;
    let temp = NamedTempFile::new_in(parent)?;
    build(temp.path(), files, index).map_err(io::Error::other)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn build(path: &Path, files: &HashMap<PathBuf, Vec<u8>>, index: &Index) -> rusqlite::Result<()> {
    let mut db = Connection::open(path)?;
    // Incomplete databases live at a temporary path and are never opened by another resolve.
    db.execute_batch(
        "PRAGMA journal_mode=OFF;
         PRAGMA synchronous=OFF;
         CREATE TABLE registry (name TEXT NOT NULL, uuid TEXT NOT NULL);
         CREATE TABLE packages (uuid TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE files (path BLOB PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID;",
    )?;
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO registry VALUES (?1, ?2)",
        params![index.name, index.uuid],
    )?;
    {
        let mut stmt = tx.prepare("INSERT INTO packages VALUES (?1, ?2, ?3)")?;
        for (uuid, entry) in &index.packages {
            // The path was deserialized from a TOML string.
            stmt.execute(params![uuid, entry.name, entry.path.to_str().unwrap()])?;
        }
    }
    {
        let mut stmt = tx.prepare("INSERT INTO files VALUES (?1, ?2)")?;
        let mut entries: Vec<_> = files.iter().collect();
        entries.sort_unstable_by_key(|(path, _)| *path);
        for (path, bytes) in entries {
            stmt.execute(params![path.as_os_str().as_encoded_bytes(), bytes])?;
        }
    }
    tx.commit()?;
    db.close().map_err(|(_, error)| error)
}
