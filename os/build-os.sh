#!/usr/bin/env bash
set -euo pipefail

# Build Firefly Mail OS (Debian 12 Bookworm x86_64 SquashFS + Kernel + Initrd)
# and assemble the self-contained Manjaro dual-boot installer tarball.
#
# Must be executed as root on an x86_64 Linux host (e.g., GitHub Actions ubuntu-latest
# or a Debian/Ubuntu VM) with debootstrap, squashfs-tools, and debian-archive-keyring.
#
# Usage:
#   sudo bash os/build-os.sh \
#     --binary path/to/firefly-desktop \
#     --output-dir out/ \
#     [--version 0.1.2-rc.1.5] \
#     [--mirror http://deb.debian.org/debian]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

BINARY_PATH=""
OUTPUT_DIR="$REPO_ROOT/out"
OS_VERSION="1.0.1"
DEBIAN_MIRROR="http://deb.debian.org/debian"
DEBIAN_SECURITY_MIRROR="http://security.debian.org/debian-security"
RIME_ICE_DIR=""
WORK_DIR=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --binary) BINARY_PATH="$2"; shift 2 ;;
    --output-dir) OUTPUT_DIR="$2"; shift 2 ;;
    --version) OS_VERSION="$2"; shift 2 ;;
    --mirror) DEBIAN_MIRROR="$2"; shift 2 ;;
    --rime-ice-dir) RIME_ICE_DIR="$2"; shift 2 ;;
    --work-dir) WORK_DIR="$2"; shift 2 ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ "$(id -u)" -ne 0 ]; then
  echo "ERROR: build-os.sh must be run as root." >&2
  exit 1
fi

if [ -z "$BINARY_PATH" ] || [ ! -f "$BINARY_PATH" ]; then
  echo "ERROR: --binary must point to a compiled Debian 12 x86_64 firefly-desktop binary." >&2
  exit 1
fi

for tool in debootstrap mksquashfs chroot tar sha256sum; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "ERROR: required host tool '$tool' is not installed." >&2
    exit 1
  fi
done

mkdir -p "$OUTPUT_DIR"
OUTPUT_DIR="$(cd "$OUTPUT_DIR" && pwd)"

CLEANUP_WORK=0
if [ -z "$WORK_DIR" ]; then
  WORK_DIR="$(mktemp -d /tmp/firefly-os-build.XXXXXX)"
  CLEANUP_WORK=1
else
  mkdir -p "$WORK_DIR"
fi

ROOTFS="$WORK_DIR/rootfs"
INSTALLER_STAGE="$WORK_DIR/firefly-os-installer"
PAYLOAD_DIR="$INSTALLER_STAGE/payload"

cleanup() {
  set +e
  for m in dev/pts dev proc sys run; do
    if mountpoint -q "$ROOTFS/$m" 2>/dev/null; then
      umount -lf "$ROOTFS/$m" 2>/dev/null || true
    fi
  done
  if [ "$CLEANUP_WORK" -eq 1 ] && [ -d "$WORK_DIR" ]; then
    rm -rf "$WORK_DIR"
  fi
}
trap cleanup EXIT

echo "=== [1/7] Bootstrapping minimal Debian 12 (bookworm) amd64 rootfs ==="
mkdir -p "$ROOTFS" "$PAYLOAD_DIR" "$INSTALLER_STAGE/templates"

KEYRING_OPT=()
if [ -f /usr/share/keyrings/debian-archive-keyring.gpg ]; then
  KEYRING_OPT=(--keyring=/usr/share/keyrings/debian-archive-keyring.gpg)
fi

debootstrap \
  --arch=amd64 \
  --variant=minbase \
  "${KEYRING_OPT[@]}" \
  bookworm "$ROOTFS" "$DEBIAN_MIRROR"

echo "=== [2/7] Configuring APT sources & chroot mounts ==="
cat > "$ROOTFS/etc/apt/sources.list" <<EOF
deb $DEBIAN_MIRROR bookworm main
deb $DEBIAN_MIRROR bookworm-updates main
deb $DEBIAN_SECURITY_MIRROR bookworm-security main
EOF

# Prevent daemons from starting during chroot package installation
cat > "$ROOTFS/usr/sbin/policy-rc.d" <<'EOF'
#!/bin/sh
exit 101
EOF
chmod 0755 "$ROOTFS/usr/sbin/policy-rc.d"

# Ensure DNS works inside chroot during package installation (removed later for air-gap)
cp -L /etc/resolv.conf "$ROOTFS/etc/resolv.conf" || true

mount --bind /dev "$ROOTFS/dev"
mount --bind /dev/pts "$ROOTFS/dev/pts"
mount -t proc proc "$ROOTFS/proc"
mount -t sysfs sysfs "$ROOTFS/sys"
mount -t tmpfs tmpfs "$ROOTFS/run"

echo "=== [3/7] Installing kernel, live-boot, Xorg/Openbox, WebKitGTK 4.1, GStreamer & fcitx5 ==="
chroot "$ROOTFS" /usr/bin/env \
  DEBIAN_FRONTEND=noninteractive \
  LANG=C.UTF-8 \
  apt-get update

# Install core OS + live-boot + X61s drivers + desktop + full multimedia + Chinese IME
chroot "$ROOTFS" /usr/bin/env \
  DEBIAN_FRONTEND=noninteractive \
  LANG=C.UTF-8 \
  apt-get install -y --no-install-recommends \
    linux-image-amd64 \
    live-boot \
    systemd-sysv \
    libpam-systemd \
    udev \
    dbus \
    dbus-user-session \
    dbus-x11 \
    rtkit \
    polkitd \
    sudo \
    locales \
    tzdata \
    util-linux \
    e2fsprogs \
    dosfstools \
    exfatprogs \
    udisks2 \
    gvfs \
    gvfs-backends \
    gvfs-fuse \
    rfkill \
    iproute2 \
    kmod \
    sqlite3 \
    procps \
    psmisc \
    ca-certificates \
    xserver-xorg-core \
    xserver-xorg-legacy \
    xserver-xorg-input-libinput \
    xserver-xorg-video-intel \
    xserver-xorg-video-vesa \
    xserver-xorg-video-fbdev \
    xinit \
    x11-xserver-utils \
    libgl1-mesa-dri \
    libglx-mesa0 \
    openbox \
    tint2 \
    pcmanfm \
    lxterminal \
    zenity \
    wmctrl \
    adwaita-icon-theme \
    hicolor-icon-theme \
    xdg-utils \
    libwebkit2gtk-4.1-0 \
    libgtk-3-0 \
    libayatana-appindicator3-1 \
    librsvg2-2 \
    libssl3 \
    gstreamer1.0-tools \
    gstreamer1.0-plugins-base \
    gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad \
    gstreamer1.0-plugins-ugly \
    gstreamer1.0-libav \
    gstreamer1.0-pipewire \
    gstreamer1.0-alsa \
    pipewire \
    pipewire-pulse \
    pipewire-alsa \
    libspa-0.2-modules \
    wireplumber \
    alsa-utils \
    fontconfig \
    fonts-wqy-microhei \
    fonts-dejavu-core \
    fonts-noto-color-emoji \
    fonts-symbola \
    fcitx5 \
    fcitx5-rime \
    librime-bin \
    librime-plugin-lua \
    librime-plugin-octagram \
    fcitx5-frontend-gtk3 \
    fcitx5-frontend-gtk2 \
    fcitx5-modules \
    fcitx5-material-color

echo "=== [4/7] Configuring locale, timezone, user, overlay files & Firefly binary ==="
# Locale & timezone (China Standard Time)
sed -i 's/^# *zh_CN.UTF-8 UTF-8/zh_CN.UTF-8 UTF-8/' "$ROOTFS/etc/locale.gen"
sed -i 's/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' "$ROOTFS/etc/locale.gen"
chroot "$ROOTFS" locale-gen
cat > "$ROOTFS/etc/default/locale" <<'EOF'
LANG=zh_CN.UTF-8
LC_ALL=zh_CN.UTF-8
EOF

ln -sf /usr/share/zoneinfo/Asia/Shanghai "$ROOTFS/etc/localtime"
echo "Asia/Shanghai" > "$ROOTFS/etc/timezone"

# Hostname & air-gap hosts
echo "firefly-os" > "$ROOTFS/etc/hostname"
cat > "$ROOTFS/etc/hosts" <<'EOF'
127.0.0.1 localhost firefly-os
::1       localhost ip6-localhost ip6-loopback
EOF

# Build metadata & reference build epoch for offline clock sanity guard
BUILD_EPOCH="$(date -u +%s)"
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo 'unknown')"
printf '%s\n' "$BUILD_EPOCH" > "$ROOTFS/etc/firefly-build-epoch"
cat > "$ROOTFS/etc/firefly-os-release" <<EOF
NAME="Firefly Mail OS"
VERSION="${OS_VERSION}"
GIT_COMMIT="${GIT_SHA}"
BUILD_EPOCH="${BUILD_EPOCH}"
BUILD_UTC="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
TARGET_HARDWARE="ThinkPad X61s (x86_64 Legacy BIOS / GMA X3100)"
EOF

# Overlay system & desktop configs from os/rootfs/ without corrupting root ownership
# or existing Debian system directory permissions (e.g. /, /etc, /etc/sudoers.d, /etc/polkit-1).
(
  umask 0022
  tar -C "$SCRIPT_DIR/rootfs" -cf - . \
    | tar -C "$ROOTFS" --no-same-owner --no-same-permissions --no-overwrite-dir -xf -
)

# Rebuild fontconfig cache (includes WenQuanYi Micro Hei, Noto Color Emoji, Symbola)
chroot "$ROOTFS" fc-cache -f

# Install & precompile rime-ice (雾凇拼音) modern offline dictionary inside chroot
echo "=== [4a] Installing and precompiling rime-ice (雾凇拼音) for fcitx5-rime ==="
if [ -z "$RIME_ICE_DIR" ]; then
  if command -v git >/dev/null 2>&1; then
    RIME_ICE_DIR="$WORK_DIR/rime-ice"
    git clone --depth 1 https://github.com/iDvel/rime-ice.git "$RIME_ICE_DIR"
  else
    echo "ERROR: --rime-ice-dir not specified and git is unavailable to clone rime-ice." >&2
    exit 1
  fi
fi
if [ ! -f "$RIME_ICE_DIR/rime_ice.schema.yaml" ]; then
  echo "ERROR: Invalid rime-ice directory (missing rime_ice.schema.yaml): $RIME_ICE_DIR" >&2
  exit 1
fi

mkdir -p "$ROOTFS/usr/share/rime-data" "$ROOTFS/usr/share/firefly/rime-seed/build"
for item in "$RIME_ICE_DIR"/*; do
  [ -e "$item" ] || continue
  base="$(basename "$item")"
  case "$base" in
    .git|.github|others|README*|LICENSE*|*.md) continue ;;
    *) cp -r --no-preserve=ownership "$item" "$ROOTFS/usr/share/rime-data/" ;;
  esac
done
chown -R root:root "$ROOTFS/usr/share/rime-data" "$ROOTFS/usr/share/firefly"

chroot "$ROOTFS" rime_deployer --build \
  /usr/share/firefly/rime-seed \
  /usr/share/rime-data \
  /usr/share/firefly/rime-seed/build

if [ ! -s "$ROOTFS/usr/share/firefly/rime-seed/build/rime_ice.table.bin" ] || \
   [ ! -s "$ROOTFS/usr/share/firefly/rime-seed/build/rime_ice.prism.bin" ]; then
  echo "ERROR: rime-ice precompilation failed (missing table.bin or prism.bin)!" >&2
  ls -la "$ROOTFS/usr/share/firefly/rime-seed/build" >&2
  exit 1
fi

# Auto-select an installed fcitx5-material-color theme for classicui.conf
PICKED_THEME=""
for cand in Material-Color-Blue Material-Color-DeepPurple Material-Color-Black Material-Color-Indigo; do
  if [ -d "$ROOTFS/usr/share/fcitx5/themes/$cand" ]; then
    PICKED_THEME="$cand"
    break
  fi
done
if [ -z "$PICKED_THEME" ]; then
  FIRST_MAT="$(find "$ROOTFS/usr/share/fcitx5/themes" -maxdepth 1 -mindepth 1 -type d -name 'Material-Color*' 2>/dev/null | sort | head -n1 || true)"
  [ -n "$FIRST_MAT" ] && PICKED_THEME="$(basename "$FIRST_MAT")"
fi
if [ -n "$PICKED_THEME" ]; then
  sed -i "s|^Theme=.*|Theme=${PICKED_THEME}|" "$ROOTFS/etc/skel/.config/fcitx5/conf/classicui.conf"
  echo "Selected fcitx5 theme: $PICKED_THEME"
fi

# Install compiled Firefly Mail desktop binary & icons
install -m 0755 "$BINARY_PATH" "$ROOTFS/usr/local/bin/firefly-desktop"
mkdir -p \
  "$ROOTFS/usr/share/icons/hicolor/128x128/apps" \
  "$ROOTFS/usr/share/icons/hicolor/32x32/apps"
if [ -f "$REPO_ROOT/desktop/src-tauri/icons/128x128.png" ]; then
  install -m 0644 "$REPO_ROOT/desktop/src-tauri/icons/128x128.png" \
    "$ROOTFS/usr/share/icons/hicolor/128x128/apps/firefly-mail.png"
fi
if [ -f "$REPO_ROOT/desktop/src-tauri/icons/32x32.png" ]; then
  install -m 0644 "$REPO_ROOT/desktop/src-tauri/icons/32x32.png" \
    "$ROOTFS/usr/share/icons/hicolor/32x32/apps/firefly-mail.png"
fi

# Enforce strict executable & sudoers permissions
chmod 0755 \
  "$ROOTFS/usr/local/libexec/firefly-early-storage" \
  "$ROOTFS/usr/local/libexec/firefly-airgap" \
  "$ROOTFS/usr/local/libexec/firefly-clock-save" \
  "$ROOTFS/usr/local/libexec/firefly-set-clock" \
  "$ROOTFS/usr/local/libexec/firefly-power" \
  "$ROOTFS/usr/local/libexec/firefly-smoketest" \
  "$ROOTFS/usr/local/bin/firefly-launch" \
  "$ROOTFS/usr/local/bin/firefly-clock-dialog" \
  "$ROOTFS/usr/local/bin/firefly-eject-usb" \
  "$ROOTFS/usr/local/bin/firefly-power-menu" \
  "$ROOTFS/usr/local/bin/firefly-xsession" \
  "$ROOTFS/etc/skel/.xinitrc" \
  "$ROOTFS/etc/skel/.config/openbox/autostart"

chown root:root \
  "$ROOTFS" \
  "$ROOTFS/etc" \
  "$ROOTFS/etc/sudoers.d" \
  "$ROOTFS/etc/sudoers.d/firefly-helpers" \
  "$ROOTFS/usr/local/libexec/firefly-power" \
  "$ROOTFS/usr/local/libexec/firefly-set-clock"
chmod 0750 "$ROOTFS/etc/sudoers.d"
chmod 0440 "$ROOTFS/etc/sudoers.d/firefly-helpers"
chroot "$ROOTFS" visudo -c

# Verify firefly-desktop has zero missing shared library dependencies inside Debian 12 rootfs!
echo "=== [4b] Verifying dynamic library linkage of firefly-desktop inside rootfs ==="
LDD_OUT="$(chroot "$ROOTFS" ldd /usr/local/bin/firefly-desktop)"
echo "$LDD_OUT"
if echo "$LDD_OUT" | grep -q 'not found'; then
  echo "ERROR: firefly-desktop has missing shared libraries in Debian 12 rootfs!" >&2
  exit 1
fi

# Create unprivileged user `firefly` (UID 1000, NO sudo group, locked password, autologin tty1)
chroot "$ROOTFS" /bin/bash -euo pipefail -c '
  useradd -m -u 1000 -s /bin/bash -c "Firefly Mail User" firefly
  for grp in audio video plugdev input render; do
    if getent group "$grp" >/dev/null 2>&1; then
      usermod -aG "$grp" firefly
    fi
  done
  passwd -l firefly
  passwd -l root
  mkdir -p /home/firefly/Desktop /home/firefly/.local/share/org.fireflymail.desktop /home/firefly/.local/share/fcitx5
  cp -a /etc/skel/. /home/firefly/
  cp /usr/local/share/applications/firefly-mail.desktop /home/firefly/Desktop/
  cp /usr/local/share/applications/firefly-eject.desktop /home/firefly/Desktop/
  cp /usr/local/share/applications/firefly-clock.desktop /home/firefly/Desktop/
  chmod 0755 /home/firefly/Desktop/*.desktop
  chown -R firefly:firefly /home/firefly
  gtk-update-icon-cache -f /usr/share/icons/hicolor 2>/dev/null || true
'

# Enable Firefly OS services & mask unnecessary network daemons (pure air-gap)
chroot "$ROOTFS" /bin/bash -euo pipefail -c '
  systemctl enable firefly-early-storage.service
  systemctl enable firefly-airgap.service
  systemctl enable firefly-clock-save.service
  systemctl enable firefly-smoketest.service
  # Enable PipeWire + WirePlumber user services globally for desktop audio & mic
  systemctl --global enable pipewire.socket pipewire-pulse.socket wireplumber.service 2>/dev/null || true
  for svc in systemd-networkd.service systemd-networkd.socket systemd-resolved.service networking.service; do
    systemctl mask "$svc" 2>/dev/null || true
  done
  # Ensure default target is multi-user (tty1 autologin launches X11 cleanly)
  systemctl set-default multi-user.target
'

echo "=== [5/7] Generating initramfs & extracting kernel/initrd ==="
cat >> "$ROOTFS/etc/initramfs-tools/modules" <<'EOF'
ext4
squashfs
overlay
loop
ahci
ata_piix
sd_mod
virtio_blk
virtio_pci
EOF

chroot "$ROOTFS" update-initramfs -u -k all

VMLINUZ="$(find "$ROOTFS/boot" -maxdepth 1 -name 'vmlinuz-*' | sort -V | tail -n1)"
INITRD="$(find "$ROOTFS/boot" -maxdepth 1 -name 'initrd.img-*' | sort -V | tail -n1)"
if [ -z "$VMLINUZ" ] || [ -z "$INITRD" ]; then
  echo "ERROR: Could not locate kernel/initrd inside $ROOTFS/boot" >&2
  exit 1
fi
cp "$VMLINUZ" "$PAYLOAD_DIR/vmlinuz"
cp "$INITRD" "$PAYLOAD_DIR/initrd.img"

echo "=== [6/7] Stripping build caches & packing zstd SquashFS ==="
rm -f "$ROOTFS/usr/sbin/policy-rc.d"
rm -f "$ROOTFS/etc/resolv.conf"
touch "$ROOTFS/etc/resolv.conf"

chroot "$ROOTFS" apt-get clean
rm -rf \
  "$ROOTFS/var/lib/apt/lists/"* \
  "$ROOTFS/var/cache/apt/"* \
  "$ROOTFS/usr/share/doc/"* \
  "$ROOTFS/usr/share/man/"* \
  "$ROOTFS/usr/share/info/"* \
  "$ROOTFS/boot/vmlinuz-"* \
  "$ROOTFS/boot/initrd.img-"* \
  "$ROOTFS/boot/System.map-"* \
  "$ROOTFS/boot/config-"* \
  "$ROOTFS/tmp/"* \
  "$ROOTFS/var/tmp/"*
truncate -s 0 "$ROOTFS/etc/machine-id"

# Unmount virtual filesystems cleanly before mksquashfs
for m in dev/pts dev proc sys run; do
  if mountpoint -q "$ROOTFS/$m"; then
    umount "$ROOTFS/$m"
  fi
done

# zstd level 15: fast decompression on ThinkPad X61s Core 2 Duo + compact footprint
mksquashfs "$ROOTFS" "$PAYLOAD_DIR/filesystem.squashfs" \
  -comp zstd -Xcompression-level 15 -b 1M \
  -noappend

echo "=== [7/7] Assembling self-contained firefly-os-installer package ==="
install -m 0755 "$SCRIPT_DIR/installer/install.sh" "$INSTALLER_STAGE/install.sh"
install -m 0755 "$SCRIPT_DIR/installer/uninstall.sh" "$INSTALLER_STAGE/uninstall.sh"
install -m 0644 "$SCRIPT_DIR/installer/42_firefly.tmpl" "$INSTALLER_STAGE/templates/42_firefly.tmpl"
cp "$ROOTFS/etc/firefly-os-release" "$PAYLOAD_DIR/os-release"

(
  cd "$PAYLOAD_DIR"
  sha256sum vmlinuz initrd.img filesystem.squashfs os-release > SHA256SUMS
)

TARBALL="$OUTPUT_DIR/firefly-os-installer.tar.gz"
tar -C "$WORK_DIR" -czf "$TARBALL" firefly-os-installer

(
  cd "$OUTPUT_DIR"
  sha256sum "$(basename "$TARBALL")" > SHA256SUMS
)

echo "=== Build Complete ==="
ls -lh "$PAYLOAD_DIR" "$TARBALL"
