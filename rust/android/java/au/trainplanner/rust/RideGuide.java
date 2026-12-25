package au.trainplanner.rust;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import java.util.ArrayList;
import java.util.Locale;

/**
 * Spoken directions while riding (rust/android/src/ride.rs, core/src/guidance.rs). A
 * foreground service, so it keeps going with the screen off and the phone in a pocket: it
 * takes a GPS fix each second, asks the Rust side what to say (nativeFix), shows the next
 * thing to do in its notification, and says the rest with text to speech, as navigation
 * guidance so music turns down while it speaks. The notification's Stop button ends it, and
 * so does the end of the ride. Started only while the app is open, from Voice directions.
 */
public final class RideGuide extends Service implements LocationListener, TextToSpeech.OnInitListener {
    private static final String CHANNEL = "ride";
    private static final int ID = 7301;
    private static final String STOP = "au.trainplanner.rust.RIDE_STOP";

    static native String nativeFix(double lat, double lon, float accuracy, float speed);
    static native String nativeTake();
    static native void nativeStopped();

    private TextToSpeech tts;
    private boolean ttsReady;
    private final ArrayList<String> waiting = new ArrayList<>();
    private AudioManager audio;
    private AudioFocusRequest focus;
    private int speaking;
    private boolean finishing;
    /** The service now running, for stop() and hush(), which come from the app's own thread. */
    private static volatile RideGuide running;
    /** Ended by the app, the Stop button or the app being closed: not another word. */
    private volatile boolean stopped;
    /** Ended by the app, which knows already and may start another ride before this one goes. */
    private volatile boolean byApp;

    /** Starts the service (from the app, which is open), asking for location first if needed. */
    public static void start(Context c) {
        if (c.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) != PackageManager.PERMISSION_GRANTED) {
            Locator.start(c);
            return;
        }
        Intent i = new Intent(c, RideGuide.class);
        try {
            c.startForegroundService(i);
        } catch (RuntimeException e) {
            // Not allowed now (Android didn't let a location service start): nothing to do.
        }
    }

    /** Ends directions: quiet at once, whatever is being said or waiting to be. */
    public static void stop(Context c) {
        RideGuide r = running;
        if (r != null) {
            r.byApp = true;
            r.stopped = true;
            r.quiet();
        }
        c.stopService(new Intent(c, RideGuide.class));
    }

    /** The app's window went: ends directions if the app was closed. */
    public static void closed(Context c) {
        RideGuide r = running;
        if (r != null && c instanceof android.app.Activity && ((android.app.Activity) c).isFinishing()) r.end();
    }

    /** Stops what's being said and drops what's waiting (Mute); directions go on. */
    public static void hush(Context c) {
        RideGuide r = running;
        if (r != null) r.quiet();
    }

    private void quiet() {
        synchronized (waiting) {
            waiting.clear();
        }
        TextToSpeech t = tts;
        // Each line dropped is told to the listener (onStop), which gives the sound back.
        if (t != null) t.stop();
    }

    @Override public IBinder onBind(Intent i) { return null; }

    @Override public void onCreate() {
        super.onCreate();
        running = this;
        NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null && nm.getNotificationChannel(CHANNEL) == null) {
            NotificationChannel ch = new NotificationChannel(CHANNEL, "Ride directions", NotificationManager.IMPORTANCE_LOW);
            ch.setDescription("Shows the next turn while spoken directions are on");
            nm.createNotificationChannel(ch);
        }
        Notification n = notification("Spoken directions are on");
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION);
        } else {
            startForeground(ID, n);
        }
        audio = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
        tts = new TextToSpeech(this, this);
        LocationManager lm = (LocationManager) getSystemService(Context.LOCATION_SERVICE);
        try {
            if (lm != null) lm.requestLocationUpdates(LocationManager.GPS_PROVIDER, 1000L, 0f, this, Looper.getMainLooper());
        } catch (SecurityException | IllegalArgumentException e) {
            stopSelf();
        }
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && STOP.equals(intent.getAction())) {
            end();
        } else {
            // Another ride, started before this service had finished with the last one.
            finishing = false;
            if (ttsReady) handle(safeTake());
        }
        return START_NOT_STICKY;
    }

    /** Ended from here rather than from the app, which is told when the service goes. */
    private void end() {
        stopped = true;
        quiet();
        stopSelf();
    }

    /** The app was closed (swiped off the recent apps list): directions end with it. Left
     *  going they'd keep talking with no screen to end them from. With the screen off, or
     *  another app open, they go on. */
    @Override public void onTaskRemoved(Intent rootIntent) {
        end();
        super.onTaskRemoved(rootIntent);
    }

    private Notification notification(String text) {
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent tap = open == null ? null : PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE);
        Intent stop = new Intent(this, RideGuide.class).setAction(STOP);
        PendingIntent stopIt = PendingIntent.getService(this, 1, stop, PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_menu_directions)
                .setContentTitle("Spoken directions")
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .addAction(new Notification.Action.Builder(null, "Stop", stopIt).build());
        if (tap != null) b.setContentIntent(tap);
        return b.build();
    }

    @Override public void onInit(int status) {
        if (status != TextToSpeech.SUCCESS) return;
        Locale au = new Locale("en", "AU");
        if (tts.isLanguageAvailable(au) >= TextToSpeech.LANG_AVAILABLE) tts.setLanguage(au);
        tts.setAudioAttributes(new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build());
        tts.setOnUtteranceProgressListener(new UtteranceProgressListener() {
            @Override public void onStart(String id) {}
            @Override public void onDone(String id) { spoken(); }
            @Override public void onError(String id) { spoken(); }
            @Override public void onStop(String id, boolean interrupted) { spoken(); }
        });
        ttsReady = true;
        handle(safeTake());
        ArrayList<String> held;
        synchronized (waiting) {
            held = new ArrayList<>(waiting);
            waiting.clear();
        }
        for (String s : held) say(s);
    }

    private static String safeTake() {
        try {
            return nativeTake();
        } catch (UnsatisfiedLinkError e) {
            return null;
        }
    }

    @Override public void onLocationChanged(Location loc) {
        String answer;
        try {
            answer = nativeFix(loc.getLatitude(), loc.getLongitude(), loc.hasAccuracy() ? loc.getAccuracy() : 50f,
                    loc.hasSpeed() ? loc.getSpeed() : -1f);
        } catch (UnsatisfiedLinkError e) {
            answer = null;
        }
        handle(answer);
    }

    /** The Rust side's answer: the line to show, then each thing to say; "#done" at the end. */
    private void handle(String answer) {
        if (answer == null || stopped) return;
        String[] lines = answer.split("\n");
        if (lines.length > 0 && !lines[0].isEmpty()) {
            NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm != null) nm.notify(ID, notification(lines[0]));
        }
        for (int k = 1; k < lines.length; k++) {
            if ("#done".equals(lines[k])) {
                finishing = true;
            } else if (!lines[k].isEmpty()) {
                if (ttsReady) {
                    say(lines[k]);
                } else {
                    synchronized (waiting) {
                        waiting.add(lines[k]);
                    }
                }
            }
        }
        if (finishing && speaking == 0) stopSelf();
    }

    private void say(String text) {
        if (stopped) return;
        if (audio != null && speaking == 0) {
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .build();
            audio.requestAudioFocus(focus);
        }
        speaking++;
        // Not taken, nothing will say it's done: don't wait for it.
        if (tts.speak(text, TextToSpeech.QUEUE_ADD, null, "ride" + System.nanoTime()) != TextToSpeech.SUCCESS) spoken();
        // Ended from the app's thread just as this went in.
        if (stopped) tts.stop();
    }

    /** Called on the speech's own thread when a line is done. */
    private void spoken() {
        new android.os.Handler(Looper.getMainLooper()).post(new Runnable() {
            @Override public void run() {
                speaking = Math.max(0, speaking - 1);
                if (speaking == 0) {
                    if (audio != null && focus != null) audio.abandonAudioFocusRequest(focus);
                    if (finishing) stopSelf();
                }
            }
        });
    }

    @Override public void onStatusChanged(String s, int i, Bundle b) {}
    @Override public void onProviderEnabled(String s) {}
    @Override public void onProviderDisabled(String s) {}

    @Override public void onDestroy() {
        LocationManager lm = (LocationManager) getSystemService(Context.LOCATION_SERVICE);
        if (lm != null) lm.removeUpdates(this);
        if (tts != null) tts.shutdown();
        if (audio != null && focus != null) audio.abandonAudioFocusRequest(focus);
        if (running == this) running = null;
        stopped = true;
        if (!byApp) {
            try {
                nativeStopped();
            } catch (UnsatisfiedLinkError e) {
                // The app's library isn't loaded: nothing to tell.
            }
        }
        super.onDestroy();
    }
}
