package au.trainplanner.rust;

import android.content.Context;

/** What the phone's accessibility settings say, for the app's own drawing. */
public final class Accessibility {
    private Accessibility() {}

    /** The phone's font size (Settings > Display > Font size), 1 for normal. */
    public static String fontScale(Context context) {
        return Float.toString(context.getResources().getConfiguration().fontScale);
    }

    /** "1" while the phone is in dark mode, for Dark mode > Follow the phone. */
    public static String nightMode(Context context) {
        int mode = context.getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_NIGHT_MASK;
        return mode == android.content.res.Configuration.UI_MODE_NIGHT_YES ? "1" : "0";
    }
}
