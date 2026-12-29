package org.lapauto.android;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.SurfaceTexture;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Binder;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.view.Surface;

/** Explicitly local projection. All operations and platform callbacks use the main thread. */
public final class ProjectionService extends Service {
    static final String ACTION_START = "org.lapauto.android.START_LOCAL_PROJECTION";
    static final String ACTION_STOP = "org.lapauto.android.STOP_LOCAL_PROJECTION";
    static final String EXTRA_TICKET = "consent_request";
    static final String EXTRA_RESULT = "projection_result";
    static final String CHANNEL = "local_projection";
    private static final int NOTICE = 101;
    private static final int MAX_SIDE = 1280;

    interface Observer { void onState(boolean active, String status); }
    final class LocalBinder extends Binder {
        void attach(SurfaceTexture texture, int width, int height, Observer callback) {
            if (preview == texture && observer == callback) return;
            if (preview != null && preview != texture) {
                // A new UI surface never inherits the previous capture session.
                observer = null;
                finishProjection("Локальная поверхность изменилась.", false);
            }
            preview = texture;
            initialWidth = width;
            initialHeight = height;
            observer = callback;
            callback.onState(session > 0, session > 0 ? "Локальный просмотр активен." : "Готово к запросу разрешения.");
        }
        void detach(SurfaceTexture texture) {
            if (preview != texture) return;
            observer = null;
            preview = null;
            finishProjection("Локальное окно закрыто.", false);
        }
        void stop() { finishProjection("Локальный просмотр остановлен.", false); }
        boolean notificationAvailable() { return canNotify(); }
    }

    private final LocalBinder binder = new LocalBinder();
    private final Handler main = new Handler(Looper.getMainLooper());
    private SurfaceTexture preview;
    private int initialWidth;
    private int initialHeight;
    private Observer observer;
    private Surface projectionSurface;
    private MediaProjection projection;
    private MediaProjection.Callback projectionCallback;
    private VirtualDisplay display;
    private long session;
    private long startingTicket;
    private boolean foreground;
    private long lastReportedSeconds = -1;

    private final Runnable leaseTick = new Runnable() {
        @Override public void run() {
            // Never keep a display alive without the Rust lease, visible local
            // preview surface and foreground notification. No automatic renewals.
            long remainingMillis = NativeGuard.remaining(session);
            if (session <= 0 || remainingMillis <= 0 || preview == null || observer == null || !canNotify()) {
                finishProjection("Разрешение или локальное окно больше недоступно.", false);
            } else {
                long seconds = (remainingMillis + 999) / 1000;
                if (seconds != lastReportedSeconds) {
                    lastReportedSeconds = seconds;
                    // Local lease metadata only; no image, token, or remote status.
                    notifyState(true, "Локальный просмотр активен. Осталось " + (seconds / 60) + " мин " + (seconds % 60) + " с.");
                }
                main.postDelayed(this, 200);
            }
        }
    };

    @Override public void onCreate() {
        super.onCreate();
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager != null) {
            manager.createNotificationChannel(new NotificationChannel(CHANNEL, "Локальный просмотр экрана", NotificationManager.IMPORTANCE_LOW));
        }
    }
    @Override public IBinder onBind(Intent intent) { return binder; }
    @Override public boolean onUnbind(Intent intent) {
        observer = null;
        preview = null;
        finishProjection("Локальное окно закрыто.", false);
        return false;
    }
    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || ACTION_STOP.equals(intent.getAction())) {
            finishProjection("Локальный просмотр остановлен.", false);
            return START_NOT_STICKY;
        }
        if (!ACTION_START.equals(intent.getAction())) {
            finishProjection("Неподдерживаемый запрос.", false);
            return START_NOT_STICKY;
        }
        long ticket = intent.getLongExtra(EXTRA_TICKET, 0);
        Intent result;
        if (Build.VERSION.SDK_INT >= 33) result = intent.getParcelableExtra(EXTRA_RESULT, Intent.class);
        else result = intent.getParcelableExtra(EXTRA_RESULT);
        // Forget the activity result as soon as it has been consumed. Never
        // persist or reuse the system's permission token.
        intent.removeExtra(EXTRA_RESULT);
        if (session > 0 || startingTicket > 0) {
            NativeGuard.deny(ticket);
            return START_NOT_STICKY;
        }
        startingTicket = ticket;
        if (ticket <= 0 || result == null || preview == null || observer == null || !NativeGuard.available() || !canNotify()) {
            finishProjection("Нет видимого окна, разрешения или уведомления.", false);
            return START_NOT_STICKY;
        }
        try {
            startForeground(NOTICE, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
            foreground = true;
            MediaProjectionManager manager = getSystemService(MediaProjectionManager.class);
            if (manager == null) throw new IllegalStateException("MediaProjection unavailable");
            // This is the one actual OS result provided by the system permission
            // activity, not a result constructed or accepted from external IPC.
            projection = manager.getMediaProjection(Activity.RESULT_OK, result);
            if (projection == null) throw new IllegalStateException("Projection unavailable");
            final MediaProjection owned = projection;
            projectionCallback = new MediaProjection.Callback() {
                @Override public void onStop() {
                    if (projection == owned) finishProjection("Android отозвал разрешение.", true);
                }
                @Override public void onCapturedContentResize(int width, int height) {
                    if (projection == owned && display != null && preview != null) resizePreview(width, height);
                }
            };
            projection.registerCallback(projectionCallback, main);
            // Rust's local lease is activated only after real OS projection and
            // registered callback exist. It is not a substitute for OS consent.
            session = NativeGuard.confirm(ticket);
            startingTicket = 0;
            if (session <= 0 || NativeGuard.remaining(session) <= 0) throw new IllegalStateException("Local lease unavailable");
            int[] size = boundedSize(initialWidth, initialHeight);
            preview.setDefaultBufferSize(size[0], size[1]);
            projectionSurface = new Surface(preview);
            if (!projectionSurface.isValid()) throw new IllegalStateException("Surface unavailable");
            // Exactly one createVirtualDisplay call per fresh user-approved
            // MediaProjection; Android 14+ prohibits reuse of the token.
            display = projection.createVirtualDisplay("LAP-local-preview", size[0], size[1], density(),
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, projectionSurface, null, main);
            if (display == null) throw new IllegalStateException("Virtual display unavailable");
            notifyState(true, "Локальный просмотр активен, без записи и сети.");
            main.post(leaseTick);
        } catch (RuntimeException | LinkageError failure) {
            // No exception details, consent result, frame, or device data logged.
            finishProjection("Не удалось начать локальный просмотр. Запросите разрешение заново.", false);
        }
        return START_NOT_STICKY;
    }

    private int density() { return Math.max(1, getResources().getConfiguration().densityDpi); }
    private static int[] boundedSize(int width, int height) {
        if (width <= 0 || height <= 0) throw new IllegalArgumentException("Invalid display size");
        double factor = Math.min(1.0, (double) MAX_SIDE / Math.max(width, height));
        return new int[] { Math.max(1, (int) Math.round(width * factor)), Math.max(1, (int) Math.round(height * factor)) };
    }
    private void resizePreview(int width, int height) {
        if (NativeGuard.remaining(session) <= 0) {
            finishProjection("Локальное разрешение истекло.", false);
            return;
        }
        try {
            int[] size = boundedSize(width, height);
            // Resize the same display/surface; do not create a second display.
            preview.setDefaultBufferSize(size[0], size[1]);
            display.resize(size[0], size[1], density());
        } catch (RuntimeException failure) {
            finishProjection("Размер локального изображения изменился; начните новый сеанс.", false);
        }
    }
    private Notification notification() {
        int immutable = PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT;
        PendingIntent open = PendingIntent.getActivity(this, 1, new Intent(this, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP), immutable);
        PendingIntent stop = PendingIntent.getService(this, 2, new Intent(this, ProjectionService.class).setAction(ACTION_STOP), immutable);
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_menu_view)
            .setContentTitle("LAP-auto: локальный просмотр экрана")
            .setContentText("Экран отображается только в видимом окне приложения.")
            .setContentIntent(open)
            .setOngoing(true)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .addAction(new Notification.Action.Builder(android.R.drawable.ic_menu_close_clear_cancel, "Остановить", stop).build())
            .build();
    }
    private boolean canNotify() {
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager == null || !manager.areNotificationsEnabled()) return false;
        NotificationChannel channel = manager.getNotificationChannel(CHANNEL);
        return channel != null && channel.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }
    private void notifyState(boolean active, String message) {
        Observer callback = observer;
        if (callback != null) callback.onState(active, message);
    }
    private void finishProjection(String message, boolean fromSystem) {
        main.removeCallbacks(leaseTick);
        lastReportedSeconds = -1;
        // Clear the Rust lease before any platform resource release or UI update.
        long oldSession = session;
        long oldTicket = startingTicket;
        session = 0;
        startingTicket = 0;
        if (oldSession > 0) NativeGuard.stop(oldSession);
        if (oldTicket > 0) NativeGuard.deny(oldTicket);
        VirtualDisplay oldDisplay = display;
        Surface oldSurface = projectionSurface;
        MediaProjection oldProjection = projection;
        MediaProjection.Callback oldCallback = projectionCallback;
        display = null;
        projectionSurface = null;
        projection = null;
        projectionCallback = null;
        // Release all resources even when one platform cleanup operation fails.
        try { if (oldDisplay != null) oldDisplay.release(); } catch (RuntimeException ignored) {}
        try { if (oldSurface != null) oldSurface.release(); } catch (RuntimeException ignored) {}
        if (oldProjection != null) {
            try { if (oldCallback != null) oldProjection.unregisterCallback(oldCallback); } catch (RuntimeException ignored) {}
            try { if (!fromSystem) oldProjection.stop(); } catch (RuntimeException ignored) {}
        }
        if (foreground) {
            try { stopForeground(STOP_FOREGROUND_REMOVE); } catch (RuntimeException ignored) {}
            foreground = false;
        }
        // The listener removes the TextureView when stopping, releasing its
        // last presented buffer; no encoded frame or screenshot is retained.
        stopSelf();
        notifyState(false, message);
    }
    @Override public void onTaskRemoved(Intent rootIntent) {
        finishProjection("Локальное окно закрыто.", false);
        super.onTaskRemoved(rootIntent);
    }
    @Override public void onDestroy() {
        observer = null;
        preview = null;
        finishProjection("Сервис остановлен.", false);
        super.onDestroy();
    }
}
