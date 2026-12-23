#!/usr/bin/env bash
set -euo pipefail

# Firefly Mail OS (X61s HDD Dual-Boot) Automatic Installer & Lossless Upgrader
# Option 1: Does NOT modify partition tables or touch Manjaro system files.
# Installs read-only OS payload to /firefly/os/ and preserves /firefly/data/.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PAYLOAD_SRC="$SCRIPT_DIR/payload"
TMPL_SRC="$SCRIPT_DIR/templates/42_firefly.tmpl"
UNINSTALL_SRC="$SCRIPT_DIR/uninstall.sh"

SYSROOT="/"
ROOT_UUID_OVERRIDE=""
SWAP_UUID_OVERRIDE=""
DISABLE_DISK_SWAP="0"
NON_INTERACTIVE="0"
SKIP_GRUB_UPDATE="0"

usage() {
  cat <<'EOF'
用法: sudo bash install.sh [选项]

选项:
  --no-swap           不复用原系统硬盘 Swap 分区（仅使用 zram 内存压缩交换）
  --non-interactive   跳过交互确认（静默自动执行）
  --sysroot <dir>     指定目标根目录（默认 /，仅供 CI/QEMU 自动化测试使用）
  --root-uuid <uuid>  指定根分区 UUID（配合 --sysroot 使用）
  --swap-uuid <uuid>  指定 Swap 分区 UUID（配合 --sysroot 使用）
  --skip-grub-update  仅部署文件与 42_firefly，不执行 grub-mkconfig（配合 --sysroot 使用）
  -h, --help          显示此帮助
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --no-swap) DISABLE_DISK_SWAP="1"; shift ;;
    --non-interactive) NON_INTERACTIVE="1"; shift ;;
    --sysroot) SYSROOT="${2%/}"; [ -z "$SYSROOT" ] && SYSROOT="/"; shift 2 ;;
    --root-uuid) ROOT_UUID_OVERRIDE="$2"; shift 2 ;;
    --swap-uuid) SWAP_UUID_OVERRIDE="$2"; shift 2 ;;
    --skip-grub-update) SKIP_GRUB_UPDATE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "未知参数: $1" >&2; usage; exit 2 ;;
  esac
done

prefix_path() {
  if [ "$SYSROOT" = "/" ]; then
    printf '%s' "$1"
  else
    printf '%s%s' "$SYSROOT" "$1"
  fi
}

die() {
  echo "❌ 错误: $*" >&2
  exit 1
}

info() {
  echo "▸ $*"
}

echo "============================================================"
echo "  Firefly Mail OS · 硬盘双系统自动安装 / 无损升级程序"
echo "  (不动分区表 · 不改 Manjaro 系统文件 · 保留原有邮箱数据)"
echo "============================================================"

# 1. Pre-flight read-only checks
[ "$(id -u)" -eq 0 ] || die "请使用 sudo 运行安装脚本：sudo bash install.sh"
[ "$(uname -m)" = "x86_64" ] || die "仅支持 x86_64 架构主机（当前：$(uname -m)）"

for req in "$PAYLOAD_SRC/vmlinuz" "$PAYLOAD_SRC/initrd.img" "$PAYLOAD_SRC/filesystem.squashfs" "$PAYLOAD_SRC/SHA256SUMS" "$TMPL_SRC" "$UNINSTALL_SRC"; do
  [ -f "$req" ] || die "安装包不完整，缺少文件：$req"
done

for tool in sha256sum awk sed cp mv sync; do
  command -v "$tool" >/dev/null 2>&1 || die "缺少必需命令：$tool"
done

if [ "$SKIP_GRUB_UPDATE" != "1" ]; then
  command -v grub-mkconfig >/dev/null 2>&1 || die "未找到 grub-mkconfig，无法更新 GRUB 菜单"
  command -v grub-script-check >/dev/null 2>&1 || die "未找到 grub-script-check，无法校验 GRUB 语法"
fi

info "[1/6] 校验安装包完整性 (SHA256)..."
(
  cd "$PAYLOAD_SRC"
  sha256sum -c SHA256SUMS
) || die "安装包 SHA256 校验失败！请重新从电脑拷贝安装包到 U 盘。"

# Check target filesystem & free space (>= 2048 MiB)
TARGET_MOUNT_CHECK="$SYSROOT"
[ -d "$TARGET_MOUNT_CHECK" ] || die "目标根目录不存在：$TARGET_MOUNT_CHECK"

AVAIL_KB="$(df -Pk "$TARGET_MOUNT_CHECK" | awk 'NR==2 {print $4}')"
AVAIL_MB="$((AVAIL_KB / 1024))"
if [ "$AVAIL_MB" -lt 2048 ]; then
  die "目标分区剩余空间不足（当前 ${AVAIL_MB} MiB，至少需要 2048 MiB 安全余量）。"
fi
info "目标路径 ${TARGET_MOUNT_CHECK} 剩余空间：${AVAIL_MB} MiB（满足 ≥ 2048 MiB 要求）"

if [ "$SYSROOT" = "/" ]; then
  ROOT_FSTYPE="$(findmnt -no FSTYPE / 2>/dev/null || true)"
  if [ "$ROOT_FSTYPE" != "ext4" ] && [ "$ROOT_FSTYPE" != "ext3" ] && [ "$ROOT_FSTYPE" != "ext2" ]; then
    die "根分区文件系统为 '${ROOT_FSTYPE:-unknown}'，当前方案仅支持 ext2/ext3/ext4 分区。"
  fi
fi

# 2. Detect ROOT_UUID and SWAP_UUID automatically (never hardcode /dev/sda1)
info "[2/6] 自动探测根分区与 Swap 分区 UUID..."
ROOT_UUID="$ROOT_UUID_OVERRIDE"
if [ -z "$ROOT_UUID" ]; then
  ROOT_UUID="$(findmnt -no UUID "$SYSROOT" 2>/dev/null || true)"
fi
if [ -z "$ROOT_UUID" ]; then
  ROOT_DEV="$(findmnt -no SOURCE "$SYSROOT" 2>/dev/null || true)"
  [ -n "$ROOT_DEV" ] && ROOT_UUID="$(blkid -o value -s UUID "$ROOT_DEV" 2>/dev/null || true)"
fi
[[ "$ROOT_UUID" =~ ^[0-9a-fA-F-]+$ ]] || die "无法获取合法的根分区 UUID（获取值：'${ROOT_UUID:-空}'）"

SWAP_UUID="$SWAP_UUID_OVERRIDE"
if [ -z "$SWAP_UUID" ] && [ "$SYSROOT" = "/" ]; then
  # Detect active disk swap partition (excluding zram)
  SWAP_DEV="$(awk 'NR>1 && $2=="partition" && $1 !~ /zram/ {print $1; exit}' /proc/swaps 2>/dev/null || true)"
  if [ -n "$SWAP_DEV" ]; then
    SWAP_UUID="$(blkid -o value -s UUID "$SWAP_DEV" 2>/dev/null || true)"
  fi
  # Fallback: check resume=UUID=... in /etc/default/grub
  if [ -z "$SWAP_UUID" ] && [ -r /etc/default/grub ]; then
    SWAP_UUID="$(grep -oE 'resume=UUID=[0-9a-fA-F-]+' /etc/default/grub | head -n1 | cut -d= -f3 || true)"
  fi
fi

if [ "$DISABLE_DISK_SWAP" = "1" ]; then
  SWAP_ARG="firefly.no_disk_swap=1"
  if [ -n "$SWAP_UUID" ] && [[ "$SWAP_UUID" =~ ^[0-9a-fA-F-]+$ ]]; then
    # Still pass swap_uuid so the hibernation guard explicitly inspects it!
    SWAP_ARG="firefly.swap_uuid=${SWAP_UUID} firefly.no_disk_swap=1"
  fi
elif [ -n "$SWAP_UUID" ] && [[ "$SWAP_UUID" =~ ^[0-9a-fA-F-]+$ ]]; then
  SWAP_ARG="firefly.swap_uuid=${SWAP_UUID}"
else
  SWAP_ARG="firefly.no_disk_swap=1"
fi

FIREFLY_DIR="$(prefix_path /firefly)"
IS_UPGRADE="0"
if [ -f "$FIREFLY_DIR/os/filesystem.squashfs" ]; then
  IS_UPGRADE="1"
fi

echo ""
echo "---------------- 部署摘要 ----------------"
echo "操作模式      : $( [ "$IS_UPGRADE" = "1" ] && echo '无损升级（保留已有 /firefly/data 邮箱数据库）' || echo '全新安装' )"
echo "根分区 UUID   : $ROOT_UUID"
echo "Swap 策略     : $( [ "$DISABLE_DISK_SWAP" = "1" ] && echo '仅 zram（不挂载硬盘 Swap，仍开启休眠防损检测）' || echo "zram(pri=100) + 复用原 Swap(${SWAP_UUID:-未检测到}, pri=10, 带休眠防损检测)" )"
echo "默认启动系统  : 保持原 Manjaro 默认（GRUB 菜单可见，按需手动选 Firefly）"
echo "镜像版本      : $(grep '^VERSION=' "$PAYLOAD_SRC/os-release" 2>/dev/null | cut -d= -f2 | tr -d '"' || echo 'unknown')"
echo "------------------------------------------"

if [ "$NON_INTERACTIVE" != "1" ]; then
  read -r -p "确认开始安装/升级？[y/N] " CONFIRM
  case "$CONFIRM" in
    y|Y|yes|YES) ;;
    *) echo "已取消安装，未修改任何文件。"; exit 0 ;;
  esac
fi

# 3. Atomic payload staging & verification on target disk
info "[3/6] 正在将系统镜像写入 ${FIREFLY_DIR}/.staging/ 并二次校验..."
mkdir -p "$FIREFLY_DIR/os" "$FIREFLY_DIR/data" "$FIREFLY_DIR/state" "$FIREFLY_DIR/.staging"
chmod 0755 "$FIREFLY_DIR" "$FIREFLY_DIR/os" "$FIREFLY_DIR/state"
chmod 0700 "$FIREFLY_DIR/data"

rm -rf "$FIREFLY_DIR/.staging/"*
cp -f \
  "$PAYLOAD_SRC/vmlinuz" \
  "$PAYLOAD_SRC/initrd.img" \
  "$PAYLOAD_SRC/filesystem.squashfs" \
  "$PAYLOAD_SRC/os-release" \
  "$PAYLOAD_SRC/SHA256SUMS" \
  "$FIREFLY_DIR/.staging/"

(
  cd "$FIREFLY_DIR/.staging"
  sha256sum -c SHA256SUMS >/dev/null
) || {
  rm -rf "$FIREFLY_DIR/.staging"
  die "写入硬盘后二次 SHA256 校验失败！已清理临时文件，原系统未受影响。"
}

# Preserve previous version for rollback if upgrading and disk has >= 1.5 GiB free
if [ "$IS_UPGRADE" = "1" ] && [ "$AVAIL_MB" -ge 1536 ]; then
  rm -rf "$FIREFLY_DIR/os.prev"
  mkdir -p "$FIREFLY_DIR/os.prev"
  cp -f "$FIREFLY_DIR/os/"* "$FIREFLY_DIR/os.prev/" 2>/dev/null || true
fi

mv -f "$FIREFLY_DIR/.staging/"* "$FIREFLY_DIR/os/"
rmdir "$FIREFLY_DIR/.staging" 2>/dev/null || true
install -m 0755 "$UNINSTALL_SRC" "$FIREFLY_DIR/uninstall.sh"
sync

# 4. Write dedicated GRUB entry script /etc/grub.d/42_firefly (untouched 40_custom)
info "[4/6] 生成独立 GRUB 启动脚本 /etc/grub.d/42_firefly..."
GRUB_D_DIR="$(prefix_path /etc/grub.d)"
mkdir -p "$GRUB_D_DIR"
GRUB_ENTRY_FILE="$GRUB_D_DIR/42_firefly"

sed \
  -e "s|__ROOT_UUID__|${ROOT_UUID}|g" \
  -e "s|__SWAP_ARG__|${SWAP_ARG}|g" \
  "$TMPL_SRC" > "${GRUB_ENTRY_FILE}.new"
chmod 0755 "${GRUB_ENTRY_FILE}.new"
mv -f "${GRUB_ENTRY_FILE}.new" "$GRUB_ENTRY_FILE"

# 5. Safely make GRUB menu visible (GRUB_TIMEOUT_STYLE=hidden -> menu)
info "[5/6] 检查并放开 GRUB 启动菜单显示..."
GRUB_DEFAULT_FILE="$(prefix_path /etc/default/grub)"
GRUB_DEFAULT_BAK="$(prefix_path /etc/default/grub.firefly.bak)"
FIRST_GRUB_EDIT="0"

if [ -f "$GRUB_DEFAULT_FILE" ]; then
  if [ ! -f "$GRUB_DEFAULT_BAK" ]; then
    cp -a "$GRUB_DEFAULT_FILE" "$GRUB_DEFAULT_BAK"
    FIRST_GRUB_EDIT="1"
  fi
  if grep -q '^GRUB_TIMEOUT_STYLE=' "$GRUB_DEFAULT_FILE"; then
    sed -i 's/^GRUB_TIMEOUT_STYLE=.*/GRUB_TIMEOUT_STYLE=menu/' "$GRUB_DEFAULT_FILE"
  else
    printf '\nGRUB_TIMEOUT_STYLE=menu\n' >> "$GRUB_DEFAULT_FILE"
  fi
fi

# 6. Brick-proof GRUB regeneration + syntax & Manjaro preservation check
if [ "$SKIP_GRUB_UPDATE" = "1" ]; then
  info "[6/6] 已跳过 grub-mkconfig（--skip-grub-update）。"
else
  info "[6/6] 重新生成 GRUB 配置并执行防变砖语法校验..."
  GRUB_CFG="$(prefix_path /boot/grub/grub.cfg)"
  GRUB_CFG_BAK="$(prefix_path /boot/grub/grub.cfg.firefly.bak)"
  GRUB_CFG_NEW="${GRUB_CFG}.firefly.new"

  HAD_MANJARO="0"
  if [ -f "$GRUB_CFG" ]; then
    [ -f "$GRUB_CFG_BAK" ] || cp -a "$GRUB_CFG" "$GRUB_CFG_BAK"
    if grep -qi 'Manjaro' "$GRUB_CFG"; then
      HAD_MANJARO="1"
    fi
  fi

  rollback_grub() {
    rm -f "$GRUB_CFG_NEW" "$GRUB_ENTRY_FILE"
    if [ "$FIRST_GRUB_EDIT" = "1" ] && [ -f "$GRUB_DEFAULT_BAK" ]; then
      cp -a "$GRUB_DEFAULT_BAK" "$GRUB_DEFAULT_FILE"
    fi
  }

  if ! grub-mkconfig -o "$GRUB_CFG_NEW"; then
    rollback_grub
    die "grub-mkconfig 执行失败！已自动回滚，原有 GRUB 配置未改动。"
  fi

  if ! grub-script-check "$GRUB_CFG_NEW"; then
    rollback_grub
    die "新生成的 grub.cfg 未通过 grub-script-check 语法校验！已自动回滚。"
  fi

  if ! grep -q 'Firefly Mail OS' "$GRUB_CFG_NEW"; then
    rollback_grub
    die "新生成的 grub.cfg 中未检测到 Firefly Mail OS 启动项！已自动回滚。"
  fi

  if [ "$HAD_MANJARO" = "1" ] && ! grep -qi 'Manjaro' "$GRUB_CFG_NEW"; then
    rollback_grub
    die "安全拦截：新生成的 grub.cfg 丢失了原 Manjaro 启动项！已自动回滚，原引导完好无损。"
  fi

  mv -f "$GRUB_CFG_NEW" "$GRUB_CFG"
  sync
fi

echo ""
echo "============================================================"
echo "✅ Firefly Mail OS 安装/升级成功！"
echo "============================================================"
echo "• 系统镜像位置  : ${FIREFLY_DIR}/os/"
echo "• 邮箱数据目录  : ${FIREFLY_DIR}/data/ （升级或重装均不覆盖）"
echo "• 一键卸载命令  : sudo bash /firefly/uninstall.sh"
echo ""
echo "⚠️ 重要使用提示："
echo "  1. 重启电脑后将看到 GRUB 启动菜单（默认仍进 Manjaro），按方向键选择"
echo "     「Firefly Mail OS (萤火之光独立系统)」即可进入。"
echo "  2. 如遇 X61s 老核显花屏，可在 GRUB 菜单选择第二项「兼容显示模式」，"
echo "     或在桌面右上角电源菜单内直接切换兼容显示模式重启客户端。"
echo "  3. 切换系统时请务必使用「正常关机/重启」，不要将 Manjaro 休眠到磁盘！"
echo "     （即使误操作休眠，Firefly 内置闸门也会自动拦截写盘以保护原系统。）"
echo "============================================================"
