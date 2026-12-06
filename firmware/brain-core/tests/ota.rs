//! The app slot an image update writes is the app slot it activates, from any state of the OTA data.

use steno_brain_core::ota::model::OtaData;
use steno_brain_core::ota::{Selected, activation, target};

/// The OTA data after `history` (slots selected one after the other from blank), and the slot that then runs.
fn states() -> Vec<(OtaData, u8)> {
    let mut all = vec![(OtaData::blank(), 0)];
    let mut data = OtaData::blank();
    // What a board sees over its life: updated again and again (each reboot runs what was selected)
    for i in 0..12 {
        let slot = (i + 1) % 2;
        data.set(slot);
        all.push((data, slot));
    }
    // The bootloader fell back: the data says one slot, the other one booted
    let mut d = OtaData::blank();
    d.set(0);
    d.set(1);
    all.push((d, 0));
    let mut d = OtaData::blank();
    d.set(0);
    all.push((d, 1));
    all
}

#[test]
fn the_crates_own_choice_is_the_running_slot_when_the_ota_data_is_blank() {
    // The reason for the plan: with blank OTA data `activate_next_partition` "activates" the slot that is running
    let blank = OtaData::blank();
    assert_eq!(
        blank.next_by_crate(0),
        0,
        "no switch: the update would be written to slot 1 and ignored"
    );
}

#[test]
fn the_slot_written_is_the_slot_activated() {
    for (data, booted) in states() {
        let want = target(booted);
        assert_ne!(want, booted);
        let mut d = data;
        let (steps, n) = activation(d.selected(), want);
        for &slot in &steps[..n] {
            d.set(slot);
        }
        assert_eq!(
            d.selected(),
            Selected::Slot(want),
            "booted {booted}, OTA data {data:?}: steps {:?}",
            &steps[..n]
        );
    }
}

#[test]
fn blank_ota_data_is_never_given_sequence_number_zero() {
    // From blank to slot 1 in one go the crate writes sequence 0 (its `inc` for slot 1 from the factory)
    let mut direct = OtaData::blank();
    direct.set(1);
    assert_eq!(format!("{direct:?}"), "OtaData { seq: [0, 4294967295] }");
    // The plan goes through slot 0 first
    let (steps, n) = activation(Selected::Blank, 1);
    assert_eq!(&steps[..n], [0, 1]);
    let mut planned = OtaData::blank();
    for &s in &steps[..n] {
        planned.set(s);
    }
    assert!(!format!("{planned:?}").contains("[0,") && !format!("{planned:?}").contains(", 0]"));
}

#[test]
fn the_tables_custom_data_subtypes_are_unknown_to_the_crate() {
    // esp-bootloader-esp-idf's `PartitionEntry::partition_type` panics on a data sub-type outside its enum (0 to 6,
    // 0x81 to 0x83): the brain must read the table by raw type and never ask the crate for the type of dict or
    // lexicon (`brain/src/flash.rs`, which is why it does not use `OtaUpdater::new` either)
    use steno_brain_core::partitions::{DICT_SUBTYPE, LEXICON_SUBTYPE};
    for sub in [DICT_SUBTYPE, LEXICON_SUBTYPE] {
        let v = u8::from_str_radix(sub.trim_start_matches("0x"), 16).unwrap();
        assert!(v > 6 && !(0x81..=0x83).contains(&v), "{sub}");
    }
}
