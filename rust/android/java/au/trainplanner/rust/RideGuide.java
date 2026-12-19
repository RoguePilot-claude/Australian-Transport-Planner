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

    public static void stop(Context c) {
        c.stopService(new Intent(c, RideGuide.class));
    }

    @Override public IBinder onBind(Intent i) { return null; }

    @Override public void onCreate() {
        super.onCreate();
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
            stopSelf();
        }
        return START_NOT_STICKY;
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
        });
        ttsReady = true;
        handle(safeTake());
        for (String s : waiting) say(s);
        waiting.clear();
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
        if (answer == null) return;
        String[] lines = answer.split("\n");
        if (lines.length > 0 && !lines[0].isEmpty()) {
            NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm != null) nm.notify(ID, notification(lines[0]));
        }
        for (int k = 1; k < lines.length; k++) {
            if ("#done".equals(lines[k])) {
                finishing = true;
            } else if (!lines[k].isEmpty()) {
                if (ttsReady) say(lines[k]); else waiting.add(lines[k]);
            }
        }
        if (finishing && speaking == 0) stopSelf();
    }

    private void say(String text) {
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
        tts.speak(text, TextToSpeech.QUEUE_ADD, null, "ride" + System.nanoTime());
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
        try {
            nativeStopped();
        } catch (UnsatisfiedLinkError e) {
            // The app's library isn't loaded: nothing to tell.
        }
        super.onDestroy();
    }
}
