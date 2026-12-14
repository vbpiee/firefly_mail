# 萤火之光 rc1.3 · 录像回看修复、写信附件预览、U 盘同步进度、防误点核验与 v4.0 架构书验收报告

复评与验收基准为新撰写的《[v4.0 架构书](../firefly_mail_architecture_v4.md)》（完整保留《[v3.2 架构书](../firefly_mail_architecture_v3.2.md)》历史基线）以及 `rc1.3` 全部 7 项待办事项清单。

## 一、本轮核心变更与新增能力（7 项全量交付）

| 序号 | 领域 | `rc1.3` 实现与优化内容 |
|---|---|---|
| 1 | **录像前设备选择与麦克风实时收音监测** | 更新 [VideoRecorderModal.tsx](../desktop/src/VideoRecorderModal.tsx) 与 [style.css](../desktop/src/style.css)：打开录像前通过 `enumerateDevices()` 枚举本机 `videoinput` 与 `audioinput` 提供下拉选择器（支持切换设备及监听 `devicechange` 插拔事件，无多余双次初始化）；通过 Web Audio `AnalyserNode` 实时计算麦克风时域音量并在预览与录制全程显示动态电平条及状态提示（收音正常 / 等待人声 / 静音或无音轨警告），回看阶段同步标明是否包含音频轨。 |
| 2 | **修复 macOS & Windows 录制回看播放无反应 Bug** | 根因定位：此前回看 `<video>` 与实时取景 `<video>` 在 JSX 同一位置且无 `key`，React 复用 DOM 节点导致已停止采集的 `srcObject` 残留并按 HTMLMediaElement 规范覆盖 `src={recordedUrl}`，致使 macOS WKWebView 与 Windows WebView2 均点播放无反应。<br>修复方案：`stopStream()` 显式置空 `liveVideoRef.current.srcObject = null`；为实时取景与回看 `<video>` 赋予独立 React `key`；切换到回看时调用 `load()`，并通过魔数+实际 `recorder.mimeType` 自动适配封装容器 MIME、拦截 0 字节空录异常。 |
| 3 | **写信页已添附件直接预览与播放** | 重构 [AttachmentPreview.tsx](../desktop/src/AttachmentPreview.tsx) 抽取 `UnifiedAttachmentList` 与 `ComposerAttachmentPreview` 并接入 [main.tsx](../desktop/src/main.tsx)：无论新选 `File`、刚录制的视频还是草稿恢复的 `Attachment`，均在写信区直接展示图片缩略图（支持放大、滚轮缩放、拖拽、全屏）、内嵌音频播放器、视频弹窗/全屏播放、纯文本展开预览及一键移除按钮。 |
| 4 | **U 盘同步进度条与发送/接收计数显示** | 更新 [src/node.rs](../src/node.rs) 新增 `SyncSummary` 与 `Node::sync_volume_with_progress` / `sync_volume_detailed`（准确统计本次新写入 U 盘的 `CARRY` 邮件数量 `sent` 并回调阶段进度）；更新 [desktop/src-tauri/src/main.rs](../desktop/src-tauri/src/main.rs) 将 `usb_sync` / `usb_receive` 改为 `async fn` + `spawn_blocking` 非阻塞执行（保持 `Arc<Mutex<...>>` 严格锁序并向前端推送 `usb-progress` 事件）；更新 [Usb.tsx](../desktop/src/Usb.tsx) 展示实时进度条及「已提交第 X 代，发送 Y 封，接收 Z 封」结果。 |
| 5 | **联系人右栏顺序重排与三路防误点核验** | 更新 [Contacts.tsx](../desktop/src/Contacts.tsx)：<br>a) 右栏重排为「联系人概要 → 离线名片码（`IdentityCard`）→ 个人备注（本账号隔离）→ 线下核验（置于最底部）」；<br>b) 上传回传二维码照片改為先比对并提示结果，再点击独立按钮「确认二维码核验」；<br>c) 手机 12 位核验确认码配备独立按钮「确认码核验」；<br>d) 当面核验改为 **5 项防误点解锁**（须依次点亮短码 + 4 个汉字核验词共 5 枚状态按钮），全部解锁后才启用「确认已当面核验」。 |
| 6 | **项目简介开场白与版本号更新** | 更新 [AboutModal.tsx](../desktop/src/AboutModal.tsx) 为 `APP_VERSION = 'rc1.3'` 并采用用户指定的完整项目愿景开场白，清单 SemVer 同步更新为 `0.1.2-rc.1.3`。 |
| 7 | **新架构书 `v4.0` 与 `README` 更新** | 完整保留 [firefly_mail_architecture_v3.2.md](../firefly_mail_architecture_v3.2.md) 原文，新建通俗易懂且与 `rc1.3` 源码（含 20+ 张真实 SQLite 表、Argon2id/防爆破/锁屏、`TTL + 12h` 双重回收、录像与设备监测、防误点核验、4 节点回归框架）100% 一致的《[v4.0 架构书](../firefly_mail_architecture_v4.md)》，并更新 [README.md](../README.md)。 |

## 二、验证范围与实测结果

1. **Rust 核心与安全回归测试（`cargo test --locked --offline --release`）**：**26/26 全部通过**（新增 `sync_volume_detailed_counts_sent_and_received`，验证发信首同步 `sent=1, received=0`、空同步 `0/0`、收信端 `sent=0, received=1`）。
2. **4 节点 4 U 盘 16 天多跳传递与丢盘容灾回归（`cargo run --example four_node_regression --locked --offline --release`）**：退出码 `0`，**全部 4 个检查点 `ALL CHECKPOINTS PASSED`**（详见 [regression-four-node-rc1.2.md](regression-four-node-rc1.2.md)）。
3. **桌面端后端测试（`cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release`）**：**1/1 通过**（`usb::tests::rejects_insufficient_usb_space_before_copy`）。
4. **前端类型检查与生产构建（`npm --prefix desktop run build`）**：`tsc --noEmit && vite build` 通过，92 modules 打包零报错（耗时 `1.54s`）。
5. **macOS WKWebView 真实 GUI 验收（`--release --features gui-acceptance,tauri/custom-protocol`）**：**25/25 条观察项全部通过（`"passed": true`，耗时 `34s`）**，详见 [rc1.3-gui.json](rc1.3-gui.json)。在完整全量回归之外重点实测验证了：
   - 登录页与侧边栏左下角 `rc1.3` 版本号点击弹出「项目简介」含指定新开场白；
   - 写信页注入 `.png` 与 `.mp4` 后 `.composer-attachments` 直接显示缩略图、「查看大图」弹窗、「▶ 播放视频」弹窗以及移除动作；
   - 个人盘双向同步反馈「已提交第 X 代，发送 N 封，接收 0 封」与同步进度条；
   - 联系人右栏严格按「离线名片码 → 个人备注 → 线下核验」顺序排布，5 项解锁（未全点亮前确认按钮保持 `disabled`）、12 位错误确认码拦截与正确码独立确认、二维码照片先比对后点击独立确认按钮及完整核验历史记录。
6. **双平台离线包与签名清单校验（`release/rc1.3/`）**：
   - **macOS Universal DMG（`11M`）**：`lipo -info` 确认 `firefly-desktop` 同时包含 `x86_64` 与 `arm64`；`cmp` 确认包内 `icon.icns` 与源文件一致；`Info.plist` 含 `0.1.2-rc.1.3`、`NSCameraUsageDescription` 与 `NSMicrophoneUsageDescription`；`hdiutil verify FireflyMail_macOS_Universal.dmg` 返回 `VALID`。
   - **Windows x64 交叉构建**：`FireflyMail_Windows_x64_Setup.exe`（`289M`，PE32 NSIS 离线安装程序）与便携版 `FireflyMail_Win_Portable.exe`（`13M`，PE32+ x86-64）。
   - **校验清单与 Ed25519 签名**：`shasum -a 256 -c SHA256SUMS.txt` 9 项交付件全部 `OK`；`cmp release/rc1.3/publisher.pem distribution/publisher.pem` 退出码 `0`（公钥指纹 `466fefae29051b82bae1618f4ad105703c59112a11d1f88ecff0f247f545b37f`）；Node.js `crypto.verify` 验证 `SHA256SUMS.sig` 返回 `ed25519_verify=true`。

## 三、外部实机边界说明

- macOS 缺少 Apple Developer ID 签名与公证票据，首次跨机运行仍依赖右键打开或 `xattr -cr`。
- Windows 安装包与便携版在 macOS 交叉编译生成，待在 Windows 10/11 实机进行摄像头/麦克风硬件实录交互的日常抽查。
