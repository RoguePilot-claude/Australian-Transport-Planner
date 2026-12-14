package au.trainplanner.rust;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.SystemClock;
import android.view.View;
import android.widget.RemoteViews;

/**
 * Home-screen widget for the Rust app: the trip you've pinned, step by step, while there is
 * one; otherwise the next trains for a saved trip (chosen in Settings, the first by default).
 * Worked out by the app's Rust code with its planning choices and live delays when an API key
 * is set. ⇄ flips a saved trip to the way back, ↻ refreshes, a tap opens the app (on the
 * Current tab while a trip is pinned, through OpenPinned). Android
 * refreshes it every 30 minutes at most, so while a pinned trip is close or under way the Rust
 * side asks for a redraw sooner and an alarm (not an exact one) sets it off.
 */
public class TripWidget extends AppWidgetProvider {
    private static final String ACTION_REFRESH = "au.trainplanner.rust.widget.REFRESH";
    /** The alarm's redraw, which doesn't show "Updating…" every minute. */
    private static final String ACTION_TICK = "au.trainplanner.rust.widget.TICK";
    private static final String ACTION_FLIP = "au.trainplanner.rust.widget.FLIP";
    private static final String PREFS = "widget";
    private static final String REVERSE = "reverse";

    private static boolean loaded;
    private static String loadError;

    static synchronized boolean loadRust() {
        if (loaded) return true;
        try {
            System.loadLibrary("c++_shared");
            System.loadLibrary("trainplanner_android");
            loaded = true;
        } catch (Throwable t) {
            loadError = String.valueOf(t);
        }
        return loaded;
    }

    /** Lines from the Rust side: title, footer, "1"/"0" for ⇄, a warning that the timetable is
     *  out of date (or ""), the seconds until the next redraw ("0": none), the kind
     *  ("message", "trains" or "pinned"), then its items, split by U+001E; an item's fields are
     *  split by U+001F (see trainplanner_core::widget::WidgetView::encode). */
    private static native String nativeView(String dataDir, boolean reverse);

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        refresh(context, ids);
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent.getAction();
        if (ACTION_REFRESH.equals(action)) {
            refresh(context, ids(context));
        } else if (ACTION_TICK.equals(action)) {
            refresh(context, ids(context), true);
        } else if (ACTION_FLIP.equals(action)) {
            SharedPreferences p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
            p.edit().putBoolean(REVERSE, !p.getBoolean(REVERSE, false)).apply();
            refresh(context, ids(context));
        } else {
            super.onReceive(context, intent);
        }
    }

    /** Redraws every widget; the app calls this when saved trips, settings or the timetable change. */
    public static void refreshAll(Context context) {
        if (ids(context).length == 0) return;
        context.sendBroadcast(new Intent(context, TripWidget.class).setAction(ACTION_REFRESH));
    }

    private static int[] ids(Context context) {
        return AppWidgetManager.getInstance(context).getAppWidgetIds(new ComponentName(context, TripWidget.class));
    }

    private void refresh(Context context, int[] ids) {
        refresh(context, ids, false);
    }

    /** Counts redraws, so one that finishes late doesn't cover a newer one. */
    private static final java.util.concurrent.atomic.AtomicInteger DRAWS = new java.util.concurrent.atomic.AtomicInteger();

    private void refresh(Context context, int[] ids, boolean quiet) {
        if (ids.length == 0) return;
        final Context app = context.getApplicationContext();
        final AppWidgetManager manager = AppWidgetManager.getInstance(app);
        // Show that it's working straight away; loading the timetable can take a few seconds.
        if (!quiet) {
            RemoteViews busy = new RemoteViews(app.getPackageName(), R.layout.widget_trip);
            busy.setTextViewText(R.id.widget_footer, "Updating…");
            for (int id : ids) manager.partiallyUpdateAppWidget(id, busy);
        }
        final PendingResult pending = goAsync();
        final int mine = DRAWS.incrementAndGet();
        new Thread(() -> {
            try {
                RemoteViews views = build(app);
                // A newer redraw (say, a trip just pinned) started meanwhile: let it win.
                synchronized (DRAWS) {
                    if (mine != DRAWS.get()) return;
                    for (int id : ids) manager.updateAppWidget(id, views);
                }
            } finally {
                pending.finish();
            }
        }, "trip-widget").start();
    }

    private static PendingIntent broadcast(Context context, String action, int code) {
        return PendingIntent.getBroadcast(context, code, new Intent(context, TripWidget.class).setAction(action),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static RemoteViews build(Context context) {
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget_trip);
        Intent open = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (open != null) {
            views.setOnClickPendingIntent(R.id.widget_root,
                    PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        views.setOnClickPendingIntent(R.id.widget_refresh, broadcast(context, ACTION_REFRESH, 1));
        views.setOnClickPendingIntent(R.id.widget_flip, broadcast(context, ACTION_FLIP, 2));

        String text = null;
        if (loadRust()) {
            boolean reverse = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(REVERSE, false);
            try {
                text = nativeView(context.getFilesDir().getAbsolutePath(), reverse);
            } catch (Throwable t) {
                loadError = String.valueOf(t);
            }
        }
        if (text == null) {
            text = "Trains (Rust)\u001e\u001e0\u001e\u001e0\u001emessage\u001eCouldn't work out the trains: " + loadError;
        }
        String[] parts = text.split("\u001e", -1);
        views.setTextViewText(R.id.widget_title, part(parts, 0, "Trains (Rust)"));
        views.setTextViewText(R.id.widget_footer, part(parts, 1, ""));
        views.setViewVisibility(R.id.widget_flip, part(parts, 2, "0").equals("1") ? View.VISIBLE : View.GONE);
        String warning = part(parts, 3, "");
        views.setTextViewText(R.id.widget_warning, warning);
        views.setViewVisibility(R.id.widget_warning, warning.isEmpty() ? View.GONE : View.VISIBLE);
        long refreshIn = 0;
        try {
            refreshIn = Long.parseLong(part(parts, 4, "0"));
        } catch (NumberFormatException ignored) {
        }
        scheduleRefresh(context, refreshIn);

        String kind = part(parts, 5, "message");
        // A tap opens the app on the pinned trip while there is one.
        if (kind.equals("pinned")) {
            Intent pinned = new Intent(context, OpenPinned.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            views.setOnClickPendingIntent(R.id.widget_root,
                    PendingIntent.getActivity(context, 4, pinned, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        views.setViewVisibility(R.id.widget_message, kind.equals("message") ? View.VISIBLE : View.GONE);
        views.setViewVisibility(R.id.widget_trains, kind.equals("trains") ? View.VISIBLE : View.GONE);
        views.setViewVisibility(R.id.widget_pinned, kind.equals("pinned") ? View.VISIBLE : View.GONE);
        views.setViewVisibility(R.id.widget_pinned_tag, kind.equals("pinned") ? View.VISIBLE : View.GONE);
        if (!kind.equals("pinned")) {
            views.setInt(R.id.widget_root, "setBackgroundResource", R.drawable.widget_bg);
        }
        if (kind.equals("trains")) {
            int[][] rows = {
                {R.id.widget_row1, R.id.widget_row1_time, R.id.widget_row1_arrive, R.id.widget_row1_badge, R.id.widget_row1_label, R.id.widget_row1_detail},
                {R.id.widget_row2, R.id.widget_row2_time, R.id.widget_row2_arrive, R.id.widget_row2_badge, R.id.widget_row2_label, R.id.widget_row2_detail},
                {R.id.widget_row3, R.id.widget_row3_time, R.id.widget_row3_arrive, R.id.widget_row3_badge, R.id.widget_row3_label, R.id.widget_row3_detail},
            };
            for (int i = 0; i < rows.length; i++) {
                int[] r = rows[i];
                if (6 + i >= parts.length) {
                    views.setViewVisibility(r[0], View.GONE);
                    continue;
                }
                // depart, arrive, badge, label, detail, tone
                String[] f = parts[6 + i].split("\u001f", -1);
                views.setViewVisibility(r[0], View.VISIBLE);
                views.setTextViewText(r[1], part(f, 0, ""));
                views.setTextViewText(r[2], "→ " + part(f, 1, ""));
                views.setTextViewText(r[3], part(f, 2, ""));
                views.setTextViewText(r[4], part(f, 3, ""));
                views.setTextViewText(r[5], part(f, 4, ""));
                String tone = part(f, 5, "");
                tint(views, r[3], tone);
                views.setTextColor(r[5], tone.isEmpty() ? 0xA6FFFFFF : toneColour(tone));
            }
        } else if (kind.equals("pinned")) {
            // badge, times, step, then, label, tone, why it no longer works
            String[] f = part(parts, 6, "").split("\u001f", -1);
            String tone = part(f, 5, "");
            views.setTextViewText(R.id.widget_pin_badge, part(f, 0, ""));
            tint(views, R.id.widget_pin_badge, tone);
            views.setTextViewText(R.id.widget_pin_times, part(f, 1, ""));
            String step = part(f, 2, "");
            views.setTextViewText(R.id.widget_pin_step, step);
            views.setViewVisibility(R.id.widget_pin_step, step.isEmpty() ? View.GONE : View.VISIBLE);
            String then = part(f, 3, "");
            views.setTextViewText(R.id.widget_pin_then, then);
            views.setViewVisibility(R.id.widget_pin_then, then.isEmpty() ? View.GONE : View.VISIBLE);
            views.setTextViewText(R.id.widget_pin_label, part(f, 4, ""));
            views.setTextColor(R.id.widget_pin_label, tone.isEmpty() ? 0xA6FFFFFF : toneColour(tone));
            // The trip no longer works: a red border round the widget and a loud warning.
            String broken = part(f, 6, "");
            views.setViewVisibility(R.id.widget_pin_broken, broken.isEmpty() ? View.GONE : View.VISIBLE);
            views.setTextViewText(R.id.widget_pin_broken, broken.isEmpty() ? ""
                    : android.text.Html.fromHtml("<b>⚠ This trip needs a new plan</b><br>"
                            + android.text.TextUtils.htmlEncode(broken) + ".<br>Tap to see the best new way.",
                            android.text.Html.FROM_HTML_MODE_LEGACY));
            views.setInt(R.id.widget_root, "setBackgroundResource", broken.isEmpty() ? R.drawable.widget_bg : R.drawable.widget_bg_broken);
        } else {
            views.setTextViewText(R.id.widget_message, part(parts, 6, ""));
        }
        return views;
    }

    private static String part(String[] parts, int i, String otherwise) {
        return i < parts.length ? parts[i] : otherwise;
    }

    /** The colour for a tone from the Rust side: "good", "late" or "bad"; blue otherwise. */
    private static int toneColour(String tone) {
        switch (tone) {
            case "good": return 0xFF81C784;
            case "late": return 0xFFFFB74D;
            case "bad": return 0xFFEF9A9A;
            default: return 0xFF64B5F6;
        }
    }

    /** Colours a badge, its text and outline, for a tone. */
    private static void tint(RemoteViews views, int id, String tone) {
        int bg;
        switch (tone) {
            case "good": bg = R.drawable.widget_pill_green; break;
            case "late": bg = R.drawable.widget_pill_amber; break;
            case "bad": bg = R.drawable.widget_pill_red; break;
            default: bg = R.drawable.widget_pill_blue;
        }
        views.setInt(id, "setBackgroundResource", bg);
        views.setTextColor(id, toneColour(tone));
    }

    /** Redraws the widget in about `seconds` (none when 0), replacing any earlier alarm. */
    private static void scheduleRefresh(Context context, long seconds) {
        AlarmManager alarms = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (alarms == null) return;
        PendingIntent pi = broadcast(context, ACTION_TICK, 3);
        alarms.cancel(pi);
        if (seconds > 0) {
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + seconds * 1000L, pi);
        }
    }
}
