# Fedora side of packaging/arch/tridi.install; the MIME and desktop
# databases are updated by Fedora's own file triggers.
# $1 is 1 on a first install, 2 and up on an upgrade
if [ "$1" = 1 ]; then tridi post-install; else tridi post-install --upgrade; fi
exit 0
