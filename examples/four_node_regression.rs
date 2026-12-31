//! 四节点多跳离线离散事件回归测试（A/B 萤火节点 + C/D 骨干节点 + 甲/乙/丙/丁四 U 盘）。
//!
//! 框架条件与验收覆盖：
//! - 拓扑：Node-A(萤火) <--萤火 U 盘甲(2h,2往返/日)--> Node-C(骨干) <--骨干 U 盘丙/丁(12h,到端即互发)--> Node-D(骨干) <--萤火 U 盘乙(2h,3往返/日)--> Node-B(萤火)
//! - 场景一（D00..D05）：单跳/两跳/三跳/多收件人/公共邮件送达签收、全员签收后双节点+U盘 payload 回收、部分签收防误删、3天 TTL + 12h 超期自动清理。
//! - 场景二（D05..D16）：U盘甲/乙/丙途中丢失与 `COMMIT.json` 损毁只读回退，更换新盘甲2/乙2/丙2（含未授权骨干 U 盘拦截）、单骨干降级与全周期 7 天超期归零验证。
//! - 场景三（D16+，检查点 5）：骨干 U 盘超容量防饥饿轮询装盘验证——双骨干 U 盘无回执分批汇齐 + 单骨干 U 盘丢失后连续多趟轮询补发。
//!
//! 离线运行命令：
//!   CARGO_HOME="$PWD/.tools/rc-cargo" PATH="$HOME/.cargo/bin:$PATH" \
//!     cargo run --example four_node_regression --locked --offline --release

use anyhow::{anyhow, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::SigningKey;
use firefly_mail::{
    media::{self, Snapshot, UsbConfig},
    node::{Node, Session},
    protocol::{self, Attachment, Body, Header, PublicIdentity},
};
use rusqlite::Connection;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use zeroize::Zeroize;

const HOUR: u64 = 3600;
const DAY: u64 = 86400;
const T0: u64 = 1_798_000_000; // Base timestamp well above 1_700_000_000

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NodeId {
    A,
    B,
    C,
    D,
}

impl NodeId {
    fn name(self) -> &'static str {
        match self {
            NodeId::A => "Node-A(萤火)",
            NodeId::B => "Node-B(萤火)",
            NodeId::C => "Node-C(骨干)",
            NodeId::D => "Node-D(骨干)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DriveId {
    Jia,
    Jia2,
    Yi,
    Yi2,
    Bing,
    Bing2,
    Ding,
}

impl DriveId {
    fn name(self) -> &'static str {
        match self {
            DriveId::Jia => "萤火 U 盘甲",
            DriveId::Jia2 => "萤火 U 盘甲2(新)",
            DriveId::Yi => "萤火 U 盘乙",
            DriveId::Yi2 => "萤火 U 盘乙2(新)",
            DriveId::Bing => "骨干 U 盘丙",
            DriveId::Bing2 => "骨干 U 盘丙2(新)",
            DriveId::Ding => "骨干 U 盘丁",
        }
    }
}

struct NodeCtx {
    id: NodeId,
    db_path: PathBuf,
    node: Node,
    session: Session,
    identity: PublicIdentity,
}

impl NodeCtx {
    fn open(root: &Path, id: NodeId, username: &str, nickname: &str, core: bool) -> Result<Self> {
        let db_path = root.join(format!("{}.sqlite", username));
        let node = Node::open(&db_path)?;
        let session = node.create_account(username, nickname, "SimStrongPass#2026")?;
        if core {
            node.set_node_role(&session, "CORE_NODE")?;
        }
        let identity = node.create_identity_with_seed(&session, nickname)?;
        Ok(Self {
            id,
            db_path,
            node,
            session,
            identity,
        })
    }

    fn relay_summary(&self) -> Result<(usize, usize, usize, u64)> {
        let conn = Connection::open(&self.db_path)?;
        let mut stmt = conn.prepare(
            "SELECT completed, COALESCE(length(payload), 0) FROM relay",
        )?;
        let mut total = 0usize;
        let mut active_with_payload = 0usize;
        let mut completed_evidence = 0usize;
        let mut payload_bytes = 0u64;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u64>(1)?)))?;
        for r in rows {
            let (completed, bytes) = r?;
            total += 1;
            payload_bytes += bytes;
            if completed == 0 && bytes > 0 {
                active_with_payload += 1;
            } else if completed == 1 && bytes == 0 {
                completed_evidence += 1;
            }
        }
        Ok((total, active_with_payload, completed_evidence, payload_bytes))
    }

    fn has_relay_mail(&self, mail_id: &str) -> Result<(bool, bool, bool)> {
        let conn = Connection::open(&self.db_path)?;
        let mut stmt = conn.prepare(
            "SELECT completed, payload IS NOT NULL FROM relay WHERE mail_id=?1",
        )?;
        let mut rows = stmt.query([mail_id])?;
        if let Some(r) = rows.next()? {
            let completed: i64 = r.get(0)?;
            let has_payload: bool = r.get(1)?;
            Ok((true, completed == 1, has_payload))
        } else {
            Ok((false, false, false))
        }
    }

    fn archive_count(&self, origin: &str) -> Result<usize> {
        Ok(self.node.account_archives(&self.session, origin)?.len())
    }
}

struct DriveCtx {
    id: DriveId,
    usb_root: PathBuf,
    usb_uuid: String,
    active: bool,
}

impl DriveCtx {
    fn create(
        base: &Path,
        dir_name: &str,
        id: DriveId,
        key_seed: u8,
        usb_type: &str,
        bound: Vec<String>,
    ) -> Result<Self> {
        let usb_root = base.join(dir_name).join("Firefly_USB_Root");
        fs::create_dir_all(&usb_root)?;
        let key = SigningKey::from_bytes(&[key_seed; 32]);
        let cfg = UsbConfig::signed(&key, usb_type, 1, bound)?;
        let uuid = cfg.usb_uuid.clone();
        let cfg_bytes = protocol::jcs(&cfg)?;
        media::publish(&usb_root, None, Some(&cfg_bytes), &Snapshot::default(), true, || true)?;
        Ok(Self {
            id,
            usb_root,
            usb_uuid: uuid,
            active: true,
        })
    }

    fn inspect_disk(&self) -> Result<(u64, usize, usize, usize, usize, u64)> {
        let rec = media::recover(&self.usb_root)?;
        let carry = rec
            .snapshot
            .index
            .iter()
            .filter(|v| v.get("role").and_then(|r| r.as_str()) == Some("CARRY"))
            .count();
        let evidence = rec
            .snapshot
            .index
            .iter()
            .filter(|v| v.get("role").and_then(|r| r.as_str()) == Some("EVIDENCE"))
            .count();
        let payloads = rec.snapshot.payloads.len();
        let receipts = rec.snapshot.receipts.len();
        let gen_dir = self.usb_root.join(format!("gen_{:06}", rec.commit.generation));
        let payload_dir = gen_dir.join("payloads");
        let mut disk_bytes = 0u64;
        if payload_dir.is_dir() {
            for shard in fs::read_dir(&payload_dir)? {
                let shard = shard?;
                if shard.path().is_dir() {
                    for ent in fs::read_dir(shard.path())? {
                        let ent = ent?;
                        if ent.path().is_file() {
                            disk_bytes += ent.metadata()?.len();
                        }
                    }
                }
            }
        }
        Ok((rec.commit.generation, carry, evidence, payloads, receipts, disk_bytes))
    }

    fn mail_state(&self, mail_id: &str) -> Result<(Option<String>, bool)> {
        let rec = media::recover(&self.usb_root)?;
        let role = rec
            .snapshot
            .index
            .iter()
            .find(|v| v.get("header").and_then(|h| h.get("mail_id")).and_then(|m| m.as_str()) == Some(mail_id))
            .and_then(|v| v.get("role").and_then(|r| r.as_str()))
            .map(str::to_string);
        let gen_dir = self.usb_root.join(format!("gen_{:06}", rec.commit.generation));
        let disk_payload = gen_dir.join("payloads").join(&mail_id[..2]).join(format!("{mail_id}.ffm")).exists();
        let snap_payload = rec.snapshot.payloads.contains_key(mail_id);
        Ok((role, disk_payload || snap_payload))
    }
}

#[derive(Clone, Debug)]
struct TrackedMail {
    label: String,
    phase: &'static str,
    sender_node: NodeId,
    mail_id: String,
    header: Header,
    kind: &'static str,
    sent_at: u64,
    expected_recipients: Vec<(NodeId, String)>, // (node, fp)
    delivered_at: BTreeMap<NodeId, u64>,
    receipt_confirmed_at: BTreeMap<String, u64>,
    sender_saw_all_confirmed_at: Option<u64>,
    payload_reclaimed_nodes_at: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Action {
    SendBatch(u8),
    SyncDrive { drive: DriveId, at_node: NodeId, leg: &'static str },
    LoseDrive(DriveId),
    CommissionDrive(DriveId),
    Checkpoint(u8),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Event {
    time: u64,
    seq: u64,
    action: Action,
}

impl Ord for Event {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        Reverse((self.time, self.seq)).cmp(&Reverse((other.time, other.seq)))
    }
}

impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn fmt_t(t: u64) -> String {
    let dt = t.saturating_sub(T0);
    let d = dt / DAY;
    let rem = dt % DAY;
    let h = rem / HOUR;
    let m = (rem % HOUR) / 60;
    format!("D{:02} {:02}:{:02}", d, h, m)
}

fn sync_node_usb_detailed(
    node_ctx: &NodeCtx,
    drive: &DriveCtx,
    now: u64,
) -> Result<firefly_mail::node::SyncSummary> {
    let found = media::recover(&drive.usb_root)?;
    node_ctx.node.check_volume_access(&node_ctx.session, &found.config)?;
    node_ctx.node.remember_volume(&found)?;
    while !node_ctx.node.scan_next_batch(&drive.usb_root, &found.commit)? {}
    node_ctx
        .node
        .sync_volume_detailed(&node_ctx.session, &drive.usb_root, now)
}

fn sync_node_usb(node_ctx: &NodeCtx, drive: &DriveCtx, now: u64) -> Result<(u64, usize)> {
    let summary = sync_node_usb_detailed(node_ctx, drive, now)?;
    Ok((summary.generation, summary.received))
}

fn send_mail(
    nodes: &BTreeMap<NodeId, NodeCtx>,
    tracked: &mut Vec<TrackedMail>,
    label: &str,
    phase: &'static str,
    sender_node: NodeId,
    recipients: &[(Option<NodeId>, PublicIdentity)], // None node = offline ghost
    is_public: bool,
    ttl_days: u64,
    now: u64,
) -> Result<()> {
    send_mail_with_payload_bytes(
        nodes,
        tracked,
        label,
        phase,
        sender_node,
        recipients,
        is_public,
        ttl_days,
        now,
        24 * 1024,
    )
}

#[allow(clippy::too_many_arguments)]
fn send_mail_with_payload_bytes(
    nodes: &BTreeMap<NodeId, NodeCtx>,
    tracked: &mut Vec<TrackedMail>,
    label: &str,
    phase: &'static str,
    sender_node: NodeId,
    recipients: &[(Option<NodeId>, PublicIdentity)], // None node = offline ghost
    is_public: bool,
    ttl_days: u64,
    now: u64,
    target_raw_bytes: usize,
) -> Result<()> {
    let ctx = &nodes[&sender_node];
    let mut secret = ctx.node.identity_secret(&ctx.session, &ctx.identity.pk_fp)?;
    let sk = SigningKey::from_bytes(&secret[..32].try_into().unwrap());
    secret.zeroize();

    let header_line = format!("[{label}] payload verification data sent at {now}\n");
    let mut attach_text = String::with_capacity(target_raw_bytes + header_line.len());
    while attach_text.len() < target_raw_bytes {
        attach_text.push_str(&header_line);
    }
    attach_text.truncate(target_raw_bytes);
    let body = Body {
        subject: format!("[{label}] 跨节点测试邮件"),
        body_markdown: format!("正文验证 {label} · 发信时刻 {}", fmt_t(now)),
        reply_to_id: None,
        tags: vec![],
        attachments: vec![Attachment {
            filename: format!("{label}.txt"),
            mime_type: "text/plain".into(),
            size_bytes: attach_text.len() as u64,
            data_b64: URL_SAFE_NO_PAD.encode(attach_text.as_bytes()),
        }],
    };
    let expires_at = now + ttl_days * DAY;
    let pow_bits = ctx.node.outbound_pow_bits()?;
    let rec_cards: Vec<PublicIdentity> = if is_public {
        vec![]
    } else {
        recipients.iter().map(|(_, id)| id.clone()).collect()
    };
    let (header, payload) = protocol::create_mail_with_pow(
        &ctx.identity,
        &sk,
        &rec_cards,
        &body,
        now,
        expires_at,
        "NORMAL",
        pow_bits,
    )?;
    ctx.node.compose(&ctx.session, &header, &payload, &body, now)?;

    let expected_recipients = recipients
        .iter()
        .filter_map(|(opt_n, id)| opt_n.map(|n| (n, id.pk_fp.clone())))
        .collect();

    println!(
        "[{}] SEND  {:<18} {:<12} -> {:<18} TTL={}d size={:.1} KiB id={}",
        fmt_t(now),
        label,
        sender_node.name(),
        if is_public {
            "Public".to_string()
        } else {
            recipients
                .iter()
                .map(|(n, _)| n.map(|x| x.name()).unwrap_or("Ghost(离线)"))
                .collect::<Vec<_>>()
                .join("+")
        },
        ttl_days,
        payload.len() as f64 / 1024.0,
        &header.mail_id[..10]
    );

    tracked.push(TrackedMail {
        label: label.to_string(),
        phase,
        sender_node,
        mail_id: header.mail_id.clone(),
        header,
        kind: if is_public { "PUBLIC" } else { "DIRECT" },
        sent_at: now,
        expected_recipients,
        delivered_at: BTreeMap::new(),
        receipt_confirmed_at: BTreeMap::new(),
        sender_saw_all_confirmed_at: None,
        payload_reclaimed_nodes_at: None,
    });
    Ok(())
}

fn update_observations(
    nodes: &BTreeMap<NodeId, NodeCtx>,
    tracked: &mut [TrackedMail],
    now: u64,
) -> Result<()> {
    for tm in tracked.iter_mut() {
        if tm.kind == "PUBLIC" {
            for (&nid, ctx) in nodes {
                if nid == tm.sender_node {
                    continue;
                }
                if !tm.delivered_at.contains_key(&nid) {
                    let pubs = ctx.node.public_mail(now)?;
                    if pubs.iter().any(|(h, _, _, _)| h.mail_id == tm.mail_id) {
                        tm.delivered_at.insert(nid, now);
                    }
                }
            }
            continue;
        }
        // Check DIRECT deliveries
        for (rec_node, rec_fp) in &tm.expected_recipients {
            if !tm.delivered_at.contains_key(rec_node) {
                let ctx = &nodes[rec_node];
                if let Ok(raw) = ctx.node.read_archive(&ctx.session, &tm.mail_id, rec_fp, "INBOX") {
                    let body: Body = serde_json::from_slice(&raw)?;
                    ensure!(
                        body.subject.contains(&tm.label),
                        "Decrypted subject mismatch for {}",
                        tm.label
                    );
                    tm.delivered_at.insert(*rec_node, now);
                }
            }
        }
        // Check sender confirmation receipts
        if tm.sender_saw_all_confirmed_at.is_none() && !tm.expected_recipients.is_empty() {
            let sctx = &nodes[&tm.sender_node];
            let statuses = sctx.node.recipient_status_detailed(&sctx.session, &tm.header)?;
            let mut all_ok = true;
            for (fp, ok, _written, confirmed_at) in statuses {
                if ok {
                    tm.receipt_confirmed_at.entry(fp).or_insert(confirmed_at.unwrap_or(now));
                } else {
                    all_ok = false;
                }
            }
            if all_ok {
                tm.sender_saw_all_confirmed_at = Some(now);
            }
        }
        // Check when ALL 4 nodes have reclaimed relay payload
        if tm.payload_reclaimed_nodes_at.is_none() && tm.sender_saw_all_confirmed_at.is_some() {
            let mut all_reclaimed = true;
            for ctx in nodes.values() {
                let (present, completed, has_payload) = ctx.has_relay_mail(&tm.mail_id)?;
                if present && (!completed || has_payload) {
                    all_reclaimed = false;
                    break;
                }
            }
            if all_reclaimed {
                tm.payload_reclaimed_nodes_at = Some(now);
            }
        }
    }
    Ok(())
}

fn print_media_and_nodes(
    tag: &str,
    now: u64,
    nodes: &BTreeMap<NodeId, NodeCtx>,
    drives: &BTreeMap<DriveId, DriveCtx>,
) -> Result<()> {
    println!("\n--- [{} @ {}] 系统状态快照 ---", tag, fmt_t(now));
    for ctx in nodes.values() {
        let (total, active, done, bytes) = ctx.relay_summary()?;
        let inbox = ctx.archive_count("INBOX")?;
        let sent = ctx.archive_count("SENT")?;
        println!(
            "  {:<12} | relay总={} (待投={} 已完结={}) payload={}B | 个人归档 INBOX={} SENT={}",
            ctx.id.name(),
            total,
            active,
            done,
            bytes,
            inbox,
            sent
        );
    }
    for d in drives.values() {
        if !d.active {
            println!("  {:<14} | [已损坏/丢失退役]", d.id.name());
            continue;
        }
        let (gen_no, carry, ev, pl, rcpt, disk_b) = d.inspect_disk()?;
        println!(
            "  {:<14} | gen={:<3} CARRY={} EVIDENCE={} payloads={} receipts={} disk_payloads={}B",
            d.id.name(),
            gen_no,
            carry,
            ev,
            pl,
            rcpt,
            disk_b
        );
    }
    println!();
    Ok(())
}

fn main() -> Result<()> {
    let workspace = TempDir::new()?;
    let root = workspace.path();

    // 1. Setup 4 Nodes: A, B (Firefly), C, D (Core)
    let ctx_a = NodeCtx::open(root, NodeId::A, "alice_a", "Alice@A", false)?;
    let ctx_b = NodeCtx::open(root, NodeId::B, "bob_b", "Bob@B", false)?;
    let ctx_c = NodeCtx::open(root, NodeId::C, "carol_c", "Carol@C", true)?;
    let ctx_d = NodeCtx::open(root, NodeId::D, "dave_d", "Dave@D", true)?;

    // Offline unreachable ghost identity
    let ghost_node = Node::memory()?;
    let ghost_sess = ghost_node.create_account("ghost", "Ghost", "GhostStrong#2026")?;
    let ghost_id = ghost_node.create_identity_with_seed(&ghost_sess, "Ghost@Offline")?;

    let mut nodes = BTreeMap::new();
    let all_cards = vec![
        ctx_a.identity.clone(),
        ctx_b.identity.clone(),
        ctx_c.identity.clone(),
        ctx_d.identity.clone(),
        ghost_id.clone(),
    ];
    nodes.insert(NodeId::A, ctx_a);
    nodes.insert(NodeId::B, ctx_b);
    nodes.insert(NodeId::C, ctx_c);
    nodes.insert(NodeId::D, ctx_d);

    for ctx in nodes.values() {
        for card in &all_cards {
            ctx.node.import_identity(card)?;
        }
    }

    // 2. Initialize 4 physical USB drives: 甲, 乙, 丙, 丁
    let mut drives = BTreeMap::new();
    let jia = DriveCtx::create(
        root,
        "usb_jia",
        DriveId::Jia,
        1,
        "FIREFLY_NODE",
        vec![nodes[&NodeId::A].identity.pk_fp.clone()],
    )?;
    let yi = DriveCtx::create(
        root,
        "usb_yi",
        DriveId::Yi,
        2,
        "FIREFLY_NODE",
        vec![nodes[&NodeId::B].identity.pk_fp.clone()],
    )?;
    let bing = DriveCtx::create(root, "usb_bing", DriveId::Bing, 3, "CORE_NODE", vec![])?;
    let ding = DriveCtx::create(root, "usb_ding", DriveId::Ding, 4, "CORE_NODE", vec![])?;

    for core_node in [&nodes[&NodeId::C], &nodes[&NodeId::D]] {
        core_node.node.authorize_core(&core_node.session, &bing.usb_uuid)?;
        core_node.node.authorize_core(&core_node.session, &ding.usb_uuid)?;
    }
    drives.insert(DriveId::Jia, jia);
    drives.insert(DriveId::Yi, yi);
    drives.insert(DriveId::Bing, bing);
    drives.insert(DriveId::Ding, ding);

    // 3. Build discrete event schedule for Days 0..16
    let mut pq: BinaryHeap<Event> = BinaryHeap::new();
    let mut seq = 0u64;
    let mut push = |time: u64, action: Action| {
        seq += 1;
        pq.push(Event { time, seq, action });
    };

    for day in 0u64..=16 {
        let base = T0 + day * DAY;
        // 甲 (A <-> C): 2 round trips/day, 2h one-way:
        // Trip1: 08:00 A -> 10:00 C -> 12:00 A
        // Trip2: 18:00 A -> 20:00 C -> 22:00 A
        for &(dep_h, mid_h, ret_h) in &[(8, 10, 12), (18, 20, 22)] {
            push(base + dep_h * HOUR, Action::SyncDrive { drive: DriveId::Jia, at_node: NodeId::A, leg: "出发" });
            push(base + mid_h * HOUR, Action::SyncDrive { drive: DriveId::Jia, at_node: NodeId::C, leg: "抵C交换" });
            push(base + ret_h * HOUR, Action::SyncDrive { drive: DriveId::Jia, at_node: NodeId::A, leg: "返A交换" });
            if day >= 6 || (day == 5 && dep_h == 18) {
                push(base + dep_h * HOUR, Action::SyncDrive { drive: DriveId::Jia2, at_node: NodeId::A, leg: "新盘出发" });
                push(base + mid_h * HOUR, Action::SyncDrive { drive: DriveId::Jia2, at_node: NodeId::C, leg: "新盘抵C" });
                push(base + ret_h * HOUR, Action::SyncDrive { drive: DriveId::Jia2, at_node: NodeId::A, leg: "新盘返A" });
            }
        }
        // 乙 (B <-> D): 3 round trips/day, 2h one-way:
        // 07:00 B -> 09:00 D -> 11:00 B
        // 13:00 B -> 15:00 D -> 17:00 B
        // 19:00 B -> 21:00 D -> 23:00 B
        for &(dep_h, mid_h, ret_h) in &[(7, 9, 11), (13, 15, 17), (19, 21, 23)] {
            push(base + dep_h * HOUR, Action::SyncDrive { drive: DriveId::Yi, at_node: NodeId::B, leg: "出发" });
            push(base + mid_h * HOUR, Action::SyncDrive { drive: DriveId::Yi, at_node: NodeId::D, leg: "抵D交换" });
            push(base + ret_h * HOUR, Action::SyncDrive { drive: DriveId::Yi, at_node: NodeId::B, leg: "返B交换" });
            if day >= 6 || (day == 5 && dep_h == 19) {
                push(base + dep_h * HOUR, Action::SyncDrive { drive: DriveId::Yi2, at_node: NodeId::B, leg: "新盘出发" });
                push(base + mid_h * HOUR, Action::SyncDrive { drive: DriveId::Yi2, at_node: NodeId::D, leg: "新盘抵D" });
                push(base + ret_h * HOUR, Action::SyncDrive { drive: DriveId::Yi2, at_node: NodeId::B, leg: "新盘返B" });
            }
        }
        // 丙 & 丁 (C <-> D): 12h one-way, immediate swap at 00:00 and 12:00:
        push(base + 0 * HOUR, Action::SyncDrive { drive: DriveId::Bing, at_node: NodeId::C, leg: "骨干对发(C)" });
        push(base + 0 * HOUR, Action::SyncDrive { drive: DriveId::Ding, at_node: NodeId::D, leg: "骨干对发(D)" });
        push(base + 12 * HOUR, Action::SyncDrive { drive: DriveId::Bing, at_node: NodeId::D, leg: "骨干对发(D)" });
        push(base + 12 * HOUR, Action::SyncDrive { drive: DriveId::Ding, at_node: NodeId::C, leg: "骨干对发(C)" });
        if day >= 7 {
            push(base + 0 * HOUR, Action::SyncDrive { drive: DriveId::Bing2, at_node: NodeId::C, leg: "新骨干对发(C)" });
            push(base + 12 * HOUR, Action::SyncDrive { drive: DriveId::Bing2, at_node: NodeId::D, leg: "新骨干对发(D)" });
        }
    }

    // Scenario 1 sends & checkpoints
    push(T0 + 6 * HOUR + 30 * 60, Action::SendBatch(1)); // D00 06:30
    push(T0 + 13 * HOUR, Action::SendBatch(2));           // D00 13:00 (2 expiry mails from A so A cold_limit=5 is respected)
    push(T0 + 3 * DAY + 5 * 60, Action::Checkpoint(1));   // D03 00:05: all S1 delivered & reclaimed, before 3d+12h expiry (D03 18:30)
    push(T0 + 5 * DAY + 5 * 60, Action::Checkpoint(2));   // D05 00:05: 3d+12h expired items wiped cleanly

    // Scenario 2: loss/damage + replacement drives + sends
    push(T0 + 5 * DAY + 7 * HOUR + 30 * 60, Action::SendBatch(3)); // D05 07:30
    push(T0 + 5 * DAY + 9 * HOUR, Action::LoseDrive(DriveId::Jia)); // D05 09:00 甲 lost in transit
    push(T0 + 5 * DAY + 12 * HOUR + 30 * 60, Action::SendBatch(4)); // D05 12:30
    push(T0 + 5 * DAY + 14 * HOUR, Action::LoseDrive(DriveId::Yi)); // D05 14:00 乙 damaged in transit
    push(T0 + 5 * DAY + 17 * HOUR + 30 * 60, Action::CommissionDrive(DriveId::Jia2)); // D05 17:30 甲2 enabled
    push(T0 + 5 * DAY + 18 * HOUR + 30 * 60, Action::CommissionDrive(DriveId::Yi2));  // D05 18:30 乙2 enabled
    push(T0 + 5 * DAY + 23 * HOUR + 30 * 60, Action::SendBatch(5)); // D05 23:30 C sends before midnight core sync
    push(T0 + 6 * DAY + 6 * HOUR, Action::LoseDrive(DriveId::Bing)); // D06 06:00 丙 lost between C and D
    push(T0 + 6 * DAY + 13 * HOUR, Action::SendBatch(6));           // D06 13:00 Degraded single-backbone sends
    push(T0 + 6 * DAY + 23 * HOUR, Action::CommissionDrive(DriveId::Bing2)); // D06 23:00 丙2 initialized at C
    push(T0 + 7 * DAY + 17 * HOUR + 30 * 60, Action::SendBatch(7)); // D07 17:30 Post-recovery baseline sends
    push(T0 + 11 * DAY + 5 * 60, Action::Checkpoint(3));            // D11 00:05: all S2 delivered & receipts back (before D12 19:30 expiry)
    push(T0 + 16 * DAY + 5 * 60, Action::Checkpoint(4));            // D16 00:05: all 7d+12h TTL mails wiped everywhere

    let mut tracked: Vec<TrackedMail> = Vec::new();
    let card_a = nodes[&NodeId::A].identity.clone();
    let card_b = nodes[&NodeId::B].identity.clone();
    let card_c = nodes[&NodeId::C].identity.clone();
    let card_d = nodes[&NodeId::D].identity.clone();

    let mut d_authorized_bing2 = false;
    let mut stop_at_cp4 = false;

    while let Some(ev) = pq.pop() {
        let now = ev.time;
        match ev.action {
            Action::SendBatch(batch) => match batch {
                1 => {
                    println!("================ 场景一：四节点正常互发与回收 ================");
                    send_mail(&nodes, &mut tracked, "S1-A2C", "正常阶段", NodeId::A, &[(Some(NodeId::C), card_c.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-A2D", "正常阶段", NodeId::A, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-A2B", "正常阶段", NodeId::A, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-MULTI-A", "正常阶段", NodeId::A, &[(Some(NodeId::B), card_b.clone()), (Some(NodeId::C), card_c.clone()), (Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-PUB-A", "正常阶段", NodeId::A, &[], true, 3, now)?;

                    send_mail(&nodes, &mut tracked, "S1-B2D", "正常阶段", NodeId::B, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-B2C", "正常阶段", NodeId::B, &[(Some(NodeId::C), card_c.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-B2A", "正常阶段", NodeId::B, &[(Some(NodeId::A), card_a.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-MULTI-B", "正常阶段", NodeId::B, &[(Some(NodeId::A), card_a.clone()), (Some(NodeId::C), card_c.clone()), (Some(NodeId::D), card_d.clone())], false, 7, now)?;

                    send_mail(&nodes, &mut tracked, "S1-C2A", "正常阶段", NodeId::C, &[(Some(NodeId::A), card_a.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-C2D", "正常阶段", NodeId::C, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-EXPIRE-C", "超期验证", NodeId::C, &[(None, ghost_id.clone())], false, 3, now)?;

                    send_mail(&nodes, &mut tracked, "S1-D2B", "正常阶段", NodeId::D, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S1-D2C", "正常阶段", NodeId::D, &[(Some(NodeId::C), card_c.clone())], false, 7, now)?;
                }
                2 => {
                    send_mail(&nodes, &mut tracked, "S1-EXPIRE-A", "超期验证", NodeId::A, &[(None, ghost_id.clone())], false, 3, now)?;
                    send_mail(&nodes, &mut tracked, "S1-EXPIRE-PART", "超期验证", NodeId::A, &[(Some(NodeId::C), card_c.clone()), (None, ghost_id.clone())], false, 3, now)?;
                }
                3 => {
                    println!("================ 场景二：U 盘甲/乙/丙损坏丢失与换新盘灾备 ================");
                    send_mail(&nodes, &mut tracked, "S2-F1-A2B", "丢盘灾备", NodeId::A, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-F1-A2C", "丢盘灾备", NodeId::A, &[(Some(NodeId::C), card_c.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-F1-C2A", "丢盘灾备", NodeId::C, &[(Some(NodeId::A), card_a.clone())], false, 7, now)?;
                }
                4 => {
                    send_mail(&nodes, &mut tracked, "S2-F2-B2A", "丢盘灾备", NodeId::B, &[(Some(NodeId::A), card_a.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-F2-B2D", "丢盘灾备", NodeId::B, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-F2-D2B", "丢盘灾备", NodeId::D, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                }
                5 => {
                    send_mail(&nodes, &mut tracked, "S2-F3-C2D", "丢盘灾备", NodeId::C, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-F3-C2B", "丢盘灾备", NodeId::C, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                }
                6 => {
                    send_mail(&nodes, &mut tracked, "S2-DEG-C2D", "单骨干降级", NodeId::C, &[(Some(NodeId::D), card_d.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-DEG-A2B", "单骨干降级", NodeId::A, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                }
                7 => {
                    send_mail(&nodes, &mut tracked, "S2-POST-A2B", "恢复后基准", NodeId::A, &[(Some(NodeId::B), card_b.clone())], false, 7, now)?;
                    send_mail(&nodes, &mut tracked, "S2-POST-B2A", "恢复后基准", NodeId::B, &[(Some(NodeId::A), card_a.clone())], false, 7, now)?;
                }
                _ => {}
            },
            Action::SyncDrive { drive, at_node, leg } => {
                let Some(d) = drives.get(&drive) else { continue };
                if !d.active {
                    continue;
                }
                // Check authorization guard when 丙2 first arrives at D!
                if drive == DriveId::Bing2 && at_node == NodeId::D && !d_authorized_bing2 {
                    let unauth_res = sync_node_usb(&nodes[&NodeId::D], d, now);
                    ensure!(
                        unauth_res.is_err(),
                        "未在 D 节点授权前骨干 U 盘丙2必须被拒收"
                    );
                    println!(
                        "[{}] GUARD 新骨干 U 盘丙2未在 {} 授权前同步被正确拒绝: {}",
                        fmt_t(now),
                        at_node.name(),
                        unauth_res.unwrap_err()
                    );
                    nodes[&NodeId::D]
                        .node
                        .authorize_core(&nodes[&NodeId::D].session, &d.usb_uuid)?;
                    d_authorized_bing2 = true;
                    println!("[{}] AUTH  {} 已授权新骨干 U 盘丙2", fmt_t(now), at_node.name());
                }

                let (gen_no, rx_cnt) = sync_node_usb(&nodes[&at_node], d, now)
                    .with_context(|| format!("sync {} at {} @ {}", drive.name(), at_node.name(), fmt_t(now)))?;
                if rx_cnt > 0 || matches!(drive, DriveId::Bing2) {
                    println!(
                        "[{}] SYNC  {:<14} @ {:<12} ({}) -> gen={}, 本端新接收 {} 封",
                        fmt_t(now),
                        drive.name(),
                        at_node.name(),
                        leg,
                        gen_no,
                        rx_cnt
                    );
                }
                update_observations(&nodes, &mut tracked, now)?;
            }
            Action::LoseDrive(drive_id) => {
                let d = drives.get_mut(&drive_id).ok_or_else(|| anyhow!("missing drive"))?;
                if drive_id == DriveId::Yi {
                    // Corrupt COMMIT.json on USB_Yi to also verify media::recover fallback before retiring
                    fs::write(d.usb_root.join("COMMIT.json"), b"{corrupted-by-power-loss")?;
                    let recovered = media::recover(&d.usb_root)?;
                    ensure!(recovered.read_only, "损坏 COMMIT.json 后必须只读回退到前代");
                    println!(
                        "[{}] FAULT {} 途中物理损坏 (COMMIT.json 损毁后安全只读回退到 gen={})，现宣告报废丢弃",
                        fmt_t(now),
                        drive_id.name(),
                        recovered.commit.generation
                    );
                } else {
                    println!("[{}] FAULT {} 在运输途中彻底丢失！", fmt_t(now), drive_id.name());
                }
                d.active = false;
            }
            Action::CommissionDrive(drive_id) => {
                let d = match drive_id {
                    DriveId::Jia2 => DriveCtx::create(
                        root,
                        "usb_jia_new",
                        DriveId::Jia2,
                        11,
                        "FIREFLY_NODE",
                        vec![nodes[&NodeId::A].identity.pk_fp.clone()],
                    )?,
                    DriveId::Yi2 => DriveCtx::create(
                        root,
                        "usb_yi_new",
                        DriveId::Yi2,
                        12,
                        "FIREFLY_NODE",
                        vec![nodes[&NodeId::B].identity.pk_fp.clone()],
                    )?,
                    DriveId::Bing2 => {
                        let d = DriveCtx::create(root, "usb_bing_new", DriveId::Bing2, 13, "CORE_NODE", vec![])?;
                        nodes[&NodeId::C]
                            .node
                            .authorize_core(&nodes[&NodeId::C].session, &d.usb_uuid)?;
                        d
                    }
                    _ => unreachable!(),
                };
                println!("[{}] NEW   启用替代介质 {} (uuid={}..)", fmt_t(now), drive_id.name(), &d.usb_uuid[..10]);
                drives.insert(drive_id, d);
            }
            Action::Checkpoint(cp) => match cp {
                1 => {
                    println!("\n=== [检查点 1 @ {}] 场景一送达、全员签收回收与宽限期内保护验证 ===", fmt_t(now));
                    for tm in tracked.iter().filter(|m| m.phase == "正常阶段") {
                        ensure!(
                            tm.delivered_at.len() == tm.expected_recipients.len()
                                || (tm.kind == "PUBLIC" && tm.delivered_at.len() == 3),
                            "检查点1失败：{} 未全部送达 ({:?})",
                            tm.label,
                            tm.delivered_at
                        );
                        if tm.kind == "DIRECT" {
                            ensure!(
                                tm.sender_saw_all_confirmed_at.is_some(),
                                "检查点1失败：{} 发件人未集齐签收回执",
                                tm.label
                            );
                            for ctx in nodes.values() {
                                let (present, completed, has_pl) = ctx.has_relay_mail(&tm.mail_id)?;
                                ensure!(
                                    !present || (completed && !has_pl),
                                    "检查点1失败：{} 在 {} 的 relay 未完成负载回收 (present={}, completed={}, has_pl={})",
                                    tm.label,
                                    ctx.id.name(),
                                    present,
                                    completed,
                                    has_pl
                                );
                            }
                            for d in drives.values().filter(|d| d.active) {
                                let (role, has_pl) = d.mail_state(&tm.mail_id)?;
                                ensure!(
                                    !has_pl && role.as_deref() != Some("CARRY"),
                                    "检查点1失败：{} 在 {} 仍残留未回收负载 (role={:?}, has_pl={})",
                                    tm.label,
                                    d.id.name(),
                                    role,
                                    has_pl
                                );
                            }
                        }
                    }
                    // Verify 3-day expiry mails are NOT prematurely deleted before expires_at + 12h
                    for label in ["S1-EXPIRE-A", "S1-EXPIRE-C", "S1-EXPIRE-PART", "S1-PUB-A"] {
                        let tm = tracked.iter().find(|m| m.label == label).unwrap();
                        let still_in_core = nodes[&NodeId::C].has_relay_mail(&tm.mail_id)?.0;
                        ensure!(still_in_core, "检查点1失败：未超期邮件 {} 被提前清除", label);
                    }
                    // Verify S1-EXPIRE-PART: C already confirmed receipt, yet payload remains CARRY until ghost expires!
                    let partial = tracked.iter().find(|m| m.label == "S1-EXPIRE-PART").unwrap();
                    let st = nodes[&NodeId::A].node.recipient_status_detailed(&nodes[&NodeId::A].session, &partial.header)?;
                    let c_ok = st.iter().any(|(fp, ok, _, _)| fp == &card_c.pk_fp && *ok);
                    let g_ok = st.iter().any(|(fp, ok, _, _)| fp == &ghost_id.pk_fp && *ok);
                    let (_, completed, has_pl) = nodes[&NodeId::A].has_relay_mail(&partial.mail_id)?;
                    ensure!(c_ok && !g_ok && !completed && has_pl, "部分送达邮件 S1-EXPIRE-PART 不得在全员签收前提前回收");
                    println!("✓ 全部正常阶段邮件 100% 送达并全员签收；全部节点与甲/乙/丙/丁盘已完成 EVIDENCE 负载回收；部分收件人已签收（S1-EXPIRE-PART）正确保留未误删。");
                    print_media_and_nodes("检查点 1", now, &nodes, &drives)?;
                }
                2 => {
                    println!("\n=== [检查点 2 @ {}] 3 天 TTL + 12h 宽限超期自动回收验证 ===", fmt_t(now));
                    for label in ["S1-EXPIRE-A", "S1-EXPIRE-C", "S1-EXPIRE-PART", "S1-PUB-A"] {
                        let tm = tracked.iter().find(|m| m.label == label).unwrap();
                        for ctx in nodes.values() {
                            let (present, _, _) = ctx.has_relay_mail(&tm.mail_id)?;
                            ensure!(!present, "检查点2失败：过期邮件 {} 仍残留在 {} relay", label, ctx.id.name());
                        }
                        for d in drives.values().filter(|d| d.active) {
                            let (role, has_pl) = d.mail_state(&tm.mail_id)?;
                            ensure!(
                                role.is_none() && !has_pl,
                                "检查点2失败：过期邮件 {} 仍残留在 {} (role={:?})",
                                label,
                                d.id.name(),
                                role
                            );
                        }
                    }
                    // Verify personal archives INBOX & SENT were NOT deleted by transport GC
                    for (&nid, ctx) in &nodes {
                        let exp_sent = tracked.iter().filter(|m| m.sender_node == nid).count();
                        let exp_inbox = tracked
                            .iter()
                            .filter(|m| m.kind == "DIRECT" && m.expected_recipients.iter().any(|(rn, _)| *rn == nid))
                            .count();
                        ensure!(
                            ctx.archive_count("SENT")? == exp_sent,
                            "检查点2失败：{} SENT 个人存档数量异常 (got {}, expected {})",
                            ctx.id.name(),
                            ctx.archive_count("SENT")?,
                            exp_sent
                        );
                        ensure!(
                            ctx.archive_count("INBOX")? == exp_inbox,
                            "检查点2失败：{} INBOX 个人存档数量异常 (got {}, expected {})",
                            ctx.id.name(),
                            ctx.archive_count("INBOX")?,
                            exp_inbox
                        );
                    }
                    let partial = tracked.iter().find(|m| m.label == "S1-EXPIRE-PART").unwrap();
                    nodes[&NodeId::C].node.read_archive(&nodes[&NodeId::C].session, &partial.mail_id, &card_c.pk_fp, "INBOX")?;
                    println!("✓ S1-EXPIRE-A / S1-EXPIRE-C / S1-EXPIRE-PART / S1-PUB-A 在 4 个节点中转池与甲/乙/丙/丁 4 块 U 盘均已 100% 清除，个人 INBOX/SENT 存档零损失。");
                    print_media_and_nodes("检查点 2", now, &nodes, &drives)?;
                }
                3 => {
                    println!("\n=== [检查点 3 @ {}] 场景二丢盘换新后全量送达与回收验证 ===", fmt_t(now));
                    for tm in tracked.iter().filter(|m| m.phase != "正常阶段" && m.phase != "超期验证") {
                        ensure!(
                            tm.delivered_at.len() == tm.expected_recipients.len(),
                            "检查点3失败：场景二邮件 {} 未全部送达 ({:?})",
                            tm.label,
                            tm.delivered_at
                        );
                        ensure!(
                            tm.sender_saw_all_confirmed_at.is_some(),
                            "检查点3失败：场景二邮件 {} 发件人未集齐签收回执",
                            tm.label
                        );
                        for ctx in nodes.values() {
                            let (present, completed, has_pl) = ctx.has_relay_mail(&tm.mail_id)?;
                            ensure!(
                                !present || (completed && !has_pl),
                                "检查点3失败：{} 在 {} relay 未回收",
                                tm.label,
                                ctx.id.name()
                            );
                        }
                        for d in drives.values().filter(|d| d.active) {
                            let (role, has_pl) = d.mail_state(&tm.mail_id)?;
                            ensure!(
                                !has_pl && role.as_deref() != Some("CARRY"),
                                "检查点3失败：{} 在 {} 仍残留 CARRY 负载",
                                tm.label,
                                d.id.name()
                            );
                        }
                    }
                    println!("✓ 甲、乙、丙途中损坏丢失并更换 甲2、乙2、丙2 后，全部在途邮件 100% 自动补发送达、全员签收且全部活跃节点与 U 盘均完成负载回收！");
                    print_media_and_nodes("检查点 3", now, &nodes, &drives)?;
                }
                4 => {
                    println!("\n=== [检查点 4 @ {}] 全周期 7 天 TTL + 12h 超期归零回收验证 ===", fmt_t(now));
                    for ctx in nodes.values() {
                        let (total, active, done, bytes) = ctx.relay_summary()?;
                        ensure!(
                            total == 0 && bytes == 0,
                            "检查点4失败：{} relay 应已全部超期清空 (total={}, active={}, done={}, bytes={})",
                            ctx.id.name(),
                            total,
                            active,
                            done,
                            bytes
                        );
                    }
                    for d in drives.values().filter(|d| d.active) {
                        let (_, carry, ev, pl, rcpt, disk_b) = d.inspect_disk()?;
                        ensure!(
                            carry == 0 && ev == 0 && pl == 0 && rcpt == 0 && disk_b == 0,
                            "检查点4失败：{} 盘上应已超期清空",
                            d.id.name()
                        );
                    }
                    for (&nid, ctx) in &nodes {
                        let exp_sent = tracked.iter().filter(|m| m.sender_node == nid).count();
                        let exp_inbox = tracked
                            .iter()
                            .filter(|m| m.kind == "DIRECT" && m.expected_recipients.iter().any(|(rn, _)| *rn == nid))
                            .count();
                        ensure!(
                            ctx.archive_count("SENT")? == exp_sent,
                            "检查点4失败：{} SENT 个人存档数量异常 (got {}, expected {})",
                            ctx.id.name(),
                            ctx.archive_count("SENT")?,
                            exp_sent
                        );
                        ensure!(
                            ctx.archive_count("INBOX")? == exp_inbox,
                            "检查点4失败：{} INBOX 个人存档数量异常 (got {}, expected {})",
                            ctx.id.name(),
                            ctx.archive_count("INBOX")?,
                            exp_inbox
                        );
                    }
                    println!("✓ 第 16 天所有节点中转池与甲2/乙2/丙2/丁全部 U 盘的过期 index/payload/receipts 已归零清理，且 A/B/C/D 个人收发信件归档 100% 完整保留！");
                    print_media_and_nodes("检查点 4", now, &nodes, &drives)?;
                    stop_at_cp4 = true;
                }
                _ => {}
            },
        }
        if stop_at_cp4 {
            break;
        }
    }

    // 3b. Scenario 3 / Checkpoint 5: Core USB over-budget round-robin anti-starvation & fault re-dispatch.
    println!("\n================ 场景三（检查点 5）：骨干 U 盘超容量防饥饿轮询装盘验证 ================");
    let mut rr_t = T0 + 16 * DAY + HOUR;
    for nid in [NodeId::A, NodeId::B, NodeId::C, NodeId::D] {
        let ctx = &nodes[&nid];
        let mut pol = ctx.node.admin_policy(&ctx.session)?;
        pol.direct_limit = 100;
        pol.cold_limit = 100;
        pol.pool_bytes = 500 * 1024 * 1024;
        pol.untrusted_pool_bytes = 500 * 1024 * 1024;
        pol.core_usb_payload_bytes = 30 * 1024 * 1024; // 30 MiB cap per backbone USB
        ctx.node.save_policy(&ctx.session, &pol)?;
    }
    // 5A: 10 x ~5.0 MiB DIRECT mails (~50 MiB total > 30 MiB backbone budget), delivered across Bing2 + Ding with 0 receipts in between.
    let rr_a_start = tracked.len();
    for i in 1..=10usize {
        send_mail_with_payload_bytes(
            &nodes,
            &mut tracked,
            &format!("RR-5A-{i:02}"),
            "轮询调度",
            NodeId::A,
            &[(Some(NodeId::B), card_b.clone())],
            false,
            7,
            rr_t,
            3_750_000,
        )?;
        rr_t += 1;
    }
    rr_t += 60;
    sync_node_usb(&nodes[&NodeId::A], &drives[&DriveId::Jia2], rr_t)?;
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Jia2], rr_t)?;

    // First core dispatch via Bing2 (30 MiB budget -> defers part of batch).
    rr_t += 60;
    let sum_bing = sync_node_usb_detailed(&nodes[&NodeId::C], &drives[&DriveId::Bing2], rr_t)?;
    ensure!(
        sum_bing.deferred > 0 && sum_bing.sent > 0,
        "检查点5A失败：骨干 U 盘丙2 应触发 30 MiB 容量预算并暂缓部分邮件 (sent={}, deferred={})",
        sum_bing.sent,
        sum_bing.deferred
    );
    let carried_bing: std::collections::BTreeSet<String> =
        media::recover(&drives[&DriveId::Bing2].usb_root)?
            .snapshot
            .payloads
            .into_keys()
            .collect();

    // Immediately dispatch Ding with ZERO receipts returned -> round-robin must pack all deferred items without starving!
    rr_t += 60;
    let sum_ding = sync_node_usb_detailed(&nodes[&NodeId::C], &drives[&DriveId::Ding], rr_t)?;
    let carried_ding: std::collections::BTreeSet<String> =
        media::recover(&drives[&DriveId::Ding].usb_root)?
            .snapshot
            .payloads
            .into_keys()
            .collect();
    let rr_5a_ids: std::collections::BTreeSet<String> =
        tracked[rr_a_start..].iter().map(|m| m.mail_id.clone()).collect();
    let combined_5a: std::collections::BTreeSet<String> =
        carried_bing.union(&carried_ding).cloned().collect();
    ensure!(
        rr_5a_ids.is_subset(&combined_5a),
        "检查点5A失败：丙2({}) + 丁({}) 无回执分批未覆盖全部 10 封邮件 (覆盖 {}/10)",
        carried_bing.len(),
        carried_ding.len(),
        rr_5a_ids.intersection(&combined_5a).count()
    );
    println!(
        "  ✓ 5A 无回执分批：丙2携带 {} 封（暂缓 {} 封），丁紧接轮询携带 {} 封（暂缓 {} 封），合集覆盖 10/10 封零饥饿",
        carried_bing.len(),
        sum_bing.deferred,
        carried_ding.len(),
        sum_ding.deferred
    );

    // Deliver Bing2 & Ding to Node-D -> Node-B -> return receipts to clear 5A cleanly.
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Bing2], rr_t)?;
    rr_t += 60;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Ding], rr_t)?;
    rr_t += HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Yi2], rr_t)?;
    rr_t += 2 * HOUR;
    let (_, rx_b_5a) = sync_node_usb(&nodes[&NodeId::B], &drives[&DriveId::Yi2], rr_t)?;
    ensure!(rx_b_5a == 10, "检查点5A失败：Node-B 应一次性收到 10 封轮询邮件，实际 {rx_b_5a}");
    update_observations(&nodes, &mut tracked, rr_t)?;
    // Return receipts through Yi2 -> D -> Ding -> C -> Jia2 -> A -> C -> Ding -> D -> Yi2 -> B so relay pool cleans up before 5B.
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Yi2], rr_t)?;
    rr_t += 60;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Ding], rr_t)?;
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Ding], rr_t)?;
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Jia2], rr_t)?;
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::A], &drives[&DriveId::Jia2], rr_t)?;
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Jia2], rr_t)?;
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Ding], rr_t)?;
    update_observations(&nodes, &mut tracked, rr_t)?;
    for tm in &tracked[rr_a_start..] {
        ensure!(
            tm.sender_saw_all_confirmed_at.is_some(),
            "检查点5A失败：{} 未完成全回执归还至发件人 Node-A",
            tm.label
        );
        ensure!(
            tm.payload_reclaimed_nodes_at.is_some(),
            "检查点5A失败：{} 在全员签收后未从全部节点中转池回收载荷",
            tm.label
        );
    }

    // 5B: 8 x ~5.0 MiB DIRECT mails (~40 MiB > 30 MiB); Bing2 carries batch 1 & is LOST, then Ding delivers ALL 8 in 2 zero-receipt trips!
    rr_t += HOUR;
    let rr_b_start = tracked.len();
    for i in 1..=8usize {
        send_mail_with_payload_bytes(
            &nodes,
            &mut tracked,
            &format!("RR-5B-{i:02}"),
            "轮询丢盘补发",
            NodeId::A,
            &[(Some(NodeId::B), card_b.clone())],
            false,
            7,
            rr_t,
            3_750_000,
        )?;
        rr_t += 1;
    }
    rr_t += 60;
    sync_node_usb(&nodes[&NodeId::A], &drives[&DriveId::Jia2], rr_t)?;
    rr_t += 2 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Jia2], rr_t)?;

    rr_t += 60;
    let sum_lost = sync_node_usb_detailed(&nodes[&NodeId::C], &drives[&DriveId::Bing2], rr_t)?;
    ensure!(sum_lost.deferred > 0, "检查点5B失败：丙2 应触发超预算截断");
    if let Some(bing2) = drives.get_mut(&DriveId::Bing2) {
        bing2.active = false;
    }
    println!(
        "  ! 5B 模拟故障：{} 携带首批 {} 封（暂缓 {} 封）在 C->D 途中彻底丢失！",
        DriveId::Bing2.name(),
        sum_lost.sent,
        sum_lost.deferred
    );

    // Ding runs Trip 1 then Trip 2 (still ZERO receipts from B!) -> older-timestamp pushed mails from lost Bing2 must rotate back out!
    rr_t += HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Ding], rr_t)?;
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Ding], rr_t)?;
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::C], &drives[&DriveId::Ding], rr_t)?;
    rr_t += 6 * HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Ding], rr_t)?;

    for tm in &tracked[rr_b_start..] {
        let (present, _completed, has_pl) = nodes[&NodeId::D].has_relay_mail(&tm.mail_id)?;
        ensure!(
            present && has_pl,
            "检查点5B失败：丢盘后 {} 未通过连续两趟轮询补齐至 Node-D",
            tm.label
        );
    }
    rr_t += HOUR;
    sync_node_usb(&nodes[&NodeId::D], &drives[&DriveId::Yi2], rr_t)?;
    rr_t += 2 * HOUR;
    let (_, rx_b_5b) = sync_node_usb(&nodes[&NodeId::B], &drives[&DriveId::Yi2], rr_t)?;
    ensure!(rx_b_5b == 8, "检查点5B失败：Node-B 应收到全部 8 封补发邮件，实际 {rx_b_5b}");
    update_observations(&nodes, &mut tracked, rr_t)?;
    println!("✓ [检查点 5 @ {}] 骨干 U 盘超容量双盘无回执分批与单盘丢失后连续两趟轮询补发全部 100% 送达通过！", fmt_t(rr_t));

    // 4. Print comprehensive per-message latency & recovery analysis table
    println!("================ 邮件投递时延与全链路追踪明细表 ================");
    println!(
        "{:<16} {:<10} {:<10} {:<10} {:<10} {:<12} {:<12}",
        "邮件标识", "阶段", "发信时间", "全部送达(h)", "全回执(h)", "全回收(h)", "路径说明"
    );
    for tm in &tracked {
        if tm.expected_recipients.is_empty() && tm.kind == "DIRECT" {
            println!(
                "{:<16} {:<10} {:<10} {:<10} {:<10} {:<12} {}",
                tm.label,
                tm.phase,
                fmt_t(tm.sent_at),
                "N/A(离线)",
                "N/A",
                "超期回收",
                "发往离线 Ghost（3d+12h 自动清除）"
            );
            continue;
        }
        let max_deliv_h = tm
            .delivered_at
            .values()
            .copied()
            .max()
            .map(|t| format!("{:.2}h", (t - tm.sent_at) as f64 / 3600.0))
            .unwrap_or_else(|| "未送达".into());
        let ack_h = tm
            .sender_saw_all_confirmed_at
            .map(|t| format!("{:.2}h", (t - tm.sent_at) as f64 / 3600.0))
            .unwrap_or_else(|| "仅部分".into());
        let rec_h = tm
            .payload_reclaimed_nodes_at
            .map(|t| format!("{:.2}h", (t - tm.sent_at) as f64 / 3600.0))
            .unwrap_or_else(|| {
                if tm.kind == "PUBLIC" {
                    "3d+12h清".into()
                } else {
                    "超期清".into()
                }
            });
        let route_desc = tm
            .delivered_at
            .iter()
            .map(|(n, t)| format!("{}@{:.1}h", n.name(), (*t - tm.sent_at) as f64 / 3600.0))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "{:<16} {:<10} {:<10} {:<10} {:<10} {:<12} {}",
            tm.label,
            tm.phase,
            fmt_t(tm.sent_at),
            max_deliv_h,
            ack_h,
            rec_h,
            route_desc
        );
    }

    // Aggregate comparison summary: Normal A<->B vs Disaster A<->B
    println!("\n================ 端到端跨双骨干（A<->B 3跳）延迟对比分析 ================");
    let a2b_normal: Vec<f64> = tracked
        .iter()
        .filter(|m| m.phase == "正常阶段" && (m.label == "S1-A2B" || m.label == "S1-B2A"))
        .filter_map(|m| m.delivered_at.values().max().map(|t| (*t - m.sent_at) as f64 / 3600.0))
        .collect();
    let a2b_fault: Vec<f64> = tracked
        .iter()
        .filter(|m| (m.phase == "丢盘灾备" || m.phase == "单骨干降级") && (m.label.contains("A2B") || m.label.contains("B2A")))
        .filter_map(|m| m.delivered_at.values().max().map(|t| (*t - m.sent_at) as f64 / 3600.0))
        .collect();
    let a2b_post: Vec<f64> = tracked
        .iter()
        .filter(|m| m.phase == "恢复后基准")
        .filter_map(|m| m.delivered_at.values().max().map(|t| (*t - m.sent_at) as f64 / 3600.0))
        .collect();
    let avg = |xs: &[f64]| if xs.is_empty() { 0.0 } else { xs.iter().sum::<f64>() / xs.len() as f64 };
    println!(
        "  1. 正常双盘基准 (S1-A2B / S1-B2A): 平均送达 {:.2}h（范围 {:.2}h .. {:.2}h）",
        avg(&a2b_normal),
        a2b_normal.iter().cloned().fold(f64::INFINITY, f64::min),
        a2b_normal.iter().cloned().fold(0.0, f64::max)
    );
    println!(
        "  2. 丢盘灾备期间 (S2-F1-A2B / S2-F2-B2A / S2-DEG-A2B): 平均送达 {:.2}h（范围 {:.2}h .. {:.2}h）",
        avg(&a2b_fault),
        a2b_fault.iter().cloned().fold(f64::INFINITY, f64::min),
        a2b_fault.iter().cloned().fold(0.0, f64::max)
    );
    println!(
        "  3. 恢复新盘后基准 (S2-POST-A2B / S2-POST-B2A): 平均送达 {:.2}h（范围 {:.2}h .. {:.2}h）",
        avg(&a2b_post),
        a2b_post.iter().cloned().fold(f64::INFINITY, f64::min),
        a2b_post.iter().cloned().fold(0.0, f64::max)
    );
    println!("\nALL CHECKPOINTS PASSED: 4节点多跳投递、回执签收、负载回收、超期清理、丢盘换新灾备、单骨干降级与骨干 U 盘防饥饿轮询调度全部验收通过。");
    Ok(())
}
