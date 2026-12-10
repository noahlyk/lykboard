# Per-key RGB LEDs (experimental branch `leds-pcb`)

Status: work in progress, see the sections below as they land. This file is the one document for the LED design.

## For firmware (read this first)

- Data pin: **PB5 = SPI1_MOSI (LQFP-100 pin 91)**, through a 74AHCT1G125 shifter (3.3 V to 5 V) and 330 ohm into the first LED.
- LED supply: 5 V from VBUS through a load switch (TPS2553, current limit about 0.35 A). Enable pin and fault pin: see "Pins" below (filled in when the board lands).
- Chain order: `pcb/led-chain.json` (index 0 is nearest the shifter). **60 LEDs, not 76:** 16 keys have no LED because a fixed part already
  sits where the switch's RGB window and the PCB cut-out would go (list in `pcb/tools/led_chain.py`, `NO_LED`; reasons in the docstring).
  Treat those 16 keys as "no LED" (a lighting effect still runs over their key positions; nothing is drawn).
- The file is generated (`python3 pcb/tools/led_chain.py`); `key_number` is the 1-based position in `pcb/layout.json`, the number
  `firmware/common` already uses for keys.
