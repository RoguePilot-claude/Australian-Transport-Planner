package au.trainplanner.rust;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Sets the pinned trip's alerts (PinAlerts) and the saved-trip alerts (SavedAlerts) going
 * again after the phone restarts or the app is updated, and when the exact-alarm permission
 * changes, since Android drops alarms then. Each looks once and goes back to sleep when
 * there's nothing to watch (no pinned trip, saved-trip alerts off).
 */
public class BootAlerts extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent == null ? null : intent.getAction();
        if (action == null) return;
        switch (action) {
            case Intent.ACTION_BOOT_COMPLETED:
            case Intent.ACTION_MY_PACKAGE_REPLACED:
            case "android.app.action.SCHEDULE_EXACT_ALARM_PERMISSION_STATE_CHANGED":
                Context app = context.getApplicationContext();
                if (action.equals(Intent.ACTION_BOOT_COMPLETED)) {
                    // A restart takes the notifications down without anyone dismissing them.
                    app.getSharedPreferences("pin_alerts", Context.MODE_PRIVATE).edit().remove("key").remove("get_off_key").apply();
                    app.getSharedPreferences("saved_alerts", Context.MODE_PRIVATE).edit().remove("key").apply();
                }
                try {
                    PinAlerts.start(app);
                } catch (Throwable ignored) {
                }
                try {
                    SavedAlerts.start(app);
                } catch (Throwable ignored) {
                }
                break;
            default:
                break;
        }
    }
}
