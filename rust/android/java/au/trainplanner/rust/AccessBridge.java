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
import java.util.HashMap;
import java.util.List;

/** TalkBack for the app's own screens. Slint draws them itself and tells Android nothing about
 *  them, so the Rust side (src/access.rs) sends a list of what's on screen, and this hands it
 *  to TalkBack as virtual views of the window: TalkBack reads them, swipes move between them,
 *  and a double tap or a scroll goes back to Rust (nativeAction).
 *
 *  Each thing keeps its virtual view id from one list to the next (by what it is and where it
 *  sits), so after a scroll TalkBack's focus stays on it and carries on from there. */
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
        int parent; // index in the list; -1: the window
        boolean selected;
        boolean heading;
        boolean quiet; // a title saying the same as the box under it: TalkBack skips it
        int id; // the virtual view id
        final List<Integer> kids = new ArrayList<>();
    }

    /** One list from Rust, with its number and each virtual view id's place in it. */
    private static final class Snapshot {
        final List<Node> nodes;
        final int generation;
        final HashMap<Integer, Integer> byId = new HashMap<>();

        Snapshot(List<Node> nodes, int generation) {
            this.nodes = nodes;
            this.generation = generation;
            for (int i = 0; i < nodes.size(); i++) {
                byId.put(nodes.get(i).id, i);
            }
        }

        Node get(int id) {
            Integer i = byId.get(id);
            return i == null ? null : nodes.get(i);
        }

        int index(int id) {
            Integer i = byId.get(id);
            return i == null ? -1 : i;
        }
    }

    private static volatile Snapshot shown = new Snapshot(new ArrayList<Node>(), 0);
    private static volatile View host;
    private static volatile boolean installed;
    // Virtual view ids by what a thing is and where it sits, kept from list to list.
    private static final HashMap<String, Integer> ids = new HashMap<>();
    private static int nextId = 1;
    // The virtual view TalkBack's focus is on (NO_ID none).
    private static int focused = View.NO_ID;
    // After TalkBack came into a scrolling part from above or below and it was scrolled to its
    // top or end: that part's id and whether its first (or last) item takes the focus.
    private static int pendingScroll = View.NO_ID;
    private static boolean pendingFirst;

    private static native void nativeAction(int generation, int index, int action);

    /** "1" while TalkBack or another spoken-feedback reader is on. Sets the bridge up the first
     *  time it is. Asks the system each time rather than trusting a kept answer, which can be
     *  out of date after a dialog was over the app. */
    public static String wanted(Context context) {
        AccessibilityManager am = (AccessibilityManager) context.getSystemService(Context.ACCESSIBILITY_SERVICE);
        boolean on = false;
        if (am != null) {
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

    /** A new list from src/access.rs: "ATP-A11Y <generation>[ scrolled=<index>]", then a line
     *  for each node. */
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
                n.quiet = f.length > 11 && "1".equals(f[11]);
                n.heading = f.length > 12 && "1".equals(f[12]);
                list.add(n);
            } catch (NumberFormatException e) {
                // A line that doesn't read is left out.
            }
        }
        for (int i = 0; i < list.size(); i++) {
            int p = list.get(i).parent;
            if (p >= 0 && p < i) {
                list.get(p).kids.add(i);
            } else {
                list.get(i).parent = -1;
            }
        }
        final View h = host;
        if (h == null) {
            assignIds(list);
            shown = new Snapshot(list, gen);
            return;
        }
        h.post(new Runnable() {
            @Override
            public void run() {
                assignIds(list);
                Snapshot before = shown;
                Snapshot now = new Snapshot(list, gen);
                shown = now;
                if (focused != View.NO_ID && now.get(focused) == null) {
                    // What TalkBack was on has gone (a suggestion picked under To, say): move
                    // to the nearest thing before it that's still there (the To box), rather
                    // than leave TalkBack to start again at the top.
                    int was = before.index(focused);
                    focused = View.NO_ID;
                    // The same thing with new words ("in 4 min" that said "in 5 min"): it's
                    // new at the same place, of the same kind.
                    boolean placed = false;
                    if (was >= 0 && was < list.size()) {
                        Node same = list.get(was), old = before.nodes.get(was);
                        if (same.kind.equals(old.kind) && before.get(same.id) == null
                                && same.label.replaceAll("[0-9]", "").equals(old.label.replaceAll("[0-9]", ""))) {
                            focused = same.id;
                            placed = true;
                        }
                    }
                    for (int i = was - 1; !placed && i >= 0; i--) {
                        int id = before.nodes.get(i).id;
                        Node kept = now.get(id);
                        if (kept != null && !kept.quiet && !"scroll".equals(kept.kind)) {
                            focus(id);
                            placed = true;
                        }
                    }
                }
                contentChanged();
                if (scrolled >= 0 && scrolled < list.size()) {
                    int sid = list.get(scrolled).id;
                    send(sid, AccessibilityEvent.TYPE_VIEW_SCROLLED);
                    if (pendingScroll == sid) {
                        Node s = list.get(scrolled);
                        pendingScroll = View.NO_ID;
                        if (!s.kids.isEmpty()) {
                            int to = s.kids.get(pendingFirst ? 0 : s.kids.size() - 1);
                            focus(list.get(to).id);
                        }
                    }
                }
            }
        });
    }

    /** Gives each node the id it had in the last list: by its kind and label, its scrolling
     *  part's, and how many before it share them. Runs on Android's thread. */
    private static void assignIds(List<Node> list) {
        if (ids.size() > 5000) {
            ids.clear(); // countdowns and clocks make new labels all day
        }
        HashMap<String, Integer> seen = new HashMap<>();
        String[] keys = new String[list.size()];
        for (int i = 0; i < list.size(); i++) {
            Node n = list.get(i);
            String base = n.kind + "\t" + n.label + "\t" + (n.parent >= 0 ? keys[n.parent] : "");
            Integer count = seen.get(base);
            count = count == null ? 0 : count + 1;
            seen.put(base, count);
            keys[i] = base + "#" + count;
            Integer id = ids.get(keys[i]);
            if (id == null) {
                id = nextId++;
                ids.put(keys[i], id);
            }
            n.id = id;
        }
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
                if (!on(h)) {
                    return;
                }
                try {
                    h.announceForAccessibility(text);
                } catch (IllegalStateException e) {
                    // TalkBack was turned off just now.
                }
            }
        });
    }

    /** Tells TalkBack the window's views changed, all of them, so it reads them again rather
     *  than keeping what it read before (old places after a scroll). */
    private static void contentChanged() {
        View h = host;
        if (h == null) {
            return;
        }
        try {
            AccessibilityEvent e = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
            e.setPackageName(h.getContext().getPackageName());
            e.setSource(h);
            e.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
            deliver(h, e);
        } catch (Throwable t) {
            // Nothing to tell.
        }
    }

    private static void send(int id, int type) {
        View h = host;
        Node n = shown.get(id);
        if (h == null || n == null) {
            return;
        }
        AccessibilityEvent e = AccessibilityEvent.obtain(type);
        e.setPackageName(h.getContext().getPackageName());
        e.setClassName(className(n.kind));
        e.setSource(h, id);
        e.setEnabled(n.enabled);
        e.setContentDescription(spoken(n));
        deliver(h, e);
    }

    /** Whether Android's accessibility is on now. While TalkBack shuts down it's already off,
     *  and sending it an event then stops the app. */
    private static boolean on(View h) {
        AccessibilityManager am = (AccessibilityManager) h.getContext().getSystemService(Context.ACCESSIBILITY_SERVICE);
        return am != null && am.isEnabled();
    }

    /** Sends {@code e} for the window, only while accessibility is on. */
    private static void deliver(View h, AccessibilityEvent e) {
        if (!on(h)) {
            return;
        }
        ViewParent p = h.getParent();
        if (p == null) {
            return;
        }
        try {
            p.requestSendAccessibilityEvent(h, e);
        } catch (IllegalStateException ex) {
            // Turned off between the check and the send.
        }
    }

    /** Puts TalkBack's focus on {@code id}. */
    private static void focus(int id) {
        View h = host;
        if (h == null || focused == id) {
            return;
        }
        int old = focused;
        focused = id;
        if (old != View.NO_ID) {
            send(old, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
        }
        h.invalidate();
        send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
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
        if ("scroll".equals(n.kind) || n.value.isEmpty()) {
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

    /** The scrolling part holding the node at {@code index}, or -1. */
    private static int scrollOf(List<Node> list, int index) {
        int p = list.get(index).parent;
        while (p >= 0 && !"scroll".equals(list.get(p).kind)) {
            p = list.get(p).parent;
        }
        return p;
    }

    private static boolean within(List<Node> list, int index, int scroll) {
        for (int p = list.get(index).parent; p >= 0; p = list.get(p).parent) {
            if (p == scroll) {
                return true;
            }
        }
        return false;
    }

    private static final AccessibilityNodeProvider PROVIDER = new AccessibilityNodeProvider() {
        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
            View h = host;
            if (h == null) {
                return null;
            }
            Snapshot snap = shown;
            List<Node> list = snap.nodes;
            if (id == View.NO_ID) {
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(h);
                h.onInitializeAccessibilityNodeInfo(info);
                for (Node n : list) {
                    if (n.parent < 0) {
                        info.addChild(h, n.id);
                    }
                }
                return info;
            }
            Node n = snap.get(id);
            if (n == null) {
                return null;
            }
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(h, id);
            info.setPackageName(h.getContext().getPackageName());
            info.setClassName(className(n.kind));
            if (n.parent >= 0) {
                info.setParent(h, list.get(n.parent).id);
            } else {
                info.setParent(h);
            }
            for (int k : n.kids) {
                info.addChild(h, list.get(k).id);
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
            if (n.quiet) {
                info.setImportantForAccessibility(false);
            }
            if ("text".equals(n.kind)) {
                info.setText(n.label);
                // A section's title: TalkBack's headings navigation stops on it.
                if (n.heading && android.os.Build.VERSION.SDK_INT >= 28) {
                    info.setHeading(true);
                }
            } else if ("edit".equals(n.kind)) {
                // TalkBack doesn't read a description on a box with something typed in it, so
                // its name goes in as the hint: "Flinders Street, From, edit box".
                info.setText(n.value.isEmpty() ? null : n.value);
                info.setHintText(n.label);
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
                boolean on = n.value.indexOf('f') >= 0, back = n.value.indexOf('b') >= 0;
                info.setScrollable(on || back);
                if (on) {
                    info.addAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);
                }
                if (back) {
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
            Snapshot snap = shown;
            List<Node> list = snap.nodes;
            int index = snap.index(id);
            if (index < 0) {
                return false;
            }
            Node n = list.get(index);
            switch (action) {
                case AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS: {
                    int from = snap.index(focused);
                    if (enteredScroll(snap, from, index)) {
                        // Moving on to the part's first (or last) thing once it has scrolled:
                        // nothing is said for this one in between.
                        focused = id;
                    } else {
                        focus(id);
                    }
                    return true;
                }
                case AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS:
                    if (focused == id) {
                        focused = View.NO_ID;
                        h.invalidate();
                        send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                    }
                    return true;
                case AccessibilityNodeInfo.ACTION_CLICK:
                    if (!acts(n) || !n.enabled) {
                        return false;
                    }
                    act(snap, index, 0);
                    send(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_FORWARD:
                    if (!"scroll".equals(n.kind) || n.value.indexOf('f') < 0) {
                        return false;
                    }
                    act(snap, index, 1);
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD:
                    if (!"scroll".equals(n.kind) || n.value.indexOf('b') < 0) {
                        return false;
                    }
                    act(snap, index, 2);
                    return true;
                default:
                    return false;
            }
        }
    };

    /** TalkBack's focus moved from {@code from} to {@code to}. Coming into a scrolled part from
     *  above (or below), its focus lands on the first (or last) thing showing, part way down:
     *  scroll the part to its top (or end) and put the focus on its first (or last) thing, as
     *  reading the page from the top (or the bottom) would. */
    private static boolean enteredScroll(Snapshot snap, int from, int to) {
        List<Node> list = snap.nodes;
        int s = scrollOf(list, to);
        if (s < 0 || from < 0 || within(list, from, s)) {
            return false;
        }
        Node part = list.get(s);
        Node was = list.get(from);
        if (part.kids.isEmpty()) {
            return false;
        }
        boolean fromAbove = was.y + was.h <= part.y + 2;
        boolean fromBelow = was.y >= part.y + part.h - 2;
        if (fromAbove && part.value.indexOf('b') >= 0 && to == part.kids.get(0)) {
            pendingScroll = part.id;
            pendingFirst = true;
            act(snap, s, 3);
            return true;
        } else if (fromBelow && part.value.indexOf('f') >= 0 && to == part.kids.get(part.kids.size() - 1)) {
            pendingScroll = part.id;
            pendingFirst = false;
            act(snap, s, 4);
            return true;
        }
        return false;
    }

    private static void act(Snapshot snap, int index, int action) {
        try {
            nativeAction(snap.generation, index, action);
        } catch (Throwable t) {
            // The Rust library isn't loaded in this process: nothing to do.
        }
    }
}
