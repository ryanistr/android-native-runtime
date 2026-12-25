package org.anr;

import android.os.Binder;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Parcel;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

/**
 * Root-uid task-stack observer for one display. Emits the same
 * `ANR_FG=<pkg> task=<id>` line as DisplayHost, but uses immediate
 * TaskStackListener callbacks instead of a poll. DisplayHost itself stays
 * system uid because creating the VirtualDisplay requires that identity.
 */
public final class ForegroundObserver {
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

    public static void main(String[] args) throws Exception {
        if (args.length < 1) System.exit(2);
        final int display;
        try {
            display = Integer.parseInt(args[0].trim());
        } catch (NumberFormatException error) {
            System.exit(2);
            return;
        }
        if (display <= 0) System.exit(2);

        HandlerThread thread = new HandlerThread("anr-foreground");
        thread.start();
        final Handler handler = new Handler(thread.getLooper());
        Class<?> atm = Class.forName("android.app.ActivityTaskManager");
        final Object service = atm.getMethod("getService").invoke(null);
        final Method getTasks = service.getClass()
                .getMethod("getTasks", int.class, boolean.class, boolean.class, int.class);
        final String[] last = {null};
        final android.os.IBinder binder = (android.os.IBinder) service.getClass()
                .getMethod("asBinder").invoke(service);
        final boolean[] dead = {false};
        binder.linkToDeath(() -> {
            dead[0] = true;
            System.exit(0);
        }, 0);
        final Runnable check = new Runnable() {
            @Override public void run() {
                try {
                    java.util.List<?> tasks = (java.util.List<?>)
                            getTasks.invoke(service, 20, false, false, display);
                    if (tasks == null || tasks.isEmpty()) return;
                    Object top = tasks.get(0);
                    Object component = taskField(top, "topActivity");
                    Object taskId = taskField(top, "taskId");
                    if (!(component instanceof android.content.ComponentName) || taskId == null) {
                        return;
                    }
                    String pkg = ((android.content.ComponentName) component).getPackageName();
                    if (pkg.equals(last[0])) return;
                    last[0] = pkg;
                    System.err.println("ANR_FG=" + pkg + " task=" + taskId);
                    System.err.flush();
                } catch (Throwable ignored) {
                }
            }
        };

        final Binder listener = new Binder() {
            @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) {
                handler.removeCallbacks(check);
                handler.post(check);
                return true;
            }
        };
        Class<?> itl = Class.forName("android.app.ITaskStackListener");
        Object proxy = Proxy.newProxyInstance(
                ForegroundObserver.class.getClassLoader(),
                new Class<?>[]{itl},
                (p, method, a) -> method.getName().equals("asBinder") ? listener : null);
        service.getClass().getMethod("registerTaskStackListener", itl).invoke(service, proxy);

        Thread pool = new Thread(() -> {
            try {
                Binder.joinThreadPool();
            } catch (Throwable ignored) {
            }
        }, "anr-foreground-binder");
        pool.setDaemon(true);
        pool.start();
        handler.post(check);
        while (true) {
            Thread.sleep(1000);
            try {
                if (dead[0] || !binder.pingBinder()) System.exit(0);
            } catch (Throwable error) {
                System.exit(0);
            }
        }
    }
}
