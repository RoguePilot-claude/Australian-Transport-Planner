package au.trainplanner.rust;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import java.io.File;

/**
 * Installs a newer build of the app that the Rust side downloaded into files/updates/
 * (src/appcheck.rs). Android shows its own screens: the first time, "Allow from this
 * source" for ATP, and every time, its install confirmation. Nothing installs without them.
 */
public final class AppInstaller {
    private AppInstaller() {}

    /**
     * "started" when Android's installer opened, "allow" when the phone first needs
     * installs from ATP allowed (its settings page is opened), or "error: ...".
     */
    public static String install(Context context, String path) {
        try {
            File file = new File(path);
            File dir = UpdateFiles.dir(context);
            if (!file.isFile() || !dir.equals(file.getParentFile()) || !file.getName().endsWith(".apk")) {
                return "error: the downloaded build is missing";
            }
            if (Build.VERSION.SDK_INT >= 26 && !context.getPackageManager().canRequestPackageInstalls()) {
                Intent allow = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:" + context.getPackageName()));
                allow.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                context.startActivity(allow);
                return "allow";
            }
            Intent view = new Intent(Intent.ACTION_VIEW);
            view.setDataAndType(UpdateFiles.uriFor(file.getName()), "application/vnd.android.package-archive");
            view.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(view);
            return "started";
        } catch (Exception e) {
            return "error: " + e.getMessage();
        }
    }
}
