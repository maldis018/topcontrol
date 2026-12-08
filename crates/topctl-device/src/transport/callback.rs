//! Callback transport, for front ends that own the USB I/O themselves
//! (Android, where an app can't open `/dev/hidraw` and gets the device from
//! `UsbManager`).
//!
//! The front end reads interrupt IN reports and hands them in through a
//! [`ReportFeeder`]. Writes go out through a [`ReportSink`] the front end
//! supplies: it receives exactly the 16 frame bytes (the report without the
//! leading report ID 0) to send as one interrupt OUT transfer, and nothing
//! else. The writer re-checks every frame with [`check_outgoing`] before
//! calling the sink, as the hidapi writer does, so a sink can only ever see
//! bytes that passed the guard twice. The sink must not build or alter
//! frames of its own.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use topctl_proto::command::check_outgoing;
use topctl_proto::frame::FRAME_LEN;

use super::{FrameReader, FrameWriter, GuardedBytes, Report};

/// Where guarded frames go: one interrupt OUT transfer per call.
pub trait ReportSink: Send {
    fn send(&mut self, frame: &[u8; FRAME_LEN]) -> io::Result<()>;
}

impl<F: FnMut(&[u8; FRAME_LEN]) -> io::Result<()> + Send> ReportSink for F {
    fn send(&mut self, frame: &[u8; FRAME_LEN]) -> io::Result<()> {
        self(frame)
    }
}

/// Hands reports read by the front end to the session's reader. Dropping
/// every feeder (or calling [`ReportFeeder::close`]) ends the session's
/// reader with an error, as an unplug would.
#[derive(Clone)]
pub struct ReportFeeder(Sender<Option<Report>>);

impl ReportFeeder {
    /// Pass one report. Longer reports are cut to 16 bytes (the endpoint's
    /// packets can be up to 64), shorter ones zero-padded. Returns false once
    /// the reader is gone.
    pub fn push(&self, bytes: &[u8]) -> bool {
        let mut r = [0u8; FRAME_LEN];
        let n = bytes.len().min(FRAME_LEN);
        r[..n].copy_from_slice(&bytes[..n]);
        self.0.send(Some(r)).is_ok()
    }

    /// Report the device as gone (detach or read error).
    pub fn close(&self) {
        let _ = self.0.send(None);
    }
}

pub struct CallbackReader(Receiver<Option<Report>>);

impl FrameReader for CallbackReader {
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        match self.0.recv_timeout(timeout) {
            Ok(Some(r)) => Ok(Some(r)),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "front end closed the device",
            )),
            Err(RecvTimeoutError::Timeout) => Ok(None),
        }
    }
}

pub struct CallbackWriter(Box<dyn ReportSink>);

impl FrameWriter for CallbackWriter {
    fn write(&mut self, bytes: &GuardedBytes) -> io::Result<()> {
        let b = bytes.as_bytes();
        check_outgoing(b).map_err(io::Error::other)?;
        let mut frame = [0u8; FRAME_LEN];
        frame.copy_from_slice(&b[1..]);
        self.0.send(&frame)
    }
}

/// A reader and writer for [`crate::Session::open`], plus the feeder the
/// front end pushes reports into.
pub fn callback_transport(
    sink: Box<dyn ReportSink>,
) -> (CallbackReader, CallbackWriter, ReportFeeder) {
    let (tx, rx) = mpsc::channel();
    (CallbackReader(rx), CallbackWriter(sink), ReportFeeder(tx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Session, SessionConfig};
    use std::sync::{Arc, Mutex};
    use topctl_proto::command::{HANDSHAKE_READ, id};
    use topctl_proto::frame::{Frame, FrameKind};
    use topctl_proto::{Request, synthetic};

    fn reports(cmd: u16) -> Vec<Report> {
        synthetic::connect_sequence(&synthetic::settings_words())
            .into_iter()
            .filter(|b| matches!(Frame::decode(b), Ok(Some(f)) if f.cmd == cmd))
            .collect()
    }

    #[test]
    fn writer_sends_the_16_frame_bytes() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let s = sent.clone();
        let (_r, mut w, _f) = callback_transport(Box::new(move |b: &[u8; FRAME_LEN]| {
            s.lock().unwrap().push(*b);
            Ok(())
        }));
        let g = GuardedBytes::new(&Request::read(id::GET_SETTINGS).unwrap(), false).unwrap();
        w.write(&g).unwrap();
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(&sent[0][..], &g.as_bytes()[1..]);
    }

    type Sent = Arc<Mutex<Vec<[u8; FRAME_LEN]>>>;

    /// A sink that records everything it is given.
    fn recording_sink() -> (Box<dyn ReportSink>, Sent) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let s = sent.clone();
        let sink = move |b: &[u8; FRAME_LEN]| {
            s.lock().unwrap().push(*b);
            Ok(())
        };
        (Box::new(sink), sent)
    }

    /// `GuardedBytes` can only be built from a checked request outside the
    /// `transport` module; its tuple field is visible to this child module,
    /// so the tests can hold bytes that `check_outgoing` refuses.
    #[test]
    fn writer_never_passes_a_refused_frame_to_the_sink() {
        let ok = GuardedBytes::new(&Request::read(id::GET_SETTINGS).unwrap(), false).unwrap();
        // A write to a command the guard only allows to be read.
        let write_not_allowed = Frame {
            kind: FrameKind::WriteNack,
            total: 1,
            cur: 1,
            cmd: id::GET_SETTINGS,
            data: 1,
        }
        .encode(false);
        let mut with_report_id = *ok.as_bytes();
        with_report_id[0] = 1;
        let mut with_write_not_allowed = [0u8; 17];
        with_write_not_allowed[1..].copy_from_slice(&write_not_allowed);

        for refused in [with_report_id, with_write_not_allowed, [0u8; 17]] {
            assert!(
                check_outgoing(&refused).is_err(),
                "{refused:?} should be refused"
            );
            let (sink, sent) = recording_sink();
            let (_r, mut w, _f) = callback_transport(sink);
            assert!(w.write(&GuardedBytes(refused)).is_err());
            assert!(sent.lock().unwrap().is_empty(), "sink saw {refused:?}");
        }
    }

    #[test]
    fn writer_returns_the_sinks_error() {
        let (_r, mut w, _f) = callback_transport(Box::new(|_: &[u8; FRAME_LEN]| {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "usb gone"))
        }));
        let g = GuardedBytes::new(&Request::read(id::GET_SETTINGS).unwrap(), false).unwrap();
        assert_eq!(w.write(&g).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn reader_errors_once_every_feeder_is_gone_and_push_reports_it() {
        let (mut r, _w, f) = callback_transport(Box::new(|_: &[u8; FRAME_LEN]| Ok(())));
        let f2 = f.clone();
        drop(f);
        // One feeder is still alive: a timeout, not an error.
        assert!(r.read(Duration::from_millis(5)).unwrap().is_none());
        drop(f2);
        let err = r.read(Duration::from_millis(5)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        let (r, _w, f) = callback_transport(Box::new(|_: &[u8; FRAME_LEN]| Ok(())));
        drop(r);
        assert!(!f.push(&[1]));
    }

    #[test]
    fn reader_pads_cuts_times_out_and_closes() {
        let (mut r, _w, f) = callback_transport(Box::new(|_: &[u8; FRAME_LEN]| Ok(())));
        assert!(r.read(Duration::from_millis(5)).unwrap().is_none());
        let mut long = [7u8; 64];
        long[0] = 1;
        assert!(f.push(&long));
        let got = r.read(Duration::from_millis(5)).unwrap().unwrap();
        assert_eq!(got[0], 1);
        assert_eq!(got[15], 7);
        assert!(f.push(&[9, 9]));
        assert_eq!(r.read(Duration::from_millis(5)).unwrap().unwrap()[2], 0);
        f.close();
        assert!(r.read(Duration::from_millis(5)).is_err());
    }

    /// A full session over the callback transport: the sink plays a device
    /// that answers the handshake and a settings read.
    #[test]
    fn session_over_callback_transport() {
        let feeder: Arc<Mutex<Option<ReportFeeder>>> = Arc::new(Mutex::new(None));
        let fd = feeder.clone();
        let written = Arc::new(Mutex::new(Vec::new()));
        let wr = written.clone();
        let sink = move |b: &[u8; FRAME_LEN]| {
            let f = Frame::decode(b).unwrap().unwrap();
            wr.lock().unwrap().push((f.kind, f.cmd));
            let mut out: Vec<Report> = vec![[0u8; FRAME_LEN]; 3];
            match (f.kind, f.cmd) {
                (FrameKind::ReadNack, HANDSHAKE_READ) => {
                    out.push(
                        Frame {
                            kind: FrameKind::ReadNack,
                            total: 1,
                            cur: 1,
                            cmd: HANDSHAKE_READ,
                            data: 0xc0,
                        }
                        .encode(true),
                    );
                }
                (FrameKind::ReadNack, id::GET_SETTINGS) => out.extend(reports(id::GET_SETTINGS)),
                _ => {}
            }
            let guard = fd.lock().unwrap();
            let feeder = guard.as_ref().unwrap();
            for r in out {
                feeder.push(&r);
            }
            Ok(())
        };
        let (r, w, f) = callback_transport(Box::new(sink));
        *feeder.lock().unwrap() = Some(f.clone());
        let config = SessionConfig {
            heartbeat_interval: Duration::from_millis(50),
            handshake_gap: Duration::from_millis(1),
            settle: Duration::from_millis(1),
            handshake_timeout: Duration::from_millis(500),
            ..SessionConfig::default()
        };
        let s = Session::open(Box::new(r), Box::new(w), config).unwrap();
        let settings = s.get_settings(Duration::from_secs(1)).unwrap();
        assert_eq!(settings.sample_rate.hz(), Some(48_000));
        assert!(s.idle_reports() > 0);
        std::thread::sleep(Duration::from_millis(120));
        f.close();
        std::thread::sleep(Duration::from_millis(150));
        assert!(s.health().is_err());
        drop(s);
        let written = written.lock().unwrap();
        assert_eq!(written[0], (FrameKind::WriteNack, id::CONNECT_STATE));
        assert!(written.contains(&(FrameKind::WriteNack, id::HEARTBEAT)));
    }
}
