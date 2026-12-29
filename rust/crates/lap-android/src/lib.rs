//! Local, permission-gated foundation for a future Android MediaProjection app.
//!
//! This crate does not obtain Android permissions, start a capture, export JNI,
//! record to disk, transmit frames, or inject input. A trusted foreground
//! Android bridge must obtain real system consent and own the projection and
//! its callbacks. Only that bridge may confirm a consent request; these Rust
//! handles are lifecycle identifiers, not Android permission tokens.
#![forbid(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Time to obtain a result from a user-initiated system consent dialog.
pub const MAX_CONSENT_WAIT: Duration = Duration::from_secs(120);
/// Maximum lease; starting another lease requires another local consent flow.
pub const MAX_SESSION_DURATION: Duration = Duration::from_secs(30 * 60);
/// Frames older than this cannot be submitted or returned by the guard.
pub const MAX_FRAME_AGE: Duration = Duration::from_secs(5);
pub const MAX_PNG_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FRAME_DIMENSION: u32 = 8192;
pub const MAX_FRAME_PIXELS: u64 = 20_000_000;

// Do not recycle identifiers if an Android bridge recreates its guard while
// a prior projection has delayed callbacks queued in this process.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
fn next_id() -> Result<u64, ScreenError> {
    let mut id = NEXT_ID.load(Ordering::Relaxed);
    loop {
        let next = id.checked_add(1).ok_or(ScreenError::IdExhausted)?;
        match NEXT_ID.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(id),
            Err(current) => id = current,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use]
pub struct ConsentRequest(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use]
pub struct SessionId(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScreenError {
    AlreadyPending,
    AlreadyActive,
    InvalidRequest,
    InvalidLease,
    IdExhausted,
    NotActive,
    StaleSession,
    StaleFrame,
    InvalidFrame,
}

impl fmt::Display for ScreenError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::AlreadyPending => "A local permission request is already pending.",
            Self::AlreadyActive => "A local screen session is already active.",
            Self::InvalidRequest => "The permission request is absent, expired, or stale.",
            Self::InvalidLease => "The requested screen session duration is invalid.",
            Self::IdExhausted => "Local screen session identifiers are exhausted.",
            Self::NotActive => "No consented local screen session is active.",
            Self::StaleSession => "The screen session is no longer current.",
            Self::StaleFrame => "The frame is stale, out of order, or not from the current session.",
            Self::InvalidFrame => "The frame has invalid dimensions, format, or size.",
        })
    }
}
impl std::error::Error for ScreenError {}

/// Encoded by the trusted local Android bridge. Not `Clone` or `Debug`, so
/// screenshot bytes are not accidentally duplicated or printed by this API.
/// Header checks below bound geometry and payload; this is not a PNG decoder.
pub struct CapturedFrame {
    png: Vec<u8>,
    width: u32,
    height: u32,
}
impl CapturedFrame {
    pub fn from_png(png: Vec<u8>, width: u32, height: u32) -> Result<Self, ScreenError> {
        if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION
            || u64::from(width) * u64::from(height) > MAX_FRAME_PIXELS
            || png.len() < 33 || png.len() > MAX_PNG_BYTES
            || &png[..8] != b"\x89PNG\r\n\x1a\n"
            || &png[8..12] != 13_u32.to_be_bytes().as_slice()
            || &png[12..16] != b"IHDR"
            || png[16..20] != width.to_be_bytes()
            || png[20..24] != height.to_be_bytes()
        {
            return Err(ScreenError::InvalidFrame);
        }
        Ok(Self { png, width, height })
    }
    pub fn png(&self) -> &[u8] { &self.png }
    pub fn width(&self) -> u32 { self.width }
    pub fn height(&self) -> u32 { self.height }
}

/// The platform must schedule `status` at the reported deadline and release
/// its VirtualDisplay/ImageReader/MediaProjection when consent expires. The
/// guard also enforces expiration on every read and submit, even if a platform
/// timer is delayed. No access is possible by calling an expired lease.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionStatus {
    Inactive,
    AwaitingConsent { request: ConsentRequest, expires_in: Duration },
    Active { session: SessionId, expires_in: Duration },
}

struct Pending {
    request: ConsentRequest,
    deadline: Instant,
}
struct StampedFrame {
    captured_at: Instant,
    frame: CapturedFrame,
}
struct Active {
    session: SessionId,
    started_at: Instant,
    deadline: Instant,
    last_sequence: Option<u64>,
    last_capture: Option<Instant>,
    latest: Option<StampedFrame>,
}

/// A single locally owned screen lease. Keep this on the platform's serialized
/// foreground capture/permission callback dispatcher. No remote transport is
/// permitted to invoke the consent flow. Only one transient latest frame is
/// retained. Stop/revocation drops it; no secure heap erasure or revocation of
/// independently copied bytes is promised. A bridge must discard its own
/// rendered/cached buffers on loss of consent, too.
pub struct LocalScreenSession {
    pending: Option<Pending>,
    active: Option<Active>,
}

impl Default for LocalScreenSession {
    fn default() -> Self { Self::new() }
}
impl LocalScreenSession {
    pub fn new() -> Self {
        Self { pending: None, active: None }
    }

    /// Called only when the user explicitly requests screen viewing in the
    /// visible app UI; then the Android bridge opens the system consent dialog.
    /// A pending request alone never permits frame access.
    pub fn request_consent(&mut self) -> Result<ConsentRequest, ScreenError> {
        self.request_at(Instant::now())
    }
    fn request_at(&mut self, now: Instant) -> Result<ConsentRequest, ScreenError> {
        self.expire_at(now);
        if self.active.is_some() { return Err(ScreenError::AlreadyActive); }
        if self.pending.is_some() { return Err(ScreenError::AlreadyPending); }
        let id = next_id()?;
        let request = ConsentRequest(id);
        let deadline = now.checked_add(MAX_CONSENT_WAIT).ok_or(ScreenError::InvalidLease)?;
        self.pending = Some(Pending { request, deadline });
        Ok(request)
    }

    /// Trusted platform callback only: confirm AFTER the actual OS permission
    /// succeeds, MediaProjection is obtained, and its onStop callback is
    /// registered. This method does not verify Android permission on its own.
    /// Never expose it directly as a remote command or arbitrary JNI callback.
    pub fn confirm_projection(&mut self, request: ConsentRequest, duration: Duration) -> Result<SessionId, ScreenError> {
        self.confirm_at(request, duration, Instant::now())
    }
    fn confirm_at(&mut self, request: ConsentRequest, duration: Duration, now: Instant) -> Result<SessionId, ScreenError> {
        self.expire_at(now);
        if self.active.is_some() { return Err(ScreenError::AlreadyActive); }
        if self.pending.as_ref().map(|pending| pending.request) != Some(request) {
            return Err(ScreenError::InvalidRequest);
        }
        // A permission request is single-use, even if bad lease settings cause
        // confirmation to fail. The platform must release a rejected projection.
        self.pending = None;
        if duration.is_zero() || duration > MAX_SESSION_DURATION {
            return Err(ScreenError::InvalidLease);
        }
        let deadline = now.checked_add(duration).ok_or(ScreenError::InvalidLease)?;
        let session = SessionId(request.0);
        self.active = Some(Active {
            session,
            started_at: now,
            deadline,
            last_sequence: None,
            last_capture: None,
            latest: None,
        });
        Ok(session)
    }

    /// System dialog denied/cancelled or the foreground app cancelled it. A
    /// delayed result for an earlier dialog cannot cancel a newer request.
    pub fn deny_consent(&mut self, request: ConsentRequest) -> bool {
        self.expire_at(Instant::now());
        if self.pending.as_ref().map(|pending| pending.request) == Some(request) {
            self.pending = None;
            true
        } else { false }
    }

    /// Explicit local stop, shutdown, or a broad platform permission loss.
    /// Call before releasing the platform projection and closing capture.
    pub fn stop(&mut self) {
        self.pending = None;
        self.active = None;
    }

    /// MediaProjection.Callback.onStop for the associated capture. A delayed
    /// onStop from a previous projection must not affect a newer session.
    pub fn projection_stopped(&mut self, session: SessionId) -> bool {
        self.expire_at(Instant::now());
        if self.active.as_ref().map(|active| active.session) == Some(session) {
            self.active = None;
            true
        } else { false }
    }

    /// Capture callback from the same authorized projection. Sequence numbers
    /// strictly increase per session; captured_at must be the trusted local
    /// monotonic time recorded when the frame was acquired, not wall-clock or
    /// a timestamp supplied by a remote user. Keep only the newest frame.
    pub fn submit_frame(&mut self, session: SessionId, sequence: u64, captured_at: Instant, frame: CapturedFrame) -> Result<(), ScreenError> {
        self.submit_at(session, sequence, captured_at, frame, Instant::now())
    }
    fn submit_at(&mut self, session: SessionId, sequence: u64, captured_at: Instant, frame: CapturedFrame, now: Instant) -> Result<(), ScreenError> {
        let active = self.active_at(session, now)?;
        if sequence == 0 || active.last_sequence.is_some_and(|last| sequence <= last)
            || captured_at < active.started_at || captured_at > now
            || now.duration_since(captured_at) >= MAX_FRAME_AGE
            || active.last_capture.is_some_and(|last| captured_at < last)
        {
            return Err(ScreenError::StaleFrame);
        }
        active.last_sequence = Some(sequence);
        active.last_capture = Some(captured_at);
        active.latest = Some(StampedFrame { captured_at, frame });
        Ok(())
    }

    /// Local-only read. A borrowed frame cannot outlive this mutable lease
    /// borrow. Do not retain, persist, export, or remotely transmit its bytes.
    /// `Ok(None)` means no sufficiently fresh frame has been captured.
    pub fn latest_frame(&mut self, session: SessionId) -> Result<Option<&CapturedFrame>, ScreenError> {
        self.latest_at(session, Instant::now())
    }
    fn latest_at(&mut self, session: SessionId, now: Instant) -> Result<Option<&CapturedFrame>, ScreenError> {
        let active = self.active_at(session, now)?;
        Ok(active.latest.as_ref().map(|latest| &latest.frame))
    }

    pub fn status(&mut self) -> SessionStatus { self.status_at(Instant::now()) }
    fn status_at(&mut self, now: Instant) -> SessionStatus {
        self.expire_at(now);
        if let Some(active) = &self.active {
            SessionStatus::Active { session: active.session, expires_in: active.deadline.saturating_duration_since(now) }
        } else if let Some(pending) = &self.pending {
            SessionStatus::AwaitingConsent { request: pending.request, expires_in: pending.deadline.saturating_duration_since(now) }
        } else { SessionStatus::Inactive }
    }
    fn expire_at(&mut self, now: Instant) {
        if self.pending.as_ref().is_some_and(|pending| now >= pending.deadline) {
            self.pending = None;
        }
        if self.active.as_ref().is_some_and(|active| now >= active.deadline) {
            self.active = None;
        }
        if let Some(active) = &mut self.active {
            if active.latest.as_ref().is_some_and(|latest| now.saturating_duration_since(latest.captured_at) >= MAX_FRAME_AGE) {
                active.latest = None;
            }
        }
    }
    fn active_at(&mut self, session: SessionId, now: Instant) -> Result<&mut Active, ScreenError> {
        self.expire_at(now);
        let active = self.active.as_mut().ok_or(ScreenError::NotActive)?;
        if active.session != session { return Err(ScreenError::StaleSession); }
        Ok(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32) -> CapturedFrame {
        // Header-only test fixture: no user screenshots and no PNG decoder.
        let mut bytes = vec![0_u8; 33];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[8..12].copy_from_slice(&13_u32.to_be_bytes());
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        CapturedFrame::from_png(bytes, width, height).unwrap()
    }
    fn grant(guard: &mut LocalScreenSession, now: Instant, lease: Duration) -> SessionId {
        let request = guard.request_at(now).unwrap();
        guard.confirm_at(request, lease, now).unwrap()
    }
    #[test]
    fn no_frame_without_explicit_confirmed_consent() {
        let now = Instant::now();
        let mut guard = LocalScreenSession::new();
        assert_eq!(guard.status_at(now), SessionStatus::Inactive);
        // Test fake id is only possible inside this private module.
        assert_eq!(guard.submit_at(SessionId(1), 1, now, frame(1,1), now), Err(ScreenError::NotActive));
        assert_eq!(guard.confirm_at(ConsentRequest(1), MAX_SESSION_DURATION, now), Err(ScreenError::InvalidRequest));
        let request = guard.request_at(now).unwrap();
        assert!(matches!(guard.status_at(now), SessionStatus::AwaitingConsent { .. }));
        assert!(matches!(guard.latest_at(SessionId(request.0), now), Err(ScreenError::NotActive)));
        assert!(guard.deny_consent(request));
        assert_eq!(guard.confirm_at(request, MAX_SESSION_DURATION, now), Err(ScreenError::InvalidRequest));
    }
    #[test]
    fn consent_is_single_use_and_bounded() {
        let now = Instant::now();
        let mut guard = LocalScreenSession::new();
        let first = guard.request_at(now).unwrap();
        assert_eq!(guard.request_at(now), Err(ScreenError::AlreadyPending));
        assert_eq!(guard.confirm_at(first, MAX_SESSION_DURATION + Duration::from_secs(1), now), Err(ScreenError::InvalidLease));
        assert_eq!(guard.confirm_at(first, MAX_SESSION_DURATION, now), Err(ScreenError::InvalidRequest));
        let second = guard.request_at(now).unwrap();
        let session = guard.confirm_at(second, MAX_SESSION_DURATION, now).unwrap();
        assert_eq!(guard.request_at(now), Err(ScreenError::AlreadyActive));
        guard.stop();
        assert_eq!(guard.confirm_at(second, MAX_SESSION_DURATION, now), Err(ScreenError::InvalidRequest));
        assert!(matches!(guard.latest_at(session, now), Err(ScreenError::NotActive)));
    }
    #[test]
    fn stale_dialog_and_expired_lease_fail_closed() {
        let now = Instant::now();
        let mut guard = LocalScreenSession::new();
        let old = guard.request_at(now).unwrap();
        let expiry = now + MAX_CONSENT_WAIT;
        assert_eq!(guard.confirm_at(old, MAX_SESSION_DURATION, expiry), Err(ScreenError::InvalidRequest));
        let session = grant(&mut guard, expiry, Duration::from_secs(2));
        guard.submit_at(session, 1, expiry, frame(2,2), expiry).unwrap();
        assert!(guard.latest_at(session, expiry).unwrap().is_some());
        let deadline = expiry + Duration::from_secs(2);
        assert_eq!(guard.status_at(deadline), SessionStatus::Inactive);
        assert!(matches!(guard.latest_at(session, deadline), Err(ScreenError::NotActive)));
        assert_eq!(guard.submit_at(session, 2, deadline, frame(2,2), deadline), Err(ScreenError::NotActive));
        let new = grant(&mut guard, deadline, MAX_SESSION_DURATION);
        assert_ne!(session, new);
        assert!(matches!(guard.latest_at(new, deadline), Ok(None)));
    }
    #[test]
    fn stop_and_revocation_clear_frames_and_reject_old_callbacks() {
        let now = Instant::now();
        let mut guard = LocalScreenSession::new();
        let first = grant(&mut guard, now, MAX_SESSION_DURATION);
        guard.submit_at(first, 1, now, frame(2,2), now).unwrap();
        assert!(guard.projection_stopped(first));
        assert!(matches!(guard.latest_at(first, now), Err(ScreenError::NotActive)));
        let second = grant(&mut guard, now, MAX_SESSION_DURATION);
        assert!(!guard.projection_stopped(first));
        assert_eq!(guard.submit_at(first, 2, now, frame(2,2), now), Err(ScreenError::StaleSession));
        assert!(matches!(guard.latest_at(second, now), Ok(None)));
        guard.submit_at(second, 1, now, frame(3,3), now).unwrap();
        guard.stop();
        assert!(matches!(guard.latest_at(second, now), Err(ScreenError::NotActive)));
        assert_eq!(guard.status_at(now), SessionStatus::Inactive);
    }
    #[test]
    fn stale_future_out_of_order_frames_are_rejected_and_latest_expires() {
        let now = Instant::now();
        let mut guard = LocalScreenSession::new();
        let session = grant(&mut guard, now, MAX_SESSION_DURATION);
        let later = now + Duration::from_secs(1);
        guard.submit_at(session, 1, now, frame(2,2), now).unwrap();
        assert_eq!(guard.submit_at(session, 1, later, frame(3,3), later), Err(ScreenError::StaleFrame));
        assert_eq!(guard.submit_at(session, 2, later + Duration::from_secs(1), frame(3,3), later), Err(ScreenError::StaleFrame));
        guard.submit_at(session, 2, later, frame(3,3), later).unwrap();
        assert_eq!(guard.latest_at(session, later).unwrap().unwrap().width(), 3);
        assert_eq!(guard.submit_at(session, 3, now, frame(2,2), later), Err(ScreenError::StaleFrame));
        let deadline = later + MAX_FRAME_AGE;
        assert!(guard.latest_at(session, deadline).unwrap().is_none());
        assert_eq!(guard.submit_at(session, 3, later, frame(2,2), deadline), Err(ScreenError::StaleFrame));
        assert_eq!(guard.submit_at(session, 2, deadline, frame(2,2), deadline), Err(ScreenError::StaleFrame));
        guard.submit_at(session, 3, deadline, frame(2,2), deadline).unwrap();
        assert!(guard.latest_at(session, deadline).unwrap().is_some());
    }
    #[test]
    fn identifiers_are_not_reused_when_guard_is_recreated() {
        let now = Instant::now();
        let mut old_guard = LocalScreenSession::new();
        let old = grant(&mut old_guard, now, MAX_SESSION_DURATION);
        old_guard.stop();
        let mut new_guard = LocalScreenSession::new();
        let new = grant(&mut new_guard, now, MAX_SESSION_DURATION);
        assert_ne!(old, new);
        assert!(!new_guard.projection_stopped(old));
        assert_eq!(new_guard.submit_at(old, 1, now, frame(1,1), now), Err(ScreenError::StaleSession));
    }
    #[test]
    fn frame_bounds_and_png_header_are_checked() {
        assert!(matches!(CapturedFrame::from_png(vec![], 1,1), Err(ScreenError::InvalidFrame)));
        assert!(matches!(CapturedFrame::from_png(vec![0; 33], 1,1), Err(ScreenError::InvalidFrame)));
        let sample = frame(3,4);
        assert_eq!(sample.width(), 3);
        assert_eq!(sample.height(), 4);
        assert!(matches!(CapturedFrame::from_png(sample.png().to_vec(), 3,5), Err(ScreenError::InvalidFrame)));
        assert!(matches!(CapturedFrame::from_png(sample.png().to_vec(), 0,4), Err(ScreenError::InvalidFrame)));
    }
}
