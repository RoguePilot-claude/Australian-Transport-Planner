package au.trainplanner.rust;

import android.app.Activity;
import android.content.Context;
import android.os.Build;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.view.WindowInsetsController;

/** The phone's status bar and buttons at the bottom: light icons over the app's dark colours,
 *  dark icons over its light ones. */
public final class SystemBars {
    private SystemBars() {}

    /** {@code icons} is two characters, for the status bar and then the bottom: 'l' for light
     *  icons (over dark colours), 'd' for dark icons (over light colours). */
    public static String setIcons(Context context, String icons) {
        if (!(context instanceof Activity) || icons == null || icons.length() < 2) {
            return "";
        }
        final Activity activity = (Activity) context;
        final boolean lightTop = icons.charAt(0) == 'l';
        final boolean lightBottom = icons.charAt(1) == 'l';
        activity.runOnUiThread(() -> {
            Window window = activity.getWindow();
            if (window == null) {
                return;
            }
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsetsController c = window.getInsetsController();
                if (c == null) {
                    return;
                }
                int top = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS;
                int bottom = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                // "Light" bars in Android's words are light backgrounds, with dark icons.
                c.setSystemBarsAppearance((lightTop ? 0 : top) | (lightBottom ? 0 : bottom), top | bottom);
            } else {
                View decor = window.getDecorView();
                int flags = decor.getSystemUiVisibility();
                flags = lightTop ? flags & ~View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR : flags | View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                flags = lightBottom ? flags & ~View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR : flags | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
                decor.setSystemUiVisibility(flags);
            }
        });
        return "";
    }

    /** Keeps the screen on while the riding screen is open ({@code on} "1"), or lets it go
     *  dark as usual ("0"). */
    public static String keepOn(Context context, String on) {
        if (!(context instanceof Activity)) {
            return "";
        }
        final Activity activity = (Activity) context;
        final boolean keep = "1".equals(on);
        activity.runOnUiThread(() -> {
            Window window = activity.getWindow();
            if (window == null) {
                return;
            }
            if (keep) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
        return "";
    }
}
