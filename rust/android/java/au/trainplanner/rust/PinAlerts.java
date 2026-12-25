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
import android.net.Uri;
import android.service.notification.StatusBarNotification;
import android.os.Build;
import android.os.SystemClock;
import android.provider.Settings;

/**
 * Notifications about the pinned trip: delays, cancellations and service alerts on its own
 * trains and lines, from an hour before it leaves until it arrives. An alarm (not an exact
 * one) brings this receiver back every couple of minutes; the Rust side works out the news
 * (PinNews in the core crate) with the live info, so it only runs when an API key is set.
 * One notification is kept up to date: it makes a sound when the news changes in kind (a new
 * delay, a cancellation, a new alert), not when a delay goes up by a minute, and goes away
 * when the news clears. Tapping it opens the app on the pinned trip. Without an API key it
 * only wakes once, half an hour after the trip arrives, to take the pin off.
 *
 * <p>It also gives the get-off alert, with or without a key: a second notification a few
 * minutes (Settings > Get-off alert) before each stop where you leave a train, to change or
 * at the end, on live times when there are some. For those it wakes at the moment they're
 * due, on time where Android allows exact alarms.
 */
public class PinAlerts extends BroadcastReceiver {
    private static final String ACTION = "au.trainplanner.rust.PIN_ALERTS";
    private static final String CHANNEL = "pinned_trip";
    private static final int NOTIFICATION = 1;
    private static final String GET_OFF_CHANNEL = "get_off";
    private static final int GET_OFF = 2;
    private static final String GET_OFF_KEY = "get_off_key";
    private static final String PREFS = "pin_alerts";
    private static final String KEY = "key";

    /** Fields split by U+001E: seconds until the next look ("0": stop), the news's key ("" for
     *  none, "keep" when live info didn't load), the title and the text; then the get-off
     *  alert's key ("" for none), title and text. */
    private static native String nativeCheck(String dataDir);

    /** Counts each start and stop, so a look begun for a trip since unpinned (its live info can
     *  take a while) says nothing when it ends and doesn't set the alarm again. */
    private static int asked;

    private static synchronized int asked() {
        return asked;
    }

    /** Looks now, and then as often as the Rust side asks. */
    public static synchronized void start(Context context) {
        asked++;
        schedule(context, 1);
    }

    /** Stops looking and takes the notification away (the trip was unpinned or is over). */
    public static synchronized void stop(Context context) {
        asked++;
        schedule(context, 0);
        clear(context);
        getOff(context, "", "", "");
    }

    /** "1" when get-off alerts can use exact alarms (always before Android 12), else "0". */
    public static String exactAllowed(Context context) {
        if (Build.VERSION.SDK_INT < 31) return "1";
        AlarmManager alarms = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        return alarms != null && alarms.canScheduleExactAlarms() ? "1" : "0";
    }

    /** Opens Android's page where the person lets this app set exact alarms. */
    public static void askExact(Context context) {
        if (Build.VERSION.SDK_INT < 31) return;
        try {
            Intent i = new Intent(Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM, Uri.parse("package:" + context.getPackageName()));
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(i);
        } catch (Exception e) {
            // Some phones have no such page: the app's own settings page instead.
            Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + context.getPackageName()));
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(i);
        }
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
        if (!Widgets.loadRust()) return;
        int before = asked();
        String text = nativeCheck(context.getFilesDir().getAbsolutePath());
        tell(context, text, before);
    }

    private static synchronized void tell(Context context, String text, int before) {
        if (before != asked) return;
        String[] f = (text == null ? "0" : text).split("\u001e", -1);
        long next = 0;
        try {
            next = Long.parseLong(f[0]);
        } catch (NumberFormatException ignored) {
        }
        String key = f.length > 1 ? f[1] : "";
        // Exact only when the next look is for a get-off alert; the two-minute looks for
        // delays can wait a little, which saves battery.
        schedule(context, next, f.length > 7 && f[7].equals("1"));
        getOff(context, f.length > 4 ? f[4] : "", f.length > 5 ? f[5] : "", f.length > 6 ? f[6] : "");
        if (next == 0) {
            // Nothing more to watch: the trip is over (and its pin may just have come off), so
            // let the widget go back to the saved trip.
            clear(context);
            Widgets.refreshAll(context);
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
        if (show(context, title, body, fresh)) p.edit().putString(KEY, key).apply();
    }

    /** Whether notification `id` is still up. News already swiped away isn't put back: posting
     *  it again would sound again, whatever setOnlyAlertOnce says. */
    static boolean showing(NotificationManager nm, int id) {
        for (StatusBarNotification n : nm.getActiveNotifications()) {
            if (n.getId() == id) return true;
        }
        return false;
    }

    /** False when it couldn't be shown, so it's still news next time. */
    private static boolean show(Context context, String title, String body, boolean fresh) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return false;
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return false;
        }
        if (!fresh && !showing(nm, NOTIFICATION)) return true;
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
        return true;
    }

    /** Shows the get-off alert once for each stop (with sound), or takes it away. */
    private static void getOff(Context context, String key, String title, String body) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        SharedPreferences p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        if (key.isEmpty()) {
            if (!p.getString(GET_OFF_KEY, "").isEmpty()) {
                p.edit().remove(GET_OFF_KEY).apply();
                nm.cancel(GET_OFF);
            }
            return;
        }
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return;
        }
        boolean fresh = !key.equals(p.getString(GET_OFF_KEY, ""));
        p.edit().putString(GET_OFF_KEY, key).apply();
        if (!fresh && !showing(nm, GET_OFF)) return;
        NotificationChannel channel = new NotificationChannel(GET_OFF_CHANNEL, "Get-off alerts", NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription("A few minutes before each stop where you get off the pinned trip's train");
        channel.enableVibration(true);
        channel.setVibrationPattern(new long[] { 0, 400, 200, 400, 200, 400 });
        nm.createNotificationChannel(channel);
        Intent open = new Intent(context, OpenPinned.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Notification n = new Notification.Builder(context, GET_OFF_CHANNEL)
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentTitle(title)
                .setContentText(body)
                .setStyle(new Notification.BigTextStyle().bigText(body))
                .setContentIntent(PendingIntent.getActivity(context, 1, open,
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE))
                .setOnlyAlertOnce(!fresh)
                .setCategory(Notification.CATEGORY_REMINDER)
                .setAutoCancel(true)
                .build();
        nm.notify(GET_OFF, n);
    }

    private static void clear(Context context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().remove(KEY).apply();
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIFICATION);
    }

    /** Looks again in about `seconds` (never when 0), replacing any earlier alarm. */
    private static void schedule(Context context, long seconds) {
        schedule(context, seconds, false);
    }

    /** As above; `onTime` asks for an exact alarm where the phone allows one. */
    private static void schedule(Context context, long seconds, boolean onTime) {
        AlarmManager alarms = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (alarms == null) return;
        PendingIntent pi = PendingIntent.getBroadcast(context, 0, new Intent(context, PinAlerts.class).setAction(ACTION),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        alarms.cancel(pi);
        if (seconds > 0) {
            long at = SystemClock.elapsedRealtime() + seconds * 1000L;
            // On time for the get-off alert where the phone allows exact alarms.
            boolean exact = onTime && (Build.VERSION.SDK_INT < 31 || alarms.canScheduleExactAlarms());
            try {
                if (exact) {
                    alarms.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi);
                    return;
                }
            } catch (SecurityException ignored) {
            }
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi);
        }
    }
}
