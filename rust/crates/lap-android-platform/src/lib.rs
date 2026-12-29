//! Shared trusted local platform capability extracted from the Android adapter.
//! No lap-core, Telegram, network, OS permission, frame export, or input path.
#![forbid(unsafe_code)]

use lap_android::{CapturedFrame, ConsentRequest, LocalScreenSession, SessionId, SessionStatus};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PlatformError(&'static str);
impl PlatformError {
    pub fn message(self) -> &'static str { self.0 }
}
impl fmt::Display for PlatformError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result { out.write_str(self.0) }
}
impl std::error::Error for PlatformError {}

const UNAVAILABLE: PlatformError = PlatformError("Android local preview has no active, fresh consented frame.");
struct SharedState { guard: Mutex<LocalScreenSession> }
impl SharedState {
    fn lock(&self) -> Result<MutexGuard<'_, LocalScreenSession>, PlatformError> {
        self.guard.lock().map_err(|_| PlatformError("Android local preview state is unavailable."))
    }
}

/// Private capability retained by the trusted local visible Android UI and its
/// serialized projection callbacks. Never expose it to remote callers or IPC.
/// The platform must actually obtain OS permission, schedule deadlines and
/// stop/release MediaProjection resources; these Rust methods cannot do it.
pub struct AndroidPlatformBridge { shared: Arc<SharedState> }

/// A metadata-only reader. It cannot grant consent, retrieve encoded bytes,
/// stop the OS projection, or inject input. It reports freshness only if the
/// trusted platform supplies real freshly captured frames. A direct Surface
/// preview supplies no frames to this crate and therefore never reports one.
#[derive(Clone)]
pub struct AndroidLocalPreview { shared: Arc<SharedState> }

pub fn local_platform_pair() -> (AndroidPlatformBridge, AndroidLocalPreview) {
    let shared = Arc::new(SharedState { guard: Mutex::new(LocalScreenSession::new()) });
    (AndroidPlatformBridge { shared: Arc::clone(&shared) }, AndroidLocalPreview { shared })
}
impl AndroidPlatformBridge {
    pub fn request_from_local_ui(&self) -> Result<ConsentRequest, PlatformError> {
        self.shared.lock()?.request_consent().map_err(|_| PlatformError("Cannot create a local consent request."))
    }
    /// Call only from the actual successful OS permission callback, after
    /// obtaining MediaProjection and registering its revoke callback.
    pub fn confirm_os_projection(&self, request: ConsentRequest, lease: Duration) -> Result<SessionId, PlatformError> {
        self.shared.lock()?.confirm_projection(request, lease).map_err(|_| PlatformError("Cannot activate this local projection lease."))
    }
    pub fn deny_os_request(&self, request: ConsentRequest) -> Result<bool, PlatformError> {
        Ok(self.shared.lock()?.deny_consent(request))
    }
    /// Future trusted local frame path only, not the current direct Surface
    /// preview. Session, monotonic acquisition time and sequence are checked.
    pub fn submit_local_frame(&self, session: SessionId, sequence: u64, captured_at: Instant, frame: CapturedFrame) -> Result<(), PlatformError> {
        self.shared.lock()?.submit_frame(session, sequence, captured_at, frame).map_err(|_| UNAVAILABLE)
    }
    /// Short, non-reentrant trusted local render callback; do not copy, retain,
    /// log or transmit bytes. It runs under the lease lock; return promptly.
    pub fn with_local_frame(&self, session: SessionId, render: impl FnOnce(&CapturedFrame)) -> Result<(), PlatformError> {
        let mut guard = self.shared.lock()?;
        let frame = guard.latest_frame(session).map_err(|_| UNAVAILABLE)?.ok_or(UNAVAILABLE)?;
        render(frame);
        Ok(())
    }
    /// Actual OS onStop callback for the corresponding projection only.
    pub fn projection_stopped(&self, session: SessionId) -> Result<bool, PlatformError> {
        Ok(self.shared.lock()?.projection_stopped(session))
    }
    /// Revoke Rust access immediately; does NOT claim an Android OS stop.
    pub fn revoke_local_access(&self) -> Result<(), PlatformError> {
        self.shared.lock()?.stop();
        Ok(())
    }
    /// Trusted local service consults the deadline and releases its OS display.
    pub fn local_status(&self) -> Result<SessionStatus, PlatformError> {
        Ok(self.shared.lock()?.status())
    }
}
impl Drop for AndroidPlatformBridge {
    fn drop(&mut self) {
        match self.shared.guard.lock() {
            Ok(mut guard) => guard.stop(),
            Err(poisoned) => poisoned.into_inner().stop(),
        }
    }
}
impl AndroidLocalPreview {
    /// Generic metadata-only readiness. No session identifiers or screen data
    /// are exported by this handle. An OS lease without local frames is not
    /// a screenshot-capable preview, so return false (including Surface mode).
    pub fn has_fresh_frame(&self) -> Result<bool, PlatformError> {
        let mut guard = self.shared.lock()?;
        let SessionStatus::Active { session, .. } = guard.status() else { return Ok(false); };
        Ok(guard.latest_frame(session).map_err(|_| UNAVAILABLE)?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(bridge: &AndroidPlatformBridge) -> SessionId {
        let request = bridge.request_from_local_ui().unwrap();
        bridge.confirm_os_projection(request, Duration::from_secs(30)).unwrap()
    }
    #[test]
    fn surface_only_lease_cannot_claim_a_frame() {
        let (bridge, metadata) = local_platform_pair();
        assert!(!metadata.has_fresh_frame().unwrap());
        let session = grant(&bridge);
        assert!(matches!(bridge.local_status().unwrap(), SessionStatus::Active { session: active, .. } if active == session));
        assert!(!metadata.has_fresh_frame().unwrap());
        assert!(bridge.with_local_frame(session, |_| panic!("no real frame")).is_err());
        bridge.revoke_local_access().unwrap();
        assert!(!metadata.has_fresh_frame().unwrap());
        assert_eq!(bridge.local_status().unwrap(), SessionStatus::Inactive);
    }
    #[test]
    fn owner_drop_clears_lease_and_metadata_remains_fail_closed() {
        let (bridge, metadata) = local_platform_pair();
        let _ = grant(&bridge);
        drop(bridge);
        assert!(!metadata.has_fresh_frame().unwrap());
    }
}
