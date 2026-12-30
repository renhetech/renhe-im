package app.renheim.client;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.res.AssetManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.Toast;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.io.IOException;
import java.io.InputStream;
import java.net.URI;
import java.net.URISyntaxException;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/**
 * Minimal, zero-dependency Android WebView shell for renhe-im.
 * Reuses the exact built `web/dist` bundle from `assets/web/` served on a local HTTPS origin
 * (`https://renhe.local/`), preserving IndexedDB, crypto.randomUUID(), and MediaRecorder.
 */
public class MainActivity extends Activity {
    private static final String APP_HOST = "renhe.local";
    private static final String APP_ORIGIN = "https://" + APP_HOST;
    private static final String APP_START_URL = APP_ORIGIN + "/";
    private static final String ASSET_WEB_ROOT = "web";

    private static final String PREFS_NAME = "renhe_im_shell";
    private static final String KEY_SERVER_URL = "server_url";
    private static final String EXTRA_SERVER_URL = "server_url";
    private static final String APP_VERSION = "0.1.0";

    private static final int REQ_FILE_CHOOSER = 1001;
    private static final int REQ_RECORD_AUDIO = 1002;

    private static final int COLOR_BG_LIGHT = Color.parseColor("#F1F4F7");
    private static final int COLOR_BG_DARK = Color.parseColor("#0E1216");

    private FrameLayout rootContainer;
    private WebView webView;
    private SharedPreferences prefs;
    private ValueCallback<Uri[]> pendingFileCallback;
    private PermissionRequest pendingAudioPermission;
    private boolean currentDarkTheme;
    private OnBackInvokedCallback backCallback;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        applyLaunchServerExtra(getIntent());

        currentDarkTheme = isSystemDark();
        configureEdgeToEdge();

        rootContainer = new FrameLayout(this);
        rootContainer.setBackgroundColor(currentDarkTheme ? COLOR_BG_DARK : COLOR_BG_LIGHT);
        applyWindowInsetsListener(rootContainer);

        webView = createConfiguredWebView();
        rootContainer.addView(
                webView,
                new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT
                )
        );
        setContentView(rootContainer);
        applyThemeChrome(currentDarkTheme);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backCallback = this::handleBackNavigation;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                    backCallback
            );
        }

        if (savedInstanceState != null) {
            webView.restoreState(savedInstanceState);
        } else {
            webView.loadUrl(APP_START_URL);
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (applyLaunchServerExtra(intent) && webView != null) {
            updateMixedContentMode(getSavedServerUrl());
            webView.loadUrl(APP_START_URL);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        if (webView != null) {
            webView.saveState(outState);
        }
    }

    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
            backCallback = null;
        }
        if (pendingFileCallback != null) {
            pendingFileCallback.onReceiveValue(null);
            pendingFileCallback = null;
        }
        if (pendingAudioPermission != null) {
            pendingAudioPermission.deny();
            pendingAudioPermission = null;
        }
        if (webView != null) {
            webView.removeJavascriptInterface("RenheAndroid");
            rootContainer.removeView(webView);
            webView.destroy();
            webView = null;
        }
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        handleBackNavigation();
    }

    private void handleBackNavigation() {
        if (webView == null) {
            finish();
            return;
        }
        // Let the SPA close modals/chat view cleanly first if it handles Escape or history.
        if (webView.canGoBack()) {
            webView.goBack();
        } else {
            finish();
        }
    }

    private boolean isDebuggable() {
        return (getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0;
    }

    private boolean isSystemDark() {
        int night = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        return night == Configuration.UI_MODE_NIGHT_YES;
    }

    private void configureEdgeToEdge() {
        Window window = getWindow();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false);
        }
    }

    private void applyWindowInsetsListener(View target) {
        target.setOnApplyWindowInsetsListener((view, windowInsets) -> {
            int left = 0;
            int top = 0;
            int right = 0;
            int bottom = 0;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Insets bars = windowInsets.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout()
                );
                Insets ime = windowInsets.getInsets(WindowInsets.Type.ime());
                left = bars.left;
                top = bars.top;
                right = bars.right;
                // Keep bottom aligned cleanly with either navigation bar or soft keyboard.
                bottom = Math.max(bars.bottom, ime.bottom);
            } else {
                left = windowInsets.getSystemWindowInsetLeft();
                top = windowInsets.getSystemWindowInsetTop();
                right = windowInsets.getSystemWindowInsetRight();
                bottom = windowInsets.getSystemWindowInsetBottom();
            }
            view.setPadding(left, top, right, bottom);
            return WindowInsets.CONSUMED;
        });
    }

    @SuppressWarnings("deprecation")
    private void applyThemeChrome(boolean dark) {
        currentDarkTheme = dark;
        int bg = dark ? COLOR_BG_DARK : COLOR_BG_LIGHT;
        if (rootContainer != null) {
            rootContainer.setBackgroundColor(bg);
        }
        Window window = getWindow();
        window.setStatusBarColor(bg);
        window.setNavigationBarColor(bg);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsController controller = window.getInsetsController();
            if (controller != null) {
                int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                controller.setSystemBarsAppearance(dark ? 0 : mask, mask);
            }
        } else {
            View decor = window.getDecorView();
            int flags = decor.getSystemUiVisibility();
            if (dark) {
                flags &= ~View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
            } else {
                flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
            }
            decor.setSystemUiVisibility(flags);
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private WebView createConfiguredWebView() {
        WebView view = new WebView(this);
        view.setBackgroundColor(currentDarkTheme ? COLOR_BG_DARK : COLOR_BG_LIGHT);
        WebView.setWebContentsDebuggingEnabled(isDebuggable());

        WebSettings s = view.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        s.setBuiltInZoomControls(false);
        s.setDisplayZoomControls(false);
        s.setSupportMultipleWindows(false);
        s.setJavaScriptCanOpenWindowsAutomatically(false);

        // Hardened local file isolation; content access stays enabled for picked attachments.
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(true);
        s.setAllowFileAccessFromFileURLs(false);
        s.setAllowUniversalAccessFromFileURLs(false);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);

        updateMixedContentMode(view, getSavedServerUrl());

        view.addJavascriptInterface(new RenheBridge(), "RenheAndroid");
        view.setWebViewClient(new LocalAssetWebViewClient());
        view.setWebChromeClient(new RenheWebChromeClient());
        return view;
    }

    private void updateMixedContentMode(String serverUrl) {
        if (webView != null) {
            updateMixedContentMode(webView, serverUrl);
        }
    }

    private void updateMixedContentMode(WebView view, String serverUrl) {
        // Only relax mixed-content when the user explicitly configured a loopback http:// server
        // (matching res/xml/network_security_config.xml). HTTPS servers always use NEVER_ALLOW.
        boolean allowHttpDev = isLoopbackHttpUrl(serverUrl);
        view.getSettings().setMixedContentMode(
                allowHttpDev
                        ? WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
                        : WebSettings.MIXED_CONTENT_NEVER_ALLOW
        );
    }

    private static boolean isLoopbackHttpUrl(String serverUrl) {
        if (serverUrl == null || serverUrl.isEmpty()) return false;
        try {
            URI uri = new URI(serverUrl);
            if (!"http".equalsIgnoreCase(uri.getScheme())) return false;
            String host = uri.getHost();
            if (host == null) return false;
            String lower = host.toLowerCase(Locale.ROOT);
            return "127.0.0.1".equals(lower)
                    || "localhost".equals(lower)
                    || "10.0.2.2".equals(lower)
                    || "::1".equals(lower)
                    || "[::1]".equals(lower);
        } catch (URISyntaxException e) {
            return false;
        }
    }

    private boolean applyLaunchServerExtra(Intent intent) {
        // Only accept server_url launch extras in debuggable builds (e.g. adb smoke scripts);
        // prevents other apps from redirecting a release install to an attacker server.
        if (!isDebuggable() || intent == null) return false;
        String raw = intent.getStringExtra(EXTRA_SERVER_URL);
        if (raw == null) return false;
        String normalized = validateAndNormalizeServerUrl(raw);
        if (normalized == null) return false;
        saveServerUrl(normalized);
        return true;
    }

    private String getSavedServerUrl() {
        return prefs.getString(KEY_SERVER_URL, "");
    }

    private void saveServerUrl(String normalized) {
        if (normalized == null || normalized.isEmpty()) {
            prefs.edit().remove(KEY_SERVER_URL).apply();
        } else {
            prefs.edit().putString(KEY_SERVER_URL, normalized).apply();
        }
    }

    /**
     * Validates a user-configured server root URL.
     * Allows empty string (unset) or http/https origin without credentials, path, query, or hash.
     */
    private static String validateAndNormalizeServerUrl(String raw) {
        if (raw == null) return null;
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return "";
        if (trimmed.contains(" ") || trimmed.contains("\n") || trimmed.contains("\r")) return null;
        try {
            URI uri = new URI(trimmed);
            String scheme = uri.getScheme();
            if (scheme == null) return null;
            scheme = scheme.toLowerCase(Locale.ROOT);
            if (!"http".equals(scheme) && !"https".equals(scheme)) return null;
            if (uri.getRawUserInfo() != null) return null;
            if (uri.getRawQuery() != null || uri.getRawFragment() != null) return null;
            String host = uri.getHost();
            if (host == null || host.isEmpty()) return null;
            String path = uri.getPath();
            if (path != null && !path.isEmpty() && !"/".equals(path)) return null;
            int port = uri.getPort();
            String hostPart = host.contains(":") && !host.startsWith("[") ? "[" + host + "]" : host;
            return port == -1
                    ? scheme + "://" + hostPart
                    : scheme + "://" + hostPart + ":" + port;
        } catch (URISyntaxException e) {
            return null;
        }
    }

    private void showServerSettingsDialog() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        int padH = dp(20);
        int padV = dp(8);
        box.setPadding(padH, padV, padH, 0);

        EditText input = new EditText(this);
        input.setHint(R.string.server_settings_hint);
        input.setSingleLine(true);
        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        input.setText(getSavedServerUrl());
        input.setSelection(input.getText().length());
        input.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        box.addView(
                input,
                new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT
                )
        );

        new AlertDialog.Builder(this)
                .setTitle(R.string.server_settings_title)
                .setMessage(R.string.server_settings_message)
                .setView(box)
                .setPositiveButton(R.string.action_save, (dialog, which) -> {
                    String candidate = input.getText() == null ? "" : input.getText().toString();
                    String normalized = validateAndNormalizeServerUrl(candidate);
                    if (normalized == null) {
                        Toast.makeText(
                                this,
                                "服务器地址无效，请输入如 https://im.example.com 或 http://127.0.0.1:8080",
                                Toast.LENGTH_LONG
                        ).show();
                        return;
                    }
                    saveServerUrl(normalized);
                    updateMixedContentMode(normalized);
                    if (webView != null) {
                        webView.loadUrl(APP_START_URL);
                    }
                })
                .setNeutralButton(R.string.action_clear, (dialog, which) -> {
                    saveServerUrl("");
                    updateMixedContentMode("");
                    if (webView != null) {
                        webView.loadUrl(APP_START_URL);
                    }
                })
                .setNegativeButton(R.string.action_cancel, null)
                .show();
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQ_FILE_CHOOSER) return;

        ValueCallback<Uri[]> callback = pendingFileCallback;
        pendingFileCallback = null;
        if (callback == null) return;

        if (resultCode != RESULT_OK || data == null) {
            callback.onReceiveValue(null);
            return;
        }

        Uri[] results = null;
        ClipData clip = data.getClipData();
        if (clip != null && clip.getItemCount() > 0) {
            results = new Uri[clip.getItemCount()];
            for (int i = 0; i < clip.getItemCount(); i++) {
                results[i] = clip.getItemAt(i).getUri();
            }
        } else if (data.getData() != null) {
            results = new Uri[]{data.getData()};
        }
        callback.onReceiveValue(results);
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode,
            String[] permissions,
            int[] grantResults
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQ_RECORD_AUDIO) return;

        PermissionRequest req = pendingAudioPermission;
        pendingAudioPermission = null;
        if (req == null) return;

        boolean granted = grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
        if (granted) {
            req.grant(new String[]{PermissionRequest.RESOURCE_AUDIO_CAPTURE});
        } else {
            req.deny();
            Toast.makeText(this, "需要麦克风权限才能录制语音消息", Toast.LENGTH_SHORT).show();
        }
    }

    private final class RenheBridge {
        @JavascriptInterface
        public String getPlatform() {
            return "android";
        }

        @JavascriptInterface
        public String getAppVersion() {
            return APP_VERSION;
        }

        @JavascriptInterface
        public String getDeviceName() {
            String manufacturer = Build.MANUFACTURER == null ? "" : Build.MANUFACTURER.trim();
            String model = Build.MODEL == null ? "" : Build.MODEL.trim();
            String combined = (manufacturer + " " + model).trim();
            if (combined.isEmpty()) return "Android";
            return combined.length() > 64 ? combined.substring(0, 64) : combined;
        }

        @JavascriptInterface
        public String getServerUrl() {
            return getSavedServerUrl();
        }

        @JavascriptInterface
        public boolean setServerUrl(String rawUrl) {
            String normalized = validateAndNormalizeServerUrl(rawUrl);
            if (normalized == null) return false;
            saveServerUrl(normalized);
            runOnUiThread(() -> updateMixedContentMode(normalized));
            return true;
        }

        @JavascriptInterface
        public void openServerSettings() {
            runOnUiThread(MainActivity.this::showServerSettingsDialog);
        }

        @JavascriptInterface
        public void setTheme(String resolvedTheme) {
            boolean dark = "dark".equalsIgnoreCase(resolvedTheme);
            runOnUiThread(() -> applyThemeChrome(dark));
        }
    }

    private final class LocalAssetWebViewClient extends WebViewClient {
        @Override
        public WebResourceResponse shouldInterceptRequest(
                WebView view,
                WebResourceRequest request
        ) {
            Uri uri = request.getUrl();
            if (uri == null || !APP_HOST.equalsIgnoreCase(uri.getHost())) {
                return null;
            }
            if (!"https".equalsIgnoreCase(uri.getScheme())) {
                return null;
            }

            String rawPath = uri.getPath();
            String relPath = sanitizeAssetPath(rawPath);
            if (relPath == null) {
                return new WebResourceResponse(
                        "text/plain",
                        "utf-8",
                        400,
                        "Bad Request",
                        securityHeaders("no-store"),
                        null
                );
            }

            AssetManager assets = getAssets();
            InputStream stream = openAssetQuietly(assets, ASSET_WEB_ROOT + "/" + relPath);
            String resolvedPath = relPath;

            // SPA history fallback for extensionless routes only.
            if (stream == null && !hasFileExtension(relPath)) {
                resolvedPath = "index.html";
                stream = openAssetQuietly(assets, ASSET_WEB_ROOT + "/" + resolvedPath);
            }

            if (stream == null) {
                return new WebResourceResponse(
                        "text/plain",
                        "utf-8",
                        404,
                        "Not Found",
                        securityHeaders("no-store"),
                        null
                );
            }

            String mime = mimeForPath(resolvedPath);
            String cacheControl = resolvedPath.startsWith("assets/")
                    ? "public, max-age=31536000, immutable"
                    : "no-cache";
            return new WebResourceResponse(
                    mime,
                    isTextMime(mime) ? "utf-8" : null,
                    200,
                    "OK",
                    securityHeaders(cacheControl),
                    stream
            );
        }

        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            Uri uri = request.getUrl();
            if (uri == null) return true;
            if (APP_HOST.equalsIgnoreCase(uri.getHost())) {
                return false;
            }
            String scheme = uri.getScheme();
            if ("http".equalsIgnoreCase(scheme) || "https".equalsIgnoreCase(scheme)) {
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, uri));
                } catch (ActivityNotFoundException ignored) {
                    // Ignore when no external browser is available.
                }
            }
            return true;
        }
    }

    private final class RenheWebChromeClient extends WebChromeClient {
        @Override
        public void onPermissionRequest(PermissionRequest request) {
            Uri origin = request.getOrigin();
            if (origin == null || !APP_HOST.equalsIgnoreCase(origin.getHost())) {
                request.deny();
                return;
            }

            boolean wantsAudio = false;
            for (String res : request.getResources()) {
                if (PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(res)) {
                    wantsAudio = true;
                    break;
                }
            }
            if (!wantsAudio) {
                request.deny();
                return;
            }

            runOnUiThread(() -> {
                if (checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                        == PackageManager.PERMISSION_GRANTED) {
                    request.grant(new String[]{PermissionRequest.RESOURCE_AUDIO_CAPTURE});
                } else {
                    if (pendingAudioPermission != null) {
                        pendingAudioPermission.deny();
                    }
                    pendingAudioPermission = request;
                    requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO);
                }
            });
        }

        @Override
        public boolean onShowFileChooser(
                WebView webView,
                ValueCallback<Uri[]> filePathCallback,
                FileChooserParams fileChooserParams
        ) {
            if (pendingFileCallback != null) {
                pendingFileCallback.onReceiveValue(null);
                pendingFileCallback = null;
            }
            pendingFileCallback = filePathCallback;

            Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);

            String[] acceptTypes = fileChooserParams != null
                    ? fileChooserParams.getAcceptTypes()
                    : null;
            String mime = "*/*";
            if (acceptTypes != null && acceptTypes.length == 1
                    && acceptTypes[0] != null && !acceptTypes[0].trim().isEmpty()) {
                String candidate = acceptTypes[0].trim();
                if (candidate.contains("/")) {
                    mime = candidate;
                }
            }
            intent.setType(mime);
            if (fileChooserParams != null
                    && fileChooserParams.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE) {
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
            }

            try {
                startActivityForResult(Intent.createChooser(intent, "选择文件"), REQ_FILE_CHOOSER);
                return true;
            } catch (ActivityNotFoundException e) {
                pendingFileCallback = null;
                filePathCallback.onReceiveValue(null);
                Toast.makeText(MainActivity.this, "未找到可用的文件选择器", Toast.LENGTH_SHORT).show();
                return false;
            }
        }
    }

    private static InputStream openAssetQuietly(AssetManager assets, String path) {
        try {
            return assets.open(path);
        } catch (IOException e) {
            return null;
        }
    }

    private static String sanitizeAssetPath(String rawPath) {
        if (rawPath == null || rawPath.isEmpty() || "/".equals(rawPath)) {
            return "index.html";
        }
        String lower = rawPath.toLowerCase(Locale.ROOT);
        if (rawPath.contains("\0")
                || rawPath.contains("\\")
                || lower.contains("%00")
                || lower.contains("%2e")
                || lower.contains("%2f")
                || lower.contains("%5c")) {
            return null;
        }
        String trimmed = rawPath.startsWith("/") ? rawPath.substring(1) : rawPath;
        String[] segments = trimmed.split("/");
        StringBuilder clean = new StringBuilder();
        for (String seg : segments) {
            if (seg.isEmpty() || ".".equals(seg)) continue;
            if ("..".equals(seg)) return null;
            if (clean.length() > 0) clean.append('/');
            clean.append(seg);
        }
        return clean.length() == 0 ? "index.html" : clean.toString();
    }

    private static boolean hasFileExtension(String path) {
        int slash = path.lastIndexOf('/');
        int dot = path.lastIndexOf('.');
        return dot > slash && dot < path.length() - 1;
    }

    private static Map<String, String> securityHeaders(String cacheControl) {
        Map<String, String> headers = new HashMap<>();
        headers.put("Cache-Control", cacheControl);
        headers.put("X-Content-Type-Options", "nosniff");
        return headers;
    }

    private static boolean isTextMime(String mime) {
        return mime.startsWith("text/")
                || "application/javascript".equals(mime)
                || "application/json".equals(mime)
                || "application/manifest+json".equals(mime)
                || "image/svg+xml".equals(mime);
    }

    private static String mimeForPath(String path) {
        String lower = path.toLowerCase(Locale.ROOT);
        if (lower.endsWith(".html")) return "text/html";
        if (lower.endsWith(".js") || lower.endsWith(".mjs")) return "application/javascript";
        if (lower.endsWith(".css")) return "text/css";
        if (lower.endsWith(".json")) return "application/json";
        if (lower.endsWith(".webmanifest")) return "application/manifest+json";
        if (lower.endsWith(".svg")) return "image/svg+xml";
        if (lower.endsWith(".png")) return "image/png";
        if (lower.endsWith(".jpg") || lower.endsWith(".jpeg")) return "image/jpeg";
        if (lower.endsWith(".webp")) return "image/webp";
        if (lower.endsWith(".gif")) return "image/gif";
        if (lower.endsWith(".ico")) return "image/x-icon";
        if (lower.endsWith(".woff2")) return "font/woff2";
        if (lower.endsWith(".woff")) return "font/woff";
        if (lower.endsWith(".wasm")) return "application/wasm";
        return "application/octet-stream";
    }
}
