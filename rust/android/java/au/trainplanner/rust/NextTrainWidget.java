package au.trainplanner.rust;

import android.view.View;
import android.widget.RemoteViews;

/**
 * Next train, the small widget (2 × 1 or more): the next train's time, big, with how long
 * until it leaves, when it gets in and the train after; or, while a trip is pinned, when it
 * leaves or gets in and what to do next. See {@link TripWidgetBase} for what every size does.
 */
public class NextTrainWidget extends TripWidgetBase {
    @Override
    int layout() {
        return R.layout.widget_next;
    }

    @Override
    int rows() {
        return 2;
    }

    @Override
    boolean showsPinnedTag() {
        return false;
    }

    @Override
    void drawTrains(RemoteViews views, String[] trains, WidgetLook look) {
        // depart, arrive, badge, label, detail, tone
        String[] f = part(trains, 0, "").split("\u001f", -1);
        String tone = part(f, 5, "");
        views.setTextViewText(R.id.widget_next_time, part(f, 0, ""));
        views.setTextColor(R.id.widget_next_time, look.ink);
        views.setTextViewText(R.id.widget_next_badge, look.text(part(f, 2, "")));
        badge(views, R.id.widget_next_badge, tone, look);
        String detail = part(f, 4, "");
        views.setTextViewText(R.id.widget_next_arrive, "→ " + part(f, 1, "") + (detail.isEmpty() ? "" : " · " + detail));
        views.setTextColor(R.id.widget_next_arrive, TripWidgetBase.detailColour(tone, look));
        String after = trains.length > 1 ? part(trains[1].split("\u001f", -1), 0, "") : "";
        views.setTextViewText(R.id.widget_next_then, after.isEmpty() ? "" : "Then " + after);
        views.setTextColor(R.id.widget_next_then, look.faint);
        views.setViewVisibility(R.id.widget_next_then, after.isEmpty() ? View.GONE : View.VISIBLE);
    }

    @Override
    void drawPinned(RemoteViews views, String[] f, WidgetLook look) {
        String tone = part(f, 5, "");
        views.setTextViewText(R.id.widget_pin_badge, look.text(part(f, 0, "")));
        badge(views, R.id.widget_pin_badge, tone, look);
        String broken = part(f, 6, "");
        String step = part(f, 2, "");
        // When the trip no longer works, the warning takes the step's place.
        views.setTextViewText(R.id.widget_pin_step, look.text(step));
        views.setTextColor(R.id.widget_pin_step, look.ink);
        views.setInt(R.id.widget_pin_step, "setBackgroundResource", look.row());
        views.setViewVisibility(R.id.widget_pin_step, step.isEmpty() || !broken.isEmpty() ? View.GONE : View.VISIBLE);
        drawBroken(views, broken, "Tap for a new way.");
    }
}
