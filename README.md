# Melbourne Train Planner

An Android app, written in Rust, that plans Melbourne trips by train, tram and bus and lets
you choose where to change, comparing the options side by side. It knows the Metro Tunnel
walking links (State Library to Melbourne Central, Town Hall to Flinders Street, Arden to
North Melbourne) and line switches such as Caulfield onto a Frankston train into the City
Loop. Those walks are timed platform to platform from how far you walk and how deep the
escalators go: 8 minutes between Flinders Street and Town Hall (as PTV's journey planner
says), 9 between Melbourne Central and State Library, and 8 between North Melbourne and
Arden. See `rust/core/src/links.rs`. Any other two train stations within 400 m of each
other get a walk too, estimated from the distance plus two minutes for the platforms, when
the timetable gives none. Nothing is set up for one trip: set your own **Home and work** in
Settings and any pair gets the same compared changes, walks, platforms, widget and alerts.

Status (13 Dec 2026): builds and runs. The core has 69 unit tests, and the router matches a
brute-force reference on 16,000 random trips. Trams and buses are new in build 12 and have
not yet been checked against the real timetable.

The app was first written in Kotlin. That version was removed in build 12; its last state is
kept on the `kotlin-final` branch.

- `docs/DATA_SOURCES.md`: where the data comes from, what needs a key, Metro Tunnel facts.
- `docs/DESIGN.md`: architecture and routing.

```
rust/core/     GTFS reader, timetable builder, Connection Scan router, planner,
               app session, timetable age, widget text and colours (+ tests)
rust/cli/      desktop check against the real timetable
rust/android/  Android app: Slint UI in Rust, plus small Java classes for the
               home-screen widgets and the weekly timetable update
docs/          data sources and design notes
```

## 1. Get the app on your phone

The **Android release** workflow (`.github/workflows/android-release.yml`) runs the tests,
builds the app for 64-bit ARM phones and publishes it as a GitHub release. Start it from the
Actions tab with **Run workflow**, or push a tag such as `v0.2.0` (a tag with a dash, like
`v0.2.0-test1`, makes a pre-release). On the phone, open the release page, download
**TrainPlanner-Rust-arm64.apk** and open it. It installs as "Trains (Rust)".

Builds are signed with a test key kept in the repository secrets `ANDROID_KEYSTORE_B64`
(the PKCS12 keystore, base64) and `ANDROID_KEYSTORE_PASSWORD`, so each new build installs
over the last. Without them a throwaway key is used, and you have to uninstall before
installing the next build.

## 2. The timetable

The app uses Transport Victoria's GTFS Schedule zip (about 300 MB, no account needed). It
streams the download and keeps only the metro train, tram and bus parts, so the full file is
never saved on the phone. The result is cached and loads in a second or two on later starts.

- **By itself**: about once a day Android lets the app check, on Wi-Fi with the battery not
  low. It downloads a new timetable once the saved one is a week old (Transport Victoria
  publishes one about weekly), and on first start. Turn this off on the Settings tab with
  **Update the timetable**.
- **Update now** on the Settings tab downloads it straight away. Use Wi-Fi.
- **Import zip** on the Settings tab takes the newest `.zip` in
  `Android/data/au.trainplanner.rust/files/` on the phone (for example
  `adb push gtfs.zip /sdcard/Android/data/au.trainplanner.rust/files/`), because the app has
  no Android file picker.

The Trip tab shows nothing about the timetable unless something is wrong: no timetable yet,
it has run out or runs out within 3 days, it is two weeks old, or it is an older trains-only
timetable. Then a warning card with **Open Settings** appears. The widget shows the same
warning.

**Plan with** on the Settings tab chooses trains, trams and buses (the default), trains and
trams, or trains only.

## 3. Use it

Tap From or To and the last six stations you planned with are offered before you type; type
to search stations and tram and bus stops (stations come first). Choose **Leave after** or
**Arrive by**, tap the time to pick it on a clock dial (hours, then minutes; its keyboard
button lets you type it instead), choose Today, Tomorrow or any
day the timetable covers with **Pick a date**, and press **Plan**. It shows the next three trains, one after another, each with its
quickest way to change on top and a line under it, "N other ways to change on this train",
that opens every other place to change from that train that gets you there within 30 minutes
of the fastest (Caulfield onto a Frankston train, the Metro Tunnel walks, Flinders Street
and so on), quickest first. The table
shows arrive, total, changes, wait and walk for each option. Tap an option's row and its
details open right under it (the top one is open after planning): a compact timeline with
each station and time, the platform to board and get off at, and an "N stops · M min" line
on each train, tram or bus that opens every stop on the way with its time (stops already
passed are dimmed). The **Map** tab shows the selected option full size.

With **Arrive by** it finds, for each place to change, the latest trip that still gets you
there by that time, latest leaving first.

- **Trams and buses**: legs are marked TRAM or BUS. Walks between a station and a stop
  nearby (up to 400 m) are added automatically. Change options are offered at train
  stations first.
- **Replacement buses** are orange: a BUS banner on the option, an orange bar and
  "Replacement bus" label on the leg, and an orange dashed line on the map.
- **Pin trip** (in an option's details) puts that trip on the **Current** tab, to follow
  while you're on it: when it leaves or how long until it gets in, one line on what to do
  next (where to board and on which platform, or where to get off and the next stop), the
  same compact timeline with the leg you're riding opened, live delays and alerts when it's
  today, and **Map** for its map. It's kept if the app closes, until half an hour after the
  trip arrives (a trip for a later day stays until then), or until **Unpin**, on the Current
  tab or in the pinned option's details.
- **Earlier trains** and **Later trains** step past all three trains shown: the next three
  after the last one, or the three before the first. Arriving by a time works the same way
  the other way round.
- **Leaves in N min** shows on each option when it's for today.
- **☆ Save trip** keeps From and To on the **Saved** tab, where you set a time and tap
  **Plan**, or **Way back** for the reverse trip. The last trip you planned is filled in
  when the app opens.
- The phone's **back button** goes back to the Trip tab (and closes the date picker or key
  box) before it closes the app.

### Live delays

Each option can show live delays, cancellations, changes you may miss because a train is
late, and service alerts for the lines and stations it uses. This comes from Transport
Victoria's GTFS Realtime metro train feeds (trains only), which need a free API key of your
own:

1. Make a free account at https://opendata.transport.vic.gov.au and log in.
2. Open **My Account**, then **Profile**, then **API tokens**, and copy your key.
3. In the app, open the **Settings** tab, tap **Add API key** and paste it.

The key is kept in the app's private storage on the phone only; it is never in the code, the
repository or the APK. Live info shows on today's options, refreshes when you plan, with
**Refresh**, and every two minutes for an hour after planning. With a key, today's plans use
live times (a late train is moved, a cancelled one left out) and the map shows live trains.

### Settings tab

- **Look** (at the top): how the app looks and where its tabs go.
  - **Network Navy** (the default): a navy band with the tab's name, Plan, Now, Map, Saved
    and Settings along the bottom with icons, and each trip as a white card: when it leaves
    and how soon, when it gets in, its lines as labels in their own colours, then whether
    it's on time, the platform and where you change.
  - **Departure Board**: black and amber in capitals, like a station's board, with the
    next train big at the top and each trip's lines as a coloured bar too.
  - **Map First**: the map fills the top of the screen with Plan, Now, Saved, Map and
    Settings under it in teal; drag the handle above them to make the map taller or
    shorter, and Map ↑ fills the screen with it.
  - **Aurora**: dark teal to purple, the next train in a ring that counts down the minutes,
    and the tabs floating at the bottom.
  - **Tabs at the bottom**: as Network Navy, in the phone's own light or dark colours.
  - **One home screen**: the pinned trip, Where to?, the saved trips and the next trains on
    one page, with Back to it from everything else, in the phone's own colours.
  - **Old look (tabs on top)**: the five tabs across the top and the options as a table,
    as the app first was.
  The home-screen widgets take the look's colours too (see below).
- **Home and work**: the two stations or stops you travel between most, picked from the
  list as you type, then **Save**. The widget and the home screen then show home to work,
  the Trip tab gets a **Home trip** button (home to work, or the way back; tap again for
  the other way), and the app opens on that trip. **Clear** takes them off.
- **Timetable**: what's saved and until when, **Update now**, **Import zip**, **Update the
  timetable** (weekly by itself, or only when you tap) and **Plan with**.
- **Live delays**: the API key.
- **Home trip and widget go the way back from**: never, or from 11:00 to 15:00. From that
  hour home and work, the widget's trip, and the Trip tab when it opens on it, go the other
  way (home to work in the morning, work to home after). The widget's flip button still turns it
  round until the next switch.
- **Alerts about car parks**: show them, or hide alerts about car parks, car spaces or
  parking (by their headline, or by their text when the headline isn't about the services) (in the app, the widget and the pinned trip's notifications).
- **Show change options up to** 15, 30, 45 or 60 minutes slower than the fastest.
- **Time to change trains**: the timetable's minimum, or 2 or 5 minutes more.
- **Walking pace**: normal, or walks taking 125% or 150% of the usual time.
- **Live info, Update by itself**: every two minutes for an hour after planning, or only
  when you plan or tap Refresh.
- **Home-screen widget, Trip it shows**.

### Map

Drag to move and pinch (or double-tap) to zoom, or use the +, − and Trip buttons (Trip fits the whole trip in). **Train** centres on your
train while live info shows it, and **Me** on where you are. Only a
single quick tap picks a stop: drags, pinches and double-taps never do, and opening a stop's
card keeps the map where it was. Trains
follow the real track; trams and buses are drawn stop to stop.

- **Stops:** every station shows as a blue dot; tram stops (green) appear once you zoom in a
  little and bus stops (orange) closer still. Tap a stop for its card, then **From here** or
  **To here** to plan with it.
- **Pick a stop:** the **Map** button beside From and To opens the map at the stop already in
  the box, or at where you are, ready to tap one.
- **You:** with location allowed, a blue dot shows where you are, with a pale circle for how
  far off it may be, and follows you while the Map tab is open (it stops when you leave the
  tab). The Map tab asks for location with a short card the first time; if it was turned off,
  the card's **Open settings** goes to the app's page in Android's settings. The location
  stays on the phone.
- **Near me:** centres the map on you.
- **Live trains:** with live info on, your train and others on your lines show on today's
  map, the pinned trip's included. Their positions are asked for every 20 seconds while the
  map shows them; the feed gives where a train was when it last reported, so the note under
  the map says how old your train's position is once it's 20 seconds or more.
- **Zoom:** in as close as about 0.2 m per pixel (street level); fitting a trip stops at
  3 m per pixel.
- **Search:** finds stops by name as you type (offline). With the street map on, **Search
  streets and places** asks OpenStreetMap's Nominatim, only when you tap it, at most once a
  second, and remembers answers.
- **Street map:** © OpenStreetMap contributors. Tiles come from tile.openstreetmap.org one at
  a time as you look, with the app's own User-Agent, and are kept on the phone for at least 7
  days, as the tile policy asks. Settings, **Street map and place search**, turns both off.
  Google Maps was not used: it needs your own API key with a billing account, its terms don't
  allow keeping tiles, and its map view can't sit inside this app's screen.

### Home-screen widget

Long-press the home screen, tap **Widgets**, find **Trains (Rust)** and drag one of its three
sizes onto the screen:

- **Next train** (small, 2 × 1, stretches to 3 × 2): the next train's time, big, with how long
  until it leaves, when it gets in, the platform and the train after.
- **Next trains** (medium, 4 × 2): the next three trains, one row each: when it leaves and
  gets in, the quickest way to change, the platform, and a badge with how long until it leaves.
- **Departure board** (large, 4 × 4, or 4 × 3 showing fewer): the next six trains, as Next
  trains shows them.

Badges turn green, amber or red with live news when a key is set. The widgets show home to
work once they're set in Settings; **Trip it shows** there picks a saved trip instead. They
also show the timetable warning when it's out of date. Tap ⇄ to flip the direction (every
widget flips together) and ↻ to update; they also update themselves about every 30 minutes.

The widgets take the colours of the look chosen in Settings and change with it: Network
Navy's pale page and white cards, Departure Board's black and amber in capitals, Map First's
white and teal, Aurora's dark gradient with see-through cards. Tabs at the bottom and One home
screen follow the phone's light or dark colours, picked up at the widget's next update (a tap
on ↻ does it at once); the Old look keeps the widget dark, as it first was. Android widgets
can't change their font, so Departure Board's widget isn't in the board's typewriter font.

While you have a trip pinned, the widgets follow that trip instead: what to do next (where
and when to board, or where to get off and the next stop), when it leaves or gets in, and
where you change after that. From half an hour before it leaves until it arrives, it updates
about every minute (Android may hold these back a little to save battery). Once the trip is
over, or you unpin it, the widgets go back to the saved trip. Next train shows only when
the trip leaves or gets in and the next step.
Tapping a widget while a trip is pinned opens the app on the **Current** tab, whichever
tab you had open last.

### Alerts on the pinned trip

With a live API key set, pinning a trip also turns on notifications for it (Android asks
once whether the app may send them). From an hour before the trip leaves until it arrives,
the app looks at the live info about every two minutes and sends a notification only when
something affects your trip: one of its trains running 3 or more minutes late, a train
cancelled, a change you may miss, or a service alert on its lines or stations. Alerts on
other lines are left out. The notification is updated as the news changes; it only makes a
sound when something new happens, not each time a delay grows by a minute, and it goes away
when the news clears, the trip ends or you unpin it. Tap it to open the trip.

When a train still ahead of you is cancelled, or delays mean you'd miss a change, the trip
no longer works. The notification says the trip needs a new plan, the widget gets a thick red
border and a warning, and the Current tab shows a red **This trip needs a new plan** card
with the best new way, found by itself from where the trip broke (the station of that
train, from when you'll be there). **Pin the new way** pins it in one tap; **See all
options** plans it on the Trip tab.

## 4. Build it yourself

Desktop check (needs [rustup](https://rustup.rs)):
```
cd rust
cargo test
cargo run --release -p trainplanner-cli -- ~/Downloads/gtfs.zip Westall Upfield 08:00 2026-12-14
```
It prints one block per way of making the trip, quickest first. `--via
'Caulfield:Frankston;Flinders Street'` pins your own changes (`Station:Line` boards that
line, `A>B` walks from A to B), and `--links my_links.txt` uses your own walking times. Add
`--save-cache feed.cache` once, then pass `feed.cache` instead of the zip.

Android APK (needs JDK 17, the Android SDK with platform 35 and build-tools 35, and **NDK
r30 or newer**: Slint's Skia renderer is prebuilt against a newer libc++ than r27/r29 ship,
and the app crashes on start with `cannot locate symbol "_ZNSt6__ndk113__hash_memoryEPKvm"`
if built with an older NDK):
```
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-apk
sdkmanager "ndk;30.0.16248370"
export ANDROID_HOME=~/Android/Sdk
rust/android/build-apk.sh          # phone (arm64); `x86_64` for the emulator
adb install rust/target/release/apk/MelbourneTrainPlannerRust.apk
```
cargo-apk can't add Java code, so `build-apk.sh` rebuilds the APK around cargo-apk's native
libraries with the SDK's aapt2, javac, d8, zipalign and apksigner, adding the widget and the
timetable job from `rust/android/java/`. It signs with `~/.android/debug.keystore` unless
`CARGO_APK_RELEASE_KEYSTORE` is set.

## Licence of the data

Timetable data: Transport Victoria, Creative Commons Attribution 4.0.
