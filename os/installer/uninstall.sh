#!/usr/bin/env bash
set -euo pipefail

# Firefly Mail OS Clean Uninstaller
# Removes /etc/grub.d/42_firefly, restores /etc/default/grub backup, regenerates
# and validates grub.cfg, and preserves /firefly/data by default.

PURGE_DATA="0"
KEEP_DATA="0"
NON_INTERACTIVE="0"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --purge-data) PURGE_DATA="1"; shift ;;
    --keep-data) KEEP_DATA="1"; shift ;;
    --non-interactive) NON_INTERACTIVE="1"; shift ;;
    -h|--help)
      echo "用法: sudo bash /firefly/uninstall.sh [--keep-data | --purge-data] [--non-interactive]"
      exit 0
      ;;
    *) echo "未知参数: $1" >&2; exit 2 ;;
  esac
done

[ "$(id -u)" -eq 0 ] || { echo "❌ 请使用 sudo 运行卸载脚本。" >&2; exit 1; }

echo "=== 开始卸载 Firefly Mail OS ==="

# 1. Remove dedicated GRUB entry
if [ -f /etc/grub.d/42_firefly ]; then
  rm -f /etc/grub.d/42_firefly
  echo "▸ 已删除 /etc/grub.d/42_firefly"
fi

# 2. Restore original /etc/default/grub if backup exists
if [ -f /etc/default/grub.firefly.bak ]; then
  cp -a /etc/default/grub.firefly.bak /etc/default/grub
  rm -f /etc/default/grub.firefly.bak
  echo "▸ 已还原原版 /etc/default/grub"
fi

# 3. Safely regenerate & validate GRUB config
if command -v grub-mkconfig >/dev/null 2>&1 && command -v grub-script-check >/dev/null 2>&1; then
  GRUB_CFG="/boot/grub/grub.cfg"
  GRUB_CFG_NEW="${GRUB_CFG}.uninstall.new"
  if grub-mkconfig -o "$GRUB_CFG_NEW" && grub-script-check "$GRUB_CFG_NEW"; then
    mv -f "$GRUB_CFG_NEW" "$GRUB_CFG"
    rm -f /boot/grub/grub.cfg.firefly.bak
    echo "▸ 已安全重建并校验 /boot/grub/grub.cfg"
  else
    rm -f "$GRUB_CFG_NEW"
    echo "⚠️ 自动重建 grub.cfg 失败，请手动检查后运行 sudo update-grub。" >&2
  fi
fi

# 4. Remove OS payload (keep /firefly/data by default!)
rm -rf /firefly/os /firefly/os.prev /firefly/.staging /firefly/state

if [ "$PURGE_DATA" = "0" ] && [ "$KEEP_DATA" = "0" ] && [ "$NON_INTERACTIVE" != "1" ]; then
  if [ -d /firefly/data ] && [ -n "$(ls -A /firefly/data 2>/dev/null || true)" ]; then
    read -r -p "是否同时删除邮箱数据目录 /firefly/data（含 firefly.sqlite）？[y/N] " DEL_DATA
    case "$DEL_DATA" in
      y|Y|yes|YES) PURGE_DATA="1" ;;
      *) PURGE_DATA="0" ;;
    esac
  fi
fi

if [ "$PURGE_DATA" = "1" ]; then
  rm -rf /firefly
  echo "▸ 已彻底删除 /firefly（含邮箱数据）"
else
  rm -f /firefly/uninstall.sh
  echo "▸ 已保留邮箱数据备份目录：/firefly/data/"
fi

sync
echo "✅ Firefly Mail OS 卸载完成，Manjaro 引导已恢复原状。"
