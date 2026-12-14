//! Default output detection and OS-volume hold over PipeWire's PulseAudio
//! server, using the pure-Rust `pulseaudio` crate at protocol level (its
//! high-level client wraps neither SetSinkVolume nor Subscribe).
//!
//! Two sockets: one only receives subscription events, the other carries
//! request/reply commands, so replies never interleave with events.

use std::ffi::CString;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, anyhow};
use pulseaudio::protocol::{self, Command, SubscriptionEventFacility, SubscriptionMask};

use crate::ctl::{Msg, OsAudio, OsVolume};

/// USB IDs of the E50 II, as PipeWire puts them in the sink properties.
const VENDOR: &str = "0x152a";
const PRODUCT: &str = "0x8750";

pub struct Conn {
    sock: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

impl Conn {
    pub fn connect(name: &str) -> Result<Self> {
        let path =
            pulseaudio::socket_path_from_env().ok_or_else(|| anyhow!("no PulseAudio socket"))?;
        let mut sock =
            BufReader::new(UnixStream::connect(&path).with_context(|| format!("{path:?}"))?);
        let cookie = pulseaudio::cookie_path_from_env()
            .and_then(|p| std::fs::read(p).ok())
            .unwrap_or_default();
        let auth = protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        };
        protocol::write_command_message(
            sock.get_mut(),
            0,
            &Command::Auth(auth),
            protocol::MAX_VERSION,
        )?;
        let (_, reply) =
            protocol::read_reply_message::<protocol::AuthReply>(&mut sock, protocol::MAX_VERSION)?;
        let version = protocol::MAX_VERSION.min(reply.version);
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, CString::new(name)?);
        protocol::write_command_message(
            sock.get_mut(),
            1,
            &Command::SetClientName(props),
            version,
        )?;
        protocol::read_reply_message::<protocol::SetClientNameReply>(&mut sock, version)?;
        Ok(Self {
            sock,
            version,
            seq: 2,
        })
    }

    fn next_seq(&mut self) -> u32 {
        self.seq += 1;
        self.seq
    }

    fn request<T: protocol::CommandReply>(&mut self, cmd: Command) -> Result<T> {
        let seq = self.next_seq();
        protocol::write_command_message(self.sock.get_mut(), seq, &cmd, self.version)?;
        let (got, reply) = protocol::read_reply_message::<T>(&mut self.sock, self.version)?;
        if got != seq {
            return Err(anyhow!("reply seq {got}, expected {seq}"));
        }
        Ok(reply)
    }

    fn ack(&mut self, cmd: Command) -> Result<()> {
        let seq = self.next_seq();
        protocol::write_command_message(self.sock.get_mut(), seq, &cmd, self.version)?;
        let got = protocol::read_ack_message(&mut self.sock)?;
        if got != seq {
            return Err(anyhow!("ack seq {got}, expected {seq}"));
        }
        Ok(())
    }

    /// Start receiving events on this connection. Use a separate
    /// connection for requests afterwards.
    pub fn subscribe(mut self) -> Result<Events> {
        self.ack(Command::Subscribe(
            SubscriptionMask::SINK | SubscriptionMask::SERVER,
        ))?;
        Ok(Events(self))
    }

    pub fn default_sink_name(&mut self) -> Result<Option<String>> {
        let info: protocol::ServerInfo = self.request(Command::GetServerInfo)?;
        Ok(info
            .default_sink_name
            .map(|s| s.to_string_lossy().into_owned()))
    }

    pub fn sink(&mut self, name: &str) -> Result<Sink> {
        let info: protocol::SinkInfo =
            self.request(Command::GetSinkInfo(protocol::GetSinkInfo {
                index: None,
                name: Some(CString::new(name)?),
            }))?;
        Ok(Sink::from_info(&info))
    }

    pub fn sinks(&mut self) -> Result<Vec<Sink>> {
        let list: protocol::SinkInfoList = self.request(Command::GetSinkInfoList)?;
        Ok(list.iter().map(Sink::from_info).collect())
    }

    /// Set every channel of a sink to the same linear (cubic) factor.
    pub fn set_sink_volume(
        &mut self,
        index: u32,
        channels: u8,
        volume: protocol::Volume,
    ) -> Result<()> {
        let mut cv = protocol::ChannelVolume::empty();
        for _ in 0..channels {
            cv.push(volume);
        }
        self.ack(Command::SetSinkVolume(protocol::SetDeviceVolumeParams {
            device_index: Some(index),
            device_name: None,
            volume: cv,
        }))
    }
}

pub struct Events(Conn);

/// What an event was about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Server,
    Sink(Option<u32>),
}

impl Events {
    /// Block until the next sink or server event.
    pub fn next(&mut self) -> Result<EventKind> {
        loop {
            let (_, cmd) = protocol::read_command_message(&mut self.0.sock, self.0.version)?;
            if let Command::SubscribeEvent(ev) = cmd {
                match ev.event_facility {
                    SubscriptionEventFacility::Server => return Ok(EventKind::Server),
                    SubscriptionEventFacility::Sink => return Ok(EventKind::Sink(ev.index)),
                    _ => {}
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Sink {
    pub index: u32,
    pub name: String,
    pub is_e50: bool,
    pub channels: u8,
    /// Per-channel raw volumes (PA_VOLUME_NORM = 65536 is 100%).
    pub volumes: Vec<u32>,
}

fn prop(info: &protocol::SinkInfo, key: &str) -> Option<String> {
    let b = info.props.get_bytes(CString::new(key).ok()?)?;
    let b = b.strip_suffix(&[0]).unwrap_or(b);
    Some(String::from_utf8_lossy(b).into_owned())
}

impl Sink {
    fn from_info(info: &protocol::SinkInfo) -> Self {
        let volumes: Vec<u32> = info.cvolume.channels().iter().map(|v| v.as_u32()).collect();
        Self {
            index: info.index,
            name: info.name.to_string_lossy().into_owned(),
            is_e50: prop(info, "device.vendor.id").as_deref() == Some(VENDOR)
                && prop(info, "device.product.id").as_deref() == Some(PRODUCT),
            channels: volumes.len() as u8,
            volumes,
        }
    }

    pub fn at_norm(&self) -> bool {
        self.volumes
            .iter()
            .all(|&v| v == protocol::Volume::NORM.as_u32())
    }

    /// Loudest channel in dB relative to 100% (PulseAudio's cubic mapping).
    pub fn max_db(&self) -> f64 {
        let max = self.volumes.iter().copied().max().unwrap_or(0);
        f64::from(protocol::Volume::from_u32_clamped(max).to_db())
    }

    pub fn percent(&self) -> f64 {
        let max = self.volumes.iter().copied().max().unwrap_or(0);
        f64::from(max) * 100.0 / f64::from(protocol::Volume::NORM.as_u32())
    }
}

impl From<&Sink> for OsVolume {
    fn from(s: &Sink) -> Self {
        OsVolume {
            id: s.index,
            name: s.name.clone(),
            percent: s.percent(),
            max_db: s.max_db(),
            at_norm: s.at_norm(),
        }
    }
}

/// [`OsAudio`] over the PulseAudio command connection.
struct Pulse {
    cmd: Conn,
    /// The E50 II sink's channel count, from the last `e50()`.
    channels: u8,
}

impl OsAudio for Pulse {
    fn default_output(&mut self) -> Result<(String, bool)> {
        let name = self.cmd.default_sink_name()?.unwrap_or_default();
        let is_e50 = !name.is_empty() && self.cmd.sink(&name).is_ok_and(|s| s.is_e50);
        Ok((name, is_e50))
    }

    fn e50(&mut self) -> Result<Option<OsVolume>> {
        let sinks = self.cmd.sinks().map_err(|e| anyhow!("list sinks: {e:#}"))?;
        let found = sinks.iter().find(|s| s.is_e50);
        if let Some(s) = found {
            self.channels = s.channels;
        }
        Ok(found.map(OsVolume::from))
    }

    fn set_norm(&mut self, v: &OsVolume) -> Result<OsVolume> {
        self.cmd
            .set_sink_volume(v.id, self.channels, protocol::Volume::NORM)?;
        Ok((&self.cmd.sink(&v.name)?).into())
    }

    fn set_db(&mut self, v: &OsVolume, max_db: f64) -> Result<OsVolume> {
        // from_linear rounds the raw value down, so never louder than asked.
        let linear = 10f32.powf(max_db.min(0.0) as f32 / 20.0);
        self.cmd
            .set_sink_volume(v.id, self.channels, protocol::Volume::from_linear(linear))?;
        Ok((&self.cmd.sink(&v.name)?).into())
    }
}

/// `ctl::Connect` for PulseAudio: a command connection, and a second one
/// whose events a thread forwards (so replies never interleave with
/// events).
pub fn connector() -> crate::ctl::Connect {
    Box::new(|tx: Sender<Msg>| {
        let cmd = Conn::connect("topcontrol").context("command connection")?;
        let mut events = Conn::connect("topcontrol events")
            .context("event connection")?
            .subscribe()?;
        std::thread::Builder::new()
            .name("pa-events".into())
            .spawn(move || {
                loop {
                    match events.next() {
                        Ok(_) => {
                            if tx.send(Msg::Os).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::OsLost(format!("PulseAudio event stream: {e:#}")));
                            return;
                        }
                    }
                }
            })?;
        Ok(Box::new(Pulse { cmd, channels: 2 }) as Box<dyn OsAudio>)
    })
}
