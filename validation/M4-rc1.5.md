# 萤火之光（Firefly Mail）rc1.5 交付与验收报告

- **版本 / Tag**：`0.1.2-rc.1.5`（git tag：`rc1.5`）
- **开源许可**：`PolyForm-Noncommercial-1.0.0`（根目录 [`LICENSE`](../LICENSE)）
- **发布公钥指纹**：`466fefae29051b82bae1618f4ad105703c59112a11d1f88ecff0f247f545b37f`（[`release/rc1.5/publisher.pem`](../release/rc1.5/publisher.pem)）

---

## 一、11 项待办事项落地方案与实现定位

1. **使用协议与免责声明页 + 注册强制勾选**
   - 新增 [`desktop/src/TermsModal.tsx`](../desktop/src/TermsModal.tsx)（涵盖非商业研究与测试定位、密码学与架构未经权威审计声明、全离线信息/密钥自主保管责任及开发者免责条款）。
   - 在 [`desktop/src/main.tsx`](../desktop/src/main.tsx) 注册表单新增必选复选框（`#agree-terms-checkbox`）与《使用协议与免责声明》弹窗按钮；侧边栏左下角移除静态说明文字并保留「版本 rc1.5 · 项目简介」与「使用协议与免责声明」按钮。
2. **当面核验 UI 优化**
   - 修改 [`desktop/src/Contacts.tsx`](../desktop/src/Contacts.tsx) 与 [`desktop/src/style.css`](../desktop/src/style.css)：移除「（防误点校验）」后缀；方式三改为「短码」+「核验词」双行布局，移除锁标胶囊内冗余前缀并放大字号。
3. **身份与联系人离线名片卡片排版优化**
   - 修改 [`desktop/src/Identity.tsx`](../desktop/src/Identity.tsx) 与 [`desktop/src/style.css`](../desktop/src/style.css)：将「离线核验名片」文本框、复制按钮及扩展操作迁移至名片底部全宽左对齐容器 `.identity-card-footer`。
4. **账号登录密码修改**
   - 核心层 [`src/node.rs`](../src/node.rs) 新增 `Node::change_password`（核验当前口令并使用新 Argon2id 参数重新封装 `master_key`，无需重加密历史邮件与身份密钥）；桌面端 [`desktop/src-tauri/src/main.rs`](../desktop/src-tauri/src/main.rs) 暴露 `change_password` 命令，[`desktop/src/Preferences.tsx`](../desktop/src/Preferences.tsx) 提供当前口令校验、强度指示与新口令确认表单。
5. **同机多账号萤火 U 盘委托代收发（方案 A）**
   - 在 [`src/node.rs`](../src/node.rs) 新增 `usb_delegations` 表，支持同机非盘主账号在萤火节点或骨干节点机器上对其身份签名授权（`grant_usb_delegation` / `revoke_usb_delegation`），再由萤火 U 盘归属账号核验签名后写入 U 盘绑定名单（`verified_usb_delegations` / `set_usb_members`），实现全离线盲中继代收发且盘主无法解密密文。
   - [`desktop/src-tauri/src/main.rs`](../desktop/src-tauri/src/main.rs) 新增 `usb_delegate` 并升级 `usb_inspect`/`usb_bind`；[`desktop/src/Usb.tsx`](../desktop/src/Usb.tsx) 展示「委托此同机萤火 U 盘代收发我的身份」及归属盘「同机其他账号已授权代收发的身份」。
6. **骨干节点 8 GB 内存提示与 2 GiB 骨干 U 盘载荷上限 + 峰值内存优化**
   - [`src/media.rs`](../src/media.rs) 新增 `DEFAULT_CORE_USB_PAYLOAD_BYTES` / `MAX_CORE_SNAPSHOT_PAYLOAD_BYTES`（2 GiB）及 `max_snapshot_payload_bytes()`，维持萤火 U 盘 512 MiB 上限；[`src/node/policy.rs`](../src/node/policy.rs) 新增 `core_usb_payload_bytes`（20 MiB–2 GiB）。
   - [`desktop/src/main.tsx`](../desktop/src/main.tsx) 切换为 `CORE_NODE` 时弹出明确告知（至少 8 GB 物理内存、exFAT、6–8 GiB 可用空间、2 GiB 载荷上限）的二次确认弹窗。
   - 优化大快照内存峰值：[`src/media.rs`](../src/media.rs) 实现 64 KiB 分块流式校验 `verify_generation_streaming`、纯元信息恢复 `recover_meta` 与无拷贝旧代转接 `publish_with_previous_meta`，并去除 [`src/node.rs`](../src/node.rs)、[`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) 与 [`desktop/src-tauri/src/main.rs`](../desktop/src-tauri/src/main.rs) 中的多余全盘重读。
7. **骨干 U 盘超 2 GiB 防饥饿轮询调度 + 4 节点回归扩展**
   - [`src/node.rs`](../src/node.rs) 新增 `core_dispatch_history` 表：骨干节点向某张骨干 U 盘装盘时优先装载「尚无对方节点回执且当前未在该盘携带、距上次外发最久」的记录，同一包邮件被装盘后即更新调度时间，既让两张并行骨干 U 盘（丙/丁）自动互补覆盖全量待发，也能在某张盘丢失后由另一张盘后续趟次自动补发（零饥饿、零丢失）。
   - [`examples/four_node_regression.rs`](../examples/four_node_regression.rs) 新增「场景三（检查点 5）」验证双骨干 U 盘无回执互补分批（5A）与丢盘后连续补发（5B）。
8. **全库术语统一规范**
   - 严格统一 `骨干节点` / `萤火节点`、`骨干 U 盘` / `萤火 U 盘`、`短码` / `核验词` / `VRF 确认码`、`加密私信` / `公共邮件` / `公共广场` 命名（同步更新核心报错、Tauri 后端、全部 React 组件、`verify.html`、`README.md`、`firefly_mail_architecture_v4.md` 与 `examples/four_node_regression.rs`），通信线缆枚举与协议标签 `ffusb/3.1` 保持向后兼容。
9. **开源许可与文档更新**
   - 新增根目录 [`LICENSE`](../LICENSE)（`PolyForm-Noncommercial-1.0.0`），并同步更新 `Cargo.toml`、`desktop/src-tauri/Cargo.toml`、`desktop/package.json`、`AboutModal.tsx`、`TermsModal.tsx` 与 `README.md`。
10. **Linux 跨平台构建指南与目录选择适配**
    - [`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) 为 Linux 提供 `zenity` / `kdialog` 原生目录选择并带明确回退提示，[`desktop/src/Usb.tsx`](../desktop/src/Usb.tsx) 保留「手动输入路径…」兜底入口；[`README.md`](../README.md) 补充完整 Linux 依赖安装与源码构建步骤。
11. **U 盘文件系统说明与骨干 U 盘 NTFS 创建拦截**
    - [`src/media.rs`](../src/media.rs) 实现跨平台文件系统识别 `detect_filesystem_type`（Windows 卷信息、macOS `statfs`、Linux `/proc/self/mounts`）与 `validate_init_filesystem`，[`desktop/src-tauri/src/usb.rs`](../desktop/src-tauri/src/usb.rs) 在初始化骨干 U 盘时拒绝 NTFS 并提示格式化为 **exFAT**（跨 Windows / macOS / Linux 首选），小容量萤火 U 盘继续兼容 FAT32 / exFAT。

---

## 二、验证与实测结果

| 验证项目 | 执行命令 | 结果摘要 |
| --- | --- | --- |
| **Rust 核心单元测试** | `cargo test --locked --offline --release` | **39 passed, 0 failed**（含 `rc15_*` 与 `media::tests` 新测试，0 warnings） |
| **桌面端后端测试** | `cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --release` | **2 passed, 0 failed**（含 `core_usb_rejects_ntfs_and_allows_exfat`） |
| **4 节点全链路回归** | `cargo run --example four_node_regression --locked --offline --release` | **ALL CHECKPOINTS PASSED**（检查点 1–5 全部通过，含 5A 双盘零回执互补装盘与 5B 丢盘自动补发） |
| **前端类型检查与构建** | `npm --prefix desktop run build` | **exit 0**（`tsc --noEmit && vite build`，93 modules） |
| **macOS WKWebView 真机 E2E** | `FIREFLY_GUI_FIXTURE=/tmp/ff-gui-rc15 ... ./desktop/src-tauri/target/release/firefly-desktop`（[`desktop/tests/admission.js`](../desktop/tests/admission.js)） | **`passed: true`**（见 [`validation/rc1.5-gui.json`](./rc1.5-gui.json)，覆盖注册免责勾选、8 GB 内存提示弹窗、2 GiB 策略默认值、VRF 确认码/双行短码核验词、同机 U 盘委托绑定、登录改密全链路） |

---

## 三、发布产物与离线验签（`release/rc1.5/`）

- `FireflyMail_macOS_Universal.dmg`：`lipo -info` 确认为 `x86_64 arm64` 通用二进制；`hdiutil verify` 返回 `VALID`。
- `FireflyMail_Windows_x64_Setup.exe` & `FireflyMail_Win_Portable.exe`：通过 `cargo-xwin` + `makensis 3.12` 构建完成。
- `SHA256SUMS.txt` + `SHA256SUMS.sig` + `publisher.pem`（另附 `LICENSE`、`INSTALL.md`、`verify.html`、`MicrosoftEdgeWebView2RuntimeInstallerX64.exe`、`LICENSE-jsQR.txt`、`LICENSE-qrcode.txt`、`publisher-fingerprint.txt`）：
  - `(cd release/rc1.5 && shasum -a 256 -c SHA256SUMS.txt)`：**10/10 OK**
  - `cmp release/rc1.4/publisher.pem release/rc1.5/publisher.pem`：**一致**
  - Node `crypto.verify` Ed25519 验签 `SHA256SUMS.sig`：**`ED25519_SIG_VERIFIED: true`**
