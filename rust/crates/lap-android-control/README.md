# Android direct read-only adapter (fixture-tested, not linked to APK)

`lap-android-control` separates trusted local platform callbacks from the
existing generic `lap_core::Control` consumer using the shared dependency-light
`lap-android-platform` crate. The Android JNI wrapper uses that platform crate
only. The generic Control wrapper and lap-core are not linked to the Android
APK. It does not expose a path for
remote callers to create consent, confirm Android permission, inject input,
start a runtime, stop the OS projection, or receive screenshot bytes.

- `local_control_pair()` creates an isolated lease with two capabilities.
- `AndroidPlatformBridge`, owned only by the visible platform UI/service,
  can register explicit local requests, receive actual OS consent/stop
  callbacks, submit bounded fresh local frames, and briefly borrow one frame
  for local rendering. It does not itself call Android MediaProjection.
- `AndroidReadOnlyControl` supplies only a generic status when a confirmed
  local lease and a fresh frame both exist. Inactive, pending, expired,
  revoked and stale sessions fail closed. No IDs, dimensions or image bytes
  are returned by status. All input, navigation and lifecycle commands fail.
- The current `lap-android::LocalScreenSession::latest_frame` is explicitly
  local-only borrowed access: no retaining, exporting or remotely transmitting
  bytes. `lap_core::Control::screenshot` instead returns an owned Frame and
  the core's Telegram `/screen` sends it to the caller. The trait does not
  model destination-specific sharing consent or revocable submission. For
  this reason generic screenshot is **always denied**, including while a
  local MediaProjection lease is active. The trusted local rendering callback
  is the only preview path in this stage. Future Telegram screenshot support
  requires separate explicit user-approved local sharing consent and a
  transport that checks permission/freshness immediately before transmission;
  it cannot be inferred from permission to view a local screen.
- Generic remote stop reports an error, not a false confirmation of stopped
  OS projection. The platform can revoke Rust access immediately and must
  stop/release the actual MediaProjection itself. `projection_stopped(session)`
  processes only the trusted OS onStop for that associated session. Dropping
  the trusted bridge also revokes internal access, without a claim about the OS.

The local rendering callback must be short, trusted, non-reentrant and must
not copy/store/log/transmit screenshot bytes; it holds the lease lock until
returning, so local serialized platform callbacks can run promptly. No remote
consumer receives the platform bridge. The platform must separately schedule
expiry, handle OS revoke and release its resources.

Tests use synthetic consent-callback state and PNG headers only; they do not
simulate successful OS permission or use a device/Telegram. This crate is included in the desktop fixture workspace, not a deployed device control. The Android app uses
only the extracted platform capability for its actual consent lease; it
does not integrate generic Control or Telegram. The Android wrapper uses
direct local Surface rendering rather than this frame-based adapter. No
fresh-frame metadata is invented for direct Surface mode. Integrating a
future capture pipeline requires its own explicit permission and Android
verification.

The workspace manifest uses sibling `lap-android-platform`, `lap-android` (test-only), and `lap-core`; native APK does not link this crate.
