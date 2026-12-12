# Fedora side of packaging/arch/tridi.install; the MIME and desktop
# databases are updated by Fedora's own file triggers.
# old thumbnails of our formats never get redrawn on their own
for d in /home/*/.cache/thumbnails /root/.cache/thumbnails; do
  [ -d "$d" ] && tridi clear-thumbnails "$d" >/dev/null || true
done
# $1 is 1 on a first install, 2 and up on an upgrade
[ "$1" = 1 ] && cat <<'MSG'
==> tridi: turn on thumbnails and the default app, once per user:
      tridi theme auto     (or light, or dark, for the viewer)
    File managers skip big files (Nautilus over 50 MB); to raise the limit:
      https://github.com/rccnroll/tridi#file-managers
MSG
exit 0
