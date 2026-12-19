package au.trainplanner.rust;

import android.content.Context;

/** What the phone's accessibility settings say, for the app's own drawing. */
public final class Accessibility {
    private Accessibility() {}

    /** The phone's font size (Settings > Display > Font size), 1 for normal. */
    public static String fontScale(Context context) {
        return Float.toString(context.getResources().getConfiguration().fontScale);
    }
}
