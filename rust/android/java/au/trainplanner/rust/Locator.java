package au.trainplanner.rust;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.provider.Settings;
import java.util.function.Consumer;

/**
 * Where the phone is, for the blue dot on the map, "Near me" and "Pick on map". The Rust
 * app calls start() when it wants a position (which asks for location permission the first
 * time), follow(true) while the Map tab is open and follow(false) when it closes, and
 * where() to read the newest position. Nothing runs in the background.
 */
public final class Locator {
    private static volatile Location fresh;
    private static LocationListener following;

    private Locator() {}

    /** "yes" when the app may use the precise location, not only the approximate one. */
    public static String precise(Context c) {
        return c.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED ? "yes" : "no";
    }

    /** Asks for precise location, for someone who allowed only the approximate one. */
    public static void askPrecise(Context c) {
        if (!(c instanceof Activity)) return;
        final Activity a = (Activity) c;
        a.runOnUiThread(new Runnable() {
            @Override public void run() {
                a.requestPermissions(new String[] {
                    Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION }, 7);
            }
        });
    }

    private static boolean allowed(Context c) {
        return c.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED
                || c.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED;
    }

    /**
     * Whether `loc` should replace `old`: it's newer and about as accurate, or `old` is more
     * than 10 seconds older. This stops a rough network fix replacing a close GPS one.
     */
    private static boolean better(Location loc, Location old) {
        if (old == null) return true;
        long dt = loc.getTime() - old.getTime();
        return dt > 10000 || (dt >= 0 && loc.getAccuracy() <= old.getAccuracy() * 1.5f);
    }

    private static void keep(Location loc) {
        if (loc == null) return;
        if (better(loc, fresh)) fresh = loc;
    }

    /** Kept once the app has asked Android for location, so "never asked" and "won't ask
     *  again" can be told apart: Android answers the same for both. */
    private static final String PREFS = "locator";
    private static final String ASKED = "asked";

    private static boolean askedBefore(Context c) {
        return c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(ASKED, false);
    }

    /**
     * "granted"; "asking" while something covers the app, such as Android's permission
     * question; "rationale" (Android will ask again); "never" (the app hasn't asked yet, so
     * Android will); or "no" (Android won't ask again).
     */
    public static String state(Context c) {
        if (allowed(c)) return "granted";
        if (c instanceof Activity && !((Activity) c).hasWindowFocus()) return "asking";
        if (c instanceof Activity
                && ((Activity) c).shouldShowRequestPermissionRationale(Manifest.permission.ACCESS_FINE_LOCATION)) {
            return "rationale";
        }
        return askedBefore(c) ? "no" : "never";
    }

    /** Opens this app's page in Android's settings, where location can be allowed. */
    public static void openSettings(final Context c) {
        final Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", c.getPackageName(), null));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        if (c instanceof Activity) {
            ((Activity) c).runOnUiThread(new Runnable() {
                @Override public void run() {
                    try { c.startActivity(i); } catch (RuntimeException e) { /* No settings app. */ }
                }
            });
        }
    }

    /** Keeps the position up to date every couple of seconds while on, for the blue dot. */
    public static synchronized void follow(Context c, boolean on) {
        LocationManager lm = (LocationManager) c.getSystemService(Context.LOCATION_SERVICE);
        if (lm == null) return;
        if (following != null) {
            lm.removeUpdates(following);
            following = null;
        }
        if (!on || !allowed(c)) return;
        LocationListener l = new LocationListener() {
            @Override public void onLocationChanged(Location loc) { keep(loc); }
            @Override public void onStatusChanged(String s, int i, Bundle b) {}
            @Override public void onProviderEnabled(String s) {}
            @Override public void onProviderDisabled(String s) {}
        };
        for (String p : new String[] { LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER }) {
            try {
                if (lm.isProviderEnabled(p)) lm.requestLocationUpdates(p, 2000L, 0f, l, Looper.getMainLooper());
            } catch (SecurityException | IllegalArgumentException e) {
                // Permission taken away, or no such provider: try the next.
            }
        }
        following = l;
    }

    /** Asks for permission if the app doesn't have it yet, else asks for a fresh position. */
    public static void start(Context c) {
        if (!allowed(c)) {
            if (c instanceof Activity) {
                final Activity a = (Activity) c;
                a.runOnUiThread(new Runnable() {
                    @Override public void run() {
                        a.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(ASKED, true).apply();
                        a.requestPermissions(new String[] {
                            Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION }, 7);
                    }
                });
            }
            return;
        }
        LocationManager lm = (LocationManager) c.getSystemService(Context.LOCATION_SERVICE);
        if (lm == null) return;
        for (String p : new String[] { LocationManager.NETWORK_PROVIDER, LocationManager.GPS_PROVIDER }) {
            try {
                if (!lm.isProviderEnabled(p)) continue;
                if (Build.VERSION.SDK_INT >= 30) {
                    lm.getCurrentLocation(p, null, c.getMainExecutor(), new Consumer<Location>() {
                        @Override public void accept(Location loc) { keep(loc); }
                    });
                } else {
                    lm.requestSingleUpdate(p, new LocationListener() {
                        @Override public void onLocationChanged(Location loc) { keep(loc); }
                        @Override public void onStatusChanged(String s, int i, Bundle b) {}
                        @Override public void onProviderEnabled(String s) {}
                        @Override public void onProviderDisabled(String s) {}
                    }, Looper.getMainLooper());
                }
            } catch (SecurityException | IllegalArgumentException e) {
                // Permission taken away, or no such provider: try the next.
            }
        }
    }

    /**
     * "lat,lon,accuracy metres,age seconds" for the newest position known, "denied" when the
     * app may not ask, or "" when there's none yet.
     */
    public static String where(Context c) {
        if (!allowed(c)) return "denied";
        Location best = fresh;
        LocationManager lm = (LocationManager) c.getSystemService(Context.LOCATION_SERVICE);
        if (lm != null) {
            for (String p : new String[] { LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER, LocationManager.PASSIVE_PROVIDER }) {
                try {
                    Location l = lm.getLastKnownLocation(p);
                    if (l != null && better(l, best)) best = l;
                } catch (SecurityException | IllegalArgumentException e) {
                    // Skip it.
                }
            }
        }
        if (best == null) return "";
        long age = Math.max(0, (System.currentTimeMillis() - best.getTime()) / 1000);
        return best.getLatitude() + "," + best.getLongitude() + "," + best.getAccuracy() + "," + age;
    }
}
