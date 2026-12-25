package com.anr.notifications;

import android.app.Notification;
import android.os.Bundle;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import android.util.Log;

import org.json.JSONObject;

import java.io.File;
import java.io.FileWriter;

/**
 * Appends every posted notification as one JSON line to
 * {@code /data/data/com.anr.notifications/files/notifications.jsonl}, which the
 * host reads from the profile data directory. No polling and no extra process:
 * Android already keeps the listener connection.
 */
public class Listener extends NotificationListenerService {
    private static final String TAG = "AnrNotifications";
    private static final String FILE = "notifications.jsonl";

    @Override
    public void onListenerConnected() {
        Log.i(TAG, "listener connected");
    }

    @Override
    public void onNotificationPosted(StatusBarNotification sbn) {
        record(sbn, "posted");
    }

    @Override
    public void onNotificationRemoved(StatusBarNotification sbn) {
        record(sbn, "removed");
    }

    private void record(StatusBarNotification sbn, String event) {
        try {
            Notification notification = sbn.getNotification();
            Bundle extras = notification.extras;
            JSONObject line = new JSONObject();
            line.put("event", event);
            line.put("package", sbn.getPackageName());
            line.put("id", sbn.getId());
            line.put("tag", sbn.getTag());
            line.put("key", sbn.getKey());
            line.put("post_time", sbn.getPostTime());
            line.put("ongoing", sbn.isOngoing());
            line.put("title", text(extras, Notification.EXTRA_TITLE));
            line.put("text", text(extras, Notification.EXTRA_TEXT));
            line.put("progress", notification.extras.getInt(Notification.EXTRA_PROGRESS, -1));
            line.put("progress_max", notification.extras.getInt(Notification.EXTRA_PROGRESS_MAX, -1));
            line.put(
                    "progress_indeterminate",
                    notification.extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE));
            File dir = new File(getFilesDir().getParentFile(), "files");
            dir.mkdirs();
            try (FileWriter writer = new FileWriter(new File(dir, FILE), true)) {
                writer.write(line.toString());
                writer.write("\n");
            }
        } catch (Exception error) {
            Log.w(TAG, "record failed", error);
        }
    }

    private static String text(Bundle extras, String key) {
        CharSequence value = extras == null ? null : extras.getCharSequence(key);
        return value == null ? "" : value.toString();
    }
}
