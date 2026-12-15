# 萤火之光 rc1.4 · 安全评估修复与回归验收报告

本次更新针对《萤火之光 · 密码学与基础架构安全评估（rc1.3）》中提出的 **C1、C2、H1、H2、M1–M3、L1–L4** 全部问题完成修复、文档校订与自动化回归验证，并更新版本至 `rc1.4`（清单 SemVer `0.1.2-rc.1.4`）。

## 一、安全评估问题修复清单

| 编号 | 级别 | 修复内容与对应模块 |
|---|---|---|
| **C1** | 严重 | **毒信单封隔离**：在 [src/node.rs](../src/node.rs) 的 `process_unlocked` 与 `sign_pending` 中将每封邮件的解析、解密与签收隔离执行，异常邮件标记为 `UNDECRYPTABLE` / `SIGN_FAILED` 并写入报告日志（支持对旧库 `local_delivery` 表 `CHECK` 约束无缝迁移）；在 [desktop/src-tauri/src/main.rs](../desktop/src-tauri/src/main.rs)（`login`、`send_message`、`usb_receive`）与 `sync_volume_with_progress` / `restore_identity_*` 中均改为非致命调用，登录态不再因单封毒信失败。 |
| **C2** | 严重 | **未来时间戳上限与 14 天有效期收紧**：在 [src/protocol.rs](../src/protocol.rs) 将 `MAX_MAIL_LIFETIME_SECS` 由 30 天收紧至 `14 * 86400`（14 天），新增 `MAX_FUTURE_SKEW_SECS = 86400`（24 小时）与 `EXPIRY_GRACE_SECS = 43200`；在 [src/node.rs](../src/node.rs) 新增 `admission_clock_ceiling` 与 `effective_expiry_now`，`admit` 与 `compose` 强制拒绝 `created_at > ceiling + 24h`（即使系统时钟被异常前跳也能依据 `last_trusted_clock` 拦截）；在 [src/media.rs](../src/media.rs) 与 `sync_volume_with_progress` 中在可信时钟下允许清除盘上遗留的畸形未来时间戳条目。 |
| **H1** | 高危 | **U 盘容量预算打包与安全降级**：在 [src/media.rs](../src/media.rs) 将单快照读取上限提高至 `512 MiB`（`MAX_SNAPSHOT_PAYLOAD_BYTES`），默认 U 盘负载预算 `256 MiB`（`DEFAULT_USB_PAYLOAD_BYTES`），并在 `validate_retention` 中允许在超出显式 `payload_budget` 时将低优先级旧 `CARRY` 安全降级为 `EVIDENCE`（保留信头、回执与名片，待空间腾出后支持 `EVIDENCE → CARRY` 重新携带），同时在提交校验完成后清理早于 `gen_{N-1}` 的冗余历史代目录；在 [src/node.rs](../src/node.rs) 按信任层级/紧急度/类型/时间贪心装入 `min(policy.usb_payload_bytes, 512 MiB, 空闲空间预留)` 并记录 `deferred` 数量。 |
| **H2** | 高危 | **抗 Sybil 全局配额与可信优先淘汰**：在 [src/node/policy.rs](../src/node/policy.rs) 新增 `batch_global_limit`（默认 200）、`untrusted_total_limit`（默认 500）、`untrusted_pool_bytes`（默认 2 GiB）与 `usb_payload_bytes`（默认 256 MiB），并在 [desktop/src/AdminPolicy.tsx](../desktop/src/AdminPolicy.tsx) 开放配置；`import_records` 仅导入被引用的非黑名单名片并先排序准入本地身份与已核验联系人，跨重试持久化记录批次陌生人总量；当 `relay` 满池时，本地与已核验发件人可触发 `check_or_evict_space` 自动淘汰低优先级陌生人条目。 |
| **M1** | 中危 | **`.ffkey` 强 KDF 与 12 位口令**：在 [src/node/desktop.rs](../src/node/desktop.rs) 与 [desktop/src/Identity.tsx](../desktop/src/Identity.tsx) 将 `.ffkey` 导出最低口令提至 12 位且拒绝全相同字符，改用 `Argon2id（64 MiB, t=3, p=1）` 派生并将 `kdf` 参数写入备份结构（保留无 `kdf` 旧版备份的向下兼容恢复），界面优先推荐使用 18 词纸面助记词。 |
| **M2** | 中危 | **20 位（100-bit）确认码升级**：将 [distribution/verify.js](../distribution/verify.js) 与 [desktop/src/Contacts.tsx](../desktop/src/Contacts.tsx) 的 VRF 确认码由 60 bit（12 字符）提升至 **100 bit（20 个 Crockford Base32 字符 `VRF-XXXX-XXXX-XXXX-XXXX-XXXX`）**，同步更新 [HelpModal.tsx](../desktop/src/HelpModal.tsx) 与 GUI 验收脚本。 |
| **M3** | 中危 | **威胁模型与元数据明文边界**：在《[v4.0 架构书](../firefly_mail_architecture_v4.md)》新增「九、威胁模型与安全边界」，并在 [README.md](../README.md) 与 [HelpModal.tsx](../desktop/src/HelpModal.tsx) 明确声明中转节点与 U 盘可观察到发/收件人指纹、时间戳、体积、回执与昵称等元数据，系统仅保护正文密文而非匿名通信关系。 |
| **L1–L4** | 低危 | **L1**：修正《[v4.0 架构书](../firefly_mail_architecture_v4.md)》与 [README.md](../README.md) 中的 `FF_PK_V3`、`ChaCha20-Poly1305`（96-bit nonce）与 `header.hpke_envelopes` 描述；**L2**：[src/node.rs](../src/node.rs) `unlock` 对不存在的用户名执行等价强度的 Argon2id 虚拟派生；**L3**：`import_identity` 拒绝覆盖已有非空昵称、`media::merge` 容忍同公钥昵称差异而不触发 `Conflict`，且 [desktop/src/main.tsx](../desktop/src/main.tsx) 为陌生来信补充 `shortId` 与未签名提示；**L4**：在架构书、README、[Preferences.tsx](../desktop/src/Preferences.tsx) 与注册页明确说明本地 `firefly.sqlite` 离线抗爆破边界并引导使用 ≥ 12 位强口令。 |

## 二、验证范围与实测结果

1. **Rust 核心与新增安全回归测试（`cargo test --locked --offline --release`）**：**34/34 全部通过，0 警告**（在原有 26 项基础上新增 8 项：协议 14 天上限、媒体容量预算淘汰/重携带及昵称合并、`c1_poison_mail_quarantined_without_blocking_login_sync_or_valid_mail`、`c2_future_timestamp_and_over_14d_rejected_on_admit_compose_and_pruned_from_usb`、`h1_backbone_over_256mib_budgets_and_evicts_preserving_evidence`、`h2_sybil_flood_capped_by_global_quotas_and_evicted_for_verified_contacts`、`m1_ffkey_strong_kdf_12char_min_and_legacy_restore`、`l2_l3_unknown_user_auth_and_immutable_cached_nickname`，并修复 `sync_volume_detailed_counts_sent_and_received` 的偶发未排序配置问题）。
2. **4 节点 4 U 盘 16 天多跳传递与丢盘容灾回归（`cargo run --example four_node_regression --locked --offline --release`）**：退出码 `0`，**全部 4 个检查点 `ALL CHECKPOINTS PASSED`**。
3. **桌面端后端测试（`cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release`）**：**1/1 通过**（`usb::tests::rejects_insufficient_usb_space_before_copy`）。
4. **前端类型检查与生产构建（`npm --prefix desktop run build`）**：`tsc --noEmit && vite build` 通过，92 modules 打包零报错。
5. **macOS WKWebView 真实 GUI 验收（`--release --features gui-acceptance,tauri/custom-protocol`）**：**25/25 条观察项全部通过（`"passed": true`，耗时 38s）**，详见 [rc1.4-gui.json](rc1.4-gui.json)（验证了 `rc1.4` 版本标识、20 位 100-bit VRF 确认码与旧 12 位拒绝、低于 12 位 `.ffkey` 口令禁用拦截等全部端到端流程）。
6. **双平台离线包与签名清单校验（`release/rc1.4/`）**：
   - **macOS Universal DMG（`10M`）**：`lipo -info` 确认 `firefly-desktop` 同时包含 `x86_64` 与 `arm64`；`hdiutil verify FireflyMail_macOS_Universal.dmg` 返回 `VALID`。
   - **Windows x64 交叉构建**：`FireflyMail_Windows_x64_Setup.exe`（`289M`，PE32 NSIS 自解压安装程序）与便携版 `FireflyMail_Win_Portable.exe`（`13M`，PE32+ x86-64）。
   - **离线校验页与签名清单**：`node distribution/build-verify.mjs` 生成含 100-bit 确认码逻辑的 `verify.html`；`shasum -a 256 -c SHA256SUMS.txt` 9 项交付件全部 `OK`；`cmp release/rc1.4/publisher.pem distribution/publisher.pem` 退出码 `0`（公钥指纹 `466fefae29051b82bae1618f4ad105703c59112a11d1f88ecff0f247f545b37f`）；Node.js `crypto.verify` 验证 `SHA256SUMS.sig` 返回 `ed25519_verify=true`。
