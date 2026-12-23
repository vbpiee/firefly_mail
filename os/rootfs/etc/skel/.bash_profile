# Auto-start lightweight X11 Openbox session on tty1 (skipped during CI headless smoke test)
if [ -z "${DISPLAY:-}" ] && [ "$(tty 2>/dev/null || true)" = "/dev/tty1" ]; then
  if ! grep -qw 'firefly.smoketest=1' /proc/cmdline 2>/dev/null; then
    exec startx -- -nolisten tcp >/tmp/firefly-xorg.log 2>&1
  fi
fi
