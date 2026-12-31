#! /bin/sh
# Sigil-Hvnt3r: replaces the Orbic's /etc/init.d/start_qt.sh (the original is kept next to it as
# start_qt.sh.stock). Only one screen UI runs at a time:
#
# - Charge-only boots (off and plugged in) start the stock UI as before: it draws the charging
#   animation and boots the device on a power press.
# - Otherwise the stock UI is left off. Sigil-Hvnt3r starts later in boot, shows a chooser
#   (Sigil-Hvnt3r, or press power for the stock menus) and starts the stock UI itself if asked.
# - If Sigil-Hvnt3r has not claimed the screen 90 s after this runs (not installed, crashed,
#   screen turned off in its config), the stock UI starts anyway.

# The stock UI needs /tmp before populate-volatile creates it (from the original script).
mkdir -p /var/volatile/tmp

start_stock() {
    /etc/init.d/start_qt_daemon start &
}

case "$(cat /proc/cmdline)" in
    *poweronreason=USB*|*poweronreason=Reset_POFF_CHG*)
        start_stock
        exit 0
        ;;
esac

(
    sleep 90
    [ -e /tmp/sigil-screen ] || start_stock
) &
