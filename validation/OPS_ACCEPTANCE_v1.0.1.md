# 萤火之光（Firefly Mail `v1.0.1`）项目运营级回归验收报告

> **验收角色**：项目验收经理（Acceptance Manager）  
> **被测基线**：`main` 分支 `904405a`（客户端 `v1.0.1` / 协议 `ffusb/3.1`，核心库零改动）  
> **新建回归项目**：[`examples/ops_regression/`](../examples/ops_regression/main.rs)（支持 `smoke` / `standard` / `stress` / `soak` 与 macOS `--realfs` 真块设备镜像）  
> **累计验证规模**：**7 轮全真运营仿真** · **14,295 次完整桌面管线 U 盘同步** · **7,650 封实发邮件（超 1.6 GiB 密文载荷）** · **28 次跨进程 `SIGKILL` 断电注入** · **真实 `FAT32`/`ExFAT` 块设备挂载**

---

## 零、验收总裁决（Go / No-Go Verdict）

| 评估对象 | 裁决 | 放行前提说明 |
|---|---|---|
| **小规模受控试点（≤ 2 骨干、低频文本、专人值守）** | ⚠️ **有条件放行（Conditional GO）** | 须禁用 `firefly-eject-usb` 恶意卷标风险或仅使用可信 U 盘、人工避免 U 盘装满超过物理容量的 $1/3$、避免仅靠 3 天 TTL 跨越长时间单点停机 |
| **正式社区级/离线应急运营发布（`v1.0.1` GA）** | 🔴 **不通过（NO-GO）** | 必须先修复 **6 项 P0 阻断缺陷**（均已由自动化探针或实盘稳定复现）并完成 **P1 高负载 CPU/内存热点优化**，再以同种子重跑 `ops_regression` 全剖面达到 **退出码 `0`（0 FAIL · 0 已知缺陷）** |

### 核心结论摘要

1. **核心协议与灾备韧性扎实（优秀）**：在 3 骨干三角全互联 + 9~12 家庭 + 17~23 块 U 盘的连续 14~46 天全真运营压测中，叠加 **72 小时骨干停机、骨干整机损毁并经 18 词助记词重建、多块骨干/萤火 U 盘在途丢失、载荷 1-bit 位翻转、时钟回拨至 2000 年/前跳 3 天、4 倍突发流量、480 封女巫泛洪、28 次真进程 `SIGKILL` 断电（含最危险的 `BeforeCommit` 窗口）**：
   - **安全不变量 0 违规**：全 7 轮 14,295 次同步中，**锁屏零签收、0 错投、0 未送达先签收、0 回执早于送达** 全部严格守住；
   - **端到端完整性 100%**：个人加密存档 `INBOX` 抽检（累计 > 2,000 份）逐字节 SHA-256 100% 一致，`SENT` 归档计数 100% 一致，全员签收载荷回收率 **100.0%**，超期运输残留 **0 条**；
   - **抗压与冗余表现亮眼**：在 64 MiB 严苛骨干预算下触发 **125~146 次超容量轮询调度**（单次最高暂缓 273 封）与 **224~238 次超 2,000 行多批次断点续扫**，**所有 7 天与 14 天 TTL 正常私信跨全剖面送达率 100.00%**，双归属家庭在主骨干停机 72 小时期间实现 **0 丢信**，28 次断电注入 **100% 无损恢复**。
2. **阻断正式放行的真实运营缺陷（均已实证复现）**：
   - **`H-USB-1`（高危）**：`import_records` 先于回执将历史 `EVIDENCE` 墓碑计入 `cold_limit=5`。`standard-default` 实测引发 **415 次 `冷启动限流`**，直接造成 `C1` 恢复与 `C2` 重建窗口内 **4 个正常收件位饿死超时**（A/B 对照 `standard-tuned` 后立即清零，同区送达率由 `99.49%` 跃升至 `100.00%`）；专项探针 `P-EVIDENCE-COLD` 100% 确定性复现。
   - **`H-USB-2`（高危）**：① 有限容量 U 盘双代并存引发携带量自我震荡淘汰（`P-DISK-OSC` 在真实 64 MiB ExFAT 实盘上复现连续 3 次无新信同步 CARRY `4 → 2 → 0`）；② 断电生成的 `.orphan-*` 永不回收（`stress` 单次高压断电永久泄漏 **68.87~69.20 MiB**，在 2 GiB 满载盘上数次断电即可触发 `ENOSPC` 死锁）。
   - **`M-USB-2`（中危）**：写盘发布新一代后未立即推进 `desktop_volumes` 水线，`P-ROLLBACK-1` 100% 复现插入旧代克隆盘被放行并分叉出新代。
   - **`M-USB-3`（中危）**：`PUBLIC` 邮件在预算受压降级为 `EVIDENCE` 后，下游同步误报 `public_received=1` 但公共广场可见 `0` 封（`P-PUB-EVIDENCE` 100% 复现）。
   - 另结合既有安全审计 [health_audit_v1.0.1.md](../health_audit_v1.0.1.md)，**`C-OS-1`**（Firefly Mail OS `firefly-eject-usb` 卷标 `eval` 命令注入）与 **`M-REL-1`**（`v1.0.1` 离线分发盘导出硬编码校验已删安装包导致 100% 失败）同列 P0 阻断项。
3. **新暴露的 3 项高负载性能与资源隐患（P1）**：
   - **内存峰值实测为载荷的 `2.04×`（非架构书 v4.0 宣称的 `1×`）**：跨 26.8 MiB / 64.0 MiB 三组子进程 `ru_maxrss` 实测拟合稳定线性律 `Peak RSS ≈ 67 MiB + 2.04 × Payload`。外推 **512 MiB 萤火盘** 仅 Rust 后端约 **1.11 GiB**（叠加 WebKitGTK/Tauri 桌面约 1.5~1.6 GiB，紧贴 X61s 1.9 GiB 物理内存红线），**2 GiB 骨干盘** 约 **4.2 GiB**（8 GB 骨干机可用但余量远低于预期）。
   - **高负载同步 CPU 热点（单次峰值 14.95~16.90 s）**：在 1,800+ 索引行下，[`src/node.rs`](../src/node.rs#L2188-L2211) 的 `CARRY -> EVIDENCE` 升级循环未跳过已是 `EVIDENCE` 的条目且线性扫描全部回执执行 `O(N×R)` Ed25519 重复验签；[`src/node.rs`](../src/node.rs#L1122-L1165) 的 `admit` 在查重前先执行 PoW+Ed25519 验签且逐条开启独立事务。在 X61s（Core 2 Duo 1.6 GHz）+ USB 2.0 上将放大至分钟级卡顿。
   - **过期索引误报为“信封校验”拒收**：[`src/node.rs`](../src/node.rs#L1132-L1134) 将过期邮件返回 `NodeError::Invalid("expired mail")`，被 [`import_records`](../src/node.rs#L1796-L1800) 归并计入 `"信封校验"`，导致 `stress-tuned` 产生 **14,442 次（骨干）+ 4,744 次（萤火）**“信封校验拒收”告警，在真实桌面端会持续向用户误报异常。

---

## 一、既有回归测试胜任度审查

对原仓库测试体系执行全量基线复测：
- Rust 核心单测：`cargo test --locked --offline --release` — **40/40 通过**（耗时 53.5s）；
- 原 4 节点回归：`cargo run --example four_node_regression --locked --offline --release` — 检查点 1~5 通过（耗时 93.9s），但实测确认存在 **`L-REG-1` 盲区**（场景三 `5A` 漏写 `sync_node_usb(D, Ding)` 导致 10 封回执从未回传、报表打印 `仅部分 / 超期清`，而检查点 5 未加断言予以拦截）。

从**运营验收经理**视角判定，原有测试在以下 **7 个维度不胜任正式上线验收**：

| 审查维度 | 原有回归测试现状 | 生产运营盲区与风险 |
|---|---|---|
| **1. 拓扑冗余与路由** | 仅 2 骨干 + 2 萤火单链（`A-C-D-B`），每机 1 账号 1 身份常驻解锁 | 无法检验 3 骨干三角环网、双归属家庭双盘冗余、同机多账号委托代收发与锁屏异步登录交错 |
| **2. 节点级灾备** | 仅测 U 盘丢失，从未模拟骨干站停机或整机损毁 | 无法验证骨干站断电 72h 积压疏通、整机报废后 18 词助记词重建与重授权骨干盘 |
| **3. 流量与抗压模型** | 40 封手工脚本邮件，无突发分布、无女巫混合攻击 | 测不出出厂默认 `direct_limit=20` / `cold_limit=5` 在真实社区突发流量与历史墓碑下的容量天花板 |
| **4. 真进程断电与互斥** | 单进程顺序调用，无真实进程中途杀断与并发竞争 | 测不出 `BeforeCommit` 窗口真断电（`SIGKILL`）、`.orphan-*` 泄漏与 `.firefly.lock` 跨进程互斥 |
| **5. 真实有限块设备** | 全程跑在宿主无限容量 `TempDir`，不走完整 `usb_sync` 管线 | 测不出真实 `FAT32`/`ExFAT` 有限容量双代自我震荡（`H-USB-2`）及写后克隆盘防回退漏洞（`M-USB-2`） |
| **6. 资源与性能定量** | 无同步耗时分位（P50/P99）与进程级内存峰值（`ru_maxrss`） | 无法验证 ThinkPad X61s（1.9 GiB）与骨干机（8 GB）的实际内存与耗时边界 |
| **7. 时钟异常与介质坏块** | 仅单元级时钟单测，未在多跳运营网中注入异常时钟与载荷位翻转 | 无法验证单机时钟异常或劣质 U 盘 1-bit 翻转是否会污染全网节点 |

---

## 二、全新运营级回归测试体系设计（`examples/ops_regression`）

### 2.1 模块结构

| 模块 | 职责说明 |
|---|---|
| [`examples/ops_regression/main.rs`](../examples/ops_regression/main.rs) | 离散事件调度主引擎、每日水位巡检、按 TTL/附件类别统计、未送达/未闭环邮件取证表及 Markdown/JSON/CSV 报告生成 |
| [`examples/ops_regression/profile.rs`](../examples/ops_regression/profile.rs) | 4 套内置剖面（`smoke` / `standard` / `stress` / `soak`）、`default` vs `tuned` 策略切换、固定种子复现与 SLO 门禁定义 |
| [`examples/ops_regression/world.rs`](../examples/ops_regression/world.rs) | 2~3 骨干节点 + 多家庭萤火节点（同机多账号委托、双归属双盘）、严格对齐桌面端 `usb_sync` 完整调用链、骨干整机毁损/助记词重建、黑盒介质与 SQLite 巡检 |
| [`examples/ops_regression/traffic.rs`](../examples/ops_regression/traffic.rs) | 泊松白天发信模型、突发日倍增、女巫泛洪、合法魔数混合附件（`txt`/`jpg`/`ogg`/`mp4`）、多线程 PoW/HPKE 预计算 |
| [`examples/ops_regression/ledger.rs`](../examples/ops_regression/ledger.rs) | 独立投递总账（Oracle），逐次观测并硬校验锁屏零签收、错投、未送达先签收、回执早于送达等安全不变量 |
| [`examples/ops_regression/probes.rs`](../examples/ops_regression/probes.rs) | 跨进程 `SIGKILL` 断电注入（`BeforeCommit`/`Random`）、`P-LOCK`、`P-ROLLBACK-1/2`、`P-EVIDENCE-COLD`、`P-PUB-EVIDENCE`、`P-DISK-OSC`、`P-MEM`（`wait4` + `ru_maxrss`）及 1-bit 位翻转 |
| [`examples/ops_regression/realfs.rs`](../examples/ops_regression/realfs.rs) | macOS `hdiutil` 自动创建/挂载/卸载有限容量 `MS-DOS FAT32` 与 `ExFAT` 稀疏块设备镜像 |

### 2.2 四套剖面与复现命令

```bash
# 1) 快速冒烟 + 真实有限容量 FAT32/ExFAT 镜像（含全部 6 项专项探针与 4 次断电）
cargo run --release --example ops_regression --locked --offline -- \
  --profile smoke --realfs --firefly-img-mib 64 --core-img-mib 96 --crashes 4 \
  --out validation/ops_regression/smoke-realfs

# 2) 标准 3 骨干三角拓扑 + 9 家庭 + 30 天全故障容灾（出厂默认 vs 调优 A/B）
cargo run --release --example ops_regression --locked --offline -- \
  --profile standard --policy default --out validation/ops_regression/standard-default
cargo run --release --example ops_regression --locked --offline -- \
  --profile standard --policy tuned --out validation/ops_regression/standard-tuned

# 3) 高负载抗压（3 骨干全互联 + 12 家庭 + 4x 突发 + 12x40 女巫泛洪 + 64/24 MiB 严苛预算 A/B）
cargo run --release --example ops_regression --locked --offline -- \
  --profile stress --policy default --out validation/ops_regression/stress-default
cargo run --release --example ops_regression --locked --offline -- \
  --profile stress --policy tuned --out validation/ops_regression/stress-tuned

# 4) 46 天长稳浸泡（数据库膨胀、GC 与长期回收稳定性）
cargo run --release --example ops_regression --locked --offline -- \
  --profile soak --policy tuned --out validation/ops_regression/soak-tuned
```

---

## 三、7 轮全量运营级实测总览

> 所有运行使用统一确定性随机种子 `--seed 20270101`；原始报告、JSON 指标与逐次同步 CSV 均已归档于 [`validation/ops_regression/`](./ops_regression/)。

| 剖面 / 运行 | 拓扑（骨干/家庭/U盘） | 模拟天数 | 实发邮件（总载荷） | 同步次数（非预期失败） | 正常私信送达（收件位） | 回执闭环率 | 同区 / 跨区 P95 | 公共覆盖 | 同步 P50 / P99（骨干 P99） | 骨干峰值中转 / DB | 安全违规 | FAIL / 已知缺陷 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| [`smoke`](ops_regression/report-smoke-seed20270101.md)（APFS） | 2 / 4 / 8 | 12d | 48（6.2 MiB） | 491（0） | **48/48 (100%)** | **100.0%** | 26.8h / 35.3h | 100.0% | 42ms / 125ms (136ms) | 48 条 / 9.2 MiB | **0** | 0 FAIL · 2 已知 |
| [`smoke-realfs`](ops_regression/smoke-realfs/report-smoke-seed20270101.md)（FAT32/ExFAT） | 2 / 4 / 8 | 12d | 48（6.2 MiB） | 491（0） | **48/48 (100%)** | **100.0%** | 26.8h / 35.3h | 100.0% | 143ms / 383ms (514ms) | 48 条 / 9.2 MiB | **0** | 0 FAIL · 4 已知 |
| [`standard-default`](ops_regression/standard-default/report-standard-seed20270101.md) | 3 / 9 / 17 | 30d | 928（234.0 MiB） | 2,397（0*） | 994/1002 (**99.20%**) | 97.45% | 52.6h / 75.7h | 99.6% | 201ms / 1.69s (2.08s) | 525 条 / 90.5 MiB | **0** | 4 FAIL · 2 已知 |
| [`standard-tuned`](ops_regression/standard-tuned/report-standard-seed20270101.md) | 3 / 9 / 17 | 30d | 928（234.0 MiB） | 2,397（0*） | **998/1002 (99.60%)** | 97.58% | 51.8h / 75.3h | 99.6% | 204ms / 1.71s (2.14s) | 525 条 / 87.9 MiB | **0** | 3 FAIL · 4 已知 |
| [`stress-default`](ops_regression/stress-default/report-stress-seed20270101.md) | 3 / 12 / 21 | 14d | 2,006（532.3 MiB） | 2,332（0） | **2030/2030 (100%)** | **99.07%** | 27.5h / 48.8h | 100.0% | 527ms / 5.09s (5.61s) | 1,868 条 / 262.1 MiB | **0** | 0 FAIL · 3 已知 |
| [`stress-tuned`](ops_regression/stress-tuned/report-stress-seed20270101.md) | 3 / 12 / 21 | 14d | 2,303（545.8 MiB） | 2,332（0） | **2100/2100 (100%)** | **99.21%** | 26.3h / 47.3h | 100.0% | 548ms / 5.55s (6.18s) | 2,165 条 / 289.2 MiB | **0** | 0 FAIL · 4 已知 |
| [`soak-tuned`](ops_regression/soak-tuned/report-soak-seed20270101.md) | 3 / 12 / 17 | 46d | 1,337（257.0 MiB） | 3,861（0） | **1493/1494 (99.93%)** | **99.14%** | 40.2h / 55.1h | 100.0% | 222ms / 1.19s (1.46s) | 380 条 / 95.5 MiB | **0** | 1 FAIL · 1 已知 |

*\*注：`standard` 中 1 次同步拒绝系故意对 `F5a` 注入载荷 1-bit 位翻转后系统按预期只读降级拦截，非预期故障为 0；`standard-default` 跑于加入 `P-EVIDENCE-COLD`/`P-PUB-EVIDENCE` 探针之前，故已知缺陷计 2 项，后续所有带探针运行均 100% 确定性触发全部 4 项已知缺陷。*

---

## 四、六大核心维度深度验收分析

### 4.1 拓扑冗余度与极限灾备韧性（`standard-tuned` & `soak-tuned`）

在 `standard-tuned`（3 骨干三角环网 `C0-C1-C2`、9 家庭中 3 户双归属、5 块骨干盘 + 12 块萤火盘）同时叠加 **8 项严重故障**（`B01-1` 丢失、`F1a` 丢失、`B12-2` 永久不补发、`C1` 停机 72h、`C2` 整机报废损毁 30h 后重建、`F4` 时钟回拨 2000 年、`F7` 时钟前跳 3 天、`F5a` 载荷 1-bit 位翻转、6 次 `SIGKILL` 断电）：

1. **按 TTL 档位的精确送达证据**：

| 剖面 | 3 天 TTL（84h 窗） | 7 天 TTL（180h 窗） | 14 天 TTL（348h 窗） |
|---|---|---|---|
| `standard-tuned`（含 72h 停机 + 30h 毁机重建） | 158/162（97.53%），回执 85.16% | **695/695（100.00%）**，回执 99.83%* | **145/145（100.00%）**，回执 **100.00%** |
| `stress-tuned`（4× 突发 + 480 女巫 + 丢盘 + 24h 停机） | **385/385（100.00%）**，回执 95.95% | **1,715/1,715（100.00%）**，回执 **100.00%** | — |
| `soak-tuned`（46 天 + 丢盘 + 48h 停机） | 237/238（99.58%），回执 94.39% | **1,011/1,011（100.00%）**，回执 **100.00%** | **245/245（100.00%）**，回执 **100.00%** |

*\*注：`standard-tuned` 中 615 封 7 天 TTL 仅 1 封回执未闭环（`594825049ade`），取证表证实其恰是被故意注入 1-bit 位翻转的 `.ffm` 文件本身！*

2. **冗余架构价值量化**：
   - `standard-tuned` 全部 4 个未送达收件位（`005fc97547d4`、`d3c4c8793f9f`、`03fcd52a3df1`、`523b2e214622`）经逐封取证确认，**100% 是单归属家庭（`F4`/`F5`）的 3 天 TTL（84h）正面撞上主骨干 `C1` 停机 72h 或 `C2` 毁机 30h 的物理时间极限**；
   - **双归属家庭（`F0`/`F3`/`F6`，各配 2 块萤火 U 盘连向 2 个骨干站）在主骨干 72h 完全离线期间实现 0 丢信**；
   - **骨干站整机损毁恢复验证通过**：`C2` 在 D09 12:00 清空全部 SQLite 数据（丢失 480 条在途中转），30h 后重建并用 **18 词助记词恢复全部身份**、重新授权骨干盘，系统通过 `B12-1`/`B20-1` 自动补回在途信件，且未发生任何身份冲突或加密存档损坏（仅观察到重建后 `EVIDENCE` 墓碑写入 `local_delivery='WAIT_UNLOCK'` 直至自然超期，属轻量状态冗余，不影响正常收发）。
   - **介质位翻转与时钟防卫验证通过**：`F5a` 载荷 1-bit 翻转被 `media::recover` 100% 检出并安全只读回退至 `gen=48`，无节点污染；`F7` 时钟前跳 3 天发出的邮件被骨干站拦截（`未来时间戳×4`），`F4` 时钟回拨 2000 年期间未触发任何误 GC。

---

### 4.2 出厂默认策略天花板与 `H-USB-1` 实证（A/B 对照）

同种子（`20270101`）两组 A/B 对比，直接量化了出厂默认准入策略（`direct_limit=20, cold_limit=5, untrusted_total_limit=500`）在真实社区运营中的业务影响：

| 对比维度 | `standard-default` | `standard-tuned` | `stress-default` | `stress-tuned` |
|---|---|---|---|---|
| 发信被 `direct_limit=20` 拦截 | 0 | 0 | **297 封**（含 **57 封突发日正常信** + 240 封女巫） | **0 封** |
| 骨干节点 `冷启动限流` 拒收次数 | **415 次** | **0 次** | **1,640 次** | **0 次** |
| 正常私信未送达收件位 | **8 个**（同区 3 + 跨区 5） | **4 个**（同区 **0** + 跨区 4） | 0 个（已提交中 100%，但 57 封未能发出） | **0 个**（2,100/2,100） |
| 故障窗口送达率（`C-REDUNDANCY`） | 99.12%（❌ FAIL） | **99.56%（✅ PASS）** | 100.00% | 100.00% |
| 突发日 P95 送达时延 | 50.8 h | 49.0 h | 46.3 h | **41.2 h（-5.1h）** |
| 女巫泛洪实际入池与送达 | — | — | 提交 240/480，陌生人活跃峰值 **253**（上限 500） | 提交 480/480，陌生人活跃峰值 **387**（上限 20,000） |

**核心运营洞察**：
1. **`standard-default` 暴露 `H-USB-1` 真实伤害**：当 `C1` 经历 72h 停机恢复或 `C2` 整机重建时，骨干盘携带 ~390 条历史已签收 `EVIDENCE` 墓碑与 ~90 条在途 `CARRY` 新信一次抵达；因 `import_records` 先将 `EVIDENCE` 送入 `admit` 耗尽 `cold_limit=5`，导致 415 次 `冷启动限流`，直接饿死 4 个原本能按时送达的收件位。
2. **默认 `direct_limit=20` 在 4× 突发日成为合法用户瓶颈**：`stress-default` 突发日单身份发送 20 封/日叠加在途未回执邮件，直接导致 **57 封合法用户邮件在写信阶段被拒**。
3. **防女巫与抗突发的最佳平衡点**：不应像 `tuned` 那样把 `untrusted_total_limit` 无脑放大到 20,000（这会放行全部 480 封女巫泛洪并拉高骨干同步 P99 约 +10%）；正确做法是 **代码层彻底修复 `H-USB-1`（`EVIDENCE` 不占在途配额）**，同时将运营推荐默认值调至 **`direct_limit = 40~60`、`cold_limit = 15~20`、`untrusted_total_limit = 500~1000`**。

---

### 4.3 高负载抗压、防饥饿轮询与女巫隔离（`stress-default` & `stress-tuned`）

在 3 骨干全互联 + 12 家庭 + 54 身份 + 21 块 U 盘的 14 天高压运行中（骨干 U 盘硬预算压至 **64 MiB**，萤火 U 盘压至 **24 MiB**，总密文载荷 **532~546 MiB** 达单骨干盘上限的 **8.5 倍**）：
- **防饥饿轮询验证通过**：`stress-default` / `stress-tuned` 分别触发 **125 次 / 146 次** 超预算暂缓（单次同步最高暂缓 **271 / 273 封**），叠加 `B12-1` 携带 290 封 CARRY 在途丢失与 `C0` 停机 24h，所有正常邮件（含 100~103 封加急、56~58 封大体积视频、54 封公共邮件）**零饥饿、100.00% 送达**；
- **超 2,000 行流式断点续扫验证通过**：骨干盘索引超过 2,000 行触发 **224 / 238 次** 多批次扫描（`clicks=2`），全部零异常收敛；
- **女巫泛洪隔离通过**：`stress-default` 中陌生人活跃条目峰值压制在 `253`（严格低于 `500` 上限），未对突发日正常业务造成任何丢信。

---

### 4.4 真实有限容量块设备（`FAT32` / `ExFAT`）与介质健康

在 `smoke-realfs`（macOS `hdiutil` 真实挂载 `64 MiB FAT32/ExFAT` 萤火盘 + `96 MiB ExFAT` 骨干盘）与 7 轮断电注入中：
- **底层原语兼容良好**：真实 `msdos`（FAT32）与 `exfat` 上，`flock` 跨进程互斥（`P-LOCK` 返回 `WouldBlock`）、目录 `fsync`、4 次 `SIGKILL` 断电恢复全部 100% 通过；同期同步耗时由宿主机 APFS（P50 42ms / P99 125ms）上升至真实块设备 **P50 143ms / P99 383ms（骨干 P99 514ms）**，完全可控。
- **两项高危介质缺陷被实盘坐实（`H-USB-2`）**：
  1. **双代自我震荡淘汰（`P-DISK-OSC`）**：在真实 `64 MiB ExFAT` 盘装入 4 封（~32 MiB）邮件后，连续 3 次 **0 新信同步**，盘上携带量实测骤降为 **`[4, 2, 0]`**（`deferred: [0, 2, 4]`）。根因是 [`src/node.rs`](../src/node.rs#L2145-L2152) 仅按当前 `available_space - 16 MiB` 算预算，未按物理总容量 $\frac{1}{3}$ 封顶以容纳 `gen_{N-2} + gen_{N-1} + .staging` 三代瞬时峰值。
  2. **`.orphan-*` 永久空间泄漏（`C-ORPHAN`）**：全部 7 轮测试均复现断电后 `.orphan-*` 目录永不清理；在 `stress-tuned` 中，`B01-1` 于 D03 22:13 遭遇 1 次 `BeforeCommit` 断电后，直至 D13 邮件全部清空，盘上仍永久死占 **66.3 MiB**（全网残留 **69.20 MiB**）。按比例换算，2 GiB 满载骨干盘遭遇 4 次断电即永久泄漏 **~8 GiB**，直接锁死 8~16 GiB 物理 U 盘。

---

### 4.5 内存峰值实测规律与高负载同步 CPU 瓶颈

#### （1）子进程真实内存峰值（`wait4` / `ru_maxrss`）

| 测试场景 | 探针盘载荷 | 基线 RSS（仅解锁） | 写盘峰值 RSS | 重读重写峰值 RSS | 增量 / 载荷倍率 | 外推 512 MiB 萤火盘 | 外推 2 GiB 骨干盘 |
|---|---|---|---|---|---|---|---|
| `standard-default`（C0） | 26.8 MiB | 66 MiB | 117 MiB | 128 MiB | **2.31×** | 1,247 MiB | 4,789 MiB |
| `standard-tuned`（C0） | 26.8 MiB | 66 MiB | 115 MiB | 122 MiB | **2.06×** | 1,119 MiB | 4,276 MiB |
| `stress-default`（C1） | 64.0 MiB | 67 MiB | 189 MiB | 198 MiB | **2.05×** | 1,115 MiB | 4,259 MiB |
| `stress-tuned`（C1） | 64.0 MiB | 67 MiB | 196 MiB | 189 MiB | **2.02×** | 1,099 MiB | 4,194 MiB |

- **定量结论**：实测呈现高度稳定的线性规律 **`Peak RSS ≈ 67 MiB + 2.04 × Snapshot_Payload`**，明显高于《v4.0 架构书》宣称的 *"1 倍快照体积（~2 GiB）"*。
  - **对 8 GB 骨干节点**：2 GiB 满载骨干盘峰值约 **4.2 GiB**，单应用可运行但须关闭其他内存大户，且架构文档应修正为实测口径。
  - **对 ThinkPad X61s（1.9 GiB 物理内存 / Firefly Mail OS）**：512 MiB 满载萤火盘仅 Rust 同步层就需要 **~1.11 GiB**，叠加 WebKitGTK + Tauri 前端（~350~500 MiB）将逼近 **1.5~1.6 GiB**，若遇 `usb_receive` / `usb_bind` 额外整盘 `media::recover` 极易触发 OOM Killer。

#### （2）高负载同步耗时飙升根因（单次峰值 14.95~16.90 s）

`stress` 中 64 MiB 骨干盘（~1,800 行索引、~1,800 条回执）单次同步 P99 达 **5.61~6.18 s**、单次最慢 **16.90 s**（Apple Silicon 宿主机；换算至 X61s Core 2 Duo + USB 2.0 预计需 **60~180 s**）。经源码逐行定位，存在 **3 处非必要 CPU/事务放大点**：
1. **[`src/node.rs#L2188-L2211`](../src/node.rs#L2188-L2211)**：`Promote CARRY -> EVIDENCE` 遍历全量 `merged.index` 时**未跳过已是 `EVIDENCE` 的条目**，且对每条目的每个收件人线性遍历全部 `receipts` 并重复执行 Ed25519 验签（`O(N × R)` 复杂度）。
2. **[`src/node.rs#L1122-L1165`](../src/node.rs#L1122-L1165)**：`admit()` 在查询 `relay` 判重前即执行 PoW + Ed25519 整头验签与载荷哈希校验，且逐条独立开启/提交 SQLite 事务（单次同步高达 ~1,800 次独立事务与重复验签）。
3. **[`src/node.rs#L1132-L1134`](../src/node.rs#L1132-L1134) 与 [`#L1796-L1800`](../src/node.rs#L1796-L1800)**：将已过期条目抛出 `NodeError::Invalid("expired mail")` 并归类为 `"信封校验"`，导致 `stress-tuned` 累计误报 **19,186 次**“信封校验拒收”，既浪费验签算力又在客户端误导用户。

---

### 4.6 46 天长稳浸泡稳定性（`soak-tuned`）

在连续 46 天（30 天持续发信 + 16 天完整排空）、3,861 次同步、1,174 次 Argon2id 登录、1,337 封邮件（257.0 MiB）的长周期运行中：
- **送达与可靠性**：正常私信 **1,493 / 1,494（99.93%）** 按时送达，回执闭环 **99.14%**，公共覆盖 **100.0%**，非预期同步失败 **0 次**，安全不变量 **0 违规**；
- **数据库与 GC 收敛轨迹**（骨干中转池条目 / 载荷 MiB / SQLite 文件 MiB）：

| 模拟天数 | `C0`（relay / 载荷 / DB） | `C1`（relay / 载荷 / DB） | `C2`（relay / 载荷 / DB） | 状态判定 |
|---|---|---|---|---|
| D00 | 0 / 0.0 / 1.2 MiB | 0 / 0.0 / 1.2 MiB | 0 / 0.0 / 1.1 MiB | 初始空库 |
| D10 | 311 / 5.0 / 36.7 MiB | 310 / 12.2 / 28.3 MiB | 303 / 6.0 / 27.0 MiB | 稳态爬坡 |
| D20（C2 停机 48h） | 372 / 5.0 / 55.7 MiB | 373 / 3.4 / 64.3 MiB | 380 / 6.2 / 46.5 MiB | 稳态平台（~370 条） |
| D30（发信结束） | 305 / 17.8 / 69.0 MiB | 306 / 14.7 / 95.5 MiB | 303 / 10.6 / 55.0 MiB | 稳态封顶 |
| D45（全排空） | **0 / 0.0 / 69.0 MiB** | **0 / 0.0 / 95.5 MiB** | **0 / 0.0 / 56.0 MiB** | 100% 归零、无膨胀泄漏 |

- **结论**：`relay`、`receipts`、`admission_batches`、`pending_receipts`、`core_dispatch_history` 均按期收敛至 `0` 无泄漏；SQLite 文件因未执行 `VACUUM` 保持峰值页复用体积（56~95 MiB），无持续线性膨胀风险。*（轻微优化建议：`desktop_reports` 目前仅查询 `LIMIT 100` 未定期裁剪旧行，可在 `gc()` 顺带保留最近 500 条。）*

---

## 五、`v1.0.2` 上线放行整改清单（Go / No-Go Gate）

### P0 — 正式发布前必须修复（阻断项，6 项）

| 编号 | 缺陷来源 | 代码定位 | 修复要求 | 自动化验收门禁 |
|---|---|---|---|---|
| **P0-1** | `C-OS-1` | [`firefly-eject-usb#L10-L12`](../os/rootfs/usr/local/bin/firefly-eject-usb#L10-L12) | 彻底移除 `eval "$line"`，改用 `lsblk -J` + `python3` 安全解析，杜绝恶意 U 盘卷标命令执行 | 代码审查 + 恶意卷标 `$(touch ...)` 单测验证 |
| **P0-2** | `H-USB-1` | [`src/node.rs#L1739-L1805`](../src/node.rs#L1739-L1805) | `import_records` 优先准入 `role=="CARRY"`（且 `URGENT` 优先）；自带全员合法回执的 `EVIDENCE` 直接归档 `completed=1`，**不消耗** `cold_limit` / `direct_limit` / `batch_global_limit` / `untrusted_total_limit` | `P-EVIDENCE-COLD` 转 `✅ PASS`；`standard-default` `C-REDUNDANCY` 转 `✅ PASS` |
| **P0-3** | `H-USB-2` | [`src/node.rs#L2145-L2152`](../src/node.rs#L2145-L2152)、[`src/media.rs#L1247-L1265`](../src/media.rs#L1247-L1265) | ① 新代提交并校验通过后清理早于上一代的 `.orphan-*`；② `disk_budget` 同时按 `(total_bytes - 32 MiB) / 3` 封顶，消除双代自我震荡 | `C-ORPHAN` 与 `P-DISK-OSC`（64 MiB ExFAT）均转 `✅ PASS` |
| **P0-4** | `M-USB-2` | [`src/node.rs#L2499-L2545`](../src/node.rs#L2499-L2545)、[`desktop/src-tauri/src/usb.rs#L125-L152`](../desktop/src-tauri/src/usb.rs#L125-L152) | `sync_volume_with_progress`、`usb_init`、`usb_bind` 发布新代成功后立即调用 `remember_volume_meta` 推进 `desktop_volumes` 水线 | `P-ROLLBACK-1` 转 `✅ PASS` |
| **P0-5** | `M-USB-3` | [`src/node.rs#L1178-L1190`](../src/node.rs#L1178-L1190)、[`#L1790-L1792`](../src/node.rs#L1790-L1792) | `PUBLIC` 邮件遇预算淘汰时直接暂缓而不降级为无载荷 `EVIDENCE`（且下游 `payload.is_none()` 时不写 `public_arrivals`、不计 `public_accepted`） | `P-PUB-EVIDENCE` 转 `✅ PASS` |
| **P0-6** | `M-REL-1` | [`desktop/src-tauri/src/usb.rs#L237`](../desktop/src-tauri/src/usb.rs#L237) | 离线分发盘必选清单对齐 `v1.0.1+` 精简包（`macOS_Universal.dmg`、`Win_Portable.exe`、`verify.html`、`INSTALL.md`），其余按 `SHA256SUMS.txt` 动态校验拷贝 | `usb.rs` 单元测试覆盖当前 `release/` 清单通过 |

### P1 — 高负载性能与低配专机（X61s）稳定性优化（强烈建议随 `v1.0.2` 落地）

1. **消除同步 `O(N×R)` 重复验签与逐行事务**：
   - `sync_volume_with_progress`（`#L2188`）跳过 `role != "CARRY"` 并改用 `HashMap<mail_id, Vec<&Receipt>>` 索引回执；
   - `admit()` 先查 `relay` 判重（已存在且 `header` 字节一致且无需补载时直接跳过 PoW 与 Ed25519 重验），并对单批次导入合并事务。
2. **拆分“已过期跳过”与“信封校验失败”**：避免把正常等待清理的过期条目误计入 `"信封校验"` 惊扰用户。
3. **压降同步内存峰值（目标 `≤ 1.3×` 载荷）**：`media::publish` 与 `sync_volume_with_progress` 改用流式按路径拷贝未变更 `.ffm`（不再把全盘载荷一次性读入 `BTreeMap<String, Vec<u8>>`），并同步消除 `usb_receive` / `usb_bind` 的整盘 `media::recover` 内存占用，确保 X61s（1.9 GiB）与 8 GB 骨干机留足安全余量。

### P2 — 运营默认值、文档口径与旧回归校准

1. 修复 `H-USB-1` 后，建议将默认准入策略微调为 `direct_limit = 40~60`、`cold_limit = 15~20`（兼顾突发日可用性与抗女巫能力）；
2. 在客户端与用户手册明确提示：**跨骨干或可能遇停机的场景建议使用默认 7 天（或 14 天）有效期**，3 天仅用于低时延同城短平快沟通；核心家庭节点建议双归属配 2 块萤火盘；
3. 修正《[v4.0 架构书](../firefly_mail_architecture_v4.md)》中同步内存峰值“1 倍快照体积”的表述（或在完成 P1 流式改造后再实测验证）；
4. 补齐原 [`examples/four_node_regression.rs`](../examples/four_node_regression.rs#L1120-L1122) 场景三 `5A` 漏写的 `D -> Ding` 同步与回执闭环断言，并同步根 [`Cargo.toml`](../Cargo.toml#L3) 版本号。

---

## 六、`v1.0.2` 复测放行签收标准

开发团队完成上述 P0（及 P1）修复后，按以下固定命令复测，**全部满足方可签发 GA 放行**：

1. `cargo test --locked --offline --release` 与 `cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release` **100% 通过**；
2. `ops_regression` 复测 **`smoke-realfs`**、**`standard --policy default`**、**`stress --policy default`**、**`stress --policy tuned`**（统一 `--seed 20270101`）：
   - `P-LOCK`、`P-ROLLBACK-1/2`、`P-EVIDENCE-COLD`、`P-PUB-EVIDENCE`、`P-DISK-OSC`、`C-ORPHAN` **全部转绿（`✅ PASS`）**；
   - `C-INV` 保持 **0 违规**，`C-CRASH` **100% 恢复**，`C-EXPIRY` **0 残留**；
   - `standard-default` 不再出现 `冷启动限流` 饿死正常信件，`C-REDUNDANCY` 达标；
   - 所有剖面进程退出码为 **`0`**（若物理极限导致的 3 天 TTL 跨 72h 停机需豁免，须以书面 SLO 例外审批记录）。
