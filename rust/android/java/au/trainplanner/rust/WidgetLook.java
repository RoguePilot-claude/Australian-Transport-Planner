package au.trainplanner.rust;

import android.graphics.Color;
import java.util.Locale;

/**
 * The widgets' colours in the look chosen in Settings, as the Rust side gives them
 * (trainplanner_core::look::widget_look), with the drawables that go with them.
 */
final class WidgetLook {
    final String key;
    final int title, ink, label, faint, button, footer, plain, good, late, bad;
    final boolean caps;

    /** The widget as it first was, dark, for when the Rust side can't be reached. */
    static final WidgetLook FALLBACK = new WidgetLook(
            "dark\u001f#FFFFFFFF\u001f#FFFFFFFF\u001f#F2FFFFFF\u001f#A6FFFFFF\u001f#B3FFFFFF\u001f#80FFFFFF"
                    + "\u001f#FF64B5F6\u001f#FF81C784\u001f#FFFFB74D\u001f#FFEF9A9A\u001f0");

    WidgetLook(String encoded) {
        String[] f = encoded.split("\u001f", -1);
        if (f.length < 12) throw new IllegalArgumentException("look: " + encoded);
        key = f[0];
        title = Color.parseColor(f[1]);
        ink = Color.parseColor(f[2]);
        label = Color.parseColor(f[3]);
        faint = Color.parseColor(f[4]);
        button = Color.parseColor(f[5]);
        footer = Color.parseColor(f[6]);
        plain = Color.parseColor(f[7]);
        good = Color.parseColor(f[8]);
        late = Color.parseColor(f[9]);
        bad = Color.parseColor(f[10]);
        caps = f[11].equals("1");
    }

    /** `s` in capitals in the Departure Board look, as on a station's board. */
    String text(String s) {
        return caps ? s.toUpperCase(Locale.ROOT) : s;
    }

    /** The colour for a tone from the Rust side: "good", "late" or "bad"; plain otherwise. */
    int tone(String tone) {
        switch (tone) {
            case "good": return good;
            case "late": return late;
            case "bad": return bad;
            default: return plain;
        }
    }

    /** The outline and fill behind a badge, for a tone. */
    int pill(String tone) {
        switch (tone) {
            case "good": return R.drawable.widget_pill_green;
            case "late": return R.drawable.widget_pill_amber;
            case "bad": return R.drawable.widget_pill_red;
            default:
                switch (key) {
                    case "board": return R.drawable.widget_pill_amber;
                    case "mapfirst": return R.drawable.widget_pill_teal;
                    case "aurora": return R.drawable.widget_pill_mint;
                    case "purple": return R.drawable.widget_pill_violet;
                    case "rusty": return R.drawable.widget_pill_rust;
                    case "auckland": return R.drawable.widget_pill_ocean;
                    case "sydney": return R.drawable.widget_pill_navy;
                    case "queensland": case "qldnight": return R.drawable.widget_pill_orange;
                    default: return R.drawable.widget_pill_blue;
                }
        }
    }

    /** The widget's background. */
    int background() {
        switch (key) {
            case "navy": return R.drawable.widget_bg_navy;
            case "board": return R.drawable.widget_bg_board;
            case "mapfirst": return R.drawable.widget_bg_mapfirst;
            case "aurora": return R.drawable.widget_bg_aurora;
            case "purple": return R.drawable.widget_bg_purple;
            case "rusty": return R.drawable.widget_bg_rusty;
            case "auckland": return R.drawable.widget_bg_auckland;
            case "sydney": return R.drawable.widget_bg_sydney;
            case "queensland": return R.drawable.widget_bg_queensland;
            case "qldnight": return R.drawable.widget_bg_qldnight;
            case "light": return R.drawable.widget_bg_light;
            default: return R.drawable.widget_bg_dark;
        }
    }

    /** The card each train, and the pinned trip's next step, sits on. */
    int row() {
        switch (key) {
            case "navy": return R.drawable.widget_row_navy;
            case "board": return R.drawable.widget_row_board;
            case "mapfirst": return R.drawable.widget_row_mapfirst;
            case "aurora": return R.drawable.widget_row_aurora;
            case "purple": return R.drawable.widget_row_purple;
            case "rusty": return R.drawable.widget_row_rusty;
            case "auckland": return R.drawable.widget_row_auckland;
            case "sydney": return R.drawable.widget_row_sydney;
            case "queensland": return R.drawable.widget_row_queensland;
            case "qldnight": return R.drawable.widget_row_qldnight;
            case "light": return R.drawable.widget_row_light;
            default: return R.drawable.widget_row_dark;
        }
    }

    /** The thick red border round a widget whose pinned trip no longer works. */
    int brokenFrame() {
        return key.equals("board") ? R.drawable.widget_frame_broken_square : R.drawable.widget_frame_broken;
    }
}
