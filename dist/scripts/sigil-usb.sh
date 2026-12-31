#!/bin/sh
# Sigil-Hvnt3r (Orbic RC400L): once the stock boot script has brought USB up in the ADB-only mode the
# installer leaves behind (05c6:f601), switch to RNDIS tethering + diag + serial + ADB (05c6:f622), so Rune
# can reach the daemon over USB-C while ADB keeps working. Leaves USB alone when it is off (the stock
# script disables it after a USB-power "charging" boot) or in any other mode.
G=/sys/class/android_usb/android0
i=0
while [ $i -lt 60 ]; do
    if [ "$(cat $G/enable)" = 1 ] && [ "$(cat $G/idProduct)" = f601 ]; then
        sleep 2
        echo 0 > $G/enable
        echo f622 > $G/idProduct
        echo 05C6 > $G/idVendor
        echo diag > $G/f_diag/clients
        echo smd,smd,smd > $G/f_serial/transports
        echo rndis,diag,serial,ffs > $G/functions
        echo 1 > $G/f_rndis/wceis
        echo 1 > $G/enable
        exit 0
    fi
    [ "$(cat $G/idProduct)" = f622 ] && exit 0
    sleep 1
    i=$((i+1))
done
