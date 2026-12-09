//! `DeviceError` (Kotlin `DeviceException`) and its mapping from the
//! session and guard errors.

use topctl_device::SessionError;
use topctl_device::guard::GuardedError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum DeviceError {
    /// Nothing was sent: a safety rule (jump guard, mute first, DSD filter
    /// lock), the device's own limits (range, option mask, fixed volume in
    /// DAC mode) or a bad argument refused it.
    #[error("refused: {reason}")]
    Refused { reason: String },
    /// `connect` hasn't succeeded yet.
    #[error("not connected")]
    NotConnected,
    /// `connect` was called on a `Device` that is already connected.
    #[error("already connected")]
    AlreadyConnected,
    /// The session is over (detach, read error, heartbeat failure, or
    /// `shutdown`). A `Device` is single use: make a new one to reconnect.
    #[error("disconnected: {reason}")]
    Disconnected { reason: String },
    #[error("timed out waiting for {what}")]
    Timeout { what: String },
    /// Anything else, such as a write the device didn't confirm or a failed
    /// interrupt OUT transfer.
    #[error("failed: {reason}")]
    Failed { reason: String },
}

impl DeviceError {
    pub(crate) fn refused(reason: impl Into<String>) -> Self {
        Self::Refused {
            reason: reason.into(),
        }
    }
}

impl From<SessionError> for DeviceError {
    fn from(e: SessionError) -> Self {
        match e {
            SessionError::Timeout(what) => Self::Timeout { what: what.into() },
            SessionError::Disconnected(reason) => Self::Disconnected { reason },
            SessionError::Refused(r) => Self::refused(r.to_string()),
            SessionError::Rejected(r) => Self::refused(r.to_string()),
            e @ (SessionError::Unverified(_) | SessionError::Io(_)) => Self::Failed {
                reason: e.to_string(),
            },
        }
    }
}

impl From<GuardedError> for DeviceError {
    fn from(e: GuardedError) -> Self {
        match e {
            GuardedError::Refused(r) => Self::refused(r.to_string()),
            GuardedError::Session(e) => e.into(),
        }
    }
}

/// The reason text of a dead session, without the "device connection
/// lost" prefix when there is one.
pub(crate) fn reason(e: SessionError) -> String {
    match e {
        SessionError::Disconnected(r) => r,
        e => e.to_string(),
    }
}
