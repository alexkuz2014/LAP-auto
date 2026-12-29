//! Generic, fail-closed read-only Android Control adapter, not linked to APK.
//! Trusted local permission lifecycle lives in dependency-light lap-android-platform.
//! Existing Control::screenshot returns an owned Frame usable by Telegram; the
//! Android guard authorizes only local borrowed frames, so screenshot is denied.
#![forbid(unsafe_code)]

pub use lap_android_platform::AndroidPlatformBridge;
use lap_android_platform::{local_platform_pair, AndroidLocalPreview};
use lap_core::{Control, ControlError, ControlKey, Frame};

const UNAVAILABLE: &str = "Android local preview has no active, fresh consented frame.";
const LOCAL_ONLY: &str = "Android screenshots are local-only; remote frame export is not authorized.";
const INPUT_DENIED: &str = "Android direct mode does not support input injection or navigation.";
const START_DENIED: &str = "Start Android screen viewing locally and approve the system permission dialog.";
const STOP_DENIED: &str = "Stop Android projection through the local app or system indicator. No OS stop has been confirmed.";
fn denied(message: &'static str) -> ControlError { ControlError::new(message) }

#[derive(Clone)]
pub struct AndroidReadOnlyControl { metadata: AndroidLocalPreview }
pub fn local_control_pair() -> (AndroidPlatformBridge, AndroidReadOnlyControl) {
    let (platform, metadata) = local_platform_pair();
    (platform, AndroidReadOnlyControl { metadata })
}
impl Control for AndroidReadOnlyControl {
    fn status(&self) -> Result<String, ControlError> {
        if self.metadata.has_fresh_frame().map_err(|_| denied(UNAVAILABLE))? {
            Ok("Android local preview: active, fresh frame available.".to_owned())
        } else { Err(denied(UNAVAILABLE)) }
    }
    fn screenshot(&self) -> Result<Frame, ControlError> { Err(denied(LOCAL_ONLY)) }
    fn tap(&self, _x: u32, _y: u32) -> Result<(), ControlError> { Err(denied(INPUT_DENIED)) }
    fn swipe(&self, _x1: u32, _y1: u32, _x2: u32, _y2: u32, _duration_ms: u32) -> Result<(), ControlError> { Err(denied(INPUT_DENIED)) }
    fn key(&self, _key: ControlKey) -> Result<(), ControlError> { Err(denied(INPUT_DENIED)) }
    fn start(&self) -> Result<(), ControlError> { Err(denied(START_DENIED)) }
    fn stop(&self) -> Result<(), ControlError> { Err(denied(STOP_DENIED)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lap_android::{CapturedFrame, SessionId, SessionStatus, MAX_FRAME_AGE};
    use std::time::{Duration, Instant};
    use std::thread;

    fn frame() -> CapturedFrame {
        // Synthetic PNG header with no real screen data. The local guard checks
        // geometry and bounds, not full decoding.
        let mut bytes = vec![0_u8; 33];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[8..12].copy_from_slice(&13_u32.to_be_bytes());
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&2_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&3_u32.to_be_bytes());
        CapturedFrame::from_png(bytes, 2, 3).unwrap()
    }
    fn grant(bridge: &AndroidPlatformBridge, lease: Duration) -> SessionId {
        // Synthetic platform callback in tests only; no OS consent is asserted.
        let request = bridge.request_from_local_ui().unwrap();
        bridge.confirm_os_projection(request, lease).unwrap()
    }
    fn assert_blocked(control: &dyn Control) {
        assert!(control.screenshot().is_err());
        assert!(control.tap(1, 1).is_err());
        assert!(control.swipe(1, 1, 2, 2, 100).is_err());
        assert!(control.key(ControlKey::Back).is_err());
        assert!(control.key(ControlKey::Home).is_err());
        assert!(control.start().is_err());
        assert!(control.stop().is_err());
    }
    #[test]
    fn no_status_or_local_frame_before_actual_bridge_confirmation() {
        let (bridge, control) = local_control_pair();
        assert!(control.status().is_err());
        assert_blocked(&control);
        let request = bridge.request_from_local_ui().unwrap();
        assert!(control.status().is_err());
        assert!(bridge.deny_os_request(request).unwrap());
        assert!(bridge.confirm_os_projection(request, Duration::from_secs(10)).is_err());
        assert!(control.status().is_err());
    }
    #[test]
    fn local_frame_is_borrowed_and_generic_screenshot_remains_denied() {
        let (bridge, control) = local_control_pair();
        let session = grant(&bridge, Duration::from_secs(30));
        assert!(control.status().is_err());
        bridge.submit_local_frame(session, 1, Instant::now(), frame()).unwrap();
        assert!(control.status().is_ok());
        let mut rendered = false;
        bridge.with_local_frame(session, |f| {
            assert_eq!(f.width(), 2);
            assert_eq!(f.height(), 3);
            rendered = true;
        }).unwrap();
        assert!(rendered);
        assert_blocked(&control);
        // Failed remote stop cannot be misreported as a confirmed OS stop.
        assert!(matches!(bridge.local_status().unwrap(), SessionStatus::Active { .. }));
        assert!(control.status().is_ok());
    }
    #[test]
    fn revocation_and_stale_session_fail_closed() {
        let (bridge, control) = local_control_pair();
        let old = grant(&bridge, Duration::from_secs(30));
        bridge.submit_local_frame(old, 1, Instant::now(), frame()).unwrap();
        bridge.projection_stopped(old).unwrap();
        assert!(control.status().is_err());
        assert!(bridge.with_local_frame(old, |_| panic!("revoked frame")).is_err());
        let new = grant(&bridge, Duration::from_secs(30));
        assert!(!bridge.projection_stopped(old).unwrap());
        assert!(bridge.submit_local_frame(old, 2, Instant::now(), frame()).is_err());
        bridge.submit_local_frame(new, 1, Instant::now(), frame()).unwrap();
        assert!(control.status().is_ok());
        bridge.revoke_local_access().unwrap();
        assert!(control.status().is_err());
        assert!(bridge.with_local_frame(new, |_| panic!("revoked frame")).is_err());
    }
    #[test]
    fn dropping_local_owner_revokes_status_even_with_consumer_alive() {
        let (bridge, control) = local_control_pair();
        let session = grant(&bridge, Duration::from_secs(30));
        bridge.submit_local_frame(session, 1, Instant::now(), frame()).unwrap();
        assert!(control.status().is_ok());
        drop(bridge);
        assert!(control.status().is_err());
        assert_blocked(&control);
    }
    #[test]
    fn accepted_frame_ages_out_while_lease_remains_active() {
        let (bridge, control) = local_control_pair();
        let session = grant(&bridge, Duration::from_secs(30));
        bridge.submit_local_frame(session, 1, Instant::now(), frame()).unwrap();
        assert!(control.status().is_ok());
        thread::sleep(MAX_FRAME_AGE + Duration::from_millis(20));
        assert!(matches!(bridge.local_status().unwrap(), SessionStatus::Active { .. }));
        assert!(control.status().is_err());
        assert!(bridge.with_local_frame(session, |_| panic!("stale frame")).is_err());
    }
    #[test]
    fn expiry_and_stale_frame_are_denied() {
        let (bridge, control) = local_control_pair();
        let session = grant(&bridge, Duration::from_millis(5));
        thread::sleep(Duration::from_millis(20));
        assert!(control.status().is_err());
        assert!(bridge.submit_local_frame(session, 1, Instant::now(), frame()).is_err());
        let current = grant(&bridge, Duration::from_secs(30));
        let stale = Instant::now() - MAX_FRAME_AGE;
        assert!(bridge.submit_local_frame(current, 1, stale, frame()).is_err());
        bridge.submit_local_frame(current, 1, Instant::now(), frame()).unwrap();
        assert!(control.status().is_ok());
        assert!(bridge.submit_local_frame(current, 1, Instant::now(), frame()).is_err());
        assert_blocked(&control);
    }
}
