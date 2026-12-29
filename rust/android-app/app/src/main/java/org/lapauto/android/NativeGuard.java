package org.lapauto.android;

/** Private JNI boundary. Not exported as IPC; no Android consent can be minted here. */
final class NativeGuard {
    private static final boolean LOADED;
    static {
        boolean loaded;
        try {
            System.loadLibrary("lap_android_jni");
            loaded = true;
        } catch (LinkageError | SecurityException error) {
            loaded = false;
        }
        LOADED = loaded;
    }
    private NativeGuard() {}
    static boolean available() { return LOADED; }
    static long request() {
        try { return LOADED ? nativeRequest() : 0; } catch (LinkageError error) { return 0; }
    }
    static boolean deny(long ticket) {
        try { return LOADED && ticket > 0 && nativeDeny(ticket); } catch (LinkageError error) { return false; }
    }
    static long confirm(long ticket) {
        try { return LOADED && ticket > 0 ? nativeConfirm(ticket) : 0; } catch (LinkageError error) { return 0; }
    }
    static long remaining(long session) {
        try { return LOADED && session > 0 ? nativeRemaining(session) : 0; } catch (LinkageError error) { return 0; }
    }
    static boolean stop(long session) {
        try { return LOADED && session > 0 && nativeStop(session); } catch (LinkageError error) { return false; }
    }
    private static native long nativeRequest();
    private static native boolean nativeDeny(long ticket);
    private static native long nativeConfirm(long ticket);
    private static native long nativeRemaining(long session);
    private static native boolean nativeStop(long session);
}
