package au.trainplanner.rust;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.SystemClock;
import android.text.Html;
import android.text.TextUtils;
import android.view.View;
import android.widget.RemoteViews;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * What every size of home-screen widget does: the trip you've pinned while there is one;
 * otherwise the next trains for a saved trip (chosen in Settings, the first by default), in
 * the colours of the look chosen in Settings. Worked out by the app's Rust code with its
 * planning choices and live delays when an API key is set. ⇄ flips a saved trip to the way
 * back (on every widget), ↻ refreshes, a tap opens the app (on the Current tab while a trip
 * is pinned, through OpenPinned). Android refreshes a widget every 30 minutes at most, so
 * while a pinned trip is close or under way the Rust side asks for a redraw sooner and an
 * alarm (not an exact one) sets it off.
 *
 * <p>Each size has its own layout with the same ids for what they share (the top line, the
 * warning, the message, the footer, the background and the red border) and draws its trains
 * and the pinned trip in {@link #drawTrains} and {@link #drawPinned}.
 */
abstract class TripWidgetBase extends AppWidgetProvider {
    static final String ACTION_REFRESH = "au.trainplanner.rust.widget.REFRESH";
    /** The alarm's redraw, which doesn't show "Updating…" every minute. */
    static final String ACTION_TICK = "au.trainplanner.rust.widget.TICK";
    static final String ACTION_FLIP = "au.trainplanner.rust.widget.FLIP";
    private static final String PREFS = "widget";
    private static final String REVERSE = "reverse";

    /** The ids of each train's card on the Next trains and Departure board widgets: the card,
     *  then its departure, arrival, badge, label and detail. */
    static final int[][] ROW_IDS = {
        {R.id.widget_row1, R.id.widget_row1_time, R.id.widget_row1_arrive, R.id.widget_row1_badge, R.id.widget_row1_label, R.id.widget_row1_detail},
        {R.id.widget_row2, R.id.widget_row2_time, R.id.widget_row2_arrive, R.id.widget_row2_badge, R.id.widget_row2_label, R.id.widget_row2_detail},
        {R.id.widget_row3, R.id.widget_row3_time, R.id.widget_row3_arrive, R.id.widget_row3_badge, R.id.widget_row3_label, R.id.widget_row3_detail},
        {R.id.widget_row4, R.id.widget_row4_time, R.id.widget_row4_arrive, R.id.widget_row4_badge, R.id.widget_row4_label, R.id.widget_row4_detail},
        {R.id.widget_row5, R.id.widget_row5_time, R.id.widget_row5_arrive, R.id.widget_row5_badge, R.id.widget_row5_label, R.id.widget_row5_detail},
        {R.id.widget_row6, R.id.widget_row6_time, R.id.widget_row6_arrive, R.id.widget_row6_badge, R.id.widget_row6_label, R.id.widget_row6_detail},
    };

    /** This size's layout. */
    abstract int layout();

    /** How many trains this size has room for. */
    abstract int rows();

    /** Fills in the trains: `trains` holds one item per train, its fields split by U+001F
     *  (depart, arrive, badge, label, detail, tone). */
    abstract void drawTrains(RemoteViews views, String[] trains, WidgetLook look);

    /** Fills in the pinned trip, whose fields are badge, times, step, then, label, tone and
     *  why it no longer works (empty while it does). */
    abstract void drawPinned(RemoteViews views, String[] pinned, WidgetLook look);

    /** Whether the "PINNED" tag fits on the top line. */
    boolean showsPinnedTag() {
        return true;
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        refresh(context, ids, false);
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent.getAction();
        if (ACTION_REFRESH.equals(action)) {
            refresh(context, ids(context), false);
        } else if (ACTION_TICK.equals(action)) {
            refresh(context, ids(context), true);
        } else if (ACTION_FLIP.equals(action)) {
            SharedPreferences p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
            p.edit().putBoolean(REVERSE, !p.getBoolean(REVERSE, false)).apply();
            // One way round for every widget, whichever was tapped.
            Widgets.refreshAll(context);
        } else {
            super.onReceive(context, intent);
        }
    }

    private int[] ids(Context context) {
        return AppWidgetManager.getInstance(context).getAppWidgetIds(new ComponentName(context, getClass()));
    }

    /** Counts redraws for each size, so one that finishes late doesn't cover a newer one. */
    private static final ConcurrentHashMap<String, AtomicInteger> DRAWS = new ConcurrentHashMap<>();

    private void refresh(Context context, int[] ids, boolean quiet) {
        if (ids.length == 0) return;
        final Context app = context.getApplicationContext();
        final AppWidgetManager manager = AppWidgetManager.getInstance(app);
        // Show that it's working straight away; loading the timetable can take a few seconds.
        if (!quiet) {
            RemoteViews busy = new RemoteViews(app.getPackageName(), layout());
            busy.setTextViewText(R.id.widget_footer, "Updating…");
            busy.setTextViewText(R.id.widget_refresh, "…");
            for (int id : ids) manager.partiallyUpdateAppWidget(id, busy);
        }
        final PendingResult pending = goAsync();
        final AtomicInteger draws = DRAWS.computeIfAbsent(getClass().getName(), k -> new AtomicInteger());
        final int mine = draws.incrementAndGet();
        new Thread(() -> {
            try {
                RemoteViews views = build(app);
                // A newer redraw (say, a trip just pinned) started meanwhile: let it win.
                synchronized (draws) {
                    if (mine != draws.get()) return;
                    for (int id : ids) manager.updateAppWidget(id, views);
                }
            } catch (Throwable t) {
                // Anything thrown on this thread would end the whole app; the widget keeps
                // what it showed and tries again at its next refresh.
                android.util.Log.w("trainplanner", "widget: " + t);
            } finally {
                pending.finish();
            }
        }, "trip-widget").start();
    }

    private PendingIntent broadcast(Context context, String action, int code) {
        return PendingIntent.getBroadcast(context, code, new Intent(context, getClass()).setAction(action),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static boolean night(Context context) {
        return (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
    }

    private RemoteViews build(Context context) {
        RemoteViews views = new RemoteViews(context.getPackageName(), layout());
        Intent open = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (open != null) {
            views.setOnClickPendingIntent(R.id.widget_root,
                    PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        views.setOnClickPendingIntent(R.id.widget_refresh, broadcast(context, ACTION_REFRESH, 1));
        views.setOnClickPendingIntent(R.id.widget_flip, broadcast(context, ACTION_FLIP, 2));

        String text = null;
        WidgetLook look = WidgetLook.FALLBACK;
        if (Widgets.loadRust()) {
            String dir = context.getFilesDir().getAbsolutePath();
            boolean reverse = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(REVERSE, false);
            try {
                look = new WidgetLook(Widgets.nativeLook(dir, night(context)));
            } catch (Throwable t) {
                Widgets.failed(t);
            }
            try {
                text = Widgets.nativeView(dir, reverse, rows());
            } catch (Throwable t) {
                Widgets.failed(t);
            }
        }
        if (text == null) {
            text = "ATP\u001e\u001e0\u001e\u001e0\u001emessage\u001eCouldn't work out the trains: " + Widgets.loadError();
        }
        String[] parts = text.split("\u001e", -1);

        // The look: background, the top line and the small print.
        views.setInt(R.id.widget_root, "setBackgroundResource", look.background());
        views.setImageViewResource(R.id.widget_frame, look.brokenFrame());
        views.setViewVisibility(R.id.widget_frame, View.GONE);
        views.setTextColor(R.id.widget_title, look.title);
        views.setTextColor(R.id.widget_flip, look.button);
        views.setTextColor(R.id.widget_refresh, look.button);
        views.setTextViewText(R.id.widget_refresh, "↻");
        views.setTextColor(R.id.widget_footer, look.footer);
        views.setTextColor(R.id.widget_message, look.ink);
        views.setTextColor(R.id.widget_warning, look.late);

        views.setTextViewText(R.id.widget_title, look.text(part(parts, 0, "ATP")));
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
        boolean tag = kind.equals("pinned") && showsPinnedTag();
        views.setViewVisibility(R.id.widget_pinned_tag, tag ? View.VISIBLE : View.GONE);
        if (tag) {
            views.setTextViewText(R.id.widget_pinned_tag, "PINNED");
            badge(views, R.id.widget_pinned_tag, "", look);
        }
        if (kind.equals("trains")) {
            String[] trains = new String[Math.max(0, parts.length - 6)];
            System.arraycopy(parts, 6, trains, 0, trains.length);
            drawTrains(views, trains, look);
        } else if (kind.equals("pinned")) {
            String[] f = part(parts, 6, "").split("\u001f", -1);
            drawPinned(views, f, look);
            if (!part(f, 6, "").isEmpty()) {
                // The trip no longer works: a red border round the widget.
                views.setViewVisibility(R.id.widget_frame, View.VISIBLE);
            }
        } else {
            views.setTextViewText(R.id.widget_message, part(parts, 6, ""));
        }
        return views;
    }

    static String part(String[] parts, int i, String otherwise) {
        return i < parts.length ? parts[i] : otherwise;
    }

    /** A badge in the look's colours, for a tone ("good", "late", "bad" or "" for none). */
    static void badge(RemoteViews views, int id, String tone, WidgetLook look) {
        views.setInt(id, "setBackgroundResource", look.pill(tone));
        views.setTextColor(id, look.tone(tone));
    }

    /** Small print in the tone's colour when there's live news, else faint. */
    static int detailColour(String tone, WidgetLook look) {
        return tone.isEmpty() ? look.faint : look.tone(tone);
    }

    /** The trains on cards, one per row of `rows` (ids as in {@link #ROW_IDS}); rows left
     *  over are hidden. */
    static void drawRows(RemoteViews views, String[] trains, WidgetLook look, int[][] rows) {
        for (int i = 0; i < rows.length; i++) {
            int[] r = rows[i];
            if (i >= trains.length) {
                views.setViewVisibility(r[0], View.GONE);
                continue;
            }
            // depart, arrive, badge, label, detail, tone
            String[] f = trains[i].split("\u001f", -1);
            String tone = part(f, 5, "");
            views.setViewVisibility(r[0], View.VISIBLE);
            views.setInt(r[0], "setBackgroundResource", look.row());
            views.setTextViewText(r[1], part(f, 0, ""));
            views.setTextColor(r[1], look.ink);
            views.setTextViewText(r[2], "→ " + part(f, 1, ""));
            views.setTextColor(r[2], look.faint);
            views.setTextViewText(r[3], look.text(part(f, 2, "")));
            badge(views, r[3], tone, look);
            views.setTextViewText(r[4], look.text(part(f, 3, "")));
            views.setTextColor(r[4], look.label);
            views.setTextViewText(r[5], part(f, 4, ""));
            views.setTextColor(r[5], detailColour(tone, look));
        }
    }

    /** The pinned trip in full, as the Next trains and Departure board widgets show it. */
    static void drawPinnedCard(RemoteViews views, String[] f, WidgetLook look) {
        String tone = part(f, 5, "");
        views.setTextViewText(R.id.widget_pin_badge, look.text(part(f, 0, "")));
        badge(views, R.id.widget_pin_badge, tone, look);
        views.setTextViewText(R.id.widget_pin_times, part(f, 1, ""));
        views.setTextColor(R.id.widget_pin_times, look.faint);
        String step = part(f, 2, "");
        views.setTextViewText(R.id.widget_pin_step, look.text(step));
        views.setTextColor(R.id.widget_pin_step, look.ink);
        views.setInt(R.id.widget_pin_step, "setBackgroundResource", look.row());
        views.setViewVisibility(R.id.widget_pin_step, step.isEmpty() ? View.GONE : View.VISIBLE);
        String then = part(f, 3, "");
        views.setTextViewText(R.id.widget_pin_then, then);
        views.setTextColor(R.id.widget_pin_then, look.faint);
        views.setViewVisibility(R.id.widget_pin_then, then.isEmpty() ? View.GONE : View.VISIBLE);
        views.setTextViewText(R.id.widget_pin_label, part(f, 4, ""));
        views.setTextColor(R.id.widget_pin_label, detailColour(tone, look));
        drawBroken(views, part(f, 6, ""), "Tap to see the best new way.");
    }

    /** The loud warning when the pinned trip no longer works (`broken` says why), or none. */
    static void drawBroken(RemoteViews views, String broken, String after) {
        views.setViewVisibility(R.id.widget_pin_broken, broken.isEmpty() ? View.GONE : View.VISIBLE);
        views.setTextViewText(R.id.widget_pin_broken, broken.isEmpty() ? ""
                : Html.fromHtml("<b>⚠ This trip needs a new plan</b><br>" + TextUtils.htmlEncode(broken) + ".<br>" + after,
                        Html.FROM_HTML_MODE_LEGACY));
    }

    /** Redraws this size in about `seconds` (none when 0), replacing any earlier alarm. */
    private void scheduleRefresh(Context context, long seconds) {
        AlarmManager alarms = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (alarms == null) return;
        PendingIntent pi = broadcast(context, ACTION_TICK, 3);
        alarms.cancel(pi);
        if (seconds > 0) {
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + seconds * 1000L, pi);
        }
    }
}
