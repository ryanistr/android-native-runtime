package org.anr;

import android.content.Context;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputEvent;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.KeyEvent;
import java.io.*;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;
import java.lang.reflect.Method;

/** Per-app VirtualDisplay host for one ANR Wayland toplevel. */
public final class DisplayHost {
    private static final int MAX_DIM = 4096;
    private static final int MIN_DIM = 128;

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

    private DisplayHost(Context ctx, int width, int height, int dpi) throws Exception {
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
        int flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC |
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY |
                    64 | 256 | 1024; // Touch, destroy tasks on release, trusted display.
        display = dm.createVirtualDisplay("ANR-" + android.os.Process.myPid(), width, height,
                                           dpi, reader.getSurface(), flags);
        if (display == null) throw new IOException("display creation failed");
        id = display.getDisplay().getDisplayId();
        if (id <= 0) throw new IOException("invalid virtual display id");
        System.err.println("ANR_DISPLAY=" + id);
    }

    private ImageReader createReader(int w, int h) {
        ImageReader next = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 3);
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
        } catch (RuntimeException ignored) {
        }
        System.exit(1);
    }

    private void frame(ImageReader source) {
        if (closed || source != reader) return;
        try (Image image = source.acquireLatestImage()) {
            if (image == null || closed || source != reader) return;
            Image.Plane plane = image.getPlanes()[0];
            ByteBuffer data = plane.getBuffer();
            int pitch = plane.getRowStride();
            int w = image.getWidth();
            int h = image.getHeight();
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
            System.err.println("ANR_INPUT_ERROR=" + op + ":" + e);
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
            } catch (RuntimeException ignored) {
            }
            display.release();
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
