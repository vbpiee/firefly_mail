#!/usr/bin/env sh
export LANG=zh_CN.UTF-8
export LC_ALL=zh_CN.UTF-8
export GTK_IM_MODULE=fcitx
export QT_IM_MODULE=fcitx
export XMODIFIERS=@im=fcitx
export SDL_IM_MODULE=fcitx
export XDG_CURRENT_DESKTOP=Openbox

# Prefer systemd --user's dbus-user-session bus so Xorg, PipeWire, WirePlumber,
# fcitx5, and PCManFM all share one unified session bus.
USER_BUS="/run/user/$(id -u)/bus"
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -S "$USER_BUS" ]; then
  export DBUS_SESSION_BUS_ADDRESS="unix:path=${USER_BUS}"
fi

if [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
  exec openbox-session
elif command -v dbus-launch >/dev/null 2>&1; then
  exec dbus-launch --exit-with-session openbox-session
else
  exec openbox-session
fi
