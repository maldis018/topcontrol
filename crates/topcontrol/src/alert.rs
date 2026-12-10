//! "Turn off the jump limit?" as the system's own alert: NSAlert on macOS
//! (a sheet on Settings) and TaskDialog on Windows (owned by Settings).
//! Linux has no system alert to call, so it shows the `JumpOffDialog` window
//! instead (ui::show_jump_off). The heading and body come from that window,
//! so the wording lives in one place.
//!
//! Both systems make the first button the default, so Cancel goes first:
//! Return and Escape cancel, as in the Linux dialog. Anything other than a
//! click on "Turn off" (Escape, closing the alert, a failed alert) counts as
//! Cancel, so the limit stays on.

use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use slint::ComponentHandle;
use tracing::warn;

use crate::{JumpOffDialog, SettingsWindow};

const CANCEL: &str = "Cancel";
const TURN_OFF: &str = "Turn off";

/// Show the alert over Settings. The answer reaches the same `confirm` and
/// `cancel` callbacks as the Linux dialog.
pub fn ask_jump_off(settings: &SettingsWindow, dialog: &JumpOffDialog) {
    let alert = AsyncMessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(dialog.get_heading().as_str())
        .set_description(dialog.get_body().as_str())
        .set_buttons(MessageButtons::OkCancelCustom(
            CANCEL.to_owned(),
            TURN_OFF.to_owned(),
        ))
        .set_parent(&settings.window().window_handle());
    let answer = alert.show();
    let weak = dialog.as_weak();
    let shown = slint::spawn_local(async move {
        let confirmed = turned_off(&answer.await);
        if let Some(d) = weak.upgrade() {
            if confirmed {
                d.invoke_confirm();
            } else {
                d.invoke_cancel();
            }
        }
    });
    if let Err(e) = shown {
        // Without the event loop's executor the alert can't report back;
        // ask with the Slint dialog instead.
        warn!("jump-limit alert: {e}; showing the app's dialog");
        if let Err(e) = dialog.show() {
            warn!("show jump-limit dialog: {e}");
        }
    }
}

fn turned_off(answer: &MessageDialogResult) -> bool {
    matches!(answer, MessageDialogResult::Custom(label) if label == TURN_OFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_turn_off_turns_it_off() {
        assert!(turned_off(&MessageDialogResult::Custom(TURN_OFF.into())));
        for other in [
            MessageDialogResult::Custom(CANCEL.into()),
            MessageDialogResult::Cancel,
            MessageDialogResult::Ok,
            MessageDialogResult::Yes,
            MessageDialogResult::No,
        ] {
            assert!(!turned_off(&other), "{other:?}");
        }
    }
}
