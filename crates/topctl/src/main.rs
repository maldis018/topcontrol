//! topctl: the command-line half of Top Control, an unofficial controller
//! for the TOPPING E50 II DAC.

#[cfg(feature = "firmware")]
mod firmware;
mod output;
mod write;

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use clap::{CommandFactory, Parser, Subcommand};
use topctl_device::discover::SelectError;
use topctl_device::{DeviceInfo, Incoming, Session, SessionConfig, SessionError};
use topctl_proto::command::Setting;
use topctl_proto::types::{DecodeMode, Input, Output, OutputLevel, Polarity};
use topctl_proto::{Event, Settings};

/// Exit codes (also documented in the README).
mod exit {
    pub const NOT_FOUND: u8 = 2;
    pub const TIMEOUT: u8 = 3;
    pub const WRITE_REJECTED: u8 = 4;
    pub const USAGE: u8 = 64;
    pub const OTHER: u8 = 1;
}

#[derive(Parser, Debug)]
#[command(version, about = "Control a TOPPING E50 II DAC over USB HID", long_about = None)]
struct Cli {
    /// device to use instead of auto-discovery: a /dev/hidrawN node on
    /// Linux, or a path as printed by `topctl list` on Windows and macOS
    #[arg(long, global = true, value_name = "PATH")]
    device: Option<String>,
    /// pick the DAC with this USB serial
    #[arg(long, global = true)]
    serial: Option<String>,
    /// machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,
    /// more logging on stderr (-vv logs every TX/RX frame)
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    /// seconds to wait for the device to answer
    #[arg(long, global = true, default_value_t = 3.0, value_name = "SECS")]
    timeout: f64,
    /// send a real CRC-16/MODBUS instead of zero
    #[arg(long, global = true, hide = true)]
    crc: bool,
    #[command(flatten)]
    write: write::WriteFlags,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List E50 II units and their HID interfaces (no device I/O)
    List,
    /// Firmware versions, serial and current sample rate
    Info,
    /// Print all decoded settings
    Status,
    /// Print one settings field (dotted path into the JSON, e.g. volume.db)
    Get { field: String },
    /// Stream changes from the device until interrupted
    Watch {
        /// also re-read all settings every SECS and report differences
        #[arg(long, value_name = "SECS")]
        poll: Option<f64>,
        /// show heartbeat echoes and other low-level messages too
        #[arg(long)]
        all: bool,
    },
    /// Show or change the volume (no action prints it)
    Volume {
        #[command(subcommand)]
        action: Option<write::VolumeAction>,
    },
    /// Show or change power: on, off (standby), toggle
    Power {
        #[arg(value_enum)]
        state: Option<write::PowerArg>,
    },
    /// Show or change the PEQ preset: off, 1, 2, 3
    Peq { preset: Option<String> },
    /// Show or change mute
    Mute {
        #[arg(value_enum)]
        state: Option<write::MuteArg>,
    },
    /// Show or change the input: usb, optical, coaxial, bluetooth
    Input { value: Option<String> },
    /// Show or change the output: rca, trs, both
    Output { value: Option<String> },
    /// Show or change a digital filter
    Filter {
        #[command(subcommand)]
        kind: write::FilterKind,
    },
    /// Show or change screen brightness (1..=3)
    Brightness { level: Option<i32> },
    /// Show or change channel balance in dB (-9.5..=9.5, 0.5 dB steps)
    Balance {
        #[arg(allow_negative_numbers = true)]
        db: Option<f64>,
    },
    /// Show or change polarity: normal, reverse
    Polarity { value: Option<String> },
    /// Show or change mode: preamp (variable volume) or dac (fixed output)
    Mode { value: Option<String> },
    /// Show or change output level: low, high
    Level { value: Option<String> },
    /// Show or change auto power-off in minutes (0 never, 1, 5, 10)
    AutoOff { minutes: Option<i32> },
    /// Show or change screen dim timeout in seconds (0 never, 5, 10, 30, 60)
    Dim { seconds: Option<i32> },
    /// Check for firmware updates and install them over USB DFU
    #[cfg(feature = "firmware")]
    Firmware {
        #[command(subcommand)]
        command: firmware::FirmwareCommand,
    },
    /// Print a shell completion script (bash, zsh, fish, elvish, powershell)
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Print the man page (roff) to stdout
    Man,
    /// Low-level debugging. Never writes settings.
    Raw {
        #[command(subcommand)]
        command: RawCommand,
    },
}

#[derive(Subcommand, Debug)]
enum RawCommand {
    /// Send one read for CMD (hex, e.g. 710c) and print the replies
    Read {
        #[arg(value_parser = parse_cmd)]
        cmd: u16,
        /// seconds to listen for replies
        #[arg(long, default_value_t = 2.0)]
        listen: f64,
    },
    /// Print every frame the device sends for SECS seconds
    Listen {
        secs: f64,
        /// send nothing at all (no handshake, no heartbeat)
        #[arg(long)]
        passive: bool,
    },
}

fn parse_cmd(s: &str) -> Result<u16, String> {
    let t = s.trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(t, 16).map_err(|e| format!("{s:?} is not a 16-bit hex command: {e}"))
}

fn secs(v: f64, what: &str) -> Result<Duration> {
    Duration::try_from_secs_f64(v).map_err(|_| anyhow!("{what} must be a non-negative number"))
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { exit::USAGE } else { 0 };
            let _ = e.print();
            return ExitCode::from(code);
        }
    };
    init_logging(cli.verbose);
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        // Output piped into something that exited early (e.g. `head`).
        Err(e) if is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("topctl: error: {e:#}");
            ExitCode::from(exit_code(&e))
        }
    }
}

fn is_broken_pipe(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
            || c.downcast_ref::<serde_json::Error>()
                .is_some_and(|j| j.io_error_kind() == Some(std::io::ErrorKind::BrokenPipe))
    })
}

fn exit_code(e: &anyhow::Error) -> u8 {
    for cause in e.chain() {
        if cause.downcast_ref::<write::SafetyRefusal>().is_some()
            || cause
                .downcast_ref::<topctl_proto::volume::VolumeError>()
                .is_some()
        {
            return exit::WRITE_REJECTED;
        }
        if cause
            .downcast_ref::<topctl_proto::types::UnknownName>()
            .is_some()
        {
            return exit::USAGE;
        }
        if let Some(s) = cause.downcast_ref::<SelectError>() {
            return match s {
                SelectError::Io(_) => exit::OTHER,
                _ => exit::NOT_FOUND,
            };
        }
        if let Some(s) = cause.downcast_ref::<SessionError>() {
            return match s {
                SessionError::Timeout(_) => exit::TIMEOUT,
                SessionError::Refused(_) => exit::USAGE,
                SessionError::Rejected(_) | SessionError::Unverified(_) => exit::WRITE_REJECTED,
                SessionError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
                    exit::NOT_FOUND
                }
                _ => exit::OTHER,
            };
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::NotFound
        {
            return exit::NOT_FOUND;
        }
    }
    exit::OTHER
}

fn init_logging(verbose: u8) {
    let level = match verbose {
        0 => "warn",
        1 => "topctl=debug,topctl_device=debug,topctl_proto=debug",
        _ => "topctl=trace,topctl_device=trace,topctl_proto=trace",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_env("TOPCTL_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
}

fn run(cli: &Cli) -> Result<()> {
    let timeout = secs(cli.timeout, "--timeout")?;
    match &cli.command {
        Command::List => cmd_list(cli),
        Command::Completions { shell } => {
            let mut buf = Vec::new();
            clap_complete::generate(*shell, &mut Cli::command(), "topctl", &mut buf);
            std::io::Write::write_all(&mut std::io::stdout(), &buf)?;
            Ok(())
        }
        Command::Man => {
            clap_mangen::Man::new(Cli::command()).render(&mut std::io::stdout())?;
            Ok(())
        }
        Command::Info => {
            let (dev, s, _) = connect(cli, false)?;
            let settings = s.get_settings(timeout)?;
            output::info(cli.json, &dev, &s.connect_info(), &settings)
        }
        Command::Status => {
            let (dev, s, _) = connect(cli, false)?;
            let settings = s.get_settings(timeout)?;
            output::status(cli.json, &dev, &settings)
        }
        Command::Get { field } => {
            let (_, s, _) = connect(cli, false)?;
            let settings = s.get_settings(timeout)?;
            output::get(&settings, field)
        }
        Command::Watch { poll, all } => {
            let poll = poll.map(|p| secs(p, "--poll")).transpose()?;
            cmd_watch(cli, timeout, poll, *all)
        }
        Command::Volume { action } => {
            let target = match action {
                None => write::Target::Show,
                Some(a) => write::volume_target(a.clone())?,
            };
            write_cmd(cli, timeout, Setting::Volume, target)
        }
        Command::Power { state } => {
            write_cmd(cli, timeout, Setting::Power, write::power_target(*state))
        }
        Command::Peq { preset } => write_cmd(
            cli,
            timeout,
            Setting::PeqPreset,
            write::peq_target(preset.as_deref())?,
        ),
        Command::Mute { state } => {
            write_cmd(cli, timeout, Setting::Mute, write::mute_target(*state))
        }
        Command::Input { value } => write_cmd(
            cli,
            timeout,
            Setting::Input,
            write::named::<Input>(value.as_deref())?,
        ),
        Command::Output { value } => write_cmd(
            cli,
            timeout,
            Setting::Output,
            write::named::<Output>(value.as_deref())?,
        ),
        Command::Filter { kind } => match kind {
            write::FilterKind::Pcm { n } => {
                write_cmd(cli, timeout, Setting::PcmFilter, write::optional(*n))
            }
            write::FilterKind::Dsd { n } => {
                write_cmd(cli, timeout, Setting::DsdFilter, write::optional(*n))
            }
        },
        Command::Brightness { level } => write_cmd(
            cli,
            timeout,
            Setting::Brightness,
            write::brightness(*level)?,
        ),
        Command::Balance { db } => write_cmd(cli, timeout, Setting::Balance, write::balance(*db)?),
        Command::Polarity { value } => write_cmd(
            cli,
            timeout,
            Setting::Polarity,
            write::named::<Polarity>(value.as_deref())?,
        ),
        Command::Mode { value } => write_cmd(
            cli,
            timeout,
            Setting::DecodeMode,
            write::named::<DecodeMode>(value.as_deref())?,
        ),
        Command::Level { value } => write_cmd(
            cli,
            timeout,
            Setting::OutputLevel,
            write::named::<OutputLevel>(value.as_deref())?,
        ),
        Command::AutoOff { minutes } => write_cmd(
            cli,
            timeout,
            Setting::AutoPowerTimeout,
            write::optional(*minutes),
        ),
        Command::Dim { seconds } => write_cmd(
            cli,
            timeout,
            Setting::DimScreenTimeout,
            write::optional(*seconds),
        ),
        #[cfg(feature = "firmware")]
        Command::Firmware { command } => firmware::run(cli, timeout, command),
        Command::Raw { command } => match command {
            RawCommand::Read { cmd, listen } => {
                let (_, s, _) = connect(cli, false)?;
                let msgs = s.read_raw(*cmd, secs(*listen, "--listen")?)?;
                if msgs.is_empty() {
                    return Err(SessionError::Timeout("a reply"))
                        .context(format!("no reply to read of {cmd:#06x}"));
                }
                output::messages(cli.json, &msgs)
            }
            RawCommand::Listen { secs: n, passive } => cmd_listen(cli, secs(*n, "SECS")?, *passive),
        },
    }
}

fn write_cmd(cli: &Cli, timeout: Duration, setting: Setting, target: write::Target) -> Result<()> {
    let (_, s, _) = connect(cli, false)?;
    write::run(&s, cli.json, timeout, setting, target, cli.write)
}

fn find_device(cli: &Cli) -> Result<DeviceInfo> {
    let devices = topctl_device::discover().context("enumerating HID devices")?;
    if let Some(path) = &cli.device {
        // An explicit node: use what discovery knows about it, if anything.
        let found = devices.iter().find(|d| &d.node == path).cloned();
        return Ok(found.unwrap_or_else(|| DeviceInfo::manual(path.clone())));
    }
    Ok(topctl_device::select(&devices, cli.serial.as_deref())?)
}

type Connected = (DeviceInfo, Session, Receiver<Incoming>);

/// Find the device and open a session. The receiver is subscribed before
/// the handshake, so it also sees connect-time pushes.
fn connect(cli: &Cli, passive: bool) -> Result<Connected> {
    let dev = find_device(cli)?;
    if !dev.is_control {
        return Err(anyhow!(
            "{} is not the E50 II control interface (it is interface {:?})",
            dev.node,
            dev.interface
        ));
    }
    let config = SessionConfig {
        crc: cli.crc,
        passive,
        ..SessionConfig::default()
    };
    let (session, rx) = match topctl_device::open_subscribed(&dev, config) {
        Ok(v) => v,
        Err(SessionError::Io(io))
            if cfg!(target_os = "linux") && io.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            return Err(anyhow::Error::new(io).context(format!(
                "opening {}: permission denied; the hidraw node must be readable and \
                 writable by you (for example a udev rule with TAG+=\"uaccess\" for \
                 152a:8750)",
                dev.node
            )));
        }
        Err(e) => {
            return Err(anyhow::Error::new(e).context(format!("opening {}", dev.node)));
        }
    };
    Ok((dev, session, rx))
}

fn cmd_list(cli: &Cli) -> Result<()> {
    let devices = topctl_device::discover().context("enumerating HID devices")?;
    output::list(cli.json, &devices)?;
    if devices.iter().any(|d| d.is_control) {
        Ok(())
    } else {
        Err(SelectError::NotFound.into())
    }
}

fn cmd_watch(cli: &Cli, timeout: Duration, poll: Option<Duration>, all: bool) -> Result<()> {
    let (_, s, _) = connect(cli, false)?;
    let rx = s.subscribe();
    let mut last = s.get_settings(timeout)?;
    let start = Instant::now();
    output::watch_snapshot(cli.json, start, &last)?;
    // Each settings read also re-sends status, screen and serial pushes;
    // only report those when they change.
    let mut seen: HashMap<u16, Vec<u32>> = HashMap::new();
    let mut next_poll = poll.map(|p| Instant::now() + p);
    loop {
        let wait = next_poll
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(500))
            .min(Duration::from_millis(500));
        match rx.recv_timeout(wait) {
            Ok(Incoming::Message { message, event, .. }) => {
                // Snapshots (ours or unsolicited) are reported field by field.
                if let Event::Settings { settings } = &event {
                    report_diff(cli.json, start, &last, settings, "snapshot")?;
                    last = (**settings).clone();
                    continue;
                }
                let repeat = !matches!(event, Event::Changed { .. })
                    && seen.insert(message.cmd, message.words.clone()).as_ref()
                        == Some(&message.words);
                if all || !(repeat || matches!(event, Event::Heartbeat)) {
                    output::watch_event(cli.json, start, &message, &event)?;
                }
            }
            Ok(Incoming::BadReport { hex, error, .. }) => {
                tracing::warn!("bad report {hex}: {error}");
            }
            Ok(Incoming::Frame { .. }) => {}
            Err(RecvTimeoutError::Timeout) => s.health()?,
            Err(RecvTimeoutError::Disconnected) => {
                s.health()?;
                return Err(anyhow!("device stopped sending"));
            }
        }
        if let Some(t) = next_poll
            && Instant::now() >= t
        {
            // Send the read; the reply comes back through `rx` as a
            // snapshot and is diffed above.
            s.request_settings()?;
            next_poll = poll.map(|p| Instant::now() + p);
        }
    }
}

fn report_diff(
    json: bool,
    start: Instant,
    old: &Settings,
    new: &Settings,
    via: &str,
) -> Result<()> {
    let a = serde_json::to_value(old)?;
    let b = serde_json::to_value(new)?;
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return Ok(());
    };
    for (k, v) in b {
        if a.get(k) != Some(v) {
            output::watch_diff(json, start, k, a.get(k), v, via)?;
        }
    }
    Ok(())
}

fn cmd_listen(cli: &Cli, dur: Duration, passive: bool) -> Result<()> {
    let start = Instant::now();
    let (_, s, rx) = connect(cli, passive)?;
    let deadline = Instant::now() + dur;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(item) => output::listen_item(cli.json, start, &item)?,
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => {
                s.health()?;
                break;
            }
        }
    }
    if !cli.json {
        eprintln!("idle all-zero reports filtered: {}", s.idle_reports());
    }
    Ok(())
}
