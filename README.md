# 萤火之光 · Firefly Mail (`v1.0.1`)

> **语言与文档导航**：**中文 README** · [English README](README_EN.md) · [用户使用手册（中文）](USER_GUIDE.md)

**萤火之光（Firefly Mail）** 是一款完全离线、无中心服务器的分布式 **U 盘接力社区传信桌面应用**。最新体系结构详见《[v4.0 架构书](firefly_mail_architecture_v4.md)》（历史归档基线见《[v3.2 架构书](firefly_mail_architecture_v3.2.md)》及 [v3.1 变更说明](firefly_mail_v3.1_changes.md)，协议 `ffusb/3.1 · v=31`），适用于开发学习、离线通信研究及极端断网环境测试。

> 假设在一个互联网与无线电通信完全消失的世界中，你我依靠 U 盘接力传递交换信息、发布求助与动态。使相隔异地的家人、朋友也能彼此看见。让每一个志愿节点如同黑夜中的萤火虫，带来安全、可靠的微光连接。愿「萤火之光」伴你身边，希望永在！

---

## 核心特性

1. **端到端混合信封加密（RFC 9180 HPKE + ChaCha20-Poly1305 + Ed25519）**
   - **加密私信**（`DIRECT`，上限 `20 MiB`）采用一次性对称密钥 `CEK` 经 `ChaCha20-Poly1305`（随机 96-bit nonce）加密**单份载荷**，再为每位收件人单独通过 HPKE 封装 80 字节密钥信封，群发多人不会成倍占满 U 盘空间（本地 SQLite 保险箱采用 `XChaCha20-Poly1305` + 随机 192-bit nonce）。
   - **公共邮件**（`PUBLIC`，上限 `2 MiB`）发往独立「**公共广场**」，全网节点均可读取并协助转发，独立入口防止误发。
2. **双代原子提交、分档容量调度、轮询防饥饿与抗 Sybil 准入（`ffusb/3.1`）**
   - U 盘同步采用 `.staging/` → `gen_XXXXXX/` + `COMMIT.json` 双代原子提交，同步过程非阻塞并显示实时进度，完成后清晰反馈**「发送 X 封，接收 Y 封」**。
   - **分档单快照上限与防饥饿轮询**：**萤火 U 盘**（`FIREFLY_NODE`）硬上限 `512 MiB`（默认 `256 MiB`）；**骨干 U 盘**（`CORE_NODE`）硬上限与默认上限提升至 **`2 GiB`**（切换为 **骨干节点** 时强制弹窗提示电脑物理内存至少 **8 GB**）。超出单盘容量预算时，按信任优先级淘汰并安全降级为 `EVIDENCE` 保留证据；骨干 U 盘另设 **防饥饿轮询调度**（`core_dispatch_history`），确保多盘或连续多趟在无回执情况下也能分批运完所有滞留邮件、并在单盘丢失后自动轮询补发。
   - 严格区分**归属盘**与**访客盘**，**锁屏状态下严禁签发任何投递回执**；单封毒信逐封隔离为 `UNDECRYPTABLE` / `SIGN_FAILED`；支持同机多账号**双向签名委托共用萤火 U 盘**；初始化**骨干 U 盘**时自动校验文件系统并拒绝 **NTFS**，推荐格式化为 **exFAT**。
3. **跨机账户、登录改密与使用协议确认**
   - 同一台共用电脑按本地账号加密隔离收件箱、已发送、草稿、已读状态与个人通讯录；支持「显示与安全设置」内直接**修改登录密码**（校验旧密码 + 新密码强度后原子重封装主密钥，历史数据无需重加密）。
   - 注册页面强制阅读并勾选同意《使用协议与免责声明》，主界面侧栏左下角提供「项目简介」与「使用协议与免责声明」入口。
   - 优先推荐 **18 词中文助记词（128-bit 纸面备份）**；`.ffkey` 导出强制 **≥ 12 位口令**与 **Argon2id（64 MiB）** 包裹。
4. **线下三路可信核验闭环（防误点解锁）**
   - 联系人右栏依次排布「离线名片码（名片二维码下全宽左对齐展示名片串与操作按钮） → 个人备注 → 线下核验」。
   - 三路独立确认：上传回传二维码照片比对、手机离线页 [verify.html](distribution/verify.html) **VRF 确认码（20 位 100-bit）**、以及当面逐项解锁 **短码** + **4 个核验词** 的大号双行交互界面，并持久化核验审计历史。
5. **运输介质过期与未来时间戳双防回收**
   - 写信与协议层统一限定最长投递有效期为 **`14 天`**（`3 / 7 / 14` 天 + 12 小时宽限期），准入强制拦截超过 `+24 小时` 的未来时间戳。全员签收后即刻清理中转密文，个人归档永久保留。
6. **统一多媒体预览与本地录像监测**
   - 阅信与写信附件预览支持图片缩放/拖动/全屏、音频试听、视频弹窗全屏、纯文本展开，实时 `MiB` 剩余容量条与摄像头/麦克风选择及收音电平监测。

---

## 标准术语对照表（Glossary）

面向开发者与开源协作者，以下为全仓库、UI 界面与文档统一使用的标准中文术语与底层协议枚举映射（协议字面量不可修改以保证数据兼容）：

| 标准术语 | 协议枚举 / 标识 | 含义与边界 |
|---|---|---|
| **骨干节点** | `node_role = "CORE_NODE"` | 社区中转站点电脑（要求物理内存 ≥ 8 GB），全量接纳并转发所有未签收邮件，可创建与授权骨干 U 盘 |
| **萤火节点** | `node_role = "FIREFLY_NODE"` | 居民/家庭终端电脑，仅处理本机绑定/启用身份相关加密私信与公共邮件 |
| **骨干 U 盘** | `usb_type = "CORE_NODE"` | 骨干节点之间全量中转大盘（单次上限 `2 GiB`，需管理员显式授权登记；禁止 NTFS，推荐 exFAT） |
| **萤火 U 盘** | `usb_type = "FIREFLY_NODE"` | 携带指定绑定身份名单的常规 U 盘（单次上限 `512 MiB`，支持归属账号及同机委托代收发） |
| **短码** | `FH-XXXX-XXXX` | 公钥指纹 `pk_fp` 前 32-bit 的人类可读短标识 |
| **核验词** | 4 个双字汉字词 | `pk_fp` 次 32-bit 派生的 4 个中文词，与短码配合完成 64-bit 当面口头核对 |
| **VRF 确认码** | `VRF-XXXX-...`（20 位） | 由 `FF_VERIFY31\0 \|\| pk_fp` 派生的 100-bit Crockford Base32 离线确认编码 |
| **加密私信** | `recipient_type = "DIRECT"` | 端到端 HPKE 加密、指定收件人的私密信件（编码后上限 `20 MiB`） |
| **公共邮件** | `recipient_type = "PUBLIC"` | 锁定发往 `"Public"` 的明文广播信件（编码后上限 `2 MiB`） |
| **公共广场** | UI 公共收件目录 | 客户端左侧展示所有未过期「公共邮件」的公开栏目 |

---

## U 盘文件系统兼容性说明

| 文件系统 | Windows | Linux | macOS | 建议用途 |
|---|---|---|---|---|
| **exFAT**（**首选**） | 原生读写 | 原生读写（现代内核 / `exfatprogs`） | 原生读写 | **跨平台萤火 U 盘 & 骨干 U 盘首选**，免驱支持 32 GB–128 GB+ 大容量且三大系统完全互通 |
| **FAT32** | 原生读写 | 原生读写 | 原生读写 | 仅适合 ≤ 32 GB 小容量萤火 U 盘（`ffusb/3.1` 单文件最大 128 MiB，不受 4 GiB 单文件限制影响） |
| **NTFS** | 原生读写 | 仅部分支持（未安全弹出留脏位会强制只读） | ❌ **原生仅只读，无法写入** | **禁止用于骨干 U 盘**（初始化时系统自动拦截并建议格式化为 exFAT）；萤火 U 盘亦仅限纯 Windows 封闭环境临时使用 |

---

## 项目目录结构

```text
├── LICENSE               # PolyForm Noncommercial License 1.0.0（免费非商业许可，禁止商用）
├── src/                  # Rust 核心库：协议 (protocol.rs)、双代介质 (media.rs)、节点引擎 (node.rs / policy.rs / desktop.rs)
├── examples/             # GUI 验收夹具 (m3_fixture.rs) 与 4 节点 16 天多跳+丢盘+轮询回归框架 (four_node_regression.rs)
├── desktop/              # Tauri v2 + React 18 / TypeScript 桌面客户端（macOS / Windows / Linux 源码构建）
├── distribution/         # 离线核验页 verify.html 与 Ed25519 清单签名工具 checksums.mjs
├── test_vectors/         # 密码学跨平台互操作标准测试向量
├── validation/           # 各阶段单元测试、真实 WKWebView GUI 验收记录、回归日志与评估报告
└── release/              # 离线交付安装包与签名清单输出目录
```

---

## 本地构建、Linux 源码编译与测试

### 通用测试与前端构建

```sh
# 1. 运行 Rust 核心密码学、存储隔离、轮询调度与介质状态机测试
cargo test --locked --release

# 2. 运行 4 节点 4 U 盘多跳传递、丢盘容灾与骨干 U 盘轮询调度回归测试
cargo run --example four_node_regression --locked --release

# 3. 运行桌面宿主后端测试并编译前端
cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --release
npm --prefix desktop run build
```

### Linux 桌面客户端源码构建指南

Linux 编译产物与 macOS / Windows 客户端共用完全一致的 `firefly.sqlite` 与 `ffusb/3.1` U 盘快照格式，可 100% 跨平台互传。

1. **安装系统构建与运行时依赖**：
   - **Debian / Ubuntu**：
     ```sh
     sudo apt update
     sudo apt install -y build-essential curl wget file pkg-config libssl-dev \
       libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
       zenity
     ```
   - **Fedora / RHEL**：
     ```sh
     sudo dnf install -y gcc gcc-c++ pkgconfig openssl-devel \
       webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel \
       zenity
     ```
   - *说明*：桌面选盘调用系统 `zenity`（GNOME/通用）或 `kdialog`（KDE）；若处于无图形对话框的极简环境，可在客户端「U盘管理与同步」页面直接点击「手动输入路径…」输入挂载目录。
2. **安装工具链并编译打包**：
   - 安装 Rust（`rustup` 1.80+）与 Node.js（20+ / npm）：
     ```sh
     npm --prefix desktop ci
     npm --prefix desktop run tauri -- build
     ```
   - 编译生成的二进制与包（`.deb` / `.rpm` / `.AppImage`）位于 `desktop/src-tauri/target/release/bundle/`，本机数据存储于 `~/.local/share/org.fireflymail.desktop/firefly.sqlite`。

完整验收结果与离线发行包验证流程请参阅 [validation/M4-rc1.5.md](validation/M4-rc1.5.md)、《[v4.0 架构书](firefly_mail_architecture_v4.md)》及发行目录内附带的 `INSTALL.md`。

---

## 开源许可与免责声明

- **许可协议**：本项目源码与发行产物采用 [**PolyForm Noncommercial License 1.0.0**](LICENSE)（`PolyForm-Noncommercial-1.0.0`）许可发布。任何人均可出于个人学习、科研测试与非营利目的免费使用、修改、自行编译与分发；**严格禁止任何形式的商业用途、商业集成或收费服务**（如需商业授权须另行联系仓库维护者）。
- **免责声明**：本软件仅供开发学习、离线通信研究与网络测试使用，所使用的密码学及工程架构均未受独立第三方权威安全审计与严格检验，按“现状（AS IS）”提供。使用者须自行对所传递信息的完整性与保密性负责，开发者不承担使用者所造成的任何直接或间接后果。

---

## 安全模型与边界说明

- **元数据明文可见**：骨干节点与经手 U 盘可以看到信头中的发件人指纹、收件人指纹、时间戳、邮件体积、签收回执与未签名昵称；本系统保护正文与附件机密性，**不隐藏通信关系与流量元数据**。
- **本地数据库离线抗爆破**：`firefly.sqlite` 采用 Argon2id（64 MiB）包裹账号主密钥，界面登录限流无法阻止直接拿到数据库文件的离线爆破，请设置 **≥ 12 位高熵口令** 并开启操作系统全盘加密。
- **身份核验准则**：来信昵称未经签名，请始终以**本地联系人备注、短码及线下三路核验结果**为准。
