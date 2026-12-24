# Firefly Mail OS · AI Agent 开发避坑与 Bug 记录

> **受众**：阅读本仓库并协助用户二次定制、移植或构建 **Firefly Mail OS**（基于 Debian 12 Live SquashFS + Tauri/WebKitGTK）的 AI Agent 与开发者。
>
> **用途**：记录在 ThinkPad X61s 实机构建与调试过程中踩过的深坑、完整根因链路、验证命令和架构不变量，避免在后续修改或移植到其他机型时重复踩坑。

---

## 给 AI Agent 的硬性不变量（修改 `os/` 或录制模块前必读）

1. **禁止用 `cp -a` 将仓库内的 `os/rootfs/` 叠加到 `$ROOTFS/`**：在 CI（GitHub Actions `runner`）或普通用户目录下构建时，`cp -a` 会覆写已存在系统目录（`/`、`/etc`、`/etc/sudoers.d`、`/etc/polkit-1`）的属主为非 `root` UID，直接导致 `sudo` 整体失效。必须使用 `umask 0022` + `tar --no-same-owner --no-same-permissions --no-overwrite-dir`。
2. **校验 `sudoers` 必须运行完整的 `visudo -c`**：不要只跑 `visudo -cf /etc/sudoers.d/xxx`（它不会检查父目录 `/etc/sudoers.d` 的属主与权限）。
3. **冒烟测试对 `sudo` 必须做「正反双向断言」**：不能只测 `sudo -n id` 失败（当 `sudo` 彻底损坏时负面测试也会误报通过），必须同时实测白名单命令正向返回成功（`firefly-power check` -> `OK`）以及关键系统路径 `uid == 0`。
4. **不要假设 WebKitGTK 在 Linux 上使用 PipeWire 原生设备发现**：WebKitGTK 在 `GStreamerCommon.cpp` 中显式将 `pipewiredeviceprovider` 降级为 `GST_RANK_NONE`，音频采集依赖 **`pipewire-pulse` + `wireplumber` + `gstreamer1.0-plugins-good`（内含 `libgstpulseaudio.so`）**。
5. **在 Debian 12（WebKitGTK `2.50.x` + GStreamer `1.22.x`）上，`MediaRecorder` 不可直接信任硬件麦克风的默认 `sampleRate`**：WebKitGTK 的 `GStreamerAudioCaptureSource` 未初始化 `m_sampleRate`（默认为 `0`），会导致 AAC 编码管线生成 `audio/x-raw, rate=(int)0` 非法约束并静默录出 0 字节。必须显式传 `sampleRate` 约束并保留 `AudioContext.createMediaStreamDestination()` 兜底。
6. **不要假设目标机型配有摄像头**：打开录制窗口遇到无摄像头错误时必须自动回退纯音频模式；Linux WebKitGTK 端需同时放行 `UserMediaPermissionRequest` 和 `DeviceInfoPermissionRequest`。

---

## Bug #1：桌面「电源与控制」关机与重启功能无效

- **相关提交**：`a0fbd6e`
- **涉及文件**：
  - `os/build-os.sh`
  - `os/rootfs/etc/sudoers.d/firefly-helpers`
  - `os/rootfs/usr/local/bin/firefly-power-menu`
  - `os/rootfs/usr/local/bin/firefly-launch`
  - `os/rootfs/usr/local/bin/firefly-clock-dialog`
  - `os/rootfs/usr/local/libexec/firefly-power`
  - `os/rootfs/etc/systemd/system/firefly-clock-save.service`
  - `os/rootfs/usr/local/libexec/firefly-smoketest`
  - `os/qemu-smoke-test.sh`

### 1. 现象
- 在 X61s 桌面点击顶栏「电源与控制」图标（或 Openbox 右键菜单），弹窗正常出现；
- 选择「打开 / 聚焦客户端」或「兼容显示模式」正常，但选择「**安全关机**」或「**重启电脑**」点确定后，**没有任何反应，也没有错误提示**。

### 2. 根因链路
1. **构建阶段属主被污染（主因）**：
   - GitHub Actions `actions/checkout` 检出的工作目录归属 `runner`（UID `1001`）。
   - `os/build-os.sh` 以 `root` 运行旧代码 `cp -a "$SCRIPT_DIR/rootfs/." "$ROOTFS/"`。GNU `cp -a` 会保留源文件属主并**覆盖已存在目标目录的元数据**，导致 `$ROOTFS/`、`/etc`、`/etc/sudoers.d`、`/etc/polkit-1/rules.d`、`/usr/local/libexec/*` 全部变成 UID `1001` 所有（且 `/etc/sudoers.d` 权限从 `0750` 变成 `0755`）。
   - 构建脚本虽然对单文件 `/etc/sudoers.d/firefly-helpers` 执行了 `chown root:root` 和 `visudo -cf /etc/sudoers.d/firefly-helpers`，但未修复父目录 `/etc/sudoers.d`，且 `visudo -cf <单文件>` 不会校验 `/etc/sudoers` 的 `@includedir /etc/sudoers.d`。
2. **运行时 `sudo` 拒绝加载白名单**：
   - `firefly` 用户触发 `sudo /usr/local/libexec/firefly-power poweroff` 时，`sudo` 检查 `@includedir /etc/sudoers.d` 发现 `is owned by uid 1001, should be 0`，直接忽略整个 `/etc/sudoers.d` 目录。
   - 由于 `firefly` 密码已锁定且无 TTY，`sudo` 立刻返回失败（同时连带导致 `firefly-set-clock` 离线校时失效）。
3. **无错误提示 + 冒烟测试盲区**：
   - `firefly-power-menu` 原先以 `Terminal=false` 执行 `exec sudo ...`，未捕获 stderr，失败完全静默。
   - `firefly-smoketest` 原先只测试了 `runuser -u firefly -- sudo -n id` 必须失败——`sudo` 整体坏掉时这个负面断言依然绿灯。
4. **连带加固点**：
   - `firefly-power` 原先直接 `exec systemctl "$ACTION"`，未优雅关闭 `firefly-desktop`（SQLite WAL 落盘），未加 `-i --no-block`（存在 `logind` inhibitor 或会话拆解阻塞时可能被拒）。
   - `firefly-clock-save.service` 设置了 `DefaultDependencies=no` 却漏写 `Conflicts=shutdown.target`，导致硬件电源键关机时可能不触发 `ExecStop`。

### 3. 修复方案
- **安全叠加 rootfs（`os/build-os.sh`）**：
  ```bash
  (
    umask 0022
    tar -C "$SCRIPT_DIR/rootfs" -cf - . \
      | tar -C "$ROOTFS" --no-same-owner --no-same-permissions --no-overwrite-dir -xf -
  )
  ```
  并对 `/etc/sudoers.d` 显式执行 `chown root:root`、`chmod 0750`，改用完整 `chroot "$ROOTFS" visudo -c` 校验。
- **收紧并验证白名单（`firefly-helpers` + `firefly-power`）**：
  - 仅精确放行 `firefly-power poweroff`、`firefly-power reboot`、`firefly-power check`（只读自检，验证 `uid == 0` 后输出 `OK`）和 `firefly-set-clock`。
  - `firefly-power` 关机/重启前先 `pkill -TERM -x firefly-desktop` 等待最多 2s，保存时间并 `sync`，再执行 `systemctl "$ACTION" -i --no-block`（失败回退 `-f --no-block`）。
- **错误透传（`firefly-power-menu` / `firefly-launch` / `firefly-clock-dialog`）**：改用 `sudo -n` 并捕获 stderr，失败时弹出 `zenity --error` 显示具体错误。
- **补齐 QEMU 冒烟断言（`firefly-smoketest` / `qemu-smoke-test.sh`）**：新增 `SYSTEM_ROOT_OWNERSHIP` 与 `SUDO_POWER_HELPER_OK` 两项必过检查。

---

## Bug #2：X61s 未检测到麦克风 & 纯音频「预览有收音，但开始录制后 0 字节无声」

- **相关提交**：`46e7b35`（OS 音频栈与 WebKitGTK 基础权限）、`56c1e3a`（彻底修复录制 `rate=0`、无摄像头回退与设备信息权限）
- **涉及文件**：
  - `desktop/src/VideoRecorderModal.tsx`
  - `desktop/src-tauri/src/main.rs`
  - `os/rootfs/usr/local/bin/firefly-xsession`
  - `os/rootfs/etc/skel/.xinitrc`
  - `os/rootfs/etc/modprobe.d/firefly-audio-x61s.conf`
  - `os/build-os.sh`

### 1. 现象
1. **现象 A（打开即报无麦克风）**：在无摄像头的 ThinkPad X61s 上点开「录制视频/语音附件」，弹窗报无法访问摄像头，同时下方显示「⚠️ 未检测到可用音频输入设备」，麦克风下拉框为空（「未检测到麦克风」）。
2. **现象 B（预览有声，开录无声）**：手动点击切换为「仅录音频」后，预览界面麦克风正常收音（电平条随人声实时跳动，显示「🎤 麦克风收音正常」）；但点击「**开始录制**」后，计时器正常走秒，`已录制` 始终为 **`0.00 MiB`**，点「停止录制」后报错「未采集到有效音频数据，请重试」。

### 2. 根因链路

#### (A) OS 音频栈层（早期问题，已在 `46e7b35` 修复）
- `pipewire` 被 socket 激活后，旧脚本通过 `! pgrep pipewire` 跳过启动 `wireplumber` 和 `pipewire-pulse`，导致无会话管理器、无 PulseAudio 兼容层；且 `.xinitrc` 用 `dbus-launch` 新建了独立 session bus，与 `systemd --user` 脱节。
- **关键事实**：WebKitGTK 在 `GStreamerCommon.cpp` 中主动将 `pipewiredeviceprovider` 的 rank 设为 `GST_RANK_NONE`，它枚举和采集麦克风**完全依赖 `pipewire-pulse` + `gstreamer1.0-plugins-good`（提供 `libgstpulseaudio.so` / `pulsesrc`）**。
- 老机型 Analog Devices **AD1984**（`snd-hda-intel`）在默认省电模式（`power_save=1`）下全双工录音/播放易挂起，需要 `power_save=0 power_save_controller=N`。

#### (B) 前端无摄像头回退与权限层（导致现象 A）
- `VideoRecorderModal.tsx` 打开时默认 `cameraEnabled = true`，连续 3 次 `getUserMedia` 都带 `video` 约束；在无摄像头机器（`0 devices`）上全部失败后直接 `setMicStatus('missing')` 并 `return`，既未回退纯音频模式，也跳过了 `refreshDevices()` 导致麦克风下拉框为空。
- Rust 端 `main.rs` 的 `connect_permission_request` 只放行了 `UserMediaPermissionRequest`，漏放行 `DeviceInfoPermissionRequest`，影响 `enumerateDevices()` 枚举设备名称。

#### (C) Debian 12 WebKitGTK `2.50.6` + GStreamer `1.22.0` 的 `rate=(int)0` 缺陷（导致现象 B — 最隐蔽的核心坑）
在 Debian 12 Bookworm（`bookworm-security`）中，`libwebkit2gtk-4.1-0` 为 **`2.50.6-1~deb12u2`**，而系统 GStreamer 为 **`1.22.0`**：

1. 前端调用 `getUserMedia({ video: false, audio: true })`（未指定 `sampleRate`）时，WebKitGTK 内部的 `GStreamerAudioCaptureSource` 继承自 `RealtimeMediaSource`，其 `m_sampleRate` 默认为 **`0`** 且从未在构造函数中初始化（注：WebKit 官方 CI 用的 `MockRealtimeAudioSource` 显式调用了 `setSampleRate(44100)`，因此上游自动化测试未能暴露此 bug）。
2. **为何预览正常？**
   - 采集器 `GStreamerAudioCapturer::setSampleRate(0)` 有 `if (sampleRate <= 0) return false;` 保护，不加采样率限制，`pulsesrc` 正常采集；
   - 预览电平条走 WebAudio（`AudioSourceProviderGStreamer`），内部硬编码了 `44100 Hz` + `audioresample`，完全不读取 `track.settings().sampleRate()`。
3. **为何开录后 0 字节？**
   - 因 Debian 12 的 GStreamer `1.22.0 < 1.24.9`，`MediaRecorderPrivateGStreamer::isTypeSupported` 强制拒绝了所有非 MP4 格式（WebM / Ogg），录制必选 **`audio/mp4;codecs=mp4a.40.2`（AAC）**。
   - `MediaRecorderPrivateBackend::containerProfile()`（`MediaRecorderPrivateGStreamer.cpp:404-414`）读取 `settings.supportsSampleRate()` 为 `true`，又因编码是 AAC 而非 `audio/x-opus`（仅 Opus 写了 `48000` 特判），直接取了 `settings.sampleRate()` = **`0`**，把 `encodebin2` 预建 `audio_0` 通道的 restriction caps 设为 **`audio/x-raw, rate=(int)0`**。
   - `audioresample`（仅接受 `rate >= 1`）与 `rate=0` 求交集为空，导致 `transcodebin` 无法将麦克风流链接到 `encodebin2`（由于 `presence=1`，再次 `request-pad` 也报无可用 profile），采集源报 `not-linked (-1)` 停流；且 WebKit 总线回调只监听 `GST_MESSAGE_EOS` 而忽略 `GST_MESSAGE_ERROR`，前端无报错，每秒产出 `0 encoded bytes`。

#### 实机典型报错日志特征（供 AI Agent 快速识别）
运行诊断命令：
```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 GST_DEBUG=2,webkitmediarecorder:5 /usr/local/bin/firefly-desktop
```
若命中此 bug，会看到完全一致的 5 行日志：
```text
DEBUG webkitmediarecorder ...: Creating audio encoding profile for caps audio/mpeg, mpegversion=(int)4
DEBUG webkitmediarecorder ...: Setting audio restriction caps to audio/x-raw, rate=(int)0
WARN  encodebasebin gstencodebasebin.c:709:request_pad_for_stream:<encodebin2-0> Couldn't find a compatible stream profile
ERROR default gsttranscodebin.c:368:gst_transcode_bin_link_encodebin_pad:<transcodebin0> Could not find any stream with ID: ...
WARN  basesrc gstbasesrc.c:3132:gst_base_src_loop:<capture-audiosrc1> error: streaming stopped, reason not-linked (-1)
DEBUG webkitmediarecorder ...: Transfering 0 encoded bytes, mimeType: audio/mp4; codecs=mp4a.40.2
```

### 3. 修复方案
- **双重修复 `rate=0`（`desktop/src/VideoRecorderModal.tsx`）**：
  1. `getUserMedia` 音频约束显式传入 `sampleRate: { ideal: 48000 }`（带多级回退），优先促使 WebKitGTK 初始化合法采样率。
  2. `startRecording()` 启动 `MediaRecorder` 前检查 `liveAudioTrack.getSettings().sampleRate`：若仍 `!(reportedRate > 0)`（例如声卡 GstDevice caps 为定值导致 `applyConstraints` 仍钳位回 `0`），则自动复用当前已正常收音的 `AudioContext`，通过 `ctx.createMediaStreamDestination()` 导出自带合法采样率（`MediaStreamAudioSource` 构造时即设 `context.sampleRate()` 且不触发 `rate=0` 限制）的音轨交给 `MediaRecorder` 编码。macOS / Windows 环境因 `reportedRate > 0`，完全不走兜底分支，零副作用。
  3. 增加 `recorder.onerror` 监听与 `stopAudioRecordRelay()` 资源清理。
- **无摄像头自动切纯音频（`desktop/src/VideoRecorderModal.tsx`）**：首次打开弹窗摄像头获取失败时自动设置 `cameraEnabled = false` 切入纯音频模式；手动重开失败时也会调用 `refreshDevices()` 保持麦克风列表可用。
- **Linux WebKitGTK 权限补全（`desktop/src-tauri/src/main.rs`）**：在 `#[cfg(target_os = "linux")]` 下同时 `allow()` `UserMediaPermissionRequest` 和 `DeviceInfoPermissionRequest`。
- **X61s 音频防省电挂起（`os/rootfs/etc/modprobe.d/firefly-audio-x61s.conf`）**：写入 `options snd-hda-intel power_save=0 power_save_controller=N`。

---

## 其他用户自建 / 移植 Firefly Mail OS 的快速排障清单

如果未来在其他老旧笔记本（如 X200 / T400 / X220 / 其他 x86_64 机型）上自建 Firefly Mail OS，AI Agent 可按以下顺序快速核查：

1. **检查 `sudo` 与系统目录属主**：
   ```bash
   stat -c '%u:%g %a %n' / /etc /etc/sudoers.d /etc/sudoers.d/firefly-helpers /usr/local/libexec/firefly-power
   sudo -n /usr/local/libexec/firefly-power check   # 必须输出 OK
   sudo -n id                                       # 必须失败（最小权限隔离）
   ```
2. **检查 PipeWire / PulseAudio 兼容层与麦克风节点**：
   ```bash
   pactl info | head -5                           # 确认 Server Name 含 PipeWire
   pactl list short sources                       # 必须有非 .monitor 的 alsa_input.*
   wpctl status                                   # 检查 Sources 是否未 MUTED
   gst-device-monitor-1.0 Audio/Source            # 确认 GStreamer 可见 pulsesrc 麦克风
   ```
3. **检查 WebKitGTK 录制管线（无声 / 0 字节时）**：
   ```bash
   WEBKIT_DISABLE_DMABUF_RENDERER=1 GST_DEBUG=2,webkitmediarecorder:5 /usr/local/bin/firefly-desktop
   ```
   确认日志中不再出现 `rate=(int)0`、`not-linked (-1)` 或 `Transfering 0 encoded bytes`。
4. **声卡硬件适配**：
   - 如目标机型声卡为不同 codec（非 AD1984），可检查 `/sys/module/snd_hda_intel/parameters/power_save` 是否为 `0`，并通过 `alsamixer`（按 `F4` 看 Capture）确认内置麦未被硬件静音。
