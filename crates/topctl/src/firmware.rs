//! `firmware check`, `firmware list` and `firmware update`.
//!
//! This is the only part of the CLI that can reach USB control requests,
//! through `topctl-firmware`. Everything else goes through the HID session,
//! whose deny list is unchanged.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Subcommand;
use serde_json::json;
use topctl_firmware::api::Client;
use topctl_firmware::catalog::{self, Release};
use topctl_firmware::dfu::{self, FlashError, Progress, Stage, Target, Timing, Usb};
use topctl_firmware::image::known_version;
use topctl_firmware::usb::NusbBus;
use topctl_firmware::{Image, Version};
use topctl_proto::types::UacMode;

use crate::Cli;

/// The binary's name, so messages follow a rename.
const BIN: &str = env!("CARGO_PKG_NAME");

#[derive(Subcommand, Debug)]
pub enum FirmwareCommand {
    /// Compare the DAC's firmware with Topping's latest release (read-only)
    Check {
        /// compare this version instead of reading it from the DAC
        #[arg(long, value_name = "VERSION")]
        current: Option<Version>,
    },
    /// List the firmware releases Topping offers for the E50 II
    List,
    /// Download, verify and flash a firmware image over USB DFU
    #[command(
        long_about = "Download, verify and flash a firmware image over USB DFU.\n\n\
        There is no backup: the DAC cannot read its firmware back, so a bad flash \
        cannot be rolled back. If a flash fails, the DAC stays in DFU mode; run \
        this command again with --recover (power-cycle the DAC first if it does \
        not respond). Do not unplug or power off the DAC while flashing.\n\n\
        With --dry-run it does every check (DAC over HID, download and MD5, the \
        USB device) and prints the plan, but sends nothing to the DAC."
    )]
    Update(UpdateArgs),
}

#[derive(clap::Args, Debug)]
pub struct UpdateArgs {
    /// flash this local .bin instead of downloading (checked against
    /// Topping's catalog by MD5)
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
    /// install this release from Topping's catalog instead of the latest
    #[arg(long, value_name = "VERSION", conflicts_with = "file")]
    version: Option<Version>,
    /// allow flashing the version the DAC already runs
    #[arg(long)]
    reinstall: bool,
    /// allow flashing an older version
    #[arg(long)]
    allow_downgrade: bool,
    /// allow a --file image whose MD5 is not an official E50 II release
    #[arg(long, requires = "file")]
    allow_unlisted: bool,
    /// the DAC is stuck in DFU mode after a failed flash: flash it from
    /// there (skips the HID checks, which are unavailable in DFU mode)
    #[arg(long)]
    recover: bool,
    /// do not ask for confirmation
    #[arg(long)]
    yes: bool,
}

pub fn run(cli: &Cli, timeout: Duration, cmd: &FirmwareCommand) -> Result<()> {
    match cmd {
        FirmwareCommand::Check { current } => check(cli, timeout, current.clone()),
        FirmwareCommand::List => list(cli),
        FirmwareCommand::Update(args) => update(cli, timeout, args),
    }
}

fn client() -> Client {
    Client::new(&format!("{BIN}/{}", env!("CARGO_PKG_VERSION")))
}

/// What the DAC reported over HID.
struct DacState {
    version: Version,
    xmos: String,
    serial: Option<String>,
    uac: UacMode,
}

fn read_dac(cli: &Cli, timeout: Duration) -> Result<DacState> {
    let (dev, s, _) = crate::connect(cli, false)?;
    let settings = s.get_settings(timeout)?;
    let serial = s.connect_info().serial.or(dev.serial);
    Ok(DacState {
        version: Version::from_bcd(settings.versions.mcu),
        xmos: settings.versions.xmos_label(),
        serial,
        uac: settings.uac_mode,
    })
    // The session closes here, before any USB access.
}

fn check(cli: &Cli, timeout: Duration, current: Option<Version>) -> Result<()> {
    let current = match current {
        Some(v) => v,
        None => read_dac(cli, timeout)?.version,
    };
    let api = client();
    let offered = api.check(&current).context("asking Topping for updates")?;
    let releases = api.releases().context("listing Topping's releases")?;
    // The check endpoint decides; the list fills in the latest release
    // when there is no update.
    let latest = offered
        .clone()
        .or_else(|| catalog::latest(&releases).map(|(r, _)| r.clone()));
    let latest_version = latest
        .as_ref()
        .and_then(|r| r.version_name.parse::<Version>().ok());
    let update = offered.is_some() && latest_version.as_ref().is_some_and(|v| *v > current);
    if cli.json {
        return print(&json!({
            "current": current,
            "latest": latest_version,
            "update_available": update,
            "release": latest.as_ref().map(release_json),
        }));
    }
    let mut o = std::io::stdout().lock();
    writeln!(o, "current  {current}")?;
    match (&latest, &latest_version) {
        (Some(r), Some(v)) => {
            writeln!(o, "latest   {v} ({})", r.date().unwrap_or("undated"))?;
            if update {
                writeln!(
                    o,
                    "status   update available; install with `{BIN} firmware update`"
                )?;
            } else if *v < current {
                writeln!(
                    o,
                    "status   the DAC runs a newer version than Topping lists"
                )?;
            } else {
                writeln!(o, "status   up to date")?;
            }
            if let Some(n) = r.notes() {
                writeln!(o, "\nrelease notes for {v}:")?;
                for line in n.lines() {
                    writeln!(o, "  {}", line.trim())?;
                }
            }
        }
        _ => writeln!(
            o,
            "latest   none listed\nstatus   Topping lists no firmware for the E50 II"
        )?,
    }
    Ok(())
}

fn release_json(r: &Release) -> serde_json::Value {
    json!({
        "version": r.version_name,
        "date": r.date(),
        "file_name": r.firmware_name,
        "file_url": r.file_url,
        "file_size": r.file_size,
        "md5": r.file_md5,
        "channel": r.release_channel,
        "notes": r.notes(),
    })
}

fn print(v: &serde_json::Value) -> Result<()> {
    let mut o = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut o, v)?;
    writeln!(o)?;
    Ok(())
}

fn list(cli: &Cli) -> Result<()> {
    let mut releases = client().releases().context("listing Topping's releases")?;
    releases.sort_by_key(|r| std::cmp::Reverse(r.version_name.parse::<Version>().ok()));
    if cli.json {
        return print(&json!(
            releases.iter().map(release_json).collect::<Vec<_>>()
        ));
    }
    let mut o = std::io::stdout().lock();
    for r in &releases {
        let ok = if r.validate().is_ok() {
            ""
        } else {
            "  (not usable)"
        };
        writeln!(
            o,
            "{:<6} {:<10} {:>7} bytes  {}{ok}",
            r.version_name,
            r.date().unwrap_or("?"),
            r.file_size,
            r.file_md5
        )?;
    }
    Ok(())
}

/// The image to flash and what is known about it.
struct Chosen {
    image: Image,
    version: Option<Version>,
    source: String,
    notes: Option<String>,
    /// Topping says the update resets the DAC's settings.
    factory_reset: bool,
}

fn choose_image(
    args: &UpdateArgs,
    current: Option<&Version>,
    quiet: bool,
) -> Result<Option<Chosen>> {
    let api = client();
    if let Some(path) = &args.file {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let image = Image::parse(bytes).with_context(|| format!("checking {}", path.display()))?;
        // Identify it by MD5: Topping's catalog first, the built-in list
        // if offline.
        let listed = match api.releases() {
            Ok(rs) => rs
                .into_iter()
                .find(|r| r.validate().is_ok_and(|(_, m)| &m == image.md5())),
            Err(e) => {
                if !quiet {
                    eprintln!(
                        "note: cannot reach Topping's catalog ({e}); using the built-in list"
                    );
                }
                None
            }
        };
        let (version, notes, official) = match &listed {
            Some(r) => (
                r.version_name.parse().ok(),
                r.notes().map(str::to_owned),
                true,
            ),
            None => match known_version(image.md5()) {
                Some(v) => (v.parse().ok(), None, true),
                None => (None, None, false),
            },
        };
        let factory_reset = listed.as_ref().and_then(|r| r.will_factory_reset) == Some(true);
        if !official && !args.allow_unlisted {
            bail!(
                "{} (MD5 {}) is not an official E50 II release; pass --allow-unlisted to flash it anyway",
                path.display(),
                image.md5()
            );
        }
        let source = format!(
            "{} ({})",
            path.display(),
            if official {
                "official image"
            } else {
                "UNLISTED image"
            }
        );
        return Ok(Some(Chosen {
            image,
            version,
            source,
            notes,
            factory_reset,
        }));
    }
    let release = if let Some(want) = &args.version {
        let releases = api.releases().context("listing Topping's releases")?;
        releases
            .into_iter()
            .find(|r| r.version_name.parse::<Version>().is_ok_and(|v| v == *want))
            .ok_or_else(|| {
                anyhow!("Topping lists no E50 II release {want} (see `{BIN} firmware list`)")
            })?
    } else {
        let current = current.ok_or_else(|| anyhow!("--recover needs --file or --version"))?;
        match api.check(current).context("asking Topping for updates")? {
            Some(r) => r,
            None if args.reinstall => {
                let releases = api.releases().context("listing Topping's releases")?;
                releases
                    .into_iter()
                    .find(|r| {
                        r.version_name
                            .parse::<Version>()
                            .is_ok_and(|v| v == *current)
                    })
                    .ok_or_else(|| anyhow!("Topping no longer lists {current}"))?
            }
            None => return Ok(None),
        }
    };
    let (version, _) = release.validate().context("Topping's catalog entry")?;
    // Refuse before downloading, not after.
    version_guard(args, current, &version)?;
    if !quiet {
        eprintln!(
            "downloading {} ({} bytes)...",
            release.firmware_name, release.file_size
        );
    }
    let image = api.download(&release).context("downloading the firmware")?;
    Ok(Some(Chosen {
        image,
        version: Some(version),
        source: format!("{} from Topping, MD5 verified", release.firmware_name),
        notes: release.notes().map(str::to_owned),
        factory_reset: release.will_factory_reset == Some(true),
    }))
}

/// Same version needs --reinstall, older needs --allow-downgrade.
fn version_guard(args: &UpdateArgs, current: Option<&Version>, new: &Version) -> Result<()> {
    let Some(cur) = current else { return Ok(()) };
    if new == cur && !args.reinstall {
        bail!("the DAC already runs {cur}; pass --reinstall to flash it again");
    }
    if new < cur && !args.allow_downgrade {
        bail!("{new} is older than the DAC's {cur}; pass --allow-downgrade to flash it");
    }
    Ok(())
}

fn update(cli: &Cli, timeout: Duration, args: &UpdateArgs) -> Result<()> {
    // TOPPING's Windows driver (Thesycon TUSBAUDIO) binds the whole device,
    // DFU interface included, so WinUSB-based access cannot reach it. See
    // docs/firmware.md.
    if cfg!(windows) && !cli.write.dry_run {
        bail!(
            "firmware update is not supported on Windows yet: TOPPING's USB audio driver owns \
             the DAC's DFU interface. Use TOPPING Home or https://home.toppingaudio.com/firmware \
             on Windows (`{BIN} firmware check` works here)"
        );
    }
    let quiet = cli.json;
    // 1. The DAC, over HID (unavailable in DFU mode, so skipped in recovery).
    let dac = if args.recover {
        None
    } else {
        let d = read_dac(cli, timeout).context("reading the DAC over HID")?;
        if d.uac != UacMode::Uac2 {
            bail!(
                "the DAC is in {} mode; firmware updates need UAC2 mode (switch it on the DAC's menu)",
                d.uac
            );
        }
        Some(d)
    };
    let current = dac.as_ref().map(|d| d.version.clone());

    // 2. The image.
    let Some(chosen) = choose_image(args, current.as_ref(), quiet)? else {
        let cur = current.expect("set unless --recover");
        if cli.json {
            return print(&json!({"result": "up_to_date", "current": cur}));
        }
        println!(
            "the DAC runs {cur}, the latest firmware; nothing to do (--reinstall to flash it again)"
        );
        return Ok(());
    };
    if let Some(new) = &chosen.version {
        version_guard(args, current.as_ref(), new)?;
    }

    // 3. The same DAC on the USB bus, by serial.
    let serial = dac
        .as_ref()
        .and_then(|d| d.serial.clone())
        .or_else(|| cli.serial.clone());
    if !args.recover && serial.is_none() {
        bail!("the DAC reported no serial number, so it cannot be told apart on the USB bus");
    }
    let target = Target {
        serial: serial.clone(),
        recover: args.recover,
    };
    let mut bus = NusbBus::new();
    let devices = bus.scan().context("listing USB devices")?;
    let usb_dev = dfu::select_target(&devices, &target)
        .map_err(|k| anyhow!(k))
        .context("finding the DAC on the USB bus")?
        .clone();
    let usb_version = Version::from_bcd(u32::from(usb_dev.bcd_device));
    if let Some(cur) = &current
        && usb_version != *cur
    {
        bail!(
            "the USB device reports firmware {usb_version} but the DAC reported {cur} over HID; \
             refusing because they may not be the same unit"
        );
    }

    // 3b. Lessons from the first real flash (2026-12-05): nothing else may
    // talk to the DAC around 0xF2, and a DAC that is already stuck must be
    // power-cycled first.
    check_surroundings(&usb_dev)?;

    // 4. Summary.
    if !quiet {
        let mut e = std::io::stderr().lock();
        writeln!(e, "\nDAC       E50 II at {}", usb_dev.location)?;
        match &dac {
            Some(d) => writeln!(
                e,
                "current   {} (XMOS {}), USB audio {}",
                d.version, d.xmos, d.uac
            )?,
            None => writeln!(e, "current   unknown (recovery: the DAC is in DFU mode)")?,
        }
        writeln!(
            e,
            "new       {}",
            chosen
                .version
                .as_ref()
                .map_or("unknown".into(), Version::to_string)
        )?;
        writeln!(e, "image     {}", chosen.source)?;
        writeln!(
            e,
            "          {} bytes, MD5 {}",
            chosen.image.len(),
            chosen.image.md5()
        )?;
        if let Some(n) = &chosen.notes {
            writeln!(e, "notes")?;
            for line in n.lines() {
                writeln!(e, "  {}", line.trim())?;
            }
        }
        if chosen.factory_reset {
            writeln!(
                e,
                "\nWARNING: Topping says this update resets the DAC to factory settings \
                 (volume, input, output and PEQ). Note them down first."
            )?;
        }
        writeln!(
            e,
            "\nThere is no backup: the DAC cannot read its firmware back. Do not unplug or power \
             off the DAC until this finishes (usually 1 to 3 minutes; the erase alone can take \
             up to 15). Audio stops during the update. Close TOPPING Home or other DAC apps first."
        )?;
        writeln!(
            e,
            "For the most reliable result, switch the DAC off and on just before updating, and \
             run no other DFU tool (dfu-util, a browser firmware page) before this."
        )?;
    }

    if cli.write.dry_run {
        if cli.json {
            return print(&json!({
                "result": "dry_run",
                "current": current,
                "new": chosen.version,
                "md5": chosen.image.md5(),
                "size": chosen.image.len(),
                "factory_reset": chosen.factory_reset,
                "plan": dfu::plan(&chosen.image, args.recover),
            }));
        }
        eprintln!("\ndry run; would now:");
        for (i, step) in dfu::plan(&chosen.image, args.recover).iter().enumerate() {
            eprintln!("  {}. {step}", i + 1);
        }
        eprintln!("nothing was sent to the DAC");
        return Ok(());
    }

    // 5. Confirmation.
    if !args.yes {
        if !std::io::stdin().is_terminal() {
            bail!("refusing to flash without confirmation; run in a terminal or pass --yes");
        }
        eprint!("\nType \"flash\" to continue: ");
        std::io::stderr().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        if line.trim() != "flash" {
            bail!("cancelled; nothing was sent to the DAC");
        }
    }

    // 6. Flash. Ctrl-C is ignored from here on.
    ignore_ctrl_c();
    let started = Instant::now();
    let mut last_pct = None;
    let mut report = |p: Progress| {
        if quiet {
            return;
        }
        match p {
            Progress::EnteringDfu => eprintln!("entering DFU mode..."),
            Progress::InDfuMode { serial_matched } => eprintln!(
                "in DFU mode ({})",
                if serial_matched {
                    "same serial"
                } else {
                    "no serial in DFU mode; it is the only E50 II connected"
                }
            ),
            Progress::Erasing => eprintln!("erasing (can take several minutes)..."),
            Progress::Writing { sent, total } => {
                let pct = sent * 100 / total.max(1);
                if last_pct.is_none_or(|l: usize| pct >= l + 5 || pct == 100)
                    && last_pct != Some(pct)
                {
                    eprintln!("writing {pct:>3}% ({sent} / {total} bytes)");
                    last_pct = Some(pct);
                }
            }
            Progress::Manifesting => eprintln!("finishing..."),
            Progress::Leaving => eprintln!("restarting the DAC (about 30 s)..."),
            Progress::Returned { bcd_device } => eprintln!(
                "back in normal mode with firmware {}",
                Version::from_bcd(u32::from(bcd_device))
            ),
        }
    };
    let outcome = dfu::flash(
        &mut bus,
        &target,
        &chosen.image,
        &Timing::default(),
        &mut report,
    )
    .map_err(|e| anyhow::Error::new(Advice::from(&e)).context(e.to_string()))?;
    let now = Version::from_bcd(u32::from(outcome.bcd_device));
    let matches = chosen.version.as_ref().is_none_or(|v| *v == now);
    if cli.json {
        return print(&json!({
            "result": if matches { "flashed" } else { "flashed_version_mismatch" },
            "previous": current,
            "now": now,
            "expected": chosen.version,
            "seconds": started.elapsed().as_secs(),
        }));
    }
    if matches {
        println!(
            "done in {} s: the DAC now runs {now}. `{BIN} info` shows all versions.",
            started.elapsed().as_secs()
        );
        Ok(())
    } else {
        Err(anyhow!(
            "the flash finished but the DAC reports {now}, not {}; check with `{BIN} info`",
            chosen.version.expect("checked")
        ))
    }
}

/// Refuse when something around the DAC makes 0xF2 risky. Linux only;
/// elsewhere these checks are not available and the summary asks the user.
fn check_surroundings(dev: &dfu::UsbDevice) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let gui = running(&["topcontrol"]);
        if !gui.is_empty() {
            bail!(
                "the Top Control app is running ({}); quit it from its tray menu (or `systemctl \
                 --user stop topcontrol`) so nothing else talks to the DAC during the update",
                gui.join(", ")
            );
        }
        if let Some(port) = &dev.port {
            let lines = stuck_signs(port);
            if !lines.is_empty() {
                bail!(
                    "the kernel logged USB errors for the DAC since it last connected, a sign it \
                     is stuck (it answers HID but not audio or DFU):\n  {}\nSwitch the DAC off \
                     and on, then run this again",
                    lines.join("\n  ")
                );
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = dev;
    Ok(())
}

/// Running processes with one of these names, as "name (pid N)".
#[cfg(target_os = "linux")]
fn running(names: &[&str]) -> Vec<String> {
    let me = std::process::id().to_string();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    procs
        .flatten()
        .filter_map(|p| {
            let pid = p.file_name().into_string().ok()?;
            if pid == me || !pid.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let comm = std::fs::read_to_string(p.path().join("comm")).ok()?;
            let comm = comm.trim();
            names.contains(&comm).then(|| format!("{comm} (pid {pid})"))
        })
        .collect()
}

/// Kernel log lines since the DAC last enumerated on `port` that show the
/// wedged state seen on 2026-12-05 and 2026-12-06: "-71" protocol errors and
/// "clock source N is not valid". Best effort: empty if the journal cannot
/// be read.
#[cfg(target_os = "linux")]
fn stuck_signs(port: &str) -> Vec<String> {
    let out = match std::process::Command::new("journalctl")
        .args(["-k", "-b", "-o", "cat", "-q", "--no-pager", "-n", "50000"])
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            tracing::debug!("journalctl exited with {}", o.status);
            return Vec::new();
        }
        Err(e) => {
            tracing::debug!("journalctl: {e}");
            return Vec::new();
        }
    };
    scan_kernel_log(&String::from_utf8_lossy(&out), port)
}

/// The pure part of [`stuck_signs`], for tests.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn scan_kernel_log(log: &str, port: &str) -> Vec<String> {
    let tag = format!("usb {port}:");
    let lines: Vec<&str> = log.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| l.contains(&tag) && l.contains("New USB device found"))
        .map_or(0, |i| i + 1);
    lines[start..]
        .iter()
        .filter(|l| l.contains(&tag))
        .filter(|l| {
            l.contains("err -71")
                || l.contains("error -71")
                || (l.contains("clock source") && l.contains("not valid"))
        })
        .map(|l| l.trim().to_owned())
        .collect()
}

/// Recovery advice for a failed flash, by how far it got. Printed as the
/// root cause under the error.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Advice(String);

impl From<&FlashError> for Advice {
    fn from(e: &FlashError) -> Self {
        Advice(match e.stage {
            Stage::Preflight => "nothing was sent to the DAC".into(),
            Stage::EnterDfu => format!(
                "nothing was written. Power-cycle the DAC (switch it off and on, or unplug \
                 and replug USB), wait for it to start, then run `{BIN} firmware update` again"
            ),
            Stage::Download => format!(
                "the DAC is in DFU mode and its firmware is incomplete. Run `{BIN} firmware \
                 update --recover` with the same image (--file or --version) to retry. If the \
                 DAC does not respond, power-cycle it first, then retry; if it then starts \
                 normally, run `{BIN} firmware update` instead"
            ),
            Stage::Return => format!(
                "the image was written but the DAC did not come back. Wait a minute, then \
                 power-cycle it and check with `{BIN} info`"
            ),
        })
    }
}

static WARNED: AtomicBool = AtomicBool::new(false);

fn ignore_ctrl_c() {
    // Interrupting mid-flash would leave a half-written image.
    let _ = ctrlc::set_handler(|| {
        if !WARNED.swap(true, Ordering::Relaxed) {
            eprintln!("\nCtrl-C ignored: interrupting now would leave the DAC half-flashed");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::scan_kernel_log;

    const LOG: &str = "\
usb 2-12: 1:1: cannot set freq 48000 (v2/v3): err -71
usb 2-12: USB disconnect, device number 62
usb 2-12: new high-speed USB device number 74 using xhci_hcd
usb 2-12: New USB device found, idVendor=152a, idProduct=8750, bcdDevice= 1.69
usb 2-3: clock source 7 is not valid, cannot use
hid-generic 0003:152A:8750.0031: input,hidraw8: USB HID v1.10 Device
";

    #[test]
    fn old_errors_before_the_last_connect_do_not_count() {
        assert!(scan_kernel_log(LOG, "2-12").is_empty());
    }

    #[test]
    fn errors_since_the_last_connect_do() {
        let log = format!(
            "{LOG}usb 2-12: uac_clock_source_is_valid(): cannot get clock validity for id 41\n\
             usb 2-12: clock source 41 is not valid, cannot use\n\
             usb 2-12: 1:1: cannot get freq (v2/v3): err -71\n"
        );
        let hits = scan_kernel_log(&log, "2-12");
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert!(hits[0].contains("clock source 41"));
    }

    #[test]
    fn other_ports_are_ignored() {
        // 2-3 never re-enumerated in this log, so its error counts for 2-3...
        assert_eq!(scan_kernel_log(LOG, "2-3").len(), 1);
        // ...but never for 2-12.
        let only_other = "usb 2-3: 1:1: cannot get freq (v2/v3): err -71\n";
        assert!(scan_kernel_log(only_other, "2-12").is_empty());
    }
}
