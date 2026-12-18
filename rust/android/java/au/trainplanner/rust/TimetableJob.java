package au.trainplanner.rust;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;

/**
 * Keeps the timetable fresh without the app open. Once a day, on Wi-Fi (an unmetered
 * network) with the battery not low, Android runs this job; the Rust side downloads a new
 * timetable when the saved one is a week old, or was saved by an older version of the app,
 * and does nothing otherwise. The app turns it on and off from Settings.
 */
public class TimetableJob extends JobService {
    private static final int DAILY_CHECK = 7101;
    private static final int SOON = 7102;
    private static final long HOUR = 60L * 60 * 1000;

    /** "updated", "" when nothing was due, or "error: ..." on a failure worth retrying. */
    private static native String nativeUpdate(String dataDir);

    /** Turns the daily check on or off. Safe to call every time the app starts. */
    public static void schedule(Context context, boolean on) {
        JobScheduler js = context.getSystemService(JobScheduler.class);
        if (js == null) return;
        if (!on) {
            js.cancel(DAILY_CHECK);
            js.cancel(SOON);
            return;
        }
        if (js.getPendingJob(DAILY_CHECK) != null) return;
        js.schedule(new JobInfo.Builder(DAILY_CHECK, new ComponentName(context, TimetableJob.class))
                .setPeriodic(24 * HOUR, 6 * HOUR)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                .setRequiresBatteryNotLow(true)
                .setPersisted(true)
                .build());
    }

    /** Checks once as soon as Wi-Fi allows, for a timetable that's missing or out of date. */
    public static void runSoon(Context context) {
        JobScheduler js = context.getSystemService(JobScheduler.class);
        if (js == null || js.getPendingJob(SOON) != null) return;
        js.schedule(new JobInfo.Builder(SOON, new ComponentName(context, TimetableJob.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                .setRequiresBatteryNotLow(true)
                .build());
    }

    @Override
    public boolean onStartJob(final JobParameters params) {
        if (!Widgets.loadRust()) return false;
        final String dir = getFilesDir().getAbsolutePath();
        new Thread(new Runnable() {
            @Override
            public void run() {
                String result;
                try {
                    result = nativeUpdate(dir);
                } catch (Throwable t) {
                    result = "error: " + t;
                }
                if (result == null) result = "error: no result";
                if (result.equals("updated")) Widgets.refreshAll(TimetableJob.this);
                jobFinished(params, result.startsWith("error:"));
            }
        }, "timetable-update").start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        // Stopped part way (Wi-Fi lost, say): try again later. The saved timetable is only
        // replaced once a whole new one is ready.
        return true;
    }
}
