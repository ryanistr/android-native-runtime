package org.anr;

import android.content.Context;
import android.graphics.PixelFormat;
import android.hardware.HardwareBuffer;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.graphics.ImageFormat;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputEvent;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.KeyEvent;
import java.io.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.channels.FileChannel;
import java.lang.reflect.Method;

/** Per-app VirtualDisplay host for one ANR Wayland toplevel. */
public final class DisplayHost {
    private static final int MAX_DIM = 4096;
    private static final int MIN_DIM = 128;
    private static final int FD_FLAG = 1 << 31;

    private static boolean fdExporter;

    static {
        try {
            File shipped = new File("/system/lib64/libanrfd.so");
            if (shipped.isFile()) {
                System.load(shipped.getAbsolutePath());
            } else {
                System.loadLibrary("anrfd");
            }
            fdExporter = true;
            System.err.println("ANR_FD_LIBRARY=loaded");
        } catch (UnsatisfiedLinkError error) {
            // CPU frame path remains available without the native exporter.
            System.err.println("ANR_FD_LIBRARY=missing " + error);
        }
    }

    private static native boolean sendHardwareBuffer(HardwareBuffer buffer, int socketFd);

    private static int fdChannel() {
        // ANR_FORCE_CPU=1 opts into the ImageReader/getPlanes CPU path for fallback testing.
        String forceCpu = System.getenv("ANR_FORCE_CPU");
        if (forceCpu != null && (forceCpu.equals("1") || forceCpu.equalsIgnoreCase("true"))) {
            return -1;
        }
        String value = System.getenv("ANR_FD_CHANNEL");
        if (value == null) return -1;
        try {
            return Integer.parseInt(value.trim());
        } catch (NumberFormatException e) {
            return -1;
        }
    }

    private final HandlerThread thread = new HandlerThread("anr-frame");
    private final Handler handler;
    private final FileChannel output = new FileOutputStream(FileDescriptor.out).getChannel();
    private final Object writeLock = new Object();
    private final Object input;
    private final Method inject;
    private final Method setDisplay;
    private final VirtualDisplay display;
    private final int id;
    private final int dpi;
    private volatile ImageReader reader;
    private volatile int width;
    private volatile int height;
    private volatile boolean closed;
    private boolean released;
    private long down;
    private final android.content.Context appContext;
    private String lastForeground;
    private String pinPackage;
    private String monitorPackage;
    private boolean sawTask;
    private volatile boolean foreignForeground;
    private Object taskService;
    private java.lang.reflect.Method getTasks;
    private Object listenerProxy;
    private android.os.IBinder listenerBinder;
    private boolean foregroundListener;
    private IBinder taskBinder;
    private IBinder.DeathRecipient death;
    private DisplayManager manager;
    private DisplayManager.DisplayListener displayListener;
    private boolean displayListenerRegistered;
    // The guest framework can restart underneath helpers; exit promptly so the
    // supervisor closes this stale display instead of streaming old frames.
    private final Runnable livenessCheck = new Runnable() {
        @Override public void run() {
            if (closed) return;
            try {
                if (taskBinder != null && !taskBinder.pingBinder()) {
                    fail("Android system server restarted",
                         new IOException("task service binder is not alive"));
                    return;
                }
            } catch (Throwable error) {
                fail("Android system server liveness failed", error);
                return;
            }
            handler.postDelayed(this, 1000);
        }
    };
    // Fallback change-only watcher for unprivileged helpers (1s tick). The
    // rooted helper gets immediate TaskStackListener callbacks instead.
    private final Runnable foregroundPoll = new Runnable() {
        @Override public void run() {
            reportForeground();
            if (!closed) handler.postDelayed(this, 1000);
        }
    };
    private final Runnable foregroundCheck = new Runnable() {
        @Override public void run() {
            reportForeground();
        }
    };

    private DisplayHost(Context ctx, int width, int height, int dpi) throws Exception {
        this.appContext = ctx;
        this.pinPackage = System.getenv("ANR_PIN_PACKAGE");
        this.monitorPackage = System.getenv("ANR_MONITOR_PACKAGE");
        this.width = width;
        this.height = height;
        this.dpi = dpi;
        input = ctx.getSystemService(Context.INPUT_SERVICE);
        inject = input.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
        setDisplay = InputEvent.class.getMethod("setDisplayId", int.class);
        thread.start();
        handler = new Handler(thread.getLooper());
        reader = createReader(width, height);
        DisplayManager dm = ctx.getSystemService(DisplayManager.class);
        manager = dm;
        int flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC |
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY |
                    64 | 256 | 1024; // Touch, destroy tasks on release, trusted display.
        display = dm.createVirtualDisplay("ANR-" + android.os.Process.myPid(), width, height,
                                           dpi, reader.getSurface(), flags);
        if (display == null) throw new IOException("display creation failed");
        id = display.getDisplay().getDisplayId();
        if (id <= 0) throw new IOException("invalid virtual display id");
        System.err.println("ANR_DISPLAY=" + id);
        try {
            Class<?> atm = Class.forName("android.app.ActivityTaskManager");
            taskService = atm.getMethod("getService").invoke(null);
            getTasks = taskService.getClass().getMethod(
                    "getTasks", int.class, boolean.class, boolean.class, int.class);
            taskBinder = (IBinder) taskService.getClass().getMethod("asBinder")
                    .invoke(taskService);
            death = () -> fail("Android system server restarted",
                               new IOException("task service binder died"));
            taskBinder.linkToDeath(death, 0);
        } catch (Throwable error) {
            System.err.println("ANR_FG_QUERY=" + error);
        }
        try {
            displayListener = new DisplayManager.DisplayListener() {
                @Override public void onDisplayAdded(int displayId) {}
                @Override public void onDisplayRemoved(int displayId) {
                    if (displayId == id) {
                        fail("Android virtual display removed",
                             new IOException("display removed"));
                    }
                }
                @Override public void onDisplayChanged(int displayId) {}
            };
            dm.registerDisplayListener(displayListener, handler);
            displayListenerRegistered = true;
        } catch (Throwable error) {
            System.err.println("ANR_DISPLAY_LISTENER=" + error);
        }
        handler.postDelayed(livenessCheck, 1000);
        startForegroundWatch();
        if (monitorPackage != null && !monitorPackage.isEmpty()) {
            Thread monitor = new Thread(this::monitorErrors, "anr-app-monitor");
            monitor.setDaemon(true);
            monitor.start();
        }
    }

    // An ANR or crash dialog is a system window above the app task; the task
    // remains present, so close the session explicitly instead of leaving a
    // frozen or empty Wayland window floating.
    private void monitorErrors() {
        String notResponding = "Application Not Responding: " + monitorPackage;
        String appError = "Application Error: " + monitorPackage;
        while (!closed) {
            try {
                Thread.sleep(2000);
            } catch (InterruptedException error) {
                return;
            }
            if (closed) return;
            try {
                Process process = new ProcessBuilder(
                        "/system/bin/sh", "-c",
                        "timeout 1 /system/bin/dumpsys window windows")
                        .redirectErrorStream(true).start();
                boolean found = false;
                try (BufferedReader reader = new BufferedReader(
                        new InputStreamReader(process.getInputStream(), StandardCharsets.UTF_8))) {
                    String line;
                    while ((line = reader.readLine()) != null) {
                        if (line.contains(notResponding) || line.contains(appError)) {
                            found = true;
                            break;
                        }
                    }
                }
                process.destroy();
                if (found) {
                    System.err.println("ANR_APP_ERROR=" + monitorPackage);
                    System.err.flush();
                    fail("application not responding or crashed",
                         new IOException("error dialog for " + monitorPackage));
                    return;
                }
            } catch (Throwable ignored) {
            }
        }
    }

    // Root helpers receive task-stack change callbacks on the binder pool and
    // schedule one coalesced check on the frame handler thread. Unprivileged
    // helpers fall back to the 1s change-only watcher.
    private void startForegroundWatch() {
        if (android.os.Process.myUid() == 0) {
            try {
                listenerBinder = new android.os.Binder() {
                    @Override protected boolean onTransact(int code, android.os.Parcel data,
                            android.os.Parcel reply, int flags) {
                        handler.removeCallbacks(foregroundCheck);
                        handler.post(foregroundCheck);
                        return true;
                    }
                };
                Class<?> itl = Class.forName("android.app.ITaskStackListener");
                listenerProxy = java.lang.reflect.Proxy.newProxyInstance(
                        DisplayHost.class.getClassLoader(),
                        new Class<?>[]{itl},
                        (proxy, method, args) -> method.getName().equals("asBinder")
                                ? listenerBinder : null);
                Class<?> atm = Class.forName("android.app.ActivityTaskManager");
                Object svc = atm.getMethod("getService").invoke(null);
                svc.getClass().getMethod("registerTaskStackListener", itl)
                        .invoke(svc, listenerProxy);
                Thread pool = new Thread(() -> {
                    try {
                        android.os.Binder.joinThreadPool();
                    } catch (Throwable ignored) {
                    }
                }, "anr-foreground");
                pool.setDaemon(true);
                pool.start();
                foregroundListener = true;
            } catch (Throwable error) {
                System.err.println("ANR_FG_LISTENER=fallback " + error);
            }
        }
        if (!foregroundListener) handler.post(foregroundPoll);
    }

    private static Object taskField(Object info, String name) throws Exception {
        for (Class<?> c = info.getClass(); c != null; c = c.getSuperclass()) {
            try {
                java.lang.reflect.Field field = c.getDeclaredField(name);
                field.setAccessible(true);
                return field.get(info);
            } catch (NoSuchFieldException ignored) {
            }
        }
        return null;
    }

    // Emits ANR_FG=<pkg> task=<taskId> once when the top task on this display
    // changes. Foreign packages are also gated out of the embedded frame
    // stream when ANR_PIN_PACKAGE names the display's owner, so a launch
    // redirect cannot flash the new app inside the pinned Play Store panel.
    private void reportForeground() {
        if (closed || getTasks == null) return;
        try {
            java.util.List<?> tasks = (java.util.List<?>)
                    getTasks.invoke(taskService, 20, false, false, id);
            if (tasks == null || tasks.isEmpty()) {
                if (sawTask && monitorPackage != null && !monitorPackage.isEmpty()) {
                    fail("application task ended",
                         new IOException("no tasks remain on display " + id));
                }
                return;
            }
            Object top = tasks.get(0);
            Object component = taskField(top, "topActivity");
            Object taskId = taskField(top, "taskId");
            if (!(component instanceof android.content.ComponentName) || taskId == null) return;
            sawTask = true;
            String pkg = ((android.content.ComponentName) component).getPackageName();
            boolean foreign = pinPackage != null && !pinPackage.isEmpty()
                    && !pinPackage.equals(pkg);
            foreignForeground = foreign;
            if (pkg.equals(lastForeground)) return;
            lastForeground = pkg;
            System.err.println("ANR_FG=" + pkg + " task=" + taskId);
        } catch (SecurityException error) {
            if (lastForeground == null) {
                lastForeground = "";
                System.err.println("ANR_FG_ERR=" + error.getMessage());
            }
        } catch (Throwable error) {
            if (deadBinder(error)) {
                fail("Android system server restarted", error);
            }
        }
    }

    private static boolean deadBinder(Throwable error) {
        while (error != null) {
            if (error instanceof android.os.DeadObjectException) return true;
            error = error.getCause();
        }
        return false;
    }

    private boolean binderLost(Throwable error) {
        if (deadBinder(error)) return true;
        try {
            return taskBinder != null && !taskBinder.pingBinder();
        } catch (Throwable ignored) {
            return true;
        }
    }

    private ImageReader createReader(int w, int h) {
        int channel = fdExporter ? fdChannel() : -1;
        System.err.println("ANR_FD_CHANNEL=" + channel);
        ImageReader next = channel >= 0
                ? ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 3,
                        HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE | HardwareBuffer.USAGE_GPU_COLOR_OUTPUT | HardwareBuffer.USAGE_COMPOSER_OVERLAY)
                : ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 3);
        next.setOnImageAvailableListener(this::frame, handler);
        return next;
    }

    private void write(ByteBuffer data) throws IOException {
        while (data.hasRemaining()) output.write(data);
    }

    private void fail(String message, Throwable error) {
        System.err.println("ANR_DISPLAY_ERROR=" + message + ": " + error);
        if (closed) return;
        closed = true;
        try {
            close();
        } catch (Throwable ignored) {
            // A dead framework binder can make release fail; still exit below.
        }
        System.exit(1);
    }

    private void frame(ImageReader source) {
        boolean current = !closed && source == reader;
        if (!current) return;
        try (Image image = source.acquireLatestImage()) {
            if (image == null || closed || source != reader || foreignForeground) return;
            int w = image.getWidth();
            int h = image.getHeight();
            int channel = fdExporter ? fdChannel() : -1;
            if (channel >= 0) {
                // Private buffers have no CPU plane: send the handle only (pitch 0).
                HardwareBuffer hardware = image.getHardwareBuffer();
                boolean sent = hardware != null && sendHardwareBuffer(hardware, channel);
                if (!sent) {
                    return;
                }
                ByteBuffer header = ByteBuffer.allocate(16);
                header.putInt(id | FD_FLAG).putInt(w).putInt(h).putInt(0);
                header.flip();
                synchronized (writeLock) {
                    if (closed || source != reader) return;
                    write(header);
                }
                return;
            }
            Image.Plane plane = image.getPlanes()[0];
            ByteBuffer data = plane.getBuffer();
            int pitch = plane.getRowStride();
            int bytes = (h - 1) * pitch + w * 4;
            if (plane.getPixelStride() != 4 || w <= 0 || h <= 0 ||
                pitch < w * 4 || bytes <= 0 || bytes > data.remaining()) {
                throw new IOException("invalid frame geometry");
            }
            ByteBuffer header = ByteBuffer.allocate(16);
            header.putInt(id).putInt(w).putInt(h).putInt(pitch);
            header.flip();
            data.limit(data.position() + bytes);
            synchronized (writeLock) {
                if (closed || source != reader) return;
                write(header);
                write(data);
            }
        } catch (IOException e) {
            fail("frame write failed", e);
        }
    }

    private void resize(int w, int h) {
        if (w < MIN_DIM || h < MIN_DIM || w > MAX_DIM || h > MAX_DIM) return;
        synchronized (writeLock) {
            if (closed || (w == width && h == height)) return;
            ImageReader old = reader;
            ImageReader next = createReader(w, h);
            reader = next;
            width = w;
            height = h;
            display.resize(w, h, dpi);
            display.setSurface(next.getSurface());
            old.setOnImageAvailableListener(null, null);
            handler.post(() -> {
                try {
                    old.close();
                } catch (RuntimeException ignored) {
                }
            });
        }
    }

    private void send(InputEvent event) throws Exception {
        setDisplay.invoke(event, id);
        if (!(boolean) inject.invoke(input, event, 0)) throw new IOException("input rejected");
    }

    private void injectInput(int op, int a, int b) {
        long now = SystemClock.uptimeMillis();
        try {
            if (op == 4) {
                if (a < 0 || a > 1 || b < 1 || b > 300) return;
                send(new KeyEvent(now, now, a, b, 0));
            } else {
                if (a < 0 || b < 0 || a >= width || b >= height) return;
                if (op == 0) down = now;
                MotionEvent event = MotionEvent.obtain(down, now, op, a, b, 0);
                event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
                try {
                    send(event);
                } finally {
                    event.recycle();
                }
            }
        } catch (Exception e) {
            Throwable cause = e.getCause();
            System.err.println("ANR_INPUT_ERROR=" + op + ":" + e
                    + (cause == null ? "" : " cause=" + cause));
            if (binderLost(e)) {
                fail("Android system server restarted while injecting input", e);
            }
        }
    }

    private void run() throws Exception {
        DataInputStream in = new DataInputStream(new BufferedInputStream(System.in, 256));
        while (!closed) {
            int op = in.read();
            if (op < 0) return;
            int a = in.readInt(), b = in.readInt();
            if (op == 3) {
                resize(a, b);
            } else if (op == 5) {
                foreignForeground = a != 0;
            } else if (op >= 0 && op <= 4) {
                injectInput(op, a, b);
            }
        }
    }

    private void close() {
        synchronized (writeLock) {
            closed = true;
            if (released) return;
            released = true;
            reader.setOnImageAvailableListener(null, null);
            try {
                reader.close();
            } catch (Throwable ignored) {
            }
            try {
                display.release();
            } catch (Throwable ignored) {
            }
        }
        handler.removeCallbacks(foregroundPoll);
        handler.removeCallbacks(foregroundCheck);
        handler.removeCallbacks(livenessCheck);
        if (displayListenerRegistered && manager != null && displayListener != null) {
            try {
                manager.unregisterDisplayListener(displayListener);
            } catch (Throwable ignored) {
            }
        }
        if (taskBinder != null && death != null) {
            try {
                taskBinder.unlinkToDeath(death, 0);
            } catch (Throwable ignored) {
            }
        }
        if (foregroundListener && taskService != null && listenerProxy != null) {
            try {
                Class<?> itl = Class.forName("android.app.ITaskStackListener");
                taskService.getClass().getMethod("unregisterTaskStackListener", itl)
                        .invoke(taskService, listenerProxy);
            } catch (Throwable ignored) {
            }
        }
        thread.quitSafely();
    }

    private static int dimension(String value) throws IOException {
        int n;
        try {
            n = Integer.parseInt(value);
        } catch (NumberFormatException e) {
            throw new IOException("invalid dimension");
        }
        if (n < MIN_DIM || n > MAX_DIM) throw new IOException("dimension out of range");
        return n;
    }

    public static void main(String[] args) throws Exception {
        int width = 800, height = 600, dpi = 160;
        if (args.length >= 2) {
            width = dimension(args[0]);
            height = dimension(args[1]);
        }
        if (args.length >= 3) {
            dpi = dimension(args[2]);
            if (dpi < 120 || dpi > 640) throw new IOException("dpi out of range");
        }
        Looper.prepareMainLooper();
        Class<?> activity = Class.forName("android.app.ActivityThread");
        Object at = activity.getMethod("systemMain").invoke(null);
        Context ctx = (Context) activity.getMethod("getSystemContext").invoke(at);
        DisplayHost host = new DisplayHost(ctx, width, height, dpi);
        try {
            host.run();
        } finally {
            host.close();
        }
    }
}
