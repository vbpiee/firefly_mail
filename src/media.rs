//! Durable, two-generation removable-media snapshots.
//! Callers must hold an exclusive per-volume session and authenticate imported records.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const FORMAT: &str = "ffusb/3.1";
const CHUNK: usize = 1024 * 1024;
pub const DEFAULT_USB_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_SNAPSHOT_PAYLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_CORE_USB_PAYLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_CORE_SNAPSHOT_PAYLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub fn max_snapshot_payload_bytes(usb_type: &str) -> u64 {
    if usb_type == "CORE_NODE" {
        MAX_CORE_SNAPSHOT_PAYLOAD_BYTES
    } else {
        MAX_SNAPSHOT_PAYLOAD_BYTES
    }
}

/// Detect the underlying filesystem name (e.g. "exfat", "NTFS", "FAT32") for `path` without extra crates.
pub fn detect_filesystem_type(path: &Path) -> Option<String> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetVolumePathNameW(
                lpszFileName: *const u16,
                lpszVolumePathName: *mut u16,
                cchBufferLength: u32,
            ) -> i32;
            fn GetVolumeInformationW(
                lpRootPathName: *const u16,
                lpVolumeNameBuffer: *mut u16,
                nVolumeNameSize: u32,
                lpVolumeSerialNumber: *mut u32,
                lpMaximumComponentLength: *mut u32,
                lpFileSystemFlags: *mut u32,
                lpFileSystemNameBuffer: *mut u16,
                nFileSystemNameSize: u32,
            ) -> i32;
        }
        let target = fs::canonicalize(probe).unwrap_or_else(|_| probe.to_path_buf());
        let mut wide: Vec<u16> = target.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut root_buf = [0u16; 512];
        let root_ok = unsafe {
            GetVolumePathNameW(wide.as_ptr(), root_buf.as_mut_ptr(), root_buf.len() as u32)
        };
        if root_ok == 0 {
            return None;
        }
        let mut fs_buf = [0u16; 128];
        let info_ok = unsafe {
            GetVolumeInformationW(
                root_buf.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        if info_ok == 0 {
            return None;
        }
        let len = fs_buf.iter().position(|&c| c == 0).unwrap_or(fs_buf.len());
        return Some(String::from_utf16_lossy(&fs_buf[..len]));
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;
        let target = fs::canonicalize(probe).unwrap_or_else(|_| probe.to_path_buf());
        let c_path = CString::new(target.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        let fs_type = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) };
        return Some(fs_type.to_string_lossy().into_owned());
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let target = fs::canonicalize(probe).unwrap_or_else(|_| probe.to_path_buf());
        let target_str = target.to_string_lossy();
        if let Ok(mounts) = fs::read_to_string("/proc/self/mounts") {
            let mut best: Option<(usize, String)> = None;
            for line in mounts.lines() {
                let mut parts = line.split_whitespace();
                let _dev = parts.next();
                let Some(mp_raw) = parts.next() else { continue };
                let Some(fs_type) = parts.next() else { continue };
                let mp = mp_raw.replace("\\040", " ");
                let matched = target_str == mp
                    || mp == "/"
                    || (target_str.starts_with(&mp)
                        && target_str.as_bytes().get(mp.len()) == Some(&b'/'));
                if matched && best.as_ref().is_none_or(|(len, _)| mp.len() >= *len) {
                    best = Some((mp.len(), fs_type.to_owned()));
                }
            }
            if let Some((_, fstype)) = best {
                if fstype != "fuseblk" {
                    return Some(fstype);
                }
            }
        }
        let c_path = CString::new(target.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } == 0 {
            if stat.f_type == 0x5346_544e {
                return Some("ntfs".into());
            }
            if stat.f_type == 0x2011_BAB0 {
                return Some("exfat".into());
            }
            if stat.f_type == 0x4d44 {
                return Some("vfat".into());
            }
        }
        return None;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = probe;
        None
    }
}

/// Validate filesystem compatibility before initializing a new USB volume.
pub fn validate_init_filesystem(kind: &str, fs_name: Option<&str>) -> std::result::Result<(), String> {
    if kind == "CORE_NODE"
        && fs_name.is_some_and(|name| name.to_ascii_lowercase().contains("ntfs"))
    {
        return Err(
            "检测到当前 U 盘文件系统为 NTFS，macOS 等跨平台设备默认无法写入，不适合作为骨干 U 盘。建议先备份盘内文件并将 U 盘格式化为 exFAT 后再初始化骨干 U 盘。"
                .into(),
        );
    }
    Ok(())
}
type Result<T> = std::result::Result<T, MediaError>;
#[derive(Debug)]
pub enum MediaError {
    Io(std::io::Error),
    Invalid(String),
    ReadOnly,
    Incomplete,
    Conflict,
    Space,
}
impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for MediaError {}
impl From<std::io::Error> for MediaError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
fn bad(s: &str) -> MediaError {
    MediaError::Invalid(s.into())
}
fn hash(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
fn jcs<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_jcs::to_vec(v).map_err(|_| bad("invalid JSON"))
}
fn parse<T: for<'a> Deserialize<'a>>(b: &[u8]) -> Result<T> {
    serde_json::from_slice(b).map_err(|_| bad("invalid JSON"))
}
fn fp(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn regular(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    if !m.file_type().is_file() {
        return Err(bad("not a regular file"));
    }
    Ok(())
}
fn directory(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    if !m.file_type().is_dir() {
        return Err(bad("not a directory"));
    }
    Ok(())
}
fn read_limited(p: &Path, max: u64) -> Result<Vec<u8>> {
    regular(p)?;
    let f = File::open(p)?;
    if f.metadata()?.len() > max {
        return Err(bad("file exceeds limit"));
    }
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b)?;
    if b.len() as u64 > max {
        return Err(bad("file exceeds limit"));
    }
    Ok(b)
}
#[cfg(not(windows))]
fn sync_dir(p: &Path) -> Result<()> {
    File::open(p)?.sync_all()?;
    Ok(())
}
// Windows cannot flush a directory through a standard file handle. File data is
// flushed individually and final names are published via write-through moves.
#[cfg(windows)]
fn sync_dir(p: &Path) -> Result<()> {
    directory(p)
}

#[cfg(not(windows))]
fn publish_rename(source: &Path, destination: &Path) -> Result<()> {
    Ok(fs::rename(source, destination)?)
}

#[cfg(windows)]
fn publish_rename(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    let wide = |path: &Path| -> Result<Vec<u16>> {
        let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return Err(bad("invalid path"));
        }
        value.push(0);
        Ok(value)
    };
    let from = wide(source)?;
    let to = wide(destination)?;
    const REPLACE_EXISTING: u32 = 1;
    const WRITE_THROUGH: u32 = 8;
    // Both buffers are null-terminated and live for the duration of the call.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), REPLACE_EXISTING | WRITE_THROUGH) };
    if moved == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn write(p: &Path, b: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(p)?;
    f.write_all(b)?;
    f.sync_all()?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsbConfig {
    pub format: String,
    pub usb_uuid: String,
    pub owner_pk: String,
    pub usb_type: String,
    pub revision: u64,
    pub bound_mail_fps: Vec<String>,
    pub signature: String,
}
impl UsbConfig {
    pub fn signed(
        key: &SigningKey,
        usb_type: &str,
        revision: u64,
        bound_mail_fps: Vec<String>,
    ) -> Result<Self> {
        let pk = key.verifying_key().to_bytes();
        let mut id = b"FF_USB31".to_vec();
        id.extend(pk);
        let mut c = Self {
            format: FORMAT.into(),
            usb_uuid: hash(&id),
            owner_pk: URL_SAFE_NO_PAD.encode(pk),
            usb_type: usb_type.into(),
            revision,
            bound_mail_fps,
            signature: String::new(),
        };
        c.validate_fields()?;
        let mut msg = b"FF_USB_CFG31\0".to_vec();
        msg.extend(c.unsigned()?);
        c.signature = URL_SAFE_NO_PAD.encode(key.sign(&msg).to_bytes());
        Ok(c)
    }
    fn unsigned(&self) -> Result<Vec<u8>> {
        let mut v = serde_json::to_value(self).map_err(|_| bad("config"))?;
        v.as_object_mut().unwrap().remove("signature");
        jcs(&v)
    }
    fn validate_fields(&self) -> Result<()> {
        if self.format != FORMAT
            || self.revision == 0
            || self.revision > 9_007_199_254_740_991
            || !matches!(self.usb_type.as_str(), "FIREFLY_NODE" | "CORE_NODE")
            || (self.usb_type == "CORE_NODE" && !self.bound_mail_fps.is_empty())
            || self.bound_mail_fps.iter().any(|s| !fp(s))
            || self.bound_mail_fps.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(bad("config fields"));
        }
        Ok(())
    }
    pub fn verify(&self) -> Result<()> {
        self.validate_fields()?;
        let pk: [u8; 32] = URL_SAFE_NO_PAD
            .decode(&self.owner_pk)
            .map_err(|_| bad("owner key"))?
            .try_into()
            .map_err(|_| bad("owner key"))?;
        if URL_SAFE_NO_PAD.encode(pk) != self.owner_pk {
            return Err(bad("owner key encoding"));
        }
        let mut id = b"FF_USB31".to_vec();
        id.extend(pk);
        if hash(&id) != self.usb_uuid {
            return Err(bad("usb uuid"));
        }
        let sig = URL_SAFE_NO_PAD
            .decode(&self.signature)
            .map_err(|_| bad("signature"))?;
        let sig = Signature::from_slice(&sig).map_err(|_| bad("signature"))?;
        let mut msg = b"FF_USB_CFG31\0".to_vec();
        msg.extend(self.unsigned()?);
        VerifyingKey::from_bytes(&pk)
            .map_err(|_| bad("key"))?
            .verify(&msg, &sig)
            .map_err(|_| bad("signature"))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub format: String,
    pub usb_uuid: String,
    pub generation: u64,
    pub commit_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub name: String,
    pub bytes: u64,
    pub lines: u64,
    pub chunks: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub usb_uuid: String,
    pub generation: u64,
    pub parent_commit: Option<String>,
    pub config_hash: String,
    pub streams: Vec<Stream>,
}
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub users: Vec<Value>,
    pub index: Vec<Value>,
    pub receipts: Vec<Value>,
    pub payloads: BTreeMap<String, Vec<u8>>,
}
#[derive(Debug, Clone)]
pub struct Recovered {
    pub commit: Commit,
    pub config: UsbConfig,
    pub config_bytes: Vec<u8>,
    pub snapshot: Snapshot,
    pub read_only: bool,
}
#[derive(Debug, Clone)]
pub struct RecoveredMeta {
    pub commit: Commit,
    pub config: UsbConfig,
    pub config_bytes: Vec<u8>,
    pub read_only: bool,
}
#[derive(Debug, Clone)]
pub struct RecoveredIndex {
    pub commit: Commit,
    pub config: UsbConfig,
    pub config_bytes: Vec<u8>,
    pub users: Vec<Value>,
    pub index: Vec<Value>,
    pub receipts: Vec<Value>,
    pub payload_lens: BTreeMap<String, u64>,
    pub gen_dir: PathBuf,
    pub read_only: bool,
}
pub struct SnapshotMeta<'a> {
    pub users: &'a [Value],
    pub index: &'a [Value],
    pub receipts: &'a [Value],
    pub payload_lens: &'a BTreeMap<String, u64>,
}
pub enum PayloadData<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
    CopyFile(PathBuf),
}
pub struct PreviousMeta<'a> {
    pub commit: &'a Commit,
    pub config: &'a UsbConfig,
    pub config_bytes: &'a [u8],
    pub users: &'a [Value],
    pub index: &'a [Value],
    pub receipts: &'a [Value],
    pub payload_lens: &'a BTreeMap<String, u64>,
    pub read_only: bool,
}
fn line_key(v: &Value, stream: &str) -> Result<String> {
    let s = match stream {
        "users" => v.get("pk_fp").and_then(Value::as_str),
        "index" => v
            .get("header")
            .and_then(|h| h.get("mail_id"))
            .and_then(Value::as_str),
        "receipts" => None,
        _ => None,
    };
    if stream == "receipts" {
        let a = v
            .get("target_mail_id")
            .and_then(Value::as_str)
            .ok_or(bad("receipt id"))?;
        let b = v
            .get("receiver_fp")
            .and_then(Value::as_str)
            .ok_or(bad("receipt fp"))?;
        if !fp(a) || !fp(b) {
            return Err(bad("receipt key"));
        }
        return Ok(format!("{a}:{b}"));
    }
    let s = s.ok_or(bad("record key"))?;
    if !fp(s) {
        return Err(bad("record key"));
    }
    Ok(s.into())
}
fn payload_path(base: &Path, id: &str) -> Result<PathBuf> {
    if !fp(id) {
        return Err(bad("payload id"));
    }
    let d = base.join("payloads");
    directory(&d)?;
    let d = d.join(&id[..2]);
    directory(&d)?;
    Ok(d.join(format!("{id}.ffm")))
}
/// Locate an existing verified payload file inside a generation directory without reading it into RAM.
pub fn payload_file_path(gen_dir: &Path, id: &str) -> Result<PathBuf> {
    let p = payload_path(gen_dir, id)?;
    regular(&p)?;
    Ok(p)
}
/// Read and verify one single payload file on demand (at most 20 MiB).
pub fn read_payload_from_gen(
    gen_dir: &Path,
    id: &str,
    expected_size: u64,
    expected_hash: &str,
) -> Result<Vec<u8>> {
    let p = payload_path(gen_dir, id)?;
    let bytes = read_limited(&p, 20 * CHUNK as u64)?;
    if bytes.len() as u64 != expected_size || hash(&bytes) != expected_hash {
        return Err(bad("payload mismatch"));
    }
    Ok(bytes)
}
fn copy_and_verify_payload_file(
    src: &Path,
    dst: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Result<()> {
    regular(src)?;
    let mut input = File::open(src)?;
    let meta_len = input.metadata()?.len();
    if meta_len > 20 * CHUNK as u64 || meta_len != expected_size {
        return Err(bad("payload mismatch"));
    }
    let mut output = OpenOptions::new().write(true).create_new(true).open(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        written = written.checked_add(n as u64).ok_or(bad("payload total"))?;
        if written > 20 * CHUNK as u64 {
            return Err(bad("file exceeds limit"));
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    if written != expected_size || hex::encode(hasher.finalize()) != expected_hash {
        return Err(bad("payload mismatch"));
    }
    output.sync_all()?;
    Ok(())
}
fn check_index_meta(v: &Value, payload_lens: &BTreeMap<String, u64>) -> Result<()> {
    let role = v.get("role").and_then(Value::as_str).ok_or(bad("role"))?;
    let h = v.get("header").ok_or(bad("header"))?;
    if v.as_object().map(|o| o.len()) != Some(2) || !matches!(role, "CARRY" | "EVIDENCE") {
        return Err(bad("index row"));
    }
    let id = line_key(v, "index")?;
    if role == "CARRY" {
        let Some(&len) = payload_lens.get(&id) else {
            return Err(bad("missing payload"));
        };
        let expected_size = h.get("payload_size").and_then(Value::as_u64);
        let expected_hash = h.get("payload_hash").and_then(Value::as_str);
        if expected_size != Some(len)
            || len > 20 * CHUNK as u64
            || !expected_hash.is_some_and(fp)
        {
            return Err(bad("payload mismatch"));
        }
    }
    Ok(())
}
fn check_index(v: &Value, payloads: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    let role = v.get("role").and_then(Value::as_str).ok_or(bad("role"))?;
    let h = v.get("header").ok_or(bad("header"))?;
    if v.as_object().map(|o| o.len()) != Some(2) || !matches!(role, "CARRY" | "EVIDENCE") {
        return Err(bad("index row"));
    }
    let id = line_key(v, "index")?;
    if role == "CARRY" {
        let p = payloads.get(&id).ok_or(bad("missing payload"))?;
        if h.get("payload_size").and_then(Value::as_u64) != Some(p.len() as u64)
            || h.get("payload_hash").and_then(Value::as_str) != Some(hash(p).as_str())
        {
            return Err(bad("payload mismatch"));
        }
    }
    Ok(())
}
fn decode_rows(bytes: &[u8], name: &str) -> Result<Vec<Value>> {
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        return Err(bad("unterminated stream"));
    }
    let mut out = Vec::new();
    let mut prev = None;
    for line in bytes
        .split(|b| *b == b'\n')
        .take(bytes.iter().filter(|b| **b == b'\n').count())
    {
        let limit = match name {
            "users" => 2048,
            "index" => 32768,
            _ => 1024,
        };
        if line.len() + 1 > limit {
            return Err(bad("oversize row"));
        }
        let v: Value = parse(line)?;
        if jcs(&v)? != line {
            return Err(bad("non-canonical or duplicate JSON fields"));
        }
        let k = line_key(&v, name)?;
        if prev.as_ref().is_some_and(|p: &String| p >= &k) {
            return Err(bad("unsorted or duplicate"));
        }
        prev = Some(k);
        out.push(v);
    }
    Ok(out)
}
fn rows(v: &[Value], name: &str) -> Result<Vec<u8>> {
    let mut pairs = BTreeMap::new();
    for row in v {
        let k = line_key(row, name)?;
        if let Some(old) = pairs.insert(k, row) {
            if old != row {
                return Err(MediaError::Conflict);
            }
        }
    }
    let mut b = Vec::new();
    for row in pairs.values() {
        let x = jcs(row)?;
        let limit = match name {
            "users" => 2048,
            "index" => 32768,
            _ => 1024,
        };
        if x.len() + 1 > limit {
            return Err(bad("oversize row"));
        }
        b.extend(x);
        b.push(b'\n');
    }
    Ok(b)
}
fn load_verified_streams(
    root: &Path,
    c: &Commit,
) -> Result<(PathBuf, UsbConfig, Vec<u8>, Vec<Value>, Vec<Value>, Vec<Value>)> {
    if c.format != FORMAT || !fp(&c.usb_uuid) || !fp(&c.commit_id) || c.generation == 0 {
        return Err(bad("commit"));
    }
    let dir = root.join(format!("gen_{:06}", c.generation));
    directory(&dir)?;
    directory(&dir.join("meta"))?;
    let mb = read_limited(&dir.join("manifest.json"), CHUNK as u64)?;
    if mb.len() > CHUNK || hash(&mb) != c.commit_id {
        return Err(bad("manifest hash"));
    }
    let m: Manifest = parse(&mb)?;
    if jcs(&m)? != mb
        || m.format != FORMAT
        || m.usb_uuid != c.usb_uuid
        || m.generation != c.generation
        || (m.generation == 1 && m.parent_commit.is_some())
        || (m.generation > 1 && !m.parent_commit.as_ref().is_some_and(|x| fp(x)))
    {
        return Err(bad("manifest"));
    }
    let cb = read_limited(&dir.join("usb_config.json"), CHUNK as u64)?;
    if hash(&cb) != m.config_hash {
        return Err(bad("config hash"));
    }
    let config: UsbConfig = parse(&cb)?;
    config.verify()?;
    if config.usb_uuid != c.usb_uuid {
        return Err(bad("config identity"));
    }
    if m.streams.len() != 3 {
        return Err(bad("streams"));
    }
    let mut sets = Vec::new();
    for (s, n) in m.streams.iter().zip(["users", "index", "receipts"]) {
        if s.name != format!("meta/{n}.jsonl") {
            return Err(bad("stream name"));
        }
        if s.bytes > 128 * CHUNK as u64 {
            return Err(bad("stream exceeds implementation limit"));
        }
        let b = read_limited(&dir.join(&s.name), 128 * CHUNK as u64)?;
        if s.bytes != b.len() as u64 || s.chunks != b.chunks(CHUNK).map(hash).collect::<Vec<_>>() {
            return Err(bad("stream hash"));
        }
        let r = decode_rows(&b, n)?;
        if s.lines != r.len() as u64 {
            return Err(bad("stream count"));
        }
        sets.push(r);
    }
    let receipts = sets.pop().unwrap();
    let index = sets.pop().unwrap();
    let users = sets.pop().unwrap();
    Ok((dir, config, cb, users, index, receipts))
}
fn load_meta(root: &Path, c: &Commit) -> Result<RecoveredMeta> {
    let (_dir, config, config_bytes, _users, _index, _receipts) = load_verified_streams(root, c)?;
    Ok(RecoveredMeta {
        commit: c.clone(),
        config,
        config_bytes,
        read_only: false,
    })
}
fn verify_payload_file_streaming(
    path: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Result<u64> {
    regular(path)?;
    let mut f = File::open(path)?;
    let meta_len = f.metadata()?.len();
    if meta_len > 20 * CHUNK as u64 || meta_len != expected_size {
        return Err(bad("payload mismatch"));
    }
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut read_total: u64 = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        read_total = read_total.checked_add(n as u64).ok_or(bad("payload total"))?;
        if read_total > 20 * CHUNK as u64 {
            return Err(bad("file exceeds limit"));
        }
        hasher.update(&buf[..n]);
    }
    if read_total != expected_size || hex::encode(hasher.finalize()) != expected_hash {
        return Err(bad("payload mismatch"));
    }
    Ok(read_total)
}
fn verify_generation_streaming(root: &Path, c: &Commit) -> Result<()> {
    let (dir, config, _cb, _users, index, _receipts) = load_verified_streams(root, c)?;
    let max_payload_bytes = max_snapshot_payload_bytes(&config.usb_type);
    let mut total_payload: u64 = 0;
    for row in &index {
        let role = row.get("role").and_then(Value::as_str).ok_or(bad("role"))?;
        let h = row.get("header").ok_or(bad("header"))?;
        if row.as_object().map(|o| o.len()) != Some(2) || !matches!(role, "CARRY" | "EVIDENCE") {
            return Err(bad("index row"));
        }
        let id = line_key(row, "index")?;
        if role == "CARRY" {
            let expected_size = h.get("payload_size").and_then(Value::as_u64).ok_or(bad("payload mismatch"))?;
            let expected_hash = h.get("payload_hash").and_then(Value::as_str).ok_or(bad("payload mismatch"))?;
            let len = verify_payload_file_streaming(&payload_path(&dir, &id)?, expected_size, expected_hash)?;
            total_payload = total_payload.checked_add(len).ok_or(bad("payload total"))?;
            if total_payload > max_payload_bytes {
                return Err(bad("snapshot exceeds implementation limit"));
            }
        }
    }
    Ok(())
}
fn load_index(root: &Path, c: &Commit) -> Result<RecoveredIndex> {
    let (dir, config, cb, users, index, receipts) = load_verified_streams(root, c)?;
    let max_payload_bytes = max_snapshot_payload_bytes(&config.usb_type);
    let mut payload_lens = BTreeMap::new();
    let mut total_payload: u64 = 0;
    for row in &index {
        let role = row.get("role").and_then(Value::as_str).ok_or(bad("role"))?;
        let h = row.get("header").ok_or(bad("header"))?;
        if row.as_object().map(|o| o.len()) != Some(2) || !matches!(role, "CARRY" | "EVIDENCE") {
            return Err(bad("index row"));
        }
        let id = line_key(row, "index")?;
        if role == "CARRY" {
            let expected_size = h
                .get("payload_size")
                .and_then(Value::as_u64)
                .ok_or(bad("payload mismatch"))?;
            let expected_hash = h
                .get("payload_hash")
                .and_then(Value::as_str)
                .ok_or(bad("payload mismatch"))?;
            let len = verify_payload_file_streaming(
                &payload_path(&dir, &id)?,
                expected_size,
                expected_hash,
            )?;
            total_payload = total_payload
                .checked_add(len)
                .ok_or(bad("payload total"))?;
            if total_payload > max_payload_bytes {
                return Err(bad("snapshot exceeds implementation limit"));
            }
            payload_lens.insert(id, len);
        }
    }
    Ok(RecoveredIndex {
        commit: c.clone(),
        config,
        config_bytes: cb,
        users,
        index,
        receipts,
        payload_lens,
        gen_dir: dir,
        read_only: false,
    })
}
fn load(root: &Path, c: &Commit) -> Result<Recovered> {
    let (dir, config, cb, users, index, receipts) = load_verified_streams(root, c)?;
    let max_payload_bytes = max_snapshot_payload_bytes(&config.usb_type);
    let mut payloads = BTreeMap::new();
    let mut total_payload: u64 = 0;
    for row in &index {
        if row.get("role").and_then(Value::as_str) == Some("CARRY") {
            let id = line_key(row, "index")?;
            let p = read_limited(&payload_path(&dir, &id)?, 20 * CHUNK as u64)?;
            total_payload = total_payload
                .checked_add(p.len() as u64)
                .ok_or(bad("payload total"))?;
            if total_payload > max_payload_bytes {
                return Err(bad("snapshot exceeds implementation limit"));
            }
            payloads.insert(id, p);
        }
        check_index(row, &payloads)?;
    }
    Ok(Recovered {
        commit: c.clone(),
        config,
        config_bytes: cb,
        snapshot: Snapshot {
            users,
            index,
            receipts,
            payloads,
        },
        read_only: false,
    })
}
fn recover_with<T>(
    root: &Path,
    loader: fn(&Path, &Commit) -> Result<T>,
    mark_ro: fn(&mut T),
) -> Result<T> {
    directory(root)?;
    if let Ok(c) =
        read_limited(&root.join("COMMIT.json"), CHUNK as u64).and_then(|b| parse::<Commit>(&b))
    {
        if let Ok(r) = loader(root, &c) {
            return Ok(r);
        }
    }
    if let Ok(c) =
        read_limited(&root.join("COMMIT.prev"), CHUNK as u64).and_then(|b| parse::<Commit>(&b))
    {
        if let Ok(mut r) = loader(root, &c) {
            mark_ro(&mut r);
            return Ok(r);
        }
    }
    Err(bad("no verified commit"))
}
/// Verify commit/config/metadata headers without loading payload files into RAM.
pub fn recover_meta(root: &Path) -> Result<RecoveredMeta> {
    recover_with(root, load_meta, |r| r.read_only = true)
}
/// Verify commit/config/metadata and streaming-verify every payload file's SHA-256 without loading payloads into RAM.
pub fn recover_index(root: &Path) -> Result<RecoveredIndex> {
    recover_with(root, load_index, |r| r.read_only = true)
}
/// Verify the current record; if invalid, use only a fully verified previous record, read-only.
pub fn recover(root: &Path) -> Result<Recovered> {
    recover_with(root, load, |r| r.read_only = true)
}
/// Merge authenticated input while preserving every existing record. Conflicting keys stop publication.
pub fn merge(base: &Snapshot, delta: &Snapshot) -> Result<Snapshot> {
    let mut out = base.clone();
    for (old, new, n) in [
        (&mut out.users, &delta.users, "users"),
        (&mut out.index, &delta.index, "index"),
        (&mut out.receipts, &delta.receipts, "receipts"),
    ] {
        let mut map: BTreeMap<String, &Value> = BTreeMap::new();
        for v in old.iter().chain(new.iter()) {
            let k = line_key(v, n)?;
            if let Some(prev) = map.get(&k) {
                if *prev != v {
                    if n == "users"
                        && prev.get("pk_fp") == v.get("pk_fp")
                        && prev.get("ed25519_pk") == v.get("ed25519_pk")
                        && prev.get("x25519_pk") == v.get("x25519_pk")
                        && prev.get("ed25519_pk").and_then(Value::as_str).is_some()
                        && prev.get("x25519_pk").and_then(Value::as_str).is_some()
                    {
                        // Keep existing cached user entry when only unsigned nickname differs.
                    } else if n == "index"
                        && prev.get("header") == v.get("header")
                        && matches!(
                            (
                                prev.get("role").and_then(Value::as_str),
                                v.get("role").and_then(Value::as_str)
                            ),
                            (Some("CARRY"), Some("EVIDENCE")) | (Some("EVIDENCE"), Some("CARRY"))
                        )
                    {
                        if v.get("role").and_then(Value::as_str) == Some("CARRY") {
                            map.insert(k, v);
                        }
                    } else {
                        return Err(MediaError::Conflict);
                    }
                }
            } else {
                map.insert(k, v);
            }
        }
        *old = map.into_values().cloned().collect();
    }
    for (id, p) in &delta.payloads {
        if let Some(old) = out.payloads.insert(id.clone(), p.clone()) {
            if old != *p {
                return Err(MediaError::Conflict);
            }
        }
    }
    for v in &out.index {
        check_index(v, &out.payloads)?;
    }
    Ok(out)
}
fn is_expired(expires_at: u64, now: u64) -> bool {
    now > expires_at.saturating_add(crate::protocol::EXPIRY_GRACE_SECS)
}

pub fn is_invalid_timestamp_header(h: &crate::protocol::Header, now: u64) -> bool {
    h.expires_at <= h.created_at
        || h.expires_at - h.created_at > crate::protocol::MAX_MAIL_LIFETIME_SECS
        || h.created_at > now.saturating_add(crate::protocol::MAX_FUTURE_SKEW_SECS)
}

pub fn is_invalid_timestamp_receipt(r: &crate::protocol::Receipt, now: u64) -> bool {
    r.expires_at
        > now.saturating_add(crate::protocol::MAX_FUTURE_SKEW_SECS + crate::protocol::MAX_MAIL_LIFETIME_SECS)
}

fn has_receipt_quorum_indexed(
    id: &str,
    header: &crate::protocol::Header,
    identities: &BTreeMap<String, crate::protocol::PublicIdentity>,
    receipts_by_pair: &std::collections::HashMap<(String, String), Vec<crate::protocol::Receipt>>,
) -> bool {
    if header.recipient_type != "DIRECT" || header.recipient_fps.is_empty() {
        return false;
    }
    let Some(sender) = identities.get(&header.sender_fp) else {
        return false;
    };
    if crate::protocol::verify_header(header, sender).is_err() {
        return false;
    }
    let Ok(h_hash) = crate::protocol::header_hash(header) else {
        return false;
    };
    for recipient in &header.recipient_fps {
        let Some(receiver) = identities.get(recipient) else {
            return false;
        };
        let valid = receipts_by_pair
            .get(&(id.to_owned(), recipient.clone()))
            .is_some_and(|list| {
                list.iter().any(|receipt| {
                    crate::protocol::verify_receipt_for_verified_header(
                        receipt, header, &h_hash, receiver,
                    )
                    .is_ok()
                })
            });
        if !valid {
            return false;
        }
    }
    true
}

/// A carried payload may be removed only after checking every recipient's signed receipt,
/// or when evicting under an explicit snapshot payload capacity budget (keeping header/receipts;
/// PUBLIC entries may be dropped cleanly when capacity-evicted because they carry no receipts).
/// Expired/invalid-timestamp entries may only be pruned when `prune_before_now` is trusted.
#[allow(clippy::too_many_arguments)]
fn validate_retention_streaming(
    old_users: &[Value],
    old_index: &[Value],
    old_receipts: &[Value],
    old_payload_lens: &BTreeMap<String, u64>,
    new: &SnapshotMeta<'_>,
    prune_before_now: Option<u64>,
    payload_budget: Option<u64>,
) -> Result<()> {
    let mut new_carry_bytes: u64 = 0;
    for v in new.index {
        if v.get("role").and_then(Value::as_str) == Some("CARRY") {
            let id = line_key(v, "index")?;
            if let Some(&len) = new.payload_lens.get(&id) {
                new_carry_bytes = new_carry_bytes.saturating_add(len);
            }
        }
    }
    let mut live_fps = std::collections::BTreeSet::new();
    if prune_before_now.is_some() {
        for v in new.index {
            if let Some(h_val) = v.get("header") {
                if let Ok(h) = serde_json::from_value::<crate::protocol::Header>(h_val.clone()) {
                    live_fps.insert(h.sender_fp);
                    live_fps.extend(h.recipient_fps);
                }
            }
        }
        for r in new.receipts {
            if let Ok(receipt) = serde_json::from_value::<crate::protocol::Receipt>(r.clone()) {
                live_fps.insert(receipt.receiver_fp);
            }
        }
    }
    for (name, prior, next) in [
        ("users", old_users, new.users),
        ("receipts", old_receipts, new.receipts),
    ] {
        let map: BTreeMap<_, _> = next
            .iter()
            .map(|v| Ok((line_key(v, name)?, v)))
            .collect::<Result<_>>()?;
        for v in prior {
            let key = line_key(v, name)?;
            if map.get(&key) != Some(&v) {
                if name == "users" {
                    if let Some(after_u) = map.get(&key) {
                        if v.get("pk_fp") == after_u.get("pk_fp")
                            && v.get("ed25519_pk") == after_u.get("ed25519_pk")
                            && v.get("x25519_pk") == after_u.get("x25519_pk")
                            && v.get("ed25519_pk").and_then(Value::as_str).is_some()
                        {
                            continue;
                        }
                    }
                }
                if let Some(now) = prune_before_now {
                    if name == "receipts" {
                        if let Ok(receipt) =
                            serde_json::from_value::<crate::protocol::Receipt>(v.clone())
                        {
                            if is_expired(receipt.expires_at, now)
                                || is_invalid_timestamp_receipt(&receipt, now)
                            {
                                continue;
                            }
                        }
                    } else if name == "users" && !live_fps.contains(&key) {
                        continue;
                    }
                }
                return Err(bad("prior evidence removed"));
            }
        }
    }
    let index: BTreeMap<_, _> = new
        .index
        .iter()
        .map(|v| Ok((line_key(v, "index")?, v)))
        .collect::<Result<_>>()?;
    let mut identities_cache: Option<BTreeMap<String, crate::protocol::PublicIdentity>> = None;
    let mut receipts_cache: Option<
        std::collections::HashMap<(String, String), Vec<crate::protocol::Receipt>>,
    > = None;
    for v in old_index {
        let id = line_key(v, "index")?;
        let Some(after) = index.get(&id) else {
            if let Some(h_val) = v.get("header") {
                if let Ok(header) =
                    serde_json::from_value::<crate::protocol::Header>(h_val.clone())
                {
                    if let Some(now) = prune_before_now {
                        if is_expired(header.expires_at, now)
                            || is_invalid_timestamp_header(&header, now)
                        {
                            continue;
                        }
                    }
                    if header.recipient_type == "PUBLIC" {
                        let dropped_len = old_payload_lens.get(&id).copied().unwrap_or(0);
                        let capacity_evicted = payload_budget.is_some_and(|budget| {
                            dropped_len > 0 && new_carry_bytes.saturating_add(dropped_len) > budget
                        });
                        if capacity_evicted
                            || v.get("role").and_then(Value::as_str) == Some("EVIDENCE")
                        {
                            continue;
                        }
                    }
                }
            }
            return Err(bad("prior header removed"));
        };
        if *after == v {
            continue;
        }
        if v.get("header") != after.get("header") {
            return Err(MediaError::Conflict);
        }
        let old_role = v.get("role").and_then(Value::as_str);
        let new_role = after.get("role").and_then(Value::as_str);
        if old_role == Some("EVIDENCE") && new_role == Some("CARRY") {
            continue;
        }
        if old_role != Some("CARRY") || new_role != Some("EVIDENCE") {
            return Err(MediaError::Conflict);
        }
        let header: crate::protocol::Header =
            serde_json::from_value(v["header"].clone()).map_err(|_| bad("header"))?;
        let dropped_len = old_payload_lens.get(&id).copied().unwrap_or(0);
        let capacity_evicted = payload_budget.is_some_and(|budget| {
            dropped_len > 0 && new_carry_bytes.saturating_add(dropped_len) > budget
        });
        if !capacity_evicted {
            let identities = match identities_cache.as_ref() {
                Some(m) => m,
                None => {
                    let parsed: BTreeMap<String, crate::protocol::PublicIdentity> = new
                        .users
                        .iter()
                        .map(|u| {
                            let x: crate::protocol::PublicIdentity =
                                serde_json::from_value(u.clone()).map_err(|_| bad("identity"))?;
                            Ok((x.pk_fp.clone(), x))
                        })
                        .collect::<Result<_>>()?;
                    identities_cache = Some(parsed);
                    identities_cache.as_ref().unwrap()
                }
            };
            let receipts_by_pair = receipts_cache.get_or_insert_with(|| {
                let mut map: std::collections::HashMap<
                    (String, String),
                    Vec<crate::protocol::Receipt>,
                > = std::collections::HashMap::new();
                for r in new.receipts {
                    if let Ok(receipt) =
                        serde_json::from_value::<crate::protocol::Receipt>(r.clone())
                    {
                        map.entry((receipt.target_mail_id.clone(), receipt.receiver_fp.clone()))
                            .or_default()
                            .push(receipt);
                    }
                }
                map
            });
            if !has_receipt_quorum_indexed(&id, &header, identities, receipts_by_pair) {
                return Err(bad("receipt quorum incomplete"));
            }
        }
    }
    for v in new.index {
        check_index_meta(v, new.payload_lens)?;
    }
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
fn validate_retention(
    old: &Snapshot,
    new: &Snapshot,
    prune_before_now: Option<u64>,
    payload_budget: Option<u64>,
) -> Result<()> {
    let old_lens: BTreeMap<String, u64> = old
        .payloads
        .iter()
        .map(|(id, p)| (id.clone(), p.len() as u64))
        .collect();
    let new_lens: BTreeMap<String, u64> = new
        .payloads
        .iter()
        .map(|(id, p)| (id.clone(), p.len() as u64))
        .collect();
    validate_retention_streaming(
        &old.users,
        &old.index,
        &old.receipts,
        &old_lens,
        &SnapshotMeta {
            users: &new.users,
            index: &new.index,
            receipts: &new.receipts,
            payload_lens: &new_lens,
        },
        prune_before_now,
        payload_budget,
    )?;
    for v in &new.index {
        check_index(v, &new.payloads)?;
    }
    Ok(())
}

/// Known configuration revision and digest must be persisted by the caller per usb_uuid.
pub fn check_known_config(config_bytes: &[u8], known: Option<(u64, String)>) -> Result<()> {
    let c: UsbConfig = parse(config_bytes)?;
    c.verify()?;
    if let Some((rev, digest)) = known {
        if c.revision < rev || (c.revision == rev && hash(config_bytes) != digest) {
            return Err(MediaError::Conflict);
        }
    }
    Ok(())
}
/// Owner changes require the caller to prove the account is still unlocked immediately before publication.
/// Visitors pass None and the old config is copied byte for byte.
pub fn publish<F: Fn() -> bool>(
    root: &Path,
    previous: Option<&Recovered>,
    initial_or_owner_config: Option<&[u8]>,
    snapshot: &Snapshot,
    fully_scanned: bool,
    owner_unlocked: F,
) -> Result<Commit> {
    publish_with_prune(
        root,
        previous,
        initial_or_owner_config,
        snapshot,
        fully_scanned,
        owner_unlocked,
        None,
    )
}

pub fn publish_with_prune<F: Fn() -> bool>(
    root: &Path,
    previous: Option<&Recovered>,
    initial_or_owner_config: Option<&[u8]>,
    snapshot: &Snapshot,
    fully_scanned: bool,
    owner_unlocked: F,
    prune_before_now: Option<u64>,
) -> Result<Commit> {
    publish_with_options(
        root,
        previous,
        initial_or_owner_config,
        snapshot,
        fully_scanned,
        owner_unlocked,
        prune_before_now,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn publish_with_options<F: Fn() -> bool>(
    root: &Path,
    previous: Option<&Recovered>,
    initial_or_owner_config: Option<&[u8]>,
    snapshot: &Snapshot,
    fully_scanned: bool,
    owner_unlocked: F,
    prune_before_now: Option<u64>,
    payload_budget: Option<u64>,
) -> Result<Commit> {
    let old_lens: BTreeMap<String, u64> = previous
        .map(|p| {
            p.snapshot
                .payloads
                .iter()
                .map(|(id, bytes)| (id.clone(), bytes.len() as u64))
                .collect()
        })
        .unwrap_or_default();
    let prev_meta = previous.map(|p| PreviousMeta {
        commit: &p.commit,
        config: &p.config,
        config_bytes: &p.config_bytes,
        users: &p.snapshot.users,
        index: &p.snapshot.index,
        receipts: &p.snapshot.receipts,
        payload_lens: &old_lens,
        read_only: p.read_only,
    });
    publish_with_previous_meta(
        root,
        prev_meta,
        initial_or_owner_config,
        snapshot,
        fully_scanned,
        owner_unlocked,
        prune_before_now,
        payload_budget,
    )
}

fn cleanup_orphans(root: &Path) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            if !s.starts_with(".orphan-") {
                continue;
            }
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if meta.file_type().is_dir() {
                    let _ = fs::remove_dir_all(&p);
                } else if meta.file_type().is_file() {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn publish_with_previous_meta<F: Fn() -> bool>(
    root: &Path,
    previous: Option<PreviousMeta<'_>>,
    initial_or_owner_config: Option<&[u8]>,
    snapshot: &Snapshot,
    fully_scanned: bool,
    owner_unlocked: F,
    prune_before_now: Option<u64>,
    payload_budget: Option<u64>,
) -> Result<Commit> {
    let new_lens: BTreeMap<String, u64> = snapshot
        .payloads
        .iter()
        .map(|(id, p)| (id.clone(), p.len() as u64))
        .collect();
    let meta = SnapshotMeta {
        users: &snapshot.users,
        index: &snapshot.index,
        receipts: &snapshot.receipts,
        payload_lens: &new_lens,
    };
    publish_streaming(
        root,
        previous,
        initial_or_owner_config,
        &meta,
        |id| {
            snapshot
                .payloads
                .get(id)
                .map(|b| PayloadData::Borrowed(b.as_slice()))
                .ok_or_else(|| bad("missing payload"))
        },
        fully_scanned,
        owner_unlocked,
        prune_before_now,
        payload_budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn publish_streaming<'p, F, P>(
    root: &Path,
    previous: Option<PreviousMeta<'_>>,
    initial_or_owner_config: Option<&[u8]>,
    snapshot: &SnapshotMeta<'_>,
    mut provide_payload: P,
    fully_scanned: bool,
    owner_unlocked: F,
    prune_before_now: Option<u64>,
    payload_budget: Option<u64>,
) -> Result<Commit>
where
    F: Fn() -> bool,
    P: FnMut(&str) -> Result<PayloadData<'p>>,
{
    directory(root)?;
    let lock_path = root.join(".firefly.lock");
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        if !meta.file_type().is_file() {
            return Err(bad("invalid lock file"));
        }
    }
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.try_lock_exclusive()?;
    if !fully_scanned {
        return Err(MediaError::Incomplete);
    }
    if previous.as_ref().is_some_and(|p| p.read_only) {
        return Err(MediaError::ReadOnly);
    }
    let config_bytes = match (previous.as_ref(), initial_or_owner_config) {
        (Some(p), None) => p.config_bytes.to_vec(),
        (_, Some(b)) => b.to_vec(),
        _ => return Err(bad("initial config required")),
    };
    let config: UsbConfig = parse(&config_bytes)?;
    config.verify()?;
    if let Some(p) = previous.as_ref() {
        let current = recover_meta(root)?;
        if current.read_only || current.commit != *p.commit {
            return Err(MediaError::Conflict);
        }
        if initial_or_owner_config.is_some()
            && (config.usb_uuid != p.config.usb_uuid
                || config.owner_pk != p.config.owner_pk
                || config.revision != p.config.revision + 1
                || !owner_unlocked())
        {
            return Err(bad("owner authorization"));
        }
        validate_retention_streaming(
            p.users,
            p.index,
            p.receipts,
            p.payload_lens,
            snapshot,
            prune_before_now,
            payload_budget,
        )?;
    }
    let stream_bytes: Vec<(&str, Vec<u8>, u64)> = [
        ("users", snapshot.users),
        ("index", snapshot.index),
        ("receipts", snapshot.receipts),
    ]
    .into_iter()
    .map(|(name, values)| Ok((name, rows(values, name)?, values.len() as u64)))
    .collect::<Result<_>>()?;
    let mut required = (CHUNK as u64) * 2;
    for (_, b, _) in &stream_bytes {
        required = required
            .checked_add(b.len() as u64)
            .ok_or(MediaError::Space)?;
    }
    let max_payload_bytes = max_snapshot_payload_bytes(&config.usb_type);
    let mut total_payload: u64 = 0;
    for row in snapshot.index {
        check_index_meta(row, snapshot.payload_lens)?;
        if row.get("role").and_then(Value::as_str) == Some("CARRY") {
            let id = line_key(row, "index")?;
            let &len = snapshot
                .payload_lens
                .get(&id)
                .ok_or(bad("missing payload"))?;
            if len > 20 * CHUNK as u64 {
                return Err(bad("payload size"));
            }
            total_payload = total_payload
                .checked_add(len)
                .ok_or(MediaError::Space)?;
            if total_payload > max_payload_bytes {
                return Err(bad("snapshot exceeds implementation limit"));
            }
            required = required.checked_add(len).ok_or(MediaError::Space)?;
        }
    }
    let generation = previous.as_ref().map_or(1, |p| p.commit.generation + 1);
    let parent = previous.as_ref().map(|p| p.commit.commit_id.clone());
    // Preserve interrupted candidates without allowing their names to block a retry.
    // A verified previous commit is required before touching an existing artifact.
    let stage = root.join(".staging");
    let next = root.join(format!("gen_{generation:06}"));
    for candidate in [
        &stage,
        &next,
        &root.join("COMMIT.tmp"),
        &root.join("COMMIT.prev.tmp"),
        &root.join(".firefly-ready"),
    ] {
        if candidate.exists() {
            if previous.is_none() {
                return Err(MediaError::Conflict);
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| bad("clock"))?
                .as_nanos();
            let name = candidate.file_name().unwrap().to_string_lossy();
            let orphan = root.join(format!(".orphan-{stamp}-{name}"));
            publish_rename(candidate, &orphan)?;
            sync_dir(root)?;
        }
    }
    // If previous crashed orphans prevent publishing on a constrained USB drive,
    // reclaim already-orphaned artifacts while verified COMMIT.json / COMMIT.prev remain untouched.
    if fs2::available_space(root)? < required {
        if previous.is_some() {
            cleanup_orphans(root);
            let _ = sync_dir(root);
        }
        if fs2::available_space(root)? < required {
            return Err(MediaError::Space);
        }
    }
    fs::create_dir(&stage)?;
    fs::create_dir(stage.join("meta"))?;
    fs::create_dir(stage.join("payloads"))?;
    let result = (|| -> Result<Commit> {
        write(&stage.join("usb_config.json"), &config_bytes)?;
        let mut streams = Vec::new();
        for (name, b, line_count) in &stream_bytes {
            let filename = format!("meta/{name}.jsonl");
            write(&stage.join(&filename), b)?;
            streams.push(Stream {
                name: filename,
                bytes: b.len() as u64,
                lines: *line_count,
                chunks: b.chunks(CHUNK).map(hash).collect(),
            });
        }
        for row in snapshot.index {
            if row.get("role").and_then(Value::as_str) == Some("CARRY") {
                let id = line_key(row, "index")?;
                let h = row.get("header").ok_or(bad("header"))?;
                let expected_size = h
                    .get("payload_size")
                    .and_then(Value::as_u64)
                    .ok_or(bad("payload mismatch"))?;
                let expected_hash = h
                    .get("payload_hash")
                    .and_then(Value::as_str)
                    .ok_or(bad("payload mismatch"))?;
                let bucket = stage.join("payloads").join(&id[..2]);
                if !bucket.exists() {
                    fs::create_dir(&bucket)?;
                }
                let dst = bucket.join(format!("{id}.ffm"));
                match provide_payload(&id)? {
                    PayloadData::Borrowed(bytes) => {
                        if bytes.len() as u64 != expected_size || hash(bytes) != expected_hash {
                            return Err(bad("payload mismatch"));
                        }
                        write(&dst, bytes)?;
                    }
                    PayloadData::Owned(bytes) => {
                        if bytes.len() as u64 != expected_size || hash(&bytes) != expected_hash {
                            return Err(bad("payload mismatch"));
                        }
                        write(&dst, &bytes)?;
                    }
                    PayloadData::CopyFile(src) => {
                        copy_and_verify_payload_file(&src, &dst, expected_size, expected_hash)?;
                    }
                }
                sync_dir(&bucket)?;
            }
        }
        sync_dir(&stage.join("meta"))?;
        sync_dir(&stage.join("payloads"))?;
        let m = Manifest {
            format: FORMAT.into(),
            usb_uuid: config.usb_uuid.clone(),
            generation,
            parent_commit: parent,
            config_hash: hash(&config_bytes),
            streams,
        };
        let mb = jcs(&m)?;
        if mb.len() > CHUNK {
            return Err(bad("manifest exceeds 1 MiB"));
        }
        write(&stage.join("manifest.json"), &mb)?;
        sync_dir(&stage)?;
        let c = Commit {
            format: FORMAT.into(),
            usb_uuid: config.usb_uuid.clone(),
            generation,
            commit_id: hash(&mb),
        };
        let next = root.join(format!("gen_{generation:06}"));
        if next.exists() {
            return Err(MediaError::Conflict);
        }
        publish_rename(&stage, &next)?;
        sync_dir(root)?;
        verify_generation_streaming(root, &c)?;
        // Test hook: the marker is deliberately on the same volume; remove it to release.
        if std::env::var_os("FIREFLY_MEDIA_PAUSE_BEFORE_COMMIT").is_some() {
            let marker = root.join(".firefly-ready");
            write(
                &marker,
                b"candidate verified; release by removing this file\n",
            )?;
            sync_dir(root)?;
            while marker.exists() {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        if let Some(p) = previous.as_ref() {
            let now = recover_meta(root)?;
            if now.read_only || now.commit != *p.commit {
                return Err(MediaError::Conflict);
            }
            if initial_or_owner_config.is_some() && !owner_unlocked() {
                return Err(bad("owner session ended"));
            }
            let tmp = root.join("COMMIT.prev.tmp");
            write(&tmp, &jcs(p.commit)?)?;
            publish_rename(&tmp, &root.join("COMMIT.prev"))?;
            sync_dir(root)?;
        } else if root.join("COMMIT.json").exists() {
            return Err(MediaError::Conflict);
        }
        let tmp = root.join("COMMIT.tmp");
        write(&tmp, &jcs(&c)?)?;
        publish_rename(&tmp, &root.join("COMMIT.json"))?;
        sync_dir(root)?;
        let verified = recover_meta(root)?;
        if verified.read_only || verified.commit != c {
            return Err(bad("published commit verification"));
        }
        // Best-effort cleanup of obsolete generation directories older than COMMIT.prev (gen_{N-1})
        // and any verified-obsolete .orphan-* crash remnants once the new commit is safely durable.
        let keep_floor = c.generation.saturating_sub(1);
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(s) = name.to_str() else { continue };
                let Some(num_str) = s.strip_prefix("gen_") else { continue };
                if num_str.len() == 6 && num_str.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(gen_num) = num_str.parse::<u64>() {
                        if gen_num < keep_floor {
                            let p = entry.path();
                            if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_dir()) {
                                let _ = fs::remove_dir_all(&p);
                            }
                        }
                    }
                }
            }
        }
        cleanup_orphans(root);
        let _ = sync_dir(root);
        Ok(c)
    })();
    // Preserve failed staging and unpublished candidates as evidence. Never infer publication from their presence.
    result
}
/// Read a bounded batch from a single metadata stream. Persist the returned cursor atomically
/// with the caller's accepted records; reset it whenever commit_id changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cursor {
    pub commit_id: String,
    pub next_byte: u64,
    pub lines: u64,
    pub skipping: bool,
    #[serde(default)]
    pub partial: Vec<u8>,
}
#[derive(Debug)]
pub struct Batch {
    pub rows: Vec<Vec<u8>>,
    pub cursor: Cursor,
    pub bytes: usize,
    pub physical_lines: usize,
    pub has_more: bool,
}
pub fn scan(
    root: &Path,
    commit: &Commit,
    stream: &str,
    cursor: &Cursor,
    max_bytes: usize,
    max_lines: usize,
) -> Result<Batch> {
    if !matches!(stream, "users" | "index" | "receipts") || max_bytes == 0 || max_lines == 0 {
        return Err(bad("scan arguments"));
    }
    if !cursor.commit_id.is_empty() && cursor.commit_id != commit.commit_id {
        return Err(MediaError::Conflict);
    }
    let d = root.join(format!("gen_{:06}", commit.generation));
    directory(&d)?;
    directory(&d.join("meta"))?;
    let path = d.join(format!("meta/{stream}.jsonl"));
    regular(&path)?;
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    if cursor.next_byte > size {
        return Err(bad("cursor"));
    }
    f.seek(SeekFrom::Start(cursor.next_byte))?;
    let cap = max_bytes.min((size - cursor.next_byte) as usize);
    let mut buf = vec![0; cap];
    f.read_exact(&mut buf)?;
    let limit = match stream {
        "users" => 2048,
        "index" => 32768,
        _ => 1024,
    };
    let mut out = Vec::new();
    let mut partial = cursor.partial.clone();
    if partial.len() >= limit || (cursor.skipping && !partial.is_empty()) {
        return Err(bad("cursor partial"));
    }
    let mut count = 0;
    let mut consumed = 0;
    let mut skipping = cursor.skipping;
    for &byte in &buf {
        consumed += 1;
        if byte == b'\n' {
            if !skipping {
                out.push(std::mem::take(&mut partial));
            } else {
                partial.clear();
            }
            skipping = false;
            count += 1;
            if count == max_lines {
                break;
            }
        } else if !skipping {
            partial.push(byte);
            if partial.len() >= limit {
                partial.clear();
                skipping = true;
            }
        }
    }
    let next = cursor.next_byte + consumed as u64;
    if next == size && (!partial.is_empty() || skipping) {
        return Err(bad("unterminated stream"));
    }
    Ok(Batch {
        rows: out,
        cursor: Cursor {
            commit_id: commit.commit_id.clone(),
            next_byte: next,
            lines: cursor.lines + count as u64,
            skipping,
            partial,
        },
        bytes: consumed,
        physical_lines: count,
        has_more: next < size,
    })
}

pub fn available_space(path: &Path) -> std::io::Result<u64> {
    fs2::available_space(path)
}

pub fn total_space(path: &Path) -> std::io::Result<u64> {
    fs2::total_space(path)
}

fn dir_tree_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if meta.file_type().is_dir() {
                    total = total.saturating_add(dir_tree_bytes(&p));
                } else if meta.file_type().is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

/// Measure Firefly-owned storage under `root`: `(committed_gen_bytes, reclaimable_transient_bytes)`.
pub fn managed_storage_bytes(root: &Path, active_generation: u64) -> (u64, u64) {
    let mut committed = 0u64;
    let mut reclaimable = 0u64;
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            let size = if meta.file_type().is_dir() {
                dir_tree_bytes(&p)
            } else if meta.file_type().is_file() {
                meta.len()
            } else {
                0
            };
            if let Some(num_str) = s.strip_prefix("gen_") {
                if num_str.len() == 6 && num_str.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(gen_num) = num_str.parse::<u64>() {
                        if gen_num <= active_generation {
                            committed = committed.saturating_add(size);
                        } else {
                            reclaimable = reclaimable.saturating_add(size);
                        }
                    }
                }
            } else if s == ".staging" || s.starts_with(".orphan-") {
                reclaimable = reclaimable.saturating_add(size);
            }
        }
    }
    (committed, reclaimable)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commits_preserve_data_and_fall_back_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let cfg = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let cb = jcs(&cfg).unwrap();
        let empty = Snapshot::default();
        let a = publish(tmp.path(), None, Some(&cb), &empty, true, || true).unwrap();
        let r = recover(tmp.path()).unwrap();
        assert_eq!(r.commit, a);
        assert!(!r.read_only);
        let b = publish(tmp.path(), Some(&r), None, &empty, true, || false).unwrap();
        assert_eq!(b.generation, 2);
        fs::write(tmp.path().join("COMMIT.json"), b"broken").unwrap();
        let fallback = recover(tmp.path()).unwrap();
        assert_eq!(fallback.commit, a);
        assert!(fallback.read_only);
        assert!(matches!(
            publish(tmp.path(), Some(&fallback), None, &empty, true, || false),
            Err(MediaError::ReadOnly)
        ));
    }
    #[test]
    fn damaged_current_generation_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let config = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let base = Snapshot::default();
        let c = publish(
            tmp.path(),
            None,
            Some(&jcs(&config).unwrap()),
            &base,
            true,
            || true,
        )
        .unwrap();
        let prev = recover(tmp.path()).unwrap();
        publish(tmp.path(), Some(&prev), None, &base, true, || false).unwrap();
        fs::write(tmp.path().join("gen_000002/meta/users.jsonl"), b"damage\n").unwrap();
        let got = recover(tmp.path()).unwrap();
        assert_eq!(got.commit, c);
        assert!(got.read_only);
    }
    #[test]
    fn refuses_unproved_payload_removal() {
        let id = "1".repeat(64);
        let payload = b"message".to_vec();
        let header = serde_json::json!({"mail_id":id,"payload_size":payload.len(),"payload_hash":hash(&payload)});
        let mut old = Snapshot::default();
        old.index
            .push(serde_json::json!({"role":"CARRY","header":header}));
        old.payloads.insert(id.clone(), payload);
        let mut newer = old.clone();
        newer.index[0]["role"] = Value::String("EVIDENCE".into());
        newer.payloads.clear();
        assert!(validate_retention(&old, &newer, None, None).is_err());
        assert!(validate_retention(&old, &newer, None, Some(DEFAULT_USB_PAYLOAD_BYTES)).is_err());
    }
    #[test]
    fn capacity_budget_evicts_and_rehydrates_and_merge_keeps_nickname() {
        let sign = SigningKey::from_bytes(&[10; 32]);
        let ed = sign.verifying_key().to_bytes();
        let x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([11; 32])).to_bytes();
        let sender = crate::protocol::PublicIdentity {
            pk_fp: crate::protocol::fingerprint(&ed, &x),
            ed25519_pk: URL_SAFE_NO_PAD.encode(ed),
            x25519_pk: URL_SAFE_NO_PAD.encode(x),
            nickname: "Alice".into(),
        };
        let body1 = crate::protocol::Body {
            subject: "m1".into(),
            body_markdown: "a".repeat(1024),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let body2 = crate::protocol::Body {
            subject: "m2".into(),
            body_markdown: "b".repeat(1024),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h1, p1) = crate::protocol::create_mail(
            &sender,
            &sign,
            &[],
            &body1,
            1_750_000_000,
            1_750_000_000 + 86400,
            "NORMAL",
        )
        .unwrap();
        let (h2, p2) = crate::protocol::create_mail(
            &sender,
            &sign,
            &[],
            &body2,
            1_750_000_001,
            1_750_000_001 + 86400,
            "NORMAL",
        )
        .unwrap();
        let id1 = h1.mail_id.clone();
        let id2 = h2.mail_id.clone();
        let mut old = Snapshot::default();
        old.users.push(serde_json::to_value(&sender).unwrap());
        old.index.push(serde_json::json!({"role":"CARRY","header":h1}));
        old.index.push(serde_json::json!({"role":"CARRY","header":h2}));
        old.payloads.insert(id1.clone(), p1.clone());
        old.payloads.insert(id2.clone(), p2.clone());

        // Under budget smaller than p1 + p2, dropping p1 to keep p2 is allowed.
        let budget = (p1.len() + p2.len() - 10) as u64;
        let mut evicted = old.clone();
        let pos1 = evicted
            .index
            .iter()
            .position(|r| r["header"]["mail_id"] == id1)
            .unwrap();
        evicted.index[pos1]["role"] = Value::String("EVIDENCE".into());
        evicted.payloads.remove(&id1);
        assert!(validate_retention(&old, &evicted, None, Some(budget)).is_ok());

        // Re-hydrating EVIDENCE -> CARRY when budget opens up is also allowed.
        assert!(validate_retention(&evicted, &old, None, Some(1024 * 1024)).is_ok());

        // merge() tolerates differing unsigned nickname on identical keys, rejects key mismatch.
        let u1 = serde_json::json!({"pk_fp":id1,"ed25519_pk":"ed1","x25519_pk":"x1","nickname":"Alice"});
        let u1_spoof = serde_json::json!({"pk_fp":id1,"ed25519_pk":"ed1","x25519_pk":"x1","nickname":"Spoof"});
        let u1_bad = serde_json::json!({"pk_fp":id1,"ed25519_pk":"ed2","x25519_pk":"x1","nickname":"Alice"});
        let mut base = Snapshot::default();
        base.users.push(u1.clone());
        let mut delta_nick = Snapshot::default();
        delta_nick.users.push(u1_spoof);
        let merged = merge(&base, &delta_nick).unwrap();
        assert_eq!(merged.users, vec![u1]);
        let mut delta_bad = Snapshot::default();
        delta_bad.users.push(u1_bad);
        assert!(matches!(merge(&base, &delta_bad), Err(MediaError::Conflict)));
    }
    #[test]
    fn cursor_carries_valid_long_line_across_batches() {
        let t = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[9; 32]);
        let config = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let commit = publish(
            t.path(),
            None,
            Some(&jcs(&config).unwrap()),
            &Snapshot::default(),
            true,
            || true,
        )
        .unwrap();
        let bytes = format!("{}\n{}\n", "x".repeat(1500), "z".repeat(3000));
        fs::write(t.path().join("gen_000001/meta/users.jsonl"), bytes).unwrap();
        let mut cursor = Cursor::default();
        let mut found = Vec::new();
        loop {
            let b = scan(t.path(), &commit, "users", &cursor, 500, 1).unwrap();
            found.extend(b.rows);
            cursor = b.cursor;
            if !b.has_more {
                break;
            }
        }
        assert_eq!(found, vec![vec![b'x'; 1500]]);
        assert_eq!(cursor.lines, 2);
    }
    #[test]
    fn config_tampering_and_rollback_rejected() {
        let key = SigningKey::from_bytes(&[2u8; 32]);
        let c = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let b = jcs(&c).unwrap();
        check_known_config(&b, Some((1, hash(&b)))).unwrap();
        assert!(check_known_config(&b, Some((2, hash(&b)))).is_err());
        let mut changed = c;
        changed.revision = 2;
        assert!(changed.verify().is_err());
    }
    #[test]
    fn skip_oversized_line_in_bounded_batches() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[8; 32]);
        let c = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![]).unwrap();
        let commit = publish(
            tmp.path(),
            None,
            Some(&jcs(&c).unwrap()),
            &Snapshot::default(),
            true,
            || true,
        )
        .unwrap();
        let p = tmp.path().join("gen_000001/meta/users.jsonl");
        fs::write(p, format!("{}\nvalid\n", "x".repeat(3000))).unwrap();
        let mut cur = Cursor::default();
        let mut lines = Vec::new();
        loop {
            let b = scan(tmp.path(), &commit, "users", &cur, 2100, 10).unwrap();
            lines.extend(b.rows);
            cur = b.cursor;
            if !b.has_more {
                break;
            }
        }
        assert_eq!(lines, vec![b"valid".to_vec()]);
    }
    #[test]
    fn firefly_vs_core_payload_caps_and_recover_meta() {
        assert_eq!(max_snapshot_payload_bytes("FIREFLY_NODE"), 512 * 1024 * 1024);
        assert_eq!(max_snapshot_payload_bytes("CORE_NODE"), 2 * 1024 * 1024 * 1024);

        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[12; 32]);
        let cfg = UsbConfig::signed(&key, "CORE_NODE", 1, vec![]).unwrap();
        let cb = jcs(&cfg).unwrap();
        let commit = publish(tmp.path(), None, Some(&cb), &Snapshot::default(), true, || true).unwrap();
        let meta = recover_meta(tmp.path()).unwrap();
        let full = recover(tmp.path()).unwrap();
        assert_eq!(meta.commit, commit);
        assert_eq!(meta.commit, full.commit);
        assert_eq!(meta.config, full.config);
        assert!(!meta.read_only);
    }
    #[test]
    fn validate_init_filesystem_rejects_ntfs_only_for_core() {
        for fs_name in ["NTFS", "ntfs", "ntfs3", "ntfs-3g", "ufsd_NTFS"] {
            let err = validate_init_filesystem("CORE_NODE", Some(fs_name)).unwrap_err();
            assert!(err.contains("NTFS") && err.contains("exFAT"));
            assert!(validate_init_filesystem("FIREFLY_NODE", Some(fs_name)).is_ok());
        }
        for ok_fs in ["exFAT", "exfat", "FAT32", "vfat", "msdos", "apfs"] {
            assert!(validate_init_filesystem("CORE_NODE", Some(ok_fs)).is_ok());
        }
        assert!(validate_init_filesystem("CORE_NODE", None).is_ok());
    }
}
