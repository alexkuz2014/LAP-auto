package org.lapauto.android;

import android.Manifest;
import android.app.Activity;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.SurfaceTexture;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.view.TextureView;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/** User-facing local preview. Leaving the visible activity stops the projection. */
public final class MainActivity extends Activity {
    private static final int REQUEST_SCREEN = 601;
    private static final int REQUEST_NOTIFICATIONS = 602;
    private final Handler main = new Handler(Looper.getMainLooper());
    private ProjectionService.LocalBinder service;
    private boolean bound;
    private boolean visible;
    private boolean capturing;
    private boolean starting;
    private long request;
    private long handedOff;
    private Intent approvedResult;
    private TextureView preview;
    private FrameLayout previewHost;
    private TextView status;
    private Button start;
    private Button stop;
    private final Runnable resultTimeout = () -> {
        if (approvedResult != null) {
            cancelPending();
            status.setText("Локальное окно недоступно. Запросите разрешение заново.");
            updateButtons();
        }
    };

    private final ProjectionService.Observer observer = (active, message) -> {
        if (!visible) return;
        boolean changedFromCapture = capturing || starting;
        capturing = active;
        starting = false;
        handedOff = 0;
        status.setText(message);
        if (!active && changedFromCapture) replacePreview();
        updateButtons();
    };
    private final ServiceConnection connection = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            if (!visible) return;
            service = (ProjectionService.LocalBinder) binder;
            attachPreview();
            maybeStart();
            updateButtons();
        }
        @Override public void onServiceDisconnected(ComponentName name) {
            service = null;
            capturing = false;
            starting = false;
            NativeGuard.deny(handedOff);
            handedOff = 0;
            replacePreview();
            status.setText("Локальный сервис остановлен.");
            updateButtons();
        }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        // Prevent system screenshots of the local preview and recursive capture
        // of this window. Do not circumvent protected content from other apps.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(16 * getResources().getDisplayMetrics().density);
        root.setPadding(pad, pad, pad, pad);
        TextView title = new TextView(this);
        title.setText("LAP-auto — локальный просмотр");
        title.setTextSize(20);
        root.addView(title);
        TextView explanation = new TextView(this);
        explanation.setText("Только ручное разрешение Android. Без Telegram, записи, сети и удалённого ввода. Прежде чем вводить пароли, остановите просмотр.");
        root.addView(explanation);
        status = new TextView(this);
        status.setText(NativeGuard.available() ? "Подготовка локального окна…" : "Rust-библиотека недоступна.");
        root.addView(status);
        start = new Button(this);
        start.setText("Запросить просмотр экрана");
        start.setOnClickListener(v -> beginConsent());
        root.addView(start);
        stop = new Button(this);
        stop.setText("Остановить");
        stop.setOnClickListener(v -> stopLocal());
        root.addView(stop);
        previewHost = new FrameLayout(this);
        previewHost.setBackgroundColor(Color.BLACK);
        root.addView(previewHost, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        replacePreview();
        setContentView(root);
        updateButtons();
    }

    private void replacePreview() {
        if (previewHost == null) return;
        if (preview != null) previewHost.removeView(preview);
        preview = new TextureView(this);
        preview.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
            @Override public void onSurfaceTextureAvailable(SurfaceTexture texture, int width, int height) {
                attachPreview();
                maybeStart();
                updateButtons();
            }
            @Override public void onSurfaceTextureSizeChanged(SurfaceTexture texture, int width, int height) {}
            @Override public boolean onSurfaceTextureDestroyed(SurfaceTexture texture) {
                if (service != null) service.detach(texture);
                return true; // Android releases the discarded preview buffer.
            }
            @Override public void onSurfaceTextureUpdated(SurfaceTexture texture) {}
        });
        previewHost.addView(preview, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
    }
    private void attachPreview() {
        if (visible && service != null && preview != null && preview.isAvailable()) {
            Rect bounds = getWindowManager().getMaximumWindowMetrics().getBounds();
            service.attach(preview.getSurfaceTexture(), bounds.width(), bounds.height(), observer);
        }
    }
    @Override public void onStart() {
        super.onStart();
        visible = true;
        if (!bound) bound = bindService(new Intent(this, ProjectionService.class), connection, Context.BIND_AUTO_CREATE);
        attachPreview();
        updateButtons();
    }
    @Override public void onResume() {
        super.onResume();
        maybeStart();
    }
    @Override public void onStop() {
        visible = false;
        // The OS consent dialog may cover this Activity; an unanswered request
        // is not capture permission. A started or handed-off session is stopped.
        if (handedOff > 0) NativeGuard.deny(handedOff);
        handedOff = 0;
        if (approvedResult != null) cancelPending();
        if (service != null && preview != null && preview.isAvailable()) service.detach(preview.getSurfaceTexture());
        capturing = false;
        starting = false;
        if (bound) {
            unbindService(connection);
            bound = false;
        }
        service = null;
        replacePreview();
        super.onStop();
    }
    @Override public void onDestroy() {
        cancelPending();
        if (handedOff > 0) NativeGuard.deny(handedOff);
        main.removeCallbacks(resultTimeout);
        super.onDestroy();
    }

    private void beginConsent() {
        if (!visible || service == null || !NativeGuard.available() || preview == null || !preview.isAvailable() || request > 0 || starting || capturing) return;
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, REQUEST_NOTIFICATIONS);
            status.setText("Разрешите уведомления, затем нажмите кнопку просмотра заново.");
            return;
        }
        if (!service.notificationAvailable()) {
            status.setText("Включите уведомления приложения. Без видимого уведомления просмотр не запускается.");
            return;
        }
        request = NativeGuard.request();
        if (request <= 0) {
            status.setText("Не удалось создать новый локальный запрос разрешения.");
            return;
        }
        MediaProjectionManager manager = getSystemService(MediaProjectionManager.class);
        if (manager == null) {
            cancelPending();
            status.setText("MediaProjection недоступен.");
            return;
        }
        try {
            // The system itself asks the user what to share; never bypass it.
            startActivityForResult(manager.createScreenCaptureIntent(), REQUEST_SCREEN);
            status.setText("Ожидается явное разрешение Android.");
        } catch (RuntimeException failure) {
            cancelPending();
            status.setText("Не удалось открыть системный запрос разрешения.");
        }
        updateButtons();
    }
    @Override protected void onActivityResult(int requestCode, int resultCode, Intent result) {
        super.onActivityResult(requestCode, resultCode, result);
        if (requestCode != REQUEST_SCREEN) return;
        if (request <= 0 || resultCode != RESULT_OK || result == null) {
            cancelPending();
            status.setText("Разрешение не предоставлено.");
            updateButtons();
            return;
        }
        // Kept only in memory until the visible, bound preview surface is
        // available. A late result after timeout/rotation is discarded.
        approvedResult = result;
        main.removeCallbacks(resultTimeout);
        main.postDelayed(resultTimeout, 5000);
        maybeStart();
        updateButtons();
    }
    private void maybeStart() {
        if (!visible || service == null || preview == null || !preview.isAvailable() || approvedResult == null || request <= 0 || starting || capturing) return;
        if (!service.notificationAvailable()) {
            cancelPending();
            status.setText("Уведомления отключены; просмотр отменён.");
            updateButtons();
            return;
        }
        long ticket = request;
        Intent serviceIntent = new Intent(this, ProjectionService.class).setAction(ProjectionService.ACTION_START)
            .putExtra(ProjectionService.EXTRA_RESULT, approvedResult)
            .putExtra(ProjectionService.EXTRA_TICKET, ticket);
        approvedResult = null;
        request = 0;
        handedOff = ticket;
        starting = true;
        main.removeCallbacks(resultTimeout);
        try {
            startForegroundService(serviceIntent);
            status.setText("Запуск локального просмотра…");
        } catch (RuntimeException failure) {
            NativeGuard.deny(ticket);
            starting = false;
            handedOff = 0;
            status.setText("Android не разрешил запуск локального сервиса.");
        }
        updateButtons();
    }
    private void cancelPending() {
        if (request > 0) NativeGuard.deny(request);
        request = 0;
        approvedResult = null;
        main.removeCallbacks(resultTimeout);
    }
    private void stopLocal() {
        cancelPending();
        if (handedOff > 0) NativeGuard.deny(handedOff);
        handedOff = 0;
        if (service != null) service.stop();
        else {
            stopService(new Intent(this, ProjectionService.class));
            capturing = false;
            starting = false;
            replacePreview();
        }
        status.setText("Локальный просмотр остановлен.");
        updateButtons();
    }
    private void updateButtons() {
        if (start == null || stop == null) return;
        start.setEnabled(visible && service != null && preview != null && preview.isAvailable() && NativeGuard.available() && request == 0 && !capturing && !starting);
        stop.setEnabled(request > 0 || capturing || starting);
    }
}
