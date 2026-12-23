package au.trainplanner.rust;

import android.content.ComponentName;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

/**
 * Settings > App icon. Each icon in icons/icons.txt is a launcher alias of the app named
 * .Icon_<id> (build-apk.sh writes them into the manifest), and the launcher shows whichever
 * one is turned on. The Rust app saves the chosen id in app_icon.txt and calls apply(), which
 * turns that alias on and the others off. An id with no alias changes nothing, so the app can
 * never be left with no icon.
 */
public final class AppIcons {
    private static final String FILE = "app_icon.txt";
    private static final String PREFIX = ".Icon_";
    /** The aliases are named after this code's package, not the app's id: aapt2 keeps the
     *  manifest's class names when build-apk.sh renames the package. */
    private static final String ALIASES = AppIcons.class.getPackage().getName() + PREFIX;

    private AppIcons() {}

    public static void apply(Context c) {
        try {
            String id = new String(Files.readAllBytes(new File(c.getFilesDir(), FILE).toPath()), StandardCharsets.UTF_8).trim();
            if (id.isEmpty()) return;
            PackageManager pm = c.getPackageManager();
            String want = ALIASES + id;
            PackageInfo info = pm.getPackageInfo(c.getPackageName(),
                    PackageManager.GET_ACTIVITIES | PackageManager.MATCH_DISABLED_COMPONENTS);
            if (info.activities == null) return;
            boolean found = false;
            for (ActivityInfo a : info.activities) {
                if (a.name.equals(want)) found = true;
            }
            if (!found) return;
            // The new icon first, so there's always one on the home screen.
            set(pm, c, want, true);
            for (ActivityInfo a : info.activities) {
                if (a.name.startsWith(ALIASES) && !a.name.equals(want)) {
                    set(pm, c, a.name, false);
                }
            }
        } catch (Exception ignored) {
        }
    }

    private static void set(PackageManager pm, Context c, String name, boolean on) {
        ComponentName cn = new ComponentName(c.getPackageName(), name);
        int state = on ? PackageManager.COMPONENT_ENABLED_STATE_ENABLED : PackageManager.COMPONENT_ENABLED_STATE_DISABLED;
        if (pm.getComponentEnabledSetting(cn) != state) {
            pm.setComponentEnabledSetting(cn, state, PackageManager.DONT_KILL_APP);
        }
    }
}
