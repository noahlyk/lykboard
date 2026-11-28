// Key table generator, shared by build.rs and tests/keygen.rs (std only; not part of the no_std library).
//
// Reads libhmk-analog.json (mux/ADC table from pcb/tools/generate.py) and layout.json (key ids and legends from
// layout/layout.html) and emits Rust constants. Every rule the firmware relies on is checked here, so a board change
// that breaks one fails the build instead of producing a keyboard that reads the wrong keys.

#![allow(dead_code)]

use serde_json::Value;
use std::fmt::Write as _;

/// Number of mux select lines and channels per mux (SN74LV4051A: 3 selects, 8 channels).
pub const SELECT_LINES: usize = 3;
pub const MUX_CHANNELS: usize = 1 << SELECT_LINES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub port: u8, // b'A'..=b'K'
    pub pin: u8,  // 0..=15
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub pin: Pin,
    pub adc: u8,     // 1..=3
    pub channel: u8, // ADC channel number
}

#[derive(Clone, Debug)]
pub struct Table {
    pub mcu: String,
    pub hse_hz: u32,
    pub key_ids: Vec<String>,
    pub legends: Vec<(String, String)>,
    /// slots[key index] = (mux, channel)
    pub slots: Vec<(u8, u8)>,
    /// matrix[mux][channel] = key number (1-based), 0 = spare
    pub matrix: Vec<Vec<u8>>,
    pub inputs: Vec<Input>,
    pub select: Vec<Pin>,
    pub boot_key: usize,
    pub spares: Vec<(u8, u8)>,
}

/// "A6", "PA6" or "PA6-something" -> Pin.
pub fn parse_pin(s: &str) -> Result<Pin, String> {
    let s = s.split('-').next().unwrap_or("");
    let s = s.strip_prefix('P').filter(|r| r.len() >= 2).unwrap_or(s);
    let mut chars = s.chars();
    let port = chars
        .next()
        .ok_or_else(|| format!("empty pin name {s:?}"))?;
    if !port.is_ascii_uppercase() || port > 'K' {
        return Err(format!("bad port in pin {s:?}"));
    }
    let pin: u8 = chars
        .as_str()
        .parse()
        .map_err(|_| format!("bad pin number in {s:?}"))?;
    if pin > 15 {
        return Err(format!("pin number out of range in {s:?}"));
    }
    Ok(Pin {
        port: port as u8,
        pin,
    })
}

/// "ADC1_IN6" -> (1, 6).
pub fn parse_adc(s: &str) -> Result<(u8, u8), String> {
    let rest = s
        .strip_prefix("ADC")
        .ok_or_else(|| format!("bad ADC name {s:?}"))?;
    let (n, ch) = rest
        .split_once("_IN")
        .ok_or_else(|| format!("bad ADC name {s:?}"))?;
    let n: u8 = n.parse().map_err(|_| format!("bad ADC number in {s:?}"))?;
    let ch: u8 = ch
        .parse()
        .map_err(|_| format!("bad ADC channel in {s:?}"))?;
    if !(1..=3).contains(&n) || ch > 18 {
        return Err(format!("ADC out of range in {s:?}"));
    }
    Ok((n, ch))
}

/// ADC channel of a GPIO pin on the STM32F72x/73x in LQFP100 and the ADCs that reach it (bit n-1 = ADCn).
/// Source: DS11853 Rev 7 Table 10 (as transcribed in pcb/BUILD-REPORT.md section 1: "ADC3 only reaches
/// PA0-PA3 / PC0-PC3 on LQFP100"; PA4-PA7, PB0, PB1, PC4, PC5 are ADC12 only). Port F (ADC3_IN4..IN9, IN14, IN15)
/// does not exist on LQFP100.
pub const fn adc_channel_of(pin: Pin) -> Option<(u8, u8)> {
    const ADC123: u8 = 0b111;
    const ADC12: u8 = 0b011;
    match (pin.port, pin.pin) {
        (b'A', p @ 0..=3) => Some((p, ADC123)),
        (b'A', p @ 4..=7) => Some((p, ADC12)),
        (b'B', p @ 0..=1) => Some((8 + p, ADC12)),
        (b'C', p @ 0..=3) => Some((10 + p, ADC123)),
        (b'C', p @ 4..=5) => Some((10 + p, ADC12)),
        _ => None,
    }
}

fn arr<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    v.as_array()
        .ok_or_else(|| format!("{what} is not an array"))
}

fn string(v: &Value, what: &str) -> Result<String, String> {
    v.as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{what} is not a string"))
}

pub fn parse(analog_json: &str, layout_json: &str) -> Result<Table, String> {
    let a: Value =
        serde_json::from_str(analog_json).map_err(|e| format!("libhmk-analog.json: {e}"))?;
    let l: Value = serde_json::from_str(layout_json).map_err(|e| format!("layout.json: {e}"))?;

    // --- layout: key ids and legends, key number = index + 1
    let keys = arr(&l["keys"], "layout.keys")?;
    let mut key_ids = Vec::new();
    let mut legends = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        let id = string(&k["id"], &format!("layout.keys[{i}].id"))?;
        if id.is_empty() || !id.is_ascii() {
            return Err(format!(
                "layout key {i} has an empty or non-ASCII id {id:?}"
            ));
        }
        if key_ids.contains(&id) {
            return Err(format!("duplicate key id {id:?} in layout.json"));
        }
        let base = k["base"].as_str().unwrap_or("").to_owned();
        let fnl = k["fn"].as_str().unwrap_or("").to_owned();
        key_ids.push(id);
        legends.push((base, fnl));
    }
    if let Some(count) = l["count"].as_u64()
        && count as usize != key_ids.len()
    {
        return Err(format!(
            "layout.json count {count} != {} keys listed",
            key_ids.len()
        ));
    }
    let n = key_ids.len();
    if n == 0 || n > 255 {
        return Err(format!("unsupported key count {n}"));
    }

    // --- mux table
    let mux = &a["mux"];
    let select = arr(&mux["select"], "mux.select")?
        .iter()
        .map(|v| string(v, "mux.select[]").and_then(|s| parse_pin(&s)))
        .collect::<Result<Vec<_>, _>>()?;
    if select.len() != SELECT_LINES {
        return Err(format!(
            "expected {SELECT_LINES} mux select pins, got {}",
            select.len()
        ));
    }
    if select.iter().any(|p| p.port != select[0].port) {
        return Err(
            "mux select pins must share one GPIO port (the scan writes them with one BSRR store)"
                .into(),
        );
    }
    let mut sel_pins: Vec<u8> = select.iter().map(|p| p.pin).collect();
    sel_pins.sort_unstable();
    sel_pins.dedup();
    if sel_pins.len() != SELECT_LINES {
        return Err("mux select pins are not distinct".into());
    }

    let input_pins = arr(&mux["input"], "mux.input")?
        .iter()
        .map(|v| string(v, "mux.input[]").and_then(|s| parse_pin(&s)))
        .collect::<Result<Vec<_>, _>>()?;
    let adcs = arr(&mux["adc"], "mux.adc")?
        .iter()
        .map(|v| string(v, "mux.adc[]").and_then(|s| parse_adc(&s)))
        .collect::<Result<Vec<_>, _>>()?;
    let matrix_v = arr(&mux["matrix"], "mux.matrix")?;
    let n_mux = input_pins.len();
    if n_mux == 0 || adcs.len() != n_mux || matrix_v.len() != n_mux {
        return Err(format!(
            "mux.input ({}), mux.adc ({}) and mux.matrix ({}) must have the same length",
            n_mux,
            adcs.len(),
            matrix_v.len()
        ));
    }

    let mut inputs = Vec::new();
    for (m, (pin, (adc, ch))) in input_pins.iter().zip(&adcs).enumerate() {
        let (want_ch, mask) = adc_channel_of(*pin).ok_or_else(|| {
            format!(
                "mux {m} input P{}{} is not an ADC pin",
                pin.port as char, pin.pin
            )
        })?;
        if want_ch != *ch {
            return Err(format!(
                "mux {m}: P{}{} is ADC channel {want_ch}, table says ADC{adc}_IN{ch}",
                pin.port as char, pin.pin
            ));
        }
        if mask & (1 << (adc - 1)) == 0 {
            return Err(format!(
                "mux {m}: ADC{adc} cannot reach P{}{}",
                pin.port as char, pin.pin
            ));
        }
        if select.contains(pin) {
            return Err(format!("mux {m} input is also a select pin"));
        }
        inputs.push(Input {
            pin: *pin,
            adc: *adc,
            channel: *ch,
        });
    }
    for i in 0..n_mux {
        for j in 0..i {
            if inputs[i].pin == inputs[j].pin {
                return Err(format!("mux {i} and mux {j} share an input pin"));
            }
            if (inputs[i].adc, inputs[i].channel) == (inputs[j].adc, inputs[j].channel) {
                return Err(format!(
                    "mux {i} and mux {j} share ADC{}_IN{}",
                    inputs[i].adc, inputs[i].channel
                ));
            }
        }
    }

    let mut matrix = Vec::new();
    let mut slots = vec![None; n];
    let mut spares = Vec::new();
    for (m, row) in matrix_v.iter().enumerate() {
        let row = arr(row, &format!("mux.matrix[{m}]"))?;
        if row.len() != MUX_CHANNELS {
            return Err(format!(
                "mux.matrix[{m}] has {} channels, expected {MUX_CHANNELS}",
                row.len()
            ));
        }
        let mut out = Vec::new();
        for (c, v) in row.iter().enumerate() {
            let k = v
                .as_u64()
                .ok_or_else(|| format!("mux.matrix[{m}][{c}] is not a number"))?
                as usize;
            if k == 0 {
                spares.push((m as u8, c as u8));
            } else if k > n {
                return Err(format!(
                    "mux.matrix[{m}][{c}] = key {k}, but layout.json has {n} keys"
                ));
            } else if let Some((pm, pc)) = slots[k - 1] {
                return Err(format!(
                    "key {k} appears twice in the mux matrix ([{pm}][{pc}] and [{m}][{c}])"
                ));
            } else {
                slots[k - 1] = Some((m as u8, c as u8));
            }
            out.push(k as u8);
        }
        matrix.push(out);
    }
    let slots = slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            s.ok_or_else(|| format!("key {} ({}) is not in the mux matrix", i + 1, key_ids[i]))
        })
        .collect::<Result<Vec<_>, _>>()?;

    // --- bootloader key: read by the bootloader with the selects undriven (pull-downs -> channel 0)
    let bk = &a["bootloader_key"];
    let bk_id = string(&bk["id"], "bootloader_key.id")?;
    let boot_key = key_ids
        .iter()
        .position(|k| *k == bk_id)
        .ok_or_else(|| format!("bootloader key {bk_id} is not in layout.json"))?;
    let (bm, bc) = (bk["mux"].as_u64(), bk["channel"].as_u64());
    if (bm, bc)
        != (
            Some(slots[boot_key].0 as u64),
            Some(slots[boot_key].1 as u64),
        )
    {
        return Err(format!(
            "bootloader_key mux/channel disagree with the matrix entry of {bk_id}"
        ));
    }
    if slots[boot_key].1 != 0 {
        return Err(
            "the bootloader key must be on mux channel 0 (selects held low by pull-downs at reset)"
                .into(),
        );
    }
    if let Some(s) = bk["input"].as_str()
        && parse_pin(s)? != inputs[slots[boot_key].0 as usize].pin
    {
        return Err(format!(
            "bootloader_key.input {s} is not the input of mux {}",
            slots[boot_key].0
        ));
    }

    let hse_hz = a["hse_hz"].as_u64().ok_or("hse_hz missing")? as u32;
    let mcu = string(&a["mcu"], "mcu")?;
    if !mcu.starts_with("STM32F723") {
        return Err(format!(
            "firmware is written for the STM32F723, board says {mcu}"
        ));
    }

    Ok(Table {
        mcu,
        hse_hz,
        key_ids,
        legends,
        slots,
        matrix,
        inputs,
        select,
        boot_key,
        spares,
    })
}

/// FNV-1a over everything that decides which physical sensor a key index reads. Stored in the calibration page:
/// a page written for another mux mapping is rejected instead of being applied to the wrong keys.
pub fn table_hash(t: &Table) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut eat = |b: u8| {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    };
    for (id, (m, c)) in t.key_ids.iter().zip(&t.slots) {
        id.bytes().for_each(&mut eat);
        eat(0);
        eat(*m);
        eat(*c);
    }
    for i in &t.inputs {
        for b in [i.pin.port, i.pin.pin, i.adc, i.channel] {
            eat(b);
        }
    }
    h
}

/// Per ADC (1..=3), the mux indices it converts, in conversion order.
pub fn adc_sequences(t: &Table) -> [Vec<u8>; 3] {
    let mut seq: [Vec<u8>; 3] = Default::default();
    for (m, i) in t.inputs.iter().enumerate() {
        seq[(i.adc - 1) as usize].push(m as u8);
    }
    seq
}

fn pin_lit(p: Pin) -> String {
    format!("GpioPin {{ port: b'{}', pin: {} }}", p.port as char, p.pin)
}

pub fn render(t: &Table) -> String {
    let n = t.key_ids.len();
    let seq = adc_sequences(t);
    let max_seq = seq.iter().map(Vec::len).max().unwrap_or(0);
    let mut s = String::new();
    let w = &mut s;
    writeln!(w, "// @generated by common/build.rs from pcb/kicad/libhmk-analog.json and pcb/layout.json. Do not edit.").unwrap();
    writeln!(w, "pub const MCU: &str = {:?};", t.mcu).unwrap();
    writeln!(w, "pub const HSE_HZ: u32 = {};", t.hse_hz).unwrap();
    writeln!(w, "pub const NUM_KEYS: usize = {n};").unwrap();
    writeln!(w, "pub const NUM_MUX: usize = {};", t.inputs.len()).unwrap();
    writeln!(w, "pub const MUX_CHANNELS: usize = {MUX_CHANNELS};").unwrap();
    writeln!(w, "pub const TABLE_HASH: u32 = 0x{:08x};", table_hash(t)).unwrap();
    writeln!(w, "pub const BOOT_KEY: usize = {};", t.boot_key).unwrap();

    writeln!(w, "pub const KEY_IDS: [&str; NUM_KEYS] = [").unwrap();
    for id in &t.key_ids {
        writeln!(w, "    {id:?},").unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(w, "pub const KEY_LEGENDS: [(&str, &str); NUM_KEYS] = [").unwrap();
    for (b, f) in &t.legends {
        writeln!(w, "    ({b:?}, {f:?}),").unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(w, "pub const KEY_SLOTS: [MuxSlot; NUM_KEYS] = [").unwrap();
    for (m, c) in &t.slots {
        writeln!(w, "    MuxSlot {{ mux: {m}, channel: {c} }},").unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(
        w,
        "/// [mux][channel] -> key index (0-based); None = spare channel (tied to GND)."
    )
    .unwrap();
    writeln!(
        w,
        "pub const SCAN_MATRIX: [[Option<u8>; MUX_CHANNELS]; NUM_MUX] = ["
    )
    .unwrap();
    for row in &t.matrix {
        let cells: Vec<String> = row
            .iter()
            .map(|&k| {
                if k == 0 {
                    "None".into()
                } else {
                    format!("Some({})", k - 1)
                }
            })
            .collect();
        writeln!(w, "    [{}],", cells.join(", ")).unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(
        w,
        "pub const SPARE_SLOTS: [MuxSlot; {}] = [",
        t.spares.len()
    )
    .unwrap();
    for (m, c) in &t.spares {
        writeln!(w, "    MuxSlot {{ mux: {m}, channel: {c} }},").unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(w, "pub const MUX_INPUTS: [AdcInput; NUM_MUX] = [").unwrap();
    for i in &t.inputs {
        writeln!(
            w,
            "    AdcInput {{ pin: {}, adc: {}, channel: {} }},",
            pin_lit(i.pin),
            i.adc,
            i.channel
        )
        .unwrap();
    }
    writeln!(w, "];").unwrap();

    writeln!(w, "/// Mux select pins, bit 0 (A) first.").unwrap();
    writeln!(
        w,
        "pub const SELECT_PINS: [GpioPin; {}] = [{}];",
        t.select.len(),
        t.select
            .iter()
            .map(|p| pin_lit(*p))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();

    writeln!(w, "pub const MAX_ADC_SEQ: usize = {max_seq};").unwrap();
    writeln!(
        w,
        "/// Number of mux inputs each ADC (ADC1, ADC2, ADC3) converts per select step."
    )
    .unwrap();
    writeln!(
        w,
        "pub const ADC_SEQ_LEN: [usize; 3] = [{}, {}, {}];",
        seq[0].len(),
        seq[1].len(),
        seq[2].len()
    )
    .unwrap();
    writeln!(
        w,
        "/// Per ADC, the mux indices in conversion order (0xFF = unused slot)."
    )
    .unwrap();
    writeln!(w, "pub const ADC_SEQ: [[u8; MAX_ADC_SEQ]; 3] = [").unwrap();
    for sq in &seq {
        let cells: Vec<String> = (0..max_seq)
            .map(|i| sq.get(i).map_or_else(|| "0xFF".into(), |m| m.to_string()))
            .collect();
        writeln!(w, "    [{}],", cells.join(", ")).unwrap();
    }
    writeln!(w, "];").unwrap();
    s
}
