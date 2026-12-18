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
  Shorter frames (encoding on the second core) come first, then the pulse
  table gets calibrated against the test pattern (`BOOT_TEST_PATTERN`).
- **Panel temperature** needs INT2.EOC to detect a finished conversion;
  TMST1.CONV_END also reads 1 before a conversion starts.
- **SD card.** Some cards carry a wrong CRC7 inside the CSD register, which
  embedded-sdmmc rejects when asked for the card size. The filesystem does
  not need the size.
- **GNSS** overflowed its UART FIFO while the display update busy-waits; it
  runs on an interrupt-mode executor now.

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
