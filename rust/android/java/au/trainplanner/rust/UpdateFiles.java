package au.trainplanner.rust;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;

/**
 * Lets Android's installer read a downloaded build (files/updates/*.apk) for one install,
 * without the file being readable by anything else: not exported, and only reachable
 * through the read permission AppInstaller grants with its intent. A small stand-in for
 * androidx's FileProvider, which this app's build doesn't include.
 */
public class UpdateFiles extends ContentProvider {
    private static final String APK = "application/vnd.android.package-archive";

    static File dir(Context context) {
        return new File(context.getFilesDir(), "updates");
    }

    /** The manifest names this provider "<app id>.updates" (build-apk.sh fills in the id). */
    static Uri uriFor(Context context, String name) {
        return new Uri.Builder().scheme("content").authority(context.getPackageName() + ".updates")
                .appendPath(name).build();
    }

    /** The file a uri names, only a plain .apk name directly in files/updates/. */
    private File fileFor(Uri uri) throws FileNotFoundException {
        String name = uri.getLastPathSegment();
        if (name == null || name.contains("/") || name.contains("..") || !name.endsWith(".apk")
                || uri.getPathSegments().size() != 1) {
            throw new FileNotFoundException("not an update");
        }
        File file = new File(dir(getContext()), name);
        if (!file.isFile()) {
            throw new FileNotFoundException(name);
        }
        return file;
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) {
            throw new FileNotFoundException("read only");
        }
        return ParcelFileDescriptor.open(fileFor(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public String getType(Uri uri) {
        return APK;
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] args, String sort) {
        try {
            File file = fileFor(uri);
            MatrixCursor c = new MatrixCursor(new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE});
            c.addRow(new Object[] {file.getName(), file.length()});
            return c;
        } catch (FileNotFoundException e) {
            return null;
        }
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] args) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] args) {
        return 0;
    }
}
