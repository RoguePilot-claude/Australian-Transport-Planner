package au.trainplanner.rust;

import android.widget.RemoteViews;

/**
 * Next trains, the medium widget (4 × 2, the first one the app had, so it keeps this name and
 * stays on home screens across updates): the next three trains on cards, or the pinned trip
 * step by step. See {@link TripWidgetBase} for what every size does.
 */
public class TripWidget extends TripWidgetBase {
    private static final int ROWS = 3;

    @Override
    int layout() {
        return R.layout.widget_trip;
    }

    @Override
    int rows() {
        return ROWS;
    }

    @Override
    void drawTrains(RemoteViews views, String[] trains, WidgetLook look) {
        int[][] rows = new int[ROWS][];
        System.arraycopy(ROW_IDS, 0, rows, 0, ROWS);
        drawRows(views, trains, look, rows);
    }

    @Override
    void drawPinned(RemoteViews views, String[] pinned, WidgetLook look) {
        drawPinnedCard(views, pinned, look);
    }
}
