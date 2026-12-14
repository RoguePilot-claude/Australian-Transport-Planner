package au.trainplanner.rust;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import java.io.File;

/**
 * Opens the app on the pinned trip, for the widget and the pinned trip's notifications: it
 * leaves word in the "open_pinned" file, which the app checks every second and then shows the
 * Current tab, and opens the app as its launcher icon does. It shows nothing itself.
 */
public class OpenPinned extends Activity {
    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        try {
            new File(getFilesDir(), "open_pinned").createNewFile();
        } catch (Exception ignored) {
        }
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (open != null) {
            open.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            startActivity(open);
        }
        finish();
        overridePendingTransition(0, 0);
    }
}
