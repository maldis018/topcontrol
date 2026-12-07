//! Single instance without D-Bus (macOS and Windows; Linux uses `single.rs`).
//!
//! The first copy holds an exclusive lock on `instance.lock` for as long as
//! it runs (the OS drops it however the process ends, so a crash leaves no
//! stale lock) and listens for a "show" request. A later copy fails to take
//! the lock, asks the first one to show its window (unless it was started
//! with `--hidden`) and exits.
//!
//! The request goes over `instance.sock`, a Unix socket, on Unix. Windows
//! has no Unix sockets in std, so there the first copy listens on a
//! loopback TCP port and writes it to `instance.port` (the lock file itself
//! can't hold it: Windows locks are mandatory, so a second copy couldn't
//! read it). Anyone on the machine could connect to that port, but all a
//! connection can do is show the window.
//!
//! A copy started by the updater (`--restarted`) waits for the lock
//! instead of handing over: on Windows the old copy spawns the new one
//! before it exits, so the lock is still held for a moment. On macOS the
//! restart is `exec`, and the lock file is close-on-exec, so it is free at
//! once.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use tracing::{info, warn};

/// Ask the running copy to show its window. It binds its socket (or
/// writes its port) just after taking the lock, so a copy started in that
/// moment retries briefly instead of giving up at once.
fn ask_to_show(endpoint: &Path) -> io::Result<()> {
    let mut tries = 10;
    loop {
        match transport::ask_to_show(endpoint) {
            Err(_) if tries > 1 => {
                tries -= 1;
                thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// How long a later copy gets to send its request. Without a limit, a
/// client that connects and sends nothing would block the listener, and
/// with it every later "show" request.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Read one request from a later copy.
fn handle(conn: impl io::Read, show: &dyn Fn()) {
    let mut line = String::new();
    if BufReader::new(conn).read_line(&mut line).is_ok() && line.trim() == "show" {
        show();
    }
}

fn spawn_listener(serve: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name("instance".into())
        .spawn(serve)
        .map(drop)
}

pub enum Claim {
    /// This is the first copy. Keep the guard for the life of the app.
    First(Guard),
    /// Another copy is running (and was asked to show its window).
    Handed,
}

/// Holds the lock; removes the socket (or port file) on a normal exit.
pub struct Guard {
    _lock: File,
    endpoint: PathBuf,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
    }
}

/// The app's directory for these files: the per-user cache directory
/// (`%LOCALAPPDATA%\topcontrol` on Windows).
pub fn default_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("topcontrol"))
}

/// Claim the single instance in `dir`. `show` runs (on the listener thread)
/// whenever a later copy asks for the window. While another copy holds the
/// lock, keep trying for up to `wait` before handing over to it.
pub fn claim(
    dir: &Path,
    hidden: bool,
    wait: Duration,
    show: impl Fn() + Send + 'static,
) -> io::Result<Claim> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))?;
    let endpoint = dir.join(transport::ENDPOINT);
    let deadline = Instant::now() + wait;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(fs::TryLockError::WouldBlock) => {
                if !hidden {
                    match ask_to_show(&endpoint) {
                        Ok(()) => info!("already running; asked it to show its window"),
                        Err(e) => warn!("already running, but couldn't reach it: {e}"),
                    }
                }
                return Ok(Claim::Handed);
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    if !wait.is_zero() {
        info!("single instance: took over the lock");
    }

    // We hold the lock, so any socket or port file left here is stale.
    let _ = fs::remove_file(&endpoint);
    transport::serve(&endpoint, show)?;
    Ok(Claim::First(Guard {
        _lock: lock,
        endpoint,
    }))
}

#[cfg(unix)]
mod transport {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub const ENDPOINT: &str = "instance.sock";

    pub fn ask_to_show(sock: &Path) -> io::Result<()> {
        UnixStream::connect(sock)?.write_all(b"show\n")
    }

    #[cfg(test)]
    pub fn connect_silent(sock: &Path) -> UnixStream {
        UnixStream::connect(sock).unwrap()
    }

    pub fn serve(sock: &Path, show: impl Fn() + Send + 'static) -> io::Result<()> {
        let listener = UnixListener::bind(sock)?;
        fs::set_permissions(sock, fs::Permissions::from_mode(0o600))?;
        spawn_listener(move || {
            for conn in listener.incoming().flatten() {
                let _ = conn.set_read_timeout(Some(READ_TIMEOUT));
                handle(conn, &show);
            }
        })
    }
}

#[cfg(windows)]
mod transport {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

    pub const ENDPOINT: &str = "instance.port";

    pub fn ask_to_show(port_file: &Path) -> io::Result<()> {
        let port: u16 = fs::read_to_string(port_file)?
            .trim()
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        TcpStream::connect_timeout(&addr, Duration::from_secs(2))?.write_all(b"show\n")
    }

    #[cfg(test)]
    pub fn connect_silent(port_file: &Path) -> TcpStream {
        let port: u16 = fs::read_to_string(port_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap()
    }

    pub fn serve(port_file: &Path, show: impl Fn() + Send + 'static) -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        // Written whole and renamed into place, so a reader never sees a
        // half-written number.
        let tmp = port_file.with_extension("port.tmp");
        fs::write(&tmp, format!("{port}\n"))?;
        fs::rename(&tmp, port_file)?;
        spawn_listener(move || {
            for conn in listener.incoming().flatten() {
                let _ = conn.set_read_timeout(Some(READ_TIMEOUT));
                handle(conn, &show);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("topcontrol-instance-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_copy_started_before_the_first_one_listens_still_reaches_it() {
        // The first copy has the lock but hasn't bound its socket or written
        // its port yet.
        let d = dir("early");
        fs::create_dir_all(&d).unwrap();
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join("instance.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let d2 = d.clone();
        let second = thread::spawn(move || claim(&d2, false, Duration::ZERO, || {}).unwrap());
        thread::sleep(Duration::from_millis(300));
        let (tx, rx) = channel();
        transport::serve(&d.join(transport::ENDPOINT), move || tx.send(()).unwrap()).unwrap();
        assert!(matches!(second.join().unwrap(), Claim::Handed));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("show request once it listens");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn second_copy_hands_over_and_asks_to_show() {
        let d = dir("show");
        let (tx, rx) = channel();
        let first = claim(&d, false, Duration::ZERO, move || tx.send(()).unwrap()).unwrap();
        assert!(matches!(first, Claim::First(_)));
        assert!(matches!(
            claim(&d, false, Duration::ZERO, || {}).unwrap(),
            Claim::Handed
        ));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("show request");
        drop(first);
        assert!(
            !d.join(transport::ENDPOINT).exists(),
            "endpoint removed on exit"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_silent_client_does_not_block_later_requests() {
        let d = dir("silent");
        let (tx, rx) = channel();
        let _first = claim(&d, false, Duration::ZERO, move || tx.send(()).unwrap()).unwrap();
        // Connects and sends nothing (any local process could).
        let _silent = transport::connect_silent(&d.join(transport::ENDPOINT));
        assert!(matches!(
            claim(&d, false, Duration::ZERO, || {}).unwrap(),
            Claim::Handed
        ));
        rx.recv_timeout(READ_TIMEOUT + Duration::from_secs(5))
            .expect("show request after the silent client timed out");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn hidden_second_copy_sends_nothing() {
        let d = dir("hidden");
        let (tx, rx) = channel();
        let _first = claim(&d, false, Duration::ZERO, move || tx.send(()).unwrap()).unwrap();
        assert!(matches!(
            claim(&d, true, Duration::ZERO, || {}).unwrap(),
            Claim::Handed
        ));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn lock_is_free_again_after_exit_and_stale_endpoint_is_replaced() {
        let d = dir("again");
        drop(claim(&d, false, Duration::ZERO, || {}).unwrap());
        // A crash leaves the socket or port file behind; the next start copes.
        fs::write(d.join(transport::ENDPOINT), b"").unwrap();
        assert!(matches!(
            claim(&d, false, Duration::ZERO, || {}).unwrap(),
            Claim::First(_)
        ));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn restarted_copy_waits_for_the_exiting_one() {
        // The updater's restart on Windows: the new copy starts while the
        // old one still holds the lock, and must take over, not hand over.
        let d = dir("wait");
        let first = claim(&d, false, Duration::ZERO, || {}).unwrap();
        let (tx, rx) = channel();
        let d2 = d.clone();
        let second = thread::spawn(move || {
            let c = claim(&d2, true, Duration::from_secs(10), || {}).unwrap();
            tx.send(()).unwrap();
            matches!(c, Claim::First(_))
        });
        // Still waiting while the first copy runs.
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
        drop(first);
        rx.recv_timeout(Duration::from_secs(5)).expect("took over");
        assert!(second.join().unwrap(), "the restarted copy is the first");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn waiting_gives_up_and_hands_over() {
        let d = dir("giveup");
        let _first = claim(&d, false, Duration::ZERO, || {}).unwrap();
        let t = Instant::now();
        assert!(matches!(
            claim(&d, true, Duration::from_millis(300), || {}).unwrap(),
            Claim::Handed
        ));
        assert!(t.elapsed() >= Duration::from_millis(300));
        let _ = fs::remove_dir_all(&d);
    }
}
