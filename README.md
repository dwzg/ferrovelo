# Ferrovelo

An open-source bike computer with offline maps and navigation, written in Rust
for the [LILYGO T5 E-Paper S3 Pro](https://wiki.lilygo.cc/get_started/en/E-Paper/T5-E-Paper-S3-Pro/T5-E-Paper-S3-Pro.html).

*ferrum* (iron, and therefore rust) + *vélo*.

> **Status:** early bring-up. On the board: display (calibrated grays),
> GNSS (L76K), SD card, maps, GPX routes with turn cues, ride recording,
> battery level and Bluetooth LE sensors work; see [docs/bring-up.md](docs/bring-up.md). Not road-tested yet.

## Goals

- Offline vector maps for all of Europe on the SD card, rendered on the device
  and rotated to your heading.
- Turn-by-turn route following for GPX routes, with off-route detection.
- Ride recording (GPX now, FIT later), with Bluetooth LE heart-rate, power and cadence sensors.
- Long battery life through e-paper partial refresh and aggressive sleep.
- No phone needed during a ride. A native companion app may come later.
- Bare-metal Rust from the panel driver up (`esp-hal` + Embassy), MIT licensed.

## Hardware

| Part | Chip |
|---|---|
| SoC | ESP32-S3 (WROOM-1 N16R8: 16 MB flash, 8 MB octal PSRAM) |
| Display | 4.7" ED047TC1 e-paper, 960×540, 16 gray levels, 8-bit parallel bus |
| Display power | TPS651851 |
| Touch | GT911 |
| GNSS | u-blox MIA-M10Q |
| Charger / fuel gauge | BQ25896 / BQ27220, 1500 mAh battery |
| RTC | PCF8563 |
| Storage | microSD |
| Radio | Wi-Fi, BLE 5, SX1262 LoRa (868 MHz) for group rides |
| Front light | PT4103 LED driver, PWM on GPIO11 |

The display driver is written from the datasheets rather than ported from
`epdiy`, so the whole project stays MIT licensed.

## Repository layout

| Path | What |
|---|---|
| `crates/ferrovelo-core` | `no_std` core: framebuffer, geo math, UI screens |
| `crates/ferrovelo-drivers` | `embedded-hal` drivers for the board's chips (PCA9535, TPS65185, …) |
| `crates/ferrovelo-map` | The `.fvm` offline map format: `no_std` reader, `std` writer |
| `crates/ferrovelo-render` | Map renderer: tiles → grayscale, heading-up rotation |
| `crates/ferrovelo-nav` | GPX parsing, route tracking, off-route detection, turn cues |
| `crates/ferrovelo-group` | Group rides over LoRa: slot schedule, encrypted beacons, roster |
| `sim` | Desktop simulator: renders screens through the real framebuffer to PNG |
| `tools/mapgen` | Converts OpenStreetMap extracts into `.fvm` files |
| `firmware` | ESP32-S3 firmware (separate workspace, `esp` toolchain) |
| `tools/fontgen` | Rasterises the UI typeface into 1-bit bitmap fonts |
| `docs` | Design notes: the [UI design](docs/ui-design.md), the [map format](docs/map-format.md) |

## Building

Host crates (stable Rust):

```sh
cargo test --workspace --all-features
cargo run -p ferrovelo-sim -- --sensors          # writes sim/out/ride.png
cargo run -p ferrovelo-sim -- --page map --climb -o sim/out/map.png
cargo run -p ferrovelo-sim -- --screen ready -o sim/out/ready.png
```

Maps from an OpenStreetMap extract (needs [`osmium`](https://osmcode.org/osmium-tool/)):

```sh
osmium tags-filter liechtenstein-latest.osm.pbf w/highway w/natural w/landuse w/waterway \
  w/railway w/leisure w/building r/natural r/landuse r/type=multipolygon \
  n/amenity n/shop n/natural=peak n/tourism n/place -o filtered.osm.pbf
osmium add-locations-to-ways filtered.osm.pbf -o located.osm.pbf
cargo run --release -p ferrovelo-mapgen -- build located.osm.pbf -o maps
cargo run --release -p ferrovelo-sim -- --maps maps --lat 47.141 --lon 9.521 \
  --zoom 15 --bearing 45 -o sim/out/ride-map.png
```

To use the maps on the device, format a microSD card as FAT32 and copy the
output directory to it as `MAPS` (so the card holds `MAPS/6/<x>/<y>.fvm`).

Routes: put GPX files (tracks or routes, from any planner) in `ROUTES/` on the
card, with 8.3 file names such as `ROUTES/ALPS1.GPX`. The newest one is loaded
at start-up; touch ROUTE on the ready screen to choose another (or none). The
choice lasts through sleep, until the board is switched off or reset. In the simulator, `--gpx route.gpx --along 4.05` places the rider
4.05 km along a route (`--offset 120` puts them 120 m off it):

```sh
cargo run --release -p ferrovelo-sim -- --maps maps --gpx route.gpx --along 4.05 \
  -o sim/out/ride-nav.png
```

Rides are recorded to `RIDES/YYMMDDnn.GPX` on the card (GPX 1.1 with time
and elevation, accepted by Strava, Komoot and others), and the same ride to
`RIDES/YYMMDDnn.FIT` (a FIT activity, the format of Garmin devices, with a
lap and session summary; about a third of the GPX size). Recording starts the
first time the bike moves faster than 5.4 km/h after power-on; while
stopped, a point every 30 s keeps the elapsed time. The files are written
every 30 s and are complete after every write (the FIT header, summary and
CRC are rewritten each time), so switching off loses at most the last 30 s. Distance and moving time on the ride screen
come from the same recording.

Bluetooth LE sensors connect by themselves: the board scans for power
meters, speed/cadence sensors and heart-rate straps, and takes the first
one of each kind it hears close by (a device offering several, like a smart
trainer, serves them all over one link). From then on it connects only to
those: they are kept in `SENSORS.TXT` on the card (one line per sensor;
delete a line, or the file, to pair another). While any is connected, the ride screen adds power (3 s average),
cadence and heart rate, and the GPX gets them per point (Garmin track point
extension for heart rate and cadence, `<power>` for power). A wheel sensor's
speed replaces the GNSS speed on screen. Without a sensor at hand,
`tools/fake-sensor.py` makes a Linux laptop (BlueZ) act as a heart-rate
strap and power meter.

Each button has one job (see the [UI design](docs/ui-design.md#buttons-and-touch)):
BOOT turns the page, IO48 starts, pauses and resumes the ride, and holding
IO48 for 3 s while paused saves it. Touch is for when you stand still: START
on the ready screen, RESUME and SAVE & END while paused, RESUME and DONE on
the summary. The board sleeps by itself (5 minutes after a ride is saved, 15
minutes idle before one, 30 minutes without moving on the battery), leaving
the last ride on the panel; pressing BOOT wakes it. (While it sleeps,
flashing needs the
bootloader: hold BOOT, press RST.)

Group rides share every rider's position over LoRa, without phones or a
network. To join one, put a `GROUP.TXT` on the card with the group's
passphrase (the same on every board; long, since it is the key) and up to
three letters for your name:

```text
passphrase sunday coffee ride from the bakery
name ann
```

Without the file the radio stays asleep. The board starts sending once
GNSS has a fix (it needs GPS time). In a group ride, touching the bottom band of
the screen calls the group: a tap asks the others to wait (for 5 minutes,
or until tapped again); holding it for 3 seconds starts a 5-second SOS
countdown, which a tap or a button press cancels, and then calls SOS (until
held again). The call shows in the drawer at the bottom of the screen, so it is
clear what the others see. Another rider's SOS takes the whole screen, with
an arrow towards them, until a button is pressed.
Each board sends a 34-byte beacon every 10 s, in its own slot of the
10-second frame, timed from GPS so the boards need not talk to agree on it;
a slot is taken by listening for a free one, and riders who picked the same
one notice from the others' reports and move. Beacons are encrypted and
signed with a key from the group's passphrase (AES-128-CCM). The map shows
each rider's three letters where they are, riders beyond the edge at the
edge with their distance, gray once unheard for a minute; an SOS or "wait
for me" call shows in the drawer. The group page (`--page group`) lines the
riders up by their gap ahead or behind. In the simulator, `--group 6`
runs six other riders through the real protocol (`--sos 3`, `--wait 2`):

```sh
cargo run --release -p ferrovelo-sim -- --maps maps --gpx route.gpx --along 4.05 \
  --group 6 --sos 3 -o sim/out/group.png
```

Firmware (needs [`espup`](https://github.com/esp-rs/espup) and
[`espflash`](https://github.com/esp-rs/espflash)):

```sh
espup install --targets esp32s3
source ~/export-esp.sh
cd firmware
cargo run --release                   # builds, flashes and opens the monitor
```

## Roadmap

1. **Bring-up:** Embassy, PSRAM, I2C peripherals (IO expander, display PMIC,
   fuel gauge, touch, RTC).
2. **Display driver:** LCD_CAM i8080 DMA to the panel, own waveforms, full and
   partial refresh, fast 1-bit mode for map panning.
3. **GNSS and SD:** UBX configuration of the M10, position logging to SD.
4. **Maps:** `mapgen` for Europe, on-device renderer with rotation.
5. **Navigation:** GPX routes, map matching, off-route detection, turn cues
   (done in the simulator); next: rerouting to rejoin, elevation profile.
6. **Recording and sensors:** GPX ride logs, BLE heart-rate, power and
   cadence sensors (remembered on the card), FIT files, battery level,
   sleep (done).
7. **Group rides:** riders' positions over LoRa (SX1262) in GPS-timed slots,
   encrypted with a group key; riders shown on the map, regroup and SOS
   messages (radio, protocol, screen and `GROUP.TXT` done, sending checked
   on one board, SOS and wait by touch; next: a test with two
   boards).
8. **UI:** the [design](docs/ui-design.md) from a study of other bike
   computers: pages on BOOT, ranked fields, a drawer for turns, climbs and
   calls, the group's peloton ladder, ready, summary and sleep screens
   (pages, drawer, screens, BOOT gestures and the SOS countdown done; next:
   climb detection, street names).

## License

[MIT](LICENSE). The UI font is Roboto Condensed, under the
[Apache License 2.0](crates/ferrovelo-core/fonts/LICENSE-Roboto.txt). Map data © OpenStreetMap contributors, available under the
[ODbL](https://www.openstreetmap.org/copyright).
