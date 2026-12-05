use super::{
    invalid, limit, locked, missing, valid_key, Direction, Result, Transfer, TransferError,
    TransferStatus, MAX_UPLOAD_ALLOCATION,
};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::Mutex as JobLock;

const MAX_PENDING: u64 = 256;

#[derive(Clone)]
pub(super) struct Record {
    pub transfer: Transfer,
    pub directory: PathBuf,
    pub secret_hash: Vec<u8>,
    pub signature_hash: Vec<u8>,
    target: Option<String>,
}

impl Record {
    pub fn new(
        transfer: Transfer,
        directory: PathBuf,
        secret_hash: Vec<u8>,
        signature_hash: Vec<u8>,
    ) -> Self {
        Self {
            transfer,
            directory,
            secret_hash,
            signature_hash,
            target: None,
        }
    }

    pub fn is_publishing(&self) -> bool {
        self.target.is_some()
    }

    pub fn pending_path(&self) -> Result<PathBuf> {
        if !valid_key(&self.transfer.id) {
            return Err(invalid("上传任务标识无效"));
        }
        if fs::canonicalize(&self.directory)? != self.directory {
            return Err(invalid("接收目录已改变"));
        }
        Ok(
            crate::local::private_directory(&self.directory.join(".deskpulse-incoming"))?
                .join(format!("{}.part", self.transfer.id)),
        )
    }

    pub fn open_pending(&self) -> Result<File> {
        let path = self.pending_path()?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(invalid("上传暂存文件不可用"));
        }
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        if file.metadata()?.len() < self.transfer.transferred_bytes {
            return Err(invalid("上传暂存文件不完整"));
        }
        Ok(file)
    }

    pub fn remove_stage(&self) {
        if self.directory.join(".deskpulse-incoming").exists() {
            if let Ok(path) = self.pending_path() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub(super) struct Chunk {
    pub length: usize,
    pub digest: Vec<u8>,
}

pub(super) struct Store {
    connection: Mutex<Connection>,
    jobs: Mutex<HashMap<String, Weak<JobLock<()>>>>,
}

impl From<rusqlite::Error> for TransferError {
    fn from(_: rusqlite::Error) -> Self {
        Self(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "无法读取或保存互传任务",
        )
    }
}

impl Store {
    pub fn open(runtime: &Path) -> Result<Self> {
        let path = runtime.join("uploads.sqlite3");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
                return Err(invalid("互传任务数据库路径无效"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS uploads (
                id TEXT PRIMARY KEY, directory TEXT NOT NULL, name TEXT NOT NULL,
                bytes INTEGER NOT NULL CHECK (bytes >= 0),
                offset INTEGER NOT NULL CHECK (offset >= 0 AND offset <= bytes),
                secret_hash BLOB NOT NULL, signature_hash BLOB NOT NULL,
                target TEXT, status TEXT NOT NULL CHECK (status IN ('pending','complete','cancelled')),
                updated INTEGER NOT NULL DEFAULT (unixepoch())
             );
             CREATE TABLE IF NOT EXISTS chunks (
                upload_id TEXT NOT NULL REFERENCES uploads(id) ON DELETE CASCADE,
                offset INTEGER NOT NULL, length INTEGER NOT NULL, digest BLOB NOT NULL,
                PRIMARY KEY (upload_id, offset)
             );",
        )?;
        let store = Self {
            connection: Mutex::new(connection),
            jobs: Mutex::new(HashMap::new()),
        };
        store.recover_publications()?;
        Ok(store)
    }

    pub fn job_lock(&self, id: &str) -> Result<Arc<JobLock<()>>> {
        let mut jobs = locked(self.jobs.lock())?;
        jobs.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = jobs.get(id).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(JobLock::new(()));
        jobs.insert(id.to_owned(), Arc::downgrade(&lock));
        Ok(lock)
    }

    pub fn create(&self, record: &Record) -> Result<()> {
        let directory = record
            .directory
            .to_str()
            .ok_or_else(|| invalid("接收目录名称无法保存"))?;
        let mut connection = locked(self.connection.lock())?;
        let transaction = connection.transaction()?;
        let (reserved, pending): (u64, u64) = transaction.query_row(
            "SELECT coalesce(sum(bytes), 0), count(*) FROM uploads WHERE status = 'pending'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if pending >= MAX_PENDING
            || reserved.saturating_add(record.transfer.total_bytes) > MAX_UPLOAD_ALLOCATION
        {
            return Err(limit());
        }
        let path = record.pending_path()?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let inserted = transaction.execute(
            "INSERT INTO uploads (id, directory, name, bytes, offset, secret_hash, signature_hash, status)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, 'pending')",
            params![record.transfer.id, directory, record.transfer.name, record.transfer.total_bytes,
                record.secret_hash, record.signature_hash],
        ).and_then(|_| transaction.commit());
        if let Err(error) = inserted {
            let _ = fs::remove_file(path);
            return Err(error.into());
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Record> {
        locked(self.connection.lock())?.query_row(
            "SELECT id, directory, name, bytes, offset, secret_hash, signature_hash, target, status
             FROM uploads WHERE id = ?1",
            [id], record_from_row,
        ).optional()?.ok_or_else(missing)
    }

    pub fn recent(&self) -> Result<Vec<Transfer>> {
        let connection = locked(self.connection.lock())?;
        let mut query = connection.prepare(
            "SELECT id, directory, name, bytes, offset, secret_hash, signature_hash, target, status
             FROM uploads ORDER BY (status = 'pending') DESC, updated DESC, rowid DESC LIMIT 25",
        )?;
        let mut result = Vec::new();
        for record in query.query_map([], record_from_row)? {
            result.push(record?.transfer);
        }
        Ok(result)
    }

    pub fn commit_chunk(&self, id: &str, offset: u64, bytes: &[u8]) -> Result<()> {
        let mut connection = locked(self.connection.lock())?;
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE uploads SET offset = offset + ?1, updated = unixepoch()
             WHERE id = ?2 AND offset = ?3 AND target IS NULL AND status = 'pending'",
            params![bytes.len() as u64, id, offset],
        )?;
        if changed != 1 {
            return Err(invalid("上传任务已改变"));
        }
        transaction.execute(
            "INSERT INTO chunks (upload_id, offset, length, digest) VALUES (?1, ?2, ?3, ?4)",
            params![
                id,
                offset,
                bytes.len() as u64,
                Sha256::digest(bytes).as_slice()
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn chunks(&self, id: &str) -> Result<Vec<Chunk>> {
        let connection = locked(self.connection.lock())?;
        let mut query = connection
            .prepare("SELECT length, digest FROM chunks WHERE upload_id = ?1 ORDER BY offset")?;
        let mut result = Vec::new();
        for chunk in query.query_map([id], |row| {
            Ok(Chunk {
                length: row.get(0)?,
                digest: row.get(1)?,
            })
        })? {
            result.push(chunk?);
        }
        Ok(result)
    }

    pub fn publish(&self, record: &Record) -> Result<Transfer> {
        let pending = record.pending_path()?;
        for index in 0..1000 {
            let filename = if index == 0 {
                record.transfer.name.clone()
            } else {
                format!("{index}-{}", record.transfer.name)
            };
            self.set_target(&record.transfer.id, Some(&filename))?;
            let mut temp = tempfile::TempPath::try_from_path(&pending)?;
            temp.disable_cleanup(true);
            match temp.persist_noclobber(record.directory.join(&filename)) {
                Ok(()) => {
                    self.complete(&record.transfer.id, &filename)?;
                    return Ok(self.get(&record.transfer.id)?.transfer);
                }
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    self.set_target(&record.transfer.id, None)?;
                }
                Err(error) => {
                    self.set_target(&record.transfer.id, None)?;
                    return Err(error.error.into());
                }
            }
        }
        Err(TransferError(
            axum::http::StatusCode::CONFLICT,
            "找不到可用的同名文件编号",
        ))
    }

    pub fn cancel(&self, record: &Record) -> Result<()> {
        self.terminal(&record.transfer.id, "cancelled", &record.transfer.name)
    }

    fn complete(&self, id: &str, filename: &str) -> Result<()> {
        self.terminal(id, "complete", filename)
    }

    fn terminal(&self, id: &str, status: &str, name: &str) -> Result<()> {
        let mut connection = locked(self.connection.lock())?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "UPDATE uploads SET status = ?1, name = ?2, target = NULL, updated = unixepoch()
             WHERE id = ?3 AND status = 'pending'",
            params![status, name, id],
        )?;
        transaction.execute("DELETE FROM chunks WHERE upload_id = ?1", [id])?;
        transaction.execute(
            "DELETE FROM uploads WHERE status != 'pending' AND id NOT IN
             (SELECT id FROM uploads WHERE status != 'pending' ORDER BY updated DESC, rowid DESC LIMIT 100)",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn set_target(&self, id: &str, target: Option<&str>) -> Result<()> {
        locked(self.connection.lock())?.execute(
            "UPDATE uploads SET target = ?1 WHERE id = ?2 AND status = 'pending'",
            params![target, id],
        )?;
        Ok(())
    }

    pub fn recover_publications(&self) -> Result<()> {
        let recoverable = {
            let connection = locked(self.connection.lock())?;
            let mut query = connection.prepare(
                "SELECT id, directory, name, bytes, offset, secret_hash, signature_hash, target, status
                 FROM uploads WHERE status = 'cancelled' OR (status = 'pending' AND target IS NOT NULL)",
            )?;
            let rows = query.query_map([], record_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for record in recoverable {
            if record.transfer.status == TransferStatus::Cancelled {
                record.remove_stage();
                continue;
            }
            let Some(name) = record.target.as_deref() else {
                continue;
            };
            let Ok(pending) = record.pending_path() else {
                continue;
            };
            let target = record.directory.join(name);
            let published = match fs::symlink_metadata(&pending) {
                Ok(_) => same_file::is_same_file(&pending, &target).unwrap_or(false),
                Err(error) if error.kind() == io::ErrorKind::NotFound => verify_published(
                    &target,
                    record.transfer.total_bytes,
                    &self.chunks(&record.transfer.id)?,
                ),
                Err(error) => return Err(error.into()),
            };
            if published {
                self.complete(&record.transfer.id, name)?;
                let _ = fs::remove_file(&pending);
            } else {
                self.set_target(&record.transfer.id, None)?;
            }
        }
        Ok(())
    }
}

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    let offset = row.get(4)?;
    let status = match row.get::<_, String>(8)?.as_str() {
        "complete" => TransferStatus::Complete,
        "cancelled" => TransferStatus::Cancelled,
        _ if offset == 0 => TransferStatus::Waiting,
        _ => TransferStatus::Running,
    };
    Ok(Record {
        transfer: Transfer {
            id: row.get(0)?,
            name: row.get(2)?,
            total_bytes: row.get(3)?,
            transferred_bytes: offset,
            direction: Direction::Upload,
            status,
        },
        directory: PathBuf::from(row.get::<_, String>(1)?),
        secret_hash: row.get(5)?,
        signature_hash: row.get(6)?,
        target: row.get(7)?,
    })
}

fn verify_published(path: &Path, expected_length: u64, chunks: &[Chunk]) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == expected_length)
    {
        return false;
    }
    let mut buffer = Vec::new();
    let mut checked = 0;
    for chunk in chunks {
        if chunk.length == 0 || chunk.length > super::CHUNK {
            return false;
        }
        buffer.resize(chunk.length, 0);
        if file.read_exact(&mut buffer).is_err()
            || Sha256::digest(&buffer).as_slice() != chunk.digest
        {
            return false;
        }
        checked += chunk.length as u64;
    }
    checked == expected_length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopens_after_file_was_published_before_database_commit() {
        let root = tempfile::tempdir().unwrap();
        let directory = fs::canonicalize(root.path()).unwrap();
        let bytes = b"pending transfer";
        let record = Record::new(
            Transfer {
                id: "a".repeat(48),
                name: "file.txt".into(),
                total_bytes: bytes.len() as u64,
                transferred_bytes: 0,
                direction: Direction::Upload,
                status: TransferStatus::Waiting,
            },
            directory.clone(),
            Vec::new(),
            Vec::new(),
        );
        let store = Store::open(&directory).unwrap();
        let id = &record.transfer.id;
        store.create(&record).unwrap();
        let stage = record.pending_path().unwrap();
        fs::write(&stage, bytes).unwrap();
        store.commit_chunk(id, 0, bytes).unwrap();
        let filename = "file.txt";
        let target = directory.join(filename);
        store.set_target(id, Some(filename)).unwrap();
        fs::rename(stage, &target).unwrap();
        drop(store);

        let store = Store::open(&directory).unwrap();
        let record = store.get(id).unwrap();
        assert_eq!(record.transfer.status, TransferStatus::Complete);
        assert_eq!(fs::read(target).unwrap(), bytes);
        assert!(store.chunks(id).unwrap().is_empty());
    }
}
