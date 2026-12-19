package au.trainplanner.rust;

import android.content.Context;
import android.content.Intent;

/**
 * Starts the app again from scratch: Settings > City calls now() after saving the new city,
 * because the timetable, saved trips and map all belong to the city. The launcher's own
 * intent (whichever icon is on) is started as a fresh task, then this process ends; Android
 * starts a new one for the new task.
 */
public final class Restart {
    private Restart() {}

    public static void now(Context c) {
        Intent launch = c.getPackageManager().getLaunchIntentForPackage(c.getPackageName());
        if (launch == null || launch.getComponent() == null) {
            throw new IllegalStateException("no launcher intent");
        }
        Intent fresh = Intent.makeRestartActivityTask(launch.getComponent());
        c.startActivity(fresh);
        Runtime.getRuntime().exit(0);
    }
}
