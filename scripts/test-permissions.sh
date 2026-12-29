#!/usr/bin/env bash
# Exercise the packaged CLI in a disposable /etc and /dev. Only the two
# test commands below are on its PATH. No sudo, groups or hardware are used.
set -euo pipefail
repo=$(cd -- "$(dirname -- "$0")/.." && pwd)
cli=$(realpath -m -- "${1:-$repo/target/release/kbd53}")
[[ -x $cli && -x ${cli}d ]] || { echo "Run make release first" >&2; exit 1; }
exec bwrap --unshare-all --die-with-parent --new-session --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --proc /proc --dev /dev --dir /dev/input --dir /etc/udev/rules.d --tmpfs /tmp --chdir /tmp \
    --ro-bind "$cli" /kbd53 --ro-bind "${cli}d" /kbd53d \
    --ro-bind "$repo/packaging/udev/99-kbd53-uinput.rules" /expected \
    --setenv HOME /tmp --setenv LANG C.UTF-8 --setenv PATH /usr/bin:/bin \
    -- /bin/bash -euo pipefail <<'TEST'
rule=/etc/udev/rules.d/99-kbd53-uinput.rules
touch /dev/input/event0
chmod 000 /dev/input/event0
mkdir mock
cat >mock/id <<'ID'
#!/bin/bash
case "$*" in
    -un) echo tester ;;
    -Gn) echo users ;;
    "-Gn -- tester") if [[ -f /tmp/added ]]; then echo "users input"; else echo users; fi ;;
    *) exit 2 ;;
esac
ID
cat >mock/sudo <<'SUDO'
#!/bin/bash
set -eu
[[ $1 == -- ]]
shift
echo "$1" >>/tmp/requests
export PATH=/usr/bin:/bin
case "$*" in
    "modprobe uinput") touch /dev/uinput; chmod 000 /dev/uinput ;;
    "sh -c "*) exec "$@" ;;
    "udevadm control --reload"|"udevadm trigger "*) ;;
    "usermod -aG input tester") touch /tmp/added ;;
    *) exit 2 ;;
esac
SUDO
chmod 755 mock/*
configure() { PATH=/tmp/mock /kbd53 configure; }
configure >out
cmp /expected "$rule"
test "$(stat -c %a "$rule")" = 644
diff -u <(printf '%s\n' modprobe sh udevadm udevadm usermod) requests
grep -q '^After signing back in, open /kbd53-ui and click Start\.$' out
echo "PASS configure requests the module, installs the rule and requests group access"

: > requests
configure >out
diff -u <(printf '%s\n' udevadm udevadm) requests
grep -q '^After signing back in, open /kbd53-ui and click Start\.$' out
LANGUAGE=ru configure >out
grep -q '^После повторного входа откройте /kbd53-ui и нажмите «Запустить»\.$' out
LANGUAGE=de_CH.UTF-8 configure >out
grep -q '^Öffnen Sie nach der erneuten Anmeldung /kbd53-ui und klicken Sie auf „Starten“\.$' out
echo "PASS pending group change is not requested twice"

: > requests
chmod 666 /dev/uinput
chmod 644 /dev/input/event0
configure >out
test ! -s requests
grep -q '^Open /kbd53-ui and click Start\.$' out
echo "PASS ready device access asks to open kbd53 without relogin"

chmod 000 /dev/uinput /dev/input/event0

: > requests
echo custom > "$rule"
if LANGUAGE=ru configure 2>error; then exit 1; fi
grep -q 'другое правило' error
if LANGUAGE=en configure 2>error; then exit 1; fi
grep -q 'A different rule already exists' error
if LANGUAGE=de configure 2>error; then exit 1; fi
grep -q 'bereits eine andere Regel' error
test "$(cat "$rule")" = custom
test ! -s requests
echo "PASS configure leaves a different udev rule intact"
TEST
