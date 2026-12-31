# 萤火之光（Firefly Mail `v1.0.1`）项目健康度与全真 U 盘回归审计报告

> **审计基线**：`main` 分支最新提交 `904405a`（客户端 `v1.0.1` + `Firefly Mail OS` X61s 双系统工具链）  
> **代码零改动确认**：所有编译产物与挂载沙箱均隔离于外部临时目录，原仓库源码未做任何修改。  
> **全真 U 盘测试程序**：基于 macOS `hdiutil` 的独立外部全真块设备测试工程（创建真实 `MS-DOS FAT32` 与 `ExFAT` 块设备 `/dev/diskXs1`，逐跳执行物理挂载 `attach` → 桌面完整同步管线 → 刷盘卸载 `detach` / 强制拔盘 `detach -force` / 块镜像字节克隆；现已整合进 [`examples/ops_regression/`](./examples/ops_regression/main.rs)）。

---

## 一、总体健康度评估结论

1. **密码学与前序安全加固（优秀）**：前次 `rc1.3` 审计指出的 **12 项问题（`C1/C2/H1/H2/M1–M3/L1–L4`）已在 `rc1.4`–`v1.0.1` 中 100% 闭环修复并配有专项单测**（核心库 40 项单测、桌面端 2 项单测、TypeScript 编译校验及 `rc1.4 / rc1.5 / v1.0.1` 离线包 `SHA256SUMS.sig` Ed25519 验签全部通过）。
2. **真实 `FAT32` / `ExFAT` 文件系统兼容性（良好）**：在真实挂载的 `msdos`（FAT32）与 `exfat` 块设备上，目录 `fsync`、`.firefly.lock` 排他 `flock`、文件系统自动识别、Windows/macOS 系统噪声文件（`.DS_Store`、`._COMMIT.json`、`.Trashes`、`System Volume Information`）抗干扰、4 节点 3 跳加密投递、同机多账号签名委托、锁屏拒签、`COMMIT.json` 扇区损毁只读回退及双 ExFAT 骨干盘轮询均实测通过。
3. **新暴露的重大缺陷与回归盲区（需在下一小版本 `v1.0.2` 修复）**：一旦从宿主机无限容量的 `TempDir` 切换到**真实有限容量 U 盘块设备**与**跨节点多代墓碑流转**，暴露出 **1 个严重 OS 命令注入漏洞、2 个高危传输/存储缺陷、3 个中危功能与防回退漏洞**，以及原版 `four_node_regression.rs` 场景三的一处漏同步与断言缺失。

| 级别 | 编号 | 模块定位 | 核心问题摘要 | 验证方式 |
|---|---|---|---|---|
| 🔴 严重 | **C-OS-1** | [firefly-eject-usb](./os/rootfs/usr/local/bin/firefly-eject-usb#L10-L12) | 对 `lsblk -P` 输出执行 `eval "$line"`，恶意 U 盘卷标 `LABEL` 可触发任意命令执行 | 代码审计 |
| 🟠 高危 | **H-USB-1** | [node.rs](./src/node.rs#L1711-L1792) | `import_records` 先于回执准入 `EVIDENCE` 墓碑，耗尽 `cold_limit` 导致唯一在途 `URGENT CARRY` 新信被拒收 | 真实 FAT32 实盘复现 |
| 🟠 高危 | **H-USB-2** | [node.rs](./src/node.rs#L2145-L2152) / [media.rs](./src/media.rs#L1147-L1265) | 有限容量 U 盘双代并存引发携带量 `4→1→0` 自我震荡淘汰；中途拔盘 `.orphan-*` 永不清理直至 `ENOSPC` 死锁 | 真实 64 MiB ExFAT 实盘复现 |
| 🟡 中危 | **M-REL-1** | [usb.rs](./desktop/src-tauri/src/usb.rs#L237) | `v1.0.1` 发行包移除 Win 安装版与 WebView2，但 `export_distribution` 仍硬编码校验，离线分发盘导出 100% 失败 | `release/v1.0.1` 实测复现 |
| 🟡 中危 | **M-USB-2** | [node.rs](./src/node.rs#L2103-L2545) / [usb.rs](./desktop/src-tauri/src/usb.rs#L135-L147) | `sync_volume` / `usb_bind` 发布新代后漏更 `desktop_volumes` 水线，重插上一代物理克隆盘可绕过防回退检测 | ExFAT `.dmg` 字节克隆复现 |
| 🟡 中危 | **M-USB-3** | [node.rs](./src/node.rs#L1279-L1381) | `PUBLIC` 邮件被容量预算降级为 `EVIDENCE` 空头后，下游节点误报「公共广场新收 1 封」但广场实际可见为 `0` | 真实 ExFAT 骨干盘复现 |
| ⚪ 低危 | **L-REG-1~3** | [four_node_regression.rs](./examples/four_node_regression.rs#L1118-L1131) 等 | 场景三 `5A` 回执归还漏掉 `D->Ding` 同步且无断言；`usb_receive`/`usb_bind` 全盘读入内存（X61s OOM 风险）；根 `Cargo.toml` 版本号仍为 `0.1.0` | 回归日志与代码审计 |

---

## 二、测试套件实测执行总览

### 2.1 仓库内置测试与发布产物校验结果

| 测试项 | 命令 / 对象 | 结果 |
|---|---|---|
| 核心密码学与节点引擎单测 | `cargo test --locked --offline --release` | **40 / 40 通过** |
| 桌面宿主后端单测 | `cargo test --manifest-path desktop/src-tauri/Cargo.toml` | **2 / 2 通过** |
| 前端 TypeScript 严格类型检查 | `tsc -p desktop/tsconfig.json --noEmit` | **通过（0 错误）** |
| 原版 4 节点 16 天+轮询回归 | `cargo run --example four_node_regression --release` | **检查点 1–5 通过**（发现 5A 回执未闭环盲区） |
| 内置显式挂载工具（实盘 ExFAT） | `media_image init/append/recover` + `family_letter`（挂载于 `bins.dmg`） | **全部通过**（`normal_confirmed: 2/2`） |
| 离线发行包哈希与签名链 | `release/{rc1.4, rc1.5, v1.0.1}/SHA256SUMS.{txt,sig}` | **全部 SHA-256 匹配，`ed25519_sig_ok=true`** |

### 2.2 全真块设备 U 盘模拟套件（`usb-full-sim`）实测结果

```text
=== [Suite 1] 真实 FAT32 / ExFAT 块设备原语、目录 fsync、flock 互斥锁与系统噪声测试 ===
  ✓ FAT32 块设备挂载验证通过：detect_filesystem_type=msdos · flock 并发互斥生效 · 系统噪声文件免疫 · 卸载重挂字节级一致（剩余空间 62.8 MiB）
  ✓ ExFAT 块设备挂载验证通过：detect_filesystem_type=exfat · flock 并发互斥生效 · 系统噪声文件免疫 · 卸载重挂字节级一致（剩余空间 63.6 MiB）

=== [Suite 2] 4 节点多跳接力 + 锁屏拒签 + 丢盘损毁换新 + 骨干轮询（全真挂载 FAT32/ExFAT U 盘） ===
  ✓ 4 节点全真挂载 FAT32/ExFAT 接力通过：双账号同机委托 + 锁屏拒签 + COMMIT.json 损毁回退换新盘 + 2/2 签收负载清零 + 3d+12h 超期回收 + 双 ExFAT 骨干盘零回执互补轮询全部通过！

=== [Suite 3] 物理拔盘中断恢复、双代空间峰值与有限容量 U 盘 `.orphan-*` 空间泄漏实测 ===
  [实测 3.1] 64 MiB ExFAT 物理盘初始化后可用空间: 63.77 MiB
  [实测 3.2] 第 1 次同步 (gen=2): 装入 4 封 (~32 MiB), 暂缓 0 封, 盘上剩余空间 31.64 MiB
  [实测 3.3] 第 2 次无新信同步 (gen=3): 盘上携带数从 4 封骤降至 1 封 (暂缓 3 封), 剩余空间 23.62 MiB
  [实测 3.4] 第 3 次无新信同步 (gen=4): 盘上携带数进一步降至 0 封 (暂缓 4 封), 剩余空间 55.68 MiB
  [实测 3.5] 3 次写盘中途拔盘后：数据 0 损坏安全恢复，但盘上永久残留 6 个 `.orphan-*` 目录（共占用 12.04 MiB 永不回收）

=== [Suite 4] 边界场景与深层缺陷探测（真实 ExFAT/FAT32 块设备验证） ===
  [探测 4A] 8 条已完结 EVIDENCE 墓碑 + 1 封唯一在途 URGENT CARRY 同步至新骨干节点 E：admitted=5, rejected='冷启动限流 4', 新信是否成功入池中转=false
  [探测 4B] PUBLIC 邮件在骨干盘被容量预算降级为 role=EVIDENCE (deferred=1) 后同步至节点 2：节点 2 报告 public_received=1，但公共广场实际可见邮件数=0
  [探测 4C-1] 节点自身发布 gen=3 后（未额外调 usb_inspect），立即插入克隆的旧版 gen=2 物理镜像：remember_volume_meta 放行回退=true
  ✓ [探测 4C-2] >2000 行跨拔插断点续扫通过；水线推进至 gen=3 后再次插入 gen=2 克隆盘被正确拦截。
  [探测 4D] 客户端 `export_distribution` 导出校验 release/v1.0.1: missing=["FireflyMail_Windows_x64_Setup.exe", "MicrosoftEdgeWebView2RuntimeInstallerX64.exe"]
```

---

## 三、重点问题详述与修复建议

### 🔴 C-OS-1：`firefly-eject-usb` 卷标 `eval` 命令注入（Firefly Mail OS）

- **代码定位**：[firefly-eject-usb#L10-L12](./os/rootfs/usr/local/bin/firefly-eject-usb#L10-L12)
  ```bash
  while IFS= read -r line; do
    NAME="" MOUNTPOINT="" LABEL="" SIZE="" PKNAME="" TRAN=""
    eval "$line"
  ```
- **漏洞机理**：`util-linux` 的 `lsblk -P` 仅在双引号内转义 `"` 与 `\`，**不会转义 `$` 和反引号 `` ` ``**。社区接力场景下 U 盘本身来自不可信第三方，攻击者只需格式化一张卷标含 `` `sh ...` `` 或 `$(...)`（ExFAT 支持 11 个字符、ext4 16 字符、NTFS 32 字符）的 U 盘，当专机用户点击桌面顶栏「安全弹出 U 盘」时，`eval` 即以 `firefly` 桌面用户权限执行任意命令，可直接窃取或破坏 `/firefly/data/firefly.sqlite`。
- **修复建议**：严禁对外部设备元数据使用 `eval`；改用 `lsblk -J`（配合 `python3 -c` / `jq` 解析 JSON）或按 `\0` / 固定单列读取并在 Bash 中逐字段正则提取，完全不做 shell 求值。

---

### 🟠 H-USB-1：已完结 `EVIDENCE` 墓碑先于回执入池，触发 `cold_limit` 拒收唯一在途新信

- **代码定位**：[node.rs#L1711-L1792](./src/node.rs#L1711-L1792)（`Node::import_records`）
- **实盘复现（探测 4A）**：
  1. Alice 在过去 7 天内发过 8 封已全部送达并签收的邮件，在 FAT32 萤火盘上均已回收负载变为 `role = "EVIDENCE"`（`0 B` 载荷，且 `receipts.jsonl` 中带有完整合法回执）。
  2. 次日 Alice 新发 **1 封 `URGENT` 求救信**（盘上唯一一封 `role = "CARRY"` 的在途邮件）。
  3. 该 U 盘插入尚未见过前 8 封历史信的骨干节点 E（或尚未将 Alice 标为「已核验联系人」的收件节点）时，`import_records` 按 `mail_id` 字典序遍历 `snap.index`，且**在 `snap.receipts` 导入之前**把 `EVIDENCE` 行全部按 `completed = 0` 送入 `admit()`。前 5 条历史 `EVIDENCE` 墓碑直接占满 `cold_limit = 5`，导致唯一在途的 `URGENT CARRY` 邮件被拒收（`rejected='冷启动限流 4'`），随后回执导入才将那 5 条墓碑标为 `completed = 1`。
- **修复建议**：
  1. 在 `import_records` 中**优先准入 `role == "CARRY"`（且 `URGENT` 优先）的活跃邮件**，再处理 `role == "EVIDENCE"`；
  2. 对于 `snap.receipts` 中已自带全员合法签收回执的 `EVIDENCE` 条目，直接以 `completed = 1, payload = NULL` 归档证据，**不消耗在途活跃配额（`direct_limit` / `cold_limit` / `batch_global_limit` / `untrusted_total_limit`）**。

---

### 🟠 H-USB-2：有限物理容量 U 盘上的「双代空间自我震荡淘汰」与 `.orphan-*` 永久空间泄漏

- **代码定位**：
  - 预算计算：[node.rs#L2145-L2152](./src/node.rs#L2145-L2152)
  - 孤儿目录重命名与旧代清理：[media.rs#L1147-L1152](./src/media.rs#L1147-L1152)、[media.rs#L1247-L1265](./src/media.rs#L1247-L1265)
- **实盘复现（Suite 3，64 MiB ExFAT 实盘）**：
  1. **携带量自我震荡（`4 → 1 → 0` 封）**：双代原子提交在写入 `gen_N` 时，盘上同时存有 `gen_{N-2}`（`COMMIT.prev`，提交完成后才删除）与 `gen_{N-1}`（`COMMIT.json`）。当单次装盘超过物理 U 盘总容量的 $\frac{1}{3}$（例如 64 MiB 盘首次装入 32 MiB / 4 封信，或 4 GiB 骨干盘首次装入 2 GiB），下次同步（哪怕 0 封新信）读取到的 `available_space` 已被上一代占去一半，`disk_budget` 骤降，系统会把**原本已经在 U 盘上的邮件自己淘汰成 `EVIDENCE`**（实测连续两次同步从 4 封掉到 1 封再掉到 0 封）。
  2. **`.orphan-*` 永不回收致 `ENOSPC`**：每次同步中途拔盘或掉电重插，`.staging` 被重命名为 `.orphan-<timestamp>-.staging`；而提交成功后的清理逻辑只删 `gen_XXXXXX`，**永不删除 `.orphan-*`**。实测几次拔盘后 `.orphan-*` 即可把小容量或高负载 U 盘彻底占满至 `os error 28` / `MediaError::Space`。
- **修复建议**：
  1. **安全回收 `.orphan-*`**：当新一代 `COMMIT.json` 完成落盘并校验通过（双代 `COMMIT.json` + `COMMIT.prev` 均完整可验证）后，一并清理早于上一代的陈旧 `.orphan-*` 目录（或提供超过阈值/代际后的自动回收）。
  2. **单代预算与盘总容量匹配**：通过 `statfs` / `GetDiskFreeSpaceExW` 获取 U 盘**总容量 `total_bytes`**，将 `disk_budget` 同时约束在 `(total_bytes - 32 MiB) / 3` 以内（为 `gen_{N-2}` + `gen_{N-1}` + `.staging` 三代瞬时峰值留足确定性余量），彻底消除跨代锯齿震荡。

---

### 🟡 M-REL-1：`v1.0.1` 离线分发包与客户端「制作客户端离线分发盘」清单不一致

- **代码定位**：[usb.rs#L237](./desktop/src-tauri/src/usb.rs#L237) vs `release/v1.0.1/SHA256SUMS.txt`
- **问题详情**：`v1.0.1` 发行目录精简掉了 `FireflyMail_Windows_x64_Setup.exe`（289 MB）与 `MicrosoftEdgeWebView2RuntimeInstallerX64.exe`（282 MB），仅保留 `FireflyMail_Win_Portable.exe` 与 `FireflyMail_macOS_Universal.dmg`。但 `export_distribution` 仍硬编码校验旧版 6 项必选文件名，导致用户在 `v1.0.1` 客户端中选择 `release/v1.0.1` 导出离线安装包到 U 盘时 **100% 失败**。
- **修复建议**：将 [usb.rs#L237](./desktop/src-tauri/src/usb.rs#L237) 的必选清单改为校验核心必需项（`FireflyMail_macOS_Universal.dmg`、`FireflyMail_Win_Portable.exe`、`verify.html`、`INSTALL.md`），对可选的 Setup / WebView2 / Linux 包只要出现在签名通过的 `SHA256SUMS.txt` 中即一并校验拷贝，并在 `usb.rs` 单测中直接针对 `SHA256SUMS.txt` 模板增加回归断言。

---

### 🟡 M-USB-2：写盘发布新代后未即时更新 `desktop_volumes` 防回退水线

- **代码定位**：[node.rs#L2103](./src/node.rs#L2103) & [node.rs#L2499-L2545](./src/node.rs#L2499-L2545)；[usb.rs#L135-L147](./desktop/src-tauri/src/usb.rs#L135-L147)
- **实盘复现（探测 4C-1）**：节点在 `gen=2` 的 U 盘上执行 `sync_volume_with_progress` 生成并写入 `gen=3` 后，`desktop_volumes` 表中记录的水线仍停留在写盘前的 `gen=2`（桌面端目前完全依赖前端 `Usb.tsx` 在同步结束后再发一次 `usb_inspect` IPC 才顺带把水线推到 `gen=3`）。若在 `usb_inspect` 前拔盘/关闭窗口或通过 Rust 核心接口调用，立即插入预先 `dd` 克隆的 `gen=2` 旧盘会被直接放行并分叉出另一个 `gen=3'`。
- **修复建议**：在 `sync_volume_with_progress` 完成 `publish_with_previous_meta` 后（以及 `usb_init`、`usb_bind` 完成 `media::publish` 后），**立即在后端同一流程内调用 `self.remember_volume_meta(&commit, &config, &config_bytes)`** 推进防回退水线。

---

### 🟡 M-USB-3：`PUBLIC` 公共邮件降级为 `EVIDENCE` 后的幽灵收信计数

- **代码定位**：[node.rs#L1279-L1381](./src/node.rs#L1279-L1381)（`Node::admit`）与 [node.rs#L1739-L1766](./src/node.rs#L1739-L1766)
- **实盘复现（探测 4B）**：当骨干盘因容量预算将某封 `PUBLIC` 邮件降级为 `role = "EVIDENCE"`（无 payload）后，下游节点同步该盘时 `admit(&h, None, ...)` 仍返回 `Ok(true)`，写入 `public_arrivals` 并使 `public_received += 1`。用户界面提示「接收 1 封 / 公共广场新收 1 封」，但打开公共广场实际为 `0` 封；且后续另一张盘真正携带来 `payload` 时，`admit` 走 `previous` 回填分支返回 `Ok(false)`，反而不计入新收。
- **修复建议**：`PUBLIC` 邮件无签收回执机制，本身不需要无载荷的 `EVIDENCE` 墓碑；容量淘汰时 `PUBLIC` 邮件若未装入可直接暂缓不写索引（或下游节点对 `recipient_type == "PUBLIC" && payload.is_none()` 跳过入池，仅在 `payload.is_some()` 时写入 `public_arrivals` 并计入 `public_accepted`）。

---

### ⚪ L-REG-1 ~ L-REG-3：现有回归测试盲区与工程细节

1. **L-REG-1（`four_node_regression.rs` 场景三 `5A` 漏同步与漏断言）**：
   - [four_node_regression.rs#L1120-L1122](./examples/four_node_regression.rs#L1120-L1122) 注释写明“通过 `Yi2 -> D -> Ding -> C -> Jia2 -> A` 归还回执以在 `5B` 前清空 `relay`”，但第 1120 行执行 `sync_node_usb(D, Yi2)` 后**漏写了 `sync_node_usb(D, Ding)`** 就直接执行了 `sync_node_usb(C, Ding)`，导致 `RR-5A-01..10` 的 10 张回执从未离开 `Node-D`，最终时延汇总表打印出 `全回执(h) = 仅部分`、`全回收(h) = 超期清`，而检查点 5 未断言回执闭环，掩盖了该疏漏。
2. **L-REG-2（缺少固定容量块设备回归 + `usb_receive` / `usb_bind` 内存峰值）**：
   - 现有 `cargo test` 与 `four_node_regression` 均在宿主机 `TempDir` 上运行，无法覆盖 `FAT32`/`ExFAT` 挂载特性与有限磁盘配额交互；建议将本次审计编写的 `hdiutil`（macOS）/ `losetup + mkfs.vfat/mkfs.exfat`（Linux CI）块设备回归纳入发布前必跑检查。
   - 此外，`usb_receive`（[main.rs#L330](./desktop/src-tauri/src/main.rs#L330)）与 `usb_bind`（[usb.rs#L133](./desktop/src-tauri/src/usb.rs#L133)）仍调用 `media::recover(path)` 一次性把整盘全部 `.ffm` 载荷读入内存——在仅有 **1.9 GiB 内存** 的 ThinkPad X61s `Firefly Mail OS` 上，若插入满载 512 MiB 的萤火盘（或管理员读取 2 GiB 骨干盘）极易触发 OOM，建议按需流式读取目标 `.ffm` 文件并在 `usb_bind` 时硬链接/流式拷贝未变更载荷。
3. **L-REG-3（版本号与验收归档同步）**：
   - 根目录 [Cargo.toml#L3](./Cargo.toml#L3) 的 `version = "0.1.0"` 未与桌面端 `1.0.1` 同步；`validation/` 目录建议补齐 `v1.0.1` 验收记录。
