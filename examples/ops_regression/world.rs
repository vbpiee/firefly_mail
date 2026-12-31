//! 模拟世界：骨干节点 / 萤火节点（各自独立 SQLite 数据库、多账号多身份）、骨干 U 盘 / 萤火 U 盘
//! （独立目录或真实磁盘镜像），以及与桌面端 `usb_sync` 命令逐步对齐的同步流程。

use crate::profile::*;
use crate::realfs;
use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::SigningKey;
use firefly_mail::{
    media::{self, Snapshot, UsbConfig},
    node::{AdmissionPolicy, Node, Session, SyncSummary},
    protocol::{self, PublicIdentity},
};
use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

pub const PASSWORD: &str = "OpsRegression#2027!";
pub const EPOCH_2000: u64 = 946_684_800;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Core,
    Firefly,
}

pub struct Account {
    pub account_id: String,
    pub username: String,
    pub node: usize,
    pub session: Option<Session>,
    pub identities: Vec<usize>,
    pub operator: bool,
    pub sybil: bool,
    pub logins: Vec<u64>,
}

pub struct IdentityRec {
    pub card: PublicIdentity,
    pub sk: [u8; 32],
    pub account: usize,
    pub node: usize,
    pub region: usize,
    pub mnemonic: Option<String>,
    pub sybil: bool,
    pub intra: Vec<usize>,
    pub cross: Vec<usize>,
}

pub struct NodeCtx {
    pub name: String,
    pub kind: NodeKind,
    pub region: usize,
    pub db_path: PathBuf,
    pub node: Option<Node>,
    pub accounts: Vec<usize>,
    pub operator: usize,
    pub down_until: u64,
    pub destroyed: bool,
    pub epoch: u32,
    pub clock: Vec<(u64, u64, ClockMode)>,
    pub seen_inbox: i64,
    pub seen_evidence: i64,
}

impl NodeCtx {
    pub fn up(&self, now: u64) -> bool {
        self.node.is_some() && !self.destroyed && now >= self.down_until
    }
    /// 该节点电脑自身看到的「本机时间」。
    pub fn local_now(&self, sim: u64) -> u64 {
        for (start, end, mode) in &self.clock {
            if sim >= *start && sim < *end {
                return match mode {
                    ClockMode::Reset2000 => EPOCH_2000 + (sim - start),
                    ClockMode::Ahead(d) => sim + d,
                };
            }
        }
        sim
    }
    pub fn clock_skewed(&self, sim: u64) -> bool {
        self.local_now(sim) != sim
    }
    pub fn node(&self) -> Result<&Node> {
        self.node.as_ref().ok_or_else(|| anyhow!("{} 不可用", self.name))
    }
    pub fn obs(&self) -> Result<Connection> {
        Ok(Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?)
    }
}

pub struct DriveCtx {
    pub label: String,
    pub core: bool,
    pub root: PathBuf,
    pub uuid: String,
    pub active: bool,
    pub bricked: bool,
    /// 端点：萤火 U 盘 a=家庭节点 b=骨干节点；骨干 U 盘 a/b=两端骨干节点。
    pub a: usize,
    pub b: usize,
    pub image: Option<realfs::Image>,
    pub syncs: u64,
    pub last_sync_ms: f64,
    pub last_sync_at: u64,
    pub fs_name: String,
}

pub struct Household {
    pub node: usize,
    pub region: usize,
    pub home_core: usize,
    pub alt_core: Option<usize>,
}

pub struct World {
    pub p: Profile,
    pub seed: u64,
    pub root: PathBuf,
    pub nodes: Vec<NodeCtx>,
    pub accounts: Vec<Account>,
    pub ids: Vec<IdentityRec>,
    pub fp_index: HashMap<String, usize>,
    pub drives: Vec<DriveCtx>,
    pub households: Vec<Household>,
    pub core_nodes: Vec<usize>,
    pub rng: StdRng,
    pub realfs: bool,
    pub img_mib: (u64, u64),
    pub setup_notes: Vec<String>,
}

pub struct SyncOutcome {
    pub summary: SyncSummary,
    pub clicks: u32,
    pub wall_ms: f64,
}

/// 与 `desktop/src-tauri/src/main.rs::usb_sync` 完全一致的调用序列：
/// recover_meta → check_volume_access → remember_volume_meta → scan_next_batch（直到完成，
/// 相当于用户反复点击「继续同步」）→ sync_volume_with_progress。
pub fn desktop_sync(node: &Node, session: &Session, root: &Path, now: u64) -> Result<SyncOutcome> {
    let t = Instant::now();
    let meta = media::recover_meta(root)?;
    node.check_volume_access(session, &meta.config)?;
    node.remember_volume_meta(&meta.commit, &meta.config, &meta.config_bytes)?;
    let mut clicks = 1u32;
    while !node.scan_next_batch(root, &meta.commit)? {
        clicks += 1;
        if clicks > 100_000 {
            bail!("scan_next_batch 不收敛");
        }
    }
    let summary = node.sync_volume_with_progress(session, root, now, |_, _| {})?;
    Ok(SyncOutcome { summary, clicks, wall_ms: t.elapsed().as_secs_f64() * 1000.0 })
}

pub fn policy_for(p: &Profile, base: AdmissionPolicy) -> AdmissionPolicy {
    let mut pol = base;
    if let Some(b) = p.usb_budget {
        pol.usb_payload_bytes = b;
    }
    if let Some(b) = p.core_budget {
        pol.core_usb_payload_bytes = b;
    }
    if p.policy == PolicyMode::Tuned {
        pol.direct_limit = 400;
        pol.public_limit = 20;
        pol.cold_limit = 80;
        pol.batch_global_limit = 2_000;
        pol.untrusted_total_limit = 20_000;
    }
    pol
}

impl World {
    pub fn build(p: Profile, seed: u64, root: PathBuf, realfs: bool, img_mib: (u64, u64)) -> Result<Self> {
        let mut w = World {
            p,
            seed,
            root,
            nodes: vec![],
            accounts: vec![],
            ids: vec![],
            fp_index: HashMap::new(),
            drives: vec![],
            households: vec![],
            core_nodes: vec![],
            rng: StdRng::seed_from_u64(seed),
            realfs,
            img_mib,
            setup_notes: vec![],
        };
        fs::create_dir_all(w.root.join("nodes"))?;
        fs::create_dir_all(w.root.join("usb"))?;
        // 1. 骨干节点
        for c in 0..w.p.cores {
            let n = w.add_node(&format!("C{c}"), NodeKind::Core, c)?;
            w.core_nodes.push(n);
            let op = w.add_account(n, &format!("c{c}_admin"), true, false)?;
            w.add_identity(op, &format!("骨干{c}站长"))?;
            for r in 0..w.p.core_residents {
                let a = w.add_account(n, &format!("c{c}_res{r}"), false, false)?;
                w.add_identity(a, &format!("骨干{c}驻站{r}"))?;
            }
            let node = w.nodes[n].node()?;
            let s = w.accounts[op].session.as_ref().unwrap();
            node.set_node_role(s, "CORE_NODE")?;
        }
        // 2. 萤火家庭
        let mut h = 0usize;
        for region in 0..w.p.cores {
            for k in 0..w.p.households_per_core {
                let n = w.add_node(&format!("F{h}"), NodeKind::Firefly, region)?;
                let members = w.rng.gen_range(w.p.members.0..=w.p.members.1);
                for m in 0..members {
                    let a = w.add_account(n, &format!("f{h}_m{m}"), m == 0, false)?;
                    w.add_identity(a, &format!("家庭{h}成员{m}"))?;
                    if m == 0 && w.rng.gen_bool(0.3) {
                        w.add_identity(a, &format!("家庭{h}成员{m}·工作"))?;
                    }
                }
                let alt = (k < w.p.dual_homed_per_core && w.p.cores > 1).then(|| w.core_nodes[(region + 1) % w.p.cores]);
                w.households.push(Household { node: n, region, home_core: w.core_nodes[region], alt_core: alt });
                h += 1;
            }
        }
        // 女巫攻击账号（实际出现在家庭节点上，故障触发前不发信）
        let sybils: Vec<(usize, usize)> = w
            .p
            .faults
            .iter()
            .filter_map(|f| match f {
                Fault::Sybil { household, identities, .. } => Some((*household, *identities)),
                _ => None,
            })
            .collect();
        for (hh, count) in sybils {
            let n = w.households[hh].node;
            let a = w.add_account(n, &format!("f{hh}_sybil"), false, true)?;
            for i in 0..count {
                w.add_identity(a, &format!("陌生{i}"))?;
            }
        }
        // 3. 准入策略
        for n in 0..w.nodes.len() {
            let ctx = &w.nodes[n];
            let node = ctx.node()?;
            let s = w.accounts[ctx.operator].session.as_ref().unwrap();
            let pol = policy_for(&w.p, node.admin_policy(s)?);
            node.save_policy(s, &pol)?;
        }
        // 4. 通讯录：同户成员、同区域与跨区域常用联系人
        w.build_contacts()?;
        // 5. 时钟异常窗口（静态已知，用于预计算信头 created_at）
        for f in w.p.faults.clone() {
            if let Fault::Clock { household, day, hours, mode } = f {
                let n = w.households[household].node;
                let start = T0 + (day * DAY as f64) as u64;
                w.nodes[n].clock.push((start, start + hours * HOUR, mode));
            }
        }
        // 6. U 盘
        for hh in 0..w.households.len() {
            let home = w.households[hh].node;
            let core = w.households[hh].home_core;
            w.create_firefly_drive(&format!("F{hh}a"), home, core)?;
            if let Some(alt) = w.households[hh].alt_core {
                w.create_firefly_drive(&format!("F{hh}b"), home, alt)?;
            }
        }
        for (a, b, count) in w.p.core_links.clone() {
            for k in 1..=count {
                w.create_core_drive(&format!("B{a}{b}-{k}"), w.core_nodes[a], w.core_nodes[b])?;
            }
        }
        Ok(w)
    }

    fn add_node(&mut self, name: &str, kind: NodeKind, region: usize) -> Result<usize> {
        let db_path = self.root.join("nodes").join(format!("{name}.sqlite"));
        let node = Node::open(&db_path)?;
        self.nodes.push(NodeCtx {
            name: name.into(),
            kind,
            region,
            db_path,
            node: Some(node),
            accounts: vec![],
            operator: usize::MAX,
            down_until: 0,
            destroyed: false,
            epoch: 0,
            clock: vec![],
            seen_inbox: 0,
            seen_evidence: 0,
        });
        Ok(self.nodes.len() - 1)
    }

    fn add_account(&mut self, n: usize, username: &str, operator: bool, sybil: bool) -> Result<usize> {
        let account_id = format!("acct_{username}");
        let session = self.nodes[n].node()?.create_account(&account_id, username, PASSWORD)?;
        self.accounts.push(Account {
            account_id,
            username: username.into(),
            node: n,
            session: Some(session),
            identities: vec![],
            operator,
            sybil,
            logins: vec![],
        });
        let a = self.accounts.len() - 1;
        self.nodes[n].accounts.push(a);
        if operator {
            self.nodes[n].operator = a;
        }
        Ok(a)
    }

    fn add_identity(&mut self, a: usize, nickname: &str) -> Result<usize> {
        let n = self.accounts[a].node;
        let node = self.nodes[n].node()?;
        let s = self.accounts[a].session.as_ref().unwrap();
        let card = node.create_identity_with_seed(s, nickname)?;
        let mut secret = node.identity_secret(s, &card.pk_fp)?;
        let sk: [u8; 32] = secret[..32].try_into().unwrap();
        secret.iter_mut().for_each(|b| *b = 0);
        let mnemonic = node.export_identity_mnemonic(s, &card.pk_fp)?;
        let idx = self.ids.len();
        self.fp_index.insert(card.pk_fp.clone(), idx);
        let sybil = self.accounts[a].sybil;
        self.ids.push(IdentityRec {
            card,
            sk,
            account: a,
            node: n,
            region: self.nodes[n].region,
            mnemonic,
            sybil,
            intra: vec![],
            cross: vec![],
        });
        self.accounts[a].identities.push(idx);
        Ok(idx)
    }

    fn build_contacts(&mut self) -> Result<()> {
        let legit: Vec<usize> = (0..self.ids.len()).filter(|&i| !self.ids[i].sybil).collect();
        for &i in &legit {
            let region = self.ids[i].region;
            let mut intra: Vec<usize> = legit.iter().copied().filter(|&j| j != i && self.ids[j].region == region).collect();
            let mut cross: Vec<usize> = legit.iter().copied().filter(|&j| self.ids[j].region != region).collect();
            intra.shuffle(&mut self.rng);
            cross.shuffle(&mut self.rng);
            // 同户成员永远在通讯录中
            let node = self.ids[i].node;
            let mut keep_intra: Vec<usize> = intra.iter().copied().filter(|&j| self.ids[j].node == node).collect();
            keep_intra.extend(intra.iter().copied().filter(|&j| self.ids[j].node != node).take(6));
            keep_intra.dedup();
            cross.truncate(5);
            self.ids[i].intra = keep_intra;
            self.ids[i].cross = cross;
        }
        for &i in &legit {
            let a = self.ids[i].account;
            let n = self.ids[i].node;
            let contacts: Vec<usize> = self.ids[i].intra.iter().chain(self.ids[i].cross.iter()).copied().collect();
            for j in contacts {
                if self.ids[j].account == a {
                    continue;
                }
                let same_house = self.ids[j].node == n;
                let verified = same_house || self.rng.gen_bool(self.p.verify_prob);
                let node = self.nodes[n].node()?;
                let s = self.accounts[a].session.as_ref().unwrap();
                let _ = node.import_identity(&self.ids[j].card);
                node.save_contact(s, &self.ids[j].card, &self.ids[j].card.nickname, verified)?;
            }
        }
        // 女巫节点也需要知道目标用户的公钥名片（仅 import_identity，不标为已核验联系人）
        for &a in &self.accounts.iter().enumerate().filter(|(_, acc)| acc.sybil).map(|(idx, _)| idx).collect::<Vec<_>>() {
            let n = self.accounts[a].node;
            let node = self.nodes[n].node()?;
            for &j in &legit {
                let _ = node.import_identity(&self.ids[j].card);
            }
        }
        Ok(())
    }

    fn drive_root(&mut self, label: &str, core: bool, idx: usize) -> Result<(PathBuf, Option<realfs::Image>, String)> {
        if self.realfs {
            let fs_kind = if core || idx % 2 == 1 { "ExFAT" } else { "MS-DOS FAT32" };
            let mib = if core { self.img_mib.1 } else { self.img_mib.0 };
            let img = realfs::Image::create(&self.root.join("usb"), label, mib, fs_kind)?;
            let parent = img.mount.clone();
            let fs_name = media::detect_filesystem_type(&parent).unwrap_or_else(|| fs_kind.into());
            Ok((parent.join("Firefly_USB_Root"), Some(img), fs_name))
        } else {
            let parent = self.root.join("usb").join(label);
            fs::create_dir_all(&parent)?;
            let fs_name = media::detect_filesystem_type(&parent).unwrap_or_else(|| "host".into());
            Ok((parent.join("Firefly_USB_Root"), None, fs_name))
        }
    }

    pub fn create_firefly_drive(&mut self, label: &str, home: usize, core: usize) -> Result<usize> {
        let owner = self.nodes[home].operator;
        let members: Vec<String> = self.nodes[home]
            .accounts
            .iter()
            .filter(|&&a| !self.accounts[a].sybil)
            .flat_map(|&a| self.accounts[a].identities.iter().map(|&i| self.ids[i].card.pk_fp.clone()))
            .collect();
        self.create_firefly_drive_with(label, home, core, owner, members)
    }

    /// 由指定归属账号创建并绑定萤火 U 盘（女巫攻击者用自建 U 盘携带陌生身份邮件）。
    pub fn create_firefly_drive_with(&mut self, label: &str, home: usize, core: usize, owner: usize, mut members: Vec<String>) -> Result<usize> {
        members.sort();
        let key = SigningKey::from_bytes(&self.rng.gen::<[u8; 32]>());
        let cfg = UsbConfig::signed(&key, "FIREFLY_NODE", 1, members.clone())?;
        let bytes = protocol::jcs(&cfg)?;
        let idx = self.drives.len();
        let (root, image, fs_name) = self.drive_root(label, false, idx)?;
        fs::create_dir_all(&root)?;
        media::publish(&root, None, Some(&bytes), &Snapshot::default(), true, || true)?;
        {
            let node = self.nodes[home].node()?;
            let s = self.accounts[owner].session.as_ref().unwrap();
            node.register_owned_usb(s, &cfg.usb_uuid, key.as_bytes())?;
            // 同机其他成员签名授权代收发，归属账号再写入绑定名单（与桌面端 usb_delegate / usb_bind 一致）
            for &a in &self.nodes[home].accounts {
                if a == owner || self.accounts[a].sybil || self.accounts[owner].sybil {
                    continue;
                }
                let ms = self.accounts[a].session.as_ref().unwrap();
                for &i in &self.accounts[a].identities {
                    if let Err(e) = node.grant_usb_delegation(ms, &cfg.usb_uuid, &self.ids[i].card.pk_fp, T0) {
                        self.setup_notes.push(format!("{label} 委托授权失败: {e}"));
                    }
                }
            }
            if let Err(e) = node.set_usb_members(s, &cfg.usb_uuid, &members) {
                self.setup_notes.push(format!("{label} set_usb_members: {e}"));
            }
        }
        self.drives.push(DriveCtx {
            label: label.into(),
            core: false,
            root,
            uuid: cfg.usb_uuid,
            active: true,
            bricked: false,
            a: home,
            b: core,
            image,
            syncs: 0,
            last_sync_ms: 0.0,
            last_sync_at: 0,
            fs_name,
        });
        Ok(idx)
    }

    pub fn create_core_drive(&mut self, label: &str, a: usize, b: usize) -> Result<usize> {
        let key = SigningKey::from_bytes(&self.rng.gen::<[u8; 32]>());
        let cfg = UsbConfig::signed(&key, "CORE_NODE", 1, vec![])?;
        let bytes = protocol::jcs(&cfg)?;
        let idx = self.drives.len();
        let (root, image, fs_name) = self.drive_root(label, true, idx)?;
        if let Err(e) = media::validate_init_filesystem("CORE_NODE", Some(fs_name.as_str())) {
            self.setup_notes.push(format!("{label} 文件系统校验: {e}"));
        }
        fs::create_dir_all(&root)?;
        media::publish(&root, None, Some(&bytes), &Snapshot::default(), true, || true)?;
        {
            let op = self.nodes[a].operator;
            let node = self.nodes[a].node()?;
            node.register_owned_usb(self.accounts[op].session.as_ref().unwrap(), &cfg.usb_uuid, key.as_bytes())?;
        }
        for n in [a, b] {
            if let Some(node) = self.nodes[n].node.as_ref() {
                let op = self.nodes[n].operator;
                node.authorize_core(self.accounts[op].session.as_ref().unwrap(), &cfg.usb_uuid)?;
            }
        }
        self.drives.push(DriveCtx {
            label: label.into(),
            core: true,
            root,
            uuid: cfg.usb_uuid,
            active: true,
            bricked: false,
            a,
            b,
            image,
            syncs: 0,
            last_sync_ms: 0.0,
            last_sync_at: 0,
            fs_name,
        });
        Ok(idx)
    }

    pub fn drive_by_label(&self, label: &str) -> Option<usize> {
        self.drives.iter().position(|d| d.label == label && d.active)
    }

    /// 骨干节点电脑彻底损毁：关闭并删除数据库及 WAL。
    pub fn destroy_core(&mut self, n: usize) -> Result<()> {
        let ctx = &mut self.nodes[n];
        ctx.node = None;
        ctx.destroyed = true;
        for &a in &ctx.accounts {
            self.accounts[a].session = None;
        }
        for suffix in ["", "-wal", "-shm"] {
            let p = PathBuf::from(format!("{}{}", ctx.db_path.display(), suffix));
            let _ = fs::remove_file(p);
        }
        Ok(())
    }

    /// 以全新数据库重建骨干节点：站长与驻站用户重新注册账号并用 18 词助记词恢复身份，
    /// 站长重新设为骨干节点、恢复准入策略并逐一授权仍在服役的骨干 U 盘。
    pub fn rebuild_core(&mut self, n: usize, now: u64) -> Result<Vec<String>> {
        let mut notes = vec![];
        let node = Node::open(&self.nodes[n].db_path)?;
        let accounts = self.nodes[n].accounts.clone();
        // 先注册站长以确保其成为初始管理员
        let mut ordered = accounts.clone();
        ordered.sort_by_key(|&a| !self.accounts[a].operator);
        for a in ordered {
            let s = node.create_account(&self.accounts[a].account_id, &self.accounts[a].username, PASSWORD)?;
            for &i in &self.accounts[a].identities.clone() {
                let words = self.ids[i].mnemonic.clone().ok_or_else(|| anyhow!("缺少助记词"))?;
                let restored = node
                    .restore_identity_from_mnemonic(&s, &self.ids[i].card.nickname, &words, now)
                    .with_context(|| format!("恢复身份 {}", self.ids[i].card.nickname))?;
                if restored.pk_fp != self.ids[i].card.pk_fp {
                    notes.push(format!("身份 {} 助记词恢复后指纹不一致", self.ids[i].card.nickname));
                }
            }
            self.accounts[a].session = Some(s);
        }
        let op = self.nodes[n].operator;
        {
            let s = self.accounts[op].session.as_ref().unwrap();
            node.set_node_role(s, "CORE_NODE")?;
            let pol = policy_for(&self.p, node.admin_policy(s)?);
            node.save_policy(s, &pol)?;
            for d in &self.drives {
                if d.core && d.active && (d.a == n || d.b == n) {
                    node.authorize_core(s, &d.uuid)?;
                }
            }
        }
        let ctx = &mut self.nodes[n];
        ctx.node = Some(node);
        ctx.destroyed = false;
        ctx.epoch += 1;
        ctx.seen_inbox = 0;
        ctx.seen_evidence = 0;
        Ok(notes)
    }

    pub fn identity_label(&self, i: usize) -> String {
        format!("{}@{}", self.ids[i].card.nickname, self.nodes[self.ids[i].node].name)
    }
}

/// 黑盒读取 U 盘介质（只解析 ffusb/3.1 文件格式，不调用被测库），用于独立核对回收与空间。
#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct DriveInspect {
    pub generation: u64,
    pub carry: usize,
    pub evidence: usize,
    pub receipts: usize,
    pub payload_files: usize,
    pub payload_bytes: u64,
    pub gen_dirs: usize,
    pub orphan_dirs: usize,
    pub orphan_bytes: u64,
    pub total_bytes: u64,
    pub max_expiry: u64,
    pub carry_ids: Vec<String>,
    pub expired_rows_at: Vec<(String, u64)>,
}

fn dir_bytes(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            match fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() => total += dir_bytes(&path),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

pub fn inspect_drive(root: &Path) -> Result<DriveInspect> {
    let mut out = DriveInspect::default();
    let commit: serde_json::Value = serde_json::from_slice(&fs::read(root.join("COMMIT.json"))?)?;
    out.generation = commit["generation"].as_u64().unwrap_or(0);
    let gen = root.join(format!("gen_{:06}", out.generation));
    if let Ok(text) = fs::read_to_string(gen.join("meta/index.jsonl")) {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let v: serde_json::Value = serde_json::from_str(line)?;
            match v["role"].as_str() {
                Some("CARRY") => {
                    out.carry += 1;
                    out.carry_ids.push(v["header"]["mail_id"].as_str().unwrap_or("").to_string());
                }
                Some("EVIDENCE") => out.evidence += 1,
                _ => {}
            }
            let exp = v["header"]["expires_at"].as_u64().unwrap_or(0);
            out.max_expiry = out.max_expiry.max(exp);
            out.expired_rows_at.push((v["header"]["mail_id"].as_str().unwrap_or("").to_string(), exp));
        }
    }
    if let Ok(text) = fs::read_to_string(gen.join("meta/receipts.jsonl")) {
        out.receipts = text.lines().filter(|l| !l.trim().is_empty()).count();
    }
    if let Ok(rd) = fs::read_dir(gen.join("payloads")) {
        for shard in rd.flatten() {
            if let Ok(files) = fs::read_dir(shard.path()) {
                for f in files.flatten() {
                    if let Ok(m) = f.metadata() {
                        if m.is_file() {
                            out.payload_files += 1;
                            out.payload_bytes += m.len();
                        }
                    }
                }
            }
        }
    }
    for e in fs::read_dir(root)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("gen_") {
            out.gen_dirs += 1;
        } else if name.starts_with(".orphan-") {
            out.orphan_dirs += 1;
            out.orphan_bytes += if e.path().is_dir() { dir_bytes(&e.path()) } else { e.metadata().map(|m| m.len()).unwrap_or(0) };
        }
    }
    out.total_bytes = dir_bytes(root);
    Ok(out)
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct RelayInspect {
    pub rows: u64,
    pub active_payload: u64,
    pub completed: u64,
    pub payload_bytes: u64,
    pub untrusted_active: u64,
    pub wait_unlock: u64,
    pub undecryptable: u64,
    pub sign_failed: u64,
    pub db_bytes: u64,
}

pub fn inspect_relay(ctx: &NodeCtx, now: u64) -> Result<RelayInspect> {
    let c = ctx.obs()?;
    let mut r = RelayInspect::default();
    c.query_row(
        "SELECT count(*), COALESCE(sum(completed=0 AND payload IS NOT NULL),0), COALESCE(sum(completed),0), COALESCE(sum(length(payload)),0) FROM relay",
        [],
        |row| {
            r.rows = row.get(0)?;
            r.active_payload = row.get(1)?;
            r.completed = row.get(2)?;
            r.payload_bytes = row.get(3)?;
            Ok(())
        },
    )?;
    r.untrusted_active = c.query_row(
        "SELECT count(*) FROM relay WHERE completed=0 AND expires_at>=?1
         AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT pk_fp FROM identities WHERE active=1)
         AND json_extract(CAST(header AS TEXT),'$.sender_fp') NOT IN (SELECT fp FROM desktop_contacts WHERE verified=1)",
        [now.saturating_sub(protocol::EXPIRY_GRACE_SECS)],
        |row| row.get(0),
    )?;
    let mut st = c.prepare("SELECT state, count(*) FROM local_delivery GROUP BY state")?;
    let rows = st.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?)))?;
    for row in rows {
        let (s, n) = row?;
        match s.as_str() {
            "WAIT_UNLOCK" => r.wait_unlock = n,
            "UNDECRYPTABLE" => r.undecryptable = n,
            "SIGN_FAILED" => r.sign_failed = n,
            _ => {}
        }
    }
    r.db_bytes = ["", "-wal"]
        .iter()
        .map(|s| fs::metadata(format!("{}{}", ctx.db_path.display(), s)).map(|m| m.len()).unwrap_or(0))
        .sum();
    Ok(r)
}

pub fn parse_rejections(s: &str, into: &mut BTreeMap<String, u64>) {
    for part in s.split(" · ") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((reason, n)) = part.rsplit_once(' ') {
            if let Ok(n) = n.parse::<u64>() {
                *into.entry(reason.to_string()).or_default() += n;
            }
        }
    }
}
