//! Is the cable in? The charger's PGOOD is the only sign the board has, and it is not a perfect one.
//!
//! The wireless board starts USB or not at all, decided at power-up, and restarts when the cable changes. PGOOD can
//! come late or come and go: a supply that rises slowly, or one that sags under the load (a hub port) to near the
//! cell's voltage, where the charger no longer calls it good. So power-up watches the pin for a while, a board on
//! the cell restarts on an intermittent signal too, and a board running USB does not leave it on a short gap, nor
//! while the host is talking to it (a configured, awake bus proves the cable better than the pin does).

/// Power-up watches PGOOD this long, one reading a millisecond, before it decides there is no cable. The charger's
/// own deglitch is about 1 ms; the rest is margin for a slow supply.
pub const BOOT_WATCH_MS: u32 = 50;
/// On the cell: this long after the first sign of USB power, the next sign restarts the board as a USB keyboard.
pub const PLUG_MS: u32 = 100;
/// The cable is gone only after this long without any sign of it. Signs closer together than this count as one.
pub const UNPLUG_MS: u32 = 500;

/// At power-up: is there USB power? True at the first reading that says so. `present(ms)` reads PGOOD; the caller
/// waits one millisecond between readings.
pub fn at_boot(mut present: impl FnMut(u32) -> bool) -> bool {
    (0..=BOOT_WATCH_MS).any(&mut present)
}

/// What [`Cable::step`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// The cable to plan power by: what the board booted with, until a change is certain.
    pub present: bool,
    /// The cable changed: restart as the other keyboard.
    pub restart: bool,
}

/// The cable while running.
#[derive(Clone, Copy, Debug)]
pub struct Cable {
    /// The chip started USB.
    usb_boot: bool,
    /// The first and latest reading of the current disagreement with `usb_boot`.
    changed: Option<(u32, u32)>,
}

impl Cable {
    pub const fn new(usb_boot: bool) -> Self {
        Self {
            usb_boot,
            changed: None,
        }
    }

    /// `pgood`: PGOOD says USB power. `host`: the host has the device configured and the bus is not suspended (an
    /// unplugged bus goes idle, which reads as suspended).
    pub fn step(&mut self, now: u32, pgood: bool, host: bool) -> Seen {
        let restart = if self.usb_boot {
            if pgood || host {
                self.changed = None;
                false
            } else {
                let (since, _) = *self.changed.get_or_insert((now, now));
                now.wrapping_sub(since) >= UNPLUG_MS
            }
        } else if pgood {
            let since = match self.changed {
                Some((since, last)) if now.wrapping_sub(last) < UNPLUG_MS => since,
                _ => now,
            };
            self.changed = Some((since, now));
            now.wrapping_sub(since) >= PLUG_MS
        } else {
            false
        };
        Seen {
            present: self.usb_boot != restart,
            restart,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_waits_for_a_late_pgood() {
        assert!(at_boot(|_| true));
        assert!(at_boot(|ms| ms >= 30));
        assert!(at_boot(|ms| ms == BOOT_WATCH_MS));
    }

    #[test]
    fn boot_without_a_cable_is_the_cell() {
        let mut reads = 0;
        assert!(!at_boot(|_| {
            reads += 1;
            false
        }));
        assert_eq!(reads, BOOT_WATCH_MS + 1);
    }

    /// The first time, from 0, that `step` asks for a restart.
    fn restart_at(mut c: Cable, until: u32, pin: impl Fn(u32) -> bool, host: bool) -> Option<u32> {
        (0..until).find(|&t| c.step(t, pin(t), host).restart)
    }

    #[test]
    fn plugging_in_restarts() {
        assert_eq!(
            restart_at(Cable::new(false), 5000, |_| true, false),
            Some(PLUG_MS)
        );
        assert_eq!(restart_at(Cable::new(false), 5000, |_| false, false), None);
    }

    #[test]
    fn a_flickering_pgood_still_restarts() {
        let t = restart_at(Cable::new(false), 5000, |t| t % 90 < 10, false);
        assert!(t.is_some_and(|t| t < 300), "{t:?}");
    }

    #[test]
    fn one_glitch_does_not_restart() {
        assert_eq!(
            restart_at(Cable::new(false), 5000, |t| t == 7 || t == 2000, false),
            None
        );
    }

    #[test]
    fn unplugging_restarts_after_the_gap() {
        assert_eq!(
            restart_at(Cable::new(true), 5000, |_| false, false),
            Some(UNPLUG_MS)
        );
    }

    #[test]
    fn a_sagging_supply_does_not_drop_usb() {
        let mut c = Cable::new(true);
        for t in 0..5000 {
            let s = c.step(t, t % 400 < 1, false);
            assert_eq!(
                s,
                Seen {
                    present: true,
                    restart: false
                }
            );
        }
    }

    #[test]
    fn a_talking_host_outvotes_the_pin() {
        assert_eq!(restart_at(Cable::new(true), 5000, |_| false, true), None);
    }

    #[test]
    fn the_clock_may_wrap() {
        let mut c = Cable::new(true);
        let start = u32::MAX - 100;
        assert!(!c.step(start, false, false).restart);
        assert!(c.step(start.wrapping_add(UNPLUG_MS), false, false).restart);
    }
}
