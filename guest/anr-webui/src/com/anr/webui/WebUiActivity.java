package com.anr.webui;

import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import android.webkit.JavascriptInterface;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;

/**
 * Hosts a Magisk/KernelSU module WebUI in a WebView and exposes the
 * {@code ksu.exec(command, options, callback)} bridge the pages expect.
 */
public class WebUiActivity extends Activity {
    private static final String TAG = "AnrWebUi";
    private WebView web;
    private String moduleRoot;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String module = getIntent().getStringExtra("module");
        moduleRoot = getIntent().getStringExtra("webroot");
        if (moduleRoot == null && module != null) {
            moduleRoot = "/data/adb/modules/" + module + "/webroot";
        }
        web = new WebView(this);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(true);
        settings.setDomStorageEnabled(true);
        web.setWebViewClient(new WebViewClient());
        Bridge bridge = new Bridge(this);
        web.addJavascriptInterface(bridge, "ksu");
        web.addJavascriptInterface(bridge, "magisk");
        String url = "file://" + moduleRoot + "/index.html";
        Log.i(TAG, "loading " + url);
        web.loadUrl(url);
        setContentView(web);
    }

    @Override
    protected void onDestroy() {
        if (web != null) {
            web.destroy();
        }
        super.onDestroy();
    }

    private void execAsync(final String command, final String callback) {
        Log.i(TAG, "exec " + command);
        Thread worker = new Thread(new Runnable() {
            @Override
            public void run() {
                final Result result = WebUiActivity.this.run(command);
                Log.i(TAG, "exec done " + result.code + " out=" + result.out.length() + "B err=" + result.err);
                String script = "window['" + callback + "'](" + result.code + ","
                        + quote(result.out) + "," + quote(result.err) + ")";
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        web.evaluateJavascript(script, null);
                    }
                });
            }
        });
        worker.start();
    }

    private void showToast(final String text) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Toast.makeText(WebUiActivity.this, text, Toast.LENGTH_SHORT).show();
            }
        });
    }

    private static final class Bridge {
        private final WebUiActivity activity;

        Bridge(WebUiActivity activity) {
            this.activity = activity;
        }

        @JavascriptInterface
        public void exec(String command, String options, String callback) {
            activity.execAsync(command, callback);
        }

        @JavascriptInterface
        public void toast(String text) {
            activity.showToast(text);
        }

        @JavascriptInterface
        public void fullScreen(boolean enabled) {
        }
    }

    private static final class Result {
        int code;
        String out = "";
        String err = "";
    }

    private Result run(String command) {
        Result result = new Result();
        try {
            Process process = Runtime.getRuntime().exec(new String[] {
                    "/system/bin/anr-su",
                    "--package", getPackageName(),
                    "--uid", String.valueOf(android.os.Process.myUid()),
                    "-c", command });
            result.out = read(process.getInputStream());
            result.err = read(process.getErrorStream());
            result.code = process.waitFor();
        } catch (Exception error) {
            result.code = -1;
            result.err = String.valueOf(error);
        }
        return result;
    }

    private static String read(InputStream stream) throws java.io.IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] buffer = new byte[4096];
        for (int len; (len = stream.read(buffer)) > 0; ) {
            bytes.write(buffer, 0, len);
        }
        return bytes.toString("UTF-8");
    }

    private static String quote(String text) {
        return org.json.JSONObject.quote(text == null ? "" : text);
    }
}
