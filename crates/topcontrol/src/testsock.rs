//! Opt-in test hook (Unix): with `TOPCONTROL_TEST_SOCKET=<path>` set, the app
//! listens on that Unix socket for one-line commands and runs them through
//! the same Slint callbacks a click runs. Used to test the GUI against the
//! DAC without synthetic input (for example while the session is locked).
//! Off unless the variable is set; the socket is created mode 0600.
//!
//! Commands: `state`, `step N`, `volume DB`, `mute`, `power`,
//! `set KEY INDEX` (the keys `Dac.set` takes), `balance DB`,
//! `limits FLOOR CEILING`, `jump DB` (turn the jump limit on at DB, as the
//! Settings switch and number field do), `jump-off` (open the confirmation,
//! as turning the switch off does), `jump-off-confirm`, `jump-off-cancel`,
//! `scene-save NAME FIELDS` (FIELDS: letters
//! v i o p f b l d for volume, input, output, PEQ, filters, balance,
//! polarity, display), `scene-apply N`, `scene-delete N`,
//! `prefs KEYS(0|1) STEP(1|2) HOLD(0|1)`, `sleep`, `wake`, `show`, `hide`, `settings`,
//! `size W H`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread;

use anyhow::{Result, anyhow};
use slint::ComponentHandle;
use tracing::{info, warn};

use crate::{Dac, app, ui};

pub fn spawn() -> Result<()> {
    let Some(path) = std::env::var_os("TOPCONTROL_TEST_SOCKET").map(PathBuf::from) else {
        return Ok(());
    };
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    warn!(path = %path.display(), "test socket enabled");
    thread::Builder::new()
        .name("test-socket".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let mut out = match conn.try_clone() {
                    Ok(o) => o,
                    Err(_) => continue,
                };
                for line in BufReader::new(conn).lines().map_while(Result::ok) {
                    let reply = match run(line.trim()) {
                        Ok(r) => r,
                        Err(e) => format!("error: {e:#}"),
                    };
                    if writeln!(out, "{reply}").is_err() {
                        break;
                    }
                }
            }
        })?;
    Ok(())
}

fn arg<T: std::str::FromStr>(it: &mut std::str::SplitWhitespace<'_>, what: &str) -> Result<T> {
    it.next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("{what} missing or invalid"))
}

fn run(line: &str) -> Result<String> {
    info!(%line, "test socket");
    let mut it = line.split_whitespace();
    let cmd = it.next().unwrap_or("");
    match cmd {
        "state" => return Ok(state()),
        "step" => {
            let n: i32 = arg(&mut it, "N")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_step(n));
        }
        "volume" => {
            let db: f32 = arg(&mut it, "DB")?;
            // Same path as a slider release: number the request so the
            // window shows it until the device thread has handled it.
            ui::with(move |w| {
                let g = w.main.global::<Dac>();
                let seq = g.get_volume_sent() + 1;
                g.set_volume_sent(seq);
                g.set_volume_request(db);
                g.invoke_set_volume(db, seq);
            });
        }
        "mute" => ui::with(|w| w.main.global::<Dac>().invoke_toggle_mute()),
        "power" => ui::with(|w| w.main.global::<Dac>().invoke_toggle_power()),
        "set" => {
            let key: String = arg(&mut it, "KEY")?;
            let i: i32 = arg(&mut it, "INDEX")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_set(key.into(), i));
        }
        "balance" => {
            let db: f32 = arg(&mut it, "DB")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_set_balance(db));
        }
        "limits" => {
            let f: f32 = arg(&mut it, "FLOOR")?;
            let c: f32 = arg(&mut it, "CEILING")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_limits_changed(f, c));
        }
        "jump" => {
            let db: f32 = arg(&mut it, "DB")?;
            ui::with(move |w| w.settings.global::<Dac>().invoke_jump_set(db));
        }
        "jump-off" => ui::with(|w| w.settings.global::<Dac>().invoke_ask_jump_off()),
        "jump-off-confirm" => ui::with(|w| w.jump_off.invoke_confirm()),
        "jump-off-cancel" => ui::with(|w| w.jump_off.invoke_cancel()),
        "scene-save" => {
            let name: String = arg(&mut it, "NAME")?;
            let fields: String = arg(&mut it, "FIELDS")?;
            ui::with(move |w| {
                let d = &w.scene;
                d.set_name(name.into());
                d.set_volume(fields.contains('v'));
                d.set_input(fields.contains('i'));
                d.set_output(fields.contains('o'));
                d.set_peq(fields.contains('p'));
                d.set_filters(fields.contains('f'));
                d.set_balance(fields.contains('b'));
                d.set_polarity(fields.contains('l'));
                d.set_brightness(fields.contains('d'));
                d.invoke_save();
            });
        }
        "scene-apply" => {
            let n: i32 = arg(&mut it, "N")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_apply_scene(n));
        }
        "scene-delete" => {
            let n: i32 = arg(&mut it, "N")?;
            ui::with(move |w| w.main.global::<Dac>().invoke_delete_scene(n));
        }
        "prefs" => {
            let keys: u8 = arg(&mut it, "KEYS")?;
            let step: i32 = arg(&mut it, "STEP")?;
            let hold: u8 = arg(&mut it, "HOLD")?;
            ui::with(move |w| {
                let g = w.settings.global::<Dac>();
                g.set_keys_enabled(keys == 1);
                g.set_key_step_index(if step == 2 { 1 } else { 0 });
                g.set_hold_enabled(hold == 1);
                g.invoke_prefs_changed();
            });
        }
        // What logind's PrepareForSleep(true/false) sends.
        "sleep" => app().send(crate::device::Cmd::Sleep),
        "wake" => app().send(crate::device::Cmd::Wake),
        "show" => ui::show_main(),
        "hide" => ui::with(|w| {
            let _ = w.main.hide();
        }),
        "settings" => ui::show_settings(),
        "size" => {
            let wd: f32 = arg(&mut it, "W")?;
            let h: f32 = arg(&mut it, "H")?;
            ui::with(move |w| w.main.window().set_size(slint::LogicalSize::new(wd, h)));
        }
        other => return Err(anyhow!("unknown command {other:?}")),
    }
    Ok("ok".into())
}

fn state() -> String {
    let snap = app().snap.lock().expect("snap").clone();
    let lim = snap.dac.limits.unwrap_or_default();
    let mut out = format!(
        "status={:?} note={:?} limits={}..{} jump={} keys={:?} hold={:?} prefs={:?}",
        snap.status(),
        snap.dac.note,
        lim.floor_db,
        lim.ceiling_db,
        match lim.max_raise() {
            Some(db) => format!("{db}"),
            None => format!("off({})", lim.max_jump_db),
        },
        snap.audio.keys,
        snap.audio.hold,
        snap.prefs
    );
    if let Some(s) = &snap.dac.settings {
        out += &format!(
            " vol={} muted={} powered={} input={} output={} peq={} pcm={} dsd={} balance={} polarity={} bright={} mode={} level={} autooff={} dim={}",
            s.volume.db(),
            s.muted,
            s.powered,
            s.input,
            s.output,
            s.peq,
            s.pcm_filter,
            s.dsd_filter,
            s.balance.db(),
            s.polarity,
            s.screen_brightness,
            s.decode_mode,
            s.output_level,
            s.auto_power_timeout,
            s.dim_screen_timeout
        );
    }
    out += &format!(
        " scenes={} volume_ack={}",
        snap.scenes.len(),
        snap.dac.volume_ack
    );
    out
}
