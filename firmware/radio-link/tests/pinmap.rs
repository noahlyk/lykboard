//! The firmware's pin constants against the FINAL board: `pcb/kicad/netlist.md` (net -> U300 pin numbers) and
//! the schematic symbol `pcb/kicad/steno.kicad_sym` (pin number -> port pin). The board is the truth; a mismatch
//! is fixed in the firmware.

use radio_link::pins::f723 as p;
use std::collections::HashMap;
use std::fs;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pcb/kicad")
}

/// LQFP-100 pin number -> port pin name ("PA5"), from the symbol of U300.
fn symbol_pins() -> HashMap<String, String> {
    let text = fs::read_to_string(root().join("steno.kicad_sym")).unwrap();
    let start = text.find("(symbol \"STM32F723VET6_100p\"").unwrap();
    let body = &text[start..];
    // The symbol's sub-symbols share its name prefix; the next different symbol ends it.
    let end = body
        .match_indices("\n(symbol \"")
        .find(|(i, _)| !body[i + 1..].starts_with("(symbol \"STM32F723VET6_100p"))
        .map_or(body.len(), |(i, _)| i);
    let mut map = HashMap::new();
    for line in body[..end].lines().filter(|l| l.starts_with("(pin ")) {
        let name = line
            .split("(name \"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let num = line
            .split("(number \"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        // "PA0-WKUP", "PB14/OTG_HS_DM": keep the port pin.
        let short: String = name
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        map.insert(num.to_string(), short);
    }
    map
}

/// net -> pins of U300 (numbers), from the netlist table.
fn u300_nets() -> HashMap<String, Vec<String>> {
    let text = fs::read_to_string(root().join("netlist.md")).unwrap();
    let mut map = HashMap::new();
    for line in text
        .lines()
        .filter(|l| l.starts_with("| ") && l.contains("U300."))
    {
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        let pins = cols[2]
            .split(", ")
            .filter_map(|x| x.strip_prefix("U300."))
            .map(String::from)
            .collect();
        map.insert(cols[1].to_string(), pins);
    }
    map
}

fn name((port, n): (u8, u8)) -> String {
    format!("P{}{}", port as char, n)
}

#[test]
fn firmware_pins_match_the_final_board() {
    let sym = symbol_pins();
    let nets = u300_nets();
    assert_eq!(sym.len(), 100, "symbol pins parsed");
    let table: &[(&str, (u8, u8))] = &[
        ("RADIO_TXD", p::RADIO_RX),
        ("RADIO_RXD", p::RADIO_TX),
        ("RADIO_WAKE", p::RADIO_WAKE),
        ("RADIO_IRQ", p::RADIO_IRQ),
        ("RADIO_RST", p::RADIO_RESET),
        ("RADIO_SWDIO", p::RADIO_SWDIO),
        ("RADIO_SWCLK", p::RADIO_SWCLK),
        ("SENS_OFF", p::SENSORS_OFF),
        ("PWR_SENSE", p::SWITCH_SENSE),
        ("PGOOD_N", p::USB_POWER_N),
        ("CHG_N", p::CHARGING_N),
        ("VBAT_SENSE", p::BATTERY),
        ("BRAIN_SCK", p::BRAIN_SCK),
        ("BRAIN_MISO", p::BRAIN_MISO),
        ("BRAIN_MOSI", p::BRAIN_MOSI),
        ("BRAIN_CS", p::BRAIN_CS),
        ("BRAIN_IRQ", p::BRAIN_IRQ),
        ("HOST_IRQ", p::HOST_IRQ),
        ("BRAIN_EN", p::BRAIN_EN),
        ("BRAIN_BOOT", p::BRAIN_BOOT),
        ("BRAIN_RXD", p::BRAIN_RXD),
        ("BRAIN_TXD", p::BRAIN_TXD),
        ("LED_DATA3V3", p::LED_DATA3V3),
        ("LED_EN", p::LED_EN),
        ("LED_FAULT", p::LED_FAULT),
        ("SCAN_STROBE", p::SCAN_STROBE),
    ];
    let mut bad = Vec::new();
    for (net, pin) in table {
        let pins = nets
            .get(*net)
            .unwrap_or_else(|| panic!("net {net} not on U300"));
        assert_eq!(pins.len(), 1, "{net} on one U300 pin");
        let board = &sym[&pins[0]];
        let fw = name(*pin);
        println!("{net:12} board U300.{:<3} {board:5} firmware {fw}", pins[0]);
        if *board != fw {
            bad.push(format!("{net}: board {board}, firmware {fw}"));
        }
    }
    assert!(bad.is_empty(), "pin mismatches: {bad:#?}");
    // The battery ADC channel: PA5 is ADC12 IN5.
    assert_eq!(p::BATTERY, (b'A', 5));
    assert_eq!(p::BATTERY_ADC_CHANNEL, 5);
}

#[test]
fn mux_and_select_pins_match_the_final_board() {
    let sym = symbol_pins();
    let nets = u300_nets();
    for (m, input) in steno_common::keytable::MUX_INPUTS.iter().enumerate() {
        let net = format!("MUX{m}_OUT");
        let board = &sym[&nets[&net][0]];
        let fw = name((input.pin.port, input.pin.pin));
        println!("{net:12} board {board:5} firmware {fw}");
        assert_eq!(*board, fw, "{net}");
    }
    for (i, pin) in steno_common::keytable::SELECT_PINS.iter().enumerate() {
        let net = format!("MUX_S{i}");
        let board = &sym[&nets[&net][0]];
        let fw = name((pin.port, pin.pin));
        println!("{net:12} board {board:5} firmware {fw}");
        assert_eq!(*board, fw, "{net}");
    }
}

/// The macros that hand peripherals to the drivers name the same pins as the constants.
#[test]
fn board_pin_macros_match_the_constants() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../board/src");
    let brain = fs::read_to_string(dir.join("brain_link.rs")).unwrap();
    let macro_pins: Vec<&str> = brain
        .lines()
        .filter_map(|l| l.trim().strip_prefix("$p.P"))
        .map(|l| l.trim_end_matches(','))
        .collect();
    let want = [
        p::BRAIN_SCK,
        p::BRAIN_MOSI,
        p::BRAIN_MISO,
        p::BRAIN_CS,
        p::BRAIN_IRQ,
        p::HOST_IRQ,
        p::BRAIN_EN,
        p::BRAIN_BOOT,
        p::BRAIN_TXD,
        p::BRAIN_RXD,
    ];
    let want: Vec<String> = want.iter().map(|&x| name(x)[1..].to_string()).collect();
    assert_eq!(macro_pins, want, "brain_link_pins! order");
    let radio = fs::read_to_string(dir.join("wireless.rs")).unwrap();
    assert!(radio.contains(&format!(
        "$p.UART8, $p.{}, $p.{}",
        name(p::RADIO_RX),
        name(p::RADIO_TX)
    )));
    let leds = fs::read_to_string(dir.join("leds.rs")).unwrap();
    assert!(leds.contains(&format!(
        "$p.{}, $p.DMA2_CH5, $p.{}",
        name(p::LED_DATA3V3),
        name(p::LED_EN)
    )));
}
