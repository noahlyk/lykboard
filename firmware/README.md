# Firmware (Rust, STM32F723, embassy): plan

Nothing is written yet. Research is in `research.md` (libhmk and the AT32 option, now dropped) and
`rust-feasibility.md` (why STM32F723 + Rust). Hardware facts live in `../pcb/BUILD-REPORT.md` and
`../pcb/kicad/libhmk-analog.json` (mux/ADC pin table generated from the board).

## Milestones, in order

1. **Prove USB High-Speed (hardware gate).** On an STM32F723E-DISCO: embassy-stm32 USB HS, enumerate at
   480 Mbit/s, 8 kHz interrupt polling with a dummy NKRO report. If this fails, the MCU choice is
   reopened before the PCB is ordered.
2. **Scan loop.** 10 mux outputs over ADC1-3 with DMA, mux selects PE7-PE9, about 64 us per full scan
   (calculated; measure it), timer-paced so a report can go out every 125 us.
3. **Keys.** Per-key calibration (rest and bottom-out ADC values), filtering, rapid trigger with static
   settings compiled in, full NKRO, the locked layout and Fn layer from `../layout/layout.html`.
4. **Bootloader.** Small direct-write DFU bootloader in its own flash region; the app detaches via DFU
   runtime, `dfu-util -w -D` flashes it, holding key R1C1 (read once on PA6) at power-up enters it.
   `cargo run --release` wraps this. SWD pads are the recovery path.
5. **Calibration tool.** A host CLI over a vendor HID interface that stores the per-key calibration in a
   reserved flash page (not erased by reflashing); `status` shows noise and clipping margin per key,
   which is also how the SC4702 range question gets answered.

## Planned layout

```
firmware/
  app/          # keyboard firmware (embassy, no_std)
  bootloader/   # DFU bootloader
  calib/        # host-side calibration CLI
  common/       # shared types: key table, calibration page format
```

Create these when milestone 1 passes; do not scaffold them earlier. License GPL-3.0-or-later (libhmk
logic, if ported, is GPL-3.0-or-later as well; credit it in `NOTICE`).
