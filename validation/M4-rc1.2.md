# 萤火之光 rc1.2 · 功能升级、运输介质过期清理与全平台打包验收报告

复评与验收基准为《[v3.2 架构书](../firefly_mail_architecture_v3.2.md)》及 `rc1.2` 全部 12 项待办事项清单。

## 一、本轮核心变更与新增能力（12 项全量交付）

| 序号 | 领域 | `rc1.2` 实现与优化内容 |
|---|---|---|
| 1 | **附件全屏查看与图片缩放平移** | 更新 [AttachmentPreview.tsx](../desktop/src/AttachmentPreview.tsx) 与 [style.css](../desktop/src/style.css)：图片大图弹窗与视频播放弹窗均新增「⛶ 全屏 / 退出全屏」切换；图片弹窗支持按钮放大/缩小、鼠标滚轮缩放、`1:1` 实际像素与「适应窗口」切换，以及放大状态下鼠标拖拽平移查看。 |
| 2 | **更新 README 与主界面项目简介弹窗** | 重写根目录 [README.md](../README.md)；新增共享组件 [AboutModal.tsx](../desktop/src/AboutModal.tsx)，将侧边栏左下角版本号按钮改为可点击交互入口，点击后弹窗展示项目介绍、架构原则与版本信息。 |
| 3 | **顶部身份筛选与回复自动匹配发件身份** | [main.tsx](../desktop/src/main.tsx) 顶部栏扩展身份选择框宽度避免短 ID 截断，并新增「仅显示身份『xxx』的邮件」勾选框（默认不勾选以展示本账号全部收件，勾选后按当前选中身份精确筛选列表与计数）；在收件箱点击回复时自动将 `mail.owner`（原收件身份）切换为发件人。 |
| 4 | **修复同账号双身份互发无法回复问题** | 修复 [main.tsx](../desktop/src/main.tsx) 收件箱工具栏条件，允许对同账号其他身份发来的私信在 `INBOX` 中正常显示「回复发件人」按钮（同时继续隐藏「添加发件人为联系人」，避免误把自己添加为外部联系人）；并修复从「我的身份」等子页返回已打开的「收件箱」时自动重新拉取数据库最新列表。 |
| 5 | **新增超大字号（`xlarge`）** | [src/node/desktop.rs](../src/node/desktop.rs)、[Preferences.tsx](../desktop/src/Preferences.tsx) 与 [style.css](../desktop/src/style.css) 新增 `xlarge`（「超大」，`19px`）全局字号选项，跨账号切换及重启持久化。 |
| 6 | **传递报告筛选与具体确认收件时间** | [src/node.rs](../src/node.rs) 新增 `Node::recipient_status_detailed` 从已验证 `sender_evidence.bundle` 回执中提取 `confirmed_at`；[main.tsx](../desktop/src/main.tsx) 在「传递报告 -> 发件投递追踪」新增状态筛选（全部 / 含本地待发 / 已写盘回执未到 / 已全部确认 / 已到期未集齐）、发信身份筛选与关键词搜索，并在回执芯片展示精确确认时间。 |
| 7 | **已发送邮件展示确认收件时间** | [desktop/src-tauri/src/main.rs](../desktop/src-tauri/src/main.rs) `archives` 接口改用 `recipient_status_detailed`，使「已发送」邮件详情页同步显示每个收件人设备的具体确认收件时间。 |
| 8 | **版本号统一以 `rc` 开头** | 前端可见版本字符串（[AboutModal.tsx](../desktop/src/AboutModal.tsx)、登录页、侧边栏、打包 DMG 卷标及发行说明）统一直接显示 `rc1.2`；Cargo/npm/Tauri 清单保留合法 SemVer `0.1.2-rc.1.2` 以满足打包器格式要求。 |
| 9 | **登录页新增「项目简介」弹窗入口** | [main.tsx](../desktop/src/main.tsx) 登录页右上角主题切换旁新增「项目简介 (`rc1.2`)」按钮，解锁前即可阅读项目说明与安全定位（同时将登录冷却倒计时改为基于真实系统时间戳计算剩余秒数，避免后台休眠导致倒计时停滞）。 |
| 10 | **运输介质过期邮件清理与自选投递有效期（3 / 7 / 14 天）** | [src/media.rs](../src/media.rs) 新增 `publish_with_prune` 及基于 `prune_before_now` 的保留校验放行，仅当 `now > expires_at + 43200`（到期后 12 小时宽限）才允许从 U 盘（萤火盘/骨干盘 `gen_XXXXXX/`）与节点中转池 `relay` 中清除过期邮件与过期回执并保留合法传输记录；[src/node.rs](../src/node.rs) 新增 `clock_is_trusted` 保护（拦截 `< 1_700_000_000`、回拨 > 1 小时或前跳 > 1 年的异常系统时钟），绝不误删个人 `INBOX`/`SENT` 存档；写信页与 `send_message` 支持自选 `3 天 / 7 天（默认）/ 14 天` 投递有效期。 |
| 11 | **写信剩余可用空间提示与 `MiB` 附件单位** | [main.tsx](../desktop/src/main.tsx) 写信页实时展示已用/剩余可用空间进度条（精确计入 Base64 ×4/3 编码扩展与头开销，对照私信 `20 MiB` / 公共邮件 `2 MiB` 上限，并换算当前仍可添加的原始附件 `MiB` 估算），已选/草稿附件体积统一使用 `formatMiB` 显示。 |
| 12 | **本地摄像头视频录制（仅私信）** | 新增 [VideoRecorderModal.tsx](../desktop/src/VideoRecorderModal.tsx) 与 [desktop/src-tauri/Info.plist](../desktop/src-tauri/Info.plist)（声明 `NSCameraUsageDescription` / `NSMicrophoneUsageDescription`）；私信写信页新增「🎥 录制视频」，提供 480p 流畅（~400 kbps，约 280s）/ 480p 标准（~720 kbps，约 160s）/ 720p 清晰（~1.4 Mbps，约 80s）三档预设，按当前剩余空间估算最长可录时长并在接近上限前自动停止录制封装附件。 |

## 二、验证范围与实测结果

1. **Rust 核心与安全回归测试（`cargo test --locked --offline --release`）**：**25/25 全部通过**（`0.22s` 增量编译，运行耗时 `8.26s`）。在既有 23 项测试基础上新增 2 项：
   - `transport_media_and_relay_expiry_gc_with_clock_protection`（验证未到期/正常时钟防篡改与到期 12 小时宽限后自动清理 U 盘与中转池并保留个人收发存档）
   - `recipient_status_detailed_returns_confirmed_timestamp_and_xlarge_font`（验证 `confirmed_at` 精确回执时间戳提取与 `"xlarge"` 字体偏好读写）
2. **桌面端后端测试（`cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release`）**：**1/1 通过**（`usb::tests::rejects_insufficient_usb_space_before_copy`）。
3. **前端类型检查与生产构建（`npm --prefix desktop run build`）**：`tsc --noEmit && vite build` 通过，91 modules 打包无报错。
4. **macOS WKWebView 真实 GUI 验收（`--release --features gui-acceptance,tauri/custom-protocol`）**：**25/25 条观察项全部通过（`"passed": true`，耗时 36s）**，详见 [rc1.2-gui.json](rc1.2-gui.json)。在既有验收流基础上完整实测了登录页「项目简介 (`rc1.2`)」、写信 TTL/MiB 进度条/录制视频按钮（且公共邮件隐藏录制视频）、传递报告状态/身份筛选与具体确认收件时间、已发送确认时间、图片放大至 125% 与全屏、视频全屏与退出全屏、超大字号持久化、侧边栏左下角 `rc1.2` 项目简介、同账号双身份互发回复与顶部身份筛选、以及登录防爆破冷却按真实时钟倒计时。
5. **双平台离线包与签名清单校验（`release/rc1.2/`）**：
   - **macOS Universal DMG**：`lipo -info` 确认 `firefly-desktop` 同时包含 `x86_64` 与 `arm64`；`cmp` 确认包内 `icon.icns` 与源文件一致；`Contents/Info.plist` 含 `NSCameraUsageDescription` 与 `NSMicrophoneUsageDescription`；`hdiutil verify FireflyMail_macOS_Universal.dmg` 返回 `VALID`。
   - **Windows x64 交叉构建**：`cargo-xwin` + `NSIS` 离线生成 `FireflyMail_Windows_x64_Setup.exe`（289M PE32 NSIS 自解压安装包，含 282M WebView2 离线运行时）与便携版 `FireflyMail_Win_Portable.exe`（12M PE32+ x86-64）。
   - **校验清单与 Ed25519 签名**：`shasum -a 256 -c SHA256SUMS.txt` 9 项交付件全部 `OK`；`cmp release/rc1.2/publisher.pem distribution/publisher.pem` 退出码 `0`（公钥指纹 `466fefae29051b82bae1618f4ad105703c59112a11d1f88ecff0f247f545b37f`）；Node.js `crypto.verify` 验证 `SHA256SUMS.sig` 返回 `ed25519_verify=true`。

## 三、外部实机边界说明

- macOS 缺少 Apple Developer ID 签名与公证票据，首次跨机运行仍依赖右键打开或 `xattr -cr`。
- Windows 安装包与便携版为 macOS 交叉编译生成，待在 Windows 10/11 实机进一步确认安装向导、摄像头/麦克风硬件枚举与媒体录制兼容性。
