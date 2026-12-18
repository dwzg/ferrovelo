# Display bring-up

The panel driver (`firmware/src/display.rs`) is written from the ED047TC1 and
TPS65185 datasheets. A few details can only be confirmed on the real panel. On
boot the firmware shows a test pattern for 15 s (`ferrovelo-core::ui::test_pattern`,
preview with `cargo run -p ferrovelo-sim -- --screen test-pattern`).

| Symptom on the panel | What to change |
|---|---|
| Nothing changes, log says `EPD rails not up` | Check PMIC wake-up timing and the PG/INT registers in the log |
| Image inverted (black ↔ white) | Swap `Action::Darken`/`Lighten` bit values in `ferrovelo-core/src/epd.rs` |
| Text mirrored or garbled in groups of 4 px | Reverse `PIXEL_SHIFTS` in `epd.rs` |
| Top border missing or image shifted down | Adjust `Panel::set_gate_lead` (`DEFAULT_GATE_LEAD_CLOCKS`) |
| Gray bars uneven, too dark or too light | Tune `Waveform::DEFAULT.pulses` and `row_time_us` |
| Strong ghosting after partial updates | Raise `clear_frames`, or lower `PARTIALS_PER_FULL` in `main.rs` |
| Washed-out image overall | Set the VCOM printed on the panel's flex cable via `Panel::set_vcom_mv` |

Waveforms also depend on temperature. The PMIC's thermistor reading is logged
at boot. Temperature-dependent tables come once the room-temperature table is
tuned.

## Findings on the first board (2026-12-18)

Board: T5 E-Paper S3 Pro with the L76K GNSS module.

- **Gate start pulse (the blocker).** The panel stayed completely unchanged,
  although power (PG = 0xFA, ENABLE = 0x3F), data bus, XSTL and LE were all
  verified. The ED047TC1 samples SPV across a CKV *low* pulse: SPV must
  fall while CKV is high, stay low through the low pulse, and rise again
  shortly after the next rising edge, while CKV is still high (hold time
  max = twH − 100 ns). The first gate line turns on at the 5th CKV edge.
  Holding SPV low across a CKV *high* pulse starts no scan at all.
- **Row encoding speed.** Encoding on the CPU was the bottleneck (280 µs per
  row at first). A 64 KiB two-pixel table brings a full refresh to ~1.65 s,
  but a frame still takes ~42 ms instead of the panel's ~12 ms.
- **Grays.** With ~42 ms frames, one pulse is a coarse step: levels 0–4 all
  come out near black, 14 and 15 nearly the same white, 5–13 step well.
  Frames are 24 ms now (see below); the pulse table is calibrated against
  the calibration screen (`TEST_PATTERN_SECS` and `CALIBRATE` in `main.rs`).
- **Panel temperature** needs INT2.EOC to detect a finished conversion;
  TMST1.CONV_END also reads 1 before a conversion starts.
- **SD card.** Some cards carry a wrong CRC7 inside the CSD register, which
  embedded-sdmmc rejects when asked for the card size. The filesystem does
  not need the size.
- **GNSS** overflowed its UART FIFO while the display update busy-waits; it
  runs on an interrupt-mode executor now.

### Frame timing

A pixel keeps the voltage its row was given until the next frame rewrites
that row. So every pulse lasts one frame period, and grays are only
repeatable if every frame, and every row within it, keeps the same pace:

- rows start in fixed slots, `Waveform::row_period_us` (40 µs) apart, so a
  frame is 21.6 ms, and frames start every 24.1 ms (2.5 ms for the gate
  start pulse and preparing the next frame);
- after the last frame an all-hold frame ends the last pulse on time;
- each update logs how far rows fell behind their slots (normally under
  0.2 ms, from interrupts) and warns above a tenth of the frame period.

Rows are encoded on both cores (`ferrovelo_core::epd::pipeline`): the
second core fills a small ring of encoded rows, and the driving core helps
while it would otherwise wait. Frames that act the same on every pixel
(the clear flash) are not encoded at all, rows that did not change are not
read in partial updates, and frames whose action depends only on the new
image read only that. Measured driving costs per row: 2 µs for pins, 6 µs
for the HAL's DMA start, 12 µs for the bus transfer. The slowest frame, a
partial update changing every row, needs ~37 µs per row: PSRAM reads of
both images are the limit.

### Gray response (24 ms frames)

Photo of the calibration screen, brightness of each bar in the JPEG
(white bar = 137; the camera crushes the darks, the eye separates them a
bit better):

| pulses | 0   | 1   | 2   | 3  | 4  | 5  | 6  | 7  | 8 | 9–10 | 11+ |
|--------|-----|-----|-----|----|----|----|----|----|---|------|-----|
| value  | 137 | 130 | 101 | 70 | 46 | 30 | 20 | 13 | 8 | ~4   | ~2  |

The first pulse barely moves the particles; from the second on each pulse
is a large step. That leaves about ten distinct tones. `Waveform::DEFAULT`
gives light levels 9–15 (the map fills) one pulse count each and lets the
dark levels share. Finer light grays need shorter pulses than a 24 ms
frame: frames of different lengths at the same row period would give
them (each row then gets exactly its frame's length).

### Watching the pins

`firmware/src/probe.rs` turns the second core into a small logic analyzer:
it samples the GPIO input registers (about 0.5–0.6 µs per sample) while the
first core drives the panel. Set `PROBE = true` in `src/bin/main.rs` to log
STV, CKV and LE during the first frame. That is fast enough for the control
lines; the 20 MHz data bus needs a slowed-down clock to be seen.

### Backing up and restoring the original firmware

```sh
espflash read-flash --chip esp32s3 0 0x1000000 backup.bin   # before the first flash
espflash write-bin --chip esp32s3 0x0 backup.bin            # to restore it
```

Firmware that uses USB for its own purposes (mass storage, for example)
cannot be reset into the bootloader over USB: hold BOOT, tap RST, release BOOT.

## LoRa (SX1262)

Checked with `LORA_PROBE` in `firmware/src/bin/main.rs`, which resets the
chip, reads a register, configures LoRa and sends one 14-byte packet at
0 dBm on 869.525 MHz, then listens for 2 s:

- **The module's reference is a TCXO powered from DIO3 at 1.8 V.** Without
  `SetDIO3AsTcxoCtrl` calibration reports `XOSC_START` (device error 0x0020);
  with 1.8 V it calibrates cleanly. Higher voltages were not tried: they
  could harm a 1.8 V part.
- **SPI at 8 MHz, not 16.** The chip allows 16 MHz, but on the bus it shares
  with the SD card the first data byte of a reply sometimes reads 0xff at
  16 MHz (an IRQ status of 0xff00, for one). At 8 MHz no reply was wrong.
  The SD card keeps 20 MHz: each device on the bus has its own clock
  (`firmware/src/spi.rs`).
- Transmission: TX done 170 ms after the start for a computed time on air of
  164 ms (SF9, 125 kHz, 4/5, 14 bytes). Reception: RX timeout after 2 s with
  nothing on the air, as it should.

- **Wait before looking at BUSY.** BUSY rises up to 600 ns after a
  command's chip select goes high. Checked at once, it can still read low;
  the next command then reaches a busy chip and is lost. In the group ride
  task that dropped the packet length after SetStandby, so every beacon
  went out 255 bytes long (625 ms on air instead of 123), depending on the
  build's exact timing. The driver now waits 1 µs first.
- Group ride beacons (22 dBm, SF9, 250 kHz, 34 bytes): sent exactly 150 ms
  into the slot, done after 129 ms, also while the main task wrote ride
  files and redrew the map.

Normal boots without `GROUP.TXT` reset the chip and put it to sleep.
