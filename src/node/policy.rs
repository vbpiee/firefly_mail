use super::{Node, NodeError, Result, Session};
use crate::protocol::{Header, EXPIRY_GRACE_SECS, POW_DIFFICULTY};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

fn default_batch_global_limit() -> u32 {
    200
}
fn default_untrusted_total_limit() -> u32 {
    500
}
fn default_untrusted_pool_bytes() -> u64 {
    2 * 1024 * 1024 * 1024
}
fn default_usb_payload_bytes() -> u64 {
    crate::media::DEFAULT_USB_PAYLOAD_BYTES
}
fn default_core_usb_payload_bytes() -> u64 {
    crate::media::DEFAULT_CORE_USB_PAYLOAD_BYTES
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AdmissionPolicy {
    pub direct_limit: u32,
    pub public_limit: u32,
    pub cold_limit: u32,
    pub pow_bits: u8,
    pub pool_bytes: u64,
    #[serde(default = "default_batch_global_limit")]
    pub batch_global_limit: u32,
    #[serde(default = "default_untrusted_total_limit")]
    pub untrusted_total_limit: u32,
    #[serde(default = "default_untrusted_pool_bytes")]
    pub untrusted_pool_bytes: u64,
    #[serde(default = "default_usb_payload_bytes")]
    pub usb_payload_bytes: u64,
    #[serde(default = "default_core_usb_payload_bytes")]
    pub core_usb_payload_bytes: u64,
    pub banned: BTreeSet<String>,
}

impl Default for AdmissionPolicy {
    fn default() -> Self {
        Self {
            direct_limit: 50,
            public_limit: 5,
            cold_limit: 15,
            pow_bits: POW_DIFFICULTY,
            pool_bytes: 10 * 1024 * 1024 * 1024,
            batch_global_limit: default_batch_global_limit(),
            untrusted_total_limit: default_untrusted_total_limit(),
            untrusted_pool_bytes: default_untrusted_pool_bytes(),
            usb_payload_bytes: default_usb_payload_bytes(),
            core_usb_payload_bytes: default_core_usb_payload_bytes(),
            banned: Default::default(),
        }
    }
}

pub(super) fn is_trusted_sender(db: &Connection, sender_fp: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM identities WHERE pk_fp=?1 AND active=1)
             OR EXISTS(SELECT 1 FROM desktop_contacts WHERE fp=?1 AND verified=1)",
        [sender_fp],
        |r| r.get(0),
    )?)
}

impl AdmissionPolicy {
    fn validate(&self) -> Result<()> {
        if self.pool_bytes > (1 << 50)
            || self.untrusted_pool_bytes > (1 << 50)
            || self.usb_payload_bytes < 20 * 1024 * 1024
            || self.usb_payload_bytes > crate::media::MAX_SNAPSHOT_PAYLOAD_BYTES
            || self.core_usb_payload_bytes < 20 * 1024 * 1024
            || self.core_usb_payload_bytes > crate::media::MAX_CORE_SNAPSHOT_PAYLOAD_BYTES
            || !(POW_DIFFICULTY..=32).contains(&self.pow_bits)
            || self.banned.len() > 4096
            || self.banned.iter().any(|fp| {
                fp.len() != 64
                    || !fp
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(NodeError::Invalid(
                "请核对空间配额、U 盘预算、PoW 位数或完整小写指纹".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn load(db: &Connection) -> Result<Self> {
        let bytes: Option<String> = db
            .query_row(
                "SELECT value FROM desktop_settings WHERE key='admission'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match bytes {
            Some(raw) => serde_json::from_str(&raw)?,
            None => Self::default(),
        })
    }

    pub(super) fn check_or_evict_space(
        &self,
        db: &Connection,
        additional: usize,
        trusted_sender: bool,
    ) -> Result<usize> {
        if additional == 0 {
            return Ok(0);
        }
        let add = additional as u64;
        if add > self.pool_bytes {
            return Err(NodeError::Denied("空间配额"));
        }
        let used: u64 =
            db.query_row("SELECT used FROM relay_usage WHERE id=1", [], |r| r.get(0))?;
        if !trusted_sender {
            if used.saturating_add(add) > self.pool_bytes {
                return Err(NodeError::Denied("空间配额"));
            }
            let untrusted_used: u64 = db.query_row(
                "SELECT COALESCE(SUM(length(header) + COALESCE(length(payload), 0)), 0) FROM relay
                 WHERE json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT pk_fp FROM identities WHERE active=1)
                   AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT fp FROM desktop_contacts WHERE verified=1)",
                [],
                |r| r.get(0),
            )?;
            if untrusted_used.saturating_add(add) > self.untrusted_pool_bytes {
                return Err(NodeError::Denied("陌生人空间配额"));
            }
            return Ok(0);
        }
        if used.saturating_add(add) <= self.pool_bytes {
            return Ok(0);
        }
        let needed = used.saturating_add(add) - self.pool_bytes;
        let mut stmt = db.prepare(
            "SELECT mail_id, length(header) + COALESCE(length(payload), 0) AS sz
             FROM relay
             WHERE mail_id NOT IN (SELECT mail_id FROM local_delivery WHERE state='NEED_SIGN')
               AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT pk_fp FROM identities WHERE active=1)
               AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT fp FROM desktop_contacts WHERE verified=1)
             ORDER BY
               completed DESC,
               EXISTS(SELECT 1 FROM local_delivery d WHERE d.mail_id = relay.mail_id AND d.state = 'WAIT_UNLOCK') ASC,
               CASE WHEN json_extract(CAST(header AS TEXT),'$.recipient_type')='PUBLIC' THEN 0 ELSE 1 END ASC,
               CASE WHEN json_extract(CAST(header AS TEXT),'$.priority')='URGENT' THEN 1 ELSE 0 END ASC,
               expires_at ASC,
               sz DESC,
               rowid ASC",
        )?;
        let candidates = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut freed: u64 = 0;
        let mut victims = Vec::new();
        for (mail_id, sz) in candidates {
            victims.push(mail_id);
            freed = freed.saturating_add(sz);
            if freed >= needed {
                break;
            }
        }
        if freed < needed {
            return Err(NodeError::Denied("空间配额"));
        }
        for mail_id in &victims {
            db.execute("DELETE FROM relay WHERE mail_id=?1", [mail_id])?;
            db.execute("DELETE FROM receipts WHERE mail_id=?1", [mail_id])?;
        }
        Ok(victims.len())
    }

    pub(super) fn check_new(
        &self,
        db: &Connection,
        header: &Header,
        now: u64,
        batch_count: u32,
        global_untrusted_batch_count: u32,
        trusted_sender: bool,
    ) -> Result<()> {
        let direct = header.recipient_type == "DIRECT";
        let limit = if direct {
            self.direct_limit
        } else {
            self.public_limit
        };
        let count: u32 = db.query_row(
            "SELECT count(*) FROM relay WHERE completed=0 AND
          json_extract(CAST(header AS TEXT),'$.sender_fp')=?1 AND json_extract(CAST(header AS TEXT),'$.recipient_type')=?2 AND expires_at>=?3",
            params![
                header.sender_fp,
                header.recipient_type,
                now.saturating_sub(EXPIRY_GRACE_SECS)
            ],
            |r| r.get(0),
        )?;
        if count >= limit {
            return Err(NodeError::Denied(if direct {
                "加密私信配额"
            } else {
                "公共邮件配额"
            }));
        }
        if !trusted_sender {
            if batch_count >= self.cold_limit {
                return Err(NodeError::Denied("冷启动限流"));
            }
            if global_untrusted_batch_count >= self.batch_global_limit {
                return Err(NodeError::Denied("批次全局配额"));
            }
            let untrusted_total: u32 = db.query_row(
                "SELECT count(*) FROM relay WHERE completed=0 AND expires_at>=?1
                 AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT pk_fp FROM identities WHERE active=1)
                 AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT fp FROM desktop_contacts WHERE verified=1)",
                [now.saturating_sub(EXPIRY_GRACE_SECS)],
                |r| r.get(0),
            )?;
            if untrusted_total >= self.untrusted_total_limit {
                return Err(NodeError::Denied("陌生人总配额"));
            }
        }
        Ok(())
    }
}

impl Node {
    pub fn outbound_pow_bits(&self) -> Result<u8> {
        Ok(AdmissionPolicy::load(&self.db)?.pow_bits)
    }
    pub fn admin_policy(&self, session: &Session) -> Result<AdmissionPolicy> {
        if !self.is_admin(session)? {
            return Err(NodeError::Permission);
        }
        AdmissionPolicy::load(&self.db)
    }
    pub fn save_policy(&self, session: &Session, policy: &AdmissionPolicy) -> Result<()> {
        if !self.is_admin(session)? {
            return Err(NodeError::Permission);
        }
        policy.validate()?;
        self.db.execute("INSERT INTO desktop_settings VALUES('admission',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [serde_json::to_string(policy)?])?;
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct ImportReport {
    pub accepted: usize,
    pub public_accepted: usize,
    pub existing: usize,
    pub expired_skipped: usize,
    pub rejected: BTreeMap<&'static str, usize>,
}

impl std::fmt::Display for ImportReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "新入池 {}，已在池 {}，拒收 {}",
            self.accepted,
            self.existing,
            self.rejected.values().sum::<usize>()
        )?;
        for (reason, count) in &self.rejected {
            write!(f, " · {reason} {count}")?;
        }
        if self.expired_skipped > 0 {
            write!(f, "（已忽略过期 {}）", self.expired_skipped)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    #[test]
    fn backfill_and_retries_use_actual_available_bytes() -> anyhow::Result<()> {
        let node = Node::memory()?;
        let admin = node.create_account("a", "admin", "fixture")?;
        let vector: serde_json::Value =
            serde_json::from_str(include_str!("../../test_vectors/v31_two_recipient.json"))?;
        let sender = serde_json::from_value(vector["sender"].clone())?;
        let header: Header = serde_json::from_value(vector["header"].clone())?;
        let payload = URL_SAFE_NO_PAD.decode(vector["payload"].as_str().unwrap())?;
        node.import_identity(&sender)?;
        let mut policy = node.admin_policy(&admin)?;
        policy.pool_bytes = serde_json::to_vec(&header)?.len() as u64;
        node.save_policy(&admin, &policy)?;
        assert!(node.ingest(&header, None, 1001)?);
        assert!(matches!(
            node.ingest(&header, Some(&payload), 1002),
            Err(NodeError::Denied("空间配额"))
        ));
        policy.pool_bytes += payload.len() as u64;
        policy.direct_limit = 0;
        node.save_policy(&admin, &policy)?;
        assert!(!node.ingest(&header, Some(&payload), 1003)?);
        assert!(!node.ingest(&header, Some(&payload), 1004)?);
        let usage = || {
            node.db
                .query_row("SELECT used FROM relay_usage", [], |r| r.get::<_, u64>(0))
        };
        assert_eq!(usage()?, policy.pool_bytes);
        node.gc(header.expires_at + 43201, true)?;
        assert_eq!(usage()?, 0);
        Ok(())
    }
}
