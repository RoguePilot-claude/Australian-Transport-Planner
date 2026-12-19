package au.trainplanner.rust;

import android.content.Context;
import android.content.Intent;
import android.provider.CalendarContract;

/**
 * Passes a planned trip on, as AT Mobile and the Translink app do: as text to send with any
 * app (Share), or as a new event for the phone's calendar app to save (Calendar). Both hand
 * over to another app, which asks before anything is sent or saved.
 */
public final class Share {
    private Share() {}

    /** Opens the phone's share sheet with the trip as text. */
    public static void text(Context context, String text) {
        Intent send = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text);
        Intent chooser = Intent.createChooser(send, "Share trip").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        context.startActivity(chooser);
    }

    /** Opens the calendar app on a new event: fields split by U+001F, title, description,
     *  place, begin and end (milliseconds since 1970). */
    public static void calendar(Context context, String fields) {
        String[] f = fields.split("\u001f", -1);
        if (f.length < 5) return;
        Intent add = new Intent(Intent.ACTION_INSERT)
                .setData(CalendarContract.Events.CONTENT_URI)
                .putExtra(CalendarContract.Events.TITLE, f[0])
                .putExtra(CalendarContract.Events.DESCRIPTION, f[1])
                .putExtra(CalendarContract.Events.EVENT_LOCATION, f[2])
                .putExtra(CalendarContract.EXTRA_EVENT_BEGIN_TIME, Long.parseLong(f[3]))
                .putExtra(CalendarContract.EXTRA_EVENT_END_TIME, Long.parseLong(f[4]))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        context.startActivity(add);
    }
}
