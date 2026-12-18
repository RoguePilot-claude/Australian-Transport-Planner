package au.trainplanner.rust;

import android.widget.RemoteViews;

/**
 * Departure board, the large widget (4 × 3 or more): the next six trains on cards, or the
 * pinned trip step by step. See {@link TripWidgetBase} for what every size does.
 */
public class BoardWidget extends TripWidgetBase {
    @Override
    int layout() {
        return R.layout.widget_board;
    }

    @Override
    int rows() {
        return ROW_IDS.length;
    }

    @Override
    void drawTrains(RemoteViews views, String[] trains, WidgetLook look) {
        drawRows(views, trains, look, ROW_IDS);
    }

    @Override
    void drawPinned(RemoteViews views, String[] pinned, WidgetLook look) {
        drawPinnedCard(views, pinned, look);
    }
}
