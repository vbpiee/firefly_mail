//! 测试剖面（Profile）与命令行参数。
//!
//! 每个剖面完整描述一个「模拟真实运营环境」：骨干节点数量、萤火家庭数量与成员、
//! 骨干 U 盘链路、萤火 U 盘往返班次、流量模型、故障注入计划与验收 SLO。

use anyhow::{bail, Result};
use std::path::PathBuf;

pub const HOUR: u64 = 3600;
pub const DAY: u64 = 86_400;
pub const MIB: u64 = 1024 * 1024;
pub const KIB: u64 = 1024;
/// 模拟起点：2027-01-01 00:00:00 UTC 附近（远高于 1_700_000_000 可信时钟下限）。
pub const T0: u64 = 1_798_761_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyMode {
    /// 出厂默认准入策略（direct 20 / cold 5 / 陌生人总量 500 ...），用于暴露默认配置的容量天花板。
    Default,
    /// 运营调优策略（社区规模放宽配额），用于验证「调参后」系统能否承载目标负载。
    Tuned,
}

#[derive(Clone, Debug)]
pub enum ClockMode {
    /// CMOS 电池耗尽，时钟回到 2000-01-01。
    Reset2000,
    /// 时钟前跳 N 秒（例如用户误设日期）。
    Ahead(u64),
}

#[derive(Clone, Debug)]
pub enum Fault {
    /// 在途丢失一块 U 盘（label 形如 `F3a`、`B12-1`），可选在若干小时后由同一主人补发新盘。
    LoseDrive { label: String, day: f64, replace_after_h: Option<u64> },
    /// 骨干节点停机（断电/值守人员缺席），期间到站的 U 盘无法交换。
    CoreOutage { core: usize, day: f64, hours: u64 },
    /// 骨干节点电脑彻底损毁：数据库清空，`down_h` 小时后以新库重建（管理员重新授权骨干 U 盘、
    /// 驻站用户用 18 词助记词恢复身份）。
    CoreRebuild { core: usize, day: f64, down_h: u64 },
    /// 某萤火家庭电脑时钟异常。
    Clock { household: usize, day: f64, hours: u64, mode: ClockMode },
    /// 女巫泛洪：某家庭节点上出现攻击账号，批量创建陌生身份对真实用户群发。
    Sybil { household: usize, day: f64, identities: usize, mails_each: usize },
    /// 在当前代某个载荷文件中翻转 1 个字节（介质位翻转/劣质 U 盘）。
    BitFlip { label: String, day: f64 },
}

#[derive(Clone, Debug)]
pub struct SizeMix {
    /// (概率, 最小字节, 最大字节, 类别名)
    pub classes: Vec<(f64, u64, u64, &'static str)>,
}

#[derive(Clone, Debug)]
pub struct Slo {
    /// 正常（非故意故障、非时钟异常、非女巫）加密私信在有效期内全员送达比例下限。
    pub min_delivery_ratio: f64,
    /// 送达后发件人在有效期内集齐回执比例下限。
    pub min_ack_ratio: f64,
    /// 同骨干区域 P95 送达时延上限（小时）。
    pub p95_intra_h: f64,
    /// 跨骨干区域 P95 送达时延上限（小时）。
    pub p95_cross_h: f64,
    /// 公共邮件在有效期内覆盖全部在线节点的比例下限。
    pub min_public_coverage: f64,
    /// 单次同步耗时 P99 上限（毫秒，宿主机实测）。
    pub p99_sync_ms: f64,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub cores: usize,
    pub households_per_core: usize,
    pub members: (usize, usize),
    /// 每个骨干区域内前 N 个家庭再配一块萤火 U 盘去相邻骨干节点（多归属冗余）。
    pub dual_homed_per_core: usize,
    pub core_residents: usize,
    /// (骨干 a, 骨干 b, 该链路骨干 U 盘数量)
    pub core_links: Vec<(usize, usize, usize)>,
    pub send_days: u64,
    pub total_days: u64,
    pub rate_per_identity_day: f64,
    pub burst: Option<(u64, f64)>,
    pub sizes: SizeMix,
    pub public_ratio: f64,
    pub multi_ratio: f64,
    pub cross_ratio: f64,
    pub urgent_ratio: f64,
    pub ttl_mix: Vec<(u64, f64)>,
    /// 萤火 U 盘每日出发时刻（小时）。
    pub firefly_departures: Vec<u64>,
    pub firefly_travel_h: (u64, u64),
    pub core_departures: Vec<u64>,
    pub core_travel_h: (u64, u64),
    pub skip_trip_prob: f64,
    pub login_prob: f64,
    pub verify_prob: f64,
    pub usb_budget: Option<u64>,
    pub core_budget: Option<u64>,
    pub policy: PolicyMode,
    pub faults: Vec<Fault>,
    pub crash_injections: usize,
    pub probes: bool,
    pub memory_probe_mib: u64,
    pub slo: Slo,
}

fn default_sizes(scale: f64) -> SizeMix {
    let s = |v: u64| ((v as f64) * scale).max(256.0) as u64;
    SizeMix {
        classes: vec![
            (0.70, s(512), s(8 * KIB), "text"),
            (0.20, s(80 * KIB), s(600 * KIB), "image"),
            (0.07, s(500 * KIB), s(2_500 * KIB), "audio"),
            (0.03, s(3 * MIB), s(10 * MIB), "video"),
        ],
    }
}

fn base_slo() -> Slo {
    Slo {
        min_delivery_ratio: 0.995,
        min_ack_ratio: 0.99,
        p95_intra_h: 36.0,
        p95_cross_h: 72.0,
        min_public_coverage: 0.95,
        p99_sync_ms: 20_000.0,
    }
}

impl Profile {
    pub fn preset(name: &str) -> Result<Self> {
        let p = match name {
            // CI 冒烟：2 骨干 + 4 家庭，5 天发信 + 9 天排空，含 1 次断电注入与全部探针。
            "smoke" => Profile {
                name: "smoke".into(),
                cores: 2,
                households_per_core: 2,
                members: (1, 2),
                dual_homed_per_core: 1,
                core_residents: 1,
                core_links: vec![(0, 1, 2)],
                send_days: 3,
                total_days: 12,
                rate_per_identity_day: 1.5,
                burst: None,
                sizes: default_sizes(0.25),
                public_ratio: 0.05,
                multi_ratio: 0.08,
                cross_ratio: 0.4,
                urgent_ratio: 0.05,
                ttl_mix: vec![(3, 0.3), (7, 0.7)],
                firefly_departures: vec![8, 17],
                firefly_travel_h: (1, 3),
                core_departures: vec![0, 12],
                core_travel_h: (5, 9),
                skip_trip_prob: 0.05,
                login_prob: 0.8,
                verify_prob: 0.5,
                usb_budget: None,
                core_budget: None,
                policy: PolicyMode::Default,
                faults: vec![
                    Fault::LoseDrive { label: "B01-1".into(), day: 1.3, replace_after_h: Some(20) },
                    Fault::LoseDrive { label: "F0a".into(), day: 2.4, replace_after_h: Some(10) },
                ],
                crash_injections: 2,
                probes: true,
                memory_probe_mib: 48,
                slo: base_slo(),
            },
            // 标准验收：3 骨干三角链路 + 9 家庭（3 个多归属），14 天发信 + 15 天排空（覆盖 14 天 TTL 全回收），
            // 含丢盘、骨干停机 3 天、骨干整机损毁重建、断电、时钟异常、位翻转与全部探针。
            "standard" => Profile {
                name: "standard".into(),
                cores: 3,
                households_per_core: 3,
                members: (1, 3),
                dual_homed_per_core: 1,
                core_residents: 1,
                core_links: vec![(0, 1, 2), (1, 2, 2), (2, 0, 1)],
                send_days: 14,
                total_days: 30,
                rate_per_identity_day: 2.0,
                burst: Some((6, 3.0)),
                sizes: default_sizes(0.5),
                public_ratio: 0.04,
                multi_ratio: 0.08,
                cross_ratio: 0.35,
                urgent_ratio: 0.05,
                ttl_mix: vec![(3, 0.15), (7, 0.7), (14, 0.15)],
                firefly_departures: vec![8, 17],
                firefly_travel_h: (1, 4),
                core_departures: vec![0, 12],
                core_travel_h: (6, 12),
                skip_trip_prob: 0.08,
                login_prob: 0.75,
                verify_prob: 0.5,
                usb_budget: None,
                core_budget: None,
                policy: PolicyMode::Default,
                faults: vec![
                    Fault::LoseDrive { label: "B01-1".into(), day: 2.3, replace_after_h: Some(36) },
                    Fault::LoseDrive { label: "F1a".into(), day: 3.4, replace_after_h: Some(24) },
                    Fault::LoseDrive { label: "B12-2".into(), day: 8.1, replace_after_h: None },
                    Fault::CoreOutage { core: 1, day: 4.0, hours: 72 },
                    Fault::CoreRebuild { core: 2, day: 9.5, down_h: 30 },
                    Fault::Clock { household: 4, day: 5.0, hours: 20, mode: ClockMode::Reset2000 },
                    Fault::Clock { household: 7, day: 7.0, hours: 12, mode: ClockMode::Ahead(3 * DAY) },
                    Fault::BitFlip { label: "F5a".into(), day: 10.2 },
                ],
                crash_injections: 6,
                probes: true,
                memory_probe_mib: 160,
                slo: base_slo(),
            },
            // 高负载抗压：3 骨干全互联 + 12 家庭，6 天发信、每身份每天 5 封 + 第 3 天 4 倍突发（单日 20 封/身份），
            // 骨干 / 萤火 U 盘预算压到 64 / 24 MiB 以强制触发超预算轮询与淘汰，并叠加 12×40 女巫泛洪。
            "stress" => Profile {
                name: "stress".into(),
                cores: 3,
                households_per_core: 4,
                members: (2, 3),
                dual_homed_per_core: 1,
                core_residents: 2,
                core_links: vec![(0, 1, 2), (1, 2, 2), (2, 0, 2)],
                send_days: 6,
                total_days: 14,
                rate_per_identity_day: 5.0,
                burst: Some((3, 4.0)),
                sizes: default_sizes(0.6),
                public_ratio: 0.03,
                multi_ratio: 0.10,
                cross_ratio: 0.4,
                urgent_ratio: 0.05,
                ttl_mix: vec![(3, 0.2), (7, 0.8)],
                firefly_departures: vec![7, 12, 18],
                firefly_travel_h: (1, 3),
                core_departures: vec![0, 8, 16],
                core_travel_h: (4, 8),
                skip_trip_prob: 0.05,
                login_prob: 0.85,
                verify_prob: 0.5,
                usb_budget: Some(24 * MIB),
                core_budget: Some(64 * MIB),
                policy: PolicyMode::Default,
                faults: vec![
                    Fault::Sybil { household: 2, day: 2.2, identities: 12, mails_each: 40 },
                    Fault::LoseDrive { label: "B12-1".into(), day: 4.2, replace_after_h: Some(24) },
                    Fault::CoreOutage { core: 0, day: 5.0, hours: 24 },
                ],
                crash_injections: 4,
                probes: true,
                memory_probe_mib: 256,
                slo: Slo { p95_intra_h: 48.0, p95_cross_h: 96.0, ..base_slo() },
            },
            // 长稳浸泡：standard 拓扑、45 天中低负载，观察数据库膨胀、GC 与长期回收。
            "soak" => Profile {
                name: "soak".into(),
                send_days: 30,
                total_days: 46,
                rate_per_identity_day: 1.5,
                burst: None,
                faults: vec![
                    Fault::LoseDrive { label: "B01-1".into(), day: 10.3, replace_after_h: Some(48) },
                    Fault::CoreOutage { core: 2, day: 20.0, hours: 48 },
                ],
                crash_injections: 4,
                probes: false,
                ..Profile::preset("standard")?
            },
            other => bail!("未知剖面 {other}（可选 smoke / standard / stress / soak）"),
        };
        Ok(p)
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub profile: Profile,
    pub seed: u64,
    pub realfs: bool,
    pub firefly_img_mib: u64,
    pub core_img_mib: u64,
    pub out: PathBuf,
    pub keep: bool,
    pub verbose: bool,
    pub threads: usize,
}

impl Options {
    pub fn parse(args: &[String]) -> Result<Self> {
        let mut profile_name = "smoke".to_string();
        let mut seed = 20_270_101u64;
        let mut realfs = false;
        let mut firefly_img_mib = 0u64;
        let mut core_img_mib = 0u64;
        let mut out = PathBuf::from("validation/ops_regression");
        let mut keep = false;
        let mut verbose = false;
        let mut threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mut overrides: Vec<(String, String)> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let a = args[i].as_str();
            let mut val = || -> Result<String> {
                i += 1;
                args.get(i).cloned().ok_or_else(|| anyhow::anyhow!("{a} 缺少参数值"))
            };
            match a {
                "--profile" => profile_name = val()?,
                "--seed" => seed = val()?.parse()?,
                "--realfs" => realfs = true,
                "--firefly-img-mib" => firefly_img_mib = val()?.parse()?,
                "--core-img-mib" => core_img_mib = val()?.parse()?,
                "--out" => out = PathBuf::from(val()?),
                "--keep" => keep = true,
                "--verbose" | "-v" => verbose = true,
                "--threads" => threads = val()?.parse()?,
                "--days" | "--send-days" | "--rate" | "--policy" | "--no-probes" | "--crashes" | "--core-budget-mib" | "--usb-budget-mib" => {
                    let v = if a == "--no-probes" { String::new() } else { val()? };
                    overrides.push((a.to_string(), v));
                }
                "-h" | "--help" => {
                    println!("{}", HELP);
                    std::process::exit(0);
                }
                other => bail!("未知参数 {other}\n{HELP}"),
            }
            i += 1;
        }
        let mut profile = Profile::preset(&profile_name)?;
        for (k, v) in overrides {
            match k.as_str() {
                "--days" => profile.total_days = v.parse()?,
                "--send-days" => profile.send_days = v.parse()?,
                "--rate" => profile.rate_per_identity_day = v.parse()?,
                "--policy" => {
                    profile.policy = match v.as_str() {
                        "default" => PolicyMode::Default,
                        "tuned" => PolicyMode::Tuned,
                        _ => bail!("--policy 仅支持 default / tuned"),
                    }
                }
                "--no-probes" => profile.probes = false,
                "--crashes" => profile.crash_injections = v.parse()?,
                "--core-budget-mib" => profile.core_budget = Some(v.parse::<u64>()? * MIB),
                "--usb-budget-mib" => profile.usb_budget = Some(v.parse::<u64>()? * MIB),
                _ => {}
            }
        }
        if profile.send_days > profile.total_days {
            bail!("--send-days 不能大于 --days");
        }
        Ok(Self { profile, seed, realfs, firefly_img_mib, core_img_mib, out, keep, verbose, threads })
    }
}

pub const HELP: &str = "\
萤火之光 运营级回归测试 ops_regression

用法:
  cargo run --release --example ops_regression -- [选项]

选项:
  --profile <smoke|standard|stress|soak>  测试剖面（默认 smoke）
  --seed <N>                 随机种子（相同种子 => 相同拓扑、班次、流量与故障时间）
  --policy <default|tuned>   准入策略：出厂默认 / 运营调优
  --days <N> --send-days <N> 覆盖总模拟天数 / 发信天数
  --rate <F>                 覆盖每身份每日发信量
  --core-budget-mib <N>      覆盖骨干 U 盘单次快照预算
  --usb-budget-mib <N>       覆盖萤火 U 盘单次快照预算
  --crashes <N>              断电（SIGKILL 子进程同步）注入次数
  --no-probes                跳过定向探针
  --realfs                   macOS: 用 hdiutil 为每块 U 盘创建真实 FAT32/ExFAT 有限容量磁盘镜像
  --firefly-img-mib <N>      realfs 萤火 U 盘镜像容量（默认按预算推算）
  --core-img-mib <N>         realfs 骨干 U 盘镜像容量（默认按预算推算）
  --out <DIR>                报告输出目录（默认 validation/ops_regression）
  --keep                     保留模拟工作目录（节点数据库与 U 盘目录）以便事后取证
  --threads <N>              PoW 预计算线程数
  -v, --verbose              打印每次同步明细
";
