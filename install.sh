#!/bin/sh
# Sigil-Hvnt3r, one line, macOS and Linux:
#   curl -fsSL https://github.com/Baph0Mau5/sigil-hvnt3r/releases/latest/download/install.sh | sh
# With the Orbic's admin password (else it asks):
#   curl -fsSL https://github.com/Baph0Mau5/sigil-hvnt3r/releases/latest/download/install.sh | sh -s -- 'password'
#
# Downloads the latest release for this computer and checks it, then waits for the Orbic (its Wi-Fi or
# USB), then runs the installer. Downloading comes first: on the Orbic's Wi-Fi there is often no internet.
set -eu

REPO=Baph0Mau5/sigil-hvnt3r
ORBIC=${SIGIL_ORBIC_IP:-192.168.1.1}   # if you changed the Orbic's address
WAIT_S=${SIGIL_WAIT_S:-600}

say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

PASSWORD=${1:-${SIGIL_ADMIN_PASSWORD:-}}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64 | Linux-amd64) PLATFORM=linux-x64 ;;
  Linux-aarch64 | Linux-arm64) PLATFORM=linux-aarch64 ;;
  Linux-armv7l | Linux-armv7*) PLATFORM=linux-armv7 ;;
  Darwin-arm64) PLATFORM=macos-arm ;;
  Darwin-x86_64) PLATFORM=macos-intel ;;
  *) die "no Sigil-Hvnt3r installer for $(uname -s) $(uname -m). Windows: see the README." ;;
esac
command -v curl >/dev/null || die "curl is needed."

# The latest release's tag, from where GitHub sends releases/latest.
TAG=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" | sed 's#.*/tag/##')
case "$TAG" in v[0-9]*) ;; *) die "couldn't find the latest release (no internet?)." ;; esac
NAME="rayhunter-$TAG-$PLATFORM"
DIR=$(mktemp -d "${TMPDIR:-/tmp}/sigil-hvnt3r.XXXXXX")
trap 'rm -rf "$DIR"' EXIT INT TERM

say "Downloading Sigil-Hvnt3r $TAG for $PLATFORM"
URL="https://github.com/$REPO/releases/download/$TAG"
curl -fL --progress-bar -o "$DIR/$NAME.zip" "$URL/$NAME.zip"
curl -fsSL -o "$DIR/$NAME.zip.sha256" "$URL/$NAME.zip.sha256"
WANT=$(cut -d' ' -f1 <"$DIR/$NAME.zip.sha256")
if command -v sha256sum >/dev/null; then GOT=$(sha256sum "$DIR/$NAME.zip" | cut -d' ' -f1)
else GOT=$(shasum -a 256 "$DIR/$NAME.zip" | cut -d' ' -f1); fi
[ "$WANT" = "$GOT" ] || die "the download is damaged (checksum doesn't match). Try again."
say "Checksum OK"

if command -v unzip >/dev/null; then unzip -q "$DIR/$NAME.zip" -d "$DIR"
elif command -v bsdtar >/dev/null; then bsdtar -xf "$DIR/$NAME.zip" -C "$DIR"
elif command -v python3 >/dev/null; then python3 -I -m zipfile -e "$DIR/$NAME.zip" "$DIR"
else die "unzip is needed (or bsdtar, or python3)."; fi
INSTALLER="$DIR/$NAME/installer"
[ -f "$INSTALLER" ] || die "the download has no installer in it."
chmod +x "$INSTALLER"
[ "$(uname -s)" = Darwin ] && xattr -d com.apple.quarantine "$INSTALLER" 2>/dev/null || true

# The Orbic: its admin page answers on 192.168.1.1 once this computer is on its Wi-Fi or USB.
if ! curl -fs -m 3 -o /dev/null "http://$ORBIC/"; then
  say "Now connect to the Orbic: turn it on (hold power), then join its Wi-Fi or plug it in over USB."
  say "Waiting for it at $ORBIC (Ctrl-C to stop)..."
  n=0
  until curl -fs -m 3 -o /dev/null "http://$ORBIC/"; do
    n=$((n + 3)); [ "$n" -lt "$WAIT_S" ] || die "no Orbic at $ORBIC after $((WAIT_S / 60)) minutes."
    sleep 3
  done
fi
say "Found the Orbic"

if [ -z "$PASSWORD" ]; then
  [ -r /dev/tty ] || die "give the Orbic's admin password: ... | sh -s -- 'password'"
  printf 'Orbic admin password (the one for its web page, usually under the battery): ' >/dev/tty
  stty -echo </dev/tty 2>/dev/null || true
  IFS= read -r PASSWORD </dev/tty || true
  stty echo </dev/tty 2>/dev/null || true
  printf '\n' >/dev/tty
  [ -n "$PASSWORD" ] || die "no password given."
fi

say "Installing. Leave the Orbic plugged in and on until it reboots."
cd "$DIR/$NAME"
./installer orbic --admin-ip "$ORBIC" --admin-password "$PASSWORD" </dev/null
say "Done. When the Orbic restarts, leave its buttons alone for 5 seconds and Sigil-Hvnt3r takes the screen."
