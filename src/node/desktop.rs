use super::*;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ContactVerificationEvent {
    pub action: String,
    pub method: String,
    pub note: String,
    pub at_time: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UiPreferences {
    pub theme: String,
    pub font_size: String,
    pub auto_lock_minutes: u64,
}

impl Node {
    pub fn remember_volume_meta(
        &self,
        commit: &crate::media::Commit,
        config: &crate::media::UsbConfig,
        config_bytes: &[u8],
    ) -> anyhow::Result<()> {
        use sha2::{Digest, Sha256};
        let known: Option<(u64, String, u64, String)> = self
            .db
            .query_row(
                "SELECT revision,digest,generation,commit_id FROM desktop_volumes WHERE uuid=?1",
                [&config.usb_uuid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((revision, digest, generation, id)) = known {
            crate::media::check_known_config(config_bytes, Some((revision, digest)))?;
            anyhow::ensure!(
                commit.generation > generation
                    || (commit.generation == generation && commit.commit_id == id),
                "检测到已知提交回退或分叉，请保留两边数据"
            );
        }
        self.db.execute(
            "INSERT OR REPLACE INTO desktop_volumes VALUES(?1,?2,?3,?4,?5)",
            params![
                config.usb_uuid,
                config.revision,
                hex::encode(Sha256::digest(config_bytes)),
                commit.generation,
                commit.commit_id
            ],
        )?;
        Ok(())
    }
    pub fn remember_volume(&self, media: &crate::media::Recovered) -> anyhow::Result<()> {
        self.remember_volume_meta(&media.commit, &media.config, &media.config_bytes)
    }
    pub fn identity_settings(&self,session:&Session)->Result<Vec<(PublicIdentity,bool,bool,bool)>>{
        let mut q=self.db.prepare("SELECT i.public_json,i.active,COALESCE(b.backed_up,0),b.encrypted_seed IS NOT NULL FROM identities i LEFT JOIN identity_backups b ON b.account_id=i.account_id AND b.pk_fp=i.pk_fp WHERE i.account_id=?1 ORDER BY i.rowid")?;
        let rows=q.query_map([&session.account_id],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        rows.map(|r|{let(bytes,active,backed_up,has_mnemonic)=r?;Ok((serde_json::from_slice(&bytes)?,active,backed_up,has_mnemonic))}).collect()
    }
    pub fn set_identity_active(&self,session:&Session,fp:&str,active:bool)->Result<()> {
        if self.db.execute("UPDATE identities SET active=?3 WHERE account_id=?1 AND pk_fp=?2",params![session.account_id,fp,active])?!=1{return Err(NodeError::Authentication)}
        Ok(())
    }
    pub fn mark_read(&self,session:&Session,mail_id:&str,owner_fp:&str,origin:&str)->Result<()> {
        if !matches!(origin,"INBOX"|"PUBLIC"|"SENT") {return Err(NodeError::Invalid("unknown origin".into()))}
        self.db.execute("INSERT OR IGNORE INTO account_read_state VALUES(?1,?2,?3,?4)",params![session.account_id,mail_id,owner_fp,origin])?;
        Ok(())
    }
    pub fn is_read(&self,session:&Session,mail_id:&str,owner_fp:&str,origin:&str)->Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM account_read_state WHERE account_id=?1 AND mail_id=?2 AND owner_fp=?3 AND origin=?4)",params![session.account_id,mail_id,owner_fp,origin],|r|r.get(0))?)
    }
    pub fn contacts(&self, session:&Session) -> Result<Vec<(PublicIdentity,String,bool)>> {
        let mut stmt=self.db.prepare("SELECT card,alias,verified FROM desktop_contacts WHERE account_id=?1 ORDER BY rowid")?;
        let rows=stmt.query_map([&session.account_id],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get(1)?,r.get(2)?)))?;
        rows.map(|r|{let (card,alias,verified)=r?;Ok((serde_json::from_slice(&card)?,alias,verified))}).collect()
    }

    pub fn save_contact(&self, session:&Session, card:&PublicIdentity, alias:&str, verified:bool) -> Result<()> {
        self.save_contact_with_audit(session, card, alias, verified, None, 0)
    }

    pub fn save_contact_with_audit(
        &self,
        session: &Session,
        card: &PublicIdentity,
        alias: &str,
        verified: bool,
        method: Option<&str>,
        now: u64,
    ) -> Result<()> {
        self.import_identity(card)?;
        let prior: Option<bool> = self
            .db
            .query_row(
                "SELECT verified FROM desktop_contacts WHERE account_id=?1 AND fp=?2",
                params![session.account_id, card.pk_fp],
                |r| r.get(0),
            )
            .optional()?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO desktop_contacts VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(account_id,fp) DO UPDATE SET alias=excluded.alias,verified=max(desktop_contacts.verified,excluded.verified)",
            params![session.account_id, card.pk_fp, serde_json::to_vec(card)?, alias, verified],
        )?;
        if verified && (prior != Some(true) || method.is_some()) {
            let norm_method = match method {
                Some("QR_PHOTO") => "QR_PHOTO",
                Some("VERIFY_CODE") => "VERIFY_CODE",
                Some("IN_PERSON_WORDS") => "IN_PERSON_WORDS",
                _ => "MANUAL",
            };
            tx.execute(
                "INSERT INTO contact_verification_history(account_id,fp,action,method,note,at_time) VALUES(?1,?2,'VERIFIED',?3,'',?4)",
                params![session.account_id, card.pk_fp, norm_method, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn unverify_contact(&self, session: &Session, fp: &str, now: u64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let updated = tx.execute(
            "UPDATE desktop_contacts SET verified=0 WHERE account_id=?1 AND fp=?2",
            params![session.account_id, fp],
        )?;
        if updated != 1 {
            return Err(NodeError::Invalid("找不到该联系人".into()));
        }
        tx.execute(
            "INSERT INTO contact_verification_history(account_id,fp,action,method,note,at_time) VALUES(?1,?2,'UNVERIFIED','MANUAL_UNVERIFY','',?3)",
            params![session.account_id, fp, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn contact_verification_history(
        &self,
        session: &Session,
        fp: &str,
    ) -> Result<Vec<ContactVerificationEvent>> {
        let mut stmt = self.db.prepare(
            "SELECT action,method,note,at_time FROM contact_verification_history WHERE account_id=?1 AND fp=?2 ORDER BY id DESC LIMIT 50",
        )?;
        let rows = stmt.query_map(params![session.account_id, fp], |r| {
            Ok(ContactVerificationEvent {
                action: r.get(0)?,
                method: r.get(1)?,
                note: r.get(2)?,
                at_time: r.get(3)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(NodeError::from)
    }

    pub fn delete_contact(&self, session:&Session, fp:&str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM desktop_contacts WHERE account_id=?1 AND fp=?2", params![session.account_id, fp])?;
        tx.execute("DELETE FROM contact_verification_history WHERE account_id=?1 AND fp=?2", params![session.account_id, fp])?;
        tx.commit()?;
        Ok(())
    }

    pub fn ui_preferences(&self) -> Result<UiPreferences> {
        let get = |key: &str| -> Result<Option<String>> {
            Ok(self
                .db
                .query_row("SELECT value FROM desktop_settings WHERE key=?1", [key], |r| r.get(0))
                .optional()?)
        };
        let theme = get("ui_theme")?
            .filter(|v| matches!(v.as_str(), "light" | "dark"))
            .unwrap_or_else(|| "light".into());
        let font_size = get("ui_font_size")?
            .filter(|v| matches!(v.as_str(), "small" | "medium" | "large" | "xlarge"))
            .unwrap_or_else(|| "medium".into());
        let auto_lock_minutes = get("auto_lock_minutes")?
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|m| matches!(m, 0 | 5 | 15 | 30 | 60))
            .unwrap_or(15);
        Ok(UiPreferences {
            theme,
            font_size,
            auto_lock_minutes,
        })
    }

    pub fn set_display_preferences(&self, theme: &str, font_size: &str) -> Result<()> {
        if !matches!(theme, "light" | "dark") {
            return Err(NodeError::Invalid("无效的主题设置".into()));
        }
        if !matches!(font_size, "small" | "medium" | "large" | "xlarge") {
            return Err(NodeError::Invalid("无效的字体大小设置".into()));
        }
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO desktop_settings VALUES('ui_theme',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [theme],
        )?;
        tx.execute(
            "INSERT INTO desktop_settings VALUES('ui_font_size',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [font_size],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_auto_lock_minutes(&self, _session: &Session, minutes: u64) -> Result<()> {
        if !matches!(minutes, 0 | 5 | 15 | 30 | 60) {
            return Err(NodeError::Invalid("无效的自动锁屏时间".into()));
        }
        self.db.execute(
            "INSERT INTO desktop_settings VALUES('auto_lock_minutes',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [minutes.to_string()],
        )?;
        Ok(())
    }

    pub fn save_draft(&self,session:&Session,id:&str,data:&[u8]) -> Result<()> {
        self.db.execute("INSERT INTO desktop_drafts VALUES(?1,?2,?3) ON CONFLICT(account_id,id) DO UPDATE SET content=excluded.content",
            params![session.account_id,id,session.encrypt(data)?])?;
        Ok(())
    }
    pub fn drafts(&self,session:&Session) -> Result<Vec<(String,Vec<u8>)>> {
        let mut stmt=self.db.prepare("SELECT id,content FROM desktop_drafts WHERE account_id=?1 ORDER BY rowid DESC")?;
        let rows=stmt.query_map([&session.account_id],|r|Ok((r.get(0)?,r.get::<_,Vec<u8>>(1)?)))?;
        rows.map(|r|{let(id,data)=r?;Ok((id,session.decrypt(&data)?))}).collect()
    }
    pub fn delete_draft(&self,session:&Session,id:&str) -> Result<()> {
        self.db.execute("DELETE FROM desktop_drafts WHERE account_id=?1 AND id=?2",params![session.account_id,id])?;
        Ok(())
    }
    pub fn public_mail(&self, now:u64) -> Result<Vec<(Header, PublicIdentity, protocol::Body,Option<u64>)>> {
        let mut stmt=self.db.prepare("SELECT header,payload,(SELECT received FROM public_arrivals a WHERE a.mail_id=relay.mail_id) FROM relay WHERE expires_at>=?1 AND payload IS NOT NULL AND json_extract(CAST(header AS TEXT),'$.recipient_type')='PUBLIC' ORDER BY rowid DESC")?;
        let rows=stmt.query_map([now],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get(2)?)))?;
        let mut out=Vec::new();
        for r in rows {
            let (raw, payload, received) = match r {
                Ok(v) => v,
                Err(_) => continue,
            };
            let Ok(h) = serde_json::from_slice::<Header>(&raw) else {
                continue;
            };
            let Ok(sender) = self.public_identity(&h.sender_fp) else {
                continue;
            };
            if let Ok(body) = protocol::open_mail(&h, &payload, &sender, None) {
                out.push((h, sender, body, received));
            }
        }
        Ok(out)
    }
    pub fn inbox_metadata(&self,session:&Session,id:&str,owner:&str)->Result<(Option<Header>,Option<u64>)> {
        let (header,received)=self.db.query_row("SELECT header,received FROM inbox_metadata WHERE account_id=?1 AND mail_id=?2 AND owner_fp=?3",params![session.account_id,id,owner],|r|Ok((r.get::<_,Option<Vec<u8>>>(0)?,r.get(1)?))).optional()?.unwrap_or_default();
        Ok((header.map(|b|serde_json::from_slice(&b)).transpose()?,received))
    }
    pub fn address(&self,fp:&str)->Result<Option<PublicIdentity>> {
        let raw:Option<Vec<u8>>=self.db.query_row("SELECT public_json FROM public_keys WHERE pk_fp=?1",[fp],|r|r.get(0)).optional()?;
        Ok(raw.map(|b|serde_json::from_slice(&b)).transpose()?)
    }

    pub fn delete_identity(&self,session:&Session,fp:&str)->Result<()> {
        let tx=self.db.unchecked_transaction()?;
        let owns:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2)",params![session.account_id,fp],|r|r.get(0))?;
        if !owns{return Err(NodeError::Authentication)}
        for (id,data) in self.drafts(session)? {
            let draft:serde_json::Value=serde_json::from_slice(&data)?;
            if draft["sender"].as_str()==Some(fp){self.delete_draft(session,&id)?}
        }
        for sql in ["DELETE FROM sender_evidence WHERE account_id=?1 AND sender_fp=?2",
                    "DELETE FROM sender_original WHERE account_id=?1 AND sender_fp=?2",
                    "DELETE FROM account_messages WHERE account_id=?1 AND owner_fp=?2",
                    "DELETE FROM account_read_state WHERE account_id=?1 AND owner_fp=?2",
                    "DELETE FROM usb_members WHERE account_id=?1 AND pk_fp=?2",
                    "DELETE FROM identity_backups WHERE account_id=?1 AND pk_fp=?2"] {
            tx.execute(sql,params![session.account_id,fp])?;
        }
        tx.execute("DELETE FROM usb_members WHERE pk_fp=?1", [fp])?;
        tx.execute("DELETE FROM usb_delegations WHERE pk_fp=?1", [fp])?;
        tx.execute("DELETE FROM local_delivery WHERE receiver_fp=?1",[fp])?;
        tx.execute("DELETE FROM identities WHERE account_id=?1 AND pk_fp=?2",params![session.account_id,fp])?;
        tx.commit()?;
        Ok(())
    }
}

const WORDS_HI: [&str; 16] = ["春","夏","秋","冬","晨","暮","晴","霜","星","月","云","雪","风","雨","山","海"];
const WORDS_LO: [&str; 16] = ["灯","舟","竹","石","茶","泉","松","桥","帆","羽","叶","花","林","钟","铃","谷"];

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FfKeyKdf {
    alg: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FfKeyBackup {
    v: u8,
    nickname: String,
    pk_fp: String,
    kdf_salt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kdf: Option<FfKeyKdf>,
    nonce: String,
    ct: String,
}

fn derive_from_seed(seed: &[u8; 16], nickname: &str) -> (PublicIdentity, zeroize::Zeroizing<[u8; 32]>, zeroize::Zeroizing<[u8; 32]>) {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use sha2::{Digest, Sha256};
    let mut ed = zeroize::Zeroizing::new([0u8; 32]);
    let mut x = zeroize::Zeroizing::new([0u8; 32]);
    let mut h1 = Sha256::new();
    h1.update(b"FF_SEED_ED31\0");
    h1.update(seed);
    ed.copy_from_slice(&h1.finalize());
    let mut h2 = Sha256::new();
    h2.update(b"FF_SEED_X31\0");
    h2.update(seed);
    x.copy_from_slice(&h2.finalize());
    let ed_pk = ed25519_dalek::SigningKey::from_bytes(&ed).verifying_key().to_bytes();
    let x_pk = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*x)).to_bytes();
    let id = PublicIdentity {
        pk_fp: protocol::fingerprint(&ed_pk, &x_pk),
        ed25519_pk: URL_SAFE_NO_PAD.encode(ed_pk),
        x25519_pk: URL_SAFE_NO_PAD.encode(x_pk),
        nickname: nickname.to_owned(),
    };
    (id, ed, x)
}

fn encode_mnemonic(seed: &[u8; 16]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"FF_MNEM31\0");
    h.update(seed);
    let sum = h.finalize();
    let mut buf = [0u8; 18];
    buf[..16].copy_from_slice(seed);
    buf[16..].copy_from_slice(&sum[..2]);
    let words: Vec<String> = buf.iter().map(|&b| format!("{}{}", WORDS_HI[(b >> 4) as usize], WORDS_LO[(b & 15) as usize])).collect();
    words.join(" ")
}

fn decode_mnemonic(input: &str) -> Result<zeroize::Zeroizing<[u8; 16]>> {
    use sha2::{Digest, Sha256};
    let chars: Vec<char> = input
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_ascii_digit() && !"·、,，.。-:：;；".contains(*c))
        .collect();
    if chars.len() != 36 {
        return Err(NodeError::Invalid("助记词须为 18 个双字中文词".into()));
    }
    let mut buf = zeroize::Zeroizing::new([0u8; 18]);
    for (idx, pair) in chars.chunks_exact(2).enumerate() {
        let mut s_hi = [0u8; 4];
        let mut s_lo = [0u8; 4];
        let hi_str = pair[0].encode_utf8(&mut s_hi);
        let lo_str = pair[1].encode_utf8(&mut s_lo);
        let hi = WORDS_HI.iter().position(|&w| w == hi_str).ok_or_else(|| NodeError::Invalid("助记词包含无效汉字".into()))?;
        let lo = WORDS_LO.iter().position(|&w| w == lo_str).ok_or_else(|| NodeError::Invalid("助记词包含无效汉字".into()))?;
        buf[idx] = ((hi as u8) << 4) | (lo as u8);
    }
    let mut h = Sha256::new();
    h.update(b"FF_MNEM31\0");
    h.update(&buf[..16]);
    if h.finalize()[..2] != buf[16..18] {
        return Err(NodeError::Invalid("助记词校验失败，请核对字序".into()));
    }
    let mut seed = zeroize::Zeroizing::new([0u8; 16]);
    seed.copy_from_slice(&buf[..16]);
    Ok(seed)
}

impl Node {
    fn check_identity_available(&self, session: &Session, pk_fp: &str) -> Result<()> {
        let existing: Option<String> = self
            .db
            .query_row("SELECT account_id FROM identities WHERE pk_fp=?1", [pk_fp], |r| r.get(0))
            .optional()?;
        if let Some(owner) = existing {
            if owner == session.account_id {
                return Err(NodeError::Invalid("该身份已在当前账号中，无需重复恢复".into()));
            }
            return Err(NodeError::Invalid("该身份已绑定在本机的其他本地账号中".into()));
        }
        Ok(())
    }

    pub fn create_identity_with_seed(&self, session: &Session, nickname: &str) -> Result<PublicIdentity> {
        let trimmed = nickname.trim();
        if trimmed.is_empty() {
            return Err(NodeError::Invalid("请输入身份昵称".into()));
        }
        let mut seed = zeroize::Zeroizing::new([0u8; 16]);
        AeadRng.fill_bytes(&mut *seed);
        let (id, ed, x) = derive_from_seed(&seed, trimmed);
        self.add_identity(session, &id, &ed, &x)?;
        let enc_seed = session.encrypt(&*seed)?;
        self.db.execute(
            "INSERT OR REPLACE INTO identity_backups(account_id,pk_fp,encrypted_seed,backed_up) VALUES(?1,?2,?3,0)",
            params![session.account_id, id.pk_fp, enc_seed],
        )?;
        Ok(id)
    }

    pub fn export_identity_mnemonic(&self, session: &Session, fp: &str) -> Result<Option<String>> {
        let row: Option<Option<Vec<u8>>> = self
            .db
            .query_row(
                "SELECT b.encrypted_seed FROM identities i LEFT JOIN identity_backups b ON b.account_id=i.account_id AND b.pk_fp=i.pk_fp WHERE i.account_id=?1 AND i.pk_fp=?2",
                params![session.account_id, fp],
                |r| r.get(0),
            )
            .optional()?;
        let Some(maybe_seed) = row else {
            return Err(NodeError::Authentication);
        };
        let Some(enc) = maybe_seed else {
            return Ok(None);
        };
        let plain = zeroize::Zeroizing::new(session.decrypt(&enc)?);
        let seed: [u8; 16] = plain.as_slice().try_into().map_err(|_| NodeError::Crypto)?;
        Ok(Some(encode_mnemonic(&seed)))
    }

    pub fn mark_identity_backed_up(&self, session: &Session, fp: &str) -> Result<()> {
        let owns: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM identities WHERE account_id=?1 AND pk_fp=?2)",
            params![session.account_id, fp],
            |r| r.get(0),
        )?;
        if !owns {
            return Err(NodeError::Authentication);
        }
        self.db.execute(
            "INSERT INTO identity_backups(account_id,pk_fp,encrypted_seed,backed_up) VALUES(?1,?2,NULL,1) ON CONFLICT(account_id,pk_fp) DO UPDATE SET backed_up=1",
            params![session.account_id, fp],
        )?;
        Ok(())
    }

    pub fn export_identity_ffkey(&self, session: &Session, fp: &str, passphrase: &str) -> Result<String> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        if passphrase.chars().count() < 12 {
            return Err(NodeError::Invalid(
                "备份口令至少需要 12 个字符（推荐使用 18 词中文助记词纸面备份）".into(),
            ));
        }
        let mut unique = std::collections::HashSet::new();
        for ch in passphrase.chars() {
            unique.insert(ch);
        }
        if unique.len() < 2 {
            return Err(NodeError::Invalid("备份口令过于简单，不能全部使用相同字符".into()));
        }
        let (pub_raw, enc_sk): (Vec<u8>, Vec<u8>) = self
            .db
            .query_row(
                "SELECT public_json,encrypted_secret FROM identities WHERE account_id=?1 AND pk_fp=?2",
                params![session.account_id, fp],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(NodeError::Authentication)?;
        let pub_id: PublicIdentity = serde_json::from_slice(&pub_raw)?;
        let secret = zeroize::Zeroizing::new(session.decrypt(&enc_sk)?);
        let mut salt = [0u8; 16];
        AeadRng.fill_bytes(&mut salt);
        let wrapping = zeroize::Zeroizing::new(account_password_key(
            passphrase,
            &salt,
            Some((STRONG_ARGON2_M_KIB, STRONG_ARGON2_T, STRONG_ARGON2_P)),
        )?);
        let sealed = seal(&wrapping, &secret)?;
        let backup = FfKeyBackup {
            v: 31,
            nickname: pub_id.nickname,
            pk_fp: pub_id.pk_fp,
            kdf_salt: URL_SAFE_NO_PAD.encode(salt),
            kdf: Some(FfKeyKdf {
                alg: "argon2id".into(),
                m_cost: STRONG_ARGON2_M_KIB,
                t_cost: STRONG_ARGON2_T,
                p_cost: STRONG_ARGON2_P,
            }),
            nonce: URL_SAFE_NO_PAD.encode(&sealed[..24]),
            ct: URL_SAFE_NO_PAD.encode(&sealed[24..]),
        };
        Ok(format!("FFKEY31://{}", URL_SAFE_NO_PAD.encode(serde_json::to_vec(&backup)?)))
    }

    pub fn restore_identity_from_mnemonic(&self, session: &Session, nickname: &str, words: &str, now: u64) -> Result<PublicIdentity> {
        let trimmed = nickname.trim();
        if trimmed.is_empty() {
            return Err(NodeError::Invalid("请输入恢复后的身份昵称".into()));
        }
        let seed = decode_mnemonic(words)?;
        let (id, ed, x) = derive_from_seed(&seed, trimmed);
        self.check_identity_available(session, &id.pk_fp)?;
        self.add_identity(session, &id, &ed, &x)?;
        let enc_seed = session.encrypt(&*seed)?;
        self.db.execute(
            "INSERT OR REPLACE INTO identity_backups(account_id,pk_fp,encrypted_seed,backed_up) VALUES(?1,?2,?3,1)",
            params![session.account_id, id.pk_fp, enc_seed],
        )?;
        if let Err(e) = self.process_unlocked(session, now) {
            let _ = self.save_report(session, now, &format!("恢复身份后处理待收队列出现局部异常：{e}"));
        }
        Ok(id)
    }

    pub fn restore_identity_from_ffkey(&self, session: &Session, payload: &str, passphrase: &str, nickname_override: Option<&str>, now: u64) -> Result<PublicIdentity> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        let raw = payload.trim().strip_prefix("FFKEY31://").ok_or_else(|| NodeError::Invalid("备份格式无效（需以 FFKEY31:// 开头）".into()))?;
        let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| NodeError::Invalid("备份编码无效".into()))?;
        let backup: FfKeyBackup = serde_json::from_slice(&bytes).map_err(|_| NodeError::Invalid("备份内容无效".into()))?;
        if backup.v != 31 {
            return Err(NodeError::Invalid("不支持的备份版本".into()));
        }
        let salt = URL_SAFE_NO_PAD.decode(&backup.kdf_salt).map_err(|_| NodeError::Invalid("盐值无效".into()))?;
        let nonce = URL_SAFE_NO_PAD.decode(&backup.nonce).map_err(|_| NodeError::Invalid("Nonce 无效".into()))?;
        let ct = URL_SAFE_NO_PAD.decode(&backup.ct).map_err(|_| NodeError::Invalid("密文无效".into()))?;
        if salt.len() != 16 || nonce.len() != 24 {
            return Err(NodeError::Invalid("备份参数长度错误".into()));
        }
        let kdf_params = match &backup.kdf {
            Some(k) => {
                if k.alg != "argon2id"
                    || !(8192..=524_288).contains(&k.m_cost)
                    || !(1..=16).contains(&k.t_cost)
                    || !(1..=8).contains(&k.p_cost)
                {
                    return Err(NodeError::Invalid("备份 KDF 参数不受支持或超出安全范围".into()));
                }
                Some((k.m_cost, k.t_cost, k.p_cost))
            }
            None => None,
        };
        let mut sealed = nonce;
        sealed.extend(ct);
        let wrapping = zeroize::Zeroizing::new(account_password_key(passphrase, &salt, kdf_params)?);
        let plain = zeroize::Zeroizing::new(unseal(&wrapping, &sealed).map_err(|_| NodeError::Invalid("备份口令错误或文件已损坏".into()))?);
        if plain.len() != 64 {
            return Err(NodeError::Crypto);
        }
        let ed: [u8; 32] = plain[..32].try_into().unwrap();
        let x: [u8; 32] = plain[32..].try_into().unwrap();
        let ed_pk = ed25519_dalek::SigningKey::from_bytes(&ed).verifying_key().to_bytes();
        let x_pk = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(x)).to_bytes();
        let pk_fp = protocol::fingerprint(&ed_pk, &x_pk);
        if pk_fp != backup.pk_fp {
            return Err(NodeError::Invalid("恢复密钥指纹不匹配".into()));
        }
        let nickname = nickname_override.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&backup.nickname);
        let id = PublicIdentity {
            pk_fp,
            ed25519_pk: URL_SAFE_NO_PAD.encode(ed_pk),
            x25519_pk: URL_SAFE_NO_PAD.encode(x_pk),
            nickname: nickname.to_owned(),
        };
        self.check_identity_available(session, &id.pk_fp)?;
        self.add_identity(session, &id, &ed, &x)?;
        self.db.execute(
            "INSERT OR REPLACE INTO identity_backups(account_id,pk_fp,encrypted_seed,backed_up) VALUES(?1,?2,NULL,1)",
            params![session.account_id, id.pk_fp],
        )?;
        if let Err(e) = self.process_unlocked(session, now) {
            let _ = self.save_report(session, now, &format!("恢复身份后处理待收队列出现局部异常：{e}"));
        }
        Ok(id)
    }
}
