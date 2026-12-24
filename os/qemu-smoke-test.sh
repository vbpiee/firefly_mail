#!/usr/bin/env bash
set -euo pipefail

# End-to-end QEMU Smoke Test simulating ThinkPad X61s Legacy BIOS + MBR + ext4 + swap.
# Verifies:
#   1. install.sh deploys cleanly on a mock Manjaro root & unlocks GRUB_TIMEOUT_STYLE=menu
#   2. Generated GRUB config passes grub-script-check and boots Firefly Mail OS via MBR BIOS
#   3. Boot 1 (Clean Manjaro shutdown): overlayfs, /run/live 0700 isolation (Manjaro / stays 0755),
#      zram pri=100, disk swap pri=10 (UUID unchanged), persistence across reboot, air-gap,
#      least-privilege sudo, firefly-desktop zero missing shared libraries, clock save
#   4. Boot 2 (Simulated Manjaro hibernation S1SUSPEND on swap): blocks rw mount and swapon,
#      keeps /run/live/medium read-only and leaves hibernation signature untouched.
#
# Usage:
#   sudo bash os/qemu-smoke-test.sh --tarball out/firefly-os-installer.tar.gz [--timeout 240]

TARBALL=""
BOOT_TIMEOUT=240

while [ "$#" -gt 0 ]; do
  case "$1" in
    --tarball) TARBALL="$2"; shift 2 ;;
    --timeout) BOOT_TIMEOUT="$2"; shift 2 ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
done

[ "$(id -u)" -eq 0 ] || { echo "ERROR: qemu-smoke-test.sh must run as root." >&2; exit 1; }
[ -n "$TARBALL" ] && [ -f "$TARBALL" ] || { echo "ERROR: --tarball not found: $TARBALL" >&2; exit 1; }

for tool in qemu-system-x86_64 parted losetup mkfs.ext4 mkswap blkid grub-install grub-script-check tar timeout; do
  command -v "$tool" >/dev/null 2>&1 || { echo "ERROR: missing required tool '$tool'" >&2; exit 1; }
done

WORK_DIR="$(mktemp -d /tmp/firefly-qemu-smoke.XXXXXX)"
DISK_IMG="$WORK_DIR/x61s-sim.img"
MNT="$WORK_DIR/mnt"
EXTRACT="$WORK_DIR/extract"
LOOP_DEV=""

cleanup() {
  set +e
  if mountpoint -q "$MNT" 2>/dev/null; then
    umount -lf "$MNT" 2>/dev/null || true
  fi
  if [ -n "$LOOP_DEV" ]; then
    losetup -d "$LOOP_DEV" 2>/dev/null || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

mkdir -p "$MNT" "$EXTRACT"

echo "=== [Smoke 1/5] Creating simulated X61s disk (3.2 GiB MBR: ext4 p1 + swap p2) ==="
truncate -s 3200M "$DISK_IMG"
parted -s "$DISK_IMG" \
  mklabel msdos \
  mkpart primary ext4 1MiB 2950MiB \
  set 1 boot on \
  mkpart primary linux-swap 2950MiB 3199MiB

LOOP_DEV="$(losetup --find --show --partscan "$DISK_IMG")"
udevadm settle 2>/dev/null || sleep 1

mkfs.ext4 -q -L MANJARO_MOCK "${LOOP_DEV}p1"
mkswap -L SWAP_MOCK "${LOOP_DEV}p2" >/dev/null

ROOT_UUID="$(blkid -o value -s UUID "${LOOP_DEV}p1")"
SWAP_UUID="$(blkid -o value -s UUID "${LOOP_DEV}p2")"
echo "Mock Disk UUIDs: ROOT=$ROOT_UUID SWAP=$SWAP_UUID"

mount "${LOOP_DEV}p1" "$MNT"
chmod 0755 "$MNT"

# Populate mock Manjaro /etc/default/grub (exact X61s flags) & install Legacy BIOS MBR GRUB
mkdir -p "$MNT/boot/grub" "$MNT/etc/default" "$MNT/etc/grub.d"
cat > "$MNT/etc/default/grub" <<EOF
GRUB_DEFAULT=saved
GRUB_TIMEOUT=10
GRUB_TIMEOUT_STYLE=hidden
GRUB_DISTRIBUTOR="Manjaro"
GRUB_CMDLINE_LINUX_DEFAULT="quiet resume=UUID=${SWAP_UUID}"
GRUB_SAVEDEFAULT=true
GRUB_PRELOAD_MODULES="part_gpt part_msdos"
EOF

grub-install \
  --target=i386-pc \
  --boot-directory="$MNT/boot" \
  --modules="part_msdos ext2 search_fs_uuid normal linux serial terminal" \
  "$LOOP_DEV"

echo "=== [Smoke 2/5] Running real install.sh against mock Manjaro sysroot ==="
tar -xzf "$TARBALL" -C "$EXTRACT"
bash "$EXTRACT/firefly-os-installer/install.sh" \
  --non-interactive \
  --sysroot "$MNT" \
  --root-uuid "$ROOT_UUID" \
  --swap-uuid "$SWAP_UUID" \
  --skip-grub-update

# Verify install.sh modified GRUB_TIMEOUT_STYLE=menu and backed up original
grep -q '^GRUB_TIMEOUT_STYLE=menu$' "$MNT/etc/default/grub" || {
  echo "FAIL: install.sh did not set GRUB_TIMEOUT_STYLE=menu" >&2; exit 1
}
grep -q '^GRUB_TIMEOUT_STYLE=hidden$' "$MNT/etc/default/grub.firefly.bak" || {
  echo "FAIL: install.sh did not preserve original /etc/default/grub backup" >&2; exit 1
}

# Build real grub.cfg from our generated 42_firefly script + mock Manjaro entry
cat > "$MNT/boot/grub/grub.cfg" <<'EOF'
serial --unit=0 --speed=115200
terminal_input serial console
terminal_output serial console
set timeout=1
set default=1

menuentry 'Manjaro Linux (Mock)' {
  echo 'Mock Manjaro entry'
}
EOF

# Append exact generated 42_firefly entries and verify unmodified syntax first
sh "$MNT/etc/grub.d/42_firefly" >> "$MNT/boot/grub/grub.cfg"
grub-script-check "$MNT/boot/grub/grub.cfg"
echo "Verified unmodified 42_firefly GRUB syntax via grub-script-check."

# Inject serial console + smoketest flag on the Firefly entry for headless CI observation
sed -i 's|quiet firefly\.data_uuid=|console=ttyS0,115200 firefly.smoketest=1 firefly.data_uuid=|g' \
  "$MNT/boot/grub/grub.cfg"
grub-script-check "$MNT/boot/grub/grub.cfg"

sync
umount "$MNT"
losetup -d "$LOOP_DEV"
LOOP_DEV=""

# Determine QEMU acceleration flags (KVM if available, else TCG)
QEMU_ACCEL=(-cpu max)
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
  QEMU_ACCEL=(-enable-kvm -cpu host)
  echo "QEMU acceleration: KVM enabled"
else
  echo "QEMU acceleration: TCG software emulation (no /dev/kvm)"
fi

run_qemu_boot() {
  local log_file="$1"
  set +e
  timeout --foreground "$BOOT_TIMEOUT" \
    qemu-system-x86_64 \
    "${QEMU_ACCEL[@]}" \
    -m 1900 \
    -smp 2 \
    -nographic \
    -serial stdio \
    -monitor none \
    -no-reboot \
    -drive "file=${DISK_IMG},format=raw,if=ide" \
    > "$log_file" 2>&1
  local rc=$?
  set -e
  if [ "$rc" -eq 124 ]; then
    echo "ERROR: QEMU timed out after ${BOOT_TIMEOUT}s! Tail of log:" >&2
    tail -n 80 "$log_file" >&2
    exit 1
  fi
}

assert_pass() {
  local log_file="$1"
  local marker="$2"
  if ! grep -q "SMOKE_PASS:${marker}" "$log_file"; then
    echo "FAIL: Missing expected marker SMOKE_PASS:${marker}" >&2
    tail -n 100 "$log_file" >&2
    exit 1
  fi
}

assert_no_fail() {
  local log_file="$1"
  if grep -q "SMOKE_FAIL:" "$log_file"; then
    echo "FAIL: Detected SMOKE_FAIL in guest output:" >&2
    grep "SMOKE_FAIL:" "$log_file" >&2
    tail -n 80 "$log_file" >&2
    exit 1
  fi
}

echo "=== [Smoke 3/5] QEMU Boot 1: Normal Dual-Boot Verification ==="
BOOT1_LOG="$WORK_DIR/boot1.log"
run_qemu_boot "$BOOT1_LOG"
grep -E 'SMOKE_(PASS|FAIL):|=== FIREFLY OS' "$BOOT1_LOG" || true

assert_no_fail "$BOOT1_LOG"
for m in \
  ROOT_SQUASHFS_OVERLAY \
  MEDIUM_LOCKED_0700 \
  AIRGAP_NO_UP_NICS \
  ZRAM_PRI_100 \
  BINARY_LDD_OK \
  TOOLS_PRESENT \
  FONTS_EMOJI_SYMBOL_OK \
  PIPEWIRE_WIREPLUMBER_READY \
  SYSTEM_ROOT_OWNERSHIP \
  LEAST_PRIVILEGE_SUDO \
  SUDO_POWER_HELPER_OK \
  DISK_SWAP_PRI_10 \
  DATA_PERSIST_WRITABLE \
  MANJARO_ISOLATED \
  CLOCK_SAVE_OK \
  RIME_ICE_PREBUILT; do
  assert_pass "$BOOT1_LOG" "$m"
done

echo "=== [Smoke 4/5] Verifying host ext4 persistence, Manjaro / mode (0755) & swap UUID ==="
LOOP_DEV="$(losetup --find --show --partscan "$DISK_IMG")"
udevadm settle 2>/dev/null || sleep 1

SWAP_UUID_AFTER="$(blkid -o value -s UUID "${LOOP_DEV}p2")"
if [ "$SWAP_UUID_AFTER" != "$SWAP_UUID" ]; then
  echo "FAIL: Swap UUID changed! before=$SWAP_UUID after=$SWAP_UUID_AFTER" >&2
  exit 1
fi

mount -o ro "${LOOP_DEV}p1" "$MNT"
ROOT_PERM="$(stat -c '%a' "$MNT")"
if [ "$ROOT_PERM" != "755" ]; then
  echo "FAIL: Host Manjaro root inode permissions were altered! expected=755 got=$ROOT_PERM" >&2
  exit 1
fi
if [ "$(cat "$MNT/firefly/data/.smoke_sentinel" 2>/dev/null || true)" != "smoke_ok" ]; then
  echo "FAIL: Persistent data sentinel did not survive reboot!" >&2
  exit 1
fi
if [ ! -s "$MNT/firefly/state/clock.epoch" ]; then
  echo "FAIL: Persistent clock.epoch did not survive reboot!" >&2
  exit 1
fi
echo "Host disk verified: Manjaro / perm=$ROOT_PERM, sentinel persisted, clock.epoch=$(cat "$MNT/firefly/state/clock.epoch"), swap UUID preserved."
umount "$MNT"

echo "=== [Smoke 5/5] QEMU Boot 2: Simulated Manjaro Hibernation (S1SUSPEND) Safety Guard ==="
# Write Linux swap hibernation signature at x86_64 PAGE_SIZE - 10 (offset 4086)
printf 'S1SUSPEND\0' | dd of="${LOOP_DEV}p2" bs=1 seek=4086 count=10 conv=notrunc status=none
sync
losetup -d "$LOOP_DEV"
LOOP_DEV=""

BOOT2_LOG="$WORK_DIR/boot2.log"
run_qemu_boot "$BOOT2_LOG"
grep -E 'SMOKE_(PASS|FAIL):|=== FIREFLY OS' "$BOOT2_LOG" || true

assert_no_fail "$BOOT2_LOG"
for m in \
  ROOT_SQUASHFS_OVERLAY \
  MEDIUM_LOCKED_0700 \
  ZRAM_PRI_100 \
  HIBERNATION_MEDIUM_RO \
  HIBERNATION_NO_DISK_SWAP \
  HIBERNATION_BLOCKED; do
  assert_pass "$BOOT2_LOG" "$m"
done

# Verify S1SUSPEND signature was completely untouched!
LOOP_DEV="$(losetup --find --show --partscan "$DISK_IMG")"
udevadm settle 2>/dev/null || sleep 1
MAGIC_AFTER="$(dd if="${LOOP_DEV}p2" bs=1 skip=4086 count=9 status=none | tr -cd 'A-Z0-9')"
if [ "$MAGIC_AFTER" != "S1SUSPEND" ]; then
  echo "FAIL: Hibernation signature on p2 was altered! got='$MAGIC_AFTER'" >&2
  exit 1
fi
losetup -d "$LOOP_DEV"
LOOP_DEV=""

echo "============================================================"
echo "✅ ALL QEMU SMOKE TESTS PASSED (Boot 1 Normal + Boot 2 Hibernation Guard)"
echo "============================================================"
