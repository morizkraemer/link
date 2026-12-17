# linkscope

A small monitor for Pioneer DJ gear on a Pro DJ Link network. It finds CDJs/XDJs and DJM mixers
on the local network and shows, per device: player number, name, IP, firmware, play state,
on-air, master, sync, BPM (track and effective), pitch, beat and bar position, and the loaded
track's title, artist and length. Each player gets a lane with a scrolling waveform (16 beats
around a fixed playhead, beat grid, bar numbers, hot cues, memory points and loops) and the
whole-track overview underneath. The UI is a web page served by the app, so any phone or
laptop on the same network can open it too.

It also bridges the tempo master into Ableton Link: Link's tempo follows the master player's
BPM, and Link beat 1 lines up with the player's downbeat, so Ableton Live or any Link app plays
in time with the decks. Turn this off with `--no-link`.

## Run

Needs Rust (`curl https://sh.rustup.rs -sSf | sh`) and CMake for building Ableton Link
(`brew install cmake`).

```sh
./run.sh          # builds if needed, starts linkscope and opens the dashboard
./build.sh        # just build: checks Rust, Xcode tools and CMake, then builds dist/linkscope
```

Or double-click `linkscope.command` in Finder. The dashboard is at http://localhost:8080.

Options: `--port 8080` (web UI port), `--player 7` (the virtual player number linkscope announces
itself as; pick a number no real device uses), `--no-link` (don't join Ableton Link), `--no-announce` (don't advertise on the network).

## Finding linkscope on the network

linkscope advertises itself over Bonjour (mDNS / DNS-SD) as `_linkscope._tcp`, so other apps
(Pult, a lighting console) can connect without anyone typing an IP. The instance is named
after the computer, the port is the web UI port, and the TXT record has `v=1`,
`events=/events`, `assets=/asset/` and `link=on|off`. It announces on every IPv4 interface,
follows address changes, and says goodbye when linkscope quits. If mDNS can't start (for
example port 5353 is blocked), linkscope logs a warning and keeps running.

Check that it's visible:

```sh
dns-sd -B _linkscope._tcp            # macOS: list instances
dns-sd -L "<host name>" _linkscope._tcp   # macOS: port and TXT record
avahi-browse -r _linkscope._tcp      # Linux
```

`GET /info` returns what a client found, for example
`{"app":"linkscope","version":"0.1.0","port":8080,"link":true,"host":"Moriz-MacBook"}`.

## Notes

- Connect the Mac to the same switch or router as the players. The app picks the network
  interface on the same subnet as the first device it hears.
- rekordbox uses the same UDP ports (50000 to 50002). Quit it before running linkscope on the
  same computer.
- macOS will ask to allow incoming network connections the first time. Allow it.
- To receive full status (play state, on-air, master), linkscope announces itself as a virtual
  player. Beat packets and device announcements are broadcast and need nothing.
- Link follows whichever device has the Master flag. It only sends tempo and phase; it does not
  start or stop Live's transport. With no tempo master, Link keeps the last tempo.
- Titles and waveforms come from the player that holds the USB/SD, over its database server
  (TCP 12523). Only rekordbox-analysed tracks have them. Colour waveforms are used when the
  analysis has them, otherwise the classic blue one.
- The playhead is exact on CDJ-3000s (they broadcast their position). On older players it jumps
  to the beat grid time of each beat the player reports and glides in between, marked with ≈.

Protocol reference: Deep Symmetry's dysentery documentation
(https://djl-analysis.deepsymmetry.org/). linkscope is not affiliated with Pioneer DJ or AlphaTheta.
