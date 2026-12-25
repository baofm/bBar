use std::collections::HashSet;

const TAP_MS: u32 = 300;
const DOUBLE_MS: u32 = 400;

#[derive(Default)]
pub(crate) struct KeyboardGesture {
    gesture: DoubleCtrl,
    global_time: Option<u32>,
}

impl KeyboardGesture {
    #[cfg(windows)]
    pub(crate) fn interrupt(&mut self) {
        self.gesture.interrupt();
    }

    pub(crate) fn key(
        &mut self,
        key: u32,
        down: bool,
        time: u32,
        window: isize,
        global: bool,
        modifier_held: bool,
    ) -> bool {
        if global {
            self.global_time = Some(time);
        } else if self
            .global_time
            .is_some_and(|last| time.wrapping_sub(last) as i32 <= 0)
        {
            // WebView2 can report a key already observed by the low-level hook.
            return false;
        }
        let fired = self.gesture.key(key, down, time, window);
        if modifier_held {
            self.gesture.interrupt();
        }
        fired
    }
}

#[derive(Default)]
pub(crate) struct DoubleCtrl {
    controls: u8,
    other_keys: HashSet<u32>,
    press: Option<(u32, isize)>,
    previous: Option<(u32, isize)>,
}

impl DoubleCtrl {
    pub(crate) fn interrupt(&mut self) {
        self.press = None;
        self.previous = None;
    }

    pub(crate) fn key(&mut self, key: u32, down: bool, time: u32, window: isize) -> bool {
        let control = match key {
            0x11 | 0xa2 => 1,
            0xa3 => 2,
            _ => {
                if down {
                    self.other_keys.insert(key);
                    self.interrupt();
                } else {
                    self.other_keys.remove(&key);
                }
                return false;
            }
        };
        if down {
            if self.controls & control != 0 {
                return false;
            }
            if self.controls != 0 || !self.other_keys.is_empty() {
                self.interrupt();
            } else {
                self.press = Some((time, window));
            }
            self.controls |= control;
            return false;
        }
        if self.controls & control == 0 {
            return false;
        }
        self.controls &= !control;
        let Some((started, target)) = self.press.take() else {
            return false;
        };
        if self.controls != 0 || target != window || time.wrapping_sub(started) > TAP_MS {
            self.interrupt();
            return false;
        }
        if self
            .previous
            .take()
            .is_some_and(|(last, target)| target == window && time.wrapping_sub(last) <= DOUBLE_MS)
        {
            true
        } else {
            self.previous = Some((time, window));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CTRL: u32 = 0xa2;

    fn tap(gesture: &mut DoubleCtrl, time: u32) -> bool {
        assert!(!gesture.key(CTRL, true, time, 1));
        gesture.key(CTRL, false, time.wrapping_add(40), 1)
    }

    #[test]
    fn two_short_taps_trigger_only_once() {
        let mut g = DoubleCtrl::default();
        assert!(!tap(&mut g, 10));
        assert!(tap(&mut g, 160));
        assert!(!tap(&mut g, 300));
        assert!(tap(&mut g, 450));
    }

    #[test]
    fn repeat_or_long_press_is_not_a_double_tap() {
        let mut g = DoubleCtrl::default();
        assert!(!g.key(CTRL, true, 10, 1));
        assert!(!g.key(CTRL, true, 30, 1));
        assert!(!g.key(CTRL, false, 50, 1));
        assert!(!g.key(CTRL, true, 100, 1));
        assert!(!g.key(CTRL, false, 500, 1));
        assert!(!tap(&mut g, 520));
    }

    #[test]
    fn chords_and_held_modifiers_cancel() {
        let mut g = DoubleCtrl::default();
        assert!(!tap(&mut g, 10));
        g.key(CTRL, true, 100, 1);
        g.key(0x43, true, 110, 1);
        g.key(0x43, false, 120, 1);
        assert!(!g.key(CTRL, false, 130, 1));
        assert!(!tap(&mut g, 150));
        g.key(0xa0, true, 220, 1);
        assert!(!tap(&mut g, 230));
        assert!(!tap(&mut g, 320));
        g.key(0xa0, false, 400, 1);
        assert!(!tap(&mut g, 410));
    }

    #[test]
    fn overlapping_left_and_right_controls_are_a_chord() {
        let mut g = DoubleCtrl::default();
        g.key(CTRL, true, 10, 1);
        g.key(0xa3, true, 20, 1);
        assert!(!g.key(CTRL, false, 30, 1));
        assert!(!g.key(0xa3, false, 40, 1));
        assert!(!tap(&mut g, 70));
    }

    #[test]
    fn mouse_or_focus_changes_cancel() {
        let mut g = DoubleCtrl::default();
        assert!(!tap(&mut g, 10));
        g.interrupt();
        assert!(!tap(&mut g, 100));
        g.key(CTRL, true, 180, 2);
        assert!(!g.key(CTRL, false, 210, 2));
        g.key(CTRL, true, 250, 2);
        assert!(!g.key(CTRL, false, 280, 3));
    }

    #[test]
    fn expired_pair_is_not_triggered() {
        let mut g = DoubleCtrl::default();
        assert!(!tap(&mut g, 10));
        assert!(!tap(&mut g, 500));
        assert!(tap(&mut g, 650));
    }

    #[test]
    fn windows_tick_rollover_preserves_interval() {
        let mut g = DoubleCtrl::default();
        assert!(!tap(&mut g, u32::MAX - 90));
        assert!(tap(&mut g, 40));
    }

    #[test]
    fn local_events_work_when_global_hook_does_not_receive_them() {
        let mut g = KeyboardGesture::default();
        for (time, down) in [(10, true), (50, false), (160, true)] {
            assert!(!g.key(CTRL, down, time, 1, false, false));
        }
        assert!(g.key(CTRL, false, 200, 1, false, false));
    }

    #[test]
    fn global_and_delayed_local_events_trigger_only_once() {
        let mut g = KeyboardGesture::default();
        let events = [(10, true), (50, false), (160, true), (200, false)];
        for (index, (time, down)) in events.into_iter().enumerate() {
            assert_eq!(g.key(CTRL, down, time, 1, true, false), index == 3);
        }
        for (time, down) in events {
            assert!(!g.key(CTRL, down, time, 1, false, false));
        }
        assert!(!g.key(CTRL, true, 250, 1, false, false));
        assert!(!g.key(CTRL, false, 290, 1, false, false));
        assert!(!g.key(CTRL, true, 350, 1, false, false));
        assert!(g.key(CTRL, false, 390, 1, false, false));
    }

    #[test]
    fn local_event_deduplication_handles_tick_rollover() {
        let mut g = KeyboardGesture::default();
        assert!(!g.key(CTRL, true, u32::MAX - 50, 1, true, false));
        assert!(!g.key(CTRL, true, u32::MAX - 50, 1, false, false));
        assert!(!g.key(CTRL, false, u32::MAX - 10, 1, false, false));
        assert!(!g.key(CTRL, true, 50, 1, false, false));
        assert!(g.key(CTRL, false, 90, 1, false, false));
    }
}
