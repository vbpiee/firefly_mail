//! Local durable node state. Private material is encrypted before it reaches SQLite.
mod policy;
mod desktop;
pub use desktop::{ContactVerificationEvent, UiPreferences};
pub use policy::{AdmissionPolicy, ImportReport};
use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
};
use chacha20poly1305::{
    aead::{rand_core::RngCore, Aead, KeyInit, OsRng as AeadRng},
    XChaCha20Poly1305, XNonce,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use thiserror::Error;
use zeroize::Zeroize;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SyncSummary {
    pub generation: u64,
    pub received: usize,
    pub public_received: usize,
    pub admitted: usize,
    pub sent: usize,
    pub expired_pruned: usize,
    pub deferred: usize,
    pub rejected_summary: String,
}

#[derive(Debug, Error)]
pub enum NodeError {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("需要管理员账号")]
    Permission,
    #[error("拒收：{0}")]
    Denied(&'static str),
    #[error("authentication failed")]
    Authentication,
    #[error("密码错误次数过多，请等待 {0} 秒后再试")]
    Locked(u64),
    #[error("cryptographic operation failed")]
    Crypto,
    #[error("expired mail")]
    Expired,
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error("serialization: {0}")]
    Json(#[from] serde_json::Error),
}
pub type Result<T> = std::result::Result<T, NodeError>;

/// An unlocked account. Dropping it erases the in-memory master key.
pub struct Session {
    account_id: String,
    master: [u8; 32],
}
impl Drop for Session {
    fn drop(&mut self) {
        self.master.zeroize();
    }
}
impl Session {
    fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>> {
        seal(&self.master, plain)
    }
    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>> {
        unseal(&self.master, ciphertext)
    }
}
fn seal(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; 24];
    AeadRng.fill_bytes(&mut nonce);
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut out = nonce.to_vec();
    out.extend(
        cipher
            .encrypt(XNonce::from_slice(&nonce), plain)
            .map_err(|_| NodeError::Crypto)?,
    );
    Ok(out)
}
fn unseal(key: &[u8; 32], ciphertext: &[u8]) -> Result<Vec<u8>> {
    if ciphertext.len() < 40 {
        return Err(NodeError::Crypto);
    }
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(&ciphertext[..24]), &ciphertext[24..])
        .map_err(|_| NodeError::Crypto)
}
const STRONG_ARGON2_M_KIB: u32 = 65536;
const STRONG_ARGON2_T: u32 = 3;
const STRONG_ARGON2_P: u32 = 1;
const MAX_LOGIN_COOLDOWN_SECS: u64 = 900;

fn strong_argon2() -> Result<Argon2<'static>> {
    let params = Params::new(STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P, None)
        .map_err(|_| NodeError::Crypto)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

#[cfg(test)]
fn password_key(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|_| NodeError::Crypto)?;
    Ok(key)
}

fn account_password_key(
    password: &str,
    salt: &[u8],
    kdf: Option<(u32, u32, u32)>,
) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    match kdf {
        Some((m, t, p)) => {
            let params = Params::new(m, t, p, None).map_err(|_| NodeError::Crypto)?;
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                .hash_password_into(password.as_bytes(), salt, &mut key)
                .map_err(|_| NodeError::Crypto)?;
        }
        None => {
            Argon2::default()
                .hash_password_into(password.as_bytes(), salt, &mut key)
                .map_err(|_| NodeError::Crypto)?;
        }
    }
    Ok(key)
}

/// Validate password complexity when creating a desktop local account.
pub fn validate_new_password(username: &str, password: &str) -> Result<()> {
    let trimmed = password.trim();
    if password.chars().count() < 8 {
        return Err(NodeError::Invalid("密码至少需要 8 个字符".into()));
    }
    if !username.trim().is_empty() && trimmed.eq_ignore_ascii_case(username.trim()) {
        return Err(NodeError::Invalid("密码不能与账号名相同".into()));
    }
    let mut unique = std::collections::HashSet::new();
    for ch in password.chars() {
        unique.insert(ch);
    }
    if unique.len() < 2 {
        return Err(NodeError::Invalid("密码过于简单，不能全部使用相同字符".into()));
    }
    const WEAK: &[&str] = &[
        "12345678",
        "123456789",
        "1234567890",
        "87654321",
        "00000000",
        "11111111",
        "password",
        "password1",
        "password123",
        "qwertyui",
        "qwerty123",
        "abc12345",
        "admin123",
        "firefly123",
    ];
    let lower = trimmed.to_ascii_lowercase();
    if WEAK.contains(&lower.as_str()) {
        return Err(NodeError::Invalid("该密码属于常见弱口令，请更换更复杂的密码".into()));
    }
    Ok(())
}

fn login_cooldown_for_failures(failed_count: u64) -> u64 {
    match failed_count {
        0..=3 => 0,
        4 => 5,
        5 => 15,
        6 => 60,
        7 => 300,
        _ => MAX_LOGIN_COOLDOWN_SECS,
    }
}

pub struct Node {
    pub(crate) db: Connection,
}
impl Node {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_connection(Connection::open(path)?)
    }
    pub fn memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }
    fn from_connection(db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS local_accounts(account_id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL, kdf_salt BLOB NOT NULL, wrapped_master_key BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS identities(pk_fp TEXT PRIMARY KEY, account_id TEXT NOT NULL REFERENCES local_accounts(account_id), public_json BLOB NOT NULL, encrypted_secret BLOB NOT NULL, active INTEGER NOT NULL DEFAULT 1, UNIQUE(account_id,pk_fp));
CREATE TABLE IF NOT EXISTS public_keys(pk_fp TEXT PRIMARY KEY, public_json BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS relay(mail_id TEXT PRIMARY KEY, header BLOB NOT NULL, payload BLOB, completed INTEGER NOT NULL DEFAULT 0, expires_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS desktop_volumes(uuid TEXT PRIMARY KEY,revision INTEGER NOT NULL,digest TEXT NOT NULL,generation INTEGER NOT NULL,commit_id TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS desktop_contacts(account_id TEXT NOT NULL,fp TEXT NOT NULL,card BLOB NOT NULL,alias TEXT NOT NULL,verified INTEGER NOT NULL,PRIMARY KEY(account_id,fp));
CREATE TABLE IF NOT EXISTS desktop_drafts(account_id TEXT NOT NULL,id TEXT NOT NULL,content BLOB NOT NULL, PRIMARY KEY(account_id,id));
CREATE TABLE IF NOT EXISTS desktop_settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS admission_batches(commit_id TEXT NOT NULL, batch_no INTEGER NOT NULL, sender TEXT NOT NULL, admitted INTEGER NOT NULL, deadline INTEGER NOT NULL, PRIMARY KEY(commit_id,batch_no,sender));
CREATE TABLE IF NOT EXISTS relay_usage(id INTEGER PRIMARY KEY CHECK(id=1), used INTEGER NOT NULL);
INSERT INTO relay_usage SELECT 1,(SELECT COALESCE(SUM(length(header)+COALESCE(length(payload),0)),0) FROM relay) WHERE NOT EXISTS(SELECT 1 FROM relay_usage);
CREATE TRIGGER IF NOT EXISTS relay_usage_insert AFTER INSERT ON relay BEGIN UPDATE relay_usage SET used=used+length(NEW.header)+COALESCE(length(NEW.payload),0); END;
CREATE TRIGGER IF NOT EXISTS relay_usage_update AFTER UPDATE OF header,payload ON relay BEGIN UPDATE relay_usage SET used=used+length(NEW.header)+COALESCE(length(NEW.payload),0)-length(OLD.header)-COALESCE(length(OLD.payload),0); END;
CREATE TRIGGER IF NOT EXISTS relay_usage_delete AFTER DELETE ON relay BEGIN UPDATE relay_usage SET used=used-length(OLD.header)-COALESCE(length(OLD.payload),0); END;
CREATE INDEX IF NOT EXISTS relay_sender_queue ON relay(json_extract(CAST(header AS TEXT),'$.sender_fp'),json_extract(CAST(header AS TEXT),'$.recipient_type'),expires_at) WHERE completed=0;
CREATE TABLE IF NOT EXISTS receipts(mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, receipt BLOB NOT NULL, PRIMARY KEY(mail_id,receiver_fp));
CREATE TABLE IF NOT EXISTS account_messages(account_id TEXT NOT NULL, mail_id TEXT NOT NULL, owner_fp TEXT NOT NULL, origin TEXT NOT NULL, content BLOB NOT NULL, PRIMARY KEY(account_id,mail_id,owner_fp,origin), FOREIGN KEY(account_id,owner_fp) REFERENCES identities(account_id,pk_fp));
CREATE TABLE IF NOT EXISTS local_delivery(mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, header_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, confirmed_at INTEGER, state TEXT NOT NULL CHECK(state IN ('WAIT_UNLOCK','NEED_SIGN','SIGNED','EXPIRED','UNDECRYPTABLE','SIGN_FAILED')), PRIMARY KEY(mail_id,receiver_fp));
CREATE TABLE IF NOT EXISTS inbox_metadata(account_id TEXT NOT NULL, mail_id TEXT NOT NULL, owner_fp TEXT NOT NULL, origin TEXT NOT NULL DEFAULT 'INBOX',header BLOB,received INTEGER,PRIMARY KEY(account_id,mail_id,owner_fp),FOREIGN KEY(account_id,mail_id,owner_fp,origin) REFERENCES account_messages(account_id,mail_id,owner_fp,origin) ON DELETE CASCADE);
INSERT OR IGNORE INTO inbox_metadata(account_id,mail_id,owner_fp,header,received) SELECT m.account_id,m.mail_id,m.owner_fp,r.header,d.confirmed_at FROM account_messages m LEFT JOIN relay r ON r.mail_id=m.mail_id LEFT JOIN local_delivery d ON d.mail_id=m.mail_id AND d.receiver_fp=m.owner_fp WHERE m.origin='INBOX';
CREATE TABLE IF NOT EXISTS public_arrivals(mail_id TEXT PRIMARY KEY REFERENCES relay(mail_id) ON DELETE CASCADE,received INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sender_original(account_id TEXT NOT NULL, sender_fp TEXT NOT NULL, mail_id TEXT NOT NULL, header BLOB NOT NULL, PRIMARY KEY(account_id,sender_fp,mail_id));
CREATE TABLE IF NOT EXISTS usb_written(mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, PRIMARY KEY(mail_id,receiver_fp));
CREATE TABLE IF NOT EXISTS sender_evidence(account_id TEXT NOT NULL, sender_fp TEXT NOT NULL, mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, bundle BLOB NOT NULL, PRIMARY KEY(account_id,sender_fp,mail_id,receiver_fp));
CREATE TABLE IF NOT EXISTS pending_receipts(record_hash TEXT PRIMARY KEY, mail_id TEXT NOT NULL, receipt BLOB NOT NULL, deadline INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS desktop_admin(account_id TEXT PRIMARY KEY REFERENCES local_accounts(account_id));
CREATE TABLE IF NOT EXISTS initial_admin(singleton INTEGER PRIMARY KEY CHECK(singleton=1), account_id TEXT NOT NULL REFERENCES local_accounts(account_id));
INSERT OR IGNORE INTO initial_admin SELECT 1,account_id FROM local_accounts ORDER BY rowid LIMIT 1;
INSERT OR IGNORE INTO desktop_admin SELECT account_id FROM initial_admin;
CREATE TABLE IF NOT EXISTS desktop_reports(account_id TEXT NOT NULL, at_time INTEGER NOT NULL, note TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS owned_usb(usb_uuid TEXT PRIMARY KEY, account_id TEXT NOT NULL REFERENCES local_accounts(account_id), wrapped_owner_sk BLOB NOT NULL, UNIQUE(usb_uuid,account_id));
CREATE TABLE IF NOT EXISTS usb_members(usb_uuid TEXT NOT NULL, account_id TEXT NOT NULL, pk_fp TEXT NOT NULL, PRIMARY KEY(usb_uuid,pk_fp), FOREIGN KEY(usb_uuid,account_id) REFERENCES owned_usb(usb_uuid,account_id), FOREIGN KEY(pk_fp) REFERENCES identities(pk_fp) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS usb_delegations(usb_uuid TEXT NOT NULL, pk_fp TEXT NOT NULL, account_id TEXT NOT NULL, signature BLOB NOT NULL, granted_at INTEGER NOT NULL, PRIMARY KEY(usb_uuid,pk_fp), FOREIGN KEY(account_id,pk_fp) REFERENCES identities(account_id,pk_fp) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS core_dispatch_history(mail_id TEXT PRIMARY KEY REFERENCES relay(mail_id) ON DELETE CASCADE, push_count INTEGER NOT NULL DEFAULT 0, last_pushed_at INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS account_read_state(account_id TEXT NOT NULL, mail_id TEXT NOT NULL, owner_fp TEXT NOT NULL, origin TEXT NOT NULL, PRIMARY KEY(account_id,mail_id,owner_fp,origin));
CREATE TABLE IF NOT EXISTS identity_backups(account_id TEXT NOT NULL, pk_fp TEXT NOT NULL, encrypted_seed BLOB, backed_up INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account_id,pk_fp), FOREIGN KEY(account_id,pk_fp) REFERENCES identities(account_id,pk_fp) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS contact_verification_history(id INTEGER PRIMARY KEY AUTOINCREMENT, account_id TEXT NOT NULL, fp TEXT NOT NULL, action TEXT NOT NULL, method TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', at_time INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_contact_verify_hist ON contact_verification_history(account_id, fp, id DESC);
CREATE TABLE IF NOT EXISTS login_attempts(username TEXT PRIMARY KEY, failed_count INTEGER NOT NULL DEFAULT 0, locked_until INTEGER NOT NULL DEFAULT 0, last_failed_at INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS account_kdf_params(account_id TEXT PRIMARY KEY REFERENCES local_accounts(account_id) ON DELETE CASCADE, m_cost INTEGER NOT NULL, t_cost INTEGER NOT NULL, p_cost INTEGER NOT NULL);")?;
        let delivery_ddl: Option<String> = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='local_delivery'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if delivery_ddl.is_some_and(|sql| !sql.contains("UNDECRYPTABLE")) {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(
                "CREATE TABLE local_delivery_v2(mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, header_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, confirmed_at INTEGER, state TEXT NOT NULL CHECK(state IN ('WAIT_UNLOCK','NEED_SIGN','SIGNED','EXPIRED','UNDECRYPTABLE','SIGN_FAILED')), PRIMARY KEY(mail_id,receiver_fp));
                 INSERT INTO local_delivery_v2 SELECT mail_id,receiver_fp,header_hash,expires_at,confirmed_at,state FROM local_delivery;
                 DROP TABLE local_delivery;
                 ALTER TABLE local_delivery_v2 RENAME TO local_delivery;",
            )?;
            tx.commit()?;
        }
        let usb_members_ddl: Option<String> = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='usb_members'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if usb_members_ddl.is_some_and(|sql| sql.contains("REFERENCES identities(account_id,pk_fp)")) {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(
                "CREATE TABLE usb_members_v2(usb_uuid TEXT NOT NULL, account_id TEXT NOT NULL, pk_fp TEXT NOT NULL, PRIMARY KEY(usb_uuid,pk_fp), FOREIGN KEY(usb_uuid,account_id) REFERENCES owned_usb(usb_uuid,account_id), FOREIGN KEY(pk_fp) REFERENCES identities(pk_fp) ON DELETE CASCADE);
                 INSERT INTO usb_members_v2 SELECT usb_uuid,account_id,pk_fp FROM usb_members;
                 DROP TABLE usb_members;
                 ALTER TABLE usb_members_v2 RENAME TO usb_members;",
            )?;
            tx.commit()?;
        }
        Ok(Self { db })
    }
    pub fn create_account(
        &self,
        account_id: &str,
        username: &str,
        password: &str,
    ) -> Result<Session> {
        if account_id.is_empty() || username.is_empty() || password.is_empty() {
            return Err(NodeError::Invalid("empty account fields".into()));
        }
        let argon2 = strong_argon2()?;
        let salt = SaltString::generate(&mut OsRng);
        let hash = argon2
            .hash_password(password.as_bytes(), &salt)
            .map_err(|_| NodeError::Crypto)?
            .to_string();
        let mut kdf_salt = [0u8; 16];
        AeadRng.fill_bytes(&mut kdf_salt);
        let mut master = [0u8; 32];
        AeadRng.fill_bytes(&mut master);
        let mut wrapping = account_password_key(
            password,
            &kdf_salt,
            Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)),
        )?;
        let wrapped = seal(&wrapping, &master)?;
        wrapping.zeroize();
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO local_accounts VALUES (?1,?2,?3,?4,?5)",
            params![account_id, username, hash, kdf_salt.as_slice(), wrapped],
        )?;
        tx.execute(
            "INSERT INTO account_kdf_params VALUES(?1,?2,?3,?4)",
            params![account_id, STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P],
        )?;
        tx.execute("INSERT OR IGNORE INTO initial_admin VALUES(1,?1)", [account_id])?;
        tx.execute("INSERT OR IGNORE INTO desktop_admin SELECT account_id FROM initial_admin", [])?;
        tx.commit()?;
        Ok(Session {
            account_id: account_id.to_owned(),
            master,
        })
    }
    pub fn unlock(&self, username: &str, password: &str) -> Result<Session> {
        let row: Option<(String,String,Vec<u8>,Vec<u8>)> = self.db.query_row("SELECT account_id,password_hash,kdf_salt,wrapped_master_key FROM local_accounts WHERE username=?1",[username],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let Some((account_id, hash, salt, wrapped)) = row else {
            if let Ok(mut dummy) = account_password_key(
                password,
                b"FF_DUMMY_SALT_31",
                Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)),
            ) {
                dummy.zeroize();
            }
            return Err(NodeError::Authentication);
        };
        let parsed = PasswordHash::new(&hash).map_err(|_| NodeError::Authentication)?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .map_err(|_| NodeError::Authentication)?;
        let kdf: Option<(u32, u32, u32)> = self
            .db
            .query_row(
                "SELECT m_cost,t_cost,p_cost FROM account_kdf_params WHERE account_id=?1",
                [&account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let mut key = account_password_key(password, &salt, kdf)?;
        let decrypted = unseal(&key, &wrapped);
        key.zeroize();
        let mut bytes = decrypted.map_err(|_| NodeError::Authentication)?;
        let master: [u8; 32] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| NodeError::Authentication)?;
        bytes.zeroize();
        if kdf != Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)) {
            if let Ok(strong) = strong_argon2() {
                let new_salt_str = SaltString::generate(&mut OsRng);
                if let Ok(new_hash) = strong.hash_password(password.as_bytes(), &new_salt_str) {
                    let mut new_kdf_salt = [0u8; 16];
                    AeadRng.fill_bytes(&mut new_kdf_salt);
                    if let Ok(mut new_wrap) = account_password_key(
                        password,
                        &new_kdf_salt,
                        Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)),
                    ) {
                        if let Ok(new_wrapped) = seal(&new_wrap, &master) {
                            let tx = self.db.unchecked_transaction()?;
                            tx.execute(
                                "UPDATE local_accounts SET password_hash=?1,kdf_salt=?2,wrapped_master_key=?3 WHERE account_id=?4",
                                params![new_hash.to_string(), new_kdf_salt.as_slice(), new_wrapped, account_id],
                            )?;
                            tx.execute(
                                "INSERT OR REPLACE INTO account_kdf_params VALUES(?1,?2,?3,?4)",
                                params![account_id, STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P],
                            )?;
                            tx.commit()?;
                        }
                        new_wrap.zeroize();
                    }
                }
            }
        }
        Ok(Session { account_id, master })
    }

    /// Re-wrap the existing account master key with a new login password without touching encrypted mail/identity data.
    pub fn change_password(
        &self,
        session: &Session,
        current_password: &str,
        new_password: &str,
    ) -> Result<()> {
        let row: Option<(String, String, Vec<u8>, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT username,password_hash,kdf_salt,wrapped_master_key FROM local_accounts WHERE account_id=?1",
                [&session.account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((username, hash, salt, wrapped)) = row else {
            return Err(NodeError::Authentication);
        };
        let parsed = PasswordHash::new(&hash).map_err(|_| NodeError::Authentication)?;
        Argon2::default()
            .verify_password(current_password.as_bytes(), &parsed)
            .map_err(|_| NodeError::Authentication)?;
        let kdf: Option<(u32, u32, u32)> = self
            .db
            .query_row(
                "SELECT m_cost,t_cost,p_cost FROM account_kdf_params WHERE account_id=?1",
                [&session.account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let mut old_key = account_password_key(current_password, &salt, kdf)?;
        let decrypted = unseal(&old_key, &wrapped);
        old_key.zeroize();
        let mut bytes = decrypted.map_err(|_| NodeError::Authentication)?;
        let matches_master = bytes.as_slice() == session.master.as_slice();
        bytes.zeroize();
        if !matches_master {
            return Err(NodeError::Authentication);
        }
        if new_password == current_password {
            return Err(NodeError::Invalid("新密码不能与当前密码相同".into()));
        }
        validate_new_password(&username, new_password)?;
        let strong = strong_argon2()?;
        let new_salt_str = SaltString::generate(&mut OsRng);
        let new_hash = strong
            .hash_password(new_password.as_bytes(), &new_salt_str)
            .map_err(|_| NodeError::Crypto)?
            .to_string();
        let mut new_kdf_salt = [0u8; 16];
        AeadRng.fill_bytes(&mut new_kdf_salt);
        let mut new_wrap = account_password_key(
            new_password,
            &new_kdf_salt,
            Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)),
        )?;
        let new_wrapped = seal(&new_wrap, &session.master);
        new_wrap.zeroize();
        let new_wrapped = new_wrapped?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "UPDATE local_accounts SET password_hash=?1,kdf_salt=?2,wrapped_master_key=?3 WHERE account_id=?4",
            params![
                new_hash,
                new_kdf_salt.as_slice(),
                new_wrapped,
                session.account_id
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO account_kdf_params VALUES(?1,?2,?3,?4)",
            params![
                session.account_id,
                STRONG_ARGON2_M_KIB,
                STRONG_ARGON2_T,
                STRONG_ARGON2_P
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Return active brute-force cooldown remaining in seconds, clamping rollback anomalies.
    pub fn login_cooldown_remaining(&self, username: &str, now: u64) -> Result<u64> {
        let user = username.trim();
        if user.is_empty() {
            return Ok(0);
        }
        let locked_until: Option<u64> = self
            .db
            .query_row(
                "SELECT locked_until FROM login_attempts WHERE username=?1",
                [user],
                |r| r.get(0),
            )
            .optional()?;
        let Some(until) = locked_until else {
            return Ok(0);
        };
        if until <= now {
            return Ok(0);
        }
        let remaining = until - now;
        if remaining > MAX_LOGIN_COOLDOWN_SECS {
            let clamped = now.saturating_add(MAX_LOGIN_COOLDOWN_SECS);
            self.db.execute(
                "UPDATE login_attempts SET locked_until=?1 WHERE username=?2",
                params![clamped, user],
            )?;
            return Ok(MAX_LOGIN_COOLDOWN_SECS);
        }
        Ok(remaining)
    }

    /// Unlock an account with persistent per-username exponential backoff and audit warning.
    pub fn unlock_guarded(&self, username: &str, password: &str, now: u64) -> Result<(Session, u64)> {
        let user = username.trim();
        if user.is_empty() {
            return Err(NodeError::Authentication);
        }
        let rem = self.login_cooldown_remaining(user, now)?;
        if rem > 0 {
            return Err(NodeError::Locked(rem));
        }
        match self.unlock(user, password) {
            Ok(session) => {
                let prior_failures: u64 = self
                    .db
                    .query_row(
                        "SELECT failed_count FROM login_attempts WHERE username=?1",
                        [user],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(0);
                let tx = self.db.unchecked_transaction()?;
                tx.execute("DELETE FROM login_attempts WHERE username=?1", [user])?;
                tx.execute(
                    "DELETE FROM login_attempts WHERE last_failed_at<?1",
                    [now.saturating_sub(86400)],
                )?;
                tx.commit()?;
                if prior_failures >= 3 {
                    let _ = self.save_report(
                        &session,
                        now,
                        &format!("安全提醒：本次登录前检测到 {prior_failures} 次失败的登录尝试"),
                    );
                }
                Ok((session, prior_failures))
            }
            Err(NodeError::Authentication) => {
                let prior_failures: u64 = self
                    .db
                    .query_row(
                        "SELECT failed_count FROM login_attempts WHERE username=?1",
                        [user],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(0);
                let next_count = prior_failures.saturating_add(1);
                let cooldown = login_cooldown_for_failures(next_count);
                let locked_until = now.saturating_add(cooldown);
                let tx = self.db.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO login_attempts(username,failed_count,locked_until,last_failed_at) VALUES(?1,?2,?3,?4)
                     ON CONFLICT(username) DO UPDATE SET failed_count=excluded.failed_count,locked_until=excluded.locked_until,last_failed_at=excluded.last_failed_at",
                    params![user, next_count, locked_until, now],
                )?;
                tx.execute(
                    "DELETE FROM login_attempts WHERE last_failed_at<?1 AND (SELECT count(*) FROM login_attempts)>500",
                    [now.saturating_sub(86400)],
                )?;
                tx.commit()?;
                if cooldown > 0 {
                    Err(NodeError::Locked(cooldown))
                } else {
                    Err(NodeError::Authentication)
                }
            }
            Err(e) => Err(e),
        }
    }
    fn put_identity(
        &self,
        session: &Session,
        fp: &str,
        public_json: &[u8],
        secret: &[u8],
    ) -> Result<()> {
        let encrypted = session.encrypt(secret)?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT INTO identities(pk_fp,account_id,public_json,encrypted_secret) VALUES(?1,?2,?3,?4)",params![fp,session.account_id,public_json,encrypted])?;
        tx.execute("INSERT INTO public_keys(pk_fp,public_json) VALUES(?1,?2) ON CONFLICT(pk_fp) DO UPDATE SET public_json=excluded.public_json",params![fp,public_json])?;
        tx.commit()?;
        Ok(())
    }
    pub fn identity_secret(&self, session: &Session, fp: &str) -> Result<Vec<u8>> {
        let enc: Vec<u8> = self.db.query_row(
            "SELECT encrypted_secret FROM identities WHERE account_id=?1 AND pk_fp=?2 AND active=1",
            params![session.account_id, fp],
            |r| r.get(0),
        )?;
        session.decrypt(&enc)
    }
    pub fn archive(
        &self,
        session: &Session,
        mail_id: &str,
        owner_fp: &str,
        origin: &str,
        data: &[u8],
    ) -> Result<()> {
        if origin != "SENT" && origin != "INBOX" {
            return Err(NodeError::Invalid("unknown origin".into()));
        }
        let encrypted = session.encrypt(data)?;
        self.db.execute(
            "INSERT OR IGNORE INTO account_messages VALUES(?1,?2,?3,?4,?5)",
            params![session.account_id, mail_id, owner_fp, origin, encrypted],
        )?;
        Ok(())
    }
    pub fn read_archive(
        &self,
        session: &Session,
        mail_id: &str,
        owner_fp: &str,
        origin: &str,
    ) -> Result<Vec<u8>> {
        let enc:Vec<u8>=self.db.query_row("SELECT content FROM account_messages WHERE account_id=?1 AND mail_id=?2 AND owner_fp=?3 AND origin=?4",params![session.account_id,mail_id,owner_fp,origin],|r|r.get(0))?;
        session.decrypt(&enc)
    }
    pub fn delete_archive(
        &self,
        session: &Session,
        mail_id: &str,
        owner_fp: &str,
        origin: &str,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM account_messages WHERE account_id=?1 AND mail_id=?2 AND owner_fp=?3 AND origin=?4",params![session.account_id,mail_id,owner_fp,origin])?;
        tx.execute("DELETE FROM account_read_state WHERE account_id=?1 AND mail_id=?2 AND owner_fp=?3 AND origin=?4",params![session.account_id,mail_id,owner_fp,origin])?;
        if origin == "SENT" {
            tx.execute(
                "DELETE FROM sender_original WHERE account_id=?1 AND sender_fp=?2 AND mail_id=?3",
                params![session.account_id, owner_fp, mail_id],
            )?;
            tx.execute(
                "DELETE FROM sender_evidence WHERE account_id=?1 AND sender_fp=?2 AND mail_id=?3",
                params![session.account_id, owner_fp, mail_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

impl Node {
    /// Save the plaintext archive and durable receipt obligation together. Existing
    /// delivery events suppress re-creation after the user deletes an inbox item.
    fn persist_delivery(
        &self,
        session: &Session,
        mail_id: &str,
        receiver_fp: &str,
        header_hash: &str,
        expires_at: i64,
        confirmed_at: i64,
        archive: &[u8],
    ) -> Result<bool> {
        let encrypted = session.encrypt(archive)?;
        let tx = self.db.unchecked_transaction()?;
        let owns: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2 AND active=1)",
            params![session.account_id, receiver_fp],
            |r| r.get(0),
        )?;
        if !owns {
            return Err(NodeError::Authentication);
        }
        let prior: Option<String> = tx
            .query_row(
                "SELECT state FROM local_delivery WHERE mail_id=?1 AND receiver_fp=?2",
                params![mail_id, receiver_fp],
                |r| r.get(0),
            )
            .optional()?;
        if matches!(
            prior.as_deref(),
            Some("NEED_SIGN" | "SIGNED" | "EXPIRED" | "UNDECRYPTABLE" | "SIGN_FAILED")
        ) {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO account_messages VALUES(?1,?2,?3,'INBOX',?4)",
            params![session.account_id, mail_id, receiver_fp, encrypted],
        )?;
        tx.execute("INSERT INTO inbox_metadata(account_id,mail_id,owner_fp,header,received) VALUES(?1,?2,?3,(SELECT header FROM relay WHERE mail_id=?2),?4)",params![session.account_id,mail_id,receiver_fp,confirmed_at])?;
        tx.execute("INSERT INTO local_delivery(mail_id,receiver_fp,header_hash,expires_at,confirmed_at,state) VALUES(?1,?2,?3,?4,?5,'NEED_SIGN') ON CONFLICT(mail_id,receiver_fp) DO UPDATE SET header_hash=excluded.header_hash,expires_at=excluded.expires_at,confirmed_at=excluded.confirmed_at,state='NEED_SIGN'",params![mail_id,receiver_fp,header_hash,expires_at,confirmed_at])?;
        tx.commit()?;
        Ok(true)
    }
    pub fn register_owned_usb(
        &self,
        session: &Session,
        uuid: &str,
        owner_secret: &[u8],
    ) -> Result<()> {
        let wrapped = session.encrypt(owner_secret)?;
        self.db.execute(
            "INSERT INTO owned_usb VALUES(?1,?2,?3)",
            params![uuid, session.account_id, wrapped],
        )?;
        Ok(())
    }
    pub fn usb_owner_secret(&self, session: &Session, uuid: &str) -> Result<Vec<u8>> {
        let enc: Vec<u8> = self.db.query_row(
            "SELECT wrapped_owner_sk FROM owned_usb WHERE usb_uuid=?1 AND account_id=?2",
            params![uuid, session.account_id],
            |r| r.get(0),
        )?;
        session.decrypt(&enc)
    }
    fn usb_delegation_msg(uuid: &str, fp: &str) -> Vec<u8> {
        let mut msg = b"FF_USB_DELEGATE31\0".to_vec();
        msg.extend(uuid.as_bytes());
        msg.push(0);
        msg.extend(fp.as_bytes());
        msg
    }
    fn verify_usb_delegation(id: &PublicIdentity, uuid: &str, sig: &[u8]) -> bool {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        use ed25519_dalek::{Signature, VerifyingKey};
        let Ok(pk_vec) = URL_SAFE_NO_PAD.decode(&id.ed25519_pk) else {
            return false;
        };
        let Ok(pk_bytes): std::result::Result<[u8; 32], _> = pk_vec.try_into() else {
            return false;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&pk_bytes) else {
            return false;
        };
        let Ok(sig) = Signature::from_slice(sig) else {
            return false;
        };
        vk.verify_strict(&Self::usb_delegation_msg(uuid, &id.pk_fp), &sig)
            .is_ok()
    }
    pub fn is_local_owned_usb(&self, uuid: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM owned_usb WHERE usb_uuid=?1)",
            [uuid],
            |r| r.get(0),
        )?)
    }
    pub fn grant_usb_delegation(
        &self,
        session: &Session,
        uuid: &str,
        fp: &str,
        now: u64,
    ) -> Result<()> {
        use ed25519_dalek::{Signer, SigningKey};
        let usb_owner: Option<String> = self
            .db
            .query_row(
                "SELECT account_id FROM owned_usb WHERE usb_uuid=?1",
                [uuid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(owner) = usb_owner else {
            return Err(NodeError::Invalid("仅同机账号创建的萤火 U 盘支持代收发授权".into()));
        };
        if owner == session.account_id {
            return Err(NodeError::Invalid("归属账号请直接勾选本账号身份并保存绑定".into()));
        }
        let active: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2 AND active=1)",
            params![session.account_id, fp],
            |r| r.get(0),
        )?;
        if !active {
            return Err(NodeError::Invalid("只能授权本账号当前已启用的身份".into()));
        }
        let mut secret = self.identity_secret(session, fp)?;
        let ed_bytes: [u8; 32] = secret
            .get(..32)
            .ok_or(NodeError::Crypto)?
            .try_into()
            .map_err(|_| NodeError::Crypto)?;
        let signing = SigningKey::from_bytes(&ed_bytes);
        secret.zeroize();
        let sig = signing.sign(&Self::usb_delegation_msg(uuid, fp)).to_bytes();
        self.db.execute(
            "INSERT OR REPLACE INTO usb_delegations(usb_uuid,pk_fp,account_id,signature,granted_at) VALUES(?1,?2,?3,?4,?5)",
            params![uuid, fp, session.account_id, sig.as_slice(), now],
        )?;
        Ok(())
    }
    pub fn revoke_usb_delegation(&self, session: &Session, uuid: &str, fp: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM usb_delegations WHERE usb_uuid=?1 AND pk_fp=?2 AND account_id=?3",
            params![uuid, fp, session.account_id],
        )?;
        Ok(())
    }
    pub fn account_usb_delegations(&self, session: &Session, uuid: &str) -> Result<Vec<String>> {
        let mut stmt = self.db.prepare(
            "SELECT d.pk_fp,i.public_json,d.signature
             FROM usb_delegations d
             JOIN identities i ON i.account_id=d.account_id AND i.pk_fp=d.pk_fp
             WHERE d.usb_uuid=?1 AND d.account_id=?2 AND i.active=1
             ORDER BY d.pk_fp",
        )?;
        let rows = stmt
            .query_map(params![uuid, session.account_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (fp, pub_raw, sig) in rows {
            if let Ok(id) = serde_json::from_slice::<PublicIdentity>(&pub_raw) {
                if Self::verify_usb_delegation(&id, uuid, &sig) {
                    out.push(fp);
                }
            }
        }
        Ok(out)
    }
    pub fn verified_usb_delegations(
        &self,
        session: &Session,
        uuid: &str,
    ) -> Result<Vec<(PublicIdentity, String)>> {
        let owns: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM owned_usb WHERE usb_uuid=?1 AND account_id=?2)",
            params![uuid, session.account_id],
            |r| r.get(0),
        )?;
        if !owns {
            return Err(NodeError::Authentication);
        }
        let mut stmt = self.db.prepare(
            "SELECT i.public_json,d.signature,la.username
             FROM usb_delegations d
             JOIN identities i ON i.account_id=d.account_id AND i.pk_fp=d.pk_fp
             JOIN local_accounts la ON la.account_id=d.account_id
             WHERE d.usb_uuid=?1 AND d.account_id!=?2 AND i.active=1
             ORDER BY d.granted_at ASC, d.pk_fp ASC",
        )?;
        let rows = stmt
            .query_map(params![uuid, session.account_id], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (pub_raw, sig, username) in rows {
            if let Ok(id) = serde_json::from_slice::<PublicIdentity>(&pub_raw) {
                if Self::verify_usb_delegation(&id, uuid, &sig) {
                    out.push((id, username));
                }
            }
        }
        Ok(out)
    }
    pub fn set_usb_members(&self, session: &Session, uuid: &str, members: &[String]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let owns: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM owned_usb WHERE usb_uuid=?1 AND account_id=?2)",
            params![uuid, session.account_id],
            |r| r.get(0),
        )?;
        if !owns {
            return Err(NodeError::Authentication);
        }
        tx.execute(
            "DELETE FROM usb_members WHERE usb_uuid=?1 AND account_id=?2",
            params![uuid, session.account_id],
        )?;
        for fp in members {
            let own_active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2 AND active=1)",
                params![session.account_id, fp],
                |r| r.get(0),
            )?;
            let delegated_ok = if own_active {
                true
            } else {
                let row: Option<(Vec<u8>, Vec<u8>)> = tx
                    .query_row(
                        "SELECT i.public_json,d.signature
                         FROM usb_delegations d
                         JOIN identities i ON i.account_id=d.account_id AND i.pk_fp=d.pk_fp
                         WHERE d.usb_uuid=?1 AND d.pk_fp=?2 AND d.account_id!=?3 AND i.active=1",
                        params![uuid, fp, session.account_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                row.is_some_and(|(pub_raw, sig)| {
                    serde_json::from_slice::<PublicIdentity>(&pub_raw)
                        .ok()
                        .is_some_and(|id| Self::verify_usb_delegation(&id, uuid, &sig))
                })
            };
            if !delegated_ok {
                return Err(NodeError::Invalid(
                    "USB member is not an active identity of this account or a verified local delegation".into(),
                ));
            }
            tx.execute(
                "INSERT INTO usb_members VALUES(?1,?2,?3)",
                params![uuid, session.account_id, fp],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn usb_members(&self, session: &Session, uuid: &str) -> Result<Vec<String>> {
        let _: String = self.db.query_row(
            "SELECT usb_uuid FROM owned_usb WHERE usb_uuid=?1 AND account_id=?2",
            params![uuid, session.account_id],
            |r| r.get(0),
        )?;
        let mut stmt = self.db.prepare(
            "SELECT pk_fp FROM usb_members WHERE usb_uuid=?1 AND account_id=?2 ORDER BY pk_fp",
        )?;
        let rows = stmt
            .query_map(params![uuid, session.account_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_encrypted_accounts_and_durable_deletion() -> Result<()> {
        let node = Node::memory()?;
        let a = node.create_account("a", "alice", "password-a")?;
        let b = node.create_account("b", "bob", "password-b")?;
        assert!(node.unlock("alice", "wrong").is_err());
        node.put_identity(&a, "a-fp", b"public", b"private-a")?;
        node.put_identity(&b, "b-fp", b"public-b", b"private-b")?;
        assert!(node.identity_secret(&b, "a-fp").is_err());
        assert_eq!(
            node.identity_secret(&node.unlock("alice", "password-a")?, "a-fp")?,
            b"private-a"
        );
        let stored: Vec<u8> = node.db.query_row(
            "SELECT encrypted_secret FROM identities WHERE pk_fp='a-fp'",
            [],
            |r| r.get(0),
        )?;
        assert!(!stored.windows(9).any(|w| w == b"private-a"));
        assert!(node.persist_delivery(&a, "mail", "a-fp", "hash", 100, 10, b"secret body")?);
        assert_eq!(
            node.read_archive(&a, "mail", "a-fp", "INBOX")?,
            b"secret body"
        );
        assert!(node.read_archive(&b, "mail", "a-fp", "INBOX").is_err());
        node.delete_archive(&a, "mail", "a-fp", "INBOX")?;
        assert!(!node.persist_delivery(&a, "mail", "a-fp", "hash", 100, 10, b"secret body")?);
        assert!(node.read_archive(&a, "mail", "a-fp", "INBOX").is_err());
        node.register_owned_usb(&a, "usb", b"owner-secret")?;
        node.set_usb_members(&a, "usb", &["a-fp".into()])?;
        assert!(node.set_usb_members(&b, "usb", &["b-fp".into()]).is_err());
        assert!(node.set_usb_members(&a, "usb", &["b-fp".into()]).is_err());
        assert_eq!(node.usb_members(&a, "usb")?, vec!["a-fp"]);
        node.put_identity(&a,"other",b"other public",b"other secret")?;
        node.archive(&a,"keep","other","SENT",b"survives")?;
        node.archive(&a,"remove","a-fp","SENT",b"deleted")?;
        node.save_draft(&a,"remove",br#"{"sender":"a-fp"}"#)?;
        node.save_draft(&a,"keep",br#"{"sender":"other"}"#)?;
        assert!(node.delete_identity(&b,"a-fp").is_err());
        node.delete_identity(&a,"a-fp")?;
        assert!(node.identity_secret(&a,"a-fp").is_err());
        assert!(node.read_archive(&a,"remove","a-fp","SENT").is_err());
        assert_eq!(node.read_archive(&a,"keep","other","SENT")?,b"survives");
        assert_eq!(node.drafts(&a)?.len(),1);
        assert_eq!(node.drafts(&a)?[0].0,"keep");
        assert!(node.usb_members(&a,"usb")?.is_empty());
        Ok(())
    }
}

use crate::media::Snapshot;
use crate::protocol::{self, Header, PublicIdentity, Receipt};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdmitOutcome {
    Accepted,
    Existing,
    PublicHydrated,
    Skipped,
}

fn protocol_error(e: anyhow::Error) -> NodeError {
    NodeError::Invalid(e.to_string())
}
impl Node {
    fn import_identity_in(db: &Connection, identity: &PublicIdentity) -> Result<()> {
        identity.validate().map_err(protocol_error)?;
        let existing: Option<Vec<u8>> = db
            .query_row(
                "SELECT public_json FROM public_keys WHERE pk_fp=?1",
                [&identity.pk_fp],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old_raw) = existing {
            let old: PublicIdentity = serde_json::from_slice(&old_raw)?;
            if old.ed25519_pk != identity.ed25519_pk || old.x25519_pk != identity.x25519_pk {
                return Err(NodeError::Invalid("conflicting public key".into()));
            }
            if !old.nickname.trim().is_empty() || identity.nickname.trim().is_empty() {
                return Ok(());
            }
            let is_local: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM identities WHERE pk_fp=?1)",
                [&identity.pk_fp],
                |r| r.get(0),
            )?;
            if is_local {
                return Ok(());
            }
        }
        let bytes = serde_json::to_vec(identity)?;
        db.execute(
            "INSERT INTO public_keys VALUES(?1,?2) ON CONFLICT(pk_fp) DO UPDATE SET public_json=excluded.public_json",
            params![identity.pk_fp, bytes],
        )?;
        Ok(())
    }
    pub fn import_identity(&self, identity: &PublicIdentity) -> Result<()> {
        Self::import_identity_in(&self.db, identity)
    }
    fn public_identity_in(db: &Connection, fp: &str) -> Result<PublicIdentity> {
        let raw: Vec<u8> = db.query_row(
            "SELECT public_json FROM public_keys WHERE pk_fp=?1",
            [fp],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_slice(&raw)?)
    }
    fn public_identity_cached(
        db: &Connection,
        cache: &mut std::collections::HashMap<String, PublicIdentity>,
        fp: &str,
    ) -> Result<PublicIdentity> {
        if let Some(id) = cache.get(fp) {
            return Ok(id.clone());
        }
        let id = Self::public_identity_in(db, fp)?;
        cache.insert(fp.to_owned(), id.clone());
        Ok(id)
    }
    fn public_identity(&self, fp: &str) -> Result<PublicIdentity> {
        Self::public_identity_in(&self.db, fp)
    }
    pub fn add_identity(
        &self,
        session: &Session,
        identity: &PublicIdentity,
        signing_secret: &[u8; 32],
        encryption_secret: &[u8; 32],
    ) -> Result<()> {
        let (ed, x) = identity.validate().map_err(protocol_error)?;
        if ed25519_dalek::SigningKey::from_bytes(signing_secret)
            .verifying_key()
            .to_bytes()
            != ed
            || x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*encryption_secret))
                .to_bytes()
                != x
        {
            return Err(NodeError::Invalid("identity secret mismatch".into()));
        }
        let mut secret = [0u8; 64];
        secret[..32].copy_from_slice(signing_secret);
        secret[32..].copy_from_slice(encryption_secret);
        let result = self.put_identity(
            session,
            &identity.pk_fp,
            &serde_json::to_vec(identity)?,
            &secret,
        );
        secret.zeroize();
        result
    }
    fn queue_local_delivery(db: &Connection, header: &Header) -> Result<()> {
        if header.recipient_type == "DIRECT" {
            let hash = protocol::header_hash(header).map_err(protocol_error)?;
            for fp in &header.recipient_fps {
                db.execute(
                    "INSERT OR IGNORE INTO local_delivery(mail_id,receiver_fp,header_hash,expires_at,state) SELECT ?1,pk_fp,?2,?3,'WAIT_UNLOCK' FROM identities WHERE pk_fp=?4 AND active=1",
                    params![header.mail_id, &hash, header.expires_at, fp],
                )?;
            }
        }
        Ok(())
    }
    fn last_trusted_clock_in(db: &Connection) -> Result<Option<u64>> {
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM desktop_settings WHERE key='last_trusted_clock'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|v| v.parse::<u64>().ok()))
    }

    fn admission_clock_ceiling_in(db: &Connection, now: u64) -> Result<u64> {
        const MIN_PLAUSIBLE_EPOCH: u64 = 1_700_000_000;
        const MAX_BACKWARD_SKEW: u64 = 3600;
        const MAX_FORWARD_JUMP: u64 = 365 * 86400;
        let prev = Self::last_trusted_clock_in(db)?;
        if now >= MIN_PLAUSIBLE_EPOCH {
            if let Some(last) = prev {
                if now.saturating_add(MAX_BACKWARD_SKEW) < last
                    || now > last.saturating_add(MAX_FORWARD_JUMP)
                {
                    return Ok(last);
                }
            }
            Ok(now)
        } else {
            Ok(prev.unwrap_or(now))
        }
    }

    fn admission_clock_ceiling(&self, now: u64) -> Result<u64> {
        Self::admission_clock_ceiling_in(&self.db, now)
    }

    fn effective_expiry_now_in(db: &Connection, now: u64) -> Result<u64> {
        const MAX_FORWARD_JUMP: u64 = 365 * 86400;
        if let Some(last) = Self::last_trusted_clock_in(db)? {
            if now > last.saturating_add(MAX_FORWARD_JUMP) {
                return Ok(last);
            }
        }
        Ok(now)
    }

    pub fn ingest(&self, header: &Header, payload: Option<&[u8]>, now: u64) -> Result<bool> {
        let mut tx = self.db.unchecked_transaction()?;
        let policy = AdmissionPolicy::load(&tx)?;
        let ceiling = Self::admission_clock_ceiling_in(&tx, now)?;
        let expiry_now = Self::effective_expiry_now_in(&tx, now)?;
        let trusted_sender = policy::is_trusted_sender(&tx, &header.sender_fp)?;
        let active_local_fps: std::collections::HashSet<String> = {
            let mut s = tx.prepare("SELECT pk_fp FROM identities WHERE active=1")?;
            let out = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            out
        };
        let mut pubkey_cache = std::collections::HashMap::new();
        let need_payload = payload.is_some();
        let outcome = Self::admit_in_tx(
            &mut tx,
            header,
            need_payload,
            &mut |_| Ok(payload.map(std::borrow::Cow::Borrowed)),
            now,
            ceiling,
            expiry_now,
            &policy,
            0,
            0,
            None,
            trusted_sender,
            &active_local_fps,
            &mut pubkey_cache,
        )?;
        tx.commit()?;
        Ok(matches!(outcome, AdmitOutcome::Accepted | AdmitOutcome::PublicHydrated))
    }

    #[allow(clippy::too_many_arguments)]
    fn admit_in_tx<'a, F>(
        tx: &mut rusqlite::Transaction<'_>,
        header: &Header,
        need_payload: bool,
        load_payload: &mut F,
        now: u64,
        ceiling: u64,
        expiry_now: u64,
        policy: &AdmissionPolicy,
        batch_count: u32,
        global_untrusted_batch_count: u32,
        batch: Option<(&str, usize)>,
        trusted_sender: bool,
        active_local_fps: &std::collections::HashSet<String>,
        pubkey_cache: &mut std::collections::HashMap<String, PublicIdentity>,
    ) -> Result<AdmitOutcome>
    where
        F: FnMut(&Header) -> Result<Option<std::borrow::Cow<'a, [u8]>>>,
    {
        if policy.banned.contains(&header.sender_fp) {
            return Err(NodeError::Denied("黑名单"));
        }
        if expiry_now > header.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS) {
            return Err(NodeError::Expired);
        }
        // Fast-path duplicate check in relay before repeating PoW/Ed25519 verification.
        let previous: Option<(Vec<u8>, bool, bool)> = tx
            .query_row(
                "SELECT header,completed,payload IS NULL FROM relay WHERE mail_id=?1",
                [&header.mail_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((old, completed, missing)) = previous {
            let h: Header = serde_json::from_slice(&old)?;
            if h != *header {
                return Err(NodeError::Invalid("conflicting mail id".into()));
            }
            if policy.pow_bits > protocol::POW_DIFFICULTY
                && !protocol::meets_pow(header, policy.pow_bits).map_err(protocol_error)?
            {
                return Err(NodeError::Denied("PoW 门槛"));
            }
            if !completed {
                if missing && need_payload {
                    if let Some(p) = load_payload(header)? {
                        protocol::verify_payload(header, &p).map_err(protocol_error)?;
                        let sp = tx.savepoint()?;
                        policy.check_or_evict_space(&sp, p.len(), trusted_sender)?;
                        sp.execute(
                            "UPDATE relay SET payload=COALESCE(payload,?2) WHERE mail_id=?1",
                            params![header.mail_id, p.as_ref()],
                        )?;
                        if header.recipient_type == "PUBLIC" {
                            sp.execute(
                                "INSERT OR IGNORE INTO public_arrivals VALUES(?1,?2)",
                                params![header.mail_id, now],
                            )?;
                        }
                        if header.recipient_type == "DIRECT"
                            && header
                                .recipient_fps
                                .iter()
                                .any(|fp| active_local_fps.contains(fp))
                        {
                            Self::queue_local_delivery(&sp, header)?;
                        }
                        sp.commit()?;
                        if header.recipient_type == "PUBLIC" {
                            return Ok(AdmitOutcome::PublicHydrated);
                        }
                        return Ok(AdmitOutcome::Existing);
                    }
                }
                if header.recipient_type == "DIRECT"
                    && header
                        .recipient_fps
                        .iter()
                        .any(|fp| active_local_fps.contains(fp))
                {
                    Self::queue_local_delivery(tx, header)?;
                }
            }
            return Ok(AdmitOutcome::Existing);
        }
        // PUBLIC messages without payload carry no receipts and must not create phantom arrivals.
        if header.recipient_type == "PUBLIC" && !need_payload {
            return Ok(AdmitOutcome::Skipped);
        }
        if !protocol::meets_pow(header, policy.pow_bits).map_err(protocol_error)? {
            return Err(NodeError::Denied("PoW 门槛"));
        }
        let sender = Self::public_identity_cached(tx, pubkey_cache, &header.sender_fp)?;
        protocol::verify_header(header, &sender).map_err(protocol_error)?;
        if header.created_at > ceiling.saturating_add(protocol::MAX_FUTURE_SKEW_SECS) {
            return Err(NodeError::Denied("未来时间戳"));
        }
        // Count new admissions for this physical batch across retries and restarts.
        let count = if let Some((commit, index)) = batch {
            tx.query_row(
                "SELECT admitted FROM admission_batches WHERE commit_id=?1 AND batch_no=?2 AND sender=?3",
                params![commit, index, header.sender_fp],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0)
        } else {
            batch_count
        };
        let global_count = if let Some((commit, index)) = batch {
            if !trusted_sender {
                tx.query_row(
                    "SELECT admitted FROM admission_batches WHERE commit_id=?1 AND batch_no=?2 AND sender='__UNTRUSTED_BATCH__'",
                    params![commit, index],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0)
            } else {
                0
            }
        } else {
            global_untrusted_batch_count
        };
        policy.check_new(tx, header, expiry_now, count, global_count, trusted_sender)?;
        let payload = if need_payload {
            load_payload(header)?
        } else {
            None
        };
        if header.recipient_type == "PUBLIC" && payload.is_none() {
            return Ok(AdmitOutcome::Skipped);
        }
        if let Some(ref p) = payload {
            protocol::verify_payload(header, p).map_err(protocol_error)?;
        }
        let bytes = serde_json::to_vec(header)?;
        let sp = tx.savepoint()?;
        policy.check_or_evict_space(
            &sp,
            bytes.len() + payload.as_ref().map_or(0, |p| p.len()),
            trusted_sender,
        )?;
        sp.execute(
            "INSERT INTO relay(mail_id,header,payload,expires_at) VALUES(?1,?2,?3,?4)",
            params![header.mail_id, bytes, payload.as_deref(), header.expires_at],
        )?;
        if header.recipient_type == "PUBLIC" {
            sp.execute(
                "INSERT OR IGNORE INTO public_arrivals VALUES(?1,?2)",
                params![header.mail_id, now],
            )?;
        }
        if let Some((commit, index)) = batch {
            let deadline = header.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS);
            sp.execute(
                "INSERT INTO admission_batches VALUES(?1,?2,?3,1,?4)
                ON CONFLICT(commit_id,batch_no,sender) DO UPDATE SET admitted=admitted+1,deadline=MAX(deadline,excluded.deadline)",
                params![commit, index, header.sender_fp, deadline],
            )?;
            if !trusted_sender {
                sp.execute(
                    "INSERT INTO admission_batches VALUES(?1,?2,'__UNTRUSTED_BATCH__',1,?3)
                    ON CONFLICT(commit_id,batch_no,sender) DO UPDATE SET admitted=admitted+1,deadline=MAX(deadline,excluded.deadline)",
                    params![commit, index, deadline],
                )?;
            }
        }
        if header.recipient_type == "DIRECT"
            && header
                .recipient_fps
                .iter()
                .any(|fp| active_local_fps.contains(fp))
        {
            Self::queue_local_delivery(&sp, header)?;
        }
        sp.commit()?;
        Ok(AdmitOutcome::Accepted)
    }

    fn try_process_one_delivery(
        &self,
        session: &Session,
        now: u64,
        id: &str,
        fp: &str,
        header: &Header,
        payload: &[u8],
    ) -> Result<bool> {
        let sender = self.public_identity(&header.sender_fp)?;
        let receiver = self.public_identity(fp)?;
        let mut secret = zeroize::Zeroizing::new(self.identity_secret(session, fp)?);
        if secret.len() != 64 {
            return Err(NodeError::Crypto);
        }
        let key: [u8; 32] = secret[32..].try_into().unwrap();
        secret.zeroize();
        let body = protocol::open_mail(header, payload, &sender, Some((&receiver, &key)))
            .map_err(protocol_error)?;
        let data = serde_json::to_vec(&body)?;
        self.persist_delivery(
            session,
            id,
            fp,
            &protocol::header_hash(header).map_err(protocol_error)?,
            header.expires_at as i64,
            now as i64,
            &data,
        )
    }

    /// Decrypt each applicable message and commit the archive before attempting a signature.
    /// Individual malformed or undecryptable messages are quarantined (`UNDECRYPTABLE`) without blocking others.
    pub fn process_unlocked(&self, session: &Session, now: u64) -> Result<usize> {
        {
            let session_fps: std::collections::HashSet<String> = {
                let mut s = self.db.prepare(
                    "SELECT pk_fp FROM identities WHERE account_id=?1 AND active=1",
                )?;
                let out = s
                    .query_map([&session.account_id], |r| r.get::<_, String>(0))?
                    .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
                out
            };
            if !session_fps.is_empty() {
                let mut pending = self.db.prepare(
                    "SELECT r.header FROM relay r WHERE r.completed=0 AND r.payload IS NOT NULL AND r.expires_at+43200>=?1 AND json_extract(CAST(r.header AS TEXT),'$.recipient_type')='DIRECT'",
                )?;
                let headers = pending
                    .query_map([now], |r| r.get::<_, Vec<u8>>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                drop(pending);
                let mut to_queue: Vec<(Header, Vec<String>)> = Vec::new();
                for raw in headers {
                    let Ok(h) = serde_json::from_slice::<Header>(&raw) else {
                        continue;
                    };
                    let matched: Vec<String> = h
                        .recipient_fps
                        .iter()
                        .filter(|fp| session_fps.contains(*fp))
                        .cloned()
                        .collect();
                    if !matched.is_empty() {
                        to_queue.push((h, matched));
                    }
                }
                if !to_queue.is_empty() {
                    let tx = self.db.unchecked_transaction()?;
                    for (h, matched) in to_queue {
                        let Ok(hash) = protocol::header_hash(&h) else {
                            continue;
                        };
                        for fp in matched {
                            tx.execute(
                                "INSERT OR IGNORE INTO local_delivery(mail_id,receiver_fp,header_hash,expires_at,state) VALUES(?1,?2,?3,?4,'WAIT_UNLOCK')",
                                params![h.mail_id, fp, &hash, h.expires_at],
                            )?;
                        }
                    }
                    tx.commit()?;
                }
            }
        }
        let mut stmt = self.db.prepare(
            "SELECT d.mail_id,d.receiver_fp,r.header,r.payload FROM local_delivery d JOIN identities i ON i.pk_fp=d.receiver_fp JOIN relay r ON r.mail_id=d.mail_id WHERE i.account_id=?1 AND i.active=1 AND d.state='WAIT_UNLOCK' AND r.payload IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([&session.account_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut count = 0;
        for (id, fp, raw, payload) in rows {
            let header: Header = match serde_json::from_slice(&raw) {
                Ok(h) => h,
                Err(e) => {
                    let _ = self.db.execute(
                        "UPDATE local_delivery SET state='UNDECRYPTABLE' WHERE mail_id=?1 AND receiver_fp=?2 AND state='WAIT_UNLOCK'",
                        params![id, fp],
                    );
                    let _ = self.save_report(
                        session,
                        now,
                        &format!("隔离损坏信头邮件 {}：{e}", &id[..id.len().min(12)]),
                    );
                    continue;
                }
            };
            if now > header.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS) {
                continue;
            }
            match self.try_process_one_delivery(session, now, &id, &fp, &header, &payload) {
                Ok(true) => count += 1,
                Ok(false) => {}
                Err(e) => {
                    let _ = self.db.execute(
                        "UPDATE local_delivery SET state='UNDECRYPTABLE' WHERE mail_id=?1 AND receiver_fp=?2 AND state='WAIT_UNLOCK'",
                        params![id, fp],
                    );
                    let _ = self.save_report(
                        session,
                        now,
                        &format!("隔离无法解密邮件 {}：{e}", &id[..id.len().min(12)]),
                    );
                }
            }
        }
        let _ = self.sign_pending(session);
        Ok(count)
    }

    fn try_sign_one(
        &self,
        session: &Session,
        id: &str,
        fp: &str,
        time: u64,
        raw: &[u8],
    ) -> Result<()> {
        let h: Header = serde_json::from_slice(raw)?;
        let sender = self.public_identity(&h.sender_fp)?;
        let receiver = self.public_identity(fp)?;
        let mut secret = zeroize::Zeroizing::new(self.identity_secret(session, fp)?);
        if secret.len() != 64 {
            return Err(NodeError::Crypto);
        }
        let signing = ed25519_dalek::SigningKey::from_bytes(&secret[..32].try_into().unwrap());
        secret.zeroize();
        let receipt = protocol::issue_receipt(&h, &sender, &receiver, &signing, time)
            .map_err(protocol_error)?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO receipts VALUES(?1,?2,?3)",
            params![id, fp, serde_json::to_vec(&receipt)?],
        )?;
        tx.execute(
            "UPDATE local_delivery SET state='SIGNED' WHERE mail_id=?1 AND receiver_fp=?2 AND state='NEED_SIGN'",
            params![id, fp],
        )?;
        tx.commit()?;
        self.ingest_receipt(&receipt)?;
        Ok(())
    }

    pub fn sign_pending(&self, session: &Session) -> Result<usize> {
        let mut stmt = self.db.prepare(
            "SELECT d.mail_id,d.receiver_fp,d.confirmed_at,r.header FROM local_delivery d JOIN identities i ON i.pk_fp=d.receiver_fp JOIN relay r ON r.mail_id=d.mail_id WHERE i.account_id=?1 AND i.active=1 AND d.state='NEED_SIGN'",
        )?;
        let rows = stmt
            .query_map([&session.account_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut count = 0;
        for (id, fp, time, raw) in rows {
            match self.try_sign_one(session, &id, &fp, time, &raw) {
                Ok(()) => count += 1,
                Err(e) => {
                    let _ = self.db.execute(
                        "UPDATE local_delivery SET state='SIGN_FAILED' WHERE mail_id=?1 AND receiver_fp=?2 AND state='NEED_SIGN'",
                        params![id, fp],
                    );
                    let _ = self.save_report(
                        session,
                        time,
                        &format!("隔离签收失败邮件 {}：{e}", &id[..id.len().min(12)]),
                    );
                }
            }
        }
        Ok(count)
    }
    fn ingest_receipt_in_tx(
        tx: &rusqlite::Transaction<'_>,
        receipt: &Receipt,
        pubkey_cache: &mut std::collections::HashMap<String, PublicIdentity>,
    ) -> Result<bool> {
        let existing_raw: Option<Vec<u8>> = tx
            .query_row(
                "SELECT receipt FROM receipts WHERE mail_id=?1 AND receiver_fp=?2",
                params![receipt.target_mail_id, receipt.receiver_fp],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw_r) = existing_raw {
            if serde_json::from_slice::<Receipt>(&raw_r).ok().as_ref() == Some(receipt) {
                let needs_complete: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM relay WHERE mail_id=?1 AND completed=0)",
                    [&receipt.target_mail_id],
                    |r| r.get(0),
                )?;
                let needs_evidence: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sender_original WHERE mail_id=?1 AND NOT EXISTS(SELECT 1 FROM sender_evidence WHERE mail_id=?1 AND receiver_fp=?2))",
                    params![receipt.target_mail_id, receipt.receiver_fp],
                    |r| r.get(0),
                )?;
                if !needs_complete && !needs_evidence {
                    return Ok(false);
                }
            }
        }
        let raw: Vec<u8> = tx.query_row(
            "SELECT header FROM relay WHERE mail_id=?1 UNION ALL SELECT header FROM sender_original WHERE mail_id=?1 LIMIT 1",
            [&receipt.target_mail_id],
            |r| r.get(0),
        )?;
        let h: Header = serde_json::from_slice(&raw)?;
        let sender = Self::public_identity_cached(tx, pubkey_cache, &h.sender_fp)?;
        let receiver = Self::public_identity_cached(tx, pubkey_cache, &receipt.receiver_fp)?;
        let h_hash = protocol::header_hash(&h).map_err(protocol_error)?;
        protocol::verify_receipt_for_verified_header(receipt, &h, &h_hash, &receiver)
            .map_err(protocol_error)?;
        let added = tx.execute(
            "INSERT OR IGNORE INTO receipts VALUES(?1,?2,?3)",
            params![h.mail_id, receipt.receiver_fp, serde_json::to_vec(receipt)?],
        )? > 0;
        let n: u64 = tx.query_row(
            "SELECT count(*) FROM receipts WHERE mail_id=?1",
            [&h.mail_id],
            |r| r.get(0),
        )?;
        tx.execute("INSERT OR IGNORE INTO sender_evidence SELECT i.account_id,i.pk_fp,?1,?2,?3 FROM identities i JOIN account_messages m ON m.account_id=i.account_id AND m.owner_fp=i.pk_fp AND m.mail_id=?1 AND m.origin='SENT' WHERE i.pk_fp=?4",params![h.mail_id,receipt.receiver_fp,serde_json::to_vec(&(h.clone(),sender,receiver,receipt))?,h.sender_fp])?;
        if h.recipient_type == "DIRECT" && n == h.recipient_fps.len() as u64 {
            tx.execute(
                "UPDATE relay SET completed=1,payload=NULL WHERE mail_id=?1",
                [&h.mail_id],
            )?;
        }
        Ok(added)
    }
    pub fn ingest_receipt(&self, receipt: &Receipt) -> Result<bool> {
        let tx = self.db.unchecked_transaction()?;
        let mut pubkey_cache = std::collections::HashMap::new();
        let added = Self::ingest_receipt_in_tx(&tx, receipt, &mut pubkey_cache)?;
        tx.commit()?;
        Ok(added)
    }
    pub fn receipt_count(&self, id: &str) -> Result<u64> {
        Ok(self.db.query_row(
            "SELECT count(*) FROM receipts WHERE mail_id=?1",
            [id],
            |r| r.get(0),
        )?)
    }
    pub fn export_set(&self, bound: &[String], core: bool, now: u64) -> Result<Snapshot> {
        let mut out = Snapshot::default();
        let mut keys = std::collections::BTreeSet::new();
        let mut stmt = self
            .db
            .prepare("SELECT header,payload FROM relay WHERE expires_at+43200>=?1")?;
        let rows = stmt.query_map([now], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
        })?;
        for row in rows {
            let (raw, payload) = row?;
            let h: Header = serde_json::from_slice(&raw)?;
            if !core
                && h.recipient_type != "PUBLIC"
                && !bound.contains(&h.sender_fp)
                && !h.recipient_fps.iter().any(|fp| bound.contains(fp))
            {
                continue;
            }
            keys.insert(h.sender_fp.clone());
            keys.extend(h.recipient_fps.iter().cloned());
            let role = if payload.is_some() {
                "CARRY"
            } else {
                "EVIDENCE"
            };
            out.index.push(serde_json::json!({"role":role,"header":h}));
            if let Some(p) = payload {
                out.payloads.insert(h.mail_id.clone(), p);
            }
            let mut q = self
                .db
                .prepare("SELECT receipt FROM receipts WHERE mail_id=?1")?;
            for r in q.query_map([&h.mail_id], |r| r.get::<_, Vec<u8>>(0))? {
                out.receipts.push(serde_json::from_slice(&r?)?);
            }
        }
        for fp in keys {
            if let Ok(identity) = self.public_identity(&fp) {
                out.users.push(serde_json::to_value(identity)?);
            }
        }
        Ok(out)
    }
    /// Time-driven cleanup must be explicitly suspended when the clock is suspect.
    pub fn gc(&self, now: u64, clock_trusted: bool) -> Result<usize> {
        if !clock_trusted {
            return Ok(0);
        }
        let tx = self.db.unchecked_transaction()?;
        tx.execute("UPDATE local_delivery SET state='EXPIRED' WHERE state='WAIT_UNLOCK' AND expires_at+43200<?1",[now])?;
        // Keep pending signing obligations and their headers until they are signed.
        let n=tx.execute("DELETE FROM relay WHERE expires_at+43200<?1 AND mail_id NOT IN (SELECT mail_id FROM local_delivery WHERE state='NEED_SIGN')",[now])?;
        tx.execute(
            "DELETE FROM receipts WHERE mail_id NOT IN (SELECT mail_id FROM relay)",
            [],
        )?;
        tx.execute(
            "DELETE FROM core_dispatch_history WHERE mail_id NOT IN (SELECT mail_id FROM relay)",
            [],
        )?;
        tx.execute("DELETE FROM pending_receipts WHERE deadline<?1", [now])?;
        tx.execute("DELETE FROM admission_batches WHERE deadline<?1", [now])?;
        tx.execute(
            "DELETE FROM desktop_reports WHERE rowid NOT IN (
                SELECT rowid FROM (
                    SELECT rowid, ROW_NUMBER() OVER (PARTITION BY account_id ORDER BY rowid DESC) AS rn
                    FROM desktop_reports
                ) WHERE rn <= 500
            )",
            [],
        )?;
        tx.commit()?;
        Ok(n)
    }
}

impl Node {
    /// Save the sent archive and relay copy atomically in SQLite.
    pub fn compose(
        &self,
        session: &Session,
        header: &Header,
        payload: &[u8],
        body: &protocol::Body,
        now: u64,
    ) -> Result<()> {
        let sender = self.public_identity(&header.sender_fp)?;
        protocol::verify_header(header, &sender).map_err(protocol_error)?;
        let ceiling = self.admission_clock_ceiling(now)?.min(now);
        if header.created_at > ceiling.saturating_add(protocol::MAX_FUTURE_SKEW_SECS) {
            return Err(NodeError::Denied("未来时间戳"));
        }
        if now > header.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS) {
            return Err(NodeError::Expired);
        }
        protocol::verify_payload(header, payload).map_err(protocol_error)?;
        let owned: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2 AND active=1)",
            params![session.account_id, header.sender_fp],
            |r| r.get(0),
        )?;
        if !owned {
            return Err(NodeError::Authentication);
        }
        // Store the complete original evidence along with the plaintext for late receipts.
        let archive = session.encrypt(&serde_json::to_vec(&(header, body, &sender))?)?;
        let tx = self.db.unchecked_transaction()?;
        let policy = AdmissionPolicy::load(&tx)?;
        if policy.banned.contains(&header.sender_fp) { return Err(NodeError::Denied("黑名单")); }
        if !protocol::meets_pow(header, policy.pow_bits).map_err(protocol_error)? { return Err(NodeError::Denied("PoW 门槛")); }
        policy.check_new(&tx, header, now, 0, 0, true)?;
        policy.check_or_evict_space(&tx, serde_json::to_vec(header)?.len() + payload.len(), true)?;
        tx.execute(
            "INSERT INTO relay(mail_id,header,payload,expires_at) VALUES(?1,?2,?3,?4)",
            params![
                header.mail_id,
                serde_json::to_vec(header)?,
                payload,
                header.expires_at
            ],
        )?;
        if header.recipient_type == "PUBLIC" {
            tx.execute(
                "INSERT OR IGNORE INTO public_arrivals VALUES(?1,?2)",
                params![header.mail_id, now],
            )?;
        }
        Self::queue_local_delivery(&tx, header)?;
        tx.execute(
            "INSERT INTO account_messages VALUES(?1,?2,?3,'SENT',?4)",
            params![
                session.account_id,
                header.mail_id,
                header.sender_fp,
                archive
            ],
        )?;
        tx.execute(
            "INSERT INTO sender_original VALUES(?1,?2,?3,?4)",
            params![
                session.account_id,
                header.sender_fp,
                header.mail_id,
                serde_json::to_vec(header)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Fully scan and ingest a verified media commit before allowing publication.
    pub fn scan_next_batch(&self, path: &Path, commit: &crate::media::Commit) -> anyhow::Result<bool> {
        use crate::scan_session::{scan_batch, Budget};
        let mut budget = Budget::default();
        for stream in ["users", "index", "receipts"] {
            if budget.lines == 0 || budget.bytes < 1024 * 1024 { return Ok(false); }
            let batch = scan_batch(&self.db, path, commit, stream, budget)?;
            if batch.has_more { return Ok(false); }
            budget.lines -= batch.physical_lines;
            budget.bytes = budget.bytes.saturating_sub(batch.bytes_read);
        }
        Ok(true)
    }

    pub fn recipient_status(&self, session:&Session, header:&Header) -> Result<Vec<(String,bool,bool)>> {
        Ok(self
            .recipient_status_detailed(session, header)?
            .into_iter()
            .map(|(fp, confirmed, written, _)| (fp, confirmed, written))
            .collect())
    }

    pub fn recipient_status_detailed(
        &self,
        session: &Session,
        header: &Header,
    ) -> Result<Vec<(String, bool, bool, Option<u64>)>> {
        let mut states = Vec::new();
        for fp in &header.recipient_fps {
            let bundle: Option<Vec<u8>> = self
                .db
                .query_row(
                    "SELECT bundle FROM sender_evidence WHERE account_id=?1 AND sender_fp=?2 AND mail_id=?3 AND receiver_fp=?4",
                    params![session.account_id, header.sender_fp, header.mail_id, fp],
                    |r| r.get(0),
                )
                .optional()?;
            let confirmed = bundle.is_some();
            let confirmed_at = bundle.and_then(|raw| {
                serde_json::from_slice::<(Header, PublicIdentity, PublicIdentity, Receipt)>(&raw)
                    .ok()
                    .map(|(_, _, _, r)| r.confirmed_at)
            });
            let written = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM usb_written WHERE mail_id=?1 AND receiver_fp=?2)",
                params![header.mail_id, fp],
                |r| r.get(0),
            )?;
            states.push((fp.clone(), confirmed, written, confirmed_at));
        }
        Ok(states)
    }

    /// Guard time-driven cleanup against CMOS clock resets or severe clock jumps.
    pub fn clock_is_trusted(&self, now: u64) -> Result<bool> {
        const MIN_PLAUSIBLE_EPOCH: u64 = 1_700_000_000;
        const MAX_BACKWARD_SKEW: u64 = 3600;
        const MAX_FORWARD_JUMP: u64 = 365 * 86400;
        if now < MIN_PLAUSIBLE_EPOCH {
            return Ok(false);
        }
        let prev: Option<u64> = self
            .db
            .query_row(
                "SELECT value FROM desktop_settings WHERE key='last_trusted_clock'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|v| v.parse::<u64>().ok());
        if let Some(last) = prev {
            if now.saturating_add(MAX_BACKWARD_SKEW) < last
                || now > last.saturating_add(MAX_FORWARD_JUMP)
            {
                return Ok(false);
            }
        }
        let highest = prev.map_or(now, |p| p.max(now));
        self.db.execute(
            "INSERT INTO desktop_settings VALUES('last_trusted_clock',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [highest.to_string()],
        )?;
        Ok(true)
    }

    fn finish_scan_ack(&self, root: &Path, commit: &crate::media::Commit) -> anyhow::Result<()> {
        use crate::scan_session::{self, Budget};
        scan_session::install(&self.db)?;
        for stream in ["users", "index", "receipts"] {
            while scan_session::scan_batch(&self.db, root, commit, stream, Budget::default())?
                .has_more
            {}
        }
        Ok(())
    }

    fn clear_scan_pending(&self, commit: &crate::media::Commit) -> anyhow::Result<()> {
        use crate::scan_session;
        let tx = self.db.unchecked_transaction()?;
        for stream in ["users", "index", "receipts"] {
            for (line, _) in scan_session::pending_rows(&tx, commit, stream)? {
                scan_session::acknowledge(&tx, commit, stream, line)?;
            }
        }
        tx.commit()?;
        anyhow::ensure!(
            scan_session::ready_to_publish(&self.db, commit)?,
            "scan incomplete"
        );
        Ok(())
    }

    pub fn scan_import(
        &self,
        root: &Path,
        recovered: &crate::media::Recovered,
        core: bool,
        now: u64,
    ) -> anyhow::Result<ImportReport> {
        anyhow::ensure!(!recovered.read_only, "recovered commit is read-only");
        self.finish_scan_ack(root, &recovered.commit)?;
        // The same generation can become admissible after an unban or quota change.
        let report =
            self.import_records(&recovered.snapshot, core, now, Some(&recovered.commit.commit_id))?;
        self.clear_scan_pending(&recovered.commit)?;
        Ok(report)
    }

    /// Streaming scan & import from a `RecoveredIndex`: loads individual `.ffm` payloads on demand
    /// only for brand-new/backfill messages and drops each buffer immediately after DB insertion.
    pub fn scan_import_index(
        &self,
        root: &Path,
        recovered: &crate::media::RecoveredIndex,
        core: bool,
        now: u64,
    ) -> anyhow::Result<ImportReport> {
        anyhow::ensure!(!recovered.read_only, "recovered commit is read-only");
        self.finish_scan_ack(root, &recovered.commit)?;
        let report = self.import_records_core(
            &recovered.users,
            &recovered.index,
            &recovered.receipts,
            |h| {
                if !recovered.payload_lens.contains_key(&h.mail_id) {
                    return Ok(None);
                }
                let bytes = crate::media::read_payload_from_gen(
                    &recovered.gen_dir,
                    &h.mail_id,
                    h.payload_size,
                    &h.payload_hash,
                )
                .map_err(|e| NodeError::Invalid(e.to_string()))?;
                Ok(Some(std::borrow::Cow::Owned(bytes)))
            },
            core,
            now,
            Some(&recovered.commit.commit_id),
        )?;
        self.clear_scan_pending(&recovered.commit)?;
        Ok(report)
    }

    pub fn import_snapshot(&self, snap: &Snapshot, core: bool, now: u64) -> Result<ImportReport> {
        self.import_records(snap, core, now, None)
    }

    fn import_records(
        &self,
        snap: &Snapshot,
        core: bool,
        now: u64,
        commit: Option<&str>,
    ) -> Result<ImportReport> {
        self.import_records_core(
            &snap.users,
            &snap.index,
            &snap.receipts,
            |h| Ok(snap.payloads.get(&h.mail_id).map(|v| std::borrow::Cow::Borrowed(v.as_slice()))),
            core,
            now,
            commit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn import_records_core<'a, F>(
        &self,
        users: &[serde_json::Value],
        index: &[serde_json::Value],
        receipts_raw: &[serde_json::Value],
        mut load_payload: F,
        core: bool,
        now: u64,
        commit: Option<&str>,
    ) -> Result<ImportReport>
    where
        F: FnMut(&Header) -> Result<Option<std::borrow::Cow<'a, [u8]>>>,
    {
        let mut tx = self.db.unchecked_transaction()?;
        let policy = AdmissionPolicy::load(&tx)?;
        let ceiling = Self::admission_clock_ceiling_in(&tx, now)?;
        let expiry_now = Self::effective_expiry_now_in(&tx, now)?;
        let mut report = ImportReport::default();

        // Pre-parse incoming receipts and index them by (mail_id, receiver_fp).
        let mut parsed_receipts: Vec<Receipt> = Vec::with_capacity(receipts_raw.len());
        let mut receipts_by_pair: std::collections::HashMap<(String, String), Vec<usize>> =
            std::collections::HashMap::new();
        let mut referenced_fps = std::collections::BTreeSet::new();
        for value in receipts_raw {
            if let Ok(r) = serde_json::from_value::<Receipt>(value.clone()) {
                referenced_fps.insert(r.receiver_fp.clone());
                let idx = parsed_receipts.len();
                receipts_by_pair
                    .entry((r.target_mail_id.clone(), r.receiver_fp.clone()))
                    .or_default()
                    .push(idx);
                parsed_receipts.push(r);
            }
        }
        for value in index {
            if let Some(h_val) = value.get("header") {
                if let Ok(h) = serde_json::from_value::<Header>(h_val.clone()) {
                    referenced_fps.insert(h.sender_fp);
                    referenced_fps.extend(h.recipient_fps);
                }
            }
        }

        let mut pubkey_cache: std::collections::HashMap<String, PublicIdentity> =
            std::collections::HashMap::new();
        for value in users {
            let Ok(id) = serde_json::from_value::<PublicIdentity>(value.clone()) else {
                continue;
            };
            if !referenced_fps.contains(&id.pk_fp) || policy.banned.contains(&id.pk_fp) {
                continue;
            }
            if Self::import_identity_in(&tx, &id).is_ok() {
                pubkey_cache.entry(id.pk_fp.clone()).or_insert(id);
            }
        }

        let active_local_fps: std::collections::HashSet<String> = {
            let mut s = tx.prepare("SELECT pk_fp FROM identities WHERE active=1")?;
            let out = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            out
        };
        let mut trusted_fps: std::collections::HashSet<String> = active_local_fps.clone();
        {
            let mut s = tx.prepare("SELECT DISTINCT fp FROM desktop_contacts WHERE verified=1")?;
            for fp in s.query_map([], |r| r.get::<_, String>(0))? {
                trusted_fps.insert(fp?);
            }
        }

        for (batch_no, batch) in index
            .chunks(crate::scan_session::Budget::default().lines)
            .enumerate()
        {
            // Partition rows: active CARRY/incomplete EVIDENCE (prioritized) vs completed EVIDENCE
            // that already carries full recipient receipts in this snapshot/DB.
            let mut active_rows: Vec<(u8, bool, bool, Header)> = Vec::new();
            let mut completed_evidence_rows: Vec<(bool, Header)> = Vec::new();

            for value in batch {
                let Some(role) = value.get("role").and_then(serde_json::Value::as_str) else {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                };
                if !matches!(role, "CARRY" | "EVIDENCE") {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                }
                let Some(h_val) = value.get("header") else {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                };
                let Ok(h) = serde_json::from_value::<Header>(h_val.clone()) else {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                };
                if policy.banned.contains(&h.sender_fp) {
                    *report.rejected.entry("黑名单").or_default() += 1;
                    continue;
                }
                if expiry_now > h.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS) {
                    report.expired_skipped += 1;
                    continue;
                }
                let is_carry = role == "CARRY";
                // PUBLIC without payload has no receipts and no readable body; ignore without phantom arrivals.
                if h.recipient_type == "PUBLIC" && !is_carry {
                    continue;
                }
                let is_trusted = trusted_fps.contains(&h.sender_fp);
                if !is_carry
                    && h.recipient_type == "DIRECT"
                    && !h.recipient_fps.is_empty()
                    && h.recipient_fps.iter().all(|fp| {
                        receipts_by_pair.contains_key(&(h.mail_id.clone(), fp.clone()))
                            || tx
                                .query_row(
                                    "SELECT EXISTS(SELECT 1 FROM receipts WHERE mail_id=?1 AND receiver_fp=?2)",
                                    params![h.mail_id, fp],
                                    |r| r.get::<_, bool>(0),
                                )
                                .unwrap_or(false)
                    })
                {
                    completed_evidence_rows.push((is_trusted, h));
                    continue;
                }
                let is_urgent = h.priority == "URGENT";
                // Priority: trusted CARRY URGENT (0) < trusted CARRY NORMAL (1) < trusted incomplete EVIDENCE (2)
                //         < untrusted CARRY URGENT (3) < untrusted CARRY NORMAL (4) < untrusted incomplete EVIDENCE (5)
                let rank = (if is_trusted { 0 } else { 3 })
                    + if is_carry {
                        if is_urgent { 0 } else { 1 }
                    } else {
                        2
                    };
                active_rows.push((rank, is_trusted, is_carry, h));
            }

            active_rows.sort_by_key(|(rank, _, _, _)| *rank);

            let mut per_sender: std::collections::HashMap<String, u32> =
                std::collections::HashMap::new();
            let mut global_untrusted: u32 = 0;

            let mut admit_active = |is_trusted_group: bool,
                                    is_carry: bool,
                                    h: &Header,
                                    tx: &mut rusqlite::Transaction<'_>,
                                    report: &mut ImportReport,
                                    per_sender: &mut std::collections::HashMap<String, u32>,
                                    global_untrusted: &mut u32,
                                    pubkey_cache: &mut std::collections::HashMap<
                                        String,
                                        PublicIdentity,
                                    >|
             -> Result<()> {
                let local = h
                    .recipient_fps
                    .iter()
                    .any(|fp| active_local_fps.contains(fp));
                let need_payload = is_carry && (core || local || h.recipient_type == "PUBLIC");
                let count = per_sender.entry(h.sender_fp.clone()).or_insert(0);
                match Self::admit_in_tx(
                    tx,
                    h,
                    need_payload,
                    &mut load_payload,
                    now,
                    ceiling,
                    expiry_now,
                    &policy,
                    *count,
                    *global_untrusted,
                    commit.map(|id| (id, batch_no)),
                    is_trusted_group,
                    &active_local_fps,
                    pubkey_cache,
                ) {
                    Ok(AdmitOutcome::Accepted) => {
                        *count += 1;
                        if !is_trusted_group {
                            *global_untrusted = global_untrusted.saturating_add(1);
                        }
                        report.accepted += 1;
                        if h.recipient_type == "PUBLIC" {
                            report.public_accepted += 1;
                        }
                    }
                    Ok(AdmitOutcome::PublicHydrated) => {
                        report.existing += 1;
                        report.public_accepted += 1;
                    }
                    Ok(AdmitOutcome::Existing) => report.existing += 1,
                    Ok(AdmitOutcome::Skipped) => {}
                    Err(NodeError::Expired) => report.expired_skipped += 1,
                    Err(NodeError::Denied(reason)) => {
                        *report.rejected.entry(reason).or_default() += 1
                    }
                    Err(
                        NodeError::Invalid(_)
                        | NodeError::Json(_)
                        | NodeError::Database(rusqlite::Error::QueryReturnedNoRows),
                    ) => *report.rejected.entry("信封校验").or_default() += 1,
                    Err(error) => return Err(error),
                }
                Ok(())
            };

            for (_, is_trusted_group, is_carry, h) in active_rows {
                admit_active(
                    is_trusted_group,
                    is_carry,
                    &h,
                    &mut tx,
                    &mut report,
                    &mut per_sender,
                    &mut global_untrusted,
                    &mut pubkey_cache,
                )?;
            }

            // Archive already-completed EVIDENCE tombstones directly as completed=1 without consuming
            // in-flight active quotas (direct_limit / cold_limit / batch_global_limit / untrusted_total_limit).
            for (is_trusted, h) in completed_evidence_rows {
                let previous: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT header FROM relay WHERE mail_id=?1",
                        [&h.mail_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(old) = previous {
                    match serde_json::from_slice::<Header>(&old) {
                        Ok(old_h) if old_h == h => report.existing += 1,
                        _ => *report.rejected.entry("信封校验").or_default() += 1,
                    }
                    continue;
                }
                if !protocol::meets_pow(&h, policy.pow_bits).unwrap_or(false) {
                    *report.rejected.entry("PoW 门槛").or_default() += 1;
                    continue;
                }
                let Ok(sender) = Self::public_identity_cached(&tx, &mut pubkey_cache, &h.sender_fp)
                else {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                };
                if protocol::verify_header(&h, &sender).is_err() {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                }
                if h.created_at > ceiling.saturating_add(protocol::MAX_FUTURE_SKEW_SECS) {
                    *report.rejected.entry("未来时间戳").or_default() += 1;
                    continue;
                }
                let Ok(h_hash) = protocol::header_hash(&h) else {
                    *report.rejected.entry("信封校验").or_default() += 1;
                    continue;
                };
                let mut verified_receipts: Vec<(PublicIdentity, Receipt)> =
                    Vec::with_capacity(h.recipient_fps.len());
                let mut quorum_ok = true;
                for fp in &h.recipient_fps {
                    let Ok(receiver) = Self::public_identity_cached(&tx, &mut pubkey_cache, fp)
                    else {
                        quorum_ok = false;
                        break;
                    };
                    let mut matched: Option<Receipt> = None;
                    if let Some(indices) = receipts_by_pair.get(&(h.mail_id.clone(), fp.clone())) {
                        for &r_idx in indices {
                            let cand = &parsed_receipts[r_idx];
                            if protocol::verify_receipt_for_verified_header(
                                cand, &h, &h_hash, &receiver,
                            )
                            .is_ok()
                            {
                                matched = Some(cand.clone());
                                break;
                            }
                        }
                    }
                    if matched.is_none() {
                        if let Ok(Some(db_raw)) = tx
                            .query_row(
                                "SELECT receipt FROM receipts WHERE mail_id=?1 AND receiver_fp=?2",
                                params![h.mail_id, fp],
                                |r| r.get::<_, Vec<u8>>(0),
                            )
                            .optional()
                        {
                            if let Ok(cand) = serde_json::from_slice::<Receipt>(&db_raw) {
                                if protocol::verify_receipt_for_verified_header(
                                    &cand, &h, &h_hash, &receiver,
                                )
                                .is_ok()
                                {
                                    matched = Some(cand);
                                }
                            }
                        }
                    }
                    if let Some(rec) = matched {
                        verified_receipts.push((receiver, rec));
                    } else {
                        quorum_ok = false;
                        break;
                    }
                }
                if !quorum_ok {
                    // Forged or incomplete receipt: fall back to standard quota-checked admission.
                    admit_active(
                        is_trusted,
                        false,
                        &h,
                        &mut tx,
                        &mut report,
                        &mut per_sender,
                        &mut global_untrusted,
                        &mut pubkey_cache,
                    )?;
                    continue;
                }
                let bytes = serde_json::to_vec(&h)?;
                let sp = tx.savepoint()?;
                match policy.check_or_evict_space(&sp, bytes.len(), is_trusted) {
                    Ok(_) => {
                        sp.execute(
                            "INSERT INTO relay(mail_id,header,payload,completed,expires_at) VALUES(?1,?2,NULL,1,?3)",
                            params![h.mail_id, bytes, h.expires_at],
                        )?;
                        for (receiver, rec) in verified_receipts {
                            sp.execute(
                                "INSERT OR IGNORE INTO receipts VALUES(?1,?2,?3)",
                                params![h.mail_id, rec.receiver_fp, serde_json::to_vec(&rec)?],
                            )?;
                            sp.execute(
                                "INSERT OR IGNORE INTO sender_evidence SELECT i.account_id,i.pk_fp,?1,?2,?3 FROM identities i JOIN account_messages m ON m.account_id=i.account_id AND m.owner_fp=i.pk_fp AND m.mail_id=?1 AND m.origin='SENT' WHERE i.pk_fp=?4",
                                params![
                                    h.mail_id,
                                    rec.receiver_fp,
                                    serde_json::to_vec(&(&h, &sender, &receiver, &rec))?,
                                    h.sender_fp
                                ],
                            )?;
                        }
                        sp.commit()?;
                        report.accepted += 1;
                    }
                    Err(NodeError::Denied(reason)) => {
                        *report.rejected.entry(reason).or_default() += 1;
                    }
                    Err(e) => return Err(e),
                }
            }
        }

        for r in &parsed_receipts {
            if Self::ingest_receipt_in_tx(&tx, r, &mut pubkey_cache).is_err() {
                use sha2::{Digest, Sha256};
                let bytes = serde_json::to_vec(r)?;
                if bytes.len() <= 1024 {
                    let digest = hex::encode(Sha256::digest(&bytes));
                    tx.execute(
                        "INSERT OR IGNORE INTO pending_receipts SELECT ?1,?2,?3,?4 WHERE (SELECT count(*) FROM pending_receipts)<2000",
                        params![digest, r.target_mail_id, bytes, now.saturating_add(43200)],
                    )?;
                }
            }
        }

        let pending_rows: Vec<(String, Vec<u8>)> = {
            let mut stmt = tx.prepare(
                "SELECT record_hash,receipt FROM pending_receipts WHERE deadline>=?1 LIMIT 2000",
            )?;
            let out = stmt
                .query_map([now], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            out
        };
        for (hash, bytes) in pending_rows {
            if let Ok(r) = serde_json::from_slice::<Receipt>(&bytes) {
                if Self::ingest_receipt_in_tx(&tx, &r, &mut pubkey_cache).is_ok() {
                    tx.execute("DELETE FROM pending_receipts WHERE record_hash=?1", [hash])?;
                }
            }
        }
        tx.commit()?;
        Ok(report)
    }
}
impl Node {
    pub fn historical_count(
        &self,
        session: &Session,
        mail_id: &str,
        sender_fp: &str,
    ) -> Result<u64> {
        Ok(self.db.query_row("SELECT count(*) FROM sender_evidence WHERE account_id=?1 AND mail_id=?2 AND sender_fp=?3",params![session.account_id,mail_id,sender_fp],|r|r.get(0))?)
    }
}

impl Node {
    /// Account names are public labels used by the local login screen.
    pub fn account_names(&self) -> Result<Vec<String>> {
        let mut statement = self.db.prepare("SELECT username FROM local_accounts ORDER BY username")?;
        let names = statement.query_map([], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(names)
    }

    /// List only identities belonging to the unlocked account.
    pub fn account_identities(&self, session: &Session) -> Result<Vec<PublicIdentity>> {
        let mut statement = self.db.prepare(
            "SELECT public_json FROM identities WHERE account_id=?1 AND active=1 ORDER BY pk_fp",
        )?;
        let records = statement.query_map([&session.account_id], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        records.iter().map(|record| serde_json::from_slice(record).map_err(NodeError::from)).collect()
    }

    /// Read the current account's encrypted message archives.
    pub fn account_archives(&self, session: &Session, origin: &str) -> Result<Vec<(String, String, Vec<u8>)>> {
        if !matches!(origin, "INBOX" | "SENT") {
            return Err(NodeError::Invalid("unknown origin".into()));
        }
        let mut statement = self.db.prepare(
            "SELECT mail_id,owner_fp,content FROM account_messages WHERE account_id=?1 AND origin=?2 ORDER BY rowid DESC",
        )?;
        let records = statement.query_map(params![session.account_id, origin], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Vec<u8>>(2)?))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        records.into_iter().map(|(mail_id, owner_fp, data)| {
            Ok((mail_id, owner_fp, session.decrypt(&data)?))
        }).collect()
    }
}

impl Node {
    pub fn is_admin(&self, session: &Session) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM desktop_admin WHERE account_id=?1)", [&session.account_id], |r|r.get(0))?)
    }
    pub fn is_initial_admin(&self, session: &Session) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM initial_admin WHERE account_id=?1)",
            [&session.account_id], |row| row.get(0),
        )?)
    }

    pub fn manageable_accounts(&self, session: &Session) -> Result<Vec<(String, bool)>> {
        if !self.is_initial_admin(session)? { return Err(NodeError::Permission); }
        let mut query = self.db.prepare(
            "SELECT a.username,d.account_id IS NOT NULL FROM local_accounts a
             LEFT JOIN desktop_admin d ON d.account_id=a.account_id
             WHERE a.account_id<>?1 ORDER BY a.username",
        )?;
        let accounts = query.query_map([&session.account_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(accounts.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_account_admin(&self, session: &Session, username: &str, enabled: bool) -> Result<()> {
        if !self.is_initial_admin(session)? { return Err(NodeError::Permission); }
        let account: String = self.db.query_row(
            "SELECT account_id FROM local_accounts WHERE username=?1 AND account_id<>?2",
            params![username,session.account_id], |row| row.get(0),
        ).optional()?.ok_or_else(|| NodeError::Invalid("请选择其他已存在的账号".into()))?;
        if enabled {
            self.db.execute("INSERT OR IGNORE INTO desktop_admin VALUES(?1)", [account])?;
        } else {
            self.db.execute("DELETE FROM desktop_admin WHERE account_id=?1", [account])?;
        }
        Ok(())
    }

    pub fn save_report(&self, session: &Session, now: u64, note: &str) -> Result<()> {
        self.db.execute("INSERT INTO desktop_reports VALUES(?1,?2,?3)",params![session.account_id,now,note])?;
        Ok(())
    }
    pub fn reports(&self, session: &Session) -> Result<Vec<(u64,String)>> {
        let mut query=self.db.prepare("SELECT at_time,note FROM desktop_reports WHERE account_id=?1 ORDER BY rowid DESC LIMIT 100")?;
        let rows=query.query_map([&session.account_id],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<std::result::Result<Vec<_>,_>>()?;
        Ok(rows)
    }
}

impl Node {
    /// Register a particular backbone volume. Only an unlocked administrator may do this.
    pub fn authorize_core(&self, session: &Session, uuid: &str) -> Result<()> {
        if !self.is_admin(session)? { return Err(NodeError::Authentication); }
        if uuid.len() != 64 || !uuid.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return Err(NodeError::Invalid("invalid volume ID".into()));
        }
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS desktop_core(usb_uuid TEXT PRIMARY KEY);")?;
        self.db.execute("INSERT OR IGNORE INTO desktop_core VALUES(?1)", [uuid])?;
        Ok(())
    }

    pub fn check_volume_access(&self, session: &Session, config: &crate::media::UsbConfig) -> anyhow::Result<()> {
        if config.usb_type == "CORE_NODE" {
            anyhow::ensure!(self.is_admin(session)?, "需要管理员账号");
            self.db.execute_batch("CREATE TABLE IF NOT EXISTS desktop_core(usb_uuid TEXT PRIMARY KEY);")?;
            let authorized: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM desktop_core WHERE usb_uuid=?1)", [&config.usb_uuid], |r| r.get(0))?;
            anyhow::ensure!(authorized, "骨干 U 盘尚未授权");
        }
        Ok(())
    }

    pub fn sync_volume(&self, session: &Session, path: &Path, now: u64) -> anyhow::Result<(u64, usize)> {
        let summary = self.sync_volume_detailed(session, path, now)?;
        Ok((summary.generation, summary.received))
    }

    pub fn sync_volume_detailed(&self, session: &Session, path: &Path, now: u64) -> anyhow::Result<SyncSummary> {
        self.sync_volume_with_progress(session, path, now, |_, _| {})
    }

    pub fn sync_volume_with_progress<F>(
        &self,
        session: &Session,
        path: &Path,
        now: u64,
        mut on_progress: F,
    ) -> anyhow::Result<SyncSummary>
    where
        F: FnMut(u8, &str),
    {
        use crate::media;
        on_progress(15, "校验 U 盘快照与访问权限…");
        let old = media::recover_index(path)?;
        anyhow::ensure!(!old.read_only, "介质处于只读恢复状态");
        self.remember_volume_meta(&old.commit, &old.config, &old.config_bytes)?;
        let core = self.node_role()? == "CORE_NODE";
        self.check_volume_access(session, &old.config)?;

        let old_carry_ids: std::collections::BTreeSet<String> = old
            .index
            .iter()
            .filter(|row| row["role"] == "CARRY")
            .filter_map(|row| {
                row.get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
                    .map(String::from)
            })
            .collect();

        on_progress(35, "扫描并导入 U 盘邮件与回执…");
        let admission = self.scan_import_index(path, &old, core, now)?;
        on_progress(55, "解密本账号新邮件并生成回执…");
        let count = match self.process_unlocked(session, now) {
            Ok(n) => n,
            Err(e) => {
                let _ = self.save_report(
                    session,
                    now,
                    &format!("解封待收队列时发生局部异常：{e}"),
                );
                0
            }
        };
        let clock_trusted = self.clock_is_trusted(now)?;
        if clock_trusted {
            self.gc(now, true)?;
        }
        on_progress(72, "合并待发邮件并按容量预算筛选/清理…");
        let policy = AdmissionPolicy::load(&self.db)?;
        let usb_is_core = old.config.usb_type == "CORE_NODE";
        let configured_budget = if usb_is_core {
            policy.core_usb_payload_bytes
        } else {
            policy.usb_payload_bytes
        };
        let hard_cap = media::max_snapshot_payload_bytes(&old.config.usb_type);
        let free_bytes = media::available_space(path)
            .unwrap_or_else(|_| configured_budget.saturating_mul(2));
        let (committed_gen_bytes, reclaimable_bytes) =
            media::managed_storage_bytes(path, old.commit.generation);
        let effective_free = free_bytes.saturating_add(reclaimable_bytes);
        let total_bytes = media::total_space(path)
            .unwrap_or_else(|_| effective_free.saturating_add(committed_gen_bytes));
        let usable_bytes = total_bytes.min(effective_free.saturating_add(committed_gen_bytes));
        let free_margin = (usable_bytes / 4).min(16 * 1024 * 1024);
        let total_reserve = (usable_bytes / 2).min(32 * 1024 * 1024);
        let avail_budget = effective_free.saturating_sub(free_margin);
        let steady_budget = usable_bytes.saturating_sub(total_reserve) / 3;
        let disk_budget = avail_budget.min(steady_budget);
        let effective_budget = configured_budget.min(hard_cap).min(disk_budget);

        let old_commit = old.commit;
        let old_config = old.config;
        let old_config_bytes = old.config_bytes;
        let old_gen_dir = old.gen_dir;
        let old_users = old.users.clone();
        let old_index = old.index.clone();
        let old_receipts = old.receipts.clone();
        let old_payload_lens = old.payload_lens.clone();

        let mut merged_users = old.users;
        let mut merged_index = old.index;
        let mut merged_receipts = old.receipts;
        let mut merged_payload_lens = old.payload_lens;

        let mut existing_user_fps = std::collections::BTreeSet::new();
        let mut identities: std::collections::BTreeMap<String, PublicIdentity> =
            std::collections::BTreeMap::new();
        for value in &merged_users {
            if let Ok(u) = serde_json::from_value::<PublicIdentity>(value.clone()) {
                existing_user_fps.insert(u.pk_fp.clone());
                identities.insert(u.pk_fp.clone(), u);
            }
        }

        let mut receipt_keys: std::collections::BTreeSet<(String, String)> =
            std::collections::BTreeSet::new();
        for value in &merged_receipts {
            if let Ok(r) = serde_json::from_value::<Receipt>(value.clone()) {
                receipt_keys.insert((r.target_mail_id.clone(), r.receiver_fp.clone()));
            }
        }

        // Load eligible relay metadata (without loading any payload BLOBs into RAM).
        struct RelayEntry {
            header: Header,
            completed: bool,
            payload_size: Option<u64>,
        }
        let mut relay_entries: Vec<RelayEntry> = Vec::new();
        let mut relay_by_id: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        {
            let mut stmt = self.db.prepare(
                "SELECT header, completed, length(payload) FROM relay WHERE expires_at + 43200 >= ?1",
            )?;
            let rows = stmt.query_map([now], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<u64>>(2)?,
                ))
            })?;
            for row in rows {
                let (raw, completed, payload_size) = row?;
                let Ok(h) = serde_json::from_slice::<Header>(&raw) else {
                    continue;
                };
                let eligible = usb_is_core
                    || h.recipient_type == "PUBLIC"
                    || old_config.bound_mail_fps.contains(&h.sender_fp)
                    || h.recipient_fps
                        .iter()
                        .any(|fp| old_config.bound_mail_fps.contains(fp));
                if !eligible {
                    continue;
                }
                if clock_trusted && media::is_invalid_timestamp_header(&h, now) {
                    continue;
                }
                let idx = relay_entries.len();
                relay_by_id.insert(h.mail_id.clone(), idx);
                relay_entries.push(RelayEntry {
                    header: h,
                    completed,
                    payload_size,
                });
            }
        }

        // Gather all relevant mail_ids (on old USB or eligible in local relay) and attach any known receipts.
        let mut relevant_ids: std::collections::BTreeSet<String> =
            relay_by_id.keys().cloned().collect();
        for row in &merged_index {
            if let Some(id) = row
                .get("header")
                .and_then(|h| h.get("mail_id"))
                .and_then(|v| v.as_str())
            {
                relevant_ids.insert(id.to_owned());
            }
        }
        {
            let mut q = self
                .db
                .prepare("SELECT receipt FROM receipts WHERE mail_id=?1")?;
            for id in &relevant_ids {
                for r in q.query_map([id], |r| r.get::<_, Vec<u8>>(0))? {
                    let raw = r?;
                    if let Ok(rec) = serde_json::from_slice::<Receipt>(&raw) {
                        if receipt_keys.insert((rec.target_mail_id.clone(), rec.receiver_fp.clone()))
                        {
                            merged_receipts.push(serde_json::to_value(&rec)?);
                        }
                    }
                }
            }
        }

        // Ensure identities map contains all fps needed to check receipt quorums.
        let mut needed_fps = std::collections::BTreeSet::new();
        for row in &merged_index {
            if let Ok(h) = serde_json::from_value::<Header>(row["header"].clone()) {
                needed_fps.insert(h.sender_fp);
                needed_fps.extend(h.recipient_fps);
            }
        }
        for entry in &relay_entries {
            needed_fps.insert(entry.header.sender_fp.clone());
            needed_fps.extend(entry.header.recipient_fps.iter().cloned());
        }
        for fp in &needed_fps {
            if !identities.contains_key(fp) {
                if let Ok(id) = self.public_identity(fp) {
                    identities.insert(fp.clone(), id);
                }
            }
        }

        // Index receipts by (mail_id, receiver_fp) once in O(R) to avoid O(N * R) scans.
        let mut receipts_by_pair: std::collections::HashMap<(String, String), Vec<Receipt>> =
            std::collections::HashMap::new();
        for v in &merged_receipts {
            if let Ok(rec) = serde_json::from_value::<Receipt>(v.clone()) {
                receipts_by_pair
                    .entry((rec.target_mail_id.clone(), rec.receiver_fp.clone()))
                    .or_default()
                    .push(rec);
            }
        }
        let has_verified_quorum = |header: &Header| -> bool {
            if header.recipient_type != "DIRECT" || header.recipient_fps.is_empty() {
                return false;
            }
            let Some(sender) = identities.get(&header.sender_fp) else {
                return false;
            };
            if !header
                .recipient_fps
                .iter()
                .all(|fp| receipts_by_pair.contains_key(&(header.mail_id.clone(), fp.clone())))
            {
                return false;
            }
            if protocol::verify_header(header, sender).is_err() {
                return false;
            }
            let Ok(h_hash) = protocol::header_hash(header) else {
                return false;
            };
            header.recipient_fps.iter().all(|fp| {
                identities.get(fp).is_some_and(|receiver| {
                    receipts_by_pair
                        .get(&(header.mail_id.clone(), fp.clone()))
                        .is_some_and(|list| {
                            list.iter().any(|receipt| {
                                protocol::verify_receipt_for_verified_header(
                                    receipt, header, &h_hash, receiver,
                                )
                                .is_ok()
                            })
                        })
                })
            })
        };

        // Add completed/evidence-only DIRECT relay rows not yet in merged_index (never PUBLIC).
        let mut index_by_id: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for (idx, row) in merged_index.iter().enumerate() {
            if let Some(id) = row
                .get("header")
                .and_then(|h| h.get("mail_id"))
                .and_then(|v| v.as_str())
            {
                index_by_id.insert(id.to_owned(), idx);
            }
        }
        for entry in &relay_entries {
            if entry.header.recipient_type != "PUBLIC"
                && (entry.completed || entry.payload_size.is_none())
                && !index_by_id.contains_key(&entry.header.mail_id)
            {
                let idx = merged_index.len();
                index_by_id.insert(entry.header.mail_id.clone(), idx);
                merged_index.push(serde_json::json!({
                    "role": "EVIDENCE",
                    "header": entry.header,
                }));
            }
        }

        // Promote CARRY -> EVIDENCE whenever all recipients have verified receipts (skipping existing EVIDENCE).
        for row in &mut merged_index {
            if row.get("role").and_then(|r| r.as_str()) != Some("CARRY") {
                continue;
            }
            let Ok(header) = serde_json::from_value::<Header>(row["header"].clone()) else {
                continue;
            };
            if has_verified_quorum(&header) {
                row["role"] = serde_json::json!("EVIDENCE");
                merged_payload_lens.remove(&header.mail_id);
            }
        }

        // Prune expired/invalid-timestamp entries when the local clock is trusted, and strip any stale payloadless PUBLIC EVIDENCE.
        let mut expired_pruned = 0usize;
        merged_index.retain(|row| {
            let is_public_evidence = row.get("role").and_then(|r| r.as_str()) == Some("EVIDENCE")
                && row
                    .get("header")
                    .and_then(|h| h.get("recipient_type"))
                    .and_then(|v| v.as_str())
                    == Some("PUBLIC");
            if is_public_evidence {
                return false;
            }
            if !clock_trusted {
                return true;
            }
            let drop_item = serde_json::from_value::<Header>(row["header"].clone())
                .ok()
                .is_some_and(|h| {
                    now > h.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS)
                        || media::is_invalid_timestamp_header(&h, now)
                });
            if drop_item {
                if let Some(id) = row
                    .get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
                {
                    merged_payload_lens.remove(id);
                }
                expired_pruned += 1;
            }
            !drop_item
        });
        if clock_trusted {
            merged_receipts.retain(|row| {
                serde_json::from_value::<Receipt>(row.clone())
                    .ok()
                    .is_none_or(|r| {
                        now <= r.expires_at.saturating_add(protocol::EXPIRY_GRACE_SECS)
                            && !media::is_invalid_timestamp_receipt(&r, now)
                    })
            });
        }

        // Rebuild index_by_id after pruning.
        index_by_id.clear();
        for (idx, row) in merged_index.iter().enumerate() {
            if let Some(id) = row
                .get("header")
                .and_then(|h| h.get("mail_id"))
                .and_then(|v| v.as_str())
            {
                index_by_id.insert(id.to_owned(), idx);
            }
        }

        // Collect all CARRY candidates (remaining on USB + eligible uncompleted relay entries).
        struct CarryCandidate {
            header: Header,
            size: u64,
            from_relay: bool,
            tier: u8,
            push_count: u64,
            last_pushed_at: u64,
        }
        let dispatch_hist: std::collections::HashMap<String, (u64, u64)> = if usb_is_core {
            let mut s = self
                .db
                .prepare("SELECT mail_id, push_count, last_pushed_at FROM core_dispatch_history")?;
            let rows = s
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (r.get::<_, u64>(1)?, r.get::<_, u64>(2)?),
                    ))
                })?
                .collect::<std::result::Result<std::collections::HashMap<_, _>, _>>()?;
            rows
        } else {
            std::collections::HashMap::new()
        };
        let active_local: std::collections::HashSet<String> = {
            let mut s = self.db.prepare("SELECT pk_fp FROM identities WHERE active=1")?;
            let out = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            out
        };
        let verified_contacts: std::collections::HashSet<String> = {
            let mut s = self
                .db
                .prepare("SELECT DISTINCT fp FROM desktop_contacts WHERE verified=1")?;
            let out = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            out
        };
        let known_contacts: std::collections::HashSet<String> = {
            let mut s = self
                .db
                .prepare("SELECT DISTINCT fp FROM desktop_contacts")?;
            let out = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            out
        };
        let bound_fps: std::collections::HashSet<String> =
            old_config.bound_mail_fps.iter().cloned().collect();
        let score_tier = |h: &Header| -> u8 {
            if active_local.contains(&h.sender_fp)
                || h.recipient_fps.iter().any(|fp| active_local.contains(fp))
                || bound_fps.contains(&h.sender_fp)
                || h.recipient_fps.iter().any(|fp| bound_fps.contains(fp))
            {
                3
            } else if verified_contacts.contains(&h.sender_fp) {
                2
            } else if h
                .recipient_fps
                .iter()
                .any(|fp| verified_contacts.contains(fp))
                || known_contacts.contains(&h.sender_fp)
            {
                1
            } else {
                0
            }
        };

        let mut candidates: Vec<CarryCandidate> = Vec::new();
        let mut seen_candidates = std::collections::BTreeSet::new();
        for row in &merged_index {
            if row.get("role").and_then(|r| r.as_str()) == Some("CARRY") {
                if let Ok(h) = serde_json::from_value::<Header>(row["header"].clone()) {
                    let size = merged_payload_lens
                        .get(&h.mail_id)
                        .copied()
                        .unwrap_or(h.payload_size);
                    seen_candidates.insert(h.mail_id.clone());
                    let &(push_count, last_pushed_at) =
                        dispatch_hist.get(&h.mail_id).unwrap_or(&(0, 0));
                    candidates.push(CarryCandidate {
                        tier: score_tier(&h),
                        header: h,
                        size,
                        from_relay: false,
                        push_count,
                        last_pushed_at,
                    });
                }
            }
        }
        for entry in &relay_entries {
            if !entry.completed {
                if let Some(size) = entry.payload_size {
                    if !seen_candidates.contains(&entry.header.mail_id)
                        && !has_verified_quorum(&entry.header)
                    {
                        seen_candidates.insert(entry.header.mail_id.clone());
                        let &(push_count, last_pushed_at) = dispatch_hist
                            .get(&entry.header.mail_id)
                            .unwrap_or(&(0, 0));
                        candidates.push(CarryCandidate {
                            tier: score_tier(&entry.header),
                            header: entry.header.clone(),
                            size,
                            from_relay: true,
                            push_count,
                            last_pushed_at,
                        });
                    }
                }
            }
        }

        let total_candidate_bytes: u64 = candidates
            .iter()
            .fold(0u64, |acc, c| acc.saturating_add(c.size));
        let use_round_robin = usb_is_core && total_candidate_bytes > effective_budget;

        // Highest priority first:
        // trust tier -> (when core exceeds budget: fewer core dispatches & oldest dispatch first) -> URGENT -> DIRECT -> newer created_at -> smaller payload -> mail_id.
        candidates.sort_by(|a, b| {
            b.tier
                .cmp(&a.tier)
                .then_with(|| {
                    if use_round_robin {
                        a.push_count
                            .cmp(&b.push_count)
                            .then_with(|| a.last_pushed_at.cmp(&b.last_pushed_at))
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| (b.header.priority == "URGENT").cmp(&(a.header.priority == "URGENT")))
                .then_with(|| {
                    (b.header.recipient_type == "DIRECT").cmp(&(a.header.recipient_type == "DIRECT"))
                })
                .then_with(|| b.header.created_at.cmp(&a.header.created_at))
                .then_with(|| a.size.cmp(&b.size))
                .then_with(|| a.header.mail_id.cmp(&b.header.mail_id))
        });

        let mut packed_bytes: u64 = 0;
        let mut selected_carry = std::collections::BTreeSet::new();
        let mut deferred = 0usize;
        for cand in &candidates {
            if packed_bytes.saturating_add(cand.size) <= effective_budget {
                packed_bytes = packed_bytes.saturating_add(cand.size);
                selected_carry.insert(cand.header.mail_id.clone());
            } else {
                deferred += 1;
            }
        }

        // Demote unselected old DIRECT CARRY items to EVIDENCE; drop unselected PUBLIC CARRY cleanly
        // so downstream nodes never observe payloadless PUBLIC tombstones.
        let mut drop_public_ids = std::collections::HashSet::new();
        for row in &mut merged_index {
            if row.get("role").and_then(|r| r.as_str()) == Some("CARRY") {
                if let Some(id) = row
                    .get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                {
                    if !selected_carry.contains(&id) {
                        merged_payload_lens.remove(&id);
                        if row
                            .get("header")
                            .and_then(|h| h.get("recipient_type"))
                            .and_then(|v| v.as_str())
                            == Some("PUBLIC")
                        {
                            drop_public_ids.insert(id);
                        } else {
                            row["role"] = serde_json::json!("EVIDENCE");
                        }
                    }
                }
            }
        }
        if !drop_public_ids.is_empty() {
            merged_index.retain(|row| {
                row.get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
                    .is_none_or(|id| !drop_public_ids.contains(id))
            });
            index_by_id.clear();
            for (idx, row) in merged_index.iter().enumerate() {
                if let Some(id) = row
                    .get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
                {
                    index_by_id.insert(id.to_owned(), idx);
                }
            }
        }

        // Register selected relay CARRY items in merged_index & merged_payload_lens without loading BLOBs into RAM.
        for cand in &candidates {
            if cand.from_relay && selected_carry.contains(&cand.header.mail_id) {
                if let Some(&idx) = index_by_id.get(&cand.header.mail_id) {
                    merged_index[idx]["role"] = serde_json::json!("CARRY");
                } else {
                    let idx = merged_index.len();
                    index_by_id.insert(cand.header.mail_id.clone(), idx);
                    merged_index.push(serde_json::json!({
                        "role": "CARRY",
                        "header": cand.header,
                    }));
                }
                merged_payload_lens.insert(cand.header.mail_id.clone(), cand.size);
            }
        }

        // Add any referenced identities not already present in merged_users.
        let mut active_fps = std::collections::BTreeSet::new();
        for row in &merged_index {
            if let Ok(h) = serde_json::from_value::<Header>(row["header"].clone()) {
                active_fps.insert(h.sender_fp);
                active_fps.extend(h.recipient_fps);
            }
        }
        for row in &merged_receipts {
            if let Ok(r) = serde_json::from_value::<Receipt>(row.clone()) {
                active_fps.insert(r.receiver_fp);
            }
        }
        for fp in &active_fps {
            if !existing_user_fps.contains(fp) {
                if let Some(id) = identities.get(fp) {
                    existing_user_fps.insert(fp.clone());
                    merged_users.push(serde_json::to_value(id)?);
                }
            }
        }
        if clock_trusted {
            merged_users.retain(|row| {
                serde_json::from_value::<PublicIdentity>(row.clone())
                    .ok()
                    .is_none_or(|u| active_fps.contains(&u.pk_fp))
            });
        }

        let sent_ids: std::collections::BTreeSet<&str> = merged_index
            .iter()
            .filter(|row| row["role"] == "CARRY")
            .filter_map(|row| {
                row.get("header")
                    .and_then(|h| h.get("mail_id"))
                    .and_then(|v| v.as_str())
            })
            .filter(|id| !old_carry_ids.contains(*id))
            .collect();
        let sent = sent_ids.len();

        on_progress(88, "原子写入新一代 U 盘快照…");
        let commit = media::publish_streaming(
            path,
            Some(media::PreviousMeta {
                commit: &old_commit,
                config: &old_config,
                config_bytes: &old_config_bytes,
                users: &old_users,
                index: &old_index,
                receipts: &old_receipts,
                payload_lens: &old_payload_lens,
                read_only: false,
            }),
            None,
            &media::SnapshotMeta {
                users: &merged_users,
                index: &merged_index,
                receipts: &merged_receipts,
                payload_lens: &merged_payload_lens,
            },
            |id| {
                if old_payload_lens.contains_key(id) {
                    let src = media::payload_file_path(&old_gen_dir, id)?;
                    Ok(media::PayloadData::CopyFile(src))
                } else {
                    let payload_opt: Option<Vec<u8>> = self
                        .db
                        .query_row("SELECT payload FROM relay WHERE mail_id=?1", [id], |r| {
                            r.get(0)
                        })
                        .optional()
                        .map_err(|e| media::MediaError::Invalid(e.to_string()))?
                        .flatten();
                    let bytes = payload_opt
                        .ok_or_else(|| media::MediaError::Invalid("missing relay payload".into()))?;
                    Ok(media::PayloadData::Owned(bytes))
                }
            },
            true,
            || false,
            clock_trusted.then_some(now),
            Some(effective_budget),
        )?;
        // Immediately advance the rollback watermark so inserting a cloned older drive right after sync is blocked.
        self.remember_volume_meta(&commit, &old_config, &old_config_bytes)?;
        let tx = self.db.unchecked_transaction()?;
        for row in &merged_index {
            if row["role"] != "CARRY" {
                continue;
            }
            let header: Header = serde_json::from_value(row["header"].clone())?;
            if usb_is_core {
                tx.execute(
                    "INSERT INTO core_dispatch_history(mail_id, push_count, last_pushed_at)
                     SELECT ?1, 1, ?2 WHERE EXISTS(SELECT 1 FROM relay WHERE mail_id=?1)
                     ON CONFLICT(mail_id) DO UPDATE SET push_count = push_count + 1, last_pushed_at = excluded.last_pushed_at",
                    params![header.mail_id, now],
                )?;
            }
            for fp in &header.recipient_fps {
                if old_config.usb_type == "CORE_NODE"
                    || old_config.bound_mail_fps.contains(&header.sender_fp)
                    || old_config.bound_mail_fps.contains(fp)
                {
                    tx.execute(
                        "INSERT OR IGNORE INTO usb_written VALUES(?1,?2)",
                        params![header.mail_id, fp],
                    )?;
                }
            }
        }
        tx.commit()?;
        let prune_note = if expired_pruned > 0 {
            format!("，清理盘上过期 {expired_pruned} 封")
        } else {
            String::new()
        };
        let defer_note = if deferred > 0 {
            format!("，容量预算暂缓携带 {deferred} 封")
        } else {
            String::new()
        };
        let total_received = count.saturating_add(admission.public_accepted);
        let rejected_summary = admission
            .rejected
            .iter()
            .map(|(reason, cnt)| format!("{reason} {cnt}"))
            .collect::<Vec<_>>()
            .join(" · ");
        self.save_report(
            session,
            now,
            &format!(
                "U盘 {} 第 {} 代，{admission}，发送 {} 封，接收 {} 封{prune_note}{defer_note}",
                old_config.usb_uuid, commit.generation, sent, total_received
            ),
        )?;
        on_progress(100, "双向同步完成");
        Ok(SyncSummary {
            generation: commit.generation,
            received: total_received,
            public_received: admission.public_accepted,
            admitted: admission.accepted,
            sent,
            expired_pruned,
            deferred,
            rejected_summary,
        })
    }
}

#[cfg(test)]
mod desktop_sync_tests {
    use super::*;
    use crate::media::{self, Snapshot, UsbConfig};
    #[test]
    fn only_initial_admin_delegates_after_reopen() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("node.sqlite");
        let node = Node::open(&path)?;
        let first = node.create_account("z", "first", "example")?;
        let delegate = node.create_account("a", "delegate", "example")?;
        assert!(node.is_admin(&first)?);
        assert!(!node.is_admin(&delegate)?);
        assert!(node.set_account_admin(&delegate, "delegate", true).is_err());
        node.set_account_admin(&first, "delegate", true)?;
        drop(node);
        let node = Node::open(path)?;
        let first = node.unlock("first", "example")?;
        let delegate = node.unlock("delegate", "example")?;
        assert!(node.admin_policy(&delegate).is_ok());
        assert!(node.manageable_accounts(&delegate).is_err());
        assert!(node.set_account_admin(&delegate, "delegate", false).is_err());
        assert!(node.set_account_admin(&first, "first", false).is_err());
        assert_eq!(node.manageable_accounts(&first)?, vec![("delegate".into(), true)]);
        node.set_account_admin(&first, "delegate", false)?;
        assert!(node.admin_policy(&delegate).is_err());
        Ok(())
    }

    #[test]
    fn backbone_requires_admin_and_explicit_authorization() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let admin = node.create_account("admin", "admin", "password")?;
        let user = node.create_account("user", "user", "password")?;
        let root = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(&ed25519_dalek::SigningKey::from_bytes(&[8;32]), "CORE_NODE", 1, vec![])?;
        media::publish(root.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        assert!(node.sync_volume(&user, root.path(), 1000).is_err());
        assert!(node.sync_volume(&admin, root.path(), 1000).is_err());
        assert!(node.authorize_core(&user, &cfg.usb_uuid).is_err());
        node.authorize_core(&admin, &cfg.usb_uuid)?;
        node.set_node_role(&admin, "CORE_NODE")?;
        let (generation, count) = node.sync_volume(&admin, root.path(), 1000)?;
        assert_eq!((generation, count), (2, 0));
        assert_eq!(node.reports(&admin)?.len(), 1);
        assert!(node.reports(&user)?.is_empty());
        Ok(())
    }
}

impl Node {
    pub fn node_role(&self) -> Result<String> {
        Ok(self.db.query_row("SELECT value FROM desktop_settings WHERE key='node_role'", [], |r|r.get(0)).optional()?.unwrap_or_else(|| "FIREFLY_NODE".into()))
    }
    pub fn set_node_role(&self, session: &Session, role: &str) -> Result<()> {
        if !self.is_admin(session)? { return Err(NodeError::Authentication); }
        if !matches!(role,"FIREFLY_NODE"|"CORE_NODE") {return Err(NodeError::Invalid("invalid node role".into()));}
        self.db.execute("INSERT INTO desktop_settings VALUES('node_role',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[role])?;
        Ok(())
    }
}

#[cfg(test)]
mod rc1_regression_tests {
    use super::*;
    use crate::media::{self, Snapshot, UsbConfig};
    use base64::Engine;

    #[test]
    fn same_node_delivery_same_account_and_cross_account_lock_isolation() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let a = node.create_account("a", "alice", "pw-a")?;
        let b = node.create_account("b", "bob", "pw-b")?;
        let a1 = node.create_identity_with_seed(&a, "A1")?;
        let a2 = node.create_identity_with_seed(&a, "A2")?;
        let b1 = node.create_identity_with_seed(&b, "B1")?;

        let mut sec_a1 = node.identity_secret(&a, &a1.pk_fp)?;
        let sk_a1 = ed25519_dalek::SigningKey::from_bytes(&sec_a1[..32].try_into().unwrap());
        sec_a1.zeroize();

        let body = protocol::Body {
            subject: "同节点测试".into(),
            body_markdown: "给 B1 的同机私信".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hdr, payload) = protocol::create_mail(&a1, &sk_a1, &[b1.clone()], &body, 1000, 1000 + 604800, "NORMAL")?;
        node.compose(&a, &hdr, &payload, &body, 1000)?;

        // B is locked: must not decrypt or issue receipt yet, even after USB sync under A.
        assert_eq!(node.receipt_count(&hdr.mail_id)?, 0);
        assert!(node.read_archive(&b, &hdr.mail_id, &b1.pk_fp, "INBOX").is_err());

        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(&ed25519_dalek::SigningKey::from_bytes(&[9; 32]), "FIREFLY_NODE", 1, vec![b1.pk_fp.clone()])?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        node.sync_volume(&a, usb.path(), 1001)?;
        assert_eq!(node.receipt_count(&hdr.mail_id)?, 0);

        // Now B unlocks: must decrypt, persist archive, and sign receipt.
        let received = node.process_unlocked(&b, 1005)?;
        assert_eq!(received, 1);
        assert_eq!(node.receipt_count(&hdr.mail_id)?, 1);
        assert!(node.read_archive(&b, &hdr.mail_id, &b1.pk_fp, "INBOX").is_ok());
        assert_eq!(node.recipient_status(&a, &hdr)?, vec![(b1.pk_fp.clone(), true, true)]);

        // Deleting inbox archive does not resurrect on subsequent process_unlocked.
        node.delete_archive(&b, &hdr.mail_id, &b1.pk_fp, "INBOX")?;
        assert_eq!(node.process_unlocked(&b, 1010)?, 0);
        assert!(node.read_archive(&b, &hdr.mail_id, &b1.pk_fp, "INBOX").is_err());

        // Same-account A1 -> A2 delivers immediately upon process_unlocked.
        let (hdr2, payload2) = protocol::create_mail(&a1, &sk_a1, &[a2.clone()], &body, 1020, 1020 + 604800, "NORMAL")?;
        node.compose(&a, &hdr2, &payload2, &body, 1020)?;
        assert_eq!(node.process_unlocked(&a, 1020)?, 1);
        assert!(node.read_archive(&a, &hdr2.mail_id, &a2.pk_fp, "INBOX").is_ok());
        assert_eq!(node.receipt_count(&hdr2.mail_id)?, 1);
        Ok(())
    }

    #[test]
    fn self_sent_public_mail_records_arrival_time_and_read_state_is_isolated() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let a = node.create_account("a", "alice", "pw-a")?;
        let b = node.create_account("b", "bob", "pw-b")?;
        let a1 = node.create_identity_with_seed(&a, "A1")?;

        let mut sec = node.identity_secret(&a, &a1.pk_fp)?;
        let sk = ed25519_dalek::SigningKey::from_bytes(&sec[..32].try_into().unwrap());
        sec.zeroize();

        let body = protocol::Body {
            subject: "公共通知".into(),
            body_markdown: "供水时间调整".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hdr, payload) = protocol::create_mail(&a1, &sk, &[], &body, 2000, 2000 + 604800, "NORMAL")?;
        node.compose(&a, &hdr, &payload, &body, 2000)?;

        let pub_rows = node.public_mail(2000)?;
        assert_eq!(pub_rows.len(), 1);
        assert_eq!(pub_rows[0].3, Some(2000));

        node.mark_read(&a, &hdr.mail_id, &a1.pk_fp, "PUBLIC")?;
        assert!(node.is_read(&a, &hdr.mail_id, &a1.pk_fp, "PUBLIC")?);
        assert!(!node.is_read(&b, &hdr.mail_id, &a1.pk_fp, "PUBLIC")?);
        Ok(())
    }

    #[test]
    fn identity_mnemonic_and_ffkey_backup_restore_round_trip() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let a = node.create_account("a", "alice", "pw-a")?;
        let b = node.create_account("b", "bob", "pw-b")?;
        let id1 = node.create_identity_with_seed(&a, "家庭号")?;
        let b1 = node.create_identity_with_seed(&b, "B1")?;

        let words = node.export_identity_mnemonic(&a, &id1.pk_fp)?.expect("mnemonic");
        assert_eq!(words.split_whitespace().count(), 18);
        let ffkey = node.export_identity_ffkey(&a, &id1.pk_fp, "backup-pass-2026")?;

        // Invalid checksum or wrong passphrase must fail.
        let mut bad_words: Vec<&str> = words.split_whitespace().collect();
        bad_words[0] = if bad_words[0] == "春灯" { "夏舟" } else { "春灯" };
        assert!(node.restore_identity_from_mnemonic(&a, "坏词", &bad_words.join(" "), 3000).is_err());
        assert!(node.restore_identity_from_ffkey(&a, &ffkey, "wrong-pass-2026", None, 3000).is_err());

        // Delete id1, have b1 send a direct mail to id1, then restore via mnemonic and verify automatic delivery.
        node.delete_identity(&a, &id1.pk_fp)?;
        let mut sec_b = node.identity_secret(&b, &b1.pk_fp)?;
        let sk_b = ed25519_dalek::SigningKey::from_bytes(&sec_b[..32].try_into().unwrap());
        sec_b.zeroize();
        let body = protocol::Body {
            subject: "恢复收信".into(),
            body_markdown: "恢复后应自动解密".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hdr, payload) = protocol::create_mail(&b1, &sk_b, &[id1.clone()], &body, 3000, 3000 + 604800, "NORMAL")?;
        node.compose(&b, &hdr, &payload, &body, 3000)?;

        let restored = node.restore_identity_from_mnemonic(&a, "家庭号", &words, 3005)?;
        assert_eq!(restored.pk_fp, id1.pk_fp);
        assert!(node.read_archive(&a, &hdr.mail_id, &id1.pk_fp, "INBOX").is_ok());

        // Delete and restore via ffkey.
        node.delete_identity(&a, &id1.pk_fp)?;
        let restored_fk = node.restore_identity_from_ffkey(&a, &ffkey, "backup-pass-2026", None, 3010)?;
        assert_eq!(restored_fk.pk_fp, id1.pk_fp);
        let settings = node.identity_settings(&a)?;
        assert_eq!(settings.len(), 1);
        assert!(settings[0].2);
        Ok(())
    }

    #[test]
    fn personal_usb_sync_marks_sender_outbox_as_written() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "Firefly#2026")?;
        let bob = node.create_account("bob-id", "bob", "Firefly#2026")?;
        let a_id = node.create_identity_with_seed(&alice, "Alice")?;
        let b_id = node.create_identity_with_seed(&bob, "Bob")?;

        let mut sec_a = node.identity_secret(&alice, &a_id.pk_fp)?;
        let sk_a = ed25519_dalek::SigningKey::from_bytes(&sec_a[..32].try_into().unwrap());
        sec_a.zeroize();

        let body = protocol::Body {
            subject: "个人盘发信".into(),
            body_markdown: "同步自己的个人盘后应消除待发队列".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hdr, payload) = protocol::create_mail(&a_id, &sk_a, &[b_id.clone()], &body, 4000, 4000 + 604800, "NORMAL")?;
        node.compose(&alice, &hdr, &payload, &body, 4000)?;
        assert_eq!(node.recipient_status(&alice, &hdr)?, vec![(b_id.pk_fp.clone(), false, false)]);

        // Sync onto a personal USB bound ONLY to sender Alice (not receiver Bob).
        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[11; 32]),
            "FIREFLY_NODE",
            1,
            vec![a_id.pk_fp.clone()],
        )?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        node.sync_volume(&alice, usb.path(), 4001)?;

        assert_eq!(node.recipient_status(&alice, &hdr)?, vec![(b_id.pk_fp, false, true)]);
        Ok(())
    }

    #[test]
    fn contact_verification_history_and_unverify_lifecycle() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "Firefly#2026")?;
        let bob = node.create_account("bob-id", "bob", "Firefly#2026")?;
        let bob_card = node.create_identity_with_seed(&bob, "Bob")?;

        node.save_contact_with_audit(&alice, &bob_card, "好友B", true, Some("QR_PHOTO"), 5000)?;
        let list = node.contacts(&alice)?;
        assert!(list[0].2);
        let hist1 = node.contact_verification_history(&alice, &bob_card.pk_fp)?;
        assert_eq!(hist1.len(), 1);
        assert_eq!((hist1[0].action.as_str(), hist1[0].method.as_str(), hist1[0].at_time), ("VERIFIED", "QR_PHOTO", 5000));

        // Account isolation: bob cannot inspect or unverify alice's contact.
        assert!(node.contact_verification_history(&bob, &bob_card.pk_fp)?.is_empty());
        assert!(node.unverify_contact(&bob, &bob_card.pk_fp, 5010).is_err());

        node.unverify_contact(&alice, &bob_card.pk_fp, 5020)?;
        assert!(!node.contacts(&alice)?[0].2);
        node.save_contact_with_audit(&alice, &bob_card, "好友B", true, Some("VERIFY_CODE"), 5030)?;
        assert!(node.contacts(&alice)?[0].2);

        let hist2 = node.contact_verification_history(&alice, &bob_card.pk_fp)?;
        assert_eq!(hist2.len(), 3);
        assert_eq!(hist2[0].method, "VERIFY_CODE");
        assert_eq!(hist2[1].action, "UNVERIFIED");
        assert_eq!(hist2[2].method, "QR_PHOTO");
        Ok(())
    }

    #[test]
    fn argon2id_upgrade_and_login_bruteforce_backoff_with_clock_clamp() -> anyhow::Result<()> {
        assert!(validate_new_password("alice", "1234567").is_err());
        assert!(validate_new_password("alice", "12345678").is_err());
        assert!(validate_new_password("alice", "aaaaaaaa").is_err());
        assert!(validate_new_password("alice", "alice").is_err());
        assert!(validate_new_password("alice", "fixture-only").is_ok());

        let node = Node::memory()?;
        // Build a legacy account with Argon2::default() and NO row in account_kdf_params.
        let legacy_pw = "LegacyPass#1";
        let salt = SaltString::generate(&mut OsRng);
        let legacy_hash = Argon2::default().hash_password(legacy_pw.as_bytes(), &salt).unwrap().to_string();
        let mut legacy_salt = [0u8; 16];
        AeadRng.fill_bytes(&mut legacy_salt);
        let master = [7u8; 32];
        let mut wrap = password_key(legacy_pw, &legacy_salt)?;
        let wrapped = seal(&wrap, &master)?;
        wrap.zeroize();
        node.db.execute(
            "INSERT INTO local_accounts VALUES('legacy-id','legacy',?1,?2,?3)",
            params![legacy_hash, legacy_salt.as_slice(), wrapped],
        )?;

        let s1 = node.unlock("legacy", legacy_pw)?;
        assert_eq!(s1.account_id, "legacy-id");
        let params_row: (u32, u32, u32) = node.db.query_row(
            "SELECT m_cost,t_cost,p_cost FROM account_kdf_params WHERE account_id='legacy-id'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(params_row, (65536, 3, 1));
        assert_eq!(node.unlock("legacy", legacy_pw)?.account_id, "legacy-id");

        // Brute-force backoff schedule: 1..3 -> Authentication, 4 -> Locked(5), 5 -> Locked(15).
        for _ in 0..3 {
            assert!(matches!(node.unlock_guarded("legacy", "wrong", 1000), Err(NodeError::Authentication)));
        }
        assert!(matches!(node.unlock_guarded("legacy", "wrong", 1001), Err(NodeError::Locked(5))));
        assert!(matches!(node.unlock_guarded("legacy", legacy_pw, 1003), Err(NodeError::Locked(3))));

        // Clock rollback clamp: if wall clock jumped back to 10, remaining cooldown is clamped to 900s.
        assert_eq!(node.login_cooldown_remaining("legacy", 10)?, 900);

        // Once cooldown expires at now=1010, wrong attempt triggers 15s; then login at 1030 resets and logs warning.
        assert!(matches!(node.unlock_guarded("legacy", "wrong", 1010), Err(NodeError::Locked(15))));
        let (session, prior) = node.unlock_guarded("legacy", legacy_pw, 1030)?;
        assert_eq!(prior, 5);
        assert_eq!(node.login_cooldown_remaining("legacy", 1030)?, 0);
        assert!(node.reports(&session)?[0].1.contains("5 次失败"));

        // UI preferences round-trip.
        let prefs = node.ui_preferences()?;
        assert_eq!((prefs.theme.as_str(), prefs.font_size.as_str(), prefs.auto_lock_minutes), ("light", "medium", 15));
        node.set_display_preferences("dark", "large")?;
        node.set_auto_lock_minutes(&session, 30)?;
        let prefs2 = node.ui_preferences()?;
        assert_eq!((prefs2.theme.as_str(), prefs2.font_size.as_str(), prefs2.auto_lock_minutes), ("dark", "large", 30));
        Ok(())
    }

    #[test]
    fn transport_media_and_relay_expiry_gc_with_clock_protection() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "Firefly#2026")?;
        let bob = node.create_account("bob-id", "bob", "Firefly#2026")?;
        let a_id = node.create_identity_with_seed(&alice, "Alice")?;
        let b_id = node.create_identity_with_seed(&bob, "Bob")?;

        let mut sec_a = node.identity_secret(&alice, &a_id.pk_fp)?;
        let sk_a = ed25519_dalek::SigningKey::from_bytes(&sec_a[..32].try_into().unwrap());
        sec_a.zeroize();

        let base: u64 = 1_750_000_000;
        let short_body = protocol::Body {
            subject: "3天失效信件".into(),
            body_markdown: "3天后过期应被清理".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let long_body = protocol::Body {
            subject: "7天广播通知".into(),
            body_markdown: "第4天仍有效".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h_short, p_short) = protocol::create_mail(&a_id, &sk_a, &[b_id.clone()], &short_body, base, base + 3 * 86400, "NORMAL")?;
        let (h_long, p_long) = protocol::create_mail(&a_id, &sk_a, &[], &long_body, base, base + 7 * 86400, "NORMAL")?;
        node.compose(&alice, &h_short, &p_short, &short_body, base)?;
        node.compose(&alice, &h_long, &p_long, &long_body, base)?;

        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[12; 32]),
            "FIREFLY_NODE",
            1,
            vec![a_id.pk_fp.clone()],
        )?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        node.sync_volume(&alice, usb.path(), base + 10)?;
        let snap_gen2 = media::recover(usb.path())?.snapshot;
        assert_eq!(snap_gen2.index.len(), 2);
        assert_eq!(snap_gen2.payloads.len(), 2);

        // Suspicious backward clock jump (2 hours back): clock_is_trusted must return false and preserve data.
        assert!(!node.clock_is_trusted(base - 7200)?);

        // Advance past 3d + 12h grace period (still before 7d).
        let after_short_expiry = base + 3 * 86400 + 43201;
        node.sync_volume(&alice, usb.path(), after_short_expiry)?;

        let snap_gen3 = media::recover(usb.path())?.snapshot;
        assert_eq!(snap_gen3.index.len(), 1);
        assert!(snap_gen3.payloads.contains_key(&h_long.mail_id));
        assert!(!snap_gen3.payloads.contains_key(&h_short.mail_id));

        // Node relay only holds the 7-day mail; Alice's personal SENT archive keeps both.
        let relay_count: u64 = node.db.query_row("SELECT count(*) FROM relay", [], |r| r.get(0))?;
        assert_eq!(relay_count, 1);
        assert!(node.read_archive(&alice, &h_short.mail_id, &a_id.pk_fp, "SENT").is_ok());
        Ok(())
    }

    #[test]
    fn recipient_status_detailed_returns_confirmed_timestamp_and_xlarge_font() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "Firefly#2026")?;
        let a1 = node.create_identity_with_seed(&alice, "A1")?;
        let a2 = node.create_identity_with_seed(&alice, "A2")?;

        let mut sec_a1 = node.identity_secret(&alice, &a1.pk_fp)?;
        let sk_a1 = ed25519_dalek::SigningKey::from_bytes(&sec_a1[..32].try_into().unwrap());
        sec_a1.zeroize();

        let body = protocol::Body {
            subject: "回执时间戳".into(),
            body_markdown: "确认接收时间测试".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let ts = 1_760_000_123;
        let (hdr, payload) = protocol::create_mail(&a1, &sk_a1, &[a2.clone()], &body, ts, ts + 7 * 86400, "NORMAL")?;
        node.compose(&alice, &hdr, &payload, &body, ts)?;
        node.process_unlocked(&alice, ts + 45)?;

        let details = node.recipient_status_detailed(&alice, &hdr)?;
        assert_eq!(details, vec![(a2.pk_fp, true, false, Some(ts + 45))]);

        node.set_display_preferences("dark", "xlarge")?;
        let prefs = node.ui_preferences()?;
        assert_eq!((prefs.theme.as_str(), prefs.font_size.as_str()), ("dark", "xlarge"));
        Ok(())
    }

    #[test]
    fn sync_volume_detailed_counts_sent_and_received() -> anyhow::Result<()> {
        let sender_node = Node::memory()?;
        let receiver_node = Node::memory()?;
        let alice = sender_node.create_account("alice-id", "alice", "Firefly#2026")?;
        let bob = receiver_node.create_account("bob-id", "bob", "Firefly#2026")?;
        let a1 = sender_node.create_identity_with_seed(&alice, "Alice")?;
        let b1 = receiver_node.create_identity_with_seed(&bob, "Bob")?;
        sender_node.import_identity(&b1)?;

        let mut sec_a1 = sender_node.identity_secret(&alice, &a1.pk_fp)?;
        let sk_a1 = ed25519_dalek::SigningKey::from_bytes(&sec_a1[..32].try_into().unwrap());
        sec_a1.zeroize();

        let body = protocol::Body {
            subject: "发送计数核对".into(),
            body_markdown: "U 盘双向同步发送与接收计数".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let ts = 1_760_000_200;
        let (hdr, payload) = protocol::create_mail(&a1, &sk_a1, &[b1.clone()], &body, ts, ts + 7 * 86400, "NORMAL")?;
        sender_node.compose(&alice, &hdr, &payload, &body, ts)?;

        let usb = tempfile::tempdir()?;
        let mut bound = vec![a1.pk_fp.clone(), b1.pk_fp.clone()];
        bound.sort();
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[15; 32]),
            "FIREFLY_NODE",
            1,
            bound,
        )?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;

        let s1 = sender_node.sync_volume_detailed(&alice, usb.path(), ts + 5)?;
        assert_eq!(s1.generation, 2);
        assert_eq!(s1.sent, 1);
        assert_eq!(s1.received, 0);

        let s2 = sender_node.sync_volume_detailed(&alice, usb.path(), ts + 10)?;
        assert_eq!(s2.generation, 3);
        assert_eq!(s2.sent, 0);
        assert_eq!(s2.received, 0);

        let s3 = receiver_node.sync_volume_detailed(&bob, usb.path(), ts + 20)?;
        assert_eq!(s3.generation, 4);
        assert_eq!(s3.sent, 0);
        assert_eq!(s3.received, 1);
        Ok(())
    }

    fn signing_key_for(node: &Node, session: &Session, fp: &str) -> Result<ed25519_dalek::SigningKey> {
        let mut sec = node.identity_secret(session, fp)?;
        let sk = ed25519_dalek::SigningKey::from_bytes(&sec[..32].try_into().unwrap());
        sec.zeroize();
        Ok(sk)
    }

    #[test]
    fn c1_poison_mail_quarantined_without_blocking_login_sync_or_valid_mail() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("bob.sqlite");
        // Seed a legacy 4-state local_delivery table first to verify schema migration.
        {
            let legacy_db = Connection::open(&db_path)?;
            legacy_db.execute_batch(
                "CREATE TABLE local_delivery(mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL, header_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, confirmed_at INTEGER, state TEXT NOT NULL CHECK(state IN ('WAIT_UNLOCK','NEED_SIGN','SIGNED','EXPIRED')), PRIMARY KEY(mail_id,receiver_fp));",
            )?;
        }

        let bob_node = Node::open(&db_path)?;
        let alice_node = Node::memory()?;
        let alice = alice_node.create_account("a", "alice", "StrongPass#2026")?;
        let bob = bob_node.create_account("b", "bob", "StrongPass#2026")?;
        let a1 = alice_node.create_identity_with_seed(&alice, "Alice")?;
        let b1 = bob_node.create_identity_with_seed(&bob, "Bob")?;
        let sk_a = signing_key_for(&alice_node, &alice, &a1.pk_fp)?;
        bob_node.import_identity(&a1)?;
        alice_node.import_identity(&b1)?;

        let ts = 1_760_000_000;
        let body_poison = protocol::Body {
            subject: "毒信".into(),
            body_markdown: "将被替换信封".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h_base, p_poison) = protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body_poison, ts, ts + 7 * 86400, "NORMAL")?;
        let h_poison = protocol::forge_poison_header_for_test(h_base, &sk_a, &b1.pk_fp);
        protocol::verify_header(&h_poison, &a1)?;

        let body_good = protocol::Body {
            subject: "正常家书".into(),
            body_markdown: "毒信不应阻止登录与正常收信".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h_good, p_good) = protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body_good, ts + 1, ts + 7 * 86400, "NORMAL")?;

        bob_node.ingest(&h_poison, Some(&p_poison), ts + 2)?;
        bob_node.ingest(&h_good, Some(&p_good), ts + 2)?;

        // Login/process_unlocked succeeds, receives the valid mail, and isolates the poison mail.
        let (bob_sess, _) = bob_node.unlock_guarded("bob", "StrongPass#2026", ts + 5)?;
        let received = bob_node.process_unlocked(&bob_sess, ts + 5)?;
        assert_eq!(received, 1);
        assert!(bob_node.read_archive(&bob_sess, &h_good.mail_id, &b1.pk_fp, "INBOX").is_ok());
        assert!(bob_node.read_archive(&bob_sess, &h_poison.mail_id, &b1.pk_fp, "INBOX").is_err());

        let poison_state: String = bob_node.db.query_row(
            "SELECT state FROM local_delivery WHERE mail_id=?1 AND receiver_fp=?2",
            params![h_poison.mail_id, b1.pk_fp],
            |r| r.get(0),
        )?;
        assert_eq!(poison_state, "UNDECRYPTABLE");
        assert!(bob_node.reports(&bob_sess)?.iter().any(|(_, note)| note.contains("隔离")));

        // Subsequent process_unlocked and USB sync complete cleanly without errors.
        assert_eq!(bob_node.process_unlocked(&bob_sess, ts + 10)?, 0);
        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(&ed25519_dalek::SigningKey::from_bytes(&[20; 32]), "FIREFLY_NODE", 1, vec![b1.pk_fp.clone()])?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        let summary = bob_node.sync_volume_detailed(&bob_sess, usb.path(), ts + 11)?;
        assert_eq!(summary.generation, 2);

        // Verify sign_pending error isolation (`SIGN_FAILED`): insert a NEED_SIGN row pointing to corrupted header bytes.
        let (h_sign_bad, p_sign_bad) = protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body_good, ts + 12, ts + 7 * 86400, "NORMAL")?;
        bob_node.ingest(&h_sign_bad, Some(&p_sign_bad), ts + 12)?;
        bob_node.db.execute(
            "UPDATE local_delivery SET state='NEED_SIGN', confirmed_at=?1 WHERE mail_id=?2 AND receiver_fp=?3",
            params![ts + 13, h_sign_bad.mail_id, b1.pk_fp],
        )?;
        bob_node.db.execute(
            "UPDATE relay SET header=X'7B7D' WHERE mail_id=?1",
            [&h_sign_bad.mail_id],
        )?;
        assert_eq!(bob_node.sign_pending(&bob_sess)?, 0);
        let sign_state: String = bob_node.db.query_row(
            "SELECT state FROM local_delivery WHERE mail_id=?1 AND receiver_fp=?2",
            params![h_sign_bad.mail_id, b1.pk_fp],
            |r| r.get(0),
        )?;
        assert_eq!(sign_state, "SIGN_FAILED");
        Ok(())
    }

    #[test]
    fn c2_future_timestamp_and_over_14d_rejected_on_admit_compose_and_pruned_from_usb() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("a", "alice", "StrongPass#2026")?;
        let bob = node.create_account("b", "bob", "StrongPass#2026")?;
        let a1 = node.create_identity_with_seed(&alice, "Alice")?;
        let b1 = node.create_identity_with_seed(&bob, "Bob")?;
        let sk_a = signing_key_for(&node, &alice, &a1.pk_fp)?;

        let now = 1_760_000_000u64;
        let body = protocol::Body {
            subject: "时间戳测试".into(),
            body_markdown: "检查未来时间戳与最长有效期".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };

        // 1. > 14 days lifetime rejected by protocol.
        assert!(protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body, now, now + 15 * 86400, "NORMAL").is_err());

        // 2. +24h + 1s future created_at rejected on both ingest and compose.
        let (h_skew, p_skew) = protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body, now + 86401, now + 86401 + 86400, "NORMAL")?;
        assert!(matches!(node.ingest(&h_skew, Some(&p_skew), now), Err(NodeError::Denied("未来时间戳"))));
        assert!(matches!(node.compose(&alice, &h_skew, &p_skew, &body, now), Err(NodeError::Denied("未来时间戳"))));

        // 3. Year 2100 mail rejected even if system clock jumps wildly forward after establishing last_trusted_clock.
        let y2100 = 4_102_444_800u64;
        let (h_2100, p_2100) = protocol::create_mail(&a1, &sk_a, &[b1.clone()], &body, y2100, y2100 + 7 * 86400, "NORMAL")?;
        assert!(node.clock_is_trusted(now)?);
        assert!(matches!(node.ingest(&h_2100, Some(&p_2100), now), Err(NodeError::Denied("未来时间戳"))));
        assert!(matches!(node.ingest(&h_2100, Some(&p_2100), y2100), Err(NodeError::Denied("未来时间戳"))));

        // 4. Pre-existing year-2100 entry on a USB is pruned during sync under trusted clock.
        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(&ed25519_dalek::SigningKey::from_bytes(&[21; 32]), "FIREFLY_NODE", 1, vec![a1.pk_fp.clone()])?;
        let mut snap = Snapshot::default();
        snap.users.push(serde_json::to_value(&a1)?);
        snap.users.push(serde_json::to_value(&b1)?);
        snap.index.push(serde_json::json!({"role":"CARRY","header":h_2100}));
        snap.payloads.insert(h_2100.mail_id.clone(), p_2100);
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &snap, true, || true)?;

        let summary = node.sync_volume_detailed(&alice, usb.path(), now + 10)?;
        assert_eq!(summary.expired_pruned, 1);
        let after = media::recover(usb.path())?.snapshot;
        assert!(after.index.is_empty());
        assert!(after.payloads.is_empty());
        Ok(())
    }

    #[test]
    fn h1_backbone_over_256mib_budgets_and_evicts_preserving_evidence() -> anyhow::Result<()> {
        let core_node = Node::memory()?;
        let admin = core_node.create_account("admin", "admin", "StrongPass#2026")?;
        core_node.set_node_role(&admin, "CORE_NODE")?;

        let remote_sk = ed25519_dalek::SigningKey::from_bytes(&[30; 32]);
        let remote_ed = remote_sk.verifying_key().to_bytes();
        let remote_x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([29; 32])).to_bytes();
        let remote_recipient = PublicIdentity {
            pk_fp: protocol::fingerprint(&remote_ed, &remote_x),
            ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(remote_ed),
            x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(remote_x),
            nickname: "RemoteRecipient".into(),
        };
        core_node.import_identity(&remote_recipient)?;
        drop(remote_sk);

        // Remote stranger sender + verified contact sender.
        let stranger_sk = ed25519_dalek::SigningKey::from_bytes(&[31; 32]);
        let stranger_ed = stranger_sk.verifying_key().to_bytes();
        let stranger_x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([32; 32])).to_bytes();
        let stranger = PublicIdentity {
            pk_fp: protocol::fingerprint(&stranger_ed, &stranger_x),
            ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(stranger_ed),
            x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(stranger_x),
            nickname: "Stranger".into(),
        };
        core_node.import_identity(&stranger)?;

        let contact_sk = ed25519_dalek::SigningKey::from_bytes(&[33; 32]);
        let contact_ed = contact_sk.verifying_key().to_bytes();
        let contact_x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([34; 32])).to_bytes();
        let contact = PublicIdentity {
            pk_fp: protocol::fingerprint(&contact_ed, &contact_x),
            ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(contact_ed),
            x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(contact_x),
            nickname: "VerifiedFriend".into(),
        };
        core_node.save_contact_with_audit(&admin, &contact, "好友", true, Some("IN_PERSON_WORDS"), 1_760_000_000)?;

        let mut policy = core_node.admin_policy(&admin)?;
        policy.direct_limit = 50;
        policy.cold_limit = 50;
        policy.pool_bytes = 600 * 1024 * 1024;
        policy.untrusted_pool_bytes = 600 * 1024 * 1024;
        policy.core_usb_payload_bytes = 256 * 1024 * 1024;
        core_node.save_policy(&admin, &policy)?;

        // Check free disk space in temp dir; skip only if test volume has < 350 MiB free.
        let usb = tempfile::tempdir()?;
        if media::available_space(usb.path())? < 350 * 1024 * 1024 {
            return Ok(());
        }
        let cfg = UsbConfig::signed(&ed25519_dalek::SigningKey::from_bytes(&[35; 32]), "CORE_NODE", 1, vec![])?;
        media::publish(usb.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
        core_node.authorize_core(&admin, &cfg.usb_uuid)?;

        // 14 * ~19.5 MiB (~273 MiB > 256 MiB) of stranger DIRECT mails.
        let ts = 1_760_000_000u64;
        let raw_chunk = vec![b'X'; 14 * 1024 * 1024 + 512 * 1024]; // ~19.3 MiB base64 in JCS
        let b64_chunk = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&raw_chunk);
        for idx in 0..14u64 {
            let body = protocol::Body {
                subject: format!("big-{idx}"),
                body_markdown: "payload".into(),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![protocol::Attachment {
                    filename: format!("blob-{idx}.txt"),
                    mime_type: "text/plain".into(),
                    size_bytes: raw_chunk.len() as u64,
                    data_b64: b64_chunk.clone(),
                }],
            };
            let (h, p) = protocol::create_mail(&stranger, &stranger_sk, &[remote_recipient.clone()], &body, ts + idx, ts + idx + 7 * 86400, "NORMAL")?;
            assert!(p.len() > 19 * 1024 * 1024);
            core_node.ingest(&h, Some(&p), ts + idx)?;
        }

        // Sync 1 (gen 2): budget = 256 MiB -> carries 13, defers 1, does NOT fail!
        let s1 = core_node.sync_volume_detailed(&admin, usb.path(), ts + 100)?;
        assert_eq!(s1.generation, 2);
        assert_eq!(s1.sent, 13);
        assert_eq!(s1.deferred, 1);
        let rec1 = media::recover(usb.path())?;
        let total1: usize = rec1.snapshot.payloads.values().map(Vec::len).sum();
        assert!(total1 as u64 <= 256 * 1024 * 1024);

        // Now ingest an URGENT mail from a verified contact: it must evict one stranger CARRY -> EVIDENCE on the USB!
        let urgent_body = protocol::Body {
            subject: "urgent-contact".into(),
            body_markdown: "high priority".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![protocol::Attachment {
                filename: "urgent.txt".into(),
                mime_type: "text/plain".into(),
                size_bytes: raw_chunk.len() as u64,
                data_b64: b64_chunk.clone(),
            }],
        };
        let (h_urgent, p_urgent) = protocol::create_mail(&contact, &contact_sk, &[remote_recipient.clone()], &urgent_body, ts + 200, ts + 200 + 7 * 86400, "URGENT")?;
        core_node.ingest(&h_urgent, Some(&p_urgent), ts + 200)?;

        let s2 = core_node.sync_volume_detailed(&admin, usb.path(), ts + 201)?;
        assert_eq!(s2.generation, 3);
        let rec2 = media::recover(usb.path())?;
        assert!(rec2.snapshot.payloads.contains_key(&h_urgent.mail_id));
        assert!(rec2.snapshot.index.iter().any(|r| r["role"] == "EVIDENCE"));
        assert!(!usb.path().join("gen_000001").exists());
        assert!(usb.path().join("gen_000002").exists());
        assert!(usb.path().join("gen_000003").exists());

        // Raise core_usb_payload_bytes to 300 MiB -> previously deferred/evicted mails re-hydrate above 256 MiB and load cleanly!
        policy.core_usb_payload_bytes = 300 * 1024 * 1024;
        core_node.save_policy(&admin, &policy)?;
        let s3 = core_node.sync_volume_detailed(&admin, usb.path(), ts + 202)?;
        assert_eq!(s3.generation, 4);
        assert_eq!(s3.deferred, 0);
        let rec3 = media::recover(usb.path())?;
        let total3: usize = rec3.snapshot.payloads.values().map(Vec::len).sum();
        assert!(total3 > 256 * 1024 * 1024);
        assert_eq!(rec3.snapshot.payloads.len(), 15);
        Ok(())
    }

    #[test]
    fn h2_sybil_flood_capped_by_global_quotas_and_evicted_for_verified_contacts() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let admin = node.create_account("admin", "admin", "StrongPass#2026")?;
        let local_id = node.create_identity_with_seed(&admin, "Local")?;

        let make_remote = |seed: u8, name: &str| -> (PublicIdentity, ed25519_dalek::SigningKey) {
            let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
            let ed = sk.verifying_key().to_bytes();
            let x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([seed + 100; 32])).to_bytes();
            (
                PublicIdentity {
                    pk_fp: protocol::fingerprint(&ed, &x),
                    ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed),
                    x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(x),
                    nickname: name.into(),
                },
                sk,
            )
        };

        let mut policy = node.admin_policy(&admin)?;
        policy.batch_global_limit = 5;
        policy.untrusted_total_limit = 7;
        policy.untrusted_pool_bytes = 250_000;
        policy.pool_bytes = 300_000;
        node.save_policy(&admin, &policy)?;

        let ts = 1_760_000_000u64;
        let mut snap1 = Snapshot::default();
        for seed in 1..=10u8 {
            let (sybil, sk) = make_remote(seed, &format!("Sybil-{seed}"));
            let body = protocol::Body {
                subject: format!("spam-{seed}"),
                body_markdown: "x".repeat(4000),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (h, p) = protocol::create_mail(&sybil, &sk, &[], &body, ts + seed as u64, ts + 7 * 86400, "NORMAL")?;
            snap1.users.push(serde_json::to_value(&sybil)?);
            snap1.index.push(serde_json::json!({"role":"CARRY","header":h}));
            snap1.payloads.insert(h.mail_id, p);
        }
        // Add an unreferenced Sybil identity that must not be imported into public_keys.
        let (ghost_sybil, _) = make_remote(99, "UnreferencedGhost");
        snap1.users.push(serde_json::to_value(&ghost_sybil)?);

        let rep1 = node.import_snapshot(&snap1, true, ts + 20)?;
        assert_eq!(rep1.accepted, 5);
        assert_eq!(rep1.rejected.get("批次全局配额").copied(), Some(5));
        assert!(node.address(&ghost_sybil.pk_fp)?.is_none());

        // Second batch from 5 fresh Sybil identities hits untrusted_total_limit = 7.
        let mut snap2 = Snapshot::default();
        for seed in 11..=15u8 {
            let (sybil, sk) = make_remote(seed, &format!("Sybil-{seed}"));
            let body = protocol::Body {
                subject: format!("spam2-{seed}"),
                body_markdown: "y".repeat(4000),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (h, p) = protocol::create_mail(&sybil, &sk, &[], &body, ts + 30 + seed as u64, ts + 7 * 86400, "NORMAL")?;
            snap2.users.push(serde_json::to_value(&sybil)?);
            snap2.index.push(serde_json::json!({"role":"CARRY","header":h}));
            snap2.payloads.insert(h.mail_id, p);
        }
        let rep2 = node.import_snapshot(&snap2, true, ts + 50)?;
        assert_eq!(rep2.accepted, 2);
        assert_eq!(rep2.rejected.get("陌生人总配额").copied(), Some(3));

        // Fill relay pool near pool_bytes (300_000) with stranger bytes, then verify verified contact evicts strangers!
        policy.untrusted_total_limit = 100;
        policy.batch_global_limit = 100;
        policy.untrusted_pool_bytes = 240_000;
        node.save_policy(&admin, &policy)?;

        let (big_stranger, big_sk) = make_remote(21, "BigStranger");
        node.import_identity(&big_stranger)?;
        for i in 0..5u64 {
            let body = protocol::Body {
                subject: format!("fill-{i}"),
                body_markdown: "z".repeat(45_000),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (h, p) = protocol::create_mail(&big_stranger, &big_sk, &[], &body, ts + 60 + i, ts + 7 * 86400, "NORMAL")?;
            let res = node.ingest(&h, Some(&p), ts + 70);
            if i < 4 {
                assert!(res.is_ok());
            } else {
                assert!(matches!(res, Err(NodeError::Denied("陌生人空间配额"))));
            }
        }

        // Verified contact message (90 KB) exceeds remaining pool_bytes -> evicts stranger entries and succeeds!
        let (friend, friend_sk) = make_remote(50, "TrustedFriend");
        node.save_contact_with_audit(&admin, &friend, "好友", true, Some("QR_PHOTO"), ts)?;
        let friend_body = protocol::Body {
            subject: "重要家书".into(),
            body_markdown: "v".repeat(90_000),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hf, pf) = protocol::create_mail(&friend, &friend_sk, &[local_id], &friend_body, ts + 80, ts + 7 * 86400, "NORMAL")?;
        assert!(node.ingest(&hf, Some(&pf), ts + 81)?);
        let used: u64 = node.db.query_row("SELECT used FROM relay_usage WHERE id=1", [], |r| r.get(0))?;
        assert!(used <= policy.pool_bytes);
        Ok(())
    }

    #[test]
    fn m1_ffkey_strong_kdf_12char_min_and_legacy_restore() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "StrongPass#2026")?;
        let id = node.create_identity_with_seed(&alice, "主身份")?;

        // Reject < 12 chars or all identical chars.
        assert!(node.export_identity_ffkey(&alice, &id.pk_fp, "short-11ch").is_err());
        assert!(node.export_identity_ffkey(&alice, &id.pk_fp, "aaaaaaaaaaaa").is_err());

        // Strong >= 12 char export embeds Argon2id 64 MiB parameters.
        let ffkey = node.export_identity_ffkey(&alice, &id.pk_fp, "Strong-Backup-2026")?;
        let raw_json = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(ffkey.strip_prefix("FFKEY31://").unwrap())?;
        let parsed: serde_json::Value = serde_json::from_slice(&raw_json)?;
        assert_eq!(parsed["kdf"]["alg"], "argon2id");
        assert_eq!(parsed["kdf"]["m_cost"], 65536);
        assert_eq!(parsed["kdf"]["t_cost"], 3);
        assert_eq!(parsed["kdf"]["p_cost"], 1);

        // Craft a legacy FFKEY31 without `kdf` using default Argon2 parameters and verify restore compatibility.
        let legacy_pass = "legacy6";
        let secret = zeroize::Zeroizing::new(node.identity_secret(&alice, &id.pk_fp)?);
        let salt = [42u8; 16];
        let mut wrap = password_key(legacy_pass, &salt)?;
        let sealed = seal(&wrap, &secret)?;
        wrap.zeroize();
        let legacy_obj = serde_json::json!({
            "v": 31,
            "nickname": "Legacy",
            "pk_fp": id.pk_fp,
            "kdf_salt": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(salt),
            "nonce": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&sealed[..24]),
            "ct": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&sealed[24..]),
        });
        let legacy_ffkey = format!(
            "FFKEY31://{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&legacy_obj)?)
        );

        node.delete_identity(&alice, &id.pk_fp)?;
        let restored = node.restore_identity_from_ffkey(&alice, &legacy_ffkey, legacy_pass, None, 1_760_000_000)?;
        assert_eq!(restored.pk_fp, id.pk_fp);
        Ok(())
    }

    #[test]
    fn l2_l3_unknown_user_auth_and_immutable_cached_nickname() -> anyhow::Result<()> {
        let node = Node::memory()?;
        assert!(matches!(node.unlock("nobody", "StrongPass#2026"), Err(NodeError::Authentication)));
        assert!(matches!(node.unlock_guarded("nobody", "StrongPass#2026", 1000), Err(NodeError::Authentication)));

        let sk = ed25519_dalek::SigningKey::from_bytes(&[77; 32]);
        let ed = sk.verifying_key().to_bytes();
        let x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([78; 32])).to_bytes();
        let fp = protocol::fingerprint(&ed, &x);
        let original = PublicIdentity {
            pk_fp: fp.clone(),
            ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed),
            x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(x),
            nickname: "RealAlice".into(),
        };
        let spoofed = PublicIdentity {
            nickname: "SpoofedAdmin".into(),
            ..original.clone()
        };
        node.import_identity(&original)?;
        node.import_identity(&spoofed)?;
        assert_eq!(node.address(&fp)?.unwrap().nickname, "RealAlice");

        let mut wrong_key = original.clone();
        wrong_key.nickname = "Bad".into();
        let alt_ed = ed25519_dalek::SigningKey::from_bytes(&[79; 32]).verifying_key().to_bytes();
        wrong_key.ed25519_pk = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(alt_ed);
        assert!(node.import_identity(&wrong_key).is_err());
        Ok(())
    }

    #[test]
    fn rc15_change_password_rewraps_master_preserving_data() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let alice = node.create_account("alice-id", "alice", "OldPass#2026")?;
        let bob = node.create_account("bob-id", "bob", "BobPass#2026")?;
        let id = node.create_identity_with_seed(&alice, "家庭号")?;
        node.archive(&alice, "m1", &id.pk_fp, "INBOX", b"kept-archive")?;

        // Wrong current password or weak/same new password rejected.
        assert!(matches!(
            node.change_password(&alice, "WrongPass#1", "NewPass#2026"),
            Err(NodeError::Authentication)
        ));
        assert!(node.change_password(&alice, "OldPass#2026", "OldPass#2026").is_err());
        assert!(node.change_password(&alice, "OldPass#2026", "12345678").is_err());
        // Session belonging to another account cannot unwrap alice's account.
        assert!(matches!(
            node.change_password(&bob, "OldPass#2026", "NewPass#2026"),
            Err(NodeError::Authentication)
        ));

        node.change_password(&alice, "OldPass#2026", "BrandNew#2026")?;
        assert!(node.unlock("alice", "OldPass#2026").is_err());
        let unlocked = node.unlock("alice", "BrandNew#2026")?;
        assert_eq!(node.read_archive(&unlocked, "m1", &id.pk_fp, "INBOX")?, b"kept-archive");
        assert!(node.identity_secret(&unlocked, &id.pk_fp).is_ok());
        assert!(node.export_identity_mnemonic(&unlocked, &id.pk_fp)?.is_some());
        Ok(())
    }

    #[test]
    fn rc15_same_machine_usb_delegation_on_firefly_and_core_nodes() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let b_sess = node.create_account("b-id", "owner_b", "OwnerB#2026")?;
        let c_sess = node.create_account("c-id", "guest_c", "GuestC#2026")?;
        let b_id = node.create_identity_with_seed(&b_sess, "B主身份")?;
        let c_id = node.create_identity_with_seed(&c_sess, "C委托身份")?;
        let a_sk = ed25519_dalek::SigningKey::from_bytes(&[91; 32]);
        let a_ed = a_sk.verifying_key().to_bytes();
        let a_x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([92; 32])).to_bytes();
        let a_id = PublicIdentity {
            pk_fp: protocol::fingerprint(&a_ed, &a_x),
            ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(a_ed),
            x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(a_x),
            nickname: "RemoteA".into(),
        };
        node.import_identity(&a_id)?;

        // Works identically whether this node runs as FIREFLY_NODE or CORE_NODE.
        for role in ["FIREFLY_NODE", "CORE_NODE"] {
            node.set_node_role(&b_sess, role)?;
            let usb_dir = tempfile::tempdir()?;
            let usb_sk = ed25519_dalek::SigningKey::from_bytes(&[if role == "CORE_NODE" { 94 } else { 93 }; 32]);
            let cfg = UsbConfig::signed(&usb_sk, "FIREFLY_NODE", 1, vec![])?;
            media::publish(usb_dir.path(), None, Some(&serde_jcs::to_vec(&cfg)?), &Snapshot::default(), true, || true)?;
            node.register_owned_usb(&b_sess, &cfg.usb_uuid, usb_sk.as_bytes())?;

            // Without delegation, B cannot bind C's identity.
            assert!(node
                .set_usb_members(&b_sess, &cfg.usb_uuid, &[b_id.pk_fp.clone(), c_id.pk_fp.clone()])
                .is_err());

            // Forged signature in usb_delegations is rejected.
            node.db.execute(
                "INSERT INTO usb_delegations VALUES(?1,?2,?3,?4,100)",
                params![cfg.usb_uuid, c_id.pk_fp, c_sess.account_id, vec![0u8; 64].as_slice()],
            )?;
            assert!(node.verified_usb_delegations(&b_sess, &cfg.usb_uuid)?.is_empty());
            assert!(node
                .set_usb_members(&b_sess, &cfg.usb_uuid, &[c_id.pk_fp.clone()])
                .is_err());

            // C logs in and grants genuine Ed25519 delegation -> B sees candidate and binds both!
            node.grant_usb_delegation(&c_sess, &cfg.usb_uuid, &c_id.pk_fp, 1_760_000_000)?;
            assert_eq!(
                node.account_usb_delegations(&c_sess, &cfg.usb_uuid)?,
                vec![c_id.pk_fp.clone()]
            );
            let candidates = node.verified_usb_delegations(&b_sess, &cfg.usb_uuid)?;
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].0.pk_fp, c_id.pk_fp);
            assert_eq!(candidates[0].1, "guest_c");

            let mut members = vec![b_id.pk_fp.clone(), c_id.pk_fp.clone()];
            members.sort();
            let bound_cfg = UsbConfig::signed(&usb_sk, "FIREFLY_NODE", 2, members.clone())?;
            let old_rec = media::recover(usb_dir.path())?;
            media::publish(
                usb_dir.path(),
                Some(&old_rec),
                Some(&serde_jcs::to_vec(&bound_cfg)?),
                &old_rec.snapshot,
                true,
                || true,
            )?;
            node.remember_volume(&media::recover(usb_dir.path())?)?;
            node.set_usb_members(&b_sess, &cfg.usb_uuid, &members)?;

            // Remote node syncs an encrypted mail addressed to C onto B's Firefly USB.
            let body = protocol::Body {
                subject: format!("to-c-{role}"),
                body_markdown: "给 C 的代收邮件".into(),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (h, p) = protocol::create_mail(
                &a_id,
                &a_sk,
                std::slice::from_ref(&c_id),
                &body,
                1_760_000_010,
                1_760_000_010 + 7 * 86400,
                "NORMAL",
            )?;
            let remote = Node::memory()?;
            remote.import_identity(&a_id)?;
            remote.import_identity(&c_id)?;
            remote.ingest(&h, Some(&p), 1_760_000_011)?;
            remote.sync_volume_detailed(&remote.create_account("r", "remote", "RemotePass#2026")?, usb_dir.path(), 1_760_000_012)?;

            // B syncs on shared home machine -> receives C's ciphertext into WAIT_UNLOCK, cannot read or sign receipt!
            let sum_b = node.sync_volume_detailed(&b_sess, usb_dir.path(), 1_760_000_020)?;
            assert_eq!(sum_b.received, 0);
            assert!(node.read_archive(&b_sess, &h.mail_id, &c_id.pk_fp, "INBOX").is_err());

            // C unlocks -> automatically decrypts mail and generates signed receipt!
            let c_unlocked = node.unlock("guest_c", "GuestC#2026")?;
            assert_eq!(node.process_unlocked(&c_unlocked, 1_760_000_030)?, 1);
            assert!(node.read_archive(&c_unlocked, &h.mail_id, &c_id.pk_fp, "INBOX").is_ok());

            // C revokes delegation -> B can no longer re-bind C.
            node.revoke_usb_delegation(&c_sess, &cfg.usb_uuid, &c_id.pk_fp)?;
            assert!(node
                .set_usb_members(&b_sess, &cfg.usb_uuid, &[b_id.pk_fp.clone(), c_id.pk_fp.clone()])
                .is_err());
            node.set_usb_members(&b_sess, &cfg.usb_uuid, std::slice::from_ref(&b_id.pk_fp))?;
        }
        Ok(())
    }

    #[test]
    fn rc15_core_round_robin_prevents_starvation_and_recovers_lost_disk() -> anyhow::Result<()> {
        // Check default 2 GiB core budget and backward-compatible JSON deserialization without core_usb_payload_bytes.
        assert_eq!(AdmissionPolicy::default().core_usb_payload_bytes, 2 * 1024 * 1024 * 1024);
        let legacy_json = serde_json::json!({
            "direct_limit": 20,
            "public_limit": 5,
            "cold_limit": 5,
            "pow_bits": 20,
            "pool_bytes": 10 * 1024 * 1024 * 1024u64,
            "banned": []
        });
        let parsed_legacy: AdmissionPolicy = serde_json::from_value(legacy_json)?;
        assert_eq!(parsed_legacy.core_usb_payload_bytes, 2 * 1024 * 1024 * 1024);

        let node_c = Node::memory()?;
        let c_admin = node_c.create_account("admin", "admin", "StrongPass#2026")?;
        node_c.set_node_role(&c_admin, "CORE_NODE")?;

        let node_d = Node::memory()?;
        let d_admin = node_d.create_account("admin", "admin", "StrongPass#2026")?;
        node_d.set_node_role(&d_admin, "CORE_NODE")?;

        let make_peer = |seed: u8, name: &str| -> (PublicIdentity, ed25519_dalek::SigningKey) {
            let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
            let ed = sk.verifying_key().to_bytes();
            let x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([seed + 10; 32])).to_bytes();
            (
                PublicIdentity {
                    pk_fp: protocol::fingerprint(&ed, &x),
                    ed25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed),
                    x25519_pk: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(x),
                    nickname: name.into(),
                },
                sk,
            )
        };
        let (sender, sender_sk) = make_peer(41, "Sender");
        let (recv, _) = make_peer(42, "Recv");
        node_c.import_identity(&sender)?;
        node_c.import_identity(&recv)?;
        node_c.save_contact_with_audit(&c_admin, &sender, "Sender", true, Some("QR_PHOTO"), 1_760_000_000)?;
        let mut pol = node_c.admin_policy(&c_admin)?;
        pol.direct_limit = 50;
        pol.core_usb_payload_bytes = 25 * 1024 * 1024;
        pol.pool_bytes = 200 * 1024 * 1024;
        node_c.save_policy(&c_admin, &pol)?;

        // Prepare two core USB volumes (disk1 & disk2).
        let disk1 = tempfile::tempdir()?;
        let disk2 = tempfile::tempdir()?;
        if media::available_space(disk1.path())? < 120 * 1024 * 1024 {
            return Ok(());
        }
        let mut ids = Vec::new();
        let raw_chunk = vec![b'R'; 3_600_000]; // ~4.8 MiB base64 payload per mail; 7 mails ~= 33.6 MiB > 25 MiB budget
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&raw_chunk);
        let ts = 1_760_000_000u64;
        for i in 0..7u64 {
            let body = protocol::Body {
                subject: format!("rr-{i}"),
                body_markdown: "round robin payload".into(),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![protocol::Attachment {
                    filename: format!("f-{i}.txt"),
                    mime_type: "text/plain".into(),
                    size_bytes: raw_chunk.len() as u64,
                    data_b64: b64.clone(),
                }],
            };
            let (h, p) = protocol::create_mail(&sender, &sender_sk, std::slice::from_ref(&recv), &body, ts + i, ts + 7 * 86400, "NORMAL")?;
            ids.push(h.mail_id.clone());
            node_c.ingest(&h, Some(&p), ts + i)?;
        }

        let k1 = ed25519_dalek::SigningKey::from_bytes(&[43; 32]);
        let c1 = UsbConfig::signed(&k1, "CORE_NODE", 1, vec![])?;
        media::publish(disk1.path(), None, Some(&serde_jcs::to_vec(&c1)?), &Snapshot::default(), true, || true)?;
        node_c.authorize_core(&c_admin, &c1.usb_uuid)?;
        node_d.authorize_core(&d_admin, &c1.usb_uuid)?;

        let k2 = ed25519_dalek::SigningKey::from_bytes(&[44; 32]);
        let c2 = UsbConfig::signed(&k2, "CORE_NODE", 1, vec![])?;
        media::publish(disk2.path(), None, Some(&serde_jcs::to_vec(&c2)?), &Snapshot::default(), true, || true)?;
        node_c.authorize_core(&c_admin, &c2.usb_uuid)?;
        node_d.authorize_core(&d_admin, &c2.usb_uuid)?;

        // Dispatch 1 (disk1): carries first batch (~5 mails), defers remainder -> disk1 is then LOST before reaching node_d.
        let s1 = node_c.sync_volume_detailed(&c_admin, disk1.path(), ts + 100)?;
        assert!(s1.deferred > 0);
        let carried1: std::collections::BTreeSet<String> = media::recover(disk1.path())?.snapshot.payloads.keys().cloned().collect();
        assert_eq!(carried1.len() + s1.deferred, 7);

        // Dispatch 2 (disk2, zero receipts): must prioritize previously deferred mails first!
        let s2 = node_c.sync_volume_detailed(&c_admin, disk2.path(), ts + 110)?;
        assert!(s2.deferred > 0);
        let carried2: std::collections::BTreeSet<String> = media::recover(disk2.path())?.snapshot.payloads.keys().cloned().collect();
        let union_after_2: std::collections::BTreeSet<String> = carried1.union(&carried2).cloned().collect();
        assert_eq!(union_after_2.len(), 7);
        node_d.sync_volume_detailed(&d_admin, disk2.path(), ts + 120)?;

        // Simulate disk1 was lost: a 3rd trip using disk2 (still zero receipts!) prioritizes the older push_count=1 mails (carried1)!
        node_c.sync_volume_detailed(&c_admin, disk2.path(), ts + 130)?;
        node_d.sync_volume_detailed(&d_admin, disk2.path(), ts + 140)?;

        let relay_on_d: std::collections::BTreeSet<String> = {
            let mut st = node_d.db.prepare("SELECT mail_id FROM relay WHERE payload IS NOT NULL")?;
            let out = st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::BTreeSet<_>, _>>()?;
            out
        };
        assert_eq!(relay_on_d.len(), 7);
        Ok(())
    }

    #[test]
    fn v101_firefly_public_mail_via_firefly_usb_reaches_core_node() -> anyhow::Result<()> {
        let now = 1_750_000_000u64;
        let ttl = now + 7 * 86400;

        let firefly = Node::memory()?;
        let core = Node::memory()?;

        let ff_acct = firefly.create_account("ff", "alice", "StrongPass#1")?;
        let ff_id = firefly.create_identity_with_seed(&ff_acct, "AliceFF")?;
        let mut ff_sec = firefly.identity_secret(&ff_acct, &ff_id.pk_fp)?;
        let ff_sk = ed25519_dalek::SigningKey::from_bytes(&ff_sec[..32].try_into().unwrap());
        ff_sec.zeroize();

        let core_acct = core.create_account("core", "admin", "StrongPass#2")?;
        core.set_node_role(&core_acct, "CORE_NODE")?;

        // Firefly node sends a PUBLIC mail (Core node has never seen AliceFF before).
        let body = protocol::Body {
            subject: "社区停水通知".into(),
            body_markdown: "今晚 20:00 停水两小时，请提前储水。".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (hdr, payload) = protocol::create_mail(&ff_id, &ff_sk, &[], &body, now, ttl, "NORMAL")?;
        firefly.compose(&ff_acct, &hdr, &payload, &body, now)?;

        // Firefly node initializes its Firefly USB (bound to ff_id) and syncs.
        let ff_usb = tempfile::tempdir()?;
        let ff_usb_cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[77; 32]),
            "FIREFLY_NODE",
            1,
            vec![ff_id.pk_fp.clone()],
        )?;
        media::publish(
            ff_usb.path(),
            None,
            Some(&serde_jcs::to_vec(&ff_usb_cfg)?),
            &Snapshot::default(),
            true,
            || true,
        )?;
        let s_ff = firefly.sync_volume_detailed(&ff_acct, ff_usb.path(), now + 10)?;
        assert_eq!(s_ff.sent, 1);

        // Backbone node runs exact desktop flow: recover_meta -> remember_volume_meta -> scan_next_batch -> sync_volume_detailed.
        let meta = media::recover_meta(ff_usb.path())?;
        core.check_volume_access(&core_acct, &meta.config)?;
        core.remember_volume_meta(&meta.commit, &meta.config, &meta.config_bytes)?;
        assert!(core.scan_next_batch(ff_usb.path(), &meta.commit)?);

        let s_core = core.sync_volume_detailed(&core_acct, ff_usb.path(), now + 20)?;
        assert_eq!(s_core.admitted, 1);
        assert_eq!(s_core.public_received, 1);
        assert_eq!(s_core.received, 1);
        assert!(s_core.rejected_summary.is_empty());

        let pub_list = core.public_mail(now + 25)?;
        assert_eq!(pub_list.len(), 1);
        assert_eq!(pub_list[0].0.mail_id, hdr.mail_id);
        assert_eq!(pub_list[0].1.pk_fp, ff_id.pk_fp);
        assert_eq!(pub_list[0].2.subject, "社区停水通知");

        // Backbone node can also relay that PUBLIC mail onto its Backbone USB.
        let core_usb = tempfile::tempdir()?;
        let core_usb_cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[78; 32]),
            "CORE_NODE",
            1,
            vec![],
        )?;
        media::publish(
            core_usb.path(),
            None,
            Some(&serde_jcs::to_vec(&core_usb_cfg)?),
            &Snapshot::default(),
            true,
            || true,
        )?;
        core.authorize_core(&core_acct, &core_usb_cfg.usb_uuid)?;
        let s_relay = core.sync_volume_detailed(&core_acct, core_usb.path(), now + 30)?;
        assert_eq!(s_relay.sent, 1);
        assert!(media::recover(core_usb.path())?.snapshot.payloads.contains_key(&hdr.mail_id));
        Ok(())
    }

    #[test]
    fn v102_h_usb_1_evidence_tombstones_do_not_exhaust_cold_limit() -> anyhow::Result<()> {
        let now = 1_760_000_000u64;
        let ttl = now + 7 * 86400;

        let na = Node::memory()?;
        let sa = na.create_account("a", "alice", "StrongPass#2026")?;
        let id_a = na.create_identity_with_seed(&sa, "Alice")?;
        let sk_a = signing_key_for(&na, &sa, &id_a.pk_fp)?;

        let nb = Node::memory()?;
        let sb = nb.create_account("b", "bob", "StrongPass#2026")?;
        let id_b = nb.create_identity_with_seed(&sb, "Bob")?;
        na.import_identity(&id_b)?;
        nb.import_identity(&id_a)?;

        let usb = tempfile::tempdir()?;
        let mut bound = vec![id_a.pk_fp.clone(), id_b.pk_fp.clone()];
        bound.sort();
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[81; 32]),
            "FIREFLY_NODE",
            1,
            bound,
        )?;
        media::publish(
            usb.path(),
            None,
            Some(&serde_jcs::to_vec(&cfg)?),
            &Snapshot::default(),
            true,
            || true,
        )?;

        // 8 completed mails -> all turn into EVIDENCE with full signed receipts.
        for k in 0..8u64 {
            let body = protocol::Body {
                subject: format!("hist-{k}"),
                body_markdown: format!("completed #{k}"),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (h, p) = protocol::create_mail(&id_a, &sk_a, &[id_b.clone()], &body, now + k, ttl, "NORMAL")?;
            na.compose(&sa, &h, &p, &body, now + k)?;
        }
        na.sync_volume_detailed(&sa, usb.path(), now + 100)?;
        nb.sync_volume_detailed(&sb, usb.path(), now + 200)?;
        na.sync_volume_detailed(&sa, usb.path(), now + 300)?;

        // 1 new URGENT CARRY mail.
        let urgent_body = protocol::Body {
            subject: "SOS".into(),
            body_markdown: "urgent carry".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (uh, up) = protocol::create_mail(&id_a, &sk_a, &[id_b.clone()], &urgent_body, now + 400, ttl, "URGENT")?;
        na.compose(&sa, &uh, &up, &urgent_body, now + 400)?;
        na.sync_volume_detailed(&sa, usb.path(), now + 500)?;

        // Fresh core node with strict cold_limit = 1 must STILL admit the URGENT CARRY and archive all 8 EVIDENCE with 0 rejections!
        let ne = Node::memory()?;
        let se = ne.create_account("e", "core_e", "StrongPass#2026")?;
        ne.set_node_role(&se, "CORE_NODE")?;
        let mut pol = ne.admin_policy(&se)?;
        pol.cold_limit = 1;
        ne.save_policy(&se, &pol)?;

        let sum = ne.sync_volume_detailed(&se, usb.path(), now + 600)?;
        assert!(sum.rejected_summary.is_empty(), "unexpected rejections: {}", sum.rejected_summary);
        let urgent_has_payload: bool = ne.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM relay WHERE mail_id=?1 AND payload IS NOT NULL AND completed=0)",
            [&uh.mail_id],
            |r| r.get(0),
        )?;
        assert!(urgent_has_payload);
        let completed_ev: u64 = ne.db.query_row(
            "SELECT count(*) FROM relay WHERE completed=1 AND payload IS NULL",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(completed_ev, 8);
        Ok(())
    }

    #[test]
    fn v102_m_usb_2_sync_advances_rollback_watermark_immediately() -> anyhow::Result<()> {
        let now = 1_760_000_000u64;
        let node = Node::memory()?;
        let acct = node.create_account("a", "alice", "StrongPass#2026")?;
        let id = node.create_identity_with_seed(&acct, "Alice")?;

        let real_usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[82; 32]),
            "FIREFLY_NODE",
            1,
            vec![id.pk_fp],
        )?;
        media::publish(
            real_usb.path(),
            None,
            Some(&serde_jcs::to_vec(&cfg)?),
            &Snapshot::default(),
            true,
            || true,
        )?;
        let s1 = node.sync_volume_detailed(&acct, real_usb.path(), now)?;
        assert_eq!(s1.generation, 2);

        // Clone gen=2 before syncing to gen=3.
        let clone_usb = tempfile::tempdir()?;
        fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
            std::fs::create_dir_all(dst)?;
            for entry in std::fs::read_dir(src)? {
                let entry = entry?;
                let to = dst.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    copy_tree(&entry.path(), &to)?;
                } else if entry.file_type()?.is_file() {
                    std::fs::copy(entry.path(), to)?;
                }
            }
            Ok(())
        }
        copy_tree(real_usb.path(), clone_usb.path())?;

        // Sync real_usb to gen=3 (WITHOUT calling usb_inspect afterwards).
        let s2 = node.sync_volume_detailed(&acct, real_usb.path(), now + 10)?;
        assert_eq!(s2.generation, 3);

        // Immediately presenting the gen=2 clone MUST be rejected as rollback/fork!
        let replay = node.sync_volume_detailed(&acct, clone_usb.path(), now + 20);
        assert!(replay.is_err(), "cloned older generation must be rejected immediately after sync");
        Ok(())
    }

    #[test]
    fn v102_m_usb_3_public_eviction_and_legacy_public_evidence_no_phantom_count() -> anyhow::Result<()> {
        let now = 1_760_000_000u64;
        let ttl = now + 7 * 86400;

        let n1 = Node::memory()?;
        let s1 = n1.create_account("c1", "c1", "StrongPass#2026")?;
        n1.set_node_role(&s1, "CORE_NODE")?;
        let id1 = n1.create_identity_with_seed(&s1, "Core1")?;
        let sk1 = signing_key_for(&n1, &s1, &id1.pk_fp)?;

        let n2 = Node::memory()?;
        let s2 = n2.create_account("c2", "c2", "StrongPass#2026")?;
        n2.set_node_role(&s2, "CORE_NODE")?;
        let id2 = n2.create_identity_with_seed(&s2, "Core2")?;
        n1.import_identity(&id2)?;

        // 1. Legacy payloadless PUBLIC EVIDENCE in a snapshot must NOT produce phantom public_accepted or public_arrivals.
        let pub_body = protocol::Body {
            subject: "公共通知".into(),
            body_markdown: "测试内容".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (ph, ppl) = protocol::create_mail(&id1, &sk1, &[], &pub_body, now, ttl, "NORMAL")?;
        let mut legacy_snap = Snapshot::default();
        legacy_snap.users.push(serde_json::to_value(&id1)?);
        legacy_snap.index.push(serde_json::json!({"role":"EVIDENCE","header":ph}));
        let rep_ev = n2.import_snapshot(&legacy_snap, true, now + 5)?;
        assert_eq!(rep_ev.public_accepted, 0);
        assert!(n2.public_mail(now + 5)?.is_empty());

        // When the real PUBLIC CARRY arrives later, it IS counted and visible!
        let mut full_snap = Snapshot::default();
        full_snap.users.push(serde_json::to_value(&id1)?);
        full_snap.index.push(serde_json::json!({"role":"CARRY","header":ph}));
        full_snap.payloads.insert(ph.mail_id.clone(), ppl);
        let rep_full = n2.import_snapshot(&full_snap, true, now + 10)?;
        assert_eq!(rep_full.public_accepted, 1);
        assert_eq!(n2.public_mail(now + 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn v102_orphan_cleanup_expired_skip_and_report_trim() -> anyhow::Result<()> {
        let now = 1_760_000_000u64;
        let node = Node::memory()?;
        let acct = node.create_account("a", "alice", "StrongPass#2026")?;
        let id = node.create_identity_with_seed(&acct, "Alice")?;
        let sk = signing_key_for(&node, &acct, &id.pk_fp)?;

        // 1. Orphan cleanup on successful publish.
        let usb = tempfile::tempdir()?;
        let cfg = UsbConfig::signed(
            &ed25519_dalek::SigningKey::from_bytes(&[83; 32]),
            "FIREFLY_NODE",
            1,
            vec![id.pk_fp.clone()],
        )?;
        media::publish(
            usb.path(),
            None,
            Some(&serde_jcs::to_vec(&cfg)?),
            &Snapshot::default(),
            true,
            || true,
        )?;
        std::fs::create_dir_all(usb.path().join(".staging/payloads"))?;
        std::fs::write(usb.path().join(".staging/leftover.bin"), vec![1u8; 4096])?;
        std::fs::write(usb.path().join(".orphan-12345-.firefly-ready"), b"old")?;
        let sum = node.sync_volume_detailed(&acct, usb.path(), now)?;
        assert_eq!(sum.generation, 2);
        let has_orphan = std::fs::read_dir(usb.path())?
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".orphan-"));
        assert!(!has_orphan, "all .orphan-* remnants must be cleaned up after verified publish");

        // 2. Expired snapshot entries are counted in expired_skipped, NOT rejected["信封校验"].
        let body = protocol::Body {
            subject: "old".into(),
            body_markdown: "expired".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (eh, ep) = protocol::create_mail(&id, &sk, &[], &body, now - 5 * 86400, now - 2 * 86400, "NORMAL")?;
        let mut exp_snap = Snapshot::default();
        exp_snap.users.push(serde_json::to_value(&id)?);
        exp_snap.index.push(serde_json::json!({"role":"CARRY","header":eh}));
        exp_snap.payloads.insert(eh.mail_id, ep);
        let rep = node.import_snapshot(&exp_snap, true, now)?;
        assert_eq!(rep.expired_skipped, 1);
        assert!(rep.rejected.is_empty(), "expired mail must not pollute rejected map: {:?}", rep.rejected);

        // 3. gc() trims desktop_reports to latest 500 per account.
        for k in 0..550u64 {
            node.save_report(&acct, now + k, &format!("report-{k}"))?;
        }
        node.gc(now + 1000, true)?;
        let total_reports: u64 = node.db.query_row("SELECT count(*) FROM desktop_reports", [], |r| r.get(0))?;
        assert_eq!(total_reports, 500);
        Ok(())
    }
}
