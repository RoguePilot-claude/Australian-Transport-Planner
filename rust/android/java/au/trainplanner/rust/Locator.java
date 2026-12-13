package au.trainplanner.rust;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import java.util.function.Consumer;

/**
 * Where the phone is, for "Near me" and "Pick on map". The Rust app calls start() when it
 * wants a position (which asks for location permission the first time) and then where()
 * a few times until one comes. Nothing runs in the background.
 */
public final class Locator {
    private static volatile Location fresh;

    private Locator() {}

    private static boolean allowed(Context c) {
        return c.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED
                || c.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED;
    }

    private static void keep(Location loc) {
        if (loc == null) return;
        Location f = fresh;
        if (f == null || loc.getTime() >= f.getTime() || loc.getAccuracy() < f.getAccuracy()) fresh = loc;
    }

    /** Asks for permission if the app doesn't have it yet, else asks for a fresh position. */
    public static void start(Context c) {
        if (!allowed(c)) {
            if (c instanceof Activity) {
                final Activity a = (Activity) c;
                a.runOnUiThread(new Runnable() {
                    @Override public void run() {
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
                    if (l != null && (best == null || l.getTime() > best.getTime())) best = l;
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
