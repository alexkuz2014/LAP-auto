# Android local platform capability

`lap-android-platform` extracts the trusted platform-owned consent lease and
metadata-only local preview reader from `lap-android-control`. It depends only
on `lap-android`; it has no dependency on lap-core, Telegram or networking.

The platform bridge cannot authorize Android independently. The actual
MediaProjection Activity/foreground service must get system consent, own
its one projection and callback, and revoke Rust access before OS cleanup.
The local Surface-only JNI wrapper uses the platform lease and local remaining
time only, never submits a fake PNG or exposes a generic Control. A future
local frame pipeline must follow the base Rust guard's borrowed-only rule.
The metadata reader returns false if no fresh encoded local frame exists.

A separately built `lap-android-control` wrapper uses this capability for
status only. It denies generic screenshots, start, stop and input. This
crate does not claim an Android build or OS/API test.

Included in the desktop fixture workspace and the separate local-only Android JNI build.
