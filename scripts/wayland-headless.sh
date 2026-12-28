#!/bin/bash
# 화면 없는 Wayland(sway)에서 명령 하나를 돌린다 — xvfb-run 의 Wayland 판. 우분투의 기본 화면은 Wayland 인데 X11 만 보던
# 2026-12-29 까지, 복사한 그림 파일이 Pdfvisor 에 Wayland 에서만 안 붙는 것을 아무도 몰랐다.
#
#   scripts/wayland-headless.sh <명령> [인자...]      (sway 가 있어야 한다. Xwayland 는 켜지 않는다)
set -euo pipefail
export XDG_RUNTIME_DIR="$(mktemp -d)" # 소켓을 둘 폴더. 700 으로 만들어진다
export XDG_SESSION_TYPE=wayland WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
unset DISPLAY WAYLAND_DISPLAY
printf 'output HEADLESS-1 resolution 1600x1000\ndefault_border none\nxwayland disable\n' > "$XDG_RUNTIME_DIR/sway.conf"
sway -c "$XDG_RUNTIME_DIR/sway.conf" > "$XDG_RUNTIME_DIR/sway.log" 2>&1 &
SWAY=$!
trap 'kill $SWAY 2>/dev/null || true; wait $SWAY 2>/dev/null || true; rm -rf "${XDG_RUNTIME_DIR:?}"' EXIT
for _ in $(seq 40); do
  SOCKET="$(cd "$XDG_RUNTIME_DIR" && compgen -G 'wayland-[0-9]' | head -1 || true)"
  if [ -n "$SOCKET" ]; then
    code=0
    WAYLAND_DISPLAY="$SOCKET" "$@" || code=$?
    [ "$code" = 0 ] || tail -20 "$XDG_RUNTIME_DIR/sway.log" >&2
    exit "$code"
  fi
  sleep 0.5
done
cat "$XDG_RUNTIME_DIR/sway.log" >&2
echo "sway did not start" >&2
exit 1
