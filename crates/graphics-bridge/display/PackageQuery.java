package org.anr;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.os.Looper;
import java.security.MessageDigest;
import java.util.TreeSet;

/** Emits launchable third-party Android packages for the host app list. */
public final class PackageQuery {
    private static String digest(Signature signature) throws Exception {
        byte[] hash = MessageDigest.getInstance("SHA-256").digest(signature.toByteArray());
        StringBuilder hex = new StringBuilder(hash.length * 2);
        for (byte value : hash) {
            hex.append(Character.forDigit((value >> 4) & 0x0f, 16));
            hex.append(Character.forDigit(value & 0x0f, 16));
        }
        return hex.toString();
    }

    private static Object field(Object value, String name) throws Exception {
        for (Class<?> type = value.getClass(); type != null; type = type.getSuperclass()) {
            try {
                java.lang.reflect.Field field = type.getDeclaredField(name);
                field.setAccessible(true);
                return field.get(value);
            } catch (NoSuchFieldException ignored) {
            }
        }
        return null;
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        Class<?> activityThread = Class.forName("android.app.ActivityThread");
        Object activity = activityThread.getMethod("systemMain").invoke(null);
        Context context =
                (Context) activityThread.getMethod("getSystemContext").invoke(activity);
        PackageManager manager = context.getPackageManager();
        Intent intent = new Intent(Intent.ACTION_MAIN);
        intent.addCategory(Intent.CATEGORY_LAUNCHER);
        TreeSet<String> packages = new TreeSet<>();
        for (ResolveInfo resolved : manager.queryIntentActivities(intent, 0)) {
            if (resolved.activityInfo != null) {
                packages.add(resolved.activityInfo.packageName);
            }
        }
        for (String packageName : packages) {
            try {
                PackageInfo info = manager.getPackageInfo(
                        packageName, PackageManager.GET_SIGNING_CERTIFICATES);
                ApplicationInfo application = info.applicationInfo;
                if (application == null
                        || (application.flags & ApplicationInfo.FLAG_SYSTEM) != 0) {
                    continue;
                }
                SigningInfo signing = info.signingInfo;
                Signature[] signers = signing == null ? null : signing.getApkContentsSigners();
                if (signers == null || signers.length == 0) {
                    signers = signing == null ? null : signing.getSigningCertificateHistory();
                }
                if (signers == null || signers.length == 0) {
                    continue;
                }
                String signature = digest(signers[0]);
                String versionName = info.versionName == null
                        ? ""
                        : info.versionName.replace('\t', ' ').replace('\n', ' ');
                Object primaryAbi = field(application, "primaryCpuAbi");
                String abi = primaryAbi instanceof String ? (String) primaryAbi : "unknown";
                String path = application.sourceDir == null ? "" : application.sourceDir;
                System.out.println("ANR_PKG\t" + info.packageName + "\t"
                        + info.getLongVersionCode() + "\t" + versionName + "\t"
                        + abi + "\t" + signature + "\t" + path);
            } catch (Throwable ignored) {
            }
        }
        System.out.flush();
    }
}
