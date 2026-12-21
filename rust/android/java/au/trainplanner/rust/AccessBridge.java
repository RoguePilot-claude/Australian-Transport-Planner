package au.trainplanner.rust;

import android.content.Context;

/** TalkBack for the app's own screens: switched off for now. Google Play Protect flags builds
 *  that carry the full bridge (it hands TalkBack virtual views through Android's accessibility
 *  classes), so this stands in for it: the same calls, all doing nothing, and Rust's side
 *  (src/access.rs) sends nothing while wanted() says "0".
 *
 *  The full bridge is kept in java-talkback/ for a public release; ATP_TALKBACK=1 ./build-apk.sh
 *  builds with it in place of this one. */
public final class AccessBridge {
    private AccessBridge() {}

    public static String wanted(Context context) { return "0"; }

    public static void update(Context context, String text) {}

    public static void announce(Context context, String text) {}
}
