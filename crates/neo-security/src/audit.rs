//! Append-only, hash-chained audit log (master plan §13, §27).
//!
//! Each JSONL line carries the previous line's hash; editing or deleting any earlier
//! line breaks the chain and [`AuditLog::verify`] reports where.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use neo_core::Tier;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("audit log io ({path}): {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("audit log line {line} is not valid JSON: {reason}")]
    Corrupt { line: usize, reason: String },
    #[error("audit chain broken at line {line}: {reason}")]
    Tampered { line: usize, reason: String },
}

/// What a caller supplies; the log fills in id, timestamp and hashes.
#[derive(Debug, Clone)]
pub struct NewAuditEntry {
    pub task_id: Option<String>,
    pub tool: String,
    pub args: Value,
    pub tier: Tier,
    pub ok: bool,
    pub result_summary: String,
    /// "auto", "user", "user:remembered", "denied".
    pub approved_by: String,
    pub undo_receipt: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub ts: u64,
    pub task_id: Option<String>,
    pub tool: String,
    pub args: Value,
    pub tier: Tier,
    pub ok: bool,
    pub result_hash: String,
    pub approved_by: String,
    pub undo_receipt: Option<Value>,
    pub prev_hash: String,
    pub hash: String,
}

impl AuditEntry {
    fn compute_hash(&self) -> String {
        let mut body = self.clone();
        body.hash = String::new();
        let bytes = serde_json::to_vec(&body).expect("audit entry always serializes");
        hex::encode(Sha256::digest(&bytes))
    }
}

pub struct AuditLog {
    path: PathBuf,
    last_hash: String,
    file: File,
}

impl AuditLog {
    /// Open (creating if needed). Fails if the existing chain is broken, so tampering is
    /// noticed at startup rather than silently extended.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AuditError> {
        let path = path.as_ref().to_path_buf();
        let io = |source| AuditError::Io {
            path: path.clone(),
            source,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let last_hash = match File::open(&path) {
            Ok(_) => Self::verify_file(&path)?.1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => GENESIS.to_string(),
            Err(e) => return Err(io(e)),
        };
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io)?;
        Ok(Self {
            path,
            last_hash,
            file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&mut self, e: NewAuditEntry) -> Result<AuditEntry, AuditError> {
        let mut entry = AuditEntry {
            id: uuid::Uuid::new_v4().to_string(),
            ts: neo_core::now_ms(),
            task_id: e.task_id,
            tool: e.tool,
            args: e.args,
            tier: e.tier,
            ok: e.ok,
            result_hash: hex::encode(Sha256::digest(e.result_summary.as_bytes())),
            approved_by: e.approved_by,
            undo_receipt: e.undo_receipt,
            prev_hash: self.last_hash.clone(),
            hash: String::new(),
        };
        entry.hash = entry.compute_hash();
        let mut line = serde_json::to_vec(&entry).expect("audit entry always serializes");
        line.push(b'\n');
        let io = |source| AuditError::Io {
            path: self.path.clone(),
            source,
        };
        self.file.write_all(&line).map_err(io)?;
        self.file.flush().map_err(io)?;
        self.last_hash = entry.hash.clone();
        Ok(entry)
    }

    /// Check the whole chain; returns the number of entries.
    pub fn verify(&self) -> Result<usize, AuditError> {
        Self::verify_file(&self.path).map(|(n, _)| n)
    }

    pub fn entries(&self) -> Result<Vec<AuditEntry>, AuditError> {
        read_entries(&self.path)
    }

    fn verify_file(path: &Path) -> Result<(usize, String), AuditError> {
        let mut prev = GENESIS.to_string();
        let entries = read_entries(path)?;
        for (i, e) in entries.iter().enumerate() {
            let line = i + 1;
            if e.prev_hash != prev {
                return Err(AuditError::Tampered {
                    line,
                    reason: "prev_hash does not match previous entry".into(),
                });
            }
            if e.compute_hash() != e.hash {
                return Err(AuditError::Tampered {
                    line,
                    reason: "entry contents do not match its hash".into(),
                });
            }
            prev = e.hash.clone();
        }
        Ok((entries.len(), prev))
    }
}

fn read_entries(path: &Path) -> Result<Vec<AuditEntry>, AuditError> {
    let f = File::open(path).map_err(|source| AuditError::Io {
        path: path.into(),
        source,
    })?;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line.map_err(|source| AuditError::Io {
            path: path.into(),
            source,
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let e = serde_json::from_str(&line).map_err(|err| AuditError::Corrupt {
            line: i + 1,
            reason: err.to_string(),
        })?;
        out.push(e);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(tool: &str) -> NewAuditEntry {
        NewAuditEntry {
            task_id: None,
            tool: tool.into(),
            args: json!({"x": 1}),
            tier: Tier::Reversible,
            ok: true,
            result_summary: "done".into(),
            approved_by: "auto".into(),
            undo_receipt: None,
        }
    }

    #[test]
    fn chain_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("audit.jsonl");
        let mut log = AuditLog::open(&p).unwrap();
        let a = log.append(entry("a")).unwrap();
        assert_eq!(a.prev_hash, GENESIS);
        drop(log);
        let mut log = AuditLog::open(&p).unwrap();
        let b = log.append(entry("b")).unwrap();
        assert_eq!(b.prev_hash, a.hash);
        assert_eq!(log.verify().unwrap(), 2);
    }

    #[test]
    fn detects_edited_entry() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("audit.jsonl");
        let mut log = AuditLog::open(&p).unwrap();
        log.append(entry("files.move")).unwrap();
        log.append(entry("apps.open")).unwrap();
        drop(log);
        let text = std::fs::read_to_string(&p)
            .unwrap()
            .replacen("files.move", "files.mov3", 1);
        std::fs::write(&p, text).unwrap();
        let err = AuditLog::open(&p)
            .err()
            .expect("tampering must be detected");
        assert!(matches!(err, AuditError::Tampered { line: 1, .. }), "{err}");
    }

    #[test]
    fn detects_deleted_entry() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("audit.jsonl");
        let mut log = AuditLog::open(&p).unwrap();
        for t in ["a", "b", "c"] {
            log.append(entry(t)).unwrap();
        }
        drop(log);
        let text = std::fs::read_to_string(&p).unwrap();
        let kept: Vec<&str> = text
            .lines()
            .enumerate()
            .filter(|(i, _)| *i != 1)
            .map(|(_, l)| l)
            .collect();
        std::fs::write(&p, kept.join("\n")).unwrap();
        assert!(matches!(
            AuditLog::open(&p),
            Err(AuditError::Tampered { line: 2, .. })
        ));
    }

    #[test]
    fn result_is_hashed_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = AuditLog::open(dir.path().join("a.jsonl")).unwrap();
        let mut e = entry("notes.add");
        e.result_summary = "secret note text".into();
        log.append(e).unwrap();
        let raw = std::fs::read_to_string(log.path()).unwrap();
        assert!(!raw.contains("secret note text"));
    }
}
