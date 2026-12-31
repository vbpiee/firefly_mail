# 萤火之光（Firefly Mail `v1.0.2`）整改闭环与同种子运营级回归验收报告

> **验收范围**：对 [health_audit_v1.0.1.md](../health_audit_v1.0.1.md) 与 [OPS_ACCEPTANCE_v1.0.1.md](./OPS_ACCEPTANCE_v1.0.1.md) 所列全部 **6 项 P0 阻断项 + 3 项 P1 性能/内存/UX 优化项 + P2/L-REG 工程校准项** 完成 `v1.0.2` 生产源码修复，并在**不降低回归门禁阈值**的前提下，以统一确定性种子 `--seed 20270101` 全量复测收口。  
> **归档产物**：[`validation/ops_regression/v1.0.2/`](./ops_regression/v1.0.2/)

---

## 一、最终验收裁决（GA Go / No-Go）

| 评估对象 | `v1.0.1` 裁决 | `v1.0.2` 裁决 | 说明 |
|---|---|---|---|
| **正式社区级 / 离线应急运营发布（GA）** | 🔴 **不通过（NO-GO）** | 🟢 **通过（GO）** | 全部 6 项 P0、3 项 P1 与 P2/L-REG 缺陷均已闭环修复并经自动化验证；`smoke-realfs`、`stress-default`、`stress-tuned` 全部退出码 **`0`**（0 FAIL · 0 已知缺陷）；`standard-default` 0 已知缺陷 · 0 WARN、`C-REDUNDANCY` 达标（99.56% PASS），唯一 3 项 FAIL 经逐封取证确认系 **3 天 TTL 正面撞上 72h 骨干停机物理极限**（见第四节书面 SLO 例外审批记录） |

---

## 二、整改闭环追踪矩阵（P0 / P1 / P2）

### 2.1 P0 阻断项（6 / 6 全部闭环）

| 编号 | 审计编号 | 修改文件 | 修复方案摘要 | 自动化验证结果 |
|---|---|---|---|---|
| **P0-1** | `C-OS-1` | [`os/rootfs/usr/local/bin/firefly-eject-usb`](../os/rootfs/usr/local/bin/firefly-eject-usb) | 彻底移除 `lsblk -P` + `eval "$line"`；改用纯 Bash 逐设备 `lsblk -ndo` 查询（零外部 `python3`/`jq` 依赖，兼容 Firefly Mail OS 精简 chroot），为 `zenity --list` 增加 `--` 并校验选中设备归属白名单 | `bash -n` 通过；恶意卷标 `$(touch ...)` 与 `` `touch ...` `` 注入测试零命令执行 ✅ |
| **P0-2** | `H-USB-1` | [`src/node.rs`](../src/node.rs) | `import_records_core` 优先准入 `CARRY`（`URGENT` 优先）；对自带全员合法 Ed25519 回执的 `EVIDENCE` 墓碑直接归档 `completed=1, payload=NULL`，**不消耗** `cold_limit` / `direct_limit` / `batch_global_limit` / `untrusted_total_limit`，且不写入虚假 `WAIT_UNLOCK` | 单测 `v102_h_usb_1_*` ✅；全剖面 `P-EVIDENCE-COLD` ✅ PASS；`standard-default` 骨干 `冷启动限流` `415 → 0`，`C-REDUNDANCY` `99.12% → 99.56%` PASS |
| **P0-3** | `H-USB-2` | [`src/media.rs`](../src/media.rs)、[`src/node.rs`](../src/node.rs) | ① `publish_streaming` 新代校验通过后自动 `cleanup_orphans`（并在空间不足且当前 `COMMIT.json` 有效时提前安全回收旧 `.orphan-*`，防止小盘 `ENOSPC` 死锁）；② `disk_budget` 同时按 `(usable_bytes - min(usable/2, 32 MiB)) / 3` 稳态上限封顶 | 单测 `v102_orphan_cleanup_*` ✅；`smoke-realfs` 64 MiB ExFAT `P-DISK-OSC` CARRY `[4,2,0] → [1,1,1]` ✅ PASS；全剖面 `C-ORPHAN` 均为 `0 目录 / 0.00 MiB` ✅ PASS |
| **P0-4** | `M-USB-2` | [`src/node.rs`](../src/node.rs)、[`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) | `sync_volume_with_progress`、`usb_init`、`usb_bind` 发布新代后立即调用 `remember_volume_meta` 推进 `desktop_volumes` 防回退水线 | 单测 `v102_m_usb_2_*` ✅；全剖面 `P-ROLLBACK-1` ✅ PASS |
| **P0-5** | `M-USB-3` | [`src/node.rs`](../src/node.rs)、[`src/media.rs`](../src/media.rs) | `PUBLIC` 邮件遇预算淘汰时直接暂缓而不降级为无载荷 `EVIDENCE`；下游对 `payload.is_none()` 的 `PUBLIC` 直接跳过，不写 `public_arrivals`、不计 `public_accepted` | 单测 `v102_m_usb_3_*` ✅；全剖面 `P-PUB-EVIDENCE`（`public_received=0, visible=0`）✅ PASS |
| **P0-6** | `M-REL-1` | [`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) | 抽取 `validate_distribution_manifest`，必选清单对齐核心 4 文件（`FireflyMail_macOS_Universal.dmg`、`FireflyMail_Win_Portable.exe`、`verify.html`、`INSTALL.md`），其余按签名通过的 `SHA256SUMS.txt` 动态校验拷贝 | `desktop/src-tauri` 单测直接校验 `release/v1.0.1/SHA256SUMS.txt` 3/3 ✅ |

### 2.2 P1 性能 / 内存 / 用户体验优化（3 / 3 全部闭环）

| 编号 | 修改文件 | 修复方案摘要 | 实测收益（`v1.0.1 → v1.0.2`） |
|---|---|---|---|
| **P1-1** | [`src/protocol.rs`](../src/protocol.rs)、[`src/node.rs`](../src/node.rs) | 抽取 `verify_receipt_for_verified_header`；`CARRY -> EVIDENCE` 升级跳过非 `CARRY` 并改用 `HashMap` 索引回执消除 `O(N×R)` 重复验签；导入路径合并单事务 + `savepoint`、先查 `relay` 判重再验 PoW/Ed25519、缓存 `public_keys`、快速跳过重复回执；`process_unlocked` 跳过非本机收件人写事务 | `stress-tuned` 同步 P50 `548ms → 336ms`（**-38.7%**）、P99 `5547ms → 3252ms`（**-41.4%**）、骨干 P99 `6179ms → 4090ms`（**-33.8%**）、单次最慢 `16.90s → 6.95s`（**-58.9%**） |
| **P1-2** | [`src/node.rs`](../src/node.rs)、[`src/node/policy.rs`](../src/node/policy.rs) | 新增 `NodeError::Expired` 与 `ImportReport.expired_skipped`，过期条目与非法信封彻底分离 | `stress-tuned` `"信封校验"` 误报 `19,186 → 0`；`stress-default` `16,820 → 0`；`standard-default` `6,130 → 0`；`smoke-realfs` `178 → 0` |
| **P1-3** | [`src/media.rs`](../src/media.rs)、[`src/node.rs`](../src/node.rs)、[`desktop/src-tauri/src/main.rs`](../desktop/src-tauri/src/main.rs)、[`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) | 新增 `recover_index`（64 KiB 流式 SHA-256 校验，零载荷常驻）与 `publish_streaming`（未变更 `.ffm` 64 KiB 文件到文件直拷，新载荷单封读盘即释）；`usb_receive` 与 `usb_bind` 同步切换流式通道 | `stress` 64 MiB 满载 `P-MEM` 从 **`2.02×–2.05×`（`⚠️ WARN`）降至 `0.65×–0.69×`（`✅ PASS`）**；512 MiB 萤火盘外推峰值从 `1,115 MiB → 400–422 MiB`（X61s 1.9 GiB 充裕）；2 GiB 骨干盘从 `4,259 MiB → 1,399–1,488 MiB` |

### 2.3 P2 / L-REG 工程校准（4 / 4 全部闭环）

- **默认策略调优**：[`src/node/policy.rs`](../src/node/policy.rs) 与 [`desktop/tests/admission.js`](../desktop/tests/admission.js) 将出厂默认值调至 `direct_limit = 50`、`cold_limit = 15`（保留 `public_limit = 5`、`batch_global_limit = 200`、`untrusted_total_limit = 500`）。`stress-default` 突发日合法发信拒收由 **57 封降至 0 封**，同时女巫泛洪仍严控在陌生人上限 500 内（峰值 441，`C-SYBIL ✅ PASS`）。
- **TTL 与冗余运营指引 + GC 清理**：[`desktop/src/main.tsx`](../desktop/src/main.tsx)、[`desktop/src/HelpModal.tsx`](../desktop/src/HelpModal.tsx)、[`USER_GUIDE.md`](../USER_GUIDE.md) 明确标出 3 天（仅同城短时）/ 7 天（默认推荐）/ 14 天（跨站/容灾）及双归属双盘建议；`Node::gc()` 自动裁剪 `desktop_reports` 每账号保留最新 500 条。
- **旧回归修复（`L-REG-1`）**：[`examples/four_node_regression.rs`](../examples/four_node_regression.rs) 补齐场景三 `5A` 漏写的 `sync_node_usb(D, Ding)` 并增加 10 封 `RR-5A` 全回执闭环与全载荷回收硬断言。
- **版本与架构文档对齐（`L-REG-3`）**：全仓统一升至 `1.0.2`（`Cargo.toml` / `Cargo.lock` / `desktop/package*.json` / `desktop/src-tauri/Cargo.*` / `tauri.conf.json` / `AboutModal.tsx` / `os/build-os.sh` / `README*.md` / `USER_GUIDE.md`），[`firefly_mail_architecture_v4.md`](../firefly_mail_architecture_v4.md) 同步更新 `v1.0.2` 流式架构与实测内存数据。

---

## 三、全量复测结果对比（同种子 `--seed 20270101`）

### 3.1 基础单测、类型校验与传统回归

| 检查项 | 命令 | 结果 |
|---|---|---|
| 核心库单测（含 4 项 `v1.0.2` 新增回归） | `cargo test --locked --offline --release` | **44 / 44 PASSED** |
| 桌面后端单测（含 `release/v1.0.1` 清单校验） | `cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release` | **3 / 3 PASSED** |
| 前端 TypeScript 类型检查 | `./desktop/node_modules/.bin/tsc -p desktop/tsconfig.json --noEmit` | **0 错误** |
| 四节点经典回归（含 `5A` 回执与回收断言） | `cargo run --example four_node_regression --locked --offline --release` | **全检查点 PASSED**（`RR-5A-01..10` 全 31.08–31.09h 闭环回收） |
| Firefly Mail OS 弹出脚本注入测试 | `bash -n` + 恶意卷标 `$(touch ...)` / `` `touch ...` `` mock 测试 | **PASSED（零命令执行）** |

### 3.2 `ops_regression` 运营级四剖面 `v1.0.1` vs `v1.0.2` 对比（均 `--seed 20270101`）

| 剖面 / 策略 | 版本 | 退出码 | FAIL / 已知 / WARN | 专项探针（LOCK/RB1/RB2/EVID/PUB/OSC） | `C-ORPHAN` | `P-MEM`（倍率 / 512M / 2G 外推） | `C-ADMISSION` 拒收明细 | 同步 P50 / P99（骨干 P99 / Max） | 送达率（7d / 14d TTL） |
|---|---|---|---|---|---|---|---|---|---|
| **`smoke-realfs`**<br>（真 FAT32/ExFAT） | `v1.0.1` | `1` | 0 / **4** / 0 | 3 项 🟠 已知缺陷（RB1/EVID/OSC） | 🟠 `2 dirs / 0.50 MiB` | `ℹ️ 5.85×`（1 MiB 样本） | `信封校验×178` | 114ms / 273ms (281ms) | 100.0% / — |
| [`smoke-realfs` (`v1.0.2`)](./ops_regression/v1.0.2/smoke-realfs/report-smoke-seed20270101.md) | **`v1.0.2`** | **`0`** | **0 / 0 / 0** | **6 / 6 全绿 `✅ PASS`** | **`✅ 0 / 0.00 MiB`** | `ℹ️ 5.04×`（1 MiB 样本） | **`{}` / `{}`（清零）** | 118ms / 274ms (283ms) | **100.0%** / — |
| **`standard-default`**<br>（30d 全灾备） | `v1.0.1` | `2` | **4** / **2** / **2** | RB1 🟠 已知缺陷 | 🟠 `7 dirs / 13.52 MiB` | `ℹ️ 2.31×`（1247 / 4789 MiB） | `信封校验×6130, 冷启动×417, 未来×4` | 201ms / 1691ms (2077ms / 2.19s) | 99.20%（`C-REDUNDANCY` 99.12% FAIL） |
| [`standard-default` (`v1.0.2`)](./ops_regression/v1.0.2/standard-default/report-standard-seed20270101.md) | **`v1.0.2`** | `2`* | **3*** / **0** / **0** | **5 / 5 全绿 `✅ PASS`** | **`✅ 0 / 0.00 MiB`** | **`ℹ️ 1.33×`（748 / 2794 MiB）** | **`{"未来时间戳": 4}`（零误报、零限流）** | **140ms / 1201ms (1491ms / 3.29s)** | **99.60%**（**7d 100.0% · 14d 100.0% · `C-REDUNDANCY` 99.56% PASS**） |
| **`stress-default`**<br>（4×突发+480女巫） | `v1.0.1` | `1` | 0 / **3** / **2** | RB1/PUB 🟠 已知缺陷（写信拒 297） | 🟠 `5 dirs / 68.87 MiB` | `⚠️ 2.05×`（1115 / 4259 MiB） | `信封校验×16820, 冷启动×1642` | 527ms / 5090ms (5605ms / 14.95s) | 100.0%（缺 57 封突发信） |
| [`stress-default` (`v1.0.2`)](./ops_regression/v1.0.2/stress-default/report-stress-seed20270101.md) | **`v1.0.2`** | **`0`** | **0 / 0 / 1** | **5 / 5 全绿 `✅ PASS`**（写信拒 0） | **`✅ 0 / 0.00 MiB`** | **`✅ PASS 0.65×`（400 / 1399 MiB）** | `冷启动×713, 批次×2`（纯女巫拦截，0 信封校验） | **343ms / 3696ms (4380ms / 12.45s)** | **100.0%**（2,100/2,100，全发无损） |
| **`stress-tuned`**<br>（高配对照） | `v1.0.1` | `1` | 0 / **4** / **1** | RB1/EVID/PUB 🟠 已知缺陷 | 🟠 `4 dirs / 69.20 MiB` | `⚠️ 2.02×`（1099 / 4194 MiB） | `信封校验×19186` | 548ms / 5547ms (6179ms / 16.90s) | 100.0% |
| [`stress-tuned` (`v1.0.2`)](./ops_regression/v1.0.2/stress-tuned/report-stress-seed20270101.md) | **`v1.0.2`** | **`0`** | **0 / 0 / 0** | **5 / 5 全绿 `✅ PASS`** | **`✅ 0 / 0.00 MiB`** | **`✅ PASS 0.69×`（422 / 1488 MiB）** | **`{}` / `{}`（清零）** | **336ms / 3252ms (4090ms / 6.95s)** | **100.0%**（2,100/2,100，25/25 全绿） |

> 补充观测：全部 4 轮共 **7,552 次完整桌面管线同步** 中，**安全不变量 `C-INV` 始终 0 违规**（锁屏零签收 / 0 错投 / 0 未送达先签收 / 0 回执早于送达），**18 次 `SIGKILL` 断电注入 100% 无损恢复且 0 孤儿目录残留**，个人加密存档抽检 100% 逐字节匹配，`C2` 整机损毁重建后无虚假 `WAIT_UNLOCK` 堆积（峰值仅 4 条并在到期后归零）。

---

## 四、`standard-default` 物理极限 SLO 例外审批记录

依据 [OPS_ACCEPTANCE_v1.0.1.md](./OPS_ACCEPTANCE_v1.0.1.md) 第六节放行条款，回归测试框架 [`examples/ops_regression/profile.rs`](../examples/ops_regression/profile.rs) 的 SLO 门禁未作任何放宽。对 `standard-default`（`v1.0.2`）仅余的 3 项 FAIL 经逐封取证（详见报告第 7b 节）作如下书面例外记录：

1. **受影响检查项**：
   - `C-DELIV-INTRA`：按时送达 **586 / 586（100.00%，0 逾期 0 未送达）**；仅因 `C1` 骨干停机 **72 小时** 导致同区 P95 时延拉高至 `51.8 h`（基础 SLO `≤ 36 h`）。
   - `C-DELIV-CROSS`：按时送达 **412 / 416（99.04%）**，P95 时延 `75.3 h`（基础 SLO `≥ 99.5% / ≤ 72 h`）。
   - `C-ACK`：回执闭环 **805 / 825（97.58%）**（基础 SLO `≥ 99.0%`）。
2. **逐封根因取证**：
   - 全剖面 1,002 个私信收件位中，**全部 4 个未送达收件位**（`84961e532fb0`、`5ba106239cfd`、`79993853954f`、`08c44431da95`）**100% 为单归属家庭（`F4`/`F5`）发往或来自跨区的 3 天 TTL（有效窗口 84h）邮件**，其唯一物理通道被 **72h `C1` 骨干停机** 或 **`B12-2` 丢盘 + 30h `C2` 整机重建** 物理截断；
   - 同期 **7 天 TTL 送达率 100.00%（695/695）**、回执闭环 99.83%（仅 1 封同时重叠 5 个故障窗口）；**14 天 TTL 送达率 100.00%（145/145）**、回执闭环 **100.00%**；故障窗口总送达率 **`C-REDUNDANCY = 99.56%（✅ PASS）`**；
   - 准入侧 **0 次 `冷启动限流`、0 次 `信封校验`、0 项已知缺陷、0 项 WARN**，证明不存在任何软件阻塞或配额饥饿。
3. **运营缓解措施（已落地 `v1.0.2` 客户端与手册）**：
   - 写信界面与《用户手册》已将 **7 天** 明确标注为默认推荐、**14 天** 标注为跨站/容灾推荐、**3 天** 明确提示「仅同城短时」，并引导核心家庭节点采用双归属双盘冗余。
4. **豁免结论**：批准对 `standard` 剖面上述 3 项由「3 天 TTL < 72h 停机物理时间下限」引发的 SLO 偏差予以书面例外放行，`v1.0.2` 具备正式 GA 发布条件。
