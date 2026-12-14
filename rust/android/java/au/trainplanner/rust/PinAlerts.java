package au.trainplanner.rust;

import android.Manifest;
import android.app.Activity;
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
 * Notifications about the pinned trip: delays, cancellations and service alerts on its own
 * trains and lines, from an hour before it leaves until it arrives. An alarm (not an exact
 * one) brings this receiver back every couple of minutes; the Rust side works out the news
 * (PinNews in the core crate) with the live info, so it only runs when an API key is set.
 * One notification is kept up to date: it makes a sound when the news changes in kind (a new
 * delay, a cancellation, a new alert), not when a delay goes up by a minute, and goes away
 * when the news clears. Tapping it opens the app on the pinned trip. Without an API key it
 * only wakes once, half an hour after the trip arrives, to take the pin off.
 */
public class PinAlerts extends BroadcastReceiver {
    private static final String ACTION = "au.trainplanner.rust.PIN_ALERTS";
    private static final String CHANNEL = "pinned_trip";
    private static final int NOTIFICATION = 1;
    private static final String PREFS = "pin_alerts";
    private static final String KEY = "key";

    /** Fields split by U+001E: seconds until the next look ("0": stop), the news's key ("" for
     *  none, "keep" when live info didn't load), the title and the text. */
    private static native String nativeCheck(String dataDir);

    /** Looks now, and then as often as the Rust side asks. */
    public static void start(Context context) {
        schedule(context, 1);
    }

    /** Stops looking and takes the notification away (the trip was unpinned or is over). */
    public static void stop(Context context) {
        schedule(context, 0);
        clear(context);
    }

    /** Asks to show notifications, on Android 13 and later, when not allowed yet. */
    public static void ask(Context context) {
        if (Build.VERSION.SDK_INT < 33 || !(context instanceof Activity)) return;
        if (context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return;
        final Activity a = (Activity) context;
        a.runOnUiThread(() -> a.requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, 8));
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        final Context app = context.getApplicationContext();
        final PendingResult pending = goAsync();
        new Thread(() -> {
            try {
                check(app);
            } catch (Throwable t) {
                // Try again later rather than stop watching.
                schedule(app, 120);
            } finally {
                pending.finish();
            }
        }, "pin-alerts").start();
    }

    private static void check(Context context) {
        if (!TripWidget.loadRust()) return;
        String text = nativeCheck(context.getFilesDir().getAbsolutePath());
        String[] f = (text == null ? "0" : text).split("\u001e", -1);
        long next = 0;
        try {
            next = Long.parseLong(f[0]);
        } catch (NumberFormatException ignored) {
        }
        String key = f.length > 1 ? f[1] : "";
        schedule(context, next);
        if (next == 0) {
            // Nothing more to watch: the trip is over (and its pin may just have come off), so
            // let the widget go back to the saved trip.
            clear(context);
            TripWidget.refreshAll(context);
            return;
        }
        if (key.equals("keep")) return;
        if (key.isEmpty()) {
            clear(context);
            return;
        }
        String title = f.length > 2 ? f[2] : "";
        String body = f.length > 3 ? f[3] : "";
        SharedPreferences p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        boolean fresh = !key.equals(p.getString(KEY, ""));
        p.edit().putString(KEY, key).apply();
        show(context, title, body, fresh);
    }

    private static void show(Context context, String title, String body, boolean fresh) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Pinned trip alerts", NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription("Delays, cancellations and service alerts on the trip you've pinned");
        nm.createNotificationChannel(channel);
        String first = body.contains("\n") ? body.substring(0, body.indexOf('\n')) : body;
        Intent open = new Intent(context, OpenPinned.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Notification n = new Notification.Builder(context, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle(title)
                .setContentText(first)
                .setStyle(new Notification.BigTextStyle().bigText(body))
                .setContentIntent(PendingIntent.getActivity(context, 0, open,
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE))
                .setOnlyAlertOnce(!fresh)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .setAutoCancel(true)
                .build();
        if (fresh) nm.cancel(NOTIFICATION);
        nm.notify(NOTIFICATION, n);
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
        PendingIntent pi = PendingIntent.getBroadcast(context, 0, new Intent(context, PinAlerts.class).setAction(ACTION),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        alarms.cancel(pi);
        if (seconds > 0) {
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + seconds * 1000L, pi);
        }
    }
}
