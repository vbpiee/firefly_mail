//! 投递总账（Oracle）：独立于被测代码记录每封邮件的期望收件人，并在每次同步 / 登录后
//! 从各节点数据库只读观测送达、回执与公共邮件到达，持续校验不变量。

use crate::profile::*;
use crate::traffic::Plan;
use crate::world::{NodeKind, World};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct MailRec {
    pub plan: usize,
    pub mail_id: String,
    pub sender: usize,
    pub recipients: Vec<usize>,
    pub public: bool,
    pub sent_at: u64,
    pub created_at: u64,
    pub expires_at: u64,
    pub payload_bytes: u64,
    pub class: &'static str,
    pub cross: bool,
    pub urgent: bool,
    pub sybil: bool,
    pub burst: bool,
    pub clock_skewed: bool,
    pub body_hash: [u8; 32],
    /// 收件身份 -> (首次送达模拟时间, 送达时节点纪元)
    pub delivered: BTreeMap<usize, (u64, u32)>,
    pub acked: BTreeMap<usize, u64>,
    pub all_acked_at: Option<u64>,
    pub reclaimed_at: Option<u64>,
    pub public_seen: BTreeMap<usize, u64>,
    /// 发件人所在节点在送达前被损毁（个人存档随电脑丢失，仅统计投递不统计存档）
    pub sender_lost: bool,
}

impl MailRec {
    pub fn deadline(&self) -> u64 {
        self.expires_at + firefly_mail::protocol::EXPIRY_GRACE_SECS
    }
    /// 是否纳入正常 SLO：非女巫、发件时钟正常。
    pub fn in_slo(&self) -> bool {
        !self.sybil && !self.clock_skewed
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct SyncMetric {
    pub at: u64,
    pub drive: String,
    pub node: String,
    pub core_drive: bool,
    pub core_node: bool,
    pub wall_ms: f64,
    pub sent: usize,
    pub received: usize,
    pub admitted: usize,
    pub deferred: usize,
    pub expired_pruned: usize,
    pub clicks: u32,
    pub drive_payload_bytes: u64,
    pub drive_total_bytes: u64,
    pub ok: bool,
    pub expected_fault: bool,
    pub rejected_summary: String,
    pub error: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Violation {
    pub at: u64,
    pub kind: String,
    pub detail: String,
}

#[derive(Default)]
pub struct Ledger {
    pub mails: Vec<MailRec>,
    pub by_id: HashMap<String, usize>,
    pub violations: Vec<Violation>,
    pub violation_counts: BTreeMap<String, u64>,
    pub syncs: Vec<SyncMetric>,
    pub rejections_core: BTreeMap<String, u64>,
    pub rejections_firefly: BTreeMap<String, u64>,
    pub compose_failures: BTreeMap<String, u64>,
    pub skipped_sends: u64,
    pub receipt_checked: Vec<HashSet<(String, String)>>,
    pub public_checked: Vec<HashSet<String>>,
    pub duplicate_deliveries: u64,
    pub station_closed: u64,
    pub sync_errors: BTreeMap<String, u64>,
}

impl Ledger {
    pub fn new(nodes: usize) -> Self {
        Self { receipt_checked: vec![HashSet::new(); nodes], public_checked: vec![HashSet::new(); nodes], ..Default::default() }
    }

    pub fn violate(&mut self, at: u64, kind: &str, detail: String) {
        let n = self.violation_counts.entry(kind.to_string()).or_default();
        *n += 1;
        if *n <= 30 {
            self.violations.push(Violation { at, kind: kind.into(), detail });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register(&mut self, plan_idx: usize, plan: &Plan, mail_id: String, created_at: u64, expires_at: u64, payload_bytes: u64, body_hash: [u8; 32], skewed: bool) {
        let rec = MailRec {
            plan: plan_idx,
            mail_id: mail_id.clone(),
            sender: plan.sender,
            recipients: plan.recipients.clone(),
            public: plan.public,
            sent_at: plan.at,
            created_at,
            expires_at,
            payload_bytes,
            class: plan.class,
            cross: plan.cross,
            urgent: plan.urgent,
            sybil: plan.sybil,
            burst: plan.burst,
            clock_skewed: skewed,
            body_hash,
            delivered: BTreeMap::new(),
            acked: BTreeMap::new(),
            all_acked_at: None,
            reclaimed_at: None,
            public_seen: BTreeMap::new(),
            sender_lost: false,
        };
        self.by_id.insert(mail_id, self.mails.len());
        self.mails.push(rec);
    }

    /// 在节点 `n` 上发生了一次由账号 `actor` 触发的解锁处理（同步或登录）后观测。
    pub fn observe(&mut self, w: &mut World, n: usize, actor: Option<usize>, now: u64) -> Result<()> {
        if !w.nodes[n].up(now) {
            return Ok(());
        }
        let c = w.nodes[n].obs()?;
        let epoch = w.nodes[n].epoch;
        let actor_acct = actor.map(|a| w.accounts[a].account_id.clone());
        // 1. 新送达（inbox_metadata）——锁屏零签收：只有本次解锁的账号可以出现新收件
        {
            let mut st = c.prepare(
                "SELECT rowid, account_id, mail_id, owner_fp FROM inbox_metadata WHERE rowid > ?1 AND origin='INBOX' ORDER BY rowid",
            )?;
            let rows: Vec<(i64, String, String, String)> = st
                .query_map([w.nodes[n].seen_inbox], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (rowid, acct, mail_id, fp) in rows {
                w.nodes[n].seen_inbox = w.nodes[n].seen_inbox.max(rowid);
                if actor_acct.as_ref().is_some_and(|x| *x != acct) {
                    self.violate(now, "锁屏零签收", format!("{} 上账号 {} 未解锁却新增收件 {}", w.nodes[n].name, acct, &mail_id[..12]));
                }
                let Some(&m) = self.by_id.get(&mail_id) else { continue };
                let Some(&ident) = w.fp_index.get(&fp) else { continue };
                let rec = &mut self.mails[m];
                if !rec.recipients.contains(&ident) {
                    self.violate(now, "错投", format!("{} 送达给非收件人 {}", &mail_id[..12], w.identity_label(ident)));
                    continue;
                }
                match rec.delivered.get(&ident) {
                    Some((_, e)) if *e == epoch => self.duplicate_deliveries += 1,
                    Some(_) => {}
                    None => {
                        rec.delivered.insert(ident, (now, epoch));
                    }
                }
            }
        }
        // 2. 本机身份签发的回执必须对应已送达（防止未解密先签收）
        {
            let mut st = c.prepare(
                "SELECT mail_id, receiver_fp FROM receipts WHERE receiver_fp IN (SELECT pk_fp FROM identities)",
            )?;
            let rows: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            for key in rows {
                if self.receipt_checked[n].contains(&key) {
                    continue;
                }
                let (mail_id, fp) = &key;
                if let (Some(&m), Some(&ident)) = (self.by_id.get(mail_id), w.fp_index.get(fp)) {
                    if w.ids[ident].node == n && !self.mails[m].delivered.contains_key(&ident) {
                        self.violate(now, "未送达先签收", format!("{} 对 {} 的回执早于送达", w.identity_label(ident), &mail_id[..12]));
                    }
                }
                self.receipt_checked[n].insert(key);
            }
        }
        // 3. 发件人侧回执证据
        {
            let mut st = c.prepare("SELECT rowid, mail_id, receiver_fp FROM sender_evidence WHERE rowid > ?1 ORDER BY rowid")?;
            let rows: Vec<(i64, String, String)> = st
                .query_map([w.nodes[n].seen_evidence], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (rowid, mail_id, fp) in rows {
                w.nodes[n].seen_evidence = w.nodes[n].seen_evidence.max(rowid);
                let (Some(&m), Some(&ident)) = (self.by_id.get(&mail_id), w.fp_index.get(&fp)) else { continue };
                let rec = &mut self.mails[m];
                rec.acked.entry(ident).or_insert(now);
                if rec.all_acked_at.is_none() && rec.recipients.iter().all(|r| rec.acked.contains_key(r)) {
                    rec.all_acked_at = Some(now);
                }
                if !rec.delivered.contains_key(&ident) {
                    self.violate(now, "回执早于送达", format!("{} 收到 {} 的回执但总账无送达记录", &mail_id[..12], w.identity_label(ident)));
                }
            }
        }
        // 4. 公共邮件到达（必须带载荷才算真正可见）
        {
            let mut st = c.prepare(
                "SELECT a.mail_id FROM public_arrivals a JOIN relay r ON r.mail_id=a.mail_id WHERE r.payload IS NOT NULL",
            )?;
            let rows: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            for mail_id in rows {
                if self.public_checked[n].insert(mail_id.clone()) {
                    if let Some(&m) = self.by_id.get(&mail_id) {
                        self.mails[m].public_seen.entry(n).or_insert(now);
                    }
                }
            }
        }
        Ok(())
    }

    /// 每日检查：已集齐回执的邮件是否已从所有在线骨干节点中转池与所有在役 U 盘回收载荷。
    pub fn check_reclaim(&mut self, w: &World, now: u64, drive_carry: &HashMap<String, HashSet<usize>>) -> Result<()> {
        let mut core_payload: HashSet<String> = HashSet::new();
        for &n in &w.core_nodes {
            if !w.nodes[n].up(now) {
                continue;
            }
            let c = w.nodes[n].obs()?;
            let mut st = c.prepare("SELECT mail_id FROM relay WHERE payload IS NOT NULL")?;
            for id in st.query_map([], |r| r.get::<_, String>(0))? {
                core_payload.insert(id?);
            }
        }
        for (i, rec) in self.mails.iter_mut().enumerate() {
            if rec.reclaimed_at.is_some() || rec.all_acked_at.is_none() {
                continue;
            }
            let on_drive = drive_carry.values().any(|s| s.contains(&i));
            if !on_drive && !core_payload.contains(&rec.mail_id) {
                rec.reclaimed_at = Some(now);
            }
        }
        Ok(())
    }
}

pub fn percentile(xs: &mut [f64], q: f64) -> f64 {
    if xs.is_empty() {
        return f64::NAN;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let rank = ((q / 100.0) * (xs.len() as f64 - 1.0)).round() as usize;
    xs[rank.min(xs.len() - 1)]
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct DeliveryStats {
    pub mails: usize,
    pub recipient_slots: usize,
    pub delivered_in_time: usize,
    pub delivered_late: usize,
    pub undelivered: usize,
    pub ratio: f64,
    pub delivered_mails: usize,
    pub ack_eligible_mails: usize,
    pub acked_mails: usize,
    pub ack_ratio: f64,
    pub p50_h: f64,
    pub p95_h: f64,
    pub p99_h: f64,
    pub max_h: f64,
    pub ack_p95_h: f64,
}

pub fn delivery_stats<'a>(mails: impl Iterator<Item = &'a MailRec>) -> DeliveryStats {
    let mut s = DeliveryStats::default();
    let mut lat = vec![];
    let mut ack_lat = vec![];
    for m in mails {
        if m.public {
            continue;
        }
        s.mails += 1;
        let mut all_in_time = true;
        for r in &m.recipients {
            s.recipient_slots += 1;
            match m.delivered.get(r) {
                Some((t, _)) if *t <= m.deadline() => {
                    s.delivered_in_time += 1;
                    lat.push((*t - m.sent_at) as f64 / HOUR as f64);
                }
                Some(_) => {
                    s.delivered_late += 1;
                    all_in_time = false;
                }
                None => {
                    s.undelivered += 1;
                    all_in_time = false;
                }
            }
        }
        if all_in_time {
            s.delivered_mails += 1;
            if !m.sender_lost {
                s.ack_eligible_mails += 1;
                if let Some(t) = m.all_acked_at {
                    if t <= m.deadline() {
                        s.acked_mails += 1;
                        ack_lat.push((t - m.sent_at) as f64 / HOUR as f64);
                    }
                }
            }
        }
    }
    s.ratio = if s.recipient_slots == 0 { 1.0 } else { s.delivered_in_time as f64 / s.recipient_slots as f64 };
    s.ack_ratio = if s.ack_eligible_mails == 0 { 1.0 } else { s.acked_mails as f64 / s.ack_eligible_mails as f64 };
    s.p50_h = percentile(&mut lat, 50.0);
    s.p95_h = percentile(&mut lat, 95.0);
    s.p99_h = percentile(&mut lat, 99.0);
    s.max_h = lat.iter().cloned().fold(f64::NAN, f64::max);
    s.ack_p95_h = percentile(&mut ack_lat, 95.0);
    s
}

pub fn node_kind_name(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Core => "骨干节点",
        NodeKind::Firefly => "萤火节点",
    }
}
