//! Human and JSON rendering.

use std::io::{self, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use topctl_device::{ConnectInfo, DeviceInfo, Incoming, WriteOutcome};
use topctl_proto::command::Setting;
use topctl_proto::command::{dsd_filter_name, name, pcm_filter_name};
use topctl_proto::event::Change;
use topctl_proto::types::version_label;
use topctl_proto::{Event, Message, Settings};

fn out() -> io::StdoutLock<'static> {
    io::stdout().lock()
}

fn print_json(v: &Value) -> Result<()> {
    let mut o = out();
    serde_json::to_writer(&mut o, v)?;
    writeln!(o)?;
    Ok(())
}

fn print_json_pretty(v: &Value) -> Result<()> {
    let mut o = out();
    serde_json::to_writer_pretty(&mut o, v)?;
    writeln!(o)?;
    Ok(())
}

/// Wall-clock milliseconds for a past `Instant`.
fn unix_ms_at(at: Instant) -> u128 {
    unix_ms().saturating_sub(at.elapsed().as_millis())
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Seconds from `start` to `at` (when a frame arrived, not when printed).
fn stamp_at(start: Instant, at: Instant) -> String {
    format!(
        "+{:8.3}s",
        at.saturating_duration_since(start).as_secs_f64()
    )
}

fn stamp(start: Instant) -> String {
    format!("+{:8.3}s", start.elapsed().as_secs_f64())
}

pub fn list(json: bool, devices: &[DeviceInfo]) -> Result<()> {
    if json {
        return print_json_pretty(&serde_json::to_value(devices)?);
    }
    let mut o = out();
    if devices.is_empty() {
        writeln!(o, "no TOPPING E50 II found")?;
    }
    for d in devices {
        writeln!(
            o,
            "{}  {}  interface {}  firmware {}  serial {}",
            d.node,
            if d.is_control { "control" } else { "other  " },
            d.interface.map_or("?".into(), |i| i.to_string()),
            d.firmware_label().unwrap_or_else(|| "?".into()),
            d.serial.as_deref().unwrap_or("?"),
        )?;
    }
    Ok(())
}

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

fn never_or(v: i32, unit: &str) -> String {
    if v == 0 {
        "never".into()
    } else {
        format!("{v} {unit}")
    }
}

pub fn info(json: bool, dev: &DeviceInfo, ci: &ConnectInfo, s: &Settings) -> Result<()> {
    let serial = ci.serial.clone().or_else(|| dev.serial.clone());
    if json {
        return print_json_pretty(&json!({
            "node": dev.node,
            "serial": serial,
            "usb_bcd_device": dev.bcd_device,
            "hardware_version": ci.hardware_version,
            "device_id": ci.device_id,
            "versions": {
                "mcu": s.versions.mcu,
                "mcu_label": s.versions.mcu_label(),
                "xmos": s.versions.xmos,
                "xmos_label": s.versions.xmos_label(),
                "bluetooth": s.versions.bluetooth,
                "bluetooth_label": s.versions.bluetooth_label(),
            },
            "sample_rate": s.sample_rate,
            "device_name": s.device_name,
        }));
    }
    let mut o = out();
    writeln!(o, "device        {} ({})", s.device_name, dev.node)?;
    writeln!(o, "serial        {}", serial.as_deref().unwrap_or("?"))?;
    writeln!(
        o,
        "hardware      {}",
        ci.hardware_version.map_or("?".into(), version_label)
    )?;
    writeln!(o, "mcu firmware  {}", s.versions.mcu_label())?;
    writeln!(o, "xmos firmware {}", s.versions.xmos_label())?;
    writeln!(o, "bt firmware   {}", s.versions.bluetooth_label())?;
    writeln!(o, "sample rate   {}", s.sample_rate)?;
    Ok(())
}

pub fn status(json: bool, dev: &DeviceInfo, s: &Settings) -> Result<()> {
    if json {
        return print_json_pretty(&with_names(serde_json::to_value(s)?, s));
    }
    let mut o = out();
    let peq = if s.peq == 0 {
        "off".to_owned()
    } else {
        format!("preset {}", s.peq)
    };
    let rows: Vec<(&str, String)> = vec![
        ("device", format!("{} ({})", s.device_name, dev.node)),
        ("power", on_off(s.powered).into()),
        ("volume", format!("{} (raw {})", s.volume, s.volume.raw())),
        ("mute", on_off(s.muted).into()),
        ("input", s.input.to_string()),
        ("output", s.output.to_string()),
        ("mode", s.decode_mode.to_string()),
        ("sample rate", s.sample_rate.to_string()),
        ("pcm filter", filter_text(s.pcm_filter, pcm_filter_name)),
        ("dsd filter", filter_text(s.dsd_filter, dsd_filter_name)),
        ("balance", format!("{:+.1} dB", s.balance.db())),
        ("polarity", s.polarity.to_string()),
        ("output level", s.output_level.to_string()),
        ("brightness", format!("{} of 3", s.brightness_level())),
        ("auto-off", never_or(s.auto_power_timeout, "min")),
        ("dim screen", never_or(s.dim_screen_timeout, "s")),
        ("peq", peq),
        (
            "bluetooth",
            format!(
                "{} (connected {}, aptX adaptive {})",
                s.bluetooth_mode,
                if s.bluetooth_connected { "yes" } else { "no" },
                on_off(s.aptx_adaptive)
            ),
        ),
        (
            "remote",
            format!(
                "{} (lr {}, mute {})",
                on_off(s.remote_enabled),
                s.remote_lr,
                s.remote_mute
            ),
        ),
        ("idle display", s.resident_display.to_string()),
        ("usb audio", s.uac_mode.to_string()),
        (
            "firmware",
            format!(
                "mcu {}, xmos {}, bt {}",
                s.versions.mcu_label(),
                s.versions.xmos_label(),
                s.versions.bluetooth_label()
            ),
        ),
    ];
    for (k, v) in rows {
        writeln!(o, "{k:<13} {v}")?;
    }
    if !s.anomalies.is_empty() {
        writeln!(o, "unexpected    {}", s.anomalies.join(", "))?;
    }
    Ok(())
}

/// "F-4: SD Slow Roll-Off (raw 3)", or the bare number if it has no name.
pub fn filter_text(raw: i32, name: fn(i32) -> Option<&'static str>) -> String {
    match name(raw) {
        Some(n) => format!("{n} (raw {raw})"),
        None => raw.to_string(),
    }
}

/// Add the filter names next to the raw `pcm_filter` and `dsd_filter`.
fn with_names(mut v: Value, s: &Settings) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "pcm_filter_name".into(),
            json!(pcm_filter_name(s.pcm_filter)),
        );
        o.insert(
            "dsd_filter_name".into(),
            json!(dsd_filter_name(s.dsd_filter)),
        );
    }
    v
}

pub fn get(s: &Settings, path: &str) -> Result<()> {
    let root = with_names(serde_json::to_value(s)?, s);
    let mut v = &root;
    for part in path.split('.') {
        v = v.get(part).ok_or_else(|| {
            let keys: Vec<_> = root
                .as_object()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();
            anyhow!("no field {path:?}; top-level fields: {}", keys.join(", "))
        })?;
    }
    match v {
        Value::String(s) => writeln!(out(), "{s}")?,
        Value::Object(_) | Value::Array(_) => print_json(v)?,
        other => writeln!(out(), "{other}")?,
    }
    Ok(())
}

pub fn messages(json: bool, msgs: &[Message]) -> Result<()> {
    for m in msgs {
        let event = Event::from_message(m);
        if json {
            print_json(&json!({ "message": m, "event": event }))?;
        } else {
            let words: Vec<_> = m.words.iter().map(|w| format!("{w:#010x}")).collect();
            writeln!(
                out(),
                "{:#06x} {:<20} type {:#04x}  {}",
                m.cmd,
                name(m.cmd).unwrap_or("?"),
                m.kind.to_u8(),
                words.join(" ")
            )?;
            writeln!(out(), "  {}", serde_json::to_string(&event)?)?;
        }
    }
    Ok(())
}

fn change_text(c: &Change) -> String {
    let v = serde_json::to_value(c).unwrap_or(Value::Null);
    let field = v["field"].as_str().unwrap_or("?").to_owned();
    let value = match c {
        Change::Volume(vol) => format!("{vol} (raw {})", vol.raw()),
        Change::Balance(b) => format!("{:+.1} dB", b.db()),
        Change::SampleRate(r) => r.to_string(),
        Change::PcmFilter(f) => filter_text(*f, pcm_filter_name),
        Change::DsdFilter(f) => filter_text(*f, dsd_filter_name),
        _ => match &v["value"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        },
    };
    format!("{field:<20} {value}")
}

pub fn watch_snapshot(json: bool, start: Instant, s: &Settings) -> Result<()> {
    if json {
        return print_json(&json!({ "t_ms": unix_ms(), "event": "settings", "settings": s }));
    }
    writeln!(
        out(),
        "{} connected: volume {} (raw {}), mute {}, input {}, output {}, {}",
        stamp(start),
        s.volume,
        s.volume.raw(),
        on_off(s.muted),
        s.input,
        s.output,
        s.sample_rate
    )?;
    Ok(())
}

pub fn watch_event(json: bool, start: Instant, m: &Message, e: &Event) -> Result<()> {
    if json {
        let mut v = serde_json::to_value(e)?;
        if let Some(o) = v.as_object_mut() {
            o.insert("t_ms".into(), json!(unix_ms()));
            o.insert("cmd".into(), json!(m.cmd));
        }
        return print_json(&v);
    }
    let text = match e {
        Event::Changed { change } => change_text(change),
        Event::Serial { serial } => format!("{:<20} {serial}", "serial"),
        Event::Version { which, label, .. } => {
            format!("{:<20} {label}", format!("{which} version"))
        }
        Event::SystemStatus { status } => format!("{:<20} {status}", "system status"),
        Event::ScreenState { state } => format!("{:<20} {state}", "screen"),
        Event::Heartbeat => "heartbeat".into(),
        Event::Settings { .. } => "settings snapshot".into(),
        Event::Other { cmd, name, words } => {
            let w: Vec<_> = words.iter().take(4).map(|w| format!("{w:#x}")).collect();
            format!(
                "{:<20} {}{}",
                name.map_or_else(|| format!("{cmd:#06x}"), str::to_owned),
                w.join(" "),
                if words.len() > 4 {
                    format!(" ... ({} words)", words.len())
                } else {
                    String::new()
                }
            )
        }
    };
    writeln!(out(), "{} {text}", stamp(start))?;
    Ok(())
}

pub fn watch_diff(
    json: bool,
    start: Instant,
    field: &str,
    old: Option<&Value>,
    new: &Value,
    via: &str,
) -> Result<()> {
    if json {
        return print_json(&json!({
            "t_ms": unix_ms(),
            "event": "diff",
            "via": via,
            "field": field,
            "old": old,
            "value": new,
        }));
    }
    let show = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    writeln!(
        out(),
        "{} {field:<20} {} -> {}  ({via})",
        stamp(start),
        old.map_or("?".into(), show),
        show(new)
    )?;
    Ok(())
}

pub fn listen_item(json: bool, start: Instant, item: &Incoming) -> Result<()> {
    match item {
        Incoming::Frame { frame: f, at } => {
            if json {
                print_json(&json!({ "t_ms": unix_ms_at(*at), "frame": f }))?;
            } else {
                writeln!(
                    out(),
                    "{} RX {:02x} {:>2}/{:<2} {:#06x} {:<20} data={} ({:#010x})",
                    stamp_at(start, *at),
                    f.kind.to_u8(),
                    f.cur,
                    f.total,
                    f.cmd,
                    name(f.cmd).unwrap_or(""),
                    f.data_i32(),
                    f.data
                )?;
            }
        }
        Incoming::Message { message, event, at } => {
            if json {
                print_json(
                    &json!({ "t_ms": unix_ms_at(*at), "message": message, "event": event }),
                )?;
            } else if message.words.len() > 1 {
                writeln!(
                    out(),
                    "{}    = {:#06x} complete, {} words: {}",
                    stamp_at(start, *at),
                    message.cmd,
                    message.words.len(),
                    serde_json::to_string(event)?
                )?;
            }
        }
        Incoming::BadReport { hex, error, at } => {
            if json {
                print_json(&json!({ "t_ms": unix_ms_at(*at), "bad_report": hex, "error": error }))?;
            } else {
                writeln!(out(), "{} ?? {hex} ({error})", stamp_at(start, *at))?;
            }
        }
    }
    Ok(())
}

pub fn setting_value(json: bool, setting: Setting, raw: i32) -> Result<()> {
    let label = crate::write::label(setting, raw);
    if json {
        return print_json(&json!({ "setting": setting, "raw": raw, "label": label }));
    }
    writeln!(out(), "{label}")?;
    Ok(())
}

pub fn dry_run(json: bool, setting: Setting, value: i32, hex: &str) -> Result<()> {
    let label = crate::write::label(setting, value);
    if json {
        return print_json(
            &json!({ "dry_run": true, "setting": setting, "raw": value, "label": label, "frame": hex }),
        );
    }
    writeln!(out(), "would send {hex} ({setting:?} = {label})")?;
    Ok(())
}

pub fn write_outcome(json: bool, o: &WriteOutcome) -> Result<()> {
    let before = crate::write::label(o.setting, o.before);
    let after = crate::write::label(o.setting, o.after);
    if json {
        return print_json(&json!({ "outcome": o, "before_label": before, "after_label": after }));
    }
    if o.sent {
        writeln!(out(), "{:?}: {before} -> {after} (confirmed)", o.setting)?;
    } else {
        writeln!(out(), "{:?}: already {after}", o.setting)?;
    }
    Ok(())
}
