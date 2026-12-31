//! 萤火之光 · 运营级回归测试（ops_regression）
//!
//! 以「真实运营环境」为模型的离散事件仿真 + 全真代码路径回归：
//! - 2–3 个骨干节点（独立 SQLite 库、管理员 + 驻站用户），骨干节点之间多块骨干 U 盘往返；
//! - 每个骨干区域若干萤火家庭（每户 1–3 个本地账号、可多身份、同机委托共用萤火 U 盘），
//!   部分家庭持有第二块萤火 U 盘去相邻骨干节点（多归属冗余）；
//! - 泊松流量 + 突发日 + 真实附件体积分布（文本/图片/音频/视频）+ 多收件人 + 公共邮件 + 加急；
//! - 故障注入：丢盘、骨干停机、骨干整机损毁后用助记词重建、时钟异常、介质位翻转、
//!   女巫泛洪、子进程 SIGKILL 断电（含「新代已写完、COMMIT 未切换」最危险窗口）；
//! - 定向探针：跨进程并发写互斥、旧代克隆盘防回退、满载内存峰值；
//! - 独立总账（Oracle）持续校验：锁屏零签收、错投、未送达先签收、送达/回执/回收时延、
//!   超期残留、个人存档完整性，最后按 SLO 出具验收报告（Markdown + JSON + CSV）。
//!
//! 运行：
//!   cargo run --release --example ops_regression -- --profile smoke
//!   cargo run --release --example ops_regression -- --profile standard
//!   cargo run --release --example ops_regression -- --profile stress [--policy tuned]
//!   cargo run --release --example ops_regression -- --profile smoke --realfs   # macOS 真实 FAT32/ExFAT 镜像

#![allow(dead_code)]

mod ledger;
mod probes;
mod profile;
mod realfs;
mod traffic;
mod world;

use anyhow::Result;
use ledger::{delivery_stats, percentile, DeliveryStats, Ledger, SyncMetric};
use probes::{check, Check, CrashMode, CrashRecord, MemoryProbe, Status};
use profile::*;
use rand::Rng;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap, HashSet},
    fmt::Write as _,
    fs,
    path::PathBuf,
    time::Instant,
};
use traffic::{Plan, Prepared};
use world::{desktop_sync, inspect_drive, inspect_relay, parse_rejections, NodeKind, World};

#[derive(Clone, Debug)]
enum Ev {
    Send(usize),
    Sync { d: usize, n: usize },
    Daily(u64),
    Login(usize),
    Fault(usize),
    Restore(usize),
    Commission { label: String, a: usize, b: usize, core: bool },
    Probe(u8),
    Crash(usize),
    End,
}

struct Sched {
    heap: BinaryHeap<Reverse<(u64, u64)>>,
    evs: Vec<Ev>,
}

impl Sched {
    fn push(&mut self, t: u64, e: Ev) {
        self.evs.push(e);
        let seq = (self.evs.len() - 1) as u64;
        self.heap.push(Reverse((t, seq)));
    }
    fn pop(&mut self) -> Option<(u64, Ev)> {
        self.heap.pop().map(|Reverse((t, s))| (t, self.evs[s as usize].clone()))
    }
}

fn fmt_t(t: u64) -> String {
    let dt = t.saturating_sub(T0);
    format!("D{:02} {:02}:{:02}", dt / DAY, (dt % DAY) / HOUR, (dt % HOUR) / 60)
}

#[derive(Clone, Debug, serde::Serialize)]
struct TimelineEntry {
    at: String,
    event: String,
}

#[derive(Clone, Debug, serde::Serialize)]
struct DailySnapshot {
    day: u64,
    node: String,
    relay_rows: u64,
    relay_active: u64,
    relay_payload_mib: f64,
    untrusted_active: u64,
    wait_unlock: u64,
    db_mib: f64,
}

#[derive(Clone, Debug, serde::Serialize)]
struct DriveSnapshot {
    day: u64,
    drive: String,
    generation: u64,
    carry: usize,
    evidence: usize,
    payload_mib: f64,
    total_mib: f64,
    orphans: usize,
}

struct Runner {
    w: World,
    l: Ledger,
    s: Sched,
    plans: Vec<Plan>,
    prepared: HashMap<usize, Prepared>,
    threads: usize,
    verbose: bool,
    timeline: Vec<TimelineEntry>,
    crash_pending: Vec<CrashMode>,
    crashes: Vec<CrashRecord>,
    checks: Vec<Check>,
    mem: Option<MemoryProbe>,
    daily: Vec<DailySnapshot>,
    drive_daily: Vec<DriveSnapshot>,
    fault_windows: Vec<(u64, u64, String)>,
    replaced: HashSet<String>,
    rebuilt_nodes: HashSet<usize>,
    bitflip_notes: Vec<String>,
    bitflipped_drives: HashSet<String>,
    end: u64,
}

impl Runner {
    fn note(&mut self, t: u64, msg: String) {
        println!("[{}] {}", fmt_t(t), msg);
        self.timeline.push(TimelineEntry { at: fmt_t(t), event: msg });
    }

    fn schedule_trips(&mut self, d: usize, from: u64) {
        let p = self.w.p.clone();
        let end = self.end - HOUR;
        let first_day = from.saturating_sub(T0) / DAY;
        let (a, b, core) = (self.w.drives[d].a, self.w.drives[d].b, self.w.drives[d].core);
        let mut loc = a;
        for day in first_day..p.total_days {
            let deps = if core { &p.core_departures } else { &p.firefly_departures };
            for &dep in deps {
                let t = T0 + day * DAY + dep * HOUR + self.w.rng.gen_range(0..1800);
                if t < from || t >= end {
                    continue;
                }
                if core {
                    let travel = self.w.rng.gen_range(p.core_travel_h.0..=p.core_travel_h.1) * HOUR;
                    self.s.push(t, Ev::Sync { d, n: loc });
                    loc = if loc == a { b } else { a };
                    if t + travel < end {
                        self.s.push(t + travel, Ev::Sync { d, n: loc });
                    }
                } else {
                    if self.w.rng.gen_bool(p.skip_trip_prob) {
                        continue;
                    }
                    let travel = self.w.rng.gen_range(p.firefly_travel_h.0..=p.firefly_travel_h.1) * HOUR;
                    let back = travel + self.w.rng.gen_range(0..HOUR);
                    self.s.push(t, Ev::Sync { d, n: a });
                    if t + travel < end {
                        self.s.push(t + travel, Ev::Sync { d, n: b });
                    }
                    if t + travel + back < end {
                        self.s.push(t + travel + back, Ev::Sync { d, n: a });
                    }
                }
            }
        }
    }

    fn record_sync(&mut self, d: usize, n: usize, now: u64, res: &Result<world::SyncOutcome>) {
        let ins = inspect_drive(&self.w.drives[d].root).unwrap_or_default();
        let (ok, error, sm) = match res {
            Ok(o) => (true, String::new(), Some(o)),
            Err(e) => (false, format!("{e:#}"), None),
        };
        if let Some(o) = sm {
            self.w.drives[d].last_sync_ms = o.wall_ms;
            let target = if self.w.nodes[n].kind == NodeKind::Core { &mut self.l.rejections_core } else { &mut self.l.rejections_firefly };
            parse_rejections(&o.summary.rejected_summary, target);
        }
        self.w.drives[d].syncs += 1;
        self.w.drives[d].last_sync_at = now;
        let expected_fault = !ok
            && self.bitflipped_drives.contains(&self.w.drives[d].label)
            && (error.contains("只读") || error.contains("read-only") || error.contains("ReadOnly"));
        self.l.syncs.push(SyncMetric {
            at: now,
            drive: self.w.drives[d].label.clone(),
            node: self.w.nodes[n].name.clone(),
            core_drive: self.w.drives[d].core,
            core_node: self.w.nodes[n].kind == NodeKind::Core,
            wall_ms: sm.map_or(0.0, |o| o.wall_ms),
            sent: sm.map_or(0, |o| o.summary.sent),
            received: sm.map_or(0, |o| o.summary.received),
            admitted: sm.map_or(0, |o| o.summary.admitted),
            deferred: sm.map_or(0, |o| o.summary.deferred),
            expired_pruned: sm.map_or(0, |o| o.summary.expired_pruned),
            clicks: sm.map_or(0, |o| o.clicks),
            drive_payload_bytes: ins.payload_bytes,
            drive_total_bytes: ins.total_bytes,
            ok,
            expected_fault,
            rejected_summary: sm.map_or_else(String::new, |o| o.summary.rejected_summary.clone()),
            error,
        });
    }

    fn do_sync(&mut self, d: usize, n: usize, now: u64) -> Result<()> {
        if !self.w.drives[d].active || self.w.drives[d].bricked {
            return Ok(());
        }
        if !self.w.nodes[n].up(now) {
            self.l.station_closed += 1;
            return Ok(());
        }
        // 断电注入：先在子进程中执行并 SIGKILL，再以正常同步作为「重新插盘」恢复
        let mut crash: Option<CrashRecord> = None;
        if let Some(mode) = self.crash_pending.first().copied() {
            if !self.w.drives[d].label.starts_with("PROBE") && !self.w.drives[d].label.starts_with("SYBIL") {
                self.crash_pending.remove(0);
                let rec = probes::crash_sync(&mut self.w, d, n, now, mode)?;
                self.note(
                    now,
                    format!(
                        "断电注入 {:?} @ {} / {}：killed={} gen {}→{} read_only={}",
                        mode, rec.drive, rec.node, rec.killed, rec.gen_before, rec.gen_after_crash, rec.read_only_after_crash
                    ),
                );
                crash = Some(rec);
            }
        }
        let op = self.w.nodes[n].operator;
        let local = self.w.nodes[n].local_now(now);
        let res = {
            let node = self.w.nodes[n].node()?;
            desktop_sync(node, self.w.accounts[op].session.as_ref().unwrap(), &self.w.drives[d].root, local)
        };
        if self.verbose {
            match &res {
                Ok(o) => println!(
                    "[{}] SYNC {:<8} @ {:<4} gen={} sent={} recv={} admit={} defer={} prune={} {:.0}ms {}",
                    fmt_t(now), self.w.drives[d].label, self.w.nodes[n].name, o.summary.generation, o.summary.sent, o.summary.received,
                    o.summary.admitted, o.summary.deferred, o.summary.expired_pruned, o.wall_ms, o.summary.rejected_summary
                ),
                Err(e) => println!("[{}] SYNC {:<8} @ {:<4} ERROR {e:#}", fmt_t(now), self.w.drives[d].label, self.w.nodes[n].name),
            }
        }
        self.record_sync(d, n, now, &res);
        if let Some(mut rec) = crash {
            rec.recovered = res.is_ok();
            rec.recovery_error = res.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
            let ins = inspect_drive(&self.w.drives[d].root).unwrap_or_default();
            rec.orphans_after = ins.orphan_dirs;
            rec.orphan_bytes_after = ins.orphan_bytes;
            self.crashes.push(rec);
        }
        if let Err(e) = &res {
            let msg = format!("{e:#}");
            let key: String = msg.chars().take(48).collect();
            *self.l.sync_errors.entry(key).or_default() += 1;
            if (msg.contains("只读") || msg.contains("read-only") || msg.contains("ReadOnly")) && !self.w.drives[d].bricked {
                self.w.drives[d].bricked = true;
                let label = self.w.drives[d].label.clone();
                self.note(now, format!("{label} 介质进入只读降级，无法继续同步，24h 后由主人换新盘"));
                let (a, b, core) = (self.w.drives[d].a, self.w.drives[d].b, self.w.drives[d].core);
                self.s.push(now + DAY, Ev::Commission { label: format!("{label}#r"), a, b, core });
            }
        }
        self.l.observe(&mut self.w, n, Some(op), now)?;
        Ok(())
    }

    fn do_send(&mut self, idx: usize, now: u64) -> Result<()> {
        let plan = self.plans[idx].clone();
        let n = self.w.ids[plan.sender].node;
        let Some(prep) = self.prepared.remove(&idx) else {
            *self.l.compose_failures.entry("预计算失败".into()).or_default() += 1;
            return Ok(());
        };
        if !self.w.nodes[n].up(now) {
            self.l.skipped_sends += 1;
            return Ok(());
        }
        let a = self.w.ids[plan.sender].account;
        let local = self.w.nodes[n].local_now(now);
        let res = {
            let node = self.w.nodes[n].node()?;
            node.compose(self.w.accounts[a].session.as_ref().unwrap(), &prep.header, &prep.payload, &prep.body, local)
        };
        match res {
            Ok(()) => {
                let skewed = self.w.nodes[n].clock_skewed(now);
                self.l.register(idx, &plan, prep.header.mail_id.clone(), prep.header.created_at, prep.header.expires_at, prep.payload.len() as u64, prep.body_hash, skewed);
                // 同账号双分身：与桌面端一致，发信后仅处理当前已解锁账号的待收队列（不影响同机其他未解锁账号）
                if let Some(node) = self.w.nodes[n].node.as_ref() {
                    if let Some(s) = self.w.accounts[a].session.as_ref() {
                        let _ = node.process_unlocked(s, local);
                    }
                }
                self.l.observe(&mut self.w, n, Some(a), now)?;
            }
            Err(e) => {
                let key: String = format!("{e}").chars().take(40).collect();
                *self.l.compose_failures.entry(key).or_default() += 1;
            }
        }
        Ok(())
    }

    fn do_login(&mut self, a: usize, now: u64) -> Result<()> {
        let n = self.w.accounts[a].node;
        if !self.w.nodes[n].up(now) || self.w.accounts[a].session.is_none() {
            return Ok(());
        }
        let local = self.w.nodes[n].local_now(now);
        {
            let node = self.w.nodes[n].node()?;
            // 真实解锁（Argon2id）+ 处理待收队列，与桌面端登录流程一致
            let user = self.w.accounts[a].username.clone();
            match node.unlock(&user, world::PASSWORD) {
                Ok(s) => {
                    let _ = node.process_unlocked(&s, local);
                    self.w.accounts[a].session = Some(s);
                }
                Err(e) => {
                    *self.l.sync_errors.entry(format!("登录失败 {e}")).or_default() += 1;
                    return Ok(());
                }
            }
        }
        self.w.accounts[a].logins.push(now);
        self.l.observe(&mut self.w, n, Some(a), now)
    }

    fn do_daily(&mut self, day: u64, now: u64) -> Result<()> {
        // 1. 预计算当天发信（并行 PoW）
        let idxs: Vec<usize> = (0..self.plans.len()).filter(|&i| (self.plans[i].at - T0) / DAY == day).collect();
        if !idxs.is_empty() {
            let t = Instant::now();
            let out = traffic::prepare_batch(&self.w, &self.plans, &idxs, self.threads);
            for (i, r) in out {
                match r {
                    Ok(p) => {
                        self.prepared.insert(i, p);
                    }
                    Err(e) => {
                        let key: String = format!("预计算: {e}").chars().take(40).collect();
                        *self.l.compose_failures.entry(key).or_default() += 1;
                    }
                }
            }
            println!("[{}] 预计算第 {day} 天 {} 封邮件（PoW）用时 {:.1}s", fmt_t(now), idxs.len(), t.elapsed().as_secs_f64());
        }
        // 2. 当天登录
        for a in 0..self.w.accounts.len() {
            let acc = &self.w.accounts[a];
            if acc.sybil || (acc.operator && self.w.nodes[acc.node].kind == NodeKind::Firefly) {
                continue;
            }
            for slot in [9u64, 19] {
                if self.w.rng.gen_bool(self.w.p.login_prob) {
                    let t = now + slot * HOUR + self.w.rng.gen_range(0..3 * HOUR);
                    self.s.push(t, Ev::Login(a));
                }
            }
        }
        // 3. 每日快照与回收观测
        let mut drive_carry: HashMap<String, HashSet<usize>> = HashMap::new();
        for d in 0..self.w.drives.len() {
            if !self.w.drives[d].active || self.w.drives[d].bricked {
                continue;
            }
            if let Ok(ins) = inspect_drive(&self.w.drives[d].root) {
                let set: HashSet<usize> = ins.carry_ids.iter().filter_map(|id| self.l.by_id.get(id).copied()).collect();
                drive_carry.insert(self.w.drives[d].label.clone(), set);
                self.drive_daily.push(DriveSnapshot {
                    day,
                    drive: self.w.drives[d].label.clone(),
                    generation: ins.generation,
                    carry: ins.carry,
                    evidence: ins.evidence,
                    payload_mib: ins.payload_bytes as f64 / MIB as f64,
                    total_mib: ins.total_bytes as f64 / MIB as f64,
                    orphans: ins.orphan_dirs,
                });
            }
        }
        for n in 0..self.w.nodes.len() {
            if !self.w.nodes[n].up(now) {
                continue;
            }
            if let Ok(r) = inspect_relay(&self.w.nodes[n], now) {
                self.daily.push(DailySnapshot {
                    day,
                    node: self.w.nodes[n].name.clone(),
                    relay_rows: r.rows,
                    relay_active: r.active_payload,
                    relay_payload_mib: r.payload_bytes as f64 / MIB as f64,
                    untrusted_active: r.untrusted_active,
                    wait_unlock: r.wait_unlock,
                    db_mib: r.db_bytes as f64 / MIB as f64,
                });
            }
        }
        self.l.check_reclaim(&self.w, now, &drive_carry)?;
        let st = delivery_stats(self.l.mails.iter().filter(|m| m.in_slo()));
        println!(
            "[{}] 日报 D{day:02}: 已发 {} 封 | 私信送达 {}/{} | 已集齐回执 {} | 同步 {} 次（失败 {}）| 违规 {}",
            fmt_t(now),
            self.l.mails.len(),
            st.delivered_in_time,
            st.recipient_slots,
            st.acked_mails,
            self.l.syncs.len(),
            self.l.syncs.iter().filter(|s| !s.ok).count(),
            self.l.violation_counts.values().sum::<u64>()
        );
        Ok(())
    }

    fn do_fault(&mut self, i: usize, now: u64) -> Result<()> {
        let f = self.w.p.faults[i].clone();
        match f {
            Fault::LoseDrive { label, replace_after_h, .. } => {
                let Some(d) = self.w.drive_by_label(&label) else {
                    self.note(now, format!("丢盘 {label}：未找到在役 U 盘，跳过"));
                    return Ok(());
                };
                self.w.drives[d].active = false;
                let carry = inspect_drive(&self.w.drives[d].root).map(|x| x.carry).unwrap_or(0);
                self.note(now, format!("丢盘：{label} 在途丢失（盘上 CARRY {carry} 封）"));
                self.fault_windows.push((now, now + replace_after_h.unwrap_or(72) * HOUR + 2 * DAY, format!("丢盘 {label}")));
                if let Some(h) = replace_after_h {
                    let (a, b, core) = (self.w.drives[d].a, self.w.drives[d].b, self.w.drives[d].core);
                    self.s.push(now + h * HOUR, Ev::Commission { label: format!("{label}#2"), a, b, core });
                }
            }
            Fault::CoreOutage { core, hours, .. } => {
                let n = self.w.core_nodes[core];
                self.w.nodes[n].down_until = now + hours * HOUR;
                self.note(now, format!("骨干停机：{} 停机 {hours}h", self.w.nodes[n].name));
                self.fault_windows.push((now, now + hours * HOUR + 2 * DAY, format!("{} 停机", self.w.nodes[n].name)));
            }
            Fault::CoreRebuild { core, down_h, .. } => {
                let n = self.w.core_nodes[core];
                let r = inspect_relay(&self.w.nodes[n], now).unwrap_or_default();
                self.w.destroy_core(n)?;
                for m in &mut self.l.mails {
                    if self.w.ids[m.sender].node == n {
                        m.sender_lost = true;
                    }
                }
                self.note(now, format!("骨干整机损毁：{} 数据库全部丢失（中转池 {} 条 / {:.1} MiB），{down_h}h 后重建", self.w.nodes[n].name, r.rows, r.payload_bytes as f64 / MIB as f64));
                self.s.push(now + down_h * HOUR, Ev::Restore(n));
                self.fault_windows.push((now, now + down_h * HOUR + 3 * DAY, format!("{} 重建", self.w.nodes[n].name)));
                self.rebuilt_nodes.insert(n);
            }
            Fault::Clock { household, hours, mode, .. } => {
                let n = self.w.households[household].node;
                self.note(now, format!("时钟异常：{} 本机时钟 {:?}，持续 {hours}h", self.w.nodes[n].name, mode));
            }
            Fault::Sybil { household, identities, mails_each, .. } => {
                let n = self.w.households[household].node;
                let core = self.w.households[household].home_core;
                let acct = self.w.nodes[n].accounts.iter().copied().find(|&a| self.w.accounts[a].sybil).unwrap();
                let members: Vec<String> = self.w.accounts[acct].identities.iter().map(|&i| self.w.ids[i].card.pk_fp.clone()).collect();
                let d = self.w.create_firefly_drive_with(&format!("SYBIL{household}"), n, core, acct, members)?;
                self.schedule_trips(d, now + HOUR);
                self.note(now, format!("女巫泛洪：{} 上出现 {identities} 个陌生身份、各发 {mails_each} 封，经自建萤火 U 盘涌入 {}", self.w.nodes[n].name, self.w.nodes[core].name));
                self.fault_windows.push((now, now + 3 * DAY, "女巫泛洪".into()));
            }
            Fault::BitFlip { label, .. } => {
                let Some(d) = self.w.drive_by_label(&label) else { return Ok(()) };
                let what = probes::bit_flip(&self.w.drives[d].root)?;
                let meta = firefly_mail::media::recover_meta(&self.w.drives[d].root);
                let rec = firefly_mail::media::recover(&self.w.drives[d].root);
                let msg = format!(
                    "位翻转：{label} {what}；recover_meta={}；recover={}",
                    meta.as_ref().map(|m| format!("gen={} read_only={}", m.commit.generation, m.read_only)).unwrap_or_else(|e| format!("错误 {e}")),
                    rec.as_ref().map(|m| format!("gen={} read_only={}", m.commit.generation, m.read_only)).unwrap_or_else(|e| format!("错误 {e}"))
                );
                self.bitflip_notes.push(msg.clone());
                self.bitflipped_drives.insert(label.clone());
                self.note(now, msg);
            }
        }
        Ok(())
    }

    fn run(&mut self) -> Result<()> {
        while let Some((now, ev)) = self.s.pop() {
            match ev {
                Ev::End => break,
                Ev::Send(i) => self.do_send(i, now)?,
                Ev::Sync { d, n } => self.do_sync(d, n, now)?,
                Ev::Daily(day) => self.do_daily(day, now)?,
                Ev::Login(a) => self.do_login(a, now)?,
                Ev::Fault(i) => self.do_fault(i, now)?,
                Ev::Restore(n) => {
                    let notes = self.w.rebuild_core(n, now)?;
                    self.note(now, format!("{} 以新数据库重建完成：账号重注册、助记词恢复身份、重新授权骨干 U 盘 {}", self.w.nodes[n].name, notes.join("；")));
                    self.l.receipt_checked[n].clear();
                    self.l.public_checked[n].clear();
                    self.l.observe(&mut self.w, n, None, now)?;
                }
                Ev::Commission { label, a, b, core } => {
                    let d = if core { self.w.create_core_drive(&label, a, b)? } else { self.w.create_firefly_drive(&label, a, b)? };
                    self.replaced.insert(label.clone());
                    self.note(now, format!("启用替换盘 {label}"));
                    self.schedule_trips(d, now + 30 * 60);
                }
                Ev::Probe(1) => {
                    let c = probes::lock_probe(&mut self.w, &mut self.l, now)?;
                    self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                    self.checks.push(c);
                    for c in probes::rollback_probe(&mut self.w, &mut self.l, now)? {
                        self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                        self.checks.push(c);
                    }
                    let c = probes::evidence_cold_probe(&self.w.root, now)?;
                    self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                    self.checks.push(c);
                    let c = probes::public_evidence_probe(&self.w.root, now)?;
                    self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                    self.checks.push(c);
                    if self.w.realfs {
                        let c = probes::disk_oscillation_probe(&self.w.root, now)?;
                        self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                        self.checks.push(c);
                    }
                }
                Ev::Probe(_) => {
                    let (c, mp) = probes::memory_probe(&mut self.w, &mut self.l, now)?;
                    self.note(now, format!("探针 {}：{}", c.id, c.status.icon()));
                    self.checks.push(c);
                    self.mem = Some(mp);
                }
                Ev::Crash(k) => {
                    let mode = if k % 2 == 0 { CrashMode::BeforeCommit } else { CrashMode::Random };
                    self.crash_pending.push(mode);
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- 最终评估

#[derive(Clone, Debug, serde::Serialize)]
struct MissedMail {
    mail_id: String,
    sent_at: String,
    ttl_days: u64,
    sender: String,
    recipients: String,
    cross: bool,
    urgent: bool,
    class: String,
    size_kib: f64,
    delivered_slots: String,
    acked_slots: String,
    overlapping_faults: String,
}

struct Final {
    intra: DeliveryStats,
    cross: DeliveryStats,
    urgent: DeliveryStats,
    burst: DeliveryStats,
    in_fault: DeliveryStats,
    skewed: DeliveryStats,
    by_class: BTreeMap<&'static str, DeliveryStats>,
    by_ttl: BTreeMap<u64, DeliveryStats>,
    missed_mails: Vec<MissedMail>,
    public_cov: f64,
    public_n: usize,
    reclaim_ratio: f64,
    reclaim_p50_h: f64,
    residue_relay: Vec<String>,
    residue_drive: Vec<String>,
    orphan_total: usize,
    orphan_bytes: u64,
    archive_checked: usize,
    archive_bad: Vec<String>,
    sent_archive_bad: Vec<String>,
    sync_p50: f64,
    sync_p99: f64,
    sync_core_p99: f64,
    max_core_drive_mib: f64,
}

fn evaluate(r: &mut Runner) -> Result<Final> {
    let end = r.end;
    let slo_mails = || r.l.mails.iter().filter(|m| m.in_slo());
    let in_fault = |m: &&ledger::MailRec| r.fault_windows.iter().any(|(s, e, _)| m.sent_at >= s.saturating_sub(DAY) && m.sent_at <= *e);
    let intra = delivery_stats(slo_mails().filter(|m| !m.cross));
    let cross = delivery_stats(slo_mails().filter(|m| m.cross));
    let urgent = delivery_stats(slo_mails().filter(|m| m.urgent));
    let burst = delivery_stats(slo_mails().filter(|m| m.burst));
    let in_fault_s = delivery_stats(slo_mails().filter(in_fault));
    let skewed = delivery_stats(r.l.mails.iter().filter(|m| m.clock_skewed && !m.sybil));
    let mut by_class = BTreeMap::new();
    for c in ["text", "image", "audio", "video"] {
        by_class.insert(c, delivery_stats(slo_mails().filter(|m| m.class == c)));
    }
    let mut by_ttl = BTreeMap::new();
    for d in [3u64, 7, 14] {
        let st = delivery_stats(slo_mails().filter(|m| (m.expires_at.saturating_sub(m.created_at) + DAY / 2) / DAY == d));
        if st.mails > 0 {
            by_ttl.insert(d, st);
        }
    }
    let mut missed_mails = Vec::new();
    for m in slo_mails().filter(|m| !m.public) {
        let deliv_ok = m.recipients.iter().filter(|r| m.delivered.get(r).is_some_and(|(t, _)| *t <= m.deadline())).count();
        let ack_ok = m.recipients.iter().filter(|r| m.acked.get(r).is_some_and(|t| *t <= m.deadline())).count();
        let missed_deliv = deliv_ok < m.recipients.len();
        let missed_ack = !missed_deliv && !m.sender_lost && ack_ok < m.recipients.len();
        if missed_deliv || missed_ack {
            let ttl_days = (m.expires_at.saturating_sub(m.created_at) + DAY / 2) / DAY;
            let faults: Vec<String> = r
                .fault_windows
                .iter()
                .filter(|(s, e, _)| m.sent_at <= *e && m.deadline() >= *s)
                .map(|(_, _, name)| name.clone())
                .collect();
            let rec_s = m.recipients.iter().map(|&id| r.w.identity_label(id)).collect::<Vec<_>>().join(", ");
            missed_mails.push(MissedMail {
                mail_id: m.mail_id[..12].to_string(),
                sent_at: fmt_t(m.sent_at),
                ttl_days,
                sender: r.w.identity_label(m.sender),
                recipients: rec_s,
                cross: m.cross,
                urgent: m.urgent,
                class: m.class.to_string(),
                size_kib: m.payload_bytes as f64 / KIB as f64,
                delivered_slots: format!("{deliv_ok}/{}", m.recipients.len()),
                acked_slots: if m.sender_lost { "发件机损毁".into() } else { format!("{ack_ok}/{}", m.recipients.len()) },
                overlapping_faults: if faults.is_empty() { "无".into() } else { faults.join("、") },
            });
        }
    }
    // 公共邮件覆盖率
    let n_nodes = r.w.nodes.len();
    let pubs: Vec<f64> = slo_mails()
        .filter(|m| m.public)
        .map(|m| {
            let sender_node = r.w.ids[m.sender].node;
            let seen = m.public_seen.iter().filter(|(n, t)| **n != sender_node && **t <= m.deadline()).count();
            seen as f64 / (n_nodes - 1).max(1) as f64
        })
        .collect();
    let public_cov = if pubs.is_empty() { 1.0 } else { pubs.iter().sum::<f64>() / pubs.len() as f64 };
    // 回收
    let acked: Vec<&ledger::MailRec> = slo_mails().filter(|m| m.all_acked_at.is_some()).collect();
    let reclaimed = acked.iter().filter(|m| m.reclaimed_at.is_some()).count();
    let mut lag: Vec<f64> = acked.iter().filter_map(|m| m.reclaimed_at.map(|t| (t - m.all_acked_at.unwrap()) as f64 / HOUR as f64)).collect();
    let reclaim_ratio = if acked.is_empty() { 1.0 } else { reclaimed as f64 / acked.len() as f64 };
    // 超期残留（截止期早于结束前 1.5 天，且节点/盘在截止期后至少同步过一次）
    let mut residue_relay = vec![];
    for n in 0..n_nodes {
        if !r.w.nodes[n].up(end) {
            continue;
        }
        let c = r.w.nodes[n].obs()?;
        let cutoff = end - DAY - DAY / 2;
        let k: u64 = c.query_row("SELECT count(*) FROM relay WHERE expires_at + 43200 < ?1", [cutoff], |x| x.get(0))?;
        if k > 0 {
            residue_relay.push(format!("{}: {k} 条", r.w.nodes[n].name));
        }
    }
    let mut residue_drive = vec![];
    let (mut orphan_total, mut orphan_bytes) = (0usize, 0u64);
    let mut max_core_drive_mib: f64 = r
        .l
        .syncs
        .iter()
        .filter(|s| s.core_drive)
        .map(|s| s.drive_total_bytes as f64 / MIB as f64)
        .fold(0.0, f64::max);
    for d in &r.w.drives {
        if !d.active || d.bricked || d.label.starts_with("PROBE") {
            continue;
        }
        let Ok(ins) = inspect_drive(&d.root) else { continue };
        orphan_total += ins.orphan_dirs;
        orphan_bytes += ins.orphan_bytes;
        if d.core {
            max_core_drive_mib = max_core_drive_mib.max(ins.total_bytes as f64 / MIB as f64);
        }
        let stale = ins.expired_rows_at.iter().filter(|(_, e)| e + firefly_mail::protocol::EXPIRY_GRACE_SECS + HOUR < d.last_sync_at).count();
        if stale > 0 {
            residue_drive.push(format!("{}: {stale} 条", d.label));
        }
    }
    // 个人存档完整性：抽样检查已送达收件人的 INBOX 解密内容与发信原文一致
    let mut archive_checked = 0usize;
    let mut archive_bad = vec![];
    let samples: Vec<(usize, usize)> = r
        .l
        .mails
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.public)
        .flat_map(|(i, m)| {
            let ids = &r.w.ids;
            let nodes = &r.w.nodes;
            m.delivered.iter().filter(move |(id, (_, ep))| *ep == nodes[ids[**id].node].epoch).map(move |(id, _)| (i, *id))
        })
        .take(400)
        .collect();
    for (m, ident) in samples {
        let n = r.w.ids[ident].node;
        let a = r.w.ids[ident].account;
        let Some(node) = r.w.nodes[n].node.as_ref() else { continue };
        let Some(s) = r.w.accounts[a].session.as_ref() else { continue };
        archive_checked += 1;
        match node.read_archive(s, &r.l.mails[m].mail_id, &r.w.ids[ident].card.pk_fp, "INBOX") {
            Ok(raw) => {
                use sha2::Digest;
                let h: [u8; 32] = sha2::Sha256::digest(&raw).into();
                if h != r.l.mails[m].body_hash {
                    archive_bad.push(format!("{} @ {} 内容哈希不符", &r.l.mails[m].mail_id[..12], r.w.identity_label(ident)));
                }
            }
            Err(e) => archive_bad.push(format!("{} @ {} 读取失败 {e}", &r.l.mails[m].mail_id[..12], r.w.identity_label(ident))),
        }
    }
    // 发件人 SENT 存档数量（未重建节点）
    let mut sent_archive_bad = vec![];
    for a in 0..r.w.accounts.len() {
        let n = r.w.accounts[a].node;
        if r.rebuilt_nodes.contains(&n) || r.w.accounts[a].session.is_none() {
            continue;
        }
        let expected = r.l.mails.iter().filter(|m| r.w.ids[m.sender].account == a).count();
        let got = r.w.nodes[n].node()?.account_archives(r.w.accounts[a].session.as_ref().unwrap(), "SENT")?.len();
        if got != expected {
            sent_archive_bad.push(format!("{}: 期望 {expected} 实际 {got}", r.w.accounts[a].username));
        }
    }
    let mut ms: Vec<f64> = r.l.syncs.iter().filter(|s| s.ok).map(|s| s.wall_ms).collect();
    let mut core_ms: Vec<f64> = r.l.syncs.iter().filter(|s| s.ok && s.core_drive).map(|s| s.wall_ms).collect();
    Ok(Final {
        intra,
        cross,
        urgent,
        burst,
        in_fault: in_fault_s,
        skewed,
        by_class,
        by_ttl,
        missed_mails,
        public_cov,
        public_n: pubs.len(),
        reclaim_ratio,
        reclaim_p50_h: percentile(&mut lag, 50.0),
        residue_relay,
        residue_drive,
        orphan_total,
        orphan_bytes,
        archive_checked,
        archive_bad,
        sent_archive_bad,
        sync_p50: percentile(&mut ms.clone(), 50.0),
        sync_p99: percentile(&mut ms, 99.0),
        sync_core_p99: percentile(&mut core_ms, 99.0),
        max_core_drive_mib,
    })
}

fn pass_if(ok: bool) -> Status {
    if ok {
        Status::Pass
    } else {
        Status::Fail
    }
}

fn build_checks(r: &mut Runner, f: &Final) {
    let slo = r.w.p.slo.clone();
    let ds = |s: &DeliveryStats| {
        format!(
            "{} 封 / {} 收件位：按时送达 {}（{:.2}%），逾期 {}，未送达 {}；P50 {:.1}h P95 {:.1}h P99 {:.1}h 最长 {:.1}h；集齐回执 {:.2}%（回执 P95 {:.1}h）",
            s.mails, s.recipient_slots, s.delivered_in_time, s.ratio * 100.0, s.delivered_late, s.undelivered, s.p50_h, s.p95_h, s.p99_h, s.max_h, s.ack_ratio * 100.0, s.ack_p95_h
        )
    };
    let c = &mut r.checks;
    let total_slo_direct = f.intra.mails + f.cross.mails;
    c.push(check("C-DELIV-INTRA", "投递可靠性", "同骨干区域加密私信送达率与 P95 时延", pass_if(total_slo_direct > 0 && f.intra.ratio >= slo.min_delivery_ratio && !(f.intra.p95_h > slo.p95_intra_h)), format!("SLO ≥{:.1}% / P95 ≤{}h。{}", slo.min_delivery_ratio * 100.0, slo.p95_intra_h, ds(&f.intra))));
    c.push(check("C-DELIV-CROSS", "投递可靠性", "跨骨干区域（多跳）加密私信送达率与 P95 时延", pass_if(total_slo_direct > 0 && f.cross.ratio >= slo.min_delivery_ratio && !(f.cross.p95_h > slo.p95_cross_h)), format!("SLO ≥{:.1}% / P95 ≤{}h。{}", slo.min_delivery_ratio * 100.0, slo.p95_cross_h, ds(&f.cross))));
    let ack_elig = f.intra.ack_eligible_mails + f.cross.ack_eligible_mails;
    let ack_got = f.intra.acked_mails + f.cross.acked_mails;
    let all_ack = if ack_elig == 0 { 0.0 } else { ack_got as f64 / ack_elig as f64 };
    c.push(check("C-ACK", "投递可靠性", "送达后回执回传闭环率", pass_if(ack_elig > 0 && all_ack >= slo.min_ack_ratio), format!("SLO ≥{:.1}%，实测 {}/{} ({:.2}%)", slo.min_ack_ratio * 100.0, ack_got, ack_elig, all_ack * 100.0)));
    c.push(check("C-URGENT", "投递可靠性", "加急邮件送达", pass_if(f.urgent.ratio >= slo.min_delivery_ratio), ds(&f.urgent)));
    c.push(check("C-PUBLIC", "投递可靠性", "公共邮件全网覆盖率", pass_if(f.public_cov >= slo.min_public_coverage), format!("{} 封公共邮件，有效期内平均覆盖 {:.1}% 节点（SLO ≥{:.0}%）", f.public_n, f.public_cov * 100.0, slo.min_public_coverage * 100.0)));
    c.push(check("C-REDUNDANCY", "冗余度", "故障窗口内发出邮件的送达率", pass_if(f.in_fault.ratio >= slo.min_delivery_ratio), format!("故障窗口：{}。{}", r.fault_windows.iter().map(|x| x.2.clone()).collect::<Vec<_>>().join("、"), ds(&f.in_fault))));
    if r.w.p.burst.is_some() {
        c.push(check("C-BURST", "抗压", "突发日（流量倍增）邮件送达", pass_if(f.burst.ratio >= slo.min_delivery_ratio), ds(&f.burst)));
    }
    for (k, v) in &r.l.violation_counts {
        let samples: Vec<String> = r.l.violations.iter().filter(|x| &x.kind == k).take(5).map(|x| format!("[{}] {}", fmt_t(x.at), x.detail)).collect();
        c.push(check(&format!("C-INV-{k}"), "安全不变量", &format!("不变量：{k}"), Status::Fail, format!("{v} 次；样例：{}", samples.join("；"))));
    }
    if r.l.violation_counts.is_empty() {
        c.push(check("C-INV", "安全不变量", "锁屏零签收 / 错投 / 未送达先签收 / 回执早于送达", Status::Pass, "全程 0 违规".into()));
    }
    c.push(check("C-ARCHIVE", "数据完整性", "收件人个人存档解密内容与原文逐字节一致（抽样）", pass_if(f.archive_bad.is_empty() && f.archive_checked > 0), format!("抽查 {} 份，异常 {}：{}", f.archive_checked, f.archive_bad.len(), f.archive_bad.iter().take(5).cloned().collect::<Vec<_>>().join("；"))));
    c.push(check("C-SENT", "数据完整性", "发件人 SENT 存档数量与发信总账一致", pass_if(f.sent_archive_bad.is_empty()), if f.sent_archive_bad.is_empty() { "全部一致（已排除整机重建节点）".into() } else { f.sent_archive_bad.join("；") }));
    c.push(check("C-RECLAIM", "运输回收", "全员签收邮件从骨干中转池与在役 U 盘回收载荷", if f.reclaim_ratio >= 0.98 { Status::Pass } else { Status::Warn }, format!("已集齐回执邮件回收 {:.1}%，回收滞后 P50 {:.1}h", f.reclaim_ratio * 100.0, f.reclaim_p50_h)));
    c.push(check("C-EXPIRY", "运输回收", "超期（TTL+12h）条目从中转池与 U 盘清除", pass_if(f.residue_relay.is_empty() && f.residue_drive.is_empty()), format!("中转池残留：{}；U 盘残留：{}", if f.residue_relay.is_empty() { "无".into() } else { f.residue_relay.join("、") }, if f.residue_drive.is_empty() { "无".into() } else { f.residue_drive.join("、") })));
    c.push(check("C-ORPHAN", "介质健康", "U 盘 .orphan-* 残留目录（断电/中断写入后）", if f.orphan_total == 0 { Status::Pass } else { Status::Known }, format!("在役 U 盘共 {} 个 .orphan-* 目录，占用 {:.2} MiB{}", f.orphan_total, f.orphan_bytes as f64 / MIB as f64, if f.orphan_total > 0 { "（对应审计 H-USB-2：提交成功后从不清理，长期运营将耗尽小容量 U 盘）" } else { "" })));
    let killed = r.crashes.iter().filter(|x| x.killed).count();
    let unrecovered: Vec<String> = r.crashes.iter().filter(|x| !x.recovered).map(|x| format!("{}@{} {}", x.drive, x.node, x.recovery_error)).collect();
    c.push(check("C-CRASH", "断电容错", "同步中途 SIGKILL 后重新插盘可恢复、数据不坏", if r.crashes.is_empty() { Status::Info } else { pass_if(unrecovered.is_empty()) }, format!("注入 {} 次（实际杀死 {killed} 次，含「新代写完未切换」窗口 {} 次）；恢复失败 {}{}", r.crashes.len(), r.crashes.iter().filter(|x| x.mode == CrashMode::BeforeCommit && x.killed).count(), unrecovered.len(), if unrecovered.is_empty() { String::new() } else { format!("：{}", unrecovered.join("；")) })));
    let unexpected_errs = r.l.syncs.iter().filter(|s| !s.ok && !s.expected_fault).count();
    let expected_errs = r.l.syncs.iter().filter(|s| !s.ok && s.expected_fault).count();
    c.push(check("C-SYNC-ERR", "可用性", "同步失败次数（非故意故障）", if unexpected_errs == 0 { Status::Pass } else { Status::Warn }, format!("{} 次同步中非预期失败 {unexpected_errs} 次（另预期位翻转只读拦截 {expected_errs} 次）；骨干停机期间到站错过交换 {} 次；分类：{}", r.l.syncs.len(), r.l.station_closed, r.l.sync_errors.iter().map(|(k, v)| format!("{k}×{v}")).collect::<Vec<_>>().join("；"))));
    c.push(check("C-SYNC-PERF", "资源与性能", "单次同步耗时 P99", pass_if(!(f.sync_p99 > slo.p99_sync_ms)), format!("全部 P50 {:.0}ms / P99 {:.0}ms；骨干 U 盘 P99 {:.0}ms（SLO ≤{:.0}ms）；骨干 U 盘最大占用 {:.1} MiB", f.sync_p50, f.sync_p99, f.sync_core_p99, slo.p99_sync_ms, f.max_core_drive_mib)));
    let quota: Vec<String> = r.l.rejections_core.iter().chain(r.l.rejections_firefly.iter()).map(|(k, v)| format!("{k}×{v}")).collect();
    let legit_quota = r.l.rejections_core.keys().chain(r.l.rejections_firefly.keys()).any(|k| k.contains("配额") || k.contains("冷启动"));
    c.push(check("C-ADMISSION", "抗压", "准入拒收统计（策略容量天花板）", if legit_quota { Status::Warn } else { Status::Pass }, format!("策略 {:?}；骨干节点拒收：{:?}；萤火节点拒收：{:?}；合计 {}（注：配额拒收后邮件仍留在发件侧，靠后续同步重试；若同时出现送达率不达标，说明默认配额不足以承载该负载）", r.w.p.policy, r.l.rejections_core, r.l.rejections_firefly, quota.join("、"))));
    if r.w.p.faults.iter().any(|x| matches!(x, Fault::Sybil { .. })) {
        let limit = world::policy_for(&r.w.p, firefly_mail::node::AdmissionPolicy::default()).untrusted_total_limit as u64;
        let max_untrusted = r.daily.iter().map(|d| d.untrusted_active).max().unwrap_or(0);
        let sybil_total = r.l.mails.iter().filter(|m| m.sybil).count();
        let sybil_deliv: usize = r.l.mails.iter().filter(|m| m.sybil).map(|m| m.delivered.len()).sum();
        c.push(check("C-SYBIL", "抗压", "女巫泛洪：陌生人配额封顶且不饿死正常邮件", pass_if(max_untrusted <= limit && f.burst.ratio.max(f.in_fault.ratio) >= slo.min_delivery_ratio), format!("泛洪 {sybil_total} 封，最终送达 {sybil_deliv} 收件位；各节点陌生人活跃条目峰值 {max_untrusted}（上限 {limit}）；故障窗口正常邮件送达 {:.2}%", f.in_fault.ratio * 100.0)));
    }
    if !r.bitflip_notes.is_empty() {
        c.push(check("C-BITFLIP", "介质健康", "U 盘载荷位翻转被检出且不污染任何节点", Status::Info, r.bitflip_notes.join("；")));
    }
    if f.skewed.mails > 0 {
        c.push(check("C-CLOCK", "时钟安全", "时钟异常节点发出的邮件去向（不计入 SLO）", Status::Info, ds(&f.skewed)));
    }
    let comp: Vec<String> = r.l.compose_failures.iter().map(|(k, v)| format!("{k}×{v}")).collect();
    c.push(check("C-COMPOSE", "可用性", "写信提交失败", if comp.is_empty() { Status::Pass } else { Status::Info }, if comp.is_empty() { "无".into() } else { format!("{}（时钟异常期间被拒属预期）；发件节点停机未发 {} 封", comp.join("、"), r.l.skipped_sends) }));
    if r.l.duplicate_deliveries > 0 {
        c.push(check("C-DUP", "数据完整性", "重复送达", Status::Warn, format!("{} 次", r.l.duplicate_deliveries)));
    }
}

fn write_report(r: &Runner, f: &Final, out: &PathBuf, wall: f64, opts: &Options) -> Result<PathBuf> {
    fs::create_dir_all(out)?;
    let stamp = format!("{}-seed{}", r.w.p.name, r.w.seed);
    let mut md = String::new();
    let p = &r.w.p;
    let fails = r.checks.iter().filter(|c| c.status == Status::Fail).count();
    let known = r.checks.iter().filter(|c| c.status == Status::Known).count();
    let warns = r.checks.iter().filter(|c| c.status == Status::Warn).count();
    writeln!(md, "# 萤火之光 运营级回归报告 · 剖面 `{}` · 种子 `{}`\n", p.name, r.w.seed)?;
    writeln!(md, "> 结论：**{}**（FAIL {fails} · 已知缺陷 {known} · WARN {warns} · 共 {} 项检查）  ", if fails + known == 0 { "通过" } else { "不通过" }, r.checks.len())?;
    writeln!(md, "> 宿主机耗时 {:.1} s · 模拟 {} 天（发信 {} 天）· 介质 {} · 策略 {:?}\n", wall, p.total_days, p.send_days, if opts.realfs { "hdiutil 真实 FAT32/ExFAT 镜像" } else { "宿主文件系统目录" }, p.policy)?;
    writeln!(md, "## 1. 拓扑\n")?;
    writeln!(md, "| 节点 | 类型 | 区域 | 账号 | 身份 |\n|---|---|---|---|---|")?;
    for n in &r.w.nodes {
        let ids: usize = n.accounts.iter().map(|&a| r.w.accounts[a].identities.len()).sum();
        writeln!(md, "| {} | {} | {} | {} | {} |", n.name, ledger::node_kind_name(n.kind), n.region, n.accounts.len(), ids)?;
    }
    writeln!(md, "\n| U 盘 | 类型 | 端点 | 文件系统 | 同步次数 | 状态 |\n|---|---|---|---|---|---|")?;
    for d in &r.w.drives {
        writeln!(md, "| {} | {} | {} ⇄ {} | {} | {} | {} |", d.label, if d.core { "骨干 U 盘" } else { "萤火 U 盘" }, r.w.nodes[d.a].name, r.w.nodes[d.b].name, d.fs_name, d.syncs, if d.bricked { "只读报废" } else if d.active { "在役" } else { "丢失/退役" })?;
    }
    writeln!(md, "\n## 2. 流量\n")?;
    let total_bytes: u64 = r.l.mails.iter().map(|m| m.payload_bytes).sum();
    writeln!(md, "- 计划 {} 封，成功提交 {} 封（私信 {} / 公共 {} / 女巫 {}），密文载荷合计 {:.1} MiB", r.plans.len(), r.l.mails.len(), r.l.mails.iter().filter(|m| !m.public).count(), r.l.mails.iter().filter(|m| m.public).count(), r.l.mails.iter().filter(|m| m.sybil).count(), total_bytes as f64 / MIB as f64)?;
    writeln!(md, "- 同步 {} 次，登录 {} 次\n", r.l.syncs.len(), r.w.accounts.iter().map(|a| a.logins.len()).sum::<usize>())?;
    writeln!(md, "| 附件类别 | 封数 | 送达率 | P95 时延 |\n|---|---|---|---|")?;
    for (k, s) in &f.by_class {
        writeln!(md, "| {k} | {} | {:.2}% | {:.1} h |", s.mails, s.ratio * 100.0, s.p95_h)?;
    }
    if !f.by_ttl.is_empty() {
        writeln!(md, "\n| TTL 档位 | 封数 | 收件位 | 送达率 | 回执闭环率 | P95 送达时延 |\n|---|---|---|---|---|---|")?;
        for (ttl, s) in &f.by_ttl {
            writeln!(md, "| {} 天 | {} | {} | {:.2}% | {:.2}% | {:.1} h |", ttl, s.mails, s.recipient_slots, s.ratio * 100.0, s.ack_ratio * 100.0, s.p95_h)?;
        }
    }
    writeln!(md, "\n## 3. 验收检查\n")?;
    writeln!(md, "| 编号 | 类别 | 检查项 | 结果 | 说明 |\n|---|---|---|---|---|")?;
    for c in &r.checks {
        writeln!(md, "| {} | {} | {} | {} | {} |", c.id, c.category, c.title, c.status.icon(), c.detail.replace('|', "\\|").replace('\n', " "))?;
    }
    writeln!(md, "\n## 4. 故障与事件时间线\n")?;
    for t in &r.timeline {
        writeln!(md, "- `{}` {}", t.at, t.event)?;
    }
    writeln!(md, "\n## 5. 骨干节点中转池每日水位\n")?;
    writeln!(md, "| 天 | 节点 | relay 条目 | 待投 | 载荷 MiB | 陌生人活跃 | 待解锁 | DB MiB |\n|---|---|---|---|---|---|---|---|")?;
    for s in r.daily.iter().filter(|s| s.node.starts_with('C')) {
        writeln!(md, "| {} | {} | {} | {} | {:.1} | {} | {} | {:.1} |", s.day, s.node, s.relay_rows, s.relay_active, s.relay_payload_mib, s.untrusted_active, s.wait_unlock, s.db_mib)?;
    }
    writeln!(md, "\n## 6. 骨干 U 盘每日状态\n")?;
    writeln!(md, "| 天 | U 盘 | 代 | CARRY | EVIDENCE | 载荷 MiB | 总占用 MiB | orphan |\n|---|---|---|---|---|---|---|---|")?;
    for s in r.drive_daily.iter().filter(|s| s.drive.starts_with('B')) {
        writeln!(md, "| {} | {} | {} | {} | {} | {:.1} | {:.1} | {} |", s.day, s.drive, s.generation, s.carry, s.evidence, s.payload_mib, s.total_mib, s.orphans)?;
    }
    if !r.crashes.is_empty() {
        writeln!(md, "\n## 7. 断电注入明细\n")?;
        writeln!(md, "| 时间 | U 盘 | 节点 | 模式 | 杀死 | 代(前→后) | 只读 | 恢复 | orphan |\n|---|---|---|---|---|---|---|---|---|")?;
        for c in &r.crashes {
            writeln!(md, "| {} | {} | {} | {:?} | {} | {}→{} | {} | {} | {} |", fmt_t(c.at), c.drive, c.node, c.mode, c.killed, c.gen_before, c.gen_after_crash, c.read_only_after_crash, if c.recovered { "✅".into() } else { format!("❌ {}", c.recovery_error) }, c.orphans_after)?;
        }
    }
    if !f.missed_mails.is_empty() {
        writeln!(md, "\n## 7b. 未按时送达 / 未闭环回执邮件取证（共 {} 封，展示前 40 封）\n", f.missed_mails.len())?;
        writeln!(md, "| mail_id | 发信时间 | TTL | 发件人 | 收件人 | 跨区 | 类别 | 送达 | 回执 | 重叠故障窗口 |\n|---|---|---|---|---|---|---|---|---|---|")?;
        for m in f.missed_mails.iter().take(40) {
            writeln!(md, "| {} | {} | {}d | {} | {} | {} | {} ({:.1} KiB) | {} | {} | {} |", m.mail_id, m.sent_at, m.ttl_days, m.sender, m.recipients, if m.cross { "是" } else { "否" }, m.class, m.size_kib, m.delivered_slots, m.acked_slots, m.overlapping_faults)?;
        }
    }
    if !r.w.setup_notes.is_empty() {
        writeln!(md, "\n## 8. 环境搭建备注\n")?;
        for n in &r.w.setup_notes {
            writeln!(md, "- {n}")?;
        }
    }
    let md_path = out.join(format!("report-{stamp}.md"));
    fs::write(&md_path, md)?;
    let json = serde_json::json!({
        "profile": p.name, "seed": r.w.seed, "wall_s": wall, "realfs": opts.realfs,
        "checks": r.checks, "crashes": r.crashes, "memory": r.mem, "timeline": r.timeline,
        "daily_relay": r.daily, "daily_drives": r.drive_daily,
        "delivery": { "intra": f.intra, "cross": f.cross, "urgent": f.urgent, "burst": f.burst, "in_fault": f.in_fault, "clock_skewed": f.skewed, "by_ttl": f.by_ttl },
        "missed_mails": f.missed_mails,
        "public_coverage": f.public_cov, "rejections_core": r.l.rejections_core, "rejections_firefly": r.l.rejections_firefly,
        "violations": r.l.violations, "violation_counts": r.l.violation_counts,
    });
    fs::write(out.join(format!("metrics-{stamp}.json")), serde_json::to_vec_pretty(&json)?)?;
    let mut csv = String::from("sim_time,drive,node,core_drive,core_node,wall_ms,sent,received,admitted,deferred,expired_pruned,clicks,drive_payload_bytes,drive_total_bytes,ok,expected_fault,rejected_summary,error\n");
    for s in &r.l.syncs {
        writeln!(csv, "{},{},{},{},{},{:.1},{},{},{},{},{},{},{},{},{},{},\"{}\",\"{}\"", fmt_t(s.at), s.drive, s.node, s.core_drive, s.core_node, s.wall_ms, s.sent, s.received, s.admitted, s.deferred, s.expired_pruned, s.clicks, s.drive_payload_bytes, s.drive_total_bytes, s.ok, s.expected_fault, s.rejected_summary.replace('"', "'"), s.error.replace('"', "'"))?;
    }
    fs::write(out.join(format!("syncs-{stamp}.csv")), csv)?;
    Ok(md_path)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("__child") {
        return probes::child_main(&args[1..]);
    }
    let opts = Options::parse(&args)?;
    let p = opts.profile.clone();
    let wall = Instant::now();
    let tmp = tempfile::Builder::new().prefix("ff-ops-").tempdir()?;
    let root = tmp.path().to_path_buf();
    let img = (
        if opts.firefly_img_mib > 0 { opts.firefly_img_mib } else { (p.usb_budget.unwrap_or(256 * MIB) / MIB * 3 + 64).min(2048) },
        if opts.core_img_mib > 0 { opts.core_img_mib } else { (p.core_budget.unwrap_or(2048 * MIB) / MIB * 3 + 64).min(8192) },
    );
    println!("== 萤火之光 运营级回归 · 剖面 {} · 种子 {} · 工作目录 {} ==", p.name, opts.seed, root.display());
    let w = World::build(p.clone(), opts.seed, root.clone(), opts.realfs, img)?;
    println!(
        "拓扑：{} 个骨干节点、{} 个萤火家庭、{} 个账号、{} 个身份、{} 块 U 盘（骨干 {} / 萤火 {}）",
        w.core_nodes.len(),
        w.households.len(),
        w.accounts.len(),
        w.ids.len(),
        w.drives.len(),
        w.drives.iter().filter(|d| d.core).count(),
        w.drives.iter().filter(|d| !d.core).count()
    );
    let plans = traffic::generate_plans(&w);
    println!("流量：计划 {} 封邮件", plans.len());
    let end = T0 + p.total_days * DAY;
    let nodes = w.nodes.len();
    let mut r = Runner {
        w,
        l: Ledger::new(nodes),
        s: Sched { heap: BinaryHeap::new(), evs: vec![] },
        plans,
        prepared: HashMap::new(),
        threads: opts.threads,
        verbose: opts.verbose,
        timeline: vec![],
        crash_pending: vec![],
        crashes: vec![],
        checks: vec![],
        mem: None,
        daily: vec![],
        drive_daily: vec![],
        fault_windows: vec![],
        replaced: HashSet::new(),
        rebuilt_nodes: HashSet::new(),
        bitflip_notes: vec![],
        bitflipped_drives: HashSet::new(),
        end,
    };
    for i in 0..r.plans.len() {
        let t = r.plans[i].at;
        r.s.push(t, Ev::Send(i));
    }
    for day in 0..p.total_days {
        r.s.push(T0 + day * DAY, Ev::Daily(day));
    }
    for d in 0..r.w.drives.len() {
        r.schedule_trips(d, T0);
    }
    for (i, f) in p.faults.iter().enumerate() {
        let day = match f {
            Fault::LoseDrive { day, .. } | Fault::CoreOutage { day, .. } | Fault::CoreRebuild { day, .. } | Fault::Clock { day, .. } | Fault::Sybil { day, .. } | Fault::BitFlip { day, .. } => *day,
        };
        r.s.push(T0 + (day * DAY as f64) as u64, Ev::Fault(i));
    }
    for k in 0..p.crash_injections {
        let t = T0 + ((k as u64 + 1) * p.send_days * DAY) / (p.crash_injections as u64 + 1) + 7 * HOUR;
        r.s.push(t, Ev::Crash(k));
    }
    if p.probes {
        r.s.push(T0 + DAY + 13 * HOUR, Ev::Probe(1));
        if p.memory_probe_mib > 0 {
            r.s.push(T0 + p.send_days * DAY - 2 * HOUR, Ev::Probe(2));
        }
    }
    r.s.push(end, Ev::End);
    r.run()?;
    let f = evaluate(&mut r)?;
    build_checks(&mut r, &f);
    let wall_s = wall.elapsed().as_secs_f64();
    let md = write_report(&r, &f, &opts.out, wall_s, &opts)?;
    println!("\n================ 验收结果 ================");
    for c in &r.checks {
        println!("{:<12} {:<16} {}", c.id, c.status.icon(), c.title);
    }
    println!("报告：{}", md.display());
    let fails = r.checks.iter().filter(|c| matches!(c.status, Status::Fail | Status::Known)).count();
    for d in &r.w.drives {
        if let Some(i) = &d.image {
            i.detach();
        }
    }
    if opts.keep {
        #[allow(deprecated)]
        let kept = tmp.into_path();
        println!("工作目录已保留：{}", kept.display());
    }
    if fails > 0 {
        println!("结论：不通过（{fails} 项 FAIL / 已知缺陷）");
        std::process::exit(2);
    }
    println!("结论：通过");
    Ok(())
}
