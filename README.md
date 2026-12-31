```text
                                                      @_
                                                     _@@
                                                    J@@`@_
                                                   @ @@@@@
                                                _ @@@@@@@@_@
                                                @@ @@@@@@@@@@
                               _@@@@@@@@@@_     @@@@@@ @@@@#     _j@@@@7@@@@_
                             @@[          ]@@    @@@T   7@@@   j@[           7@_
                           @@`               @@  7@@@@_@@@@[ _@[               7@
                          @@    *#@@@@@@@@@@_ @@   7@@@@@`   @` _@@@@@@@@@@*-   @@
                          @@   j@@@@@@@@@@@@@@@@     /@     J@@@@@@@@@@@@@@@@_   }
                          @@ @@@@@@@@@@{@@@@@@@@@@@777777@@@@@@@@@@@@`@_@`@"@@@_ @
                          J@@@]_@@@@@@@@@@CJ@@#`             7@@@7@@@@@@@@@@@@@@@@
                           @@}@@@`      7@@@[     __     __     @@@@[      7@@@@@
                           @@U@@         J@` @@@@@@[     7@@@@@@ @@         @@@@@
                           /@@{@@__     _@`   @@@@_       _@@@@   @@_     _@@@C@@
                             @@7@@]7777[@@   @@[ @@@     @@@`/@@  @@]7777[_@@_@[
                              @@@@@     J@_@_                   _@@@      @@@@
                           j@@@@@@       7@@@@@@@____   ___@@@@@@@@       @@@@@@@
                           @@@@@#         7@@@@@@_@]@[@]@]@@@@@@@@         7@@@@@
                                          _@@@@@@@@@@@@@@@@@@@@@@_
                                        @@@@x _@@@@@@@@@@@@@@@  @@@@u
                                       @@@@x  @@_   `[[[`  _@@@ >@@@@_
                                      7@@@     @C @@@  _@@C @`    _@@@"
                                     J@@@@C_       @_@@@@@      , @@@@@
                                     #[@@@@[     _@@@  J@@@     /l_@@/7L
                                      @@@@@_    7777@@7@7777"   _7@@@@
                                      7`@@@@_@       @@C      J@X@@@ 7
                                        7@@@@@j@      #     @_j@@@@@
                                          @`@@@@/@@       @ @@@@C@@
                                            J@U@@@@@    @@@@@@@@
                                             ` @@@}@@  J@}@@@`
                                                 @@@@@ L@@@@
                                                  "@@@@@@ [
                                                     @@@
                                                     J@
```

# Sigil-Hvnt3r

An Orbic RC400L hotspot that hunts **Stingrays** and wardrives **LTE cell towers** at the same time,
with its own screen, its own buttons and a direct line to [Rune](https://github.com/Baph0Mau5/rune).

It's a fork of EFF's [Rayhunter](https://github.com/EFForg/rayhunter), so everything Rayhunter does,
it still does: it records what the modem hears, runs Rayhunter's heuristics on it, and tells you when
something looks like a cell-site simulator. Sigil-Hvnt3r adds what a wardriver wants on top, and it
puts the warning where you'll actually see it, which is on the device, not in a browser tab you
closed an hour ago.

> Not made, reviewed or endorsed by the EFF. If it breaks, that's on us, so file it
> [here](https://github.com/Baph0Mau5/sigil-hvnt3r/issues) and not with them. They have enough to do.

## What it adds

- **Cell wardriving.** Every LTE cell the modem hears, with its band, EARFCN, PCI and real dBm (RSRP,
  RSRQ, RSSI), logged to `/data/rayhunter/sigil-cells/` as CSV. The cell it's on also gets its full
  identity: operator (MCC/MNC), area code (TAC) and cell ID.
- **Its own screen.** Status, Cells and Alerts pages on the Orbic's 128×128 display. A suspected
  Stingray takes over the screen for 30 seconds, because a small line of text was never going to cut it.
- **One UI at a time, chosen at every boot.** For 5 seconds after power-on, press any button for the
  stock Orbic menus. Do nothing and you get Sigil-Hvnt3r. Reboot to choose again.
- **Rune.** Plug it into a computer running Rune, or join its Wi-Fi, and Rune finds it on its own:
  cells, alerts and all. Rune sends it your GPS fix, so the cells logged on the device get positions too.
- **A boot animation,** if you bring one (see below).
- **No phoning home.** It never asks EFF's servers about updates. Its own update check is off unless
  you turn it on.

## Hardware

| Device | Status |
|---|---|
| Orbic RC400L (Orbic Speed) | What this was built and tested on |
| The other devices Rayhunter supports | They run the Rayhunter parts and stream cells to Rune. The screen, the buttons and the boot re-attach are Orbic only. Untested |

There's no Bluetooth: the Orbic doesn't have the hardware, and no amount of firmware will grow it some.

## Install

One line. Paste it into a terminal on the computer you'll connect the Orbic to.

**macOS or Linux:**

```sh
curl -fsSL https://github.com/Baph0Mau5/sigil-hvnt3r/releases/latest/download/install.sh | sh
```

**Windows** (PowerShell):

```powershell
irm https://github.com/Baph0Mau5/sigil-hvnt3r/releases/latest/download/install.ps1 | iex
```

Then do what it says:

1. It downloads the latest release for your computer and checks it. Do this part while you still have
   internet: an Orbic without a data plan won't give you any.
2. **Connect to the Orbic** when it asks: turn it on, then join its Wi-Fi or plug it in over USB.
   It waits for you.
3. **Type the Orbic's admin password**, the one for its own web page. It's usually printed under the
   battery. Nothing shows while you type. That's on purpose.
4. The Orbic reboots. Leave its buttons alone for 5 seconds and Sigil-Hvnt3r takes the screen. Done.

The installer replaces `/etc/init.d/start_qt.sh`, the script that starts the stock screen UI, and keeps
the original next to it as `start_qt.sh.stock`, which is what [Uninstall](#uninstall) puts back.

<details>
<summary>Doing it by hand instead</summary>

1. Download `rayhunter-vX.X.X-PLATFORM.zip` for your computer from
   [releases](https://github.com/Baph0Mau5/sigil-hvnt3r/releases). Get that zip, not GitHub's
   "Source code" archive: that one has no installer in it.
2. Unzip it, open a terminal in its folder, and connect to the Orbic (its Wi-Fi or USB).
3. Run `./installer orbic --admin-password 'your-admin-password'` (on Windows, `.\installer.exe`).
   On macOS, run `xattr -d com.apple.quarantine installer` first.

</details>

To build it yourself, follow Rayhunter's
[installing from source](https://efforg.github.io/rayhunter/installing-from-source.html). The steps are
the same, in this repo.

## Using it

| Button | Does |
|---|---|
| Menu | Next page: Status, Cells, Alerts. Wakes the screen when it's off |
| Power, short press | Screen off or on |
| Power, hold 3 s | Powers the Orbic off. The screen shows how long is left |

- **Web page:** `http://192.168.1.1:8080` on its Wi-Fi or USB, with Rayhunter's recordings and
  analysis plus a Sigil cells panel.
- **Rune:** shows up as **Hvnt3r via USB** or **Hvnt3r via Wi-Fi**. Its alerts appear as pop-ups and
  in SIGINT > Stingray.
- **Boot animation:** put a 128×128 GIF at `/data/rayhunter/sigil-boot.gif`. It plays after the boot
  chooser. No GIF, no animation, no hard feelings.

## Settings

In `/data/rayhunter/config.toml`, alongside all of Rayhunter's:

| Setting | Default | What it does |
|---|---|---|
| `sigil_screen` | `true` | Sigil-Hvnt3r's own screen. `false` puts back Rayhunter's status line over the stock UI |
| `sigil_cell_id_refresh` | `true` | The modem joins its first cell before Sigil-Hvnt3r starts listening, so that cell's identity goes by unheard. When that happens, it detaches and re-attaches once, 90 s after boot. Costs a few seconds of mobile data, once per boot |
| `auto_check_updates` | `false` | Asks GitHub about this repo's releases every 6 hours |

## Uninstall

Put the stock screen script back, then remove Rayhunter as its
[uninstall guide](https://efforg.github.io/rayhunter/uninstalling.html) says. From
`./installer util orbic-shell --admin-password 'your-admin-password'`:

```sh
mv /etc/init.d/start_qt.sh.stock /etc/init.d/start_qt.sh
rm -rf /data/rayhunter /etc/init.d/rayhunter_daemon /bin/rootshell
reboot
```

## Legal

The same as Rayhunter's, because it's the same risk: use it at your own risk. Running it is believed
to be legal in the United States, and nobody here is your lawyer, anywhere. Outside the US, ask one.
It listens to what the modem receives anyway. The one time it touches the network on purpose is that
boot re-attach, which is the same attach every phone does when it's switched on.

## License

GPL-3.0, like Rayhunter: see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md). Rayhunter is by the
Electronic Frontier Foundation and its contributors. The Rayhunter name and logo are theirs.
