//! Apple's on-device model for Do (`on_device.swift`). `control_model.rs` has
//! the other one, which the person can download.

use clipy_local_act::Picker;

/// None: not on this computer, or Apple Intelligence is off.
#[cfg(target_os = "macos")]
pub(super) fn picker() -> Option<Picker> {
    use clipy_local_act::Controls;
    use std::ffi::{c_char, CString};

    extern "C" {
        fn clipy_fm_available() -> bool;
        fn clipy_fm_ready(instructions: *const c_char);
        fn clipy_fm_pick(instructions: *const c_char, said: *const c_char, ms: i32) -> i32;
    }

    /// The engine waits this long for it too.
    const WAIT_MS: i32 = clipy_local_act::PICK_TIMEOUT.as_millis() as i32;

    struct Apple;
    impl clipy_local_act::Picks for Apple {
        fn ready(&self, controls: &Controls) {
            let text = controls.instructions().map(CString::new);
            if let Some(Ok(text)) = text {
                // SAFETY: a string that outlives the call, which copies it.
                unsafe { clipy_fm_ready(text.as_ptr()) }
            }
        }

        fn pick(&self, controls: &Controls, said: &str) -> Option<u32> {
            let text = CString::new(controls.instructions()?).ok()?;
            let said = CString::new(said).ok()?;
            // SAFETY: both outlive the call, which copies them.
            let number = unsafe { clipy_fm_pick(text.as_ptr(), said.as_ptr(), WAIT_MS) };
            u32::try_from(number).ok()
        }
    }

    // SAFETY: takes and keeps nothing.
    unsafe { clipy_fm_available() }.then(|| Picker(std::sync::Arc::new(Apple)))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn picker() -> Option<Picker> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn the_model_on_this_mac_picks_from_a_list() {
        // Not every Mac has it, or has it turned on.
        let Some(picker) = super::picker() else { return };
        let control = |(number, role, name): (u32, &str, &str)| clipy_local_act::Control {
            number,
            role: role.into(),
            name: name.into(),
        };
        let list = clipy_local_act::Controls(
            [(4, "AXButton", "Upgrade to Pro"), (7, "AXButton", "New time entry"), (9, "AXLink", "Pricing")]
                .map(control)
                .into(),
        );
        picker.0.ready(&list);
        std::thread::sleep(std::time::Duration::from_millis(800));
        for warm in [true, false] {
            let start = std::time::Instant::now();
            let picked = picker.0.pick(&list, "create new time entry");
            println!("prepared {warm}: {picked:?} in {:?}", start.elapsed());
            // Too slow is an answer too: the planner takes over then.
            assert!(matches!(picked, Some(7) | None));
        }
    }
}
