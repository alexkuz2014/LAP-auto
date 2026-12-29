//! Primitive-only JNI adapter for the trusted, private Android platform glue.
//! There are no frame, network, input, or credential endpoints. Java obtains
//! actual OS consent; Rust controls the one-shot request and bounded lease.
#![deny(unsafe_op_in_unsafe_fn)]

use lap_android::{ConsentRequest, SessionId, SessionStatus, MAX_SESSION_DURATION};
use lap_android_platform::{local_platform_pair, AndroidPlatformBridge};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

struct Bridge {
    platform: AndroidPlatformBridge,
    next_id: i64,
    pending: Option<(i64, ConsentRequest)>,
    active: Option<(i64, SessionId)>,
}
impl Bridge {
    fn new() -> Self {
        let (platform, _metadata) = local_platform_pair();
        // Direct Surface preview never submits frames or exposes a generic Control.
        Self { platform, next_id: 1, pending: None, active: None }
    }
    fn refresh(&mut self) -> SessionStatus {
        let status = self.platform.local_status().unwrap_or(SessionStatus::Inactive);
        match status {
            SessionStatus::Inactive => { self.pending = None; self.active = None; }
            SessionStatus::AwaitingConsent { request, .. } => {
                if self.pending.map(|pair| pair.1) != Some(request) { self.pending = None; }
                self.active = None;
            }
            SessionStatus::Active { session, .. } => {
                if self.active.map(|pair| pair.1) != Some(session) { self.active = None; }
                self.pending = None;
            }
        }
        status
    }
    fn request(&mut self) -> i64 {
        self.refresh();
        let Some(next) = self.next_id.checked_add(1) else { return 0; };
        let Ok(request) = self.platform.request_from_local_ui() else { return 0; };
        let id = self.next_id;
        self.next_id = next;
        self.pending = Some((id, request));
        id
    }
    fn deny(&mut self, ticket: i64) -> bool {
        self.refresh();
        let Some((id, request)) = self.pending else { return false; };
        if id != ticket { return false; }
        self.pending = None;
        self.platform.deny_os_request(request).unwrap_or(false)
    }
    fn confirm(&mut self, ticket: i64) -> i64 {
        self.refresh();
        let Some((id, request)) = self.pending else { return 0; };
        if id != ticket { return 0; }
        self.pending = None;
        // Only the private Service calls after OS permission, foreground startup,
        // and registering the actual MediaProjection.Callback. Rust cannot
        // independently authenticate Android's permission result.
        let Ok(session) = self.platform.confirm_os_projection(request, MAX_SESSION_DURATION) else { return 0; };
        self.active = Some((id, session));
        id
    }
    fn remaining(&mut self, id: i64) -> i64 {
        let status = self.refresh();
        match (self.active, status) {
            (Some((active_id, active_session)), SessionStatus::Active { session, expires_in }) if active_id == id && active_session == session =>
                i64::try_from(expires_in.as_millis()).unwrap_or(0),
            _ => 0,
        }
    }
    fn stop(&mut self, id: i64) -> bool {
        self.refresh();
        let Some((active_id, _session)) = self.active else { return false; };
        if active_id != id { return false; }
        self.active = None;
        // This only revokes the Rust lease. The Java service releases the real
        // MediaProjection/VirtualDisplay/Surface itself, or handles OS onStop.
        self.platform.revoke_local_access().is_ok()
    }
}

fn with_bridge<T: Default>(operation: impl FnOnce(&mut Bridge) -> T) -> T {
    static STATE: OnceLock<Mutex<Bridge>> = OnceLock::new();
    let state = STATE.get_or_init(|| Mutex::new(Bridge::new()));
    match state.lock() {
        Ok(mut guard) => operation(&mut guard),
        Err(_) => T::default(), // fail closed; never continue capture after poisoned state
    }
}

// JNI ABI: these Java static native methods carry only jlong (i64) and
// jboolean (u8). Opaque JNIEnv*/jclass pointers are unused and not dereferenced.
// This avoids binding to an unverified JNI function-table layout entirely.
#[no_mangle]
pub extern "system" fn Java_org_lapauto_android_NativeGuard_nativeRequest(_env: *mut c_void, _class: *mut c_void) -> i64 {
    with_bridge(Bridge::request)
}
#[no_mangle]
pub extern "system" fn Java_org_lapauto_android_NativeGuard_nativeDeny(_env: *mut c_void, _class: *mut c_void, ticket: i64) -> u8 {
    with_bridge(|state| u8::from(state.deny(ticket)))
}
#[no_mangle]
pub extern "system" fn Java_org_lapauto_android_NativeGuard_nativeConfirm(_env: *mut c_void, _class: *mut c_void, ticket: i64) -> i64 {
    with_bridge(|state| state.confirm(ticket))
}
#[no_mangle]
pub extern "system" fn Java_org_lapauto_android_NativeGuard_nativeRemaining(_env: *mut c_void, _class: *mut c_void, session: i64) -> i64 {
    with_bridge(|state| state.remaining(session))
}
#[no_mangle]
pub extern "system" fn Java_org_lapauto_android_NativeGuard_nativeStop(_env: *mut c_void, _class: *mut c_void, session: i64) -> u8 {
    with_bridge(|state| u8::from(state.stop(session)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_lifecycle_is_fail_closed_and_single_use() {
        let mut bridge = Bridge::new();
        assert_eq!(bridge.confirm(1), 0);
        let request = bridge.request();
        assert_ne!(request, 0);
        assert_eq!(bridge.remaining(request), 0);
        assert_eq!(bridge.request(), 0);
        assert_eq!(bridge.confirm(request + 1), 0);
        let session = bridge.confirm(request);
        assert_eq!(session, request);
        assert!(bridge.remaining(session) > 0);
        assert_eq!(bridge.confirm(request), 0);
        assert!(!bridge.stop(session + 1));
        assert!(bridge.stop(session));
        assert_eq!(bridge.remaining(session), 0);
        assert_eq!(bridge.confirm(request), 0);
    }
    #[test]
    fn cancellation_and_stale_callbacks_never_enable_capture() {
        let mut bridge = Bridge::new();
        let old = bridge.request();
        assert!(bridge.deny(old));
        let new = bridge.request();
        assert_ne!(old, new);
        assert!(!bridge.deny(old));
        assert_eq!(bridge.confirm(old), 0);
        assert_eq!(bridge.confirm(new), new);
        assert!(!bridge.stop(old));
        assert!(bridge.remaining(new) > 0);
        assert!(bridge.stop(new));
    }
}
