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
