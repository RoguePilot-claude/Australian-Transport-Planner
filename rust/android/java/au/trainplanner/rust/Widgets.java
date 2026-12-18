package au.trainplanner.rust;

import android.appwidget.AppWidgetManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;

/**
 * What the home-screen widgets share: the app's Rust code, which works out what they show and
 * in which colours, and redrawing every widget of every size. The widgets themselves are
 * {@link NextTrainWidget} (small), {@link TripWidget} (the first, medium) and
 * {@link BoardWidget} (large), all drawn by {@link TripWidgetBase}.
 */
public final class Widgets {
    /** Every size, so a change redraws them all. */
    static final Class<?>[] SIZES = {NextTrainWidget.class, TripWidget.class, BoardWidget.class};

    private static boolean loaded;
    private static String loadError;

    private Widgets() {
    }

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

    static String loadError() {
        return loadError;
    }

    static void failed(Throwable t) {
        loadError = String.valueOf(t);
    }

    /** Lines from the Rust side: title, footer, "1"/"0" for ⇄, a warning that the timetable is
     *  out of date (or ""), the seconds until the next redraw ("0": none), the kind
     *  ("message", "trains" or "pinned"), then its items (at most `rows` trains), split by
     *  U+001E; an item's fields are split by U+001F (see
     *  trainplanner_core::widget::WidgetView::encode). */
    static native String nativeView(String dataDir, boolean reverse, int rows);

    /** The colours of the look chosen in Settings, split by U+001F (see
     *  trainplanner_core::look::WidgetLook::encode). `night`: the phone is in its dark
     *  colours, which two of the looks follow. */
    static native String nativeLook(String dataDir, boolean night);

    /** Redraws every widget; the app calls this when saved trips, settings, the look or the
     *  timetable change. */
    public static void refreshAll(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        for (Class<?> size : SIZES) {
            if (manager.getAppWidgetIds(new ComponentName(context, size)).length == 0) continue;
            context.sendBroadcast(new Intent(context, size).setAction(TripWidgetBase.ACTION_REFRESH));
        }
    }
}
