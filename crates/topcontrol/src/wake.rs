//! System sleep (macOS and Windows), without OS hooks: threads don't run
//! while the machine sleeps, so a tick that took far longer than asked on
//! the wall clock means it slept. Then the device thread reconnects from
//! scratch (`Cmd::Wake`), as after logind's resume signal on Linux.

use std::time::Duration;

const TICK: Duration = Duration::from_secs(2);
/// How far past the tick the wall clock may move before it counts as a
/// sleep. Scheduler delays and NTP slewing stay far below this; a forward
/// clock step past it costs one needless reconnect.
const SLACK: Duration = Duration::from_secs(5);

/// `wall` is how far the wall clock moved during one tick; `None` when it
/// went backwards (a clock step back): not a sleep.
pub fn slept(wall: Option<Duration>, tick: Duration) -> bool {
    wall.is_some_and(|w| w > tick + SLACK)
}

#[cfg(any(target_os = "macos", windows))]
pub fn spawn(dev: crate::device::Handle) -> anyhow::Result<()> {
    use std::time::SystemTime;
    std::thread::Builder::new()
        .name("wake".into())
        .spawn(move || {
            let mut before = SystemTime::now();
            loop {
                std::thread::sleep(TICK);
                let now = SystemTime::now();
                if slept(now.duration_since(before).ok(), TICK) {
                    tracing::info!("the system slept: reconnecting");
                    dev.send(crate::device::Cmd::Wake);
                }
                before = now;
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_tick_is_not_a_sleep() {
        assert!(!slept(Some(Duration::from_millis(2030)), TICK));
        assert!(!slept(Some(Duration::from_secs(6)), TICK));
    }

    #[test]
    fn a_long_gap_is_a_sleep() {
        assert!(slept(Some(Duration::from_secs(600)), TICK));
    }

    #[test]
    fn a_clock_step_back_is_not() {
        assert!(!slept(None, TICK));
    }
}
