# “萤火之光”（Firefly Mail）离线分布式社区交流系统

## 架构设计、协议规范与桌面端开发说明书（v3.2 评估修订版）

2026-12-11 · 本版以 Gemini v3.0 为底本，保留十一章、技术栈、核心数据表、桌面布局和里程碑。第 12 章用一封家书检查投递、签收、归档和回程。结论来自纸面评估，真实设备的持久化、容量和跨平台互操作仍待验证。

**版本约定。** 3.2 是架构书版本。介质沿用 v3.1 定义的 `ffusb/3.1`，信封与回执沿用整数 `v=31`。双公钥指纹和载荷魔数沿用原 v3。旧 v3 草案盘只读识别，不能据此假定两种签名及提交格式可混用。

---

## 目录

1. [项目愿景与核心设计原则](#sec-1)
2. [技术栈选型与全离线零依赖架构](#sec-2)
3. [网络拓扑、节点角色与 U 盘归属权铁律](#sec-3)
4. [U 盘双代原子提交结构与协议规范（RFC 8785 / RFC 9180）](#sec-4)
5. [三池隔离、逐人签收与防病毒白名单规范](#sec-5)
6. [多层防 DoS、大盘断点续读与双重垃圾回收机制](#sec-6)
7. [共用电脑隔离、多 Mail ID 分身与线下信任闭环](#sec-7)
8. [桌面端 SQLite 数据库完整 DDL 规范](#sec-8)
9. [U 盘双向同步确定性状态机与拔盘恢复规则](#sec-9)
10. [Outlook 风格桌面端 UI 架构与功能交互规范](#sec-10)
11. [开发里程碑拆解与工程避坑清单](#sec-11)
12. [家书推演与评估结论](#sec-12)

---

<a id="sec-1"></a>

## 1. 项目愿景与核心设计原则

### 1.1 项目愿景

假设在一个互联网与中心化服务器完全消失的世界中，人们依靠物理移动存储介质（U 盘）的接力传递来交换信息、发布求助与互助动态、传递跨区域家书与生活经验。“萤火之光”如同黑夜中的萤火虫，让每一次物理 U 盘的交接都成为安全、有序、可靠的微光连接。

### 1.2 核心工程设计原则

1. **可完全离线部署与应用依赖随包交付**：目标电脑假设无互联网、无 Python、无 Node.js、无系统级 OpenSSL 或数据库环境，所有密码学计算、数据库引擎与前端资源全部静态编译内嵌于客户端可执行文件中。
2. **协议身份与展示标识分离**：协议内部一律以完整双公钥指纹（`pk_fp`，256-bit SHA-256）作为唯一地址与数据库主键；8 位短 ID 与 4 个汉字核验词仅作为前端展示与查找辅助，同短码的身份仍按完整指纹区分。
3. **归属端与访问端权限严格隔离**：节点承担核心转发角色与节点拥有某块 U 盘是两件独立的事；只有归属电脑且归属账号解锁时才可修改该盘的出盘绑定名单，访问端仅按原名单交换。
4. **三池生命周期隔离与解锁解密后签收**：严格分离“全机共享中转池”、“个人加密收件箱”与“个人已发送归档”；定向邮件必须等目标账号在本地解锁、成功解密并持久写入个人收件箱后才允许签发回执，且回执仅清理中转副本，绝不误删个人收件箱与已发送记录。
5. **代际原子提交边界（`COMMIT.json`）**：写盘先在 `.staging/` 写齐并校验新一代完整数据，最后原子切换根目录 `COMMIT.json` 生效指针，保留最近两个已发布代，恢复前须验证发布记录及其引用的数据。

---

<a id="sec-2"></a>

## 2. 技术栈选型与全离线零依赖架构

### 2.1 核心技术栈

采用 **Tauri v2（Rust 后端） + React 18 / TypeScript（前端） + 静态内嵌 SQLite** 架构：

| 层级 | 选型方案 | 工程定位与落地标准 |
| :--- | :--- | :--- |
| **桌面容器与系统桥接** | **Tauri v2 (Rust)** | 调用系统原生 WebView（Windows WebView2 / macOS WKWebView），轻量低内存，适合老旧电脑运行。（注：包体积、内存占用与 PoW 耗时需在构建后按实际环境实测标定。） |
| **底层密码学引擎** | **纯 Rust 密码学库** (`hpke`, `ed25519-dalek`, `x25519-dalek`, `chacha20poly1305` / `aes-gcm`, `argon2`, `sha2`) | 全静态链接进二进制产物，不依赖系统 OpenSSL；定向信封密钥封装严格遵循 **RFC 9180 (HPKE)**，规范化 JSON 序列化严格遵循 **RFC 8785 (JCS)**。 |
| **本地数据库** | **SQLite (`rusqlite` 开启 `bundled` 特性)** | SQLite C 源码静态编译进可执行文件，开启 `WAL` 模式与 `FULL` 同步等级保护本机事务，U 盘文件按第 4、9 章提交。 |
| **前端 UI 框架** | **React + TypeScript + Tailwind CSS (本地构建)** | 全部 SVG 图标、字体栈、安全子集 Markdown 渲染器打包进静态资源，零外部网络请求。 |
| **手机离线核验助手** | **纯静态单页 HTML (`verify.html`)** | 单文件内置二维码识别 (`jsQR`) 与 SHA-256 算法，手机浏览器离线打开即可扫码核验，无需安装 App。 |

### 2.2 Windows 与 macOS 离线交付及自举传播信任链

1. **Windows 平台（Windows 10 / 11 x64）**：
   * **绿色便携版（`FireflyMail_Win_Portable.exe`）**：个人数据库默认写入本机用户目录。明确选择便携数据时可写同级 `./data/`，并与外借交换盘分开。
   * **离线安装包（`FireflyMail_Win_Setup.exe`）**：NSIS 全离线安装器。由于 Windows 便携版或旧版 Win10 依赖系统是否已就绪 WebView2 运行时，分发包必须随附微软官方 `MicrosoftEdgeWebView2RuntimeInstallerX64.exe` 离线安装器，缺失时引导或静默离线安装。
2. **macOS 平台（兼容 Intel 与 Apple Silicon M 系列芯片）**：
   * **通用二进制离线镜像（`FireflyMail_macOS_Universal.dmg`）**：合并 `x86_64-apple-darwin` 与 `aarch64-apple-darwin` 为 Universal Binary `.app`，调用系统原生 `WKWebView`。
   * **断网首次打开说明**：分发已签名、公证并装订票据的应用，在目标平台上验证离线首次启动。
3. **软件安装包与 `verify.html` 的离线信任链**：
   * 当已安装节点通过“制作客户端分发包”向 U 盘写入 `client_installers/`（含 Win/macOS 安装包与 `verify.html`）时，必须同步输出一份**纯文本校验清单 `SHA256SUMS.txt` 与安装指引**。
   * 分发者连同发布者签名原样转交清单。居民用已有可信客户端或独立取得的发布公钥验证清单，再逐文件核对完整 SHA-256，覆盖安装器、离线运行时与 `verify.html`。只有同盘清单时显示“来源待核验”。

---

<a id="sec-3"></a>

## 3. 网络拓扑、节点角色与 U 盘归属权铁律

### 3.1 两层物理流转网络拓扑

1. **萤火节点（`FIREFLY_NODE`）**：
   * **定位**：社区普通居民使用的终端软件。
   * **同步策略**：使用普通个人 U 盘（萤火盘），仅收发与该盘绑定收件名单相关的定向私信、投递回执，以及 `PUBLIC` 公共频道邮件。
2. **重要节点 / 核心节点（`CORE_NODE`）**：
   * **定位**：社区信息枢纽与集散点，承担跨片区数据汇集与转发职责（不承担第三方身份背书或中心管理角色）。
   * **同步策略**：使用大容量高速专用 U 盘（骨干盘），在可用容量内承载本站已收到的未过期、未完成全员签收的邮件及投递确认广播。

### 3.2 U 盘绑定归属权铁律（归属端 vs. 访问端）

为彻底杜绝“居民把盘交给社区站或他人电脑交换数据时，盘内绑定身份被越权改写”的风险，确立以下不可违背的协议规则：

1. **归属声明与签名**：
   * 初始化时为每块盘生成独立 Ed25519 管理密钥，usb_uuid 取 SHA-256(ASCII("FF_USB31") || 原始管理公钥) 的小写十六进制。创建电脑保存该盘管理私钥，绑定到本机及创建账号并加密；盘上仅携带管理公钥。归属端要求本机拥有这条绑定、归属账号已解锁且可使用管理私钥。每块普通盘单独勾选本账号启用的分身，默认空集合。盘上不公开本地 account_id 或跨盘复用的所有者公钥。

| 配置字段 | 约定 |
|---|---|
| format、usb_uuid、owner_pk | format 固定为字符串 ffusb/3.1，管理公钥以无填充 Base64url 编码，须重算并核对 usb_uuid。 |
| usb_type、revision、bound_mail_fps | 类型为 FIREFLY_NODE 或 CORE_NODE。revision 从 1 单调递增。指纹升序、唯一。骨干盘名单为空，普通盘空名单只交换公共内容和此前必须保留的存量。 |
| signature | 管理私钥签署 ASCII("FF_USB_CFG31")、一个零字节和去掉 signature 后配置的 JCS 字节。签名覆盖上列所有字段。盘名使用本地备注。 |

访问端可以核对签名，无须解锁账号。它按原配置交换数据，逐字节保留配置。归属端才可发布新的已签配置。若解锁会话在发布前结束，撤销本次未发布的改绑。节点记住见过的最高配置版本及摘要，同版本不同内容、已知版本回退或签名无效均暂停写入。第一次见到的自签配置只表明该盘管理密钥认可其内容。核心盘全量转运另由本机管理员按 usb_uuid 登记授权，未知盘自报 CORE_NODE 不触发全量导出。盘标识描述逻辑介质，拷贝整盘可以复制它；发现已知提交出现分叉时保留两边数据并停止自动改写。每盘一把管理密钥是一项隐私选择，盘之间仍可能通过邮件元数据产生关联。

2. **归属端（Owner End）特权**：
   * **唯一修改条件**：当且仅当该 U 盘插入**创建它的归属电脑**，且**对应的归属本地账号处于已解锁登录状态**时，当前节点才被认定为该盘的**归属端**。
   * **按账号勾选出盘分身**：归属端允许更新 `usb_config.json` 中的 `bound_mail_fps`（绑定收件公钥指纹列表），且**仅写入当前归属账号下用户明确勾选“允许通过此盘同步”的分身 `Mail ID`**（防止自动把同一用户的“公开生活号”与“家庭私密号”混绑在同一块盘上暴露关联，也绝不混入同机其他家人的账号 ID）。
3. **访问端（Visitor End）只读约束**：
   * 任何其他电脑节点（包括社区站核心节点、同机其他未解锁或非归属本地账号）在插入该 U 盘时，一律视为**访问端**。
   * **严禁改绑**：访问端**严禁修改** `usb_config.json` 中的 `usb_type`、`owner_pk` 与 `bound_mail_fps`。核心节点作为访问端插入居民盘时，只能严格依据该盘原有的 `bound_mail_fps` 筛选待投递给该盘的定向邮件，同时收走该盘带出的新邮件与新回执。

### 3.3 多块 U 盘轮番使用与管理员权限隔离

* **多盘轮番使用**：同步状态记录在节点本地 SQLite 数据库中，**不绑定单一 U 盘硬件序列号**。支持同一节点同时接入多块 U 盘，或使用多块骨干盘/个人盘轮番外出接力同步。
* **管理员权限隔离**：仅授权为**管理员账号**的本地账户解锁登录后，左侧导航栏才显示**“节点管理”**模块（管理节点角色切换、防 DoS 参数阈值、Ban ID 黑名单、本地磁盘空间配额）。

---

<a id="sec-4"></a>

## 4. U 盘双代原子提交结构与协议规范（RFC 8785 / RFC 9180）

### 4.1 双代快照与原子提交目录结构

U 盘根目录采用**代际目录 + 提交记录**。当前代与上一发布代均留有校验依据。恢复时先验证记录和数据，再处理暂存区。

```text
Firefly_USB_Root/
├── COMMIT.json              # 【原子提交指针】指向当前唯一生效的完整代际目录（如 gen_000042）

├── COMMIT.prev              # 上一发布代的提交记录

├── gen_000041/              # 保留的上一发布代

├── gen_000042/              # 【当前生效代际目录】完整且已校验通过的快照

│   ├── usb_config.json      # U盘身份声明（类型、盘管理密钥签名、出盘绑定 pk_fp 列表）

│   ├── manifest.json        # 配置、父提交及三个元数据流的清单

│   ├── meta/                # 控制与元数据区

│   │   ├── index.jsonl      # 按行流式存储的信封头索引

│   │   ├── users.jsonl      # 涉及用户的 pk_fp、双公钥与自定昵称映射

│   │   └── receipts.jsonl   # 逐收件人私钥签名的投递确认回执列表

│   └── payloads/            # 邮件载荷区

│       └── <mail_id前2位>/  # 256分桶子目录，保障 FAT32/exFAT 性能

│           └── <mail_id>.ffm
└── .staging/                # 【新一代写入暂存区】同步写入时先写齐于此并校验哈希，

                             # 全部完整后重命名为 gen_000043 -> 原子写入 COMMIT.json -> 保留 gen_000042

```
* **拔盘恢复**。当前提交与引用数据完整时采用当前代；否则按 `COMMIT.prev` 校验并只读回退。两份记录均无法验证时保留现场。单凭更高的目录编号不能发布候选代。

manifest.json 为 JCS 对象，包含 format、usb_uuid、generation、parent_commit、config_hash 与 streams。generation 为非负整数，gen_ 后接至少六位、左补零的十进制代号，首代为 1，后续递增。parent_commit 为上一发布代的 commit_id，首代为 null。streams 按 users、index、receipts 顺序列出三个元数据文件的名称、总字节数、行数及连续 1 MiB 分块的 SHA-256 小写 hex（末块可短，空文件零块）。config_hash 为配置原文件的 SHA-256。签名信封给出各 CARRY 载荷的完整长度与摘要，二者构成载荷清单。元数据按稳定顺序输出，分别按 pk_fp、mail_id 和回执复合键升序。manifest 限 1 MiB，超出格式上限时保留当前代并提示分盘。读写校验量分批计入预算，允许文件行跨校验块。

commit_id 为 SHA-256(manifest.json 的原始 JCS 字节) 的小写 hex。提交记录含 format、usb_uuid、generation、commit_id，根文件和备份采用相同格式。清单摘要用于发现介质损坏，邮件来源、盘归属和回执效力仍需分别验签。读取中的局部数据可在对象独立通过认证后先落本机。将整代用于回退或作为下一次写盘基线前，必须确认配置、元数据各块以及每个 CARRY 引用的载荷都完整。已核对的元数据块可复用进度；大载荷分批计算哈希并保存本机校验进度，与同一代及载荷绑定。若无法持久化哈希中间状态，重验该单个有长度上限的载荷。介质再次挂载时，实际复制或使用的字节须重新核对。

### 4.2 协议身份标识规范

* **完整公钥指纹（`pk_fp`）**：对用户的双公钥执行规范化拼接哈希：`pk_fp = LowerHex(SHA-256("FF_PK_V3" || ed25519_pk_32bytes || x25519_pk_32bytes))`（64 位小写 Hex 字符串）。协议所有信封收发件人字段、密钥封装索引、回执签收人及身份表主键**一律使用 `pk_fp`**。
* **短 ID（`short_id`）**：取 `pk_fp` 前 32-bit 编码为 `FH-XXXX-XXXX`，**仅用于前端列表展示与人类检索**。若本地发现不同 `pk_fp` 映射到相同 `short_id`，界面自动追加第 9~12 位字符区分显示。

### 4.3 密码学互操作规范（RFC 8785 JCS + RFC 9180 HPKE）

信封沿用 v3 的字段组织、JCS、HPKE 套件与 `.ffm` 布局。以下采用 v3.1 已定义的字节配置。示例中的中文字符串是占位符。

1. **规范化编码（RFC 8785 JSON Canonicalization Scheme）**：
   * 所有参与签名或 PoW 哈希的 JSON 对象，必须严格按照 **RFC 8785 (JCS)** 规则序列化为 UTF-8 字节流（键名按 UTF-16 代码单元字典序排序、无多余空白字符、标准数字格式），彻底消除跨语言序列化差异。
2. **信封头结构与 PoW / 签名覆盖字节**：
   ```json
   {
     "v": 31,
     "id_nonce": "16字节随机数的小写Hex",
     "mail_id": "32字节邮件标识的小写Hex",
     "sender_fp": "发件人64位pk_fp",
     "recipient_type": "DIRECT",
     "recipient_fps": ["收件人1_64位pk_fp", "收件人2_64位pk_fp"],
     "reply_to_id": null,
     "subject_preview": "",
     "tags": [],
     "created_at": 1796966400,
     "expires_at": 1797571200,
     "priority": "NORMAL",
     "payload_hash": "64位小写Hex_SHA256(.ffm文件全量字节)",
     "payload_size": 1048576,
     "hpke_envelopes": {
       "收件人1_64位pk_fp": {
         "enc": "Base64url_32字节X25519临时公钥",
         "ct": "Base64url_HPKE密封后的32字节CEK"
       },
       "收件人2_64位pk_fp": {
         "enc": "为第二位收件人独立生成的封装公钥",
         "ct": "为第二位收件人封装同一把CEK"
       }
     },
     "pow_nonce": "000000000004a8f1",
     "signature": "Base64url_64字节Ed25519签名"
   }
   ```
   * **PoW 覆盖字节**：`PoW_Input = "FF_POW31\0" || JCS(HeaderWithoutPowAndSig) || "\0" || ASCII(pow_nonce)`，要求 `SHA-256(PoW_Input)` 前导零位数 ≥ 难度阈值 `D`。
   * **签名覆盖字节**：`Sig_Input = "FF_MAIL_SIG31\0" || JCS(HeaderWithoutSig)`（包含 `pow_nonce`），使用发件人 `Ed25519` 私钥签名。
3. **收件人密钥封装（RFC 9180 HPKE Base Mode）**：
   * 固定采用 **RFC 9180 HPKE Base Mode**，密码套件唯一指定为：
     * KEM: `DHKEM(X25519, HKDF-SHA256)` (`0x0020`)
     * KDF: `HKDF-SHA256` (`0x0001`)
     * AEAD: `ChaCha20Poly1305` (`0x0003`)
   * `info` 上下文参数绑定为 `"FF_WRAP31\0" || mail_id_bytes || sender_fp_bytes || receiver_fp_bytes`，将随机 32 字节内容密钥 `CEK` 分别为每位收件人封装为 `(enc, ct)` 写入 `hpke_envelopes`。
4. **`.ffm` 载荷封装格式**：
   * 头部固定 `8` 字节魔数 `FFMAIL03` + `1` 字节标志位（`0x01` 密文 / `0x02` 明文）+ `12` 字节随机 Nonce + 载荷正文。
   * 密文模式使用 `ChaCha20Poly1305` 加密内部 JSON，AAD 绑定为 `"FF_PAYLOAD31\0" || mail_id_bytes`。

| 字段 | 类型与规范 |
|---|---|
| v、mail_id、sender_fp、id_nonce | v=31。id_nonce 为随机 16 字节的小写 hex。mail_id = hex(SHA-256("FF_ID31" &#124;&#124; Z &#124;&#124; raw(sender_fp) &#124;&#124; uint64_be(created_at) &#124;&#124; raw(id_nonce)))。 |
| recipient_type、recipient_fps | DIRECT 为 1 至 32 个升序、唯一的完整指纹；PUBLIC 使用空数组。 |
| reply_to_id、subject_preview、tags | reply_to_id 为 null 或完整邮件 ID。DIRECT 固定为 null、空字符串、空数组，回复引用和可选标签随私密正文传输。PUBLIC 可在此公开标题、引用及标签。 |
| created_at、expires_at、priority | 有效期为正且最长 30 天。priority 为 NORMAL 或 URGENT，紧急标记仍受容量限制。 |
| payload_hash、payload_size | 对整个 .ffm 取 SHA-256 小写 hex 及实际字节数。 |
| hpke_envelopes | DIRECT 对每个收件指纹恰有一项 {enc,ct}，PUBLIC 为空对象。 |
| pow_nonce、signature | pow_nonce 为 16 个小写 hex 字符。signature 为 64 字节 Ed25519 签名的 Base64url。 |

`Z` 和上文的 `\0` 表示单个零字节，标签编码为 ASCII，`raw(hex)` 和 `*_bytes` 表示还原的原始字节。默认 PoW 难度 20 位，二进制 JSON 字段使用无填充 Base64url，整数限制在 JCS 精确范围，拒绝重复键与未定义的签名字段。HPKE 的 AAD 为空，enc 为 32 字节，ct 含标签为 48 字节。每封 DIRECT 使用一把随机 CEK 和随机 nonce，PUBLIC 的 nonce 全零。

正文使用 UTF-8 JCS 对象，包含 subject、body_markdown（字符串）、reply_to_id（邮件 ID 或 null）、tags（字符串数组）和 attachments（数组）。每个附件包含 filename、mime_type、size_bytes 和 data_b64（无填充 Base64url）。拒绝大小声明与实际解码长度不符或正文为空且无附件的内容。内层标题、引用与标签是阅读内容，PUBLIC 的明文摘要须与内层一致。写件容量计整个载荷加 JCS(H) 的字节数，DIRECT ≤20 MiB，PUBLIC ≤2 MiB，计入编码开销。

### 4.4 公钥记录与签收凭据

users.jsonl 的行字段为 pk_fp、ed25519_pk、x25519_pk、nickname。先验证长度并重算 pk_fp，再将双公钥纳入缓存。昵称是显示提示；私人备注和核验状态不会由盘内记录更新。

回执 R 的确切字段为 v=31、target_mail_id、header_hash、receiver_fp、confirmed_at、expires_at、signature。时间来自签收记录，expires_at 复制原信值。签名输入为 "FF_RCPT31" || Z || JCS(R 去掉 signature)。每条回执 ≤1 KiB。验证要求已取得原始已验签 DIRECT 信封 H，邮件 ID、信封摘要及过期时间匹配，receiver_fp 属于其收件名单且回执签名正确。本地计数与集合相等规则只用于 DIRECT，PUBLIC 的空收件列表不会触发完成清理。时间戳用于显示，离线时钟的先后不作为投递顺序证据。去重键为 (target_mail_id, receiver_fp)，同一身份恢复到多台设备仍只计一人。

只收到回执时，先在限额内暂存待核记录；缺少原信、公钥或名单时不推进状态。介质可以只带原签名信封作为验证凭据，其目录角色为 EVIDENCE。核心节点与个人盘在发送载荷清理之后仍按 §5 转发凭据，接收端能够独立重算完成集合。

index.jsonl 每行是含 role 与 header 两个字段的对象，header 为 §4 的完整签名信封。CARRY 表示本代携带与该信封匹配的 .ffm；EVIDENCE 只传原信封供验证回执。role 属于介质目录，节点须从签名回执独立判定能否回收原 CARRY。在同一代，同一 mail_id 最多一行，需要载荷时使用 CARRY。回执按 (target_mail_id,receiver_fp) 去重。users.jsonl 携带验签和路由所需公钥，包括仅剩凭据的邮件涉及的身份。解析器只打开由合法 mail_id 派生的固定文件路径及本文列出的控制文件，拒绝路径跳转、符号链接和重解析点。

其中 header_hash 为 SHA-256(JCS(含签名的完整信封)) 的小写 hex。遇到同一 mail_id 对应两个不同的有效签名信封时，隔离冲突并暂停自动签收与清理。

---

<a id="sec-5"></a>

## 5. 三池隔离、逐人签收与防病毒白名单规范

### 5.1 三大存储池生命周期严格隔离

系统本地存储必须严格划分为三个相互独立的生命周期区域，绝不混淆：

| 存储池名称 | 存储内容 | 访问权限 | 删除与清理规则 |
| :--- | :--- | :--- | :--- |
| **1. 全机共享中转池 (`relay_pool`)** | 过路定向密文、待发定向密文、`PUBLIC` 公共广播 | 全机各账号共享去重索引与载荷文件 | 定向密文仅在**集齐全部 `recipient_fps` 有效签名回执**或超过 `expires_at + 12h` 后物理删除；`PUBLIC` 邮件仅在超 `expires_at + 12h` 后删除。 |
| **2. 个人收件箱 (`account_inbox`)** | 本账号各分身成功解密后的定向私信明文 | 严格按 `local_account_id` 隔离（主密钥加密保护） | **永久不受投递回执清理影响**，仅当用户手动删除时才移除。 |
| **3. 个人已发送归档 (`account_sent`)** | 本账号各分身发出的邮件明文副本与投递进度 | 严格按 `local_account_id` 隔离（主密钥加密保护） | **永久不受投递回执清理影响**，集齐回执后仅将投递状态更新为“收件设备已确认接收（N/N）”。 |

### 5.2 逐收件人签收与“解锁解密持久化后”签收铁律

1. **逐人回执记录**：
   * 投递确认回执主键为 `(target_mail_id, receiver_fp)`。
   * 校验回执有效性时，**必须同时验证**：① `receiver_fp ∈ mail.recipient_fps`；② 使用 `receiver_fp` 对应公钥验证 `Ed25519` 签名通过。
   * **全员签收触发清理**：只有当 `valid_receipt_fps == set(mail.recipient_fps)`（即名单中**每一位**收件人均已独立签发有效回执）时，中转节点与 U 盘才允许清理该封定向邮件的中转密文副本。若一封信寄给 2 位亲属，第 1 位先签收，中转池必须继续保留密文直到第 2 位也签收或邮件过期。
2. **签收时机后移（锁屏不签收）**：
   * 当 U 盘同步到发往本机某账号的定向邮件时，若该本地账号**处于锁定未登录状态**，软件仅将密文落盘存入 `relay_pool` 并标记为 `ENCRYPTED_PENDING_UNLOCK`，**严禁提前生成回执**。
   * **唯一合法签收时刻**：必须同时满足以下三项条件，后台才自动生成收件人私钥签名回执：
     1. 目标本地账号已在电脑端解锁登录（私钥可用）；
     2. 使用目标分身私钥成功通过 HPKE 解出 `CEK` 并解密 `.ffm` 载荷正文；
     3. 解密后的明文及附件已成功持久化写入该账号的 `account_inbox` 数据库/加密存储中。
3. **UI 状态文案诚实约定**：
   * 界面投递进度条严格使用**“本地待发” → “已写入 U 盘” → “收件设备已确认接收（1/2）”**，避免使用易引起误解的“对方已读”或“全网副本已销毁”。

**回执回程。** 原签名信封、验证公钥、有效回执和完成标记至少保留到运输截止。个人盘按原信发件人或任一收件人是否属于绑定名单路由相关回执，骨干盘汇集本站有效凭据。已有密文按全员签收规则保留，包括母亲自己的个人盘。活动代移除后，上一发布代可暂存副本。过期和回执均不清理个人归档。

**落箱与补签。** 设备先在同一持久事务保存可读取的加密邮件、附件和每个目标身份的待签事件，提交后才在解锁状态签名。第二个事务保存回执并标记已签。落箱前断电可重做，落箱后签名前断电须补签，签名后写盘前断电须重发。用户手动删信不删除仍需补签的接收事实，重试也不恢复已删邮件。

### 5.3 容量上限与防病毒格式白名单

* **容量上限**：定向私信（`DIRECT`）上限 **20 MiB**；公共广播（`PUBLIC`）上限 **2 MiB**；投递回执上限 **1 KiB**。
* **正文安全渲染**：仅支持纯文本与安全子集 Markdown，渲染器彻底禁用原生 HTML 标签、`<script>`、`<iframe>` 与外部 HTTP/HTTPS 资源加载。
* **附件文件头（Magic Bytes）严格白名单**：
  * **允许**：图片（`.jpg/.jpeg`, `.png`, `.webp`，**严禁 `.svg`**）、音频（`.mp3`, `.ogg`, `.m4a`, `.wav`）、视频（`.mp4`, `.webm`，**仅限 `DIRECT` 定向私信携带**）、纯文本（`.txt`, `.md`，校验合法 UTF-8 无 `0x00` 字节）。
  * **严格拦截**：`.exe`, `.bat`, `.cmd`, `.sh`, `.ps1`, `.vbs`, `.js`, `.jar`, `.apk`, `.dmg`, `.iso`, `.zip`, `.rar`, `.7z`, `.doc/.docx`, `.xls/.xlsx`, `.pdf`, `.html` 等一切可执行文件、宏文档与压缩包。
  * 容量包含信封与编码后载荷。收件端在私信认证解密后核对容器、轨道、解码上限与长度，中转站仅验证签名、大小和摘要。文件头仅作初筛。

---

<a id="sec-6"></a>

## 6. 多层防 DoS、大盘断点续读与双重垃圾回收机制

### 6.1 大盘断点续读机制（解决 2000 条预算饿死后续邮件问题）

为防止单次同步卡死同时保证正常大容量骨干盘能完整处理完所有邮件，引入**基于生效代际哈希的断点续读游标**：
1. 由当前提交及清单分块摘要定位输入，重插后重新核对实际读取的字节。
2. 本地 `usb_sync_cursors` 以 `(usb_uuid, commit_id, stream)` 记录阶段、已处理行和下一字节偏移。
   * 单批默认最多扫 2,000 条物理记录或读 10 MiB 元数据。公钥、回执、信封共享预算，重复及坏行也计入。定长缓冲扫描 LF，超长行可分批跳过。信封行含包装至多 32 KiB，公钥行 2 KiB，回执行 1 KiB，载荷另设计量。
   * **保留未扫描条目**。有未读尾部或待核数据就保留当前代，先收进本机，回执留待后续写盘。
   * 批次结果或待重试任务与游标同事务保存。同一提交直接从偏移续读，别人换代则按新提交重扫并去重。完整合并后才换代。

### 6.2 坏盘容错与防 DoS 三道防线

1. **Hashcash PoW 准入**：验签前微秒级校验 `pow_nonce` 前导零位数，未达标直接丢弃。
2. **单源并发配额与冷启动限流**：普通 `pk_fp` 未过期队列上限（默认定向 20 条 / 公共 5 条，管理员可在“节点管理”调整）；未核验新身份单批次限流 5 条；Ban ID 黑名单直接拒收。
3. **载荷缺失容错（不误伤正常发件人）**：若索引对应的 `.ffm` 文件在 U 盘中缺失或哈希不匹配，可能是坏盘或之前异常中断遗留所致。系统仅跳过该条并记录该 U 盘的“介质缺损计数”提醒用户检查 U 盘健康度，**不直接封禁发件人账号**。

### 6.3 过期清理宽限期

判定邮件与回执过期时，统一执行 `now > expires_at + 43200`（追加 **+12 小时**时钟偏差宽限期），容忍离线电脑主板电池耗尽带来的系统时钟偏差。
时钟明显异常或大幅跳变时暂停时间驱动的删除。已到运输截止仍未解锁的待投项可到期。本机界面保留实际证据支持的进度。运输截止后普通节点可以停止转发回执；发件端若后来单独收到可用回执，可凭个人已发送归档里的原信、公钥及截止前形成的签收证据补记历史。

---

<a id="sec-7"></a>

## 7. 共用电脑隔离、多 Mail ID 分身与线下信任闭环

### 7.1 共用电脑严格按本地账号隔离

在一台多人共用的家庭或社区站电脑上：
* **全机底层共享（运输数据、公钥与回执）**：`relay_pool`（中转密文池）、`public_keys`（全网公钥缓存）与 `delivery_receipts`（全网回执池）。
* **按 `local_account_id` 严格隔离（互不可见）**：
  1. 个人收件箱（`account_inbox`）与已发送归档（`account_sent`）；
  2. 邮件的 `is_read`（已读/未读状态）与本地删除标记；
  3. 个人通讯录（`account_contacts`），包括每位用户对外部联系人的**私人备注名（`local_alias`）**与**当面核验状态（`trust_level`）**（防止同机其他家人误点核验影响本人的信任判断）；
  4. 本账号下的所有分身 `Mail ID` 密钥及按盘、按分身保存的**出盘选择**。

### 7.2 线下身份核验与同短 ID 冲突保护

1. **双重视觉区分能力（8 位短 ID + 4 个汉字核验词各自独立映射）**：
   * 避免短 ID 与 4 个核验词共用同一份 32-bit 信息导致重复核对无增量安全价值：
   * **`short_id`**：取 `pk_fp` 的第 `0..4` 字节（Bits 0~31）生成 `FH-XXXX-XXXX`；
   * **`verify_words`（4 个汉字核验词）**：取 `pk_fp` 的第 `4..8` 字节（Bits 32~63，**完全独立的另外 32-bit 熵**）从 256 词库映射为 4 个双音节汉字词。两者联合提供 **64-bit** 人工核验区分度，且完整公钥仍由二维码传递。
2. **同短 ID 不同公钥冲突保护**：
   * 若本地已存在某 `short_id`（尤其是已当面核验 `trust_level == 1` 的联系人），后续同步遇到相同 `short_id`（或相同昵称）但 `pk_fp` 不同的新身份时，系统强制锁定原有已核验联系人的快捷名称展示，为新身份自动追加 `pk_fp` 后缀标记，并在界面显示**红色高危警示：“警告：检测到同短码/重名但公钥不同的新身份，已保护原有已核验联系人，谨防冒充！”**
3. **A + C 双轨线下核验闭环**：
   * **方案 A（手机离线单页 `verify.html` 扫码算确认码）**：电脑展示含完整 `ed25519_pk + x25519_pk + 昵称` 的名片二维码（`FFCARD://`）→ 手机拍照后线下用纯本地 `verify.html` 互扫，离线计算生成 **12 位核验确认码**（如 `VRF-92K4-M8P1-X7QA`）及回传二维码 → 回家电脑扫码或手动输入确认码，扫码时核对完整指纹，手输时与本机已有候选的确认码匹配，并由用户确认后升级为当前账号下的绿色“已当面核验”。
   * **方案 C（纯口头/纸条核对）**：线下核对独立的 `short_id` + 4 个汉字核验词后，回家在当前账号通讯录手动确认。
   * 确认码取 SHA-256("FF_VERIFY31\0" || pk_fp_bytes) 前 60 位，高位起每五位用字符表 `0123456789ABCDEFGHJKMNPQRSTVWXYZ` 编码，共 12 个字符。词表须固定版本和顺序。

---

<a id="sec-8"></a>

## 8. 桌面端 SQLite 数据库完整 DDL 规范

以下保留原稿十张核心表，补入推演实际需要的持久记录。DDL 是评审用目标结构。`CREATE TABLE IF NOT EXISTS` 适用于新库，既有数据库须单独制定迁移和备份方案。

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;
PRAGMA foreign_keys = ON;

-- 1. 本地登录账号表（共用电脑多账号隔离根）
CREATE TABLE IF NOT EXISTS local_accounts (
    account_id TEXT PRIMARY KEY,              -- 本地账号 UUID
    username TEXT NOT NULL UNIQUE,            -- 本地登录用户名
    password_hash TEXT NOT NULL,              -- Argon2id 登录验证哈希
    kdf_salt BLOB NOT NULL,                   -- Argon2id 主密钥派生盐值
    kdf_params BLOB NOT NULL,                 -- 参数版本与成本
    wrapped_master_key BLOB NOT NULL,         -- 口令派生密钥包裹的独立账号主密钥
    is_admin INTEGER NOT NULL DEFAULT 0,      -- 1: 管理员账号（解锁节点管理）
    created_at INTEGER NOT NULL
);

-- 2. 本机创建的 Mail ID 分身密钥表（按 account_id 隔离）
CREATE TABLE IF NOT EXISTS mail_identities (
    pk_fp TEXT PRIMARY KEY,                   -- 协议唯一主键：64位小写Hex双公钥指纹
    short_id TEXT NOT NULL,                   -- 展示查找用：8位短ID (Bits 0..31)
    verify_words TEXT NOT NULL,               -- 4个汉字核验词 (独立 Bits 32..63)
    account_id TEXT NOT NULL,                 -- 所属本地登录账号
    nickname TEXT NOT NULL,                   -- 显示昵称
    ed25519_pk BLOB NOT NULL UNIQUE,          -- 32字节签名公钥
    x25519_pk BLOB NOT NULL UNIQUE,           -- 32字节HPKE加密公钥
    encrypted_sk_bundle BLOB NOT NULL,        -- 账号主密钥加密后的双私钥包
    mnemonic_encrypted BLOB,                  -- 账号主密钥加密后的助记词
    is_active INTEGER NOT NULL DEFAULT 1,     -- 1: 分身有效, 0: 停用
    -- 每盘选择存放在 usb_members 中。
    created_at INTEGER NOT NULL,
    UNIQUE (account_id, pk_fp),
    FOREIGN KEY (account_id) REFERENCES local_accounts(account_id) ON DELETE CASCADE
);

-- 3. 全机共享公钥缓存表（供底层验签与加密）
CREATE TABLE IF NOT EXISTS public_keys (
    pk_fp TEXT PRIMARY KEY,
    short_id TEXT NOT NULL,
    verify_words TEXT NOT NULL,
    ed25519_pk BLOB NOT NULL UNIQUE,
    x25519_pk BLOB NOT NULL UNIQUE,
    latest_nickname TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pk_short_id ON public_keys(short_id);

-- 4. 个人通讯录与信任表（严格按 account_id 隔离，防共用电脑串号）
CREATE TABLE IF NOT EXISTS account_contacts (
    account_id TEXT NOT NULL,
    contact_fp TEXT NOT NULL,
    encrypted_alias BLOB,                     -- 账号密钥保护的私人备注
    trust_level INTEGER NOT NULL DEFAULT 0,   -- 0: 未核验(TOFU), 1: 已当面核验, 2: 个人屏蔽
    added_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, contact_fp),
    FOREIGN KEY (account_id) REFERENCES local_accounts(account_id) ON DELETE CASCADE,
    FOREIGN KEY (contact_fp) REFERENCES public_keys(pk_fp) ON DELETE CASCADE
);

-- 5. 全机共享中转池索引表（relay_pool）
CREATE TABLE IF NOT EXISTS relay_envelopes (
    mail_id TEXT PRIMARY KEY,
    sender_fp TEXT NOT NULL,
    recipient_type TEXT NOT NULL,             -- 'DIRECT' 或 'PUBLIC'
    recipient_fps_json TEXT NOT NULL,         -- JSON数组 '["pk_fp1", "pk_fp2"]' 或 '[]'
    reply_to_id TEXT,
    subject_preview TEXT,                     -- PUBLIC明文标题（DIRECT强制为空）
    tags_json TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    priority TEXT NOT NULL DEFAULT 'NORMAL',
    payload_hash TEXT NOT NULL,
    payload_size INTEGER NOT NULL,
    hpke_envelopes_json TEXT,                 -- RFC 9180 HPKE 密钥封装映射 JSON
    pow_nonce TEXT NOT NULL,
    signature BLOB NOT NULL,
    signed_header BLOB NOT NULL,              -- 含 v、id_nonce 和签名的完整 JCS 信封
    header_hash TEXT NOT NULL,
    relay_status INTEGER NOT NULL DEFAULT 0,  -- 0:仅索引待拉载荷, 1:中转载荷可用, 2:全员已签收/已清理
    payload_rel_path TEXT                     -- 共享中转文件池相对路径
);
CREATE INDEX IF NOT EXISTS idx_relay_expires ON relay_envelopes(expires_at);
CREATE INDEX IF NOT EXISTS idx_relay_sender ON relay_envelopes(sender_fp);

-- 6. 逐收件人投递确认回执表
CREATE TABLE IF NOT EXISTS delivery_receipts (
    target_mail_id TEXT NOT NULL,
    receiver_fp TEXT NOT NULL,
    header_hash TEXT NOT NULL,
    confirmed_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    signature BLOB NOT NULL,
    PRIMARY KEY (target_mail_id, receiver_fp)
);

-- 7. 个人收件箱与已发送归档表（按 account_id 严格隔离，永久不受回执清理影响）
CREATE TABLE IF NOT EXISTS account_messages (
    account_id TEXT NOT NULL,
    mail_id TEXT NOT NULL,
    folder TEXT NOT NULL,                     -- 'INBOX', 'SENT', 'DRAFT', 'TRASH'
    origin TEXT NOT NULL,                     -- INBOX / SENT / DRAFT，移动文件夹时不变
    owner_fp TEXT NOT NULL,                   -- 本账号参与收/发的分身 pk_fp
    peer_fps_json TEXT NOT NULL,
    encrypted_subject BLOB NOT NULL,
    encrypted_body_blob BLOB NOT NULL,        -- 正文、完整附件及归档所需的原信凭据
    is_read INTEGER NOT NULL DEFAULT 0,       -- 个人独立已读状态
    created_at INTEGER NOT NULL,
    received_or_sent_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, mail_id, owner_fp, origin),
    FOREIGN KEY (account_id,owner_fp) REFERENCES mail_identities(account_id,pk_fp),
    FOREIGN KEY (account_id) REFERENCES local_accounts(account_id) ON DELETE CASCADE
);

-- 8. U盘大盘断点续读游标表
CREATE TABLE IF NOT EXISTS usb_sync_cursors (
    usb_uuid TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    stream TEXT NOT NULL,                     -- 元数据文件或校验阶段
    next_byte INTEGER NOT NULL DEFAULT 0,
    resume_state BLOB,                        -- 断行和分批校验的位置
    last_processed_line INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (usb_uuid, commit_id, stream)
);

-- 9. U盘数据传递报告流水表
CREATE TABLE IF NOT EXISTS sync_reports (
    report_id TEXT PRIMARY KEY,
    usb_label TEXT,
    usb_type TEXT NOT NULL,
    is_owner_sync INTEGER NOT NULL DEFAULT 0, -- 1: 归属端同步, 0: 访问端同步
    synced_at INTEGER NOT NULL,
    received_direct_count INTEGER NOT NULL DEFAULT 0,
    received_public_count INTEGER NOT NULL DEFAULT 0,
    sent_mail_count INTEGER NOT NULL DEFAULT 0,
    cleaned_copies_count INTEGER NOT NULL DEFAULT 0,
    blocked_dos_count INTEGER NOT NULL DEFAULT 0,
    has_more_cursor INTEGER NOT NULL DEFAULT 0, -- 1: 大盘尚未读完，下次可续读
    status TEXT NOT NULL,
    summary_note TEXT
);

-- 10. 节点全局管理配置表（管理员账号专属）
CREATE TABLE IF NOT EXISTS node_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- 归属私钥留在本机，按盘选择本账号分身
CREATE TABLE IF NOT EXISTS owned_usb (
    usb_uuid TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES local_accounts(account_id),
    wrapped_owner_sk BLOB NOT NULL,
    UNIQUE (usb_uuid, account_id)
);
CREATE TABLE IF NOT EXISTS usb_members (
    usb_uuid TEXT NOT NULL, account_id TEXT NOT NULL, pk_fp TEXT NOT NULL,
    PRIMARY KEY (usb_uuid,pk_fp),
    FOREIGN KEY (usb_uuid,account_id) REFERENCES owned_usb(usb_uuid,account_id),
    FOREIGN KEY (account_id,pk_fp) REFERENCES mail_identities(account_id,pk_fp)
);

-- 可独立于账户内容存在的投递事实，用户手动删信不会移除待补签事件
CREATE TABLE IF NOT EXISTS local_delivery (
    mail_id TEXT NOT NULL, receiver_fp TEXT NOT NULL REFERENCES mail_identities(pk_fp),
    header_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, confirmed_at INTEGER,
    state TEXT NOT NULL CHECK(state IN ('WAIT_UNLOCK','NEED_SIGN','SIGNED','EXPIRED')),
    PRIMARY KEY (mail_id,receiver_fp)
);
CREATE TABLE IF NOT EXISTS pending_receipts (
    record_hash TEXT PRIMARY KEY, target_mail_id TEXT NOT NULL,
    receipt_bytes BLOB NOT NULL, local_deadline INTEGER NOT NULL
);

-- 本机发件账号的历史证据，先于共享池清理持久保存
CREATE TABLE IF NOT EXISTS sender_evidence (
    account_id TEXT NOT NULL, sender_fp TEXT NOT NULL, mail_id TEXT NOT NULL,
    receiver_fp TEXT NOT NULL, signed_bundle BLOB NOT NULL,
    PRIMARY KEY (account_id,sender_fp,mail_id,receiver_fp),
    FOREIGN KEY (account_id,sender_fp) REFERENCES mail_identities(account_id,pk_fp)
);
CREATE TABLE IF NOT EXISTS usb_exports (
    usb_uuid TEXT NOT NULL, commit_id TEXT NOT NULL, mail_id TEXT NOT NULL,
    PRIMARY KEY (usb_uuid,commit_id,mail_id)
);
```

`sender_evidence` 只含盘上可验证的原信封、回执及公钥，不含正文或私人备注。发件账号锁定也能收存证据，归档解锁后按账号读取。用户主动删除发件归档时同步删除其私人追踪记录，后续重插不重建该归档。`node_settings` 可按盘保存最近配置版本、摘要、已知提交和骨干授权。

发送时先持久保存共享密文，再在同一数据库事务登记可用载荷和个人已发送归档；密文写成而事务失败只会留下可回收的无引用对象。接收时按 §5.2 的两个事务分别落箱、签收。账号密码解锁独立账号主密钥，私人标题、正文、附件和备注在写盘前加密。个人阅读不依赖中转文件。撤销会话与签名、改绑提交须有明确的先后顺序。

---

<a id="sec-9"></a>

## 9. U 盘双向同步确定性状态机与拔盘恢复规则

当后台 `UsbWatcher` 监听到可移动存储设备挂载后，按顺序执行以下 7 阶段状态机：

1. **`STATE 0: RECOVER_AND_VERIFY_COMMIT（恢复中断与校验生效代数）`**
   * 持有该卷的独占写会话，按 §4.1 验证当前或回退快照后才考虑清理。回退状态只读。
   * 读取当前生效代际 `gen_current/usb_config.json`，校验格式与归属签名。
   * **判断归属权（Owner vs. Visitor）**：
     * 核实本机 `owned_usb` 的管理密钥与盘签名匹配，当前解锁账号与本机归属记录一致。
     * **若为归属端**：由该盘 `usb_members` 与本账号启用分身的交集生成新名单，配置变化才递增 revision。
     * **若为访问端（如核心节点、同机其他账号或锁屏状态）**：**严格锁定 `bound_mail_fps` 为只读**，严禁改动。
2. **`STATE 1: PRE_CLEAN（本地与过期宽限清理）`**
   * 计算 `cutoff = now - 43200`（+12h 时钟偏差宽限期），清理本机中转池 `relay_envelopes` 及 `delivery_receipts` 中已过期条目与废弃文件。
   * 到期依据来自经验证的原信。时钟异常暂停 TTL 清理。先保全发件账号已获知的证据、个人归档及仍待处理的事件，再解除共享数据的引用。
3. **`STATE 2: INGEST_RECEIPTS（吸收逐人回执并判定全员签收）`**
   * 流式读取 `gen_current/meta/receipts.jsonl`（单行 ≤ 1 KiB）。
   * 按 §4.4 同时验原信关联、名单、到期时间和回执签名。缺原信或公钥时存入限额内的 `pending_receipts`，在阶段 3 补齐后重验。投递集合按合格身份去重。
   * 检查对应 `target_mail_id` 是否已集齐 `recipient_fps` 中的**全部收件人回执**：
     * **若全员已签收**：同事务保存回执、完成标记和本机发件进度，再移除无其他引用的中转载荷；保留原信封和凭据到运输截止。
     * **若仅部分收件人签收**：保留中转密文副本，等待其余收件人签收。
4. **`STATE 3: INGEST_INDEX_WITH_CURSOR（断点续读索引与防 DoS 过滤）`**
   * 限额内重算指纹，校验双公钥后合入 `gen_current/meta/users.jsonl` 至 `public_keys` 缓存表。
   * 从当前提交、相应流的 `next_byte` 续读；执行 §6.1 的物理记录与总字节预算。
     * 结构与配额预检、按完整签名信封去重、完成标记检查、容量及时间检查、PoW、验签。验签成功才计入发件人配额。已有索引缺载荷时保留拉取任务。
     * 当前批处理结果或可重试任务与游标同事务持久化。剩余标记为 `has_more_cursor = 1`。
5. **`STATE 4: PULL_PAYLOADS_AND_UNLOCKED_RECEIPT（拉取载荷与条件签收）`**
   * 萤火节点仅拉取 `PUBLIC` 或 `recipient_fps` 包含本机有效分身的新邮件；重要节点全量拉取。
   * 流式拷贝 `.ffm` 至本地 `relay_pool` 并校验 长度与 `SHA-256 == payload_hash`（缺失或损坏仅跳过并记录盘健康度警告，不误封发件人）。
   * **条件解锁解密与签收**：遍历本机**当前已解锁登录账号**的活跃分身 `pk_fp`：
     * 若 `pk_fp ∈ mail.recipient_fps`，使用该分身 `X25519` 私钥按 RFC 9180 HPKE 解出 `CEK` 并解密正文，确认正文与附件合规，将待签事件与整封加密归档同事务持久化写入本机，其中归档位于该账号的 `account_messages (folder = 'INBOX')`；
     * **确认持久化落盘成功后**，使用该分身 `Ed25519` 私钥生成针对该 `pk_fp` 的签名回执，同事务写入 `delivery_receipts` 并将待签事件置为 SIGNED；
     * 若目标账号处于锁定状态，密文保留在 `relay_pool` 待解锁后自动触发解密与签收。
6. **`STATE 5: ATOMIC_GENERATION_COMMIT（新一代原子构建与提交）`**
   * 当前代完整性与扫描进度满足 §6.1 后，才在同一 U 盘建立 `.staging/` 并确定新一代编号 `gen_next`：
     * **保留未扫描数据**：若当前代尚未读完、待核或无法完整保留，跳过本阶段的写入；继续使用原代，下一批再处理。
     * **写入有效增量数据**：本代保留盘上已有且仍须承载的集合，合并按盘获准新增的数据。普通盘接收绑定身份发出或接收的邮件、相关回执及 PUBLIC；经授权的骨干盘汇集本站有效邮件和凭据。缩减名单只影响新增投递。空间不足则保留当前代和待写任务。
   * 校验 `.staging/` 下所有文件哈希与行数完整后：
     1. 同卷写齐新代并刷新文件、目录或等效卷级屏障，将 `.staging/` 改名为 `gen_next/`，持久化目录变化；复核挂载、前代、写权限及剩余空间。
     2. 将有效的当前记录先安全持久化到 `COMMIT.prev`（首代除外）。写入并刷新 `COMMIT.tmp`，同卷替换 `COMMIT.json` 后刷新目录或卷。
     3. 重读新记录并验证后登记 `usb_exports`。保留新代及可回退的上一代，之后只回收更早且无引用的目录。峰值容量需容纳两份已提交代和正在写的新代。
7. **`STATE 6: COMPLETED（刷新缓存与安全弹出提示）`**
   * 刷新并关闭句柄，记录报告。区分“本批已收进本机”“等待写回盘”“已提交”“提交待核实”和系统实际弹出结果。若持久化能力无法确认，不声明断电安全。

---

<a id="sec-10"></a>

## 10. Outlook 风格桌面端 UI 架构与功能交互规范

```text
+---------------------------------------------------------------------------------------------------+
| [萤火Logo] 功能操作栏: [+ 新建邮件] [回复] [删除] [同步U盘] | 当前发信身份: [家庭私密号 #8A29 ▼]  |
|                                   [💡 建议备份身份密钥] | 账号: zhang_doc [管理员] [锁定账号] |
+--------------------+-----------------------------------+------------------------------------------+
|  左侧文件夹导航树  |        中间邮件列表窗格           |             右侧阅读与详情窗格           |
|  (仅显示当前账号)  |        (搜索 / 未读 / 进度)       |                                          |
+--------------------+-----------------------------------+------------------------------------------+
| ▼ 我的邮箱 (当前账号)| [搜索主题 / 发件人 / #标签...]   | 主题: 家里一切安好，勿念                 |
|   📥 收件箱 (2)    | --------------------------------- | 发件人: 家庭私密号 #8A29 (我)            |
|   📤 待发队列 (1)  | ┃ 母亲 #K7M4 [已当面核验]  10:24  | 收件人: 母亲 #K7M4, 弟弟 #3B1C           |
|   📨 已发送归档(8) | ┃ 家里一切安好，勿念 (本机确认1/2)  | 投递进度: [✓母亲设备已接收 | ⏳弟弟回执未到]|
|   📝 草稿箱 (1)    | --------------------------------- | ---------------------------------------- |
|                    |   社区通知 #1F0A [未核验]  昨天   | (安全子集 Markdown 渲染正文区)           |
| ▼ 社区公共频道     |   【#社区公告】东区水站供水时间   | 妈、弟：我们这边药品和物资都充足……       |
|   🌐 Public 广场   | --------------------------------- |                                          |
|     ├─ #医疗互助   |                                   |                                          |
|     ├─ #寻人启事   |                                   |                                          |
|     └─ #物资互助   |                                   |                                          |
|                    |                                   |                                          |
| ------------------ |                                   |                                          |
| 👥 联系人与核验    |                                   |                                          |
| 💾 U盘管理         |                                   |                                          |
| 📊 数据传递报告    |                                   |                                          |
| 🛡️ 节点管理(管理员)|                                   |                                          |
+--------------------+-----------------------------------+------------------------------------------+
```

1. **顶部账号锁定与多 `Mail ID` 独立出盘开关**：
   * 点击右上角`[锁定账号]`可立即清空内存私钥并进入锁屏态（供共用电脑其他家人切换登录，或外出时防止未经授权签收新邮件）。
   * “启用分身”控制新投递；“通过此盘同步”在当前盘单独勾选。多身份同盘时提示名单可被共同观察到。
2. **💾 U 盘管理（独立菜单）**：
   * 明确区分显示当前插入 U 盘的权限状态标签：**`[归属盘 · 可更新绑定]`** 或 **`[访客盘 · 只读名单同步]`**。
   * 若大盘触发单次 2,000 条断点续读，显示**`[继续同步剩余批次]`**按钮。
   * 提供**`导出客户端离线安装包与发布者签名校验清单至 U 盘`**按钮。
3. **📊 数据传递报告（独立菜单）**：
   * 展示每次同步流水与已发定向邮件的逐收件人状态明细（`已写入 U 盘` / `收件设备已确认接收`）。
   * 状态只依据本机已经核验的凭据。尚无回执显示“回执未到”，运输到期显示“已到期，本机已确认 n/N”。同一指纹的多台设备只计一个收件身份。
4. **🛡️ 节点管理（仅管理员账号可见）**：
   * 节点类型切换（萤火节点 / 重要节点）、防 DoS 参数阈值调节、Ban ID 黑名单管理、本地中转池空间配额设置。

---

<a id="sec-11"></a>

## 11. 开发里程碑拆解与工程避坑清单

### 11.1 建议开发里程碑

* **Milestone 1（密码学互操作与存储隔离底座）**：实现 RFC 8785 (JCS) 规范化器、RFC 9180 (HPKE) 封装/解封、`Ed25519` 签名与 PoW 验证（附带跨平台测试向量样例文件），以及 原十张核心表及其补充记录的账号隔离存储层。
* **Milestone 2（双代原子提交状态机与断点续读）**：实现 `COMMIT.json` + `gen_XXXXXX` 双代原子写入与拔盘恢复引擎、归属端/访问端权限校验、大盘断点续读游标、以及目标账号解锁后自动触发解密签收队列。
* **Milestone 3（Outlook 风格三栏 UI 与防病毒白名单）**：实现多账号切换/锁屏、Safe Markdown 渲染、附件 Magic Bytes 校验、独立的“U 盘管理”、“数据传递报告”与管理员“节点管理”。
* **Milestone 4（离线核验 `verify.html` 与全离线分发包）**：开发 `verify.html`（短 ID 与四词合计 64 位的人工核验与二维码计算），打包 Windows 便携版（附 WebView2 离线包）与 macOS Universal `.dmg`，生成并签署 `SHA256SUMS.txt`。

### 11.2 给 `agy` 的关键工程避坑清单

1. **【协议铁律】严禁访问端修改 `usb_config.json` 的 `bound_mail_fps`**：核心节点或同机其他账号插盘时，哪怕本地数据库里有活跃 `Mail ID`，也绝对不能写入客人的萤火 U 盘。
2. **【协议铁律】严禁在账号锁定时签发回执**：后台同步进程在锁屏状态下只能把密文存进 `relay_pool`；必须在用户下次输入密码解锁、内存加载私钥、成功 HPKE 解密并写入 `account_messages` 事务提交后，才可签发并写入回执。
3. **【原子提交】双代目录与 `COMMIT.json` 顺序不可颠倒**：必须先完成 `.staging/` 全部文件写入与哈希校验 → 重命名为 `gen_next` → 持久化上一提交记录 → 发布并复核 `COMMIT.json` → 保留 `gen_current` 回退代，且 `.staging/` 必须建在同一 U 盘根目录下避免 Windows 跨盘符 `rename` 失败。
4. **【加密互操作】严格按 RFC 8785 与 RFC 9180 实现**：开发初期优先编写一组固定的测试向量（一封包含 2 位收件人的完整密文样例与回执样例），确保签名、PoW 与 HPKE 解密在 Windows 与 macOS 上字节级 100% 一致。
5. **【文件系统】FAT32 256 分桶与句柄释放**：`payloads/<前2位Hex>/` 必须分桶；同步完成（`STATE 6`）必须显式释放所有 U 盘文件句柄并 `fsync`，防止 Windows 提示设备占用导致用户强行物理拔盘。
<a id="sec-12"></a>

## 12. 家书推演与评估结论

### 12.1 先固定“谁知道什么”

家书 M1 的发件人是张医生的家庭号，收件人是母亲和弟弟，TTL 为 7 天。A 是家中共用电脑，张医生另有公共号，同住家人有自己的账号。U_Zhang 只勾选家庭号。C 是社区站，U_Core1、U_Core2 轮换。母亲使用 B 和 U_Mom，弟弟使用 D 和 U_Bro。两块亲属盘均已预先绑定自己的收件身份。志愿者每次将盘插入一台节点电脑完成交换。

本例的 **0/2、1/2、2/2** 表示指定节点已经核验的不同收件身份数。母亲和弟弟是否能在各自电脑上读信，是另一项可观察事实。主线假设所有介质按下列顺序重访，时钟正常，容量足够，交换发生在运输截止前。随后逐项改变其中一个条件。

### 12.2 八步主线

| 步骤与交接 | 个人归档、运输副本与回执 | 该步结束时谁能作出什么决定 |
|---|---|---|
| **1　A 写信**。张医生解锁自己的账号，以家庭号给母亲和弟弟写“家里一切安好，勿念”，附一段语音。 | A 的已发送归档保存完整信件和附件。共享中转池只有一份 M1 密文；同一把 CEK 分别为母亲、弟弟封装一次。 | A 显示“本地待发”，0/2。家人账号看不到张医生的归档、备注和已读状态。 |
| **2　A → U_Zhang**。张医生拿出自己的普通盘。 | A 核对每盘管理密钥与已解锁的归属账号，签名配置只列家庭号。本代包含 M1 的签名信封、所需公钥和完整密文。 | 发布并复核提交后，A 才记录“已写入 U 盘”，仍为 0/2。公共号和同住家人的身份没有加入该盘名单。 |
| **3　U_Zhang → C**。社区站接收这封家书。 | C 作为访问端验证原名单、信封、PoW、密文长度和摘要，将 M1 持久放入中转池。U_Zhang 上已有的有效副本保留。 | C 可向该盘回写匹配的邮件和凭据，无权更新其名单，也没有任何收件人私钥。A 与 C 都知道 0/2。 |
| **4　C ↔ U_Core1 / U_Core2**。一块站内汇集，另一块跑线归来。 | 两块已授权骨干盘分别同 C 合并。每盘保留自己带回的其他有效内容，并各自获得 M1。 | C 和两块盘都承担转运责任。把信写上第二块骨干盘不会生成第二封信或一份回执。 |
| **5　C → U_Mom → B**。母亲账号已解锁。 | B 解开属于母亲的 CEK 封装，验证正文和语音，将整封信加密存入母亲收件箱。事务提交后签 R_Mom，再经一次成功发布写入 U_Mom。 | B 已知 1/2。U_Mom 的活动代保留 M1；个人收件箱也保留。C 和 A 尚未收到回执，仍各知 0/2。 |
| **6　C → U_Bro → D**。弟弟的电脑锁着。 | U_Bro 在 C 尚未收到 R_Mom 时取得 M1。D 校验密文、建立 WAIT_UNLOCK。没有可供弟弟阅读的个人归档，也没有 R_Bro。 | 锁屏后台可验证 U_Bro 原有绑定，不能改绑或签收。此时弟弟拔走盘也不会使 D 丢失已经持久保存的待解密件。 |
| **7　U_Mom → C；C 写 U_Core2 时被拔盘**。 | C 先收妥 R_Mom 并独立核验，已知 1/2。随后写 U_Core2 的暂存区，中途被拔出，旧记录仍指向完整旧代。 | C 的 1/2 已持久保存；U_Core2 仍按原已发布代交换，所携证据仍为 0/2。重插后可补写。此时 U_Mom 若回 B，不重复入箱，也不能删去盘上的 M1。 |
| **8　D 解锁，回执走完回程**。弟弟暂时没有插盘。 | D 从本地队列解密、落箱，签 R_Bro；下次插 U_Bro 才写回。U_Bro 到 C 后，C 合并两份回执。两块骨干盘、U_Zhang 此后分别回站。 | C 先达到 2/2，可回收自己的运输副本。各盘按自己成功提交的活动代清理。**只有 U_Zhang 带证据回 A，A 核验并按账号显示后，张医生才能看到 2/2。** |

### 12.3 最后一次交接拆开看

| 同一封 M1 的时刻 | B 的个人收件箱 | D 的个人收件箱 | C 已知回执 | A 可以显示 |
|---|---|---|---|---|
| R_Mom 已经到 C，D 仍锁定 | 可读 | 尚未入箱 | 母亲 | 已写入 U 盘 · 0/2 |
| D 已落箱并签 R_Bro，U_Bro 还在家里 | 可读 | 可读 | 母亲 | 已写入 U 盘 · 0/2 |
| U_Bro 到 C，U_Zhang 尚未回站 | 可读 | 可读 | 母亲、弟弟 | 已写入 U 盘 · 0/2 |
| U_Zhang 自 C 取得两份回执，仍在回家路上 | 可读 | 可读 | 母亲、弟弟 | 已写入 U 盘 · 0/2 |
| U_Zhang 到 A，A 验证两份回执，张医生解锁查看 | 可读 | 可读 | 母亲、弟弟 | 两个收件身份均已确认 · 2/2 |

这条路线允许 A 从 0/2 直接跳到 2/2。若 U_Zhang 在母亲签收后先单独回家一次，A 就先显示 1/2。两条路线中，B、D 的入箱时刻完全相同。归档数最终为三份可阅读的个人记录（A 已发送，B、D 已收），各自受账号加密和手动删除规则保护。

### 12.4 把故障放在最容易误判的位置

各行从对应主线步骤独立分支。除特别说明，其他条件不变。

| 改变的条件 | 下次交换或解锁时的裁决 | 必须保住的对象 |
|---|---|---|
| **弟弟落箱前掉电 / 落箱后签名前掉电 / 已签仍未导盘** | 依次为重做入箱、从 NEED_SIGN 补签、直接导出已有 R_Bro。若此时再次锁屏，补签等到下一次解锁。 | 第一种保留已验证密文；后两种保留个人归档和持久事件或回执。每个收件身份始终只计一票。 |
| **母亲在回执回站前主动删掉个人收件记录，随后再次插盘** | 尊重用户删除；已成功落箱的接收事实及其回执仍有效，重复导入不会重建个人记录。 | U_Mom 上的运输副本仍须留到全员签收或过期。 |
| **某站先收到 R_Bro，下一批才读到原信封** | 先暂存待核，取得原信、公钥及名单后再计数。即使先收到两行回执，若两行都是 R_Mom，也只有 1/2。 | 保留有效载荷；仅有回执条数或 EVIDENCE 目录标志都不构成删除依据。 |
| **U_Core2 新目录完整，但提交记录尚未替换** | 采用原发布代。若记录已切换且新代完整则采用新代；若当前记录损坏且前代完整则只读回退；两份均坏则停止自动写入。 | 保留提交现场和最近可验证发布代。C 已收到 R_Mom 的事实不因某块盘回退而撤销。 |
| **大盘本批读到第 2,000 条，M1 在第 2,001 条；另一块盘也在等写** | 暂停此盘写回，持久保存该盘、该代、该流的偏移。下批继续，其他盘使用自己的游标。若期间换代，按新提交重扫。 | 原代的尾部和载荷。即使本地已签回执，发布前界面也只能说“等待写回盘”。 |
| **全员签收后旧骨干盘带着 M1 回站，空间不足以生成新代** | C 用仍有效的完成证据阻止密文重新入池。旧盘此轮无法换代，因此仍携带 M1；留待有空间时提交。 | 旧盘活动代、C 的原签名信封与两份回执。C 能确认本站清理，不能确认旧盘已清理。 |
| **张医生先收到 R_Mom；弟弟按时签收，但第二份回执在运输截止前未抵达 A** | 若此后没有可核验的 R_Bro 再抵达，A 可长期显示“已到期，本机已确认 1/2”。若仍有副本后来带回证据，A 可凭自存原信补记历史。 | A 的已发送归档、已知 1/2 和弟弟实际收到的个人邮件。未获回执既不能证明弟弟没收信，也不能合成 2/2。 |
| **弟弟一直未解锁，可信本机时间超过七天有效期加十二小时** | 待解密件可随中转数据到期，弟弟没有入箱、没有签收。时钟跳变时先暂停过期删除，核实后再处理。 | 母亲已收与张医生已发送的个人归档。这个结果在 A 的界面上也可能是 1/2。 |
| **张医生账号锁着，两份回执已到 A，随后共享凭据过期** | A 在释放共享证据前保全本账号的可验证签收记录。张医生下次解锁仍可查看 2/2。 | 与原信绑定的个人投递历史。共享池 TTL 不会让已经核验的进度倒退。 |

### 12.5 评估结论

在给定的交接顺序、可用容量、密钥和时限下，这封家书可以独立投递给两个人，并把两份投递证据带回发件人。保留原 v3 对普通盘的全员签收规则有一个实际代价：母亲读完后，U_Mom 仍可能为弟弟保留整封密文直到到期。整代未读完暂缓写回、发布后保留上一代，也分别增加了回执等待时间和介质空间占用。它们在本版中都是明确接受的取舍。

纸面上可以判定的是每一步有无删除权、能否签收、当地掌握哪些证据。真实 FAT32/exFAT 的持久化屏障、拔盘后能否读回最近发布代、不同实现的签名字节是否相同，以及旧电脑完成一次大盘交换需要多久，仍须单独验收。
