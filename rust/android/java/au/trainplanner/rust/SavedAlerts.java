package au.trainplanner.rust;

import android.Manifest;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.SystemClock;

/**
 * Alerts for saved trips at the times you usually travel (Settings > Alerts for saved trips),
 * as AT Mobile, Opal Travel and the Translink app give them. While a window is open, an alarm
 * brings this receiver back about every 10 minutes; the Rust side (savedwatch.rs in the core
 * crate) looks at the next train of each saved trip with the live info and says what to
 * tell. Outside the windows it sleeps until the next one opens. One notification is kept up
 * to date and only sounds when the news changes in kind. Set again each time the app opens.
 */
public class SavedAlerts extends BroadcastReceiver {
    private static final String ACTION = "au.trainplanner.rust.SAVED_ALERTS";
    private static final String CHANNEL = "saved_trips";
    private static final int NOTIFICATION = 3;
    private static final String PREFS = "saved_alerts";
    private static final String KEY = "key";

    /** Fields split by U+001E: seconds until the next look ("0": stop), the news's key ("" for
     *  none, "keep" when live info didn't load), the title and the text. */
    private static native String nativeCheck(String dataDir);

    /** Looks now, and then as often as the Rust side asks. */
    public static void start(Context context) {
        schedule(context, 2);
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        final Context app = context.getApplicationContext();
        final PendingResult pending = goAsync();
        new Thread(() -> {
            try {
                check(app);
            } catch (Throwable t) {
                schedule(app, 600);
            } finally {
                pending.finish();
            }
        }, "saved-alerts").start();
    }

    private static void check(Context context) {
        if (!Widgets.loadRust()) return;
        String text = nativeCheck(context.getFilesDir().getAbsolutePath());
        String[] f = (text == null ? "0" : text).split("\u001e", -1);
        long next = 0;
        try {
            next = Long.parseLong(f[0]);
        } catch (NumberFormatException ignored) {
        }
        schedule(context, next);
        String key = f.length > 1 ? f[1] : "";
        if (key.equals("keep")) return;
        if (key.isEmpty()) {
            clear(context);
            return;
        }
        SharedPreferences p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        boolean fresh = !key.equals(p.getString(KEY, ""));
        if (show(context, f.length > 2 ? f[2] : "", f.length > 3 ? f[3] : "", fresh)) {
            p.edit().putString(KEY, key).apply();
        }
    }

    /** False when it couldn't be shown, so it's still news next time. */
    private static boolean show(Context context, String title, String body, boolean fresh) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return false;
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return false;
        }
        if (!fresh && !PinAlerts.showing(nm, NOTIFICATION)) return true;
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Saved trip alerts", NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription("Delays, cancellations and alerts on your saved trips at the times you travel");
        nm.createNotificationChannel(channel);
        String first = body.contains("\n") ? body.substring(0, body.indexOf('\n')) : body;
        Intent open = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        Notification.Builder b = new Notification.Builder(context, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle(title)
                .setContentText(first)
                .setStyle(new Notification.BigTextStyle().bigText(body))
                .setOnlyAlertOnce(!fresh)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .setAutoCancel(true);
        if (open != null) {
            b.setContentIntent(PendingIntent.getActivity(context, 3, open,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        if (fresh) nm.cancel(NOTIFICATION);
        nm.notify(NOTIFICATION, b.build());
        return true;
    }

    private static void clear(Context context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().remove(KEY).apply();
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIFICATION);
    }

    /** Looks again in about `seconds` (never when 0), replacing any earlier alarm. */
    private static void schedule(Context context, long seconds) {
        AlarmManager alarms = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (alarms == null) return;
        PendingIntent pi = PendingIntent.getBroadcast(context, 0, new Intent(context, SavedAlerts.class).setAction(ACTION),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        alarms.cancel(pi);
        if (seconds > 0) {
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + seconds * 1000L, pi);
        }
    }
}
