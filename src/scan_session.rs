//! Restartable, commit-bound metadata ingestion. Rows are durable pending work, not authenticated messages.
use crate::media::{Commit, Manifest, UsbConfig};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
const CHUNK: usize = 1024 * 1024;
const FORMAT: &str = "ffusb/3.1";
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    offset: u64,
    lines: u64,
    partial: Vec<u8>,
    skipping: bool,
    done: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub bytes: usize,
    pub lines: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            bytes: 10 * CHUNK,
            lines: 2000,
        }
    }
}
#[derive(Debug)]
pub struct Batch {
    pub bytes_read: usize,
    pub physical_lines: usize,
    pub next_byte: u64,
    pub has_more: bool,
    pub queued: usize,
}
fn digest(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
fn dir(p: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(p)?.file_type().is_dir(),
        "unsafe directory"
    );
    Ok(())
}
fn regular(p: &Path) -> Result<File> {
    ensure!(
        fs::symlink_metadata(p)?.file_type().is_file(),
        "unsafe file"
    );
    Ok(File::open(p)?)
}
fn read_small(p: &Path, limit: usize) -> Result<Vec<u8>> {
    let f = regular(p)?;
    ensure!(
        f.metadata()?.len() <= limit as u64,
        "control file too large"
    );
    let mut b = Vec::new();
    f.take(limit as u64 + 1).read_to_end(&mut b)?;
    ensure!(b.len() <= limit, "control file too large");
    Ok(b)
}
fn validate(
    root: &Path,
    expected: &Commit,
    stream: &str,
) -> Result<(PathBuf, crate::media::Stream)> {
    ensure!(
        matches!(stream, "users" | "index" | "receipts"),
        "unknown stream"
    );
    dir(root)?;
    let now: Commit = serde_json::from_slice(&read_small(&root.join("COMMIT.json"), CHUNK)?)?;
    ensure!(
        &now == expected && now.format == FORMAT && now.generation > 0,
        "commit changed"
    );
    let d = root.join(format!("gen_{:06}", now.generation));
    dir(&d)?;
    dir(&d.join("meta"))?;
    let raw = read_small(&d.join("manifest.json"), CHUNK)?;
    ensure!(digest(&raw) == now.commit_id, "manifest hash mismatch");
    let m: Manifest = serde_json::from_slice(&raw)?;
    ensure!(
        serde_jcs::to_vec(&m)? == raw
            && m.format == FORMAT
            && m.usb_uuid == now.usb_uuid
            && m.generation == now.generation,
        "manifest mismatch"
    );
    ensure!(m.streams.len() == 3, "invalid streams");
    for (s, n) in m.streams.iter().zip(["users", "index", "receipts"]) {
        ensure!(s.name == format!("meta/{n}.jsonl"), "invalid stream order");
        ensure!(
            s.chunks.len() as u64 == (s.bytes + CHUNK as u64 - 1) / CHUNK as u64,
            "invalid chunk count"
        );
    }
    let raw_config = read_small(&d.join("usb_config.json"), CHUNK)?;
    ensure!(
        digest(&raw_config) == m.config_hash,
        "configuration hash mismatch"
    );
    let config: UsbConfig = serde_json::from_slice(&raw_config)?;
    config.verify().map_err(anyhow::Error::new)?;
    ensure!(config.usb_uuid == now.usb_uuid, "wrong usb identity");
    let s = m
        .streams
        .into_iter()
        .find(|s| s.name == format!("meta/{stream}.jsonl"))
        .context("missing stream")?;
    Ok((d.join(&s.name), s))
}
/// Install private scan tables. Rows remain pending until the application processes them transactionally.
pub fn install(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS scan_cursors (usb_uuid TEXT NOT NULL, commit_id TEXT NOT NULL, stream TEXT NOT NULL, state BLOB NOT NULL, PRIMARY KEY(usb_uuid,commit_id,stream)); CREATE TABLE IF NOT EXISTS scan_pending (usb_uuid TEXT NOT NULL, commit_id TEXT NOT NULL, stream TEXT NOT NULL, line INTEGER NOT NULL, raw BLOB NOT NULL, PRIMARY KEY(usb_uuid,commit_id,stream,line));")?;
    Ok(())
}
/// Verifies each actual 1 MiB block read against the current manifest. One transaction stores
/// all accepted raw rows as pending work and advances the cursor; bad/oversize physical rows still consume budget.
pub fn scan_batch(
    db: &Connection,
    root: &Path,
    commit: &Commit,
    stream: &str,
    budget: Budget,
) -> Result<Batch> {
    ensure!(
        budget.lines > 0 && budget.bytes >= CHUNK,
        "budget must allow one verification block"
    );
    install(db)?;
    let (path, entry) = validate(root, commit, stream)?;
    let mut f = regular(&path)?;
    ensure!(f.metadata()?.len() == entry.bytes, "stream length mismatch");
    let tx = db.unchecked_transaction()?;
    let bytes: Option<Vec<u8>> = tx
        .query_row(
            "SELECT state FROM scan_cursors WHERE usb_uuid=?1 AND commit_id=?2 AND stream=?3",
            params![commit.usb_uuid, commit.commit_id, stream],
            |r| r.get(0),
        )
        .optional()?;
    let mut state: State = match bytes {
        Some(b) => serde_json::from_slice(&b)?,
        None => State::default(),
    };
    ensure!(
        state.offset <= entry.bytes
            && state.partial.len() < 32768
            && !(state.skipping && !state.partial.is_empty()),
        "invalid cursor"
    );
    let limit = match stream {
        "users" => 2048,
        "index" => 32768,
        _ => 1024,
    };
    let mut read = 0;
    let mut count = 0;
    let mut queued = 0;
    while state.offset < entry.bytes && count < budget.lines {
        let block_index = (state.offset / CHUNK as u64) as usize;
        let block_start = block_index as u64 * CHUNK as u64;
        let n = ((entry.bytes - block_start) as usize).min(CHUNK);
        if read + n > budget.bytes {
            break;
        }
        let mut block = vec![0; n];
        f.seek(SeekFrom::Start(block_start))?;
        f.read_exact(&mut block)?;
        read += n;
        ensure!(
            digest(&block) == entry.chunks[block_index],
            "metadata chunk mismatch"
        );
        let from = (state.offset - block_start) as usize;
        for &byte in &block[from..] {
            state.offset += 1;
            if byte == b'\n' {
                state.lines += 1;
                count += 1;
                if !state.skipping {
                    tx.execute("INSERT INTO scan_pending(usb_uuid,commit_id,stream,line,raw) VALUES(?1,?2,?3,?4,?5)",params![commit.usb_uuid,commit.commit_id,stream,state.lines as i64,&state.partial])?;
                    queued += 1;
                }
                state.partial.clear();
                state.skipping = false;
                if count == budget.lines {
                    break;
                }
            } else if !state.skipping {
                state.partial.push(byte);
                if state.partial.len() >= limit {
                    state.partial.clear();
                    state.skipping = true;
                }
            }
        }
    }
    if state.offset == entry.bytes {
        ensure!(
            state.partial.is_empty() && !state.skipping,
            "unterminated stream"
        );
        ensure!(state.lines == entry.lines, "line count mismatch");
        state.done = true;
    }
    // Revalidate the commit pointer before committing pending work and cursor.
    let current: Commit = serde_json::from_slice(&read_small(&root.join("COMMIT.json"), CHUNK)?)?;
    ensure!(&current == commit, "commit changed during batch");
    tx.execute("INSERT INTO scan_cursors(usb_uuid,commit_id,stream,state) VALUES(?1,?2,?3,?4) ON CONFLICT(usb_uuid,commit_id,stream) DO UPDATE SET state=excluded.state",params![commit.usb_uuid,commit.commit_id,stream,serde_json::to_vec(&state)?])?;
    tx.commit()?;
    Ok(Batch {
        bytes_read: read,
        physical_lines: count,
        next_byte: state.offset,
        has_more: !state.done,
        queued,
    })
}
/// True only after all three streams are exhausted and application pending work has been handled.
/// The application must also verify every referenced payload before publication.
pub fn ready_to_publish(db: &Connection, commit: &Commit) -> Result<bool> {
    for s in ["users", "index", "receipts"] {
        let b: Option<Vec<u8>> = db
            .query_row(
                "SELECT state FROM scan_cursors WHERE usb_uuid=?1 AND commit_id=?2 AND stream=?3",
                params![commit.usb_uuid, commit.commit_id, s],
                |r| r.get(0),
            )
            .optional()?;
        let Some(b) = b else { return Ok(false) };
        let state: State = serde_json::from_slice(&b)?;
        if !state.done {
            return Ok(false);
        }
    }
    let pending: i64 = db.query_row(
        "SELECT count(*) FROM scan_pending WHERE usb_uuid=?1 AND commit_id=?2",
        params![commit.usb_uuid, commit.commit_id],
        |r| r.get(0),
    )?;
    Ok(pending == 0)
}
/// Invoke application ingestion and remove the pending row in the same caller-owned SQLite transaction.
pub fn pending_rows(db: &Connection, commit: &Commit, stream: &str) -> Result<Vec<(i64, Vec<u8>)>> {
    let mut stmt=db.prepare("SELECT line,raw FROM scan_pending WHERE usb_uuid=?1 AND commit_id=?2 AND stream=?3 ORDER BY line")?;
    let rows = stmt.query_map(params![commit.usb_uuid, commit.commit_id, stream], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
pub fn acknowledge(
    tx: &rusqlite::Transaction<'_>,
    commit: &Commit,
    stream: &str,
    line: i64,
) -> Result<()> {
    ensure!(
        tx.execute(
            "DELETE FROM scan_pending WHERE usb_uuid=?1 AND commit_id=?2 AND stream=?3 AND line=?4",
            params![commit.usb_uuid, commit.commit_id, stream, line]
        )? == 1,
        "pending row missing"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{self, Snapshot};
    use ed25519_dalek::SigningKey;
    #[test]
    fn restart_reaches_record_2001_and_blocks_publication() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("usb");
        fs::create_dir(&root).unwrap();
        let key = SigningKey::from_bytes(&[22; 32]);
        let cfg = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let mut snap = Snapshot::default();
        for i in 0..2001 {
            snap.users
                .push(serde_json::json!({"pk_fp":format!("{i:064x}")}));
        }
        let c = media::publish(
            &root,
            None,
            Some(&serde_jcs::to_vec(&cfg).unwrap()),
            &snap,
            true,
            || true,
        )
        .unwrap();
        let db_path = t.path().join("node.sqlite");
        {
            let mut db = Connection::open(&db_path).unwrap();
            let batch = scan_batch(&mut db, &root, &c, "users", Budget::default()).unwrap();
            assert_eq!(batch.physical_lines, 2000);
            assert!(batch.has_more);
            assert!(!ready_to_publish(&db, &c).unwrap());
        }
        {
            let mut db = Connection::open(&db_path).unwrap();
            let batch = scan_batch(&mut db, &root, &c, "users", Budget::default()).unwrap();
            assert_eq!(batch.physical_lines, 1);
            assert!(!batch.has_more);
            let rows = pending_rows(&db, &c, "users").unwrap();
            assert_eq!(rows.len(), 2001);
            assert_eq!(rows.last().unwrap().0, 2001);
            assert!(!ready_to_publish(&db, &c).unwrap());
        }
    }
    #[test]
    fn corrupted_block_does_not_advance_cursor() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("usb");
        fs::create_dir(&root).unwrap();
        let key = SigningKey::from_bytes(&[23; 32]);
        let cfg = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let mut snap = Snapshot::default();
        snap.users.push(serde_json::json!({"pk_fp":"1".repeat(64)}));
        let c = media::publish(
            &root,
            None,
            Some(&serde_jcs::to_vec(&cfg).unwrap()),
            &snap,
            true,
            || true,
        )
        .unwrap();
        let path = root.join("gen_000001/meta/users.jsonl");
        let mut b = fs::read(&path).unwrap();
        b[0] ^= 1;
        fs::write(path, b).unwrap();
        let mut db = Connection::open_in_memory().unwrap();
        assert!(scan_batch(&mut db, &root, &c, "users", Budget::default()).is_err());
        assert!(pending_rows(&db, &c, "users").unwrap().is_empty());
    }
}
