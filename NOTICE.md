# Notice

Sigil-Hvnt3r is a modified version of [Rayhunter](https://github.com/EFForg/rayhunter) by the
Electronic Frontier Foundation and its contributors, version 0.13.0 (upstream commit cd462a1).
Rayhunter is licensed under the GNU General Public License, version 3. So is this fork: see LICENSE.

Sigil-Hvnt3r is not made, reviewed or endorsed by the Electronic Frontier Foundation. The Rayhunter
name and logo belong to the EFF and are used here only to say where this code comes from. The Sigil
and Sigil-Hvnt3r names and art are reserved by Baph0Mau5.

Changes from Rayhunter, in short:

- Cell sightings from the modem's RRC and ML1 logs, logged on the device and streamed to Rune
  (`lib/src/cells.rs`, `daemon/src/sigil.rs`).
- Sigil-Hvnt3r's own screen, buttons and boot chooser on the Orbic RC400L
  (`daemon/src/display/sigil_screen.rs`, `dist/scripts/start_qt.sh`).
- USB tethering and ADB at boot on the Orbic (`dist/scripts/sigil-usb.sh`).
- A one-time re-attach at boot to read the serving cell's identity.
- The update check and the "Report Issue" links point at this repo instead of EFF's, and the update
  check is off by default.
