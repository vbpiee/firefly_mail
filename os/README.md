# Firefly Mail OS · ThinkPad X61s 硬盘双系统版

本目录包含 **Firefly Mail OS（X61s 硬盘双系统专机镜像）** 的全自动构建、QEMU 验证与无损安装工具链。

## 核心特性

- **不动分区表，零风险双系统（方案 ①）**：在现有 Manjaro 的 `ext4` 根分区下仅新增 `/firefly/` 目录，通过原 Manjaro GRUB 直接引导只读 Debian 12 镜像。
- **纯离线气隙终端**：不安装网络管理器与无线固件，开机自动禁用所有网卡与射频设备。
- **原生适配 ThinkPad X61s（Core 2 Duo / 1.9 GiB 内存 / 1024×768 / GMA X3100）**：
  - `zram`（1 GiB，优先级 100）为主 + 原硬盘 Swap 分区（优先级 10）低优先级兜底，不修改原 Swap UUID。
  - 默认启用 `WEBKIT_DISABLE_DMABUF_RENDERER=1`（第 1 档，零性能损耗）；GRUB 第二菜单项与桌面电源菜单同时提供「兼容显示模式」（叠加 `WEBKIT_DISABLE_COMPOSITING_MODE=1` 防老核显花屏）。
  - 轻量实用桌面（Openbox + 顶栏 `tint2` + `PCManFM` 文件管理器 + **`fcitx5-rime` 雾凇拼音现代离线词库** + 完整 Emoji/符号字体 + PipeWire/WirePlumber 音频/麦克风与 MP4/WebM 软解预览）。
- **四重数据与系统安全防线**：
  1. **Manjaro 休眠拦截闸门**：开机早期自动检查 Swap 分区是否含 `swsuspend` / `S1SUSPEND` 休眠标记；若原系统未正常关机而是休眠，则强制拒绝读写挂载与启用硬盘 Swap，保护原 `ext4` 分区不损坏。
  2. **原系统隔离**：将 `/run/live` 内存挂载父目录锁定为 `0700 root:root`（绝不修改 Manjaro `/` inode 权限），`udev` 隐藏内部 SATA 盘，且 `firefly` 桌面用户无通用 `sudo` 权限。
  3. **离线时钟保护**：关机自动保存时间戳至 `/firefly/state/clock.epoch`；开机对比上次关机时间及 `firefly.sqlite` 内最新历史记录，若主板时钟异常回退则先强制弹窗校对北京时间。
  4. **防变砖 GRUB 更新**：自动备份 `/etc/default/grub` 与 `grub.cfg`，使用 `grub-script-check` 校验语法并确认保留 Manjaro 菜单项后才原子生效。

---

## 一、通过 GitHub Actions 云端构建安装包

1. 将本仓库推送至 GitHub 后，打开仓库的 **Actions** 页面。
2. 选择左侧工作流 **`Build Firefly Mail OS (X61s HDD Dual-Boot)`**，点击右侧 **Run workflow**：
   - `os_version`：留空自动读取 `desktop/package.json` 版本号。
   - `publish_draft_release`：勾选后将自动创建一份 **Draft Release**，下载更方便且长期留存。
   - `run_qemu_smoke_test`：保持勾选（默认开启），CI 会自动在 QEMU 虚拟盘上跑完正常引导与休眠拦截两轮实机模拟测试。
3. 构建完成后，下载 `firefly-os-installer.tar.gz` 与 `SHA256SUMS` 到你的 U 盘（如 `USB_TEST`）。

---

## 二、在 X61s 的 Manjaro 上一键安装 / 无损升级

将 U 盘插到 X61s 的 Manjaro 上，打开终端进入 U 盘目录：

```bash
sha256sum -c SHA256SUMS
tar -xzf firefly-os-installer.tar.gz
cd firefly-os-installer
sudo bash install.sh
```

- **可选参数**：
  - `sudo bash install.sh --no-swap`：仅使用 `zram`，完全不挂载原硬盘 Swap 分区（最高隐私无痕）。
- **无损升级**：将来发布新版 ROM 时，重复执行上述 `sudo bash install.sh` 即可，脚本仅原子替换 `/firefly/os/` 系统镜像，**绝不触碰 `/firefly/data/firefly.sqlite`**。
- **一键卸载**：
  ```bash
  sudo bash /firefly/uninstall.sh
  ```
  自动移除 `/etc/grub.d/42_firefly`、还原原 `/etc/default/grub` 并重建 `grub.cfg`，默认保留 `/firefly/data/` 邮箱备份（如需一并清除可加 `--purge-data`）。

---

## 三、日常双系统使用注意事项

1. **开机切换**：开机后 GRUB 菜单显示 10 秒，**默认仍进入 Manjaro**；按方向键选 `Firefly Mail OS (萤火之光独立系统)` 即可进入。
2. **严禁休眠切换**：从 Manjaro 切到 Firefly Mail OS 前请使用「**关机/重启**」，不要用「休眠到磁盘」。如不慎休眠，Firefly 启动时会弹出安全拦截提示并引导重启回 Manjaro。
3. **中文输入法**：已预编译集成 **`fcitx5-rime` + 雾凇拼音（`rime-ice`）**现代离线词库（`Ctrl + Space` 开关、`Shift` 切中英、`-`/`=` 翻页），用户词频记忆自动持久化到 `/firefly/state/fcitx5/rime/`。
4. **中转 U 盘**：插入 exFAT/FAT32 萤火 U 盘会自动挂载至 `/media/firefly/<卷标>`，同步完成后请务必点击顶栏「**安全弹出 U 盘**」图标再拔出。
5. **时间校对**：点击顶栏右上角时间即可随时校对离线北京时间。
6. **显示兼容切换**：如果标准模式在 GMA X3100 上出现花屏，可点顶栏电源图标选择「以兼容显示模式重启客户端」，或在 GRUB 菜单直接选择第二项启动。
