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
            .take_while(char::is_ascii_alphanumeric)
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

// ---- keyboard radio (E73, U800) -------------------------------------------------------------------------------

/// E73 module pin number -> pin name ("P0.24"), from the symbol of U800.
fn e73_pins() -> HashMap<String, String> {
    let text = fs::read_to_string(root().join("steno.kicad_sym")).unwrap();
    let start = text.find("(symbol \"E73-2G4M08S1C_28p\"").unwrap();
    let body = &text[start..];
    let end = body.find("\n(symbol \"PWR_FLAG\"").unwrap();
    body[..end]
        .lines()
        .filter(|l| l.starts_with("(pin "))
        .map(|l| {
            let name = l
                .split("(name \"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            let num = l
                .split("(number \"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            // "P0.18/RESET" -> "P0.18"
            (num.to_string(), name.split('/').next().unwrap().to_string())
        })
        .collect()
}

/// net -> module pins, for any reference (`U800`, `U1`), from a netlist table.
fn nets_of(path: &std::path::Path, reference: &str) -> HashMap<String, Vec<String>> {
    let text = fs::read_to_string(path).unwrap();
    let prefix = format!("{reference}.");
    text.lines()
        .filter(|l| l.starts_with("| ") && l.contains(&prefix))
        .map(|l| {
            let cols: Vec<&str> = l.split('|').map(str::trim).collect();
            let pins = cols[2]
                .split(", ")
                .filter_map(|x| x.strip_prefix(&prefix))
                .map(String::from)
                .collect();
            (cols[1].to_string(), pins)
        })
        .collect()
}

fn gpio(pin: (u8, u8)) -> String {
    format!("P{}.{:02}", pin.0, pin.1)
}

/// The keyboard radio's constants against the LOCKED keyboard netlist and the E73 symbol (module pin -> GPIO).
#[test]
fn keyboard_radio_pins_match_the_locked_board() {
    use radio_link::pins::radio as r;
    let sym = e73_pins();
    assert_eq!(sym.len(), 28, "E73 symbol pins parsed");
    let nets = nets_of(&root().join("netlist.md"), "U800");
    // (net, firmware constant): the nets are named from the module's side (RADIO_TXD = the module's TXD).
    let table: &[(&str, (u8, u8))] = &[
        ("RADIO_TXD", r::TXD),
        ("RADIO_RXD", r::RXD),
        ("RADIO_WAKE", r::WAKE),
        ("RADIO_IRQ", r::IRQ),
        ("RADIO_RST", r::RESET),
    ];
    for (net, pin) in table {
        let pins = nets
            .get(*net)
            .unwrap_or_else(|| panic!("net {net} not on U800"));
        assert_eq!(pins.len(), 1, "{net} on one U800 pin");
        let board = &sym[&pins[0]];
        println!(
            "{net:12} board U800.{:<3} {board:6} firmware {}",
            pins[0],
            gpio(*pin)
        );
        assert_eq!(*board, gpio(*pin), "{net}");
    }
    // The module's SWD pads are the chip's debug pins; the 32 kHz crystal sits on P0.00 / P0.01.
    assert_eq!(sym[&nets["RADIO_SWDIO"][0]], "SWDIO");
    assert_eq!(sym[&nets["RADIO_SWCLK"][0]], "SWDCLK");
    assert_eq!(sym[&nets["XL1"][0]], "P0.00");
    assert_eq!(sym[&nets["XL2"][0]], "P0.01");
    // The firmware hands exactly these peripherals to the UART driver.
    let main = fs::read_to_string(fw_src("keyboard")).unwrap();
    for (field, pin) in [
        ("rxd", r::RXD),
        ("txd", r::TXD),
        ("wake", r::WAKE),
        ("irq", r::IRQ),
    ] {
        let want = format!("{field}: p.P{}_{:02}.into()", pin.0, pin.1);
        assert!(main.contains(&want), "keyboard main.rs: {want}");
    }
}

fn fw_src(which: &str) -> std::path::PathBuf {
    let dir = match which {
        "keyboard" => "keyboard",
        _ => "receiver",
    };
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radio-fw")
        .join(dir)
        .join("src/main.rs")
}

// ---- dongle (BC840M, board v3) -------------------------------------------------------------------------------

/// pad -> GPIO name from the pin audit table in `pcb/receiver/tools/check.py` (`"G7": ("P0.05", ...`).
fn audit_table() -> HashMap<String, String> {
    let text = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pcb/receiver/tools/check.py"),
    )
    .unwrap();
    let start = text.find("DS = {").unwrap();
    let body = &text[start..];
    let body = &body[..body.find("DS.update").unwrap()];
    let mut map = HashMap::new();
    for part in body.split("\"").collect::<Vec<_>>().windows(4) {
        // pattern: `"G7": ("P0.05", ...`: pad, `: (`, name
        if part[1].starts_with(": (") && part[0].len() <= 2 {
            map.insert(part[0].trim().to_string(), part[2].to_string());
        }
    }
    map
}

#[test]
fn dongle_pins_match_the_v3_board() {
    use radio_link::pins::dongle as d;
    let board = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pcb/receiver");
    let nets = nets_of(&board.join("fab/netlist.md"), "U1");
    let mut pad_net: HashMap<String, String> = HashMap::new();
    for (net, pins) in &nets {
        for pin in pins {
            pad_net.insert(pin.clone(), net.clone());
        }
    }
    let audit = audit_table();
    assert!(audit.len() >= 15, "audit table parsed: {audit:?}");
    for (pad, net, pin) in d::PADS {
        assert_eq!(
            pad_net.get(pad).map(String::as_str),
            Some(net),
            "pad {pad} net"
        );
        // Fanstel's name for the pad (check.py): "D+", "VBUS" ... or the GPIO name.
        let name = &audit[pad];
        let ok = name == pin;
        assert!(ok, "pad {pad}: audit says {name}, constants say {pin}");
    }
    // The constants, by pad.
    let by_pad = |pad: &str| d::PADS.iter().find(|p| p.0 == pad).unwrap().2;
    assert_eq!(by_pad("G7"), gpio(d::LED));
    assert_eq!(by_pad("G1"), gpio(d::BUTTON));
    assert_eq!(by_pad("B4"), gpio(d::RESET));
    assert_eq!(d::UICR_PSELRESET, u32::from(d::RESET.1));
    // Every module pad with a net is in the table (nothing else is wired), and the open pins stay open.
    let wired: std::collections::BTreeSet<&str> = pad_net
        .keys()
        .map(String::as_str)
        .filter(|p| pad_net[*p] != "GND")
        .collect();
    let known: std::collections::BTreeSet<&str> = d::PADS.iter().map(|p| p.0).collect();
    assert_eq!(wired, known, "module pads with a net vs the table");
    for open in ["D2", "E2", "F6", "F7", "A6"] {
        assert!(
            !pad_net.contains_key(open),
            "{open} must stay open (NFC, 32 kHz, DCCH)"
        );
    }
    // The firmware takes exactly these pins.
    let main = fs::read_to_string(fw_src("receiver")).unwrap();
    assert!(
        main.contains(&format!("p.P{}_{:02}", d::LED.0, d::LED.1)),
        "LED pin in receiver main.rs"
    );
    assert!(
        main.contains(&format!("p.P{}_{:02}", d::BUTTON.0, d::BUTTON.1)),
        "button pin in receiver main.rs"
    );
}
