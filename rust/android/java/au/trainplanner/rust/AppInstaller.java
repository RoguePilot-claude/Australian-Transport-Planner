package au.trainplanner.rust;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import java.io.File;
import java.util.Arrays;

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
            String mismatch = notOurs(context, file);
            if (mismatch != null) {
                file.delete();
                return "error: " + mismatch;
            }
            if (Build.VERSION.SDK_INT >= 26 && !context.getPackageManager().canRequestPackageInstalls()) {
                Intent allow = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:" + context.getPackageName()));
                allow.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                context.startActivity(allow);
                return "allow";
            }
            Intent view = new Intent(Intent.ACTION_VIEW);
            view.setDataAndType(UpdateFiles.uriFor(context, file.getName()), "application/vnd.android.package-archive");
            view.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(view);
            return "started";
        } catch (Exception e) {
            return "error: " + e.getMessage();
        }
    }

    /**
     * Why the downloaded file isn't a build of this app, signed with this app's key, or null
     * when it is. Only ATP itself is ever handed to the installer. When the phone can't read
     * the signer, Android's installer still refuses an update signed with another key.
     */
    private static String notOurs(Context context, File file) {
        PackageManager pm = context.getPackageManager();
        String own = context.getPackageName();
        int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
        PackageInfo theirs = pm.getPackageArchiveInfo(file.getPath(), flags);
        if (theirs == null) {
            return "the download isn't a whole app; tap Check now to get it again";
        }
        if (!own.equals(theirs.packageName)) {
            return "the download isn't ATP";
        }
        try {
            Signature[] a = signers(pm.getPackageInfo(own, flags));
            Signature[] b = signers(theirs);
            if (a != null && b != null && a.length > 0 && b.length > 0 && !Arrays.equals(a, b)) {
                return "the download isn't signed by ATP's own key";
            }
        } catch (PackageManager.NameNotFoundException e) {
            // Can't happen for the app itself; Android's installer checks the key anyway.
        }
        return null;
    }

    @SuppressWarnings("deprecation")
    private static Signature[] signers(PackageInfo info) {
        if (Build.VERSION.SDK_INT >= 28) {
            return info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners();
        }
        return info.signatures;
    }
}
