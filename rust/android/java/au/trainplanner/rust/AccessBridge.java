package au.trainplanner.rust;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;
import android.view.ViewParent;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.util.ArrayList;
import java.util.List;

/** TalkBack for the app's own screens. Slint draws them itself and tells Android nothing about
 *  them, so the Rust side (src/access.rs) sends a list of what's on screen, and this hands it
 *  to TalkBack as virtual views of the window: TalkBack reads them, swipes move between them,
 *  and a double tap or a scroll goes back to Rust (nativeAction). */
public final class AccessBridge {
    private AccessBridge() {}

    /** One thing on screen, as src/access.rs encodes it. */
    private static final class Node {
        String kind;
        String label;
        String value;
        int x, y, w, h;
        int checked; // -1 not a check box, 0, 1
        boolean enabled;
        int parent; // -1: the window
        boolean selected;
        final List<Integer> kids = new ArrayList<>();
    }

    private static volatile List<Node> nodes = new ArrayList<>();
    private static volatile int generation;
    private static volatile View host;
    private static volatile boolean installed;
    // The virtual view TalkBack's focus is on (-1 none), and what it said, so the focus stays
    // on the same thing when the list is sent again.
    private static int focused = -1;
    private static String focusedKey = "";

    private static native void nativeAction(int generation, int index, int action);

    /** "1" while TalkBack or another spoken-feedback reader is on. Sets the bridge up the first
     *  time it is. */
    public static String wanted(Context context) {
        AccessibilityManager am = (AccessibilityManager) context.getSystemService(Context.ACCESSIBILITY_SERVICE);
        boolean on = false;
        if (am != null && am.isEnabled()) {
            on = am.isTouchExplorationEnabled();
            if (!on) {
                List<AccessibilityServiceInfo> spoken = am.getEnabledAccessibilityServiceList(AccessibilityServiceInfo.FEEDBACK_SPOKEN);
                on = spoken != null && !spoken.isEmpty();
            }
        }
        if (on && !installed && context instanceof Activity) {
            install((Activity) context);
        }
        return on ? "1" : "0";
    }

    private static void install(final Activity activity) {
        installed = true;
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    View view = activity.getWindow().getDecorView();
                    view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
                    view.setAccessibilityDelegate(new View.AccessibilityDelegate() {
                        @Override
                        public AccessibilityNodeProvider getAccessibilityNodeProvider(View h) {
                            return PROVIDER;
                        }
                    });
                    host = view;
                    contentChanged();
                } catch (Throwable t) {
                    installed = false;
                }
            }
        });
    }

    /** A new list from src/access.rs: "ATP-A11Y <generation>", then a line for each node. */
    public static void update(Context context, String text) {
        if (text == null) {
            return;
        }
        String[] lines = text.split("\n");
        if (lines.length == 0 || !lines[0].startsWith("ATP-A11Y ")) {
            return;
        }
        final int gen;
        int scrolledAt = -1;
        try {
            String[] head = lines[0].substring(9).trim().split(" ");
            gen = Integer.parseInt(head[0]);
            for (int i = 1; i < head.length; i++) {
                if (head[i].startsWith("scrolled=")) {
                    scrolledAt = Integer.parseInt(head[i].substring(9));
                }
            }
        } catch (NumberFormatException e) {
            return;
        }
        final int scrolled = scrolledAt;
        final List<Node> list = new ArrayList<>();
        for (int i = 1; i < lines.length; i++) {
            String[] f = lines[i].split("\t", -1);
            if (f.length < 10) {
                continue;
            }
            try {
                Node n = new Node();
                n.kind = f[0];
                n.label = f[1];
                n.value = f[2];
                n.x = Integer.parseInt(f[3]);
                n.y = Integer.parseInt(f[4]);
                n.w = Integer.parseInt(f[5]);
                n.h = Integer.parseInt(f[6]);
                n.checked = Integer.parseInt(f[7]);
                n.enabled = "1".equals(f[8]);
                n.parent = Integer.parseInt(f[9]);
                n.selected = f.length > 10 && "1".equals(f[10]);
                list.add(n);
            } catch (NumberFormatException e) {
                // A line that doesn't read is left out.
            }
        }
        for (int i = 0; i < list.size(); i++) {
            int p = list.get(i).parent;
            if (p >= 0 && p < list.size() && p != i) {
                list.get(p).kids.add(i);
            } else {
                list.get(i).parent = -1;
            }
        }
        View h = host;
        if (h == null) {
            nodes = list;
            generation = gen;
            return;
        }
        h.post(new Runnable() {
            @Override
            public void run() {
                nodes = list;
                generation = gen;
                // Keep TalkBack's focus on the same thing if it's still there.
                int keep = -1;
                if (focused >= 0) {
                    for (int i = 0; i < list.size(); i++) {
                        if (key(list.get(i)).equals(focusedKey)) {
                            keep = i;
                            break;
                        }
                    }
                }
                focused = keep;
                contentChanged();
                if (scrolled >= 0) {
                    send(scrolled, AccessibilityEvent.TYPE_VIEW_SCROLLED);
                }
            }
        });
    }

    /** Has TalkBack say {@code text} now: news that appears away from its focus. */
    public static void announce(Context context, final String text) {
        final View h = host;
        if (h == null || text == null || text.isEmpty()) {
            return;
        }
        h.post(new Runnable() {
            @Override
            public void run() {
                h.announceForAccessibility(text);
            }
        });
    }

    private static String key(Node n) {
        return n.kind + "\t" + n.label;
    }

    private static void contentChanged() {
        View h = host;
        if (h == null) {
            return;
        }
        try {
            AccessibilityEvent e = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
            e.setPackageName(h.getContext().getPackageName());
            e.setSource(h);
            ViewParent p = h.getParent();
            if (p != null) {
                p.requestSendAccessibilityEvent(h, e);
            }
        } catch (Throwable t) {
            // Nothing to tell.
        }
    }

    private static void send(int id, int type) {
        View h = host;
        List<Node> list = nodes;
        if (h == null || id < 0 || id >= list.size()) {
            return;
        }
        Node n = list.get(id);
        AccessibilityEvent e = AccessibilityEvent.obtain(type);
        e.setPackageName(h.getContext().getPackageName());
        e.setClassName(className(n.kind));
        e.setSource(h, id);
        e.setEnabled(n.enabled);
        e.setContentDescription(spoken(n));
        ViewParent p = h.getParent();
        if (p != null) {
            p.requestSendAccessibilityEvent(h, e);
        }
    }

    private static String className(String kind) {
        switch (kind) {
            case "button": return "android.widget.Button";
            case "tab": return "android.widget.Button";
            case "combo": return "android.widget.Spinner";
            case "check": return "android.widget.CheckBox";
            case "switch": return "android.widget.Switch";
            case "edit": return "android.widget.EditText";
            case "image": return "android.widget.ImageView";
            case "progress": return "android.widget.ProgressBar";
            case "scroll": return "android.widget.ScrollView";
            default: return "android.widget.TextView";
        }
    }

    /** What TalkBack says for it: the label, then a box's choice or what's typed in it. */
    private static String spoken(Node n) {
        if (n.value.isEmpty()) {
            return n.label;
        }
        if (n.label.isEmpty()) {
            return n.value;
        }
        return n.label + ", " + n.value;
    }

    private static boolean acts(Node n) {
        switch (n.kind) {
            case "button": case "tab": case "combo": case "check": case "switch": case "edit":
                return true;
            default:
                return false;
        }
    }

    private static final AccessibilityNodeProvider PROVIDER = new AccessibilityNodeProvider() {
        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
            View h = host;
            if (h == null) {
                return null;
            }
            List<Node> list = nodes;
            if (id == View.NO_ID) {
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(h);
                h.onInitializeAccessibilityNodeInfo(info);
                for (int i = 0; i < list.size(); i++) {
                    if (list.get(i).parent < 0) {
                        info.addChild(h, i);
                    }
                }
                return info;
            }
            if (id < 0 || id >= list.size()) {
                return null;
            }
            Node n = list.get(id);
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(h, id);
            info.setPackageName(h.getContext().getPackageName());
            info.setClassName(className(n.kind));
            if (n.parent >= 0) {
                info.setParent(h, n.parent);
            } else {
                info.setParent(h);
            }
            for (int k : n.kids) {
                info.addChild(h, k);
            }
            Rect inParent = new Rect(n.x, n.y, n.x + n.w, n.y + n.h);
            if (n.parent >= 0) {
                Node p = list.get(n.parent);
                inParent.offset(-p.x, -p.y);
            }
            info.setBoundsInParent(inParent);
            int[] at = new int[2];
            h.getLocationOnScreen(at);
            info.setBoundsInScreen(new Rect(at[0] + n.x, at[1] + n.y, at[0] + n.x + n.w, at[1] + n.y + n.h));
            info.setVisibleToUser(true);
            info.setEnabled(n.enabled);
            if ("text".equals(n.kind)) {
                info.setText(n.label);
            } else if ("edit".equals(n.kind)) {
                info.setText(n.value);
                info.setContentDescription(n.label);
                info.setEditable(true);
            } else if (!"scroll".equals(n.kind)) {
                info.setContentDescription(spoken(n));
            }
            info.setSelected(n.selected);
            if (acts(n) && n.enabled) {
                info.setClickable(true);
                info.setFocusable(true);
                info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
            }
            if (n.checked >= 0) {
                info.setCheckable(true);
                info.setChecked(n.checked == 1);
            }
            if ("scroll".equals(n.kind)) {
                // Only the ways it can go: at the end, TalkBack moves on past it instead.
                info.setScrollable(n.value.indexOf('f') >= 0 || n.value.indexOf('b') >= 0);
                if (n.value.indexOf('f') >= 0) {
                    info.addAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);
                }
                if (n.value.indexOf('b') >= 0) {
                    info.addAction(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD);
                }
            }
            if (id == focused) {
                info.setAccessibilityFocused(true);
                info.addAction(AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS);
            } else {
                info.addAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
            }
            return info;
        }

        @Override
        public boolean performAction(int id, int action, Bundle arguments) {
            View h = host;
            if (h == null) {
                return false;
            }
            if (id == View.NO_ID) {
                return h.performAccessibilityAction(action, arguments);
            }
            List<Node> list = nodes;
            if (id < 0 || id >= list.size()) {
                return false;
            }
            switch (action) {
                case AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS:
                    if (focused != id) {
                        int old = focused;
                        focused = id;
                        focusedKey = key(list.get(id));
                        if (old >= 0) {
                            send(old, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                        }
                        h.invalidate();
                        send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                    }
                    return true;
                case AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS:
                    if (focused == id) {
                        focused = -1;
                        focusedKey = "";
                        h.invalidate();
                        send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                    }
                    return true;
                case AccessibilityNodeInfo.ACTION_CLICK:
                    if (!acts(list.get(id)) || !list.get(id).enabled) {
                        return false;
                    }
                    act(id, 0);
                    send(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_FORWARD:
                    if (!"scroll".equals(list.get(id).kind) || list.get(id).value.indexOf('f') < 0) {
                        return false;
                    }
                    act(id, 1);
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD:
                    if (!"scroll".equals(list.get(id).kind) || list.get(id).value.indexOf('b') < 0) {
                        return false;
                    }
                    act(id, 2);
                    return true;
                default:
                    return false;
            }
        }
    };

    private static void act(int id, int action) {
        try {
            nativeAction(generation, id, action);
        } catch (Throwable t) {
            // The Rust library isn't loaded in this process: nothing to do.
        }
    }
}
